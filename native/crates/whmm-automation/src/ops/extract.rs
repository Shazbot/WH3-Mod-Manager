//! `extract.ts`, `pack_extract`. Names come from the packs, so every destination is checked before anything is written.
//! Payloads are read and converted on several threads, a bounded batch at a time; everything with an effect (checks,
//! warnings, publication) runs on one thread in the order of the Node tool.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rayon::prelude::*;
use whmm_platform::file_identity::{self, RawStat};
use whmm_core::db::read_preamble;
use whmm_core::js::lower;
use whmm_core::json::{Json, JsonObject};

use super::{flag, optional_text, text, Outcome};
use crate::context::{Context, Progress};
use crate::discovery::{
    discover_game_folders, parse_manifest_pack_names, validate_manifest_pack_name,
};
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{open_source_pack, Pack};
use crate::policy::{contains_path, join, normalize_internal_pack_path, AtomicOutput, Step};
use crate::tables::{bundled_schema, load_packed_table, parse_db_table_path};
use crate::tsv;
use crate::value::Value;

/// A batch ends at this many stored bytes or files.
const BATCH_BYTES: u64 = 64 * 1024 * 1024;
const BATCH_FILES: usize = 128;

#[derive(Clone)]
enum Origin {
    /// An entry of an opened pack.
    Packed {
        pack: usize,
        entry: usize,
    },
    Loose {
        source: String,
    },
}

#[derive(Clone)]
struct SourceFile {
    origin: Origin,
    internal: String,
}

impl SourceFile {
    fn pack(&self) -> Option<usize> {
        match self.origin {
            Origin::Packed { pack, .. } => Some(pack),
            Origin::Loose { .. } => None,
        }
    }
}

struct Planned {
    file: SourceFile,
    output: String,
    tsv: bool,
}

/// A JavaScript `Map` from lowercase keys: a key that is set again keeps its place.
struct Ordered<T> {
    positions: HashMap<String, usize>,
    values: Vec<(String, T)>,
}

impl<T> Ordered<T> {
    fn new() -> Self {
        Self {
            positions: HashMap::new(),
            values: Vec::new(),
        }
    }
    fn get(&self, key: &str) -> Option<&T> {
        self.positions.get(key).map(|i| &self.values[*i].1)
    }
    fn contains(&self, key: &str) -> bool {
        self.positions.contains_key(key)
    }
    fn set(&mut self, key: String, value: T) {
        match self.positions.get(&key) {
            Some(&at) => self.values[at].1 = value,
            None => {
                self.positions.insert(key.clone(), self.values.len());
                self.values.push((key, value));
            }
        }
    }
}

type Identity = (u64, u64, u64, i128, i128);

fn identity(stat: &RawStat) -> Identity {
    (stat.dev, stat.ino, stat.size, stat.mtime_ns, stat.ctime_ns)
}

fn snapshot(path: &str) -> Result<RawStat> {
    file_identity::stat(Path::new(path)).map_err(|e| fs_error(&e, "stat", path))
}

fn optional_stat(path: &str) -> Result<Option<RawStat>> {
    match file_identity::stat(Path::new(path)) {
        Ok(stat) => Ok(Some(stat)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(fs_error(&e, "stat", path)),
    }
}

/// The files that are read, which no output may replace.
#[derive(Default)]
struct Sources {
    list: Vec<String>,
    identities: HashMap<String, Identity>,
    paths: HashSet<String>,
    inodes: HashSet<(u64, u64)>,
}

impl Sources {
    fn protect(&mut self, context: &Context, file: &str) -> Result<String> {
        let canonical = context.policy.assert_read_path(file)?;
        let stat = snapshot(&canonical)?;
        self.list.push(canonical.clone());
        self.identities.insert(canonical.clone(), identity(&stat));
        self.paths.insert(lower(&canonical));
        self.inodes.insert((stat.dev, stat.ino));
        Ok(canonical)
    }

    fn check(&self, context: &Context) -> Result<()> {
        for source in &self.list {
            if context.policy.assert_read_path(source)? != *source
                || Some(&identity(&snapshot(source)?)) != self.identities.get(source)
            {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Extraction source changed",
                    object!("source" => source),
                ));
            }
        }
        Ok(())
    }
}

struct Extraction<'a> {
    context: &'a Context,
    packs: Vec<Pack>,
    sources: Sources,
    root: String,
    overwrite: bool,
    keys_first: bool,
}

/// NTFS alternate streams and Win32 file name aliases are refused on every system.
///
/// Stricter than the Node tool in one way: it also accepts `COM¹`, `LPT²`, `CONIN$`, `CONOUT$` and a device name with
/// a space before its extension (`nul .txt`). Windows reads those as devices unless the path is verbatim, so here
/// they would fail part way through an extraction.
fn unsafe_segment(segment: &str) -> bool {
    if segment
        .chars()
        .any(|c| "<>:\"|?*".contains(c) || (c as u32) < 32)
        || segment.ends_with(['.', ' '])
    {
        return true;
    }
    let stem = segment.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) {
        return true;
    }
    let number = stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"));
    number.is_some_and(|number| {
        matches!(
            number,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"
        )
    })
}

impl Extraction<'_> {
    fn guard_destination(&self, destination: &str) -> Result<String> {
        let canonical = self.context.policy.assert_write_path(destination)?;
        let details = || object!("path" => destination);
        if !contains_path(&self.root, &canonical) || canonical == self.root {
            return Err(AutomationError::with(
                Code::IoAccess,
                "Extraction path escapes output directory",
                details(),
            ));
        }
        if self.sources.paths.contains(&lower(&canonical)) {
            return Err(AutomationError::with(
                Code::Conflict,
                "Extraction output aliases a source",
                details(),
            ));
        }
        if let Some(stat) = optional_stat(&canonical)? {
            if self.sources.inodes.contains(&(stat.dev, stat.ino)) {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Extraction output is a hard-link alias of a source",
                    details(),
                ));
            }
            if !stat.is_file {
                return Err(AutomationError::with(
                    Code::IoAccess,
                    "Extraction destination is not a file",
                    details(),
                ));
            }
            if !self.overwrite {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Extraction output already exists; use overwrite",
                    details(),
                ));
            }
        }
        Ok(canonical)
    }

    /// The bytes of one source. Runs on the worker threads.
    fn read_source(&self, file: &SourceFile) -> Result<Vec<u8>> {
        self.context.cancel.check()?;
        let limit = self.context.max_payload_bytes;
        match &file.origin {
            Origin::Packed { pack, entry } => {
                let pack = &self.packs[*pack];
                pack.reader().read_payload(*entry, limit).map_err(|e| {
                    AutomationError::with(
                        Code::Validation,
                        e.0,
                        object!(
                            "packPath" => pack.path(),
                            "filePath" => &pack.entry(*entry).name,
                        ),
                    )
                })
            }
            Origin::Loose { source } => {
                let expected = self.sources.identities.get(source);
                let stat = snapshot(source)?;
                let details = || object!("path" => source);
                if !stat.is_file || stat.size > limit {
                    return Err(AutomationError::with(
                        Code::Validation,
                        "Loose source is not a file or exceeds the payload limit",
                        details(),
                    ));
                }
                if Some(&identity(&stat)) != expected {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Loose source changed",
                        details(),
                    ));
                }
                let (_, payload) = self.context.policy.read_file(source)?;
                if payload.len() as u64 > limit || Some(&identity(&snapshot(source)?)) != expected {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Loose source changed during extraction",
                        details(),
                    ));
                }
                Ok(payload)
            }
        }
    }

    /// The bytes to write for one file.
    fn content(&self, planned: &Planned) -> Result<Vec<u8>> {
        let payload = self.read_source(&planned.file)?;
        if !planned.tsv {
            return Ok(payload);
        }
        let internal = &planned.file.internal;
        let table = load_packed_table(internal, &payload)?;
        let name = if table.is_loc { "Loc" } else { &table.table };
        tsv::export(internal, name, &table, self.keys_first)
            .map(String::into_bytes)
            .map_err(|message| AutomationError::new(Code::Internal, message))
    }

    /// A pack that changes while it is read ends the extraction before anything read from it is used.
    fn check_pack(&self, pack: Option<usize>) -> Result<()> {
        match pack {
            Some(pack) => self.packs[pack].check_unchanged("Pack changed during its source scan"),
            None => Ok(()),
        }
    }

    /// Whether a table's preamble names a schema version that is known. Runs on the worker threads.
    fn has_schema(&self, file: &SourceFile, table: &str) -> Result<bool> {
        let payload = self.read_source(file)?;
        let preamble =
            read_preamble(&payload).map_err(|e| AutomationError::new(Code::Validation, e.0))?;
        Ok(bundled_schema()
            .select_version(table, preamble.version)
            .is_some())
    }

    fn publish(&self, planned: &Planned, payload: &[u8]) -> Result<()> {
        self.guard_destination(&planned.output)?;
        let produce: Step<'_> = Box::new(|path: &Path| {
            std::fs::write(path, payload).map_err(|e| fs_error(&e, "open", &path.to_string_lossy()))
        });
        let validate: Step<'_> =
            Box::new(|_: &Path| self.guard_destination(&planned.output).map(|_| ()));
        self.context.policy.with_atomic_output(
            AtomicOutput {
                output_path: &planned.output,
                overwrite: self.overwrite,
                source_paths: &[],
            },
            produce,
            Some(validate),
        )?;
        Ok(())
    }

    fn progress(&self, stage: &str, completed: usize, total: usize, message: Option<&str>) {
        if let Some(progress) = &self.context.progress {
            progress(&Progress {
                stage: stage.to_string(),
                completed: Some(completed as u64),
                total: Some(total as u64),
                message: message.map(str::to_string),
                ..Default::default()
            });
        }
    }
}

struct Failures {
    failures: Vec<Value>,
    diagnostics: Vec<Value>,
}

impl Failures {
    /// `skipFile`: a file that cannot be read or converted is left out; anything else ends the extraction.
    fn skip(
        &mut self,
        extraction: &Extraction,
        file: &SourceFile,
        error: AutomationError,
    ) -> Result<()> {
        if matches!(
            error.code,
            Code::Cancelled | Code::Conflict | Code::IoAccess | Code::InvalidArgument
        ) {
            return Err(error);
        }
        let mut failure = object!("path" => &file.internal);
        match &file.origin {
            Origin::Packed { pack, .. } => failure.set("packPath", extraction.packs[*pack].path()),
            Origin::Loose { source } => failure.set("sourcePath", source),
        }
        failure.set(
            "code",
            match error.code {
                Code::Internal => Code::Validation,
                code => code,
            }
            .as_str(),
        );
        failure.set("message", &error.message);
        self.failures.push(failure);
        self.diagnostics.push(object!(
            "code" => "EXTRACT_FILE_FAILED",
            "severity" => "warning",
            "path" => &file.internal,
            "message" => format!("Skipped file: {}", error.message),
        ));
        Ok(())
    }
}

fn strings<'a>(request: &'a JsonObject, key: &str) -> Vec<&'a str> {
    match request.get(key) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::as_str).collect(),
        _ => Vec::new(),
    }
}

/// The files of `manifest.txt` that are not packs, by lowercase path.
fn manifest_files(manifest: &str) -> Result<HashMap<String, String>> {
    manifest
        .split('\n')
        .filter_map(|line| line.split(whmm_core::js::is_js_whitespace_char).find(|word| !word.is_empty()))
        .filter(|name| !name.to_lowercase().ends_with(".pack"))
        .map(|name| {
            let internal = normalize_internal_pack_path(name)?;
            Ok((lower(&internal), internal))
        })
        .collect()
}

fn is_local_pack(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.strip_prefix("local_")
        .and_then(|rest| rest.strip_suffix(".pack"))
        .is_some_and(|middle| !middle.is_empty() && !middle.contains(['/', '\\']))
}

pub(super) fn extract(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let language = text(request, "language");
    let mut folders: Vec<String> = Vec::new();
    for folder in strings(request, "folders") {
        let folder = lower(&normalize_internal_pack_path(folder)?);
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    let root = context
        .policy
        .assert_write_path(text(request, "outputPath"))?;
    if optional_stat(&root)?.is_some_and(|stat| stat.is_file) {
        return Err(AutomationError::new(
            Code::IoAccess,
            "Extraction output must be a directory",
        ));
    }
    let mut extraction = Extraction {
        context,
        packs: Vec::new(),
        sources: Sources::default(),
        root: root.clone(),
        overwrite: flag(request, "overwrite"),
        keys_first: flag(request, "keysFirst"),
    };

    let mut pack_paths: Vec<String> = Vec::new();
    let mut loose: Vec<SourceFile> = Vec::new();
    let game_data = optional_text(request, "gameDataPath");
    if flag(request, "withVanilla") || game_data.is_some() {
        let discovered;
        let data_path = match game_data {
            Some(path) => path,
            None => {
                discovered = discover_game_folders(context)?.data_path;
                &discovered
            }
        };
        let data_path = context.policy.assert_read_path(data_path)?;
        let manifest_path = extraction
            .sources
            .protect(context, &join(&data_path, "manifest.txt"))?;
        let (_, manifest) = context.policy.read_file(&manifest_path)?;
        let manifest = String::from_utf8_lossy(&manifest);
        let names = parse_manifest_pack_names(&manifest);
        let listed = manifest_files(&manifest)?;
        let mut asked = HashSet::new();
        for requested in strings(request, "looseFiles") {
            let requested = lower(&normalize_internal_pack_path(requested)?);
            if !asked.insert(requested.clone()) {
                continue;
            }
            let Some(internal) = listed.get(&requested) else {
                return Err(AutomationError::with(
                    Code::Validation,
                    "Loose file is not listed in the game manifest",
                    object!("path" => &requested),
                ));
            };
            let path = internal
                .split('\\')
                .fold(data_path.clone(), |path, part| join(&path, part));
            let source = extraction.sources.protect(context, &path)?;
            if !contains_path(&data_path, &source) {
                return Err(AutomationError::with(
                    Code::IoAccess,
                    "Loose source escapes game data directory",
                    object!("path" => &source),
                ));
            }
            loose.push(SourceFile {
                origin: Origin::Loose { source },
                internal: internal.clone(),
            });
        }
        if names.is_empty() {
            return Err(AutomationError::with(
                Code::Validation,
                "No base game packs listed in manifest",
                object!("manifestPath" => &manifest_path),
            ));
        }
        let wanted = format!("local_{language}.pack");
        let locals: Vec<&String> = names.iter().filter(|n| is_local_pack(n)).collect();
        if !locals.is_empty() && !locals.iter().any(|n| n.to_lowercase() == wanted) {
            return Err(AutomationError::new(
                Code::Validation,
                format!("Manifest has no localization pack for {language}"),
            ));
        }
        for name in &names {
            let name = validate_manifest_pack_name(name)?;
            if is_local_pack(name) && name.to_lowercase() != wanted {
                continue;
            }
            pack_paths.push(join(&data_path, name));
        }
    }
    pack_paths.extend(strings(request, "packPaths").iter().map(|p| p.to_string()));

    // The load order, as indices into the opened packs.
    let mut order: Vec<usize> = Vec::new();
    let mut winners: Ordered<SourceFile> = Ordered::new();
    let mut selected_entries = 0usize;
    for input in &pack_paths {
        context.cancel.check()?;
        let canonical = context.policy.assert_read_path(input)?;
        // An explicitly repeated pack is moved to its final position in the load order.
        let id = match order
            .iter()
            .position(|id| extraction.packs[*id].path() == canonical)
        {
            Some(position) => order.remove(position),
            None => {
                extraction.sources.protect(context, &canonical)?;
                let pack = open_source_pack(context, &canonical)?;
                if Some(&identity(&snapshot(&canonical)?))
                    != extraction.sources.identities.get(&canonical)
                {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Pack changed while indexing",
                        object!("packPath" => &canonical),
                    ));
                }
                extraction.packs.push(pack);
                extraction.packs.len() - 1
            }
        };
        order.push(id);
        let mut seen = HashSet::new();
        for (index, entry) in extraction.packs[id].index().entries.iter().enumerate() {
            let internal = normalize_internal_pack_path(&entry.name)?;
            let key = lower(&internal);
            let chosen = folders.is_empty()
                || folders.iter().any(|folder| {
                    key.strip_prefix(folder.as_str())
                        .is_some_and(|rest| rest.starts_with('\\'))
                });
            if !chosen {
                continue;
            }
            if !seen.insert(key.clone()) {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Ambiguous duplicate packed path",
                    object!("packPath" => &canonical, "path" => &entry.name),
                ));
            }
            winners.set(
                key,
                SourceFile {
                    origin: Origin::Packed {
                        pack: id,
                        entry: index,
                    },
                    internal,
                },
            );
            selected_entries += 1;
        }
        extraction.progress("extract-index", order.len(), pack_paths.len(), None);
    }

    let explicit = strings(request, "packPaths")
        .iter()
        .map(|p| context.policy.assert_read_path(p))
        .collect::<Result<HashSet<_>>>()?;
    for file in loose {
        selected_entries += 1;
        let key = lower(&file.internal);
        // Explicit packs remain highest priority; selected loose vanilla files override vanilla packs.
        let kept = winners
            .get(&key)
            .and_then(SourceFile::pack)
            .is_some_and(|pack| explicit.contains(extraction.packs[pack].path()));
        if !kept {
            winners.set(key, file);
        }
    }

    // Each pack in load order, then the loose files; within one, the order of the winners.
    let mut grouped: HashMap<Option<usize>, Vec<&SourceFile>> = HashMap::new();
    for (_, file) in &winners.values {
        grouped.entry(file.pack()).or_default().push(file);
    }
    let groups: Vec<(Option<usize>, Vec<&SourceFile>)> = order
        .iter()
        .map(|id| Some(*id))
        .chain([None])
        .filter_map(|pack| grouped.remove(&pack).map(|files| (pack, files)))
        .collect();

    let export = text(request, "tableFormat") == "tsv";
    let mut skipped = Failures {
        failures: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut unsupported_tables = 0usize;
    // Final file names first, including the raw fallback, so conflicts are found before anything is published.
    let mut files: Vec<Planned> = Vec::new();
    let mut destinations: Ordered<String> = Ordered::new();
    for (pack, selected) in &groups {
        for batch in selected.chunks(BATCH_FILES) {
            context.cancel.check()?;
            // The table whose payload decides the format of each file, for those that have one.
            let tables: Vec<Option<String>> = batch
                .iter()
                .map(|file| {
                    let key = lower(&file.internal);
                    if !export || key.ends_with(".loc") {
                        return None;
                    }
                    parse_db_table_path(&key).map(|db| db.name.to_string())
                })
                .collect();
            let known: Vec<Option<Result<bool>>> = batch
                .par_iter()
                .zip(&tables)
                .map(|(file, table)| {
                    let table = table.as_deref()?;
                    bundled_schema()
                        .versions(table)
                        .is_some_and(|versions| !versions.is_empty())
                        .then(|| extraction.has_schema(file, table))
                })
                .collect();
            extraction.check_pack(*pack)?;
            for ((file, table), known) in batch.iter().zip(tables).zip(known) {
                context.cancel.check()?;
                let relative = file.internal.replace('\\', "/");
                if relative.split('/').any(unsafe_segment) {
                    return Err(AutomationError::with(
                        Code::Validation,
                        "Packed path cannot be extracted safely",
                        object!("path" => &file.internal),
                    ));
                }
                let mut as_tsv = export && lower(&file.internal).ends_with(".loc");
                if table.is_some() {
                    let supported = match known {
                        Some(Ok(supported)) => supported,
                        Some(Err(error)) => {
                            skipped.skip(&extraction, file, error)?;
                            continue;
                        }
                        None => false,
                    };
                    as_tsv = supported;
                    if !supported {
                        unsupported_tables += 1;
                        skipped.diagnostics.push(object!(
                            "code" => "EXTRACT_RAW_TABLE",
                            "severity" => "warning",
                            "path" => &file.internal,
                            "message" => "No matching table schema; extracted the original payload",
                        ));
                    }
                }
                let mut destination = relative
                    .split('/')
                    .fold(extraction.root.clone(), |path, part| join(&path, part));
                if as_tsv {
                    destination.push_str(".tsv");
                }
                let output = extraction.guard_destination(&destination)?;
                let key = lower(&output);
                if destinations.contains(&key) {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Extracted filenames collide",
                        object!("path" => &output),
                    ));
                }
                destinations.set(key, output.clone());
                files.push(Planned {
                    file: (*file).clone(),
                    output,
                    tsv: as_tsv,
                });
                if files.len() & 127 == 0 {
                    extraction.progress("extract-plan", files.len(), winners.values.len(), None);
                }
            }
        }
    }
    if let Some(report) = optional_text(request, "reportPath") {
        let report = context
            .policy
            .assert_output_distinct_from_sources(report, &extraction.sources.list)?;
        let stat = optional_stat(&report)?;
        if stat.is_some() && !extraction.overwrite {
            return Err(AutomationError::new(
                Code::Conflict,
                "Report already exists",
            ));
        }
        if stat.is_some_and(|stat| !stat.is_file) {
            return Err(AutomationError::new(
                Code::IoAccess,
                "Report must be a file",
            ));
        }
        if destinations.contains(&lower(&report)) {
            return Err(AutomationError::new(
                Code::Conflict,
                "Report aliases an extracted file",
            ));
        }
        destinations.set(lower(&report), report);
    }
    for (_, output) in &destinations.values {
        for parent in Path::new(output).ancestors().skip(1) {
            if parent.parent().is_some() && destinations.contains(&lower(&parent.to_string_lossy()))
            {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Extraction has conflicting file and directory paths",
                    object!("path" => output),
                ));
            }
        }
    }
    extraction.sources.check(context)?;

    let total = winners.values.len();
    let (mut extracted, mut tsv_files, mut bytes) = (0usize, 0usize, 0u64);
    let mut start = 0;
    while start < files.len() {
        context.cancel.check()?;
        let pack = files[start].file.pack();
        let mut end = start;
        let mut stored = 0u64;
        while end < files.len()
            && files[end].file.pack() == pack
            && end - start < BATCH_FILES
            && stored < BATCH_BYTES
        {
            if let Origin::Packed { pack, entry } = files[end].file.origin {
                stored += u64::from(extraction.packs[pack].entry(entry).file_size);
            }
            end += 1;
        }
        let batch = &files[start..end];
        let contents: Vec<Result<Vec<u8>>> = batch
            .par_iter()
            .map(|planned| extraction.content(planned))
            .collect();
        extraction.check_pack(pack)?;
        for (planned, content) in batch.iter().zip(contents) {
            context.cancel.check()?;
            let internal = &planned.file.internal;
            match content {
                Ok(payload) => {
                    extraction.publish(planned, &payload)?;
                    extracted += 1;
                    tsv_files += usize::from(planned.tsv);
                    bytes += payload.len() as u64;
                }
                Err(error) => skipped.skip(&extraction, &planned.file, error)?,
            }
            extraction.progress(
                "extract",
                extracted + skipped.failures.len(),
                total,
                Some(internal),
            );
        }
        start = end;
    }
    extraction.sources.check(context)?;

    let skipped_files = skipped.failures.len();
    let mut data = object!(
        "packPaths" => Value::strings(order.iter().map(|id| extraction.packs[*id].path())),
        "outputPath" => &root,
        "folders" => Value::strings(strings(request, "folders")),
        "looseFiles" => Value::strings(strings(request, "looseFiles")),
        "language" => language,
        "tableFormat" => text(request, "tableFormat"),
        "keysFirst" => extraction.keys_first,
        "extractedFiles" => extracted,
        "tsvFiles" => tsv_files,
        "rawFiles" => extracted - tsv_files,
        "unsupportedTables" => unsupported_tables,
        "skippedFiles" => skipped_files,
        "complete" => skipped_files == 0,
        "failures" => skipped.failures,
        "shadowedFiles" => selected_entries - total,
        "extractedBytes" => bytes,
    );
    if let Some(report) = optional_text(request, "reportPath") {
        let mut full = data.clone();
        full.set("diagnostics", skipped.diagnostics.clone());
        let body = format!("{}\n", full.to_json_pretty());
        let produce: Step<'_> = Box::new(|path: &Path| {
            std::fs::write(path, body.as_bytes())
                .map_err(|e| fs_error(&e, "open", &path.to_string_lossy()))
        });
        context.policy.with_atomic_output(
            AtomicOutput {
                output_path: report,
                overwrite: extraction.overwrite,
                source_paths: &extraction.sources.list,
            },
            produce,
            None,
        )?;
        data.set("reportPath", report);
    }
    Ok(Outcome {
        data,
        diagnostics: skipped.diagnostics,
    })
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn manifest_words_end_at_javascript_whitespace() {
        let files = manifest_files("a.txt\u{85}b 1\n").unwrap();
        assert!(files.contains_key("a.txt\u{85}b"), "{files:?}");
    }
}
