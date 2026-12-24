//! The selections of a subset, and the checks of the pack it writes.
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};

use whmm_core::json::JsonObject;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{PackWriteEntry, WriteData};

use crate::context::Context;
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::glob::Glob;
use crate::object;
use crate::ops::{strings, Ordered};
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::references::graph::Graph;
use crate::references::rows::{RowRef, Session};
use crate::references::store::Store;
use crate::references::{resolve_asset, Candidate, Status};
use crate::tables::parse_db_table_path;
use crate::value::Value;

#[derive(Clone)]
pub(super) struct SelectedFile {
    pub(super) candidate: Candidate,
    pub(super) reasons: Vec<String>,
    pub(super) shadowed: Vec<Value>,
}

#[derive(Clone)]
pub(super) struct SelectedRows {
    pub(super) candidate: Candidate,
    /// In the order the rows were selected.
    pub(super) rows: Vec<RowRef>,
    pub(super) indexes: HashSet<usize>,
}

impl SelectedRows {
    pub(super) fn new(row: &RowRef) -> Self {
        Self {
            candidate: row.file,
            rows: Vec::new(),
            indexes: HashSet::new(),
        }
    }
    pub(super) fn add(&mut self, row: &RowRef) {
        match self.indexes.insert(row.row_index) {
            true => self.rows.push(row.clone()),
            false => {
                if let Some(known) = self.rows.iter_mut().find(|r| r.row_index == row.row_index) {
                    *known = row.clone();
                }
            }
        }
    }
}

pub(super) fn add_reason(reasons: &mut Vec<String>, reason: &str) {
    if !reasons.iter().any(|known| known == reason) {
        reasons.push(reason.to_string());
    }
}

pub(super) fn canonical_absolute(value: &str) -> String {
    match cfg!(windows) {
        true => value.to_lowercase(),
        false => value.to_string(),
    }
}

pub(super) fn path_ext(value: &str) -> String {
    let lower = value.to_lowercase();
    for known in ["xml.material", "variantmeshdefinition", "rigid_model_v2"] {
        if lower.ends_with(&format!(".{known}")) {
            return known.to_string();
        }
    }
    let leaf = lower.rsplit('\\').next().unwrap_or_default();
    leaf.rsplit_once('.')
        .filter(|(_, extension)| {
            !extension.is_empty()
                && extension
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map_or_else(String::new, |(_, extension)| extension.to_string())
}

pub(super) fn is_db_path(value: &str) -> bool {
    parse_db_table_path(&pack_file_path_key(value)).is_some_and(|parsed| parsed.folder == "db")
}

pub(super) fn assert_safe_pattern(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if value.is_empty()
        || value.contains('\0')
        || value.starts_with('/')
        || value.starts_with('\\')
        || drive
    {
        return Err(AutomationError::invalid(format!(
            "Invalid packed path pattern: {}",
            Value::from(value).to_json()
        )));
    }
    let normalized = value.replace('\\', "/");
    if normalized.split('/').any(|segment| segment == "..") {
        return Err(AutomationError::invalid(format!(
            "Packed path pattern cannot contain parent segments: {value}"
        )));
    }
    Ok(normalized.to_lowercase())
}

/// The selectors of the request, matched against entry names.
pub(super) struct Selectors<'r> {
    pub(super) paths: Vec<&'r str>,
    pub(super) prefixes: Vec<&'r str>,
    pub(super) globs: Vec<&'r str>,
    pub(super) tables: Vec<&'r str>,
    /// Filled on first use, so that a bad selector is reported when the Node tools report it.
    pub(super) path_keys: Option<HashSet<String>>,
    pub(super) prefix_keys: Option<Vec<String>>,
    pub(super) patterns: Vec<Option<Glob>>,
}

impl<'r> Selectors<'r> {
    pub(super) fn new(request: &'r JsonObject) -> Self {
        let globs = strings(request, "globs");
        Self {
            paths: strings(request, "paths"),
            prefixes: strings(request, "prefixes"),
            patterns: globs.iter().map(|_| None).collect(),
            globs,
            tables: strings(request, "tableNames"),
            path_keys: None,
            prefix_keys: None,
        }
    }

    /// The reasons the entry of this key is selected; none when it is not.
    pub(super) fn reasons(&mut self, key: &str) -> Result<Vec<&'static str>> {
        let normalize = |value: &str| Ok(pack_file_path_key(&normalize_internal_pack_path(value)?));
        let path_keys = match &self.path_keys {
            Some(keys) => keys,
            None => {
                let keys: Result<HashSet<String>> =
                    self.paths.iter().map(|path| normalize(path)).collect();
                self.path_keys.insert(keys?)
            }
        };
        let mut reasons = Vec::new();
        if path_keys.contains(key) {
            reasons.push("path");
        }
        let prefix_keys = match &self.prefix_keys {
            Some(keys) => keys,
            None => {
                let keys: Result<Vec<String>> =
                    self.prefixes.iter().map(|path| normalize(path)).collect();
                self.prefix_keys.insert(keys?)
            }
        };
        if prefix_keys.iter().any(|prefix| {
            key.strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
        }) {
            reasons.push("prefix");
        }
        let slashed = key.replace('\\', "/");
        for (pattern, slot) in self.globs.iter().zip(&mut self.patterns) {
            let glob = match slot {
                Some(glob) => glob,
                None => slot.insert(Glob::new(&assert_safe_pattern(pattern)?)?),
            };
            if glob.matches(&slashed) {
                reasons.push("glob");
                break;
            }
        }
        if let Some(parsed) = parse_db_table_path(key).filter(|parsed| parsed.folder == "db") {
            if self.tables.iter().any(|table| {
                let table = table.to_lowercase();
                parsed.name.to_lowercase() == table.strip_prefix("db\\").unwrap_or(&table)
            }) {
                reasons.push("tableName");
            }
        }
        Ok(reasons)
    }
}

pub(super) struct Subset<'s, 'a> {
    pub(super) store: &'s Store<'a>,
    pub(super) source_keys: Vec<String>,
    pub(super) sources: HashSet<String>,
    pub(super) files: Ordered<SelectedFile>,
}

impl Subset<'_, '_> {
    pub(super) fn is_source(&self, path: &str) -> bool {
        self.sources.contains(&canonical_absolute(path))
    }

    /// `selectEffectiveSource`: the resolved path's key.
    pub(super) fn select(&mut self, packed_path: &str, reason: &str) -> Result<String> {
        let store = self.store;
        let resolved = resolve_asset(&store.env, packed_path, false)?;
        if resolved.status == Status::Missing {
            return Err(AutomationError::new(
                Code::Validation,
                format!("Selected packed file does not exist: {packed_path}"),
            ));
        }
        let winner = resolved
            .winner()
            .filter(|_| resolved.status == Status::Found);
        let Some(winner) = winner else {
            return Err(AutomationError::new(
                Code::Conflict,
                format!("Selected packed file path is ambiguous: {packed_path}"),
            ));
        };
        if !self.is_source(store.pack_path(winner)) {
            return Err(AutomationError::with(
                Code::Conflict,
                format!(
                    "Selected file {packed_path} is shadowed by a pack outside sourcePackPaths"
                ),
                object!(
                    "winner" => store.pack_path(winner),
                    "sourcePackPaths" => Value::strings(&self.source_keys),
                    "hint" => "Add the winning pack to sourcePackPaths or reorder the complete packPaths load list.",
                ),
            ));
        }
        let shadowed = resolved
            .shadowed()
            .map(|&c| {
                object!(
                    "packPath" => store.pack_path(c),
                    "entryPath" => store.entry_name(c),
                    "kind" => store.kind(c),
                )
            })
            .collect();
        let selected = self.files.entry(&resolved.key, || SelectedFile {
            candidate: winner,
            reasons: Vec::new(),
            shadowed: Vec::new(),
        });
        selected.candidate = winner;
        selected.shadowed = shadowed;
        add_reason(&mut selected.reasons, reason);
        Ok(resolved.key)
    }
}

/// The stored bytes of a range, as the chunks of the file.
pub(super) fn compare_ranges(
    context: &Context,
    a: (&str, u64),
    b: (&str, u64),
    size: u64,
) -> Result<bool> {
    let open = |(path, start): (&str, u64)| {
        let mut file = File::open(path).map_err(|e| fs_error(&e, "open", path))?;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| fs_error(&e, "read", path))?;
        Ok::<_, AutomationError>(file.take(size))
    };
    let (mut left, mut right) = (open(a)?, open(b)?);
    let mut first = vec![0u8; 1 << 16];
    let mut second = vec![0u8; 1 << 16];
    let mut done = 0u64;
    while done < size {
        context.cancel.check()?;
        let want = (size - done).min(first.len() as u64) as usize;
        left.read_exact(&mut first[..want])
            .map_err(|e| fs_error(&e, "read", a.0))?;
        right
            .read_exact(&mut second[..want])
            .map_err(|e| fs_error(&e, "read", b.0))?;
        if first[..want] != second[..want] {
            return Ok(false);
        }
        done += want as u64;
    }
    Ok(true)
}

/// What one written entry must hold.
pub(super) enum Expected {
    Source(Candidate),
    Bytes(usize),
}

pub(super) struct Lists {
    pub(super) external: Vec<Value>,
    pub(super) unresolved: Vec<Value>,
    pub(super) unsupported: Vec<Value>,
}

/// `Map` by `JSON.stringify`: each distinct item once, where it first was.
pub(super) fn deduplicate(items: &mut Vec<Value>) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.to_json()));
}

pub(super) fn part<'v>(value: &'v Value, key: &str) -> &'v Value {
    value.get(key).unwrap_or(&Value::Undefined)
}

pub(super) fn string(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::Str(text)) => text.clone(),
        _ => String::new(),
    }
}

pub(super) fn empty_graph(session: &Session) -> Graph {
    Graph {
        roots: Vec::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        diagnostics: session.diagnostics.clone(),
        complete: session.complete,
        hit_limit: false,
        coverage: object!(
            "nodes" => 0,
            "edges" => 0,
            "maxDepth" => 32,
            "maxNodes" => 10000,
            "maxEdges" => 50000,
            "hitLimit" => false,
        ),
        rows: Default::default(),
    }
}

/// The entry of `provider` for a path (`entriesByPath.get(key)?.[0]`).
pub(super) fn entry_of(store: &Store, provider: usize, key: &str) -> Option<Candidate> {
    store
        .env
        .assets
        .get(key)
        .iter()
        .find(|c| c.provider as usize == provider)
        .copied()
}

pub(super) fn assert_unique_entries(entries: &[PackWriteEntry]) -> Result<()> {
    let mut names = std::collections::HashMap::new();
    for entry in entries {
        if let Some(previous) = names.insert(pack_file_path_key(&entry.name), &entry.name) {
            return Err(AutomationError::with(
                Code::Conflict,
                format!(
                    "Subset output contains duplicate normalized path {}",
                    entry.name
                ),
                object!("previous" => previous, "name" => &entry.name),
            ));
        }
    }
    Ok(())
}

/// The written pack is reopened and every payload compared with where it came from.
pub(super) fn validate_output(
    context: &Context,
    store: &Store,
    path: &str,
    entries: &[PackWriteEntry],
    expected: &[Expected],
    dependencies: &[String],
    trailing: &[u8],
) -> Result<()> {
    let invalid = |message: String| AutomationError::new(Code::Validation, message);
    let written = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| AutomationError::new(Code::Internal, e.0))?;
    let index = written.index();
    if index.entries.len() != expected.len() {
        return Err(AutomationError::with(
            Code::Validation,
            "Subset output file count does not match the selected manifest",
            object!("expected" => expected.len(), "actual" => index.entries.len()),
        ));
    }
    if index.header.byte_mask & 0x40 != 0 {
        return Err(invalid(
            "Subset output unexpectedly retains the filename-hash flag".to_string(),
        ));
    }
    if index.trailing_bytes != trailing {
        return Err(invalid(
            "Subset output did not preserve source trailing bytes".to_string(),
        ));
    }
    if index.dependencies != dependencies {
        return Err(invalid(
            "Subset output dependency metadata does not match the manifest".to_string(),
        ));
    }
    let mut by_key: std::collections::HashMap<String, (usize, usize)> = Default::default();
    for (position, entry) in index.entries.iter().enumerate() {
        let found = by_key
            .entry(pack_file_path_key(&entry.name))
            .or_insert((0, position));
        found.0 += 1;
    }
    for item in expected {
        context.cancel.check()?;
        let name = match item {
            Expected::Source(c) => store.entry_name(*c),
            Expected::Bytes(at) => &entries[*at].name,
        };
        let Some(&(1, position)) = by_key.get(&pack_file_path_key(name)) else {
            return Err(invalid(format!("Subset output failed to reopen {name}")));
        };
        let entry = &index.entries[position];
        let size = u64::from(entry.file_size);
        let same = match item {
            Expected::Source(c) => {
                let pack = &store.provider(*c).pack;
                let source = &pack.index().entries[c.entry as usize];
                pack.check_unchanged("Pack changed since its index was read")?;
                if entry.file_size != source.file_size
                    || entry.is_compressed != source.is_compressed
                {
                    return Err(invalid(format!(
                        "Subset output did not preserve stored metadata for {name}"
                    )));
                }
                compare_ranges(
                    context,
                    (path, entry.start_pos),
                    (pack.path(), source.start_pos),
                    size,
                )?
            }
            Expected::Bytes(at) => match &entries[*at].data {
                WriteData::Buffer(bytes) => {
                    bytes.len() as u64 == size
                        && written.read_raw(position).is_ok_and(|read| &read == bytes)
                }
                WriteData::Source { .. } => false,
            },
        };
        if !same {
            return Err(invalid(format!("Subset output payload changed for {name}")));
        }
    }
    Ok(())
}
