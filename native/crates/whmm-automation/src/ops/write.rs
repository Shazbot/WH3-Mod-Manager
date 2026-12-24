//! `pack_create`, `pack_write_files` and `pack_clone`, and what the operations that write a pack share.
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;

use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackError, PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
use whmm_core::xml_check::{validate, ValidateOutcome};

use super::{flag, optional_text, report, text, Outcome};
use crate::context::Context;
use crate::error::{fs_error, fs_error2, AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{open_source_pack, read_payload};
use crate::policy::{normalize_internal_pack_path, pack_file_path_key, AtomicOutput, Step};
use crate::tables::{load_packed_table, parse_db_table_path};
use crate::value::Value;

const CHANGED: &str = "Pack changed since its index was read";

fn internal(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Internal, message)
}

/// An error of the pack writer, which carries only its text.
fn writer_error(error: PackError) -> AutomationError {
    let code = match error.0.starts_with("ENOENT:") {
        true => Code::IoAccess,
        false => Code::Internal,
    };
    AutomationError::new(code, error.0)
}

/// `withAtomicOutput` around a pack writer.
pub(super) fn publish_pack(
    context: &Context,
    output: &str,
    overwrite: bool,
    sources: &[String],
    produce: impl FnOnce(&str) -> std::result::Result<(), PackError>,
    validate: impl FnOnce(&str) -> Result<()>,
) -> Result<String> {
    let produce: Step<'_> =
        Box::new(move |path: &Path| produce(&path.to_string_lossy()).map_err(writer_error));
    let validate: Step<'_> = Box::new(move |path: &Path| validate(&path.to_string_lossy()));
    context.policy.with_atomic_output(
        AtomicOutput {
            output_path: output,
            overwrite,
            source_paths: sources,
        },
        produce,
        Some(validate),
    )
}

/// `assertUniqueInternalPaths`.
pub(super) fn assert_unique_internal_paths<'a>(
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let mut seen = HashSet::new();
    for input in paths {
        let normalized = normalize_internal_pack_path(input)?;
        if !seen.insert(pack_file_path_key(&normalized)) {
            return Err(AutomationError::new(
                Code::Conflict,
                format!("Duplicate packed-file path: {input}"),
            ));
        }
    }
    Ok(())
}

fn diagnostic(code: &str, message: &str, path: &str) -> Value {
    object!("code" => code, "message" => message, "severity" => "warning", "path" => path)
}

pub(super) fn is_xml(name: &str) -> bool {
    [
        ".xml",
        ".variantmeshdefinition",
        ".wsmodel",
        ".xml.material",
    ]
    .iter()
    .any(|extension| name.ends_with(extension))
}

fn is_db_table_path(name: &str) -> bool {
    normalize_internal_pack_path(name)
        .is_ok_and(|path| parse_db_table_path(&path.to_lowercase()).is_some())
}

/// `XMLValidator.validate`'s result for a document that is not valid XML.
pub(super) fn xml_error(bytes: &[u8]) -> Option<Value> {
    let units = whmm_search::units::decode_packed_text(bytes);
    let ValidateOutcome::Invalid(error) = validate(&units, false) else {
        return None;
    };
    let mut details = object!(
        "code" => error.code,
        "msg" => Value::utf16(&error.msg),
        "line" => error.line,
    );
    if let Some(column) = error.col {
        details.set("col", column);
    }
    Some(object!("err" => details))
}

/// `parseChangedPayloads`: the written entries are read back and checked. The result is the warnings.
fn check_payloads(context: &Context, path: &str, changed: &[String]) -> Result<Vec<Value>> {
    let written = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| internal(e.0))?;
    let changed: HashSet<String> = changed.iter().map(|n| pack_file_path_key(n)).collect();
    let mut diagnostics = Vec::new();
    for (index, entry) in written.index().entries.iter().enumerate() {
        context.cancel.check()?;
        if !changed.contains(&pack_file_path_key(&entry.name)) {
            continue;
        }
        let bytes = read_payload(context, &written, index)?;
        let lower = entry.name.to_lowercase();
        if is_xml(&lower) {
            if let Some(details) = xml_error(&bytes) {
                return Err(AutomationError::with(
                    Code::Validation,
                    format!("Invalid XML in {}", entry.name),
                    details,
                ));
            }
        }
        if lower.ends_with(".loc") || is_db_table_path(&entry.name) {
            match load_packed_table(&entry.name, &bytes) {
                Ok(_) => {}
                Err(error) if error.code == Code::Unsupported => diagnostics.push(diagnostic(
                    "UNSUPPORTED_TABLE_SCHEMA",
                    &error.message,
                    &entry.name,
                )),
                Err(error) => return Err(error),
            }
        }
    }
    Ok(diagnostics)
}

fn complete(diagnostics: &[Value]) -> bool {
    !diagnostics
        .iter()
        .any(|d| d.get("code") == Some(&Value::from("UNSUPPORTED_TABLE_SCHEMA")))
}

fn files(request: &JsonObject) -> Vec<&JsonObject> {
    match request.get("files") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|item| match item {
                Json::Obj(object) => Some(object),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `loadSourceBytes`: the text of the request or the bytes of a loose file, whose path joins `sources`.
fn source_bytes(
    context: &Context,
    file: &JsonObject,
    sources: &mut Vec<String>,
) -> Result<Vec<u8>> {
    match (
        optional_text(file, "text"),
        optional_text(file, "sourcePath"),
    ) {
        (Some(text), None) => Ok(text.as_bytes().to_vec()),
        (None, Some(path)) => {
            let (canonical, bytes) = context.policy.read_file(path)?;
            sources.push(canonical);
            Ok(bytes)
        }
        _ => Err(AutomationError::invalid(
            "Provide exactly one of text or sourcePath",
        )),
    }
}

pub(super) fn create(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let files = files(request);
    assert_unique_internal_paths(files.iter().map(|f| text(f, "path")))?;
    let mut sources = Vec::new();
    let mut entries = Vec::with_capacity(files.len());
    for file in &files {
        context.cancel.check()?;
        let name = normalize_internal_pack_path(text(file, "path"))?;
        let bytes = source_bytes(context, file, &mut sources)?;
        entries.push(PackWriteEntry::buffer(name, bytes, false));
    }
    let dependencies: Vec<String> = match request.get("dependencies") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let pack_type = text(request, "packType");
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: if pack_type == "movie" { 4 } else { 3 },
        ref_file_count: 0,
        header_buffer: [0xff, 0xff, 0xff, 0x7f],
        dependencies: dependencies.clone(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let mut diagnostics = Vec::new();
    let published = publish_pack(
        context,
        text(request, "outputPath"),
        flag(request, "overwrite"),
        &sources,
        |path| write_raw_pack(path, &entries, &metadata),
        |path| {
            diagnostics = check_payloads(context, path, &names)?;
            Ok(())
        },
    )?;
    let mut data = object!(
        "outputPath" => &published,
        "packType" => pack_type,
        "fileCount" => entries.len(),
        "dependencies" => Value::strings(&dependencies),
        "validationComplete" => complete(&diagnostics),
    );
    // The published pack is left out: the report need not read it, and the write root need not be a read root.
    if let Some(path) = report(context, request, &sources, &data)? {
        data.set("reportPath", path);
    }
    Ok(Outcome { data, diagnostics })
}

pub(super) fn write_files(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_source_pack(context, text(request, "packPath"))?;
    let index = pack.index();
    let files = files(request);
    let mut sources = vec![pack.path().to_string()];
    let change_paths = files
        .iter()
        .map(|f| normalize_internal_pack_path(text(f, "path")))
        .collect::<Result<Vec<_>>>()?;
    assert_unique_internal_paths(change_paths.iter().map(String::as_str))?;

    // Entries by key: how many, and the last of them.
    let keys: Vec<String> = index
        .entries
        .iter()
        .map(|e| pack_file_path_key(&e.name))
        .collect();
    let mut by_key: HashMap<&str, (usize, usize)> = HashMap::new();
    for (position, key) in keys.iter().enumerate() {
        let found = by_key.entry(key).or_insert((0, position));
        *found = (found.0 + 1, position);
    }
    let changed_keys: HashSet<String> =
        change_paths.iter().map(|p| pack_file_path_key(p)).collect();
    for file in &files {
        context.cancel.check()?;
        let (op, path) = (text(file, "op"), text(file, "path"));
        let key = pack_file_path_key(path);
        // Only the entries some change names are counted.
        let existing = match changed_keys.contains(&key) {
            true => by_key.get(key.as_str()).map_or(0, |found| found.0),
            false => 0,
        };
        if op == "add" && existing > 0 {
            return Err(AutomationError::new(
                Code::Conflict,
                format!("Packed file already exists: {path}"),
            ));
        }
        if op != "add" && existing != 1 {
            return Err(AutomationError::new(
                match existing > 1 {
                    true => Code::Conflict,
                    false => Code::Validation,
                },
                format!("{op} requires exactly one existing packed file: {path}"),
            ));
        }
    }

    let mut additions = Vec::new();
    let mut changed_names = Vec::new();
    for file in &files {
        context.cancel.check()?;
        let (op, path) = (text(file, "op"), text(file, "path"));
        if op == "remove" {
            continue;
        }
        let bytes = source_bytes(context, file, &mut sources)?;
        let key = pack_file_path_key(path);
        let previous = by_key
            .get(key.as_str())
            .map(|found| &index.entries[found.1]);
        if op == "replace" && previous.is_none() {
            return Err(AutomationError::new(
                Code::Validation,
                format!("Packed file does not exist: {path}"),
            ));
        }
        if op == "add" && index.header.byte_mask & whmm_core::pack::PFH_FILENAME_HASH_MASK != 0 {
            return Err(AutomationError::new(
                Code::Unsupported,
                "Adding files to a filename-hashed pack requires a supported hash generator",
            ));
        }
        let name = match previous {
            Some(entry) => entry.name.clone(),
            None => normalize_internal_pack_path(path)?,
        };
        changed_names.push(name.clone());
        let mut addition = PackWriteEntry::buffer(name, bytes, false);
        addition.file_name_hash = previous.and_then(|entry| entry.file_name_hash);
        additions.push(addition);
    }
    let removed: HashSet<String> = files
        .iter()
        .filter(|f| matches!(text(f, "op"), "remove" | "replace"))
        .map(|f| pack_file_path_key(text(f, "path")))
        .collect();
    let mut entries: Vec<PackWriteEntry> = (0..index.entries.len())
        .filter(|i| !removed.contains(&keys[*i]))
        .map(|i| PackWriteEntry::from_index_entry(index, i))
        .collect();
    entries.extend(additions);
    assert_unique_internal_paths(entries.iter().map(|e| e.name.as_str()))?;

    let metadata = PackWriteMetadata::from_index(index);
    let mut diagnostics = Vec::new();
    let published = publish_pack(
        context,
        text(request, "outputPath"),
        flag(request, "overwrite"),
        &sources,
        |path| write_raw_pack(path, &entries, &metadata),
        |path| {
            diagnostics = check_payloads(context, path, &changed_names)?;
            pack.check_unchanged(CHANGED)
        },
    )?;
    let counted = |op: &str| files.iter().filter(|f| text(f, "op") == op).count();
    let mut data = object!(
        "inputPath" => pack.path(),
        "outputPath" => &published,
        "added" => counted("add"),
        "replaced" => counted("replace"),
        "removed" => counted("remove"),
        "validationComplete" => complete(&diagnostics),
    );
    // The published pack is left out: the report need not read it, and the write root need not be a read root.
    if let Some(path) = report(context, request, &sources, &data)? {
        data.set("reportPath", path);
    }
    Ok(Outcome { data, diagnostics })
}

fn hash_file(context: &Context, path: &str) -> Result<String> {
    let mut file = std::fs::File::open(path).map_err(|e| fs_error(&e, "open", path))?;
    let mut hash = whmm_core::sha256::Sha256Hasher::new();
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        context.cancel.check()?;
        match file.read(&mut chunk) {
            Ok(0) => return Ok(hash.finalize_hex()),
            Ok(read) => hash.update(&chunk[..read]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(fs_error(&e, "read", path)),
        }
    }
}

pub(super) fn clone(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_source_pack(context, text(request, "packPath"))?;
    let source = pack.path().to_string();
    let source_hash = flag(request, "verifySha256")
        .then(|| hash_file(context, &source))
        .transpose()?;
    let sources = [source.clone()];
    let produce: Step<'_> = Box::new(|path: &Path| {
        std::fs::copy(&source, path)
            .map(|_| ())
            .map_err(|e| fs_error2(&e, "copyfile", &source, &path.to_string_lossy()))
    });
    let validate: Step<'_> = Box::new(|path: &Path| {
        PackReader::open(
            &path.to_string_lossy(),
            PackGame::Wh3,
            DEFAULT_MAX_INDEX_BYTES,
        )
        .map_err(|e| internal(e.0))?;
        if let Some(expected) = &source_hash {
            if *expected != hash_file(context, &path.to_string_lossy())? {
                return Err(AutomationError::new(
                    Code::Validation,
                    "Cloned pack SHA256 does not match source",
                ));
            }
        }
        pack.check_unchanged(CHANGED)
    });
    let published = context.policy.with_atomic_output(
        AtomicOutput {
            output_path: text(request, "outputPath"),
            overwrite: flag(request, "overwrite"),
            source_paths: &sources,
        },
        produce,
        Some(validate),
    )?;
    let mut data = object!("inputPath" => &source, "outputPath" => &published);
    if let Some(hash) = &source_hash {
        data.set("sha256", hash);
    }
    if let Some(path) = report(context, request, std::slice::from_ref(&source), &data)? {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: Vec::new(),
    })
}
