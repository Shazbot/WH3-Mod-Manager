//! `extractVisualsFilesToDirectory` on Rust (S17-1c): writes files (optionally with everything they reference) from the
//! session's packs into a folder. The adapter keeps the directory dialog and passes the chosen folder.
//!
//! Same order of checks, strings, dedupe, commontextures rule, flat collision rule and output-path rule as the
//! TypeScript handler. Differences, all documented: priority is the session's (D-PRIORITY, first sorted mod wins),
//! unreadable packs are skipped (D-UNREADABLE), a short or failed payload read skips that one file with its error
//! (the TypeScript wrote whatever `readSync` left in the buffer), and OS error wording is Rust's, not Node's. In the
//! folder layout two names that differ only in case overwrite each other on a case-insensitive disk and both count as
//! written, as before. Nothing is retained after the call.
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;
use whmm_core::js::lower;
use whmm_features::visuals::dependencies::{
    collect_visual_dependency_closure, get_supported_visual_dependency_extension, normalize_pack_file_path_key,
    ResolvedVisualDependency, SupportedExtension,
};
use whmm_features::visuals::files::decode_packed_file_text;

use super::resolve::{Found, PackIndex};
use super::VisualsSession;
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

const EXPIRED: &str = "Visuals session expired or missing";
/// Writes in flight at once.
const MAX_CONCURRENT_WRITES: usize = 8;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsExtractArgs {
    pub session_id: String,
    /// The folder to write into (the adapter's dialog result); empty or absent is "No output directory selected".
    #[serde(default)]
    #[specta(optional)]
    pub output_directory: Option<String>,
    /// The files to extract (an array of strings; anything else answers "No files to extract").
    #[serde(default)]
    #[specta(optional, type = Unknown)]
    pub file_paths: Option<serde_json::Value>,
    /// Default true: keep the pack's folders. False writes every file flat into the folder.
    #[serde(default)]
    #[specta(optional)]
    pub preserve_folders: Option<bool>,
    /// Tried first when it is exactly one of the session's pack paths.
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub exclude_common_textures: Option<bool>,
    /// Also extract every file the one root file references, transitively.
    #[serde(default)]
    #[specta(optional)]
    pub recursive: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsExtractSkipped {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsExtractResult {
    pub success: bool,
    #[specta(type = f64)]
    pub written_count: usize,
    pub skipped: Vec<VisualsExtractSkipped>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

fn failure(
    written_count: usize,
    skipped: Vec<VisualsExtractSkipped>,
    error: impl Into<String>,
) -> VisualsExtractResult {
    VisualsExtractResult { success: false, written_count, skipped, error: Some(error.into()) }
}

// ---------------------------------------------------------------------------------------------------------------
// Pure rules

/// Removes `.` and resolves `..` lexically, like `path.resolve` after the join (the path is absolute here).
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir | Component::Prefix(_)) | None) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `resolveExportOutputPath`: slashes to `/`, leading slashes stripped, any `..` substring rejected (also `a..b`), then
/// the result must be the base itself or below it.
pub(crate) fn resolve_export_output_path(base_directory: &str, relative_path: &str) -> Option<PathBuf> {
    let base = clean(&std::path::absolute(base_directory).ok()?);
    let relative = relative_path.replace('\\', "/");
    let relative = relative.trim_start_matches('/');
    if relative.contains("..") {
        return None;
    }
    let output = clean(&base.join(relative));
    (output == base || output.starts_with(&base)).then_some(output)
}

/// `/(?:^|[\\/])commontextures(?:[\\/]|$)/i`: a path segment named `commontextures`.
pub(crate) fn in_commontextures(file_name: &str) -> bool {
    file_name.split(['\\', '/']).any(|segment| segment.eq_ignore_ascii_case("commontextures"))
}

/// `nodePath.posix.basename(name.replaceAll("\\", "/"))`.
fn flat_name(file_name: &str) -> String {
    let normalized = file_name.replace('\\', "/");
    normalized.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

fn pack_key(pack_path: &str) -> String {
    lower(&pack_path.replace('\\', "/"))
}

/// The requested paths deduplicated by key like `new Map(entries)`: the first position, the last spelling.
fn unique_requested_paths(paths: &[String]) -> Vec<String> {
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut unique: Vec<String> = Vec::new();
    for path in paths {
        let key = normalize_pack_file_path_key(path);
        if key.is_empty() {
            continue;
        }
        match positions.get(&key) {
            Some(&at) => unique[at] = path.clone(),
            None => {
                positions.insert(key, unique.len());
                unique.push(path.clone());
            }
        }
    }
    unique
}

// ---------------------------------------------------------------------------------------------------------------
// The extraction

struct Target {
    requested_path: String,
    entry: usize,
    output_path: PathBuf,
}

struct Group {
    pack: Arc<PackIndex>,
    files: Vec<Target>,
}

/// Reads and writes one pack's files. Payloads are read one after the other (a failed or short read skips that file
/// with the error, writing nothing); the writes of a batch run together, so no more than [`MAX_CONCURRENT_WRITES`] are
/// in flight.
fn write_group(
    group: &Group,
    written_count: &mut usize,
    skipped: &mut Vec<VisualsExtractSkipped>,
    errors: &mut Vec<String>,
) {
    for batch in group.files.chunks(MAX_CONCURRENT_WRITES) {
        let mut pending: Vec<(&Target, Vec<u8>)> = Vec::with_capacity(batch.len());
        for target in batch {
            match group.pack.read(target.entry) {
                Ok(bytes) => pending.push((target, bytes)),
                Err(message) => {
                    skipped.push(VisualsExtractSkipped { name: target.requested_path.clone(), reason: message })
                }
            }
        }
        let results: Vec<std::io::Result<()>> = std::thread::scope(|scope| {
            let handles: Vec<_> = pending
                .iter()
                .map(|(target, bytes)| scope.spawn(move || std::fs::write(&target.output_path, bytes)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_else(|_| Err(std::io::Error::other("write thread panicked"))))
                .collect()
        });
        for ((target, _), result) in pending.iter().zip(results) {
            match result {
                Ok(()) => *written_count += 1,
                Err(e) => errors.push(format!("{}: {e}", target.requested_path)),
            }
        }
    }
}

fn extract(session: &Arc<VisualsSession>, args: &VisualsExtractArgs, files: Vec<String>) -> VisualsExtractResult {
    let mut skipped: Vec<VisualsExtractSkipped> = Vec::new();
    let mut written_count = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let output_directory = args.output_directory.as_deref().unwrap_or("");
    let preserve_folders = args.preserve_folders.unwrap_or(true);
    let preferred = args.preferred_pack_path.as_deref();
    let recursive = args.recursive == Some(true);
    let skip = |skipped: &mut Vec<VisualsExtractSkipped>, name: &str, reason: String| {
        skipped.push(VisualsExtractSkipped { name: name.to_string(), reason })
    };

    let mut resolved_in_closure: HashMap<String, Found> = HashMap::new();
    let mut paths_to_extract = files.clone();
    if recursive {
        let started = Instant::now();
        let mut text_cache: HashMap<String, Option<String>> = HashMap::new();
        let closure = collect_visual_dependency_closure(&files[0], |requested_path| {
            let requested_extension = get_supported_visual_dependency_extension(requested_path);
            let resolved = session.resolve(
                requested_path,
                requested_extension == Some(SupportedExtension::VariantMeshDefinition),
                preferred,
            );
            let found = resolved.found?;
            resolved_in_closure.insert(normalize_pack_file_path_key(&found.file_name), found.clone());
            let text = if matches!(
                get_supported_visual_dependency_extension(&found.file_name),
                Some(
                    SupportedExtension::VariantMeshDefinition
                        | SupportedExtension::WsModel
                        | SupportedExtension::XmlMaterial
                )
            ) {
                let cache_key =
                    format!("{}|{}", pack_key(&found.pack_path), normalize_pack_file_path_key(&found.file_name));
                text_cache
                    .entry(cache_key)
                    .or_insert_with(|| match session.read_found(&found) {
                        Ok(bytes) => Some(decode_packed_file_text(&bytes)),
                        // the write phase reports the same failure for the file itself
                        Err(message) => {
                            session.record(&found.pack_path, &format!("cannot read {}: {message}", found.file_name));
                            None
                        }
                    })
                    .clone()
            } else {
                None
            };
            Some(ResolvedVisualDependency { resolved_path: found.file_name, text })
        });
        log::info!(
            "[Visuals isolated] resolved {} supported file(s) from {} in {:.0}ms",
            closure.paths.len(),
            files[0],
            started.elapsed().as_secs_f64() * 1000.0
        );
        paths_to_extract = closure.paths;
        for name in closure.missing {
            skip(&mut skipped, &name, "Referenced file was not found in the visuals packs".to_string());
        }
        if paths_to_extract.is_empty() {
            return failure(written_count, skipped, "No supported Visuals files were resolved from the root file");
        }
    }

    let mut groups: Vec<(String, Group)> = Vec::new();
    let mut output_directories: Vec<PathBuf> = Vec::new();
    let mut flat_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for requested_path in unique_requested_paths(&paths_to_extract) {
        let found = if recursive {
            resolved_in_closure.get(&normalize_pack_file_path_key(&requested_path)).cloned()
        } else {
            None
        };
        let found = found.or_else(|| session.resolve(&requested_path, false, preferred).found);
        let Some(found) = found else {
            skip(&mut skipped, &requested_path, "File was not found in the visuals packs".to_string());
            continue;
        };
        if args.exclude_common_textures == Some(true) && in_commontextures(&found.file_name) {
            skip(&mut skipped, &requested_path, "Commontextures file excluded".to_string());
            continue;
        }
        if !preserve_folders {
            let name = flat_name(&found.file_name);
            if !flat_names.insert(lower(&name)) {
                skip(&mut skipped, &requested_path, format!("Flat extraction name collision: {name}"));
                continue;
            }
        }
        let relative = if preserve_folders { found.file_name.replace('\\', "/") } else { flat_name(&found.file_name) };
        let Some(output_path) = resolve_export_output_path(output_directory, &relative) else {
            skip(&mut skipped, &requested_path, "Invalid output path".to_string());
            continue;
        };
        if let Some(directory) = output_path.parent() {
            if !output_directories.iter().any(|known| known == directory) {
                output_directories.push(directory.to_path_buf());
            }
        }
        let key = pack_key(&found.pack_path);
        let target = Target { requested_path, entry: found.entry, output_path };
        match groups.iter_mut().find(|(known, _)| *known == key) {
            Some((_, group)) => group.files.push(target),
            None => groups.push((key, Group { pack: found.pack.clone(), files: vec![target] })),
        }
    }

    let started = Instant::now();
    for directory in &output_directories {
        if let Err(e) = std::fs::create_dir_all(directory) {
            errors.push(e.to_string());
        }
    }
    for (_, group) in &groups {
        write_group(group, &mut written_count, &mut skipped, &mut errors);
    }
    if recursive {
        log::info!(
            "[Visuals isolated] wrote {} file(s) from {} pack(s) in {:.0}ms",
            written_count,
            groups.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    if errors.is_empty() {
        VisualsExtractResult { success: true, written_count, skipped, error: None }
    } else {
        failure(written_count, skipped, errors.join("\n"))
    }
}

/// `extractVisualsFilesToDirectory`: the checks in the handler's order, then [`extract`].
#[specta::specta]
pub async fn visuals_extract(
    ctx: CommandContext,
    args: VisualsExtractArgs,
) -> Result<VisualsExtractResult, CommandError> {
    let Some(session) = ctx.backend().shared.visuals_sessions.get(&args.session_id) else {
        return Ok(failure(0, Vec::new(), EXPIRED));
    };
    if args.output_directory.as_deref().unwrap_or("").is_empty() {
        return Ok(failure(0, Vec::new(), "No output directory selected"));
    }
    let files: Option<Vec<String>> = match args.file_paths.as_ref() {
        // an element that is not a string makes the TypeScript throw while normalizing it
        Some(serde_json::Value::Array(items)) if !items.is_empty() => {
            items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()
        }
        _ => return Ok(failure(0, Vec::new(), "No files to extract")),
    };
    let Some(files) = files else {
        return Ok(failure(0, Vec::new(), "Failed to extract Visuals files"));
    };
    if args.recursive == Some(true) && files.len() != 1 {
        return Ok(failure(0, Vec::new(), "Recursive Visuals extraction requires exactly one root file"));
    }
    ctx.backend().spawn_heavy(move || extract(&session, &args, files)).await
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn commands() -> Vec<Command> {
    collect_commands![visuals_extract]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_path_rejects_every_dot_dot_and_anything_outside_the_base() {
        let base = std::env::temp_dir().join("whmm-extract-base");
        let base = base.to_string_lossy().into_owned();
        let ok = |relative: &str| resolve_export_output_path(&base, relative);
        assert_eq!(ok("a/b.dds").unwrap(), Path::new(&base).join("a").join("b.dds"));
        // backslashes and a leading slash (several) are normalized
        assert_eq!(ok("\\a\\b.dds").unwrap(), Path::new(&base).join("a").join("b.dds"));
        assert_eq!(ok("///a/b.dds").unwrap(), Path::new(&base).join("a").join("b.dds"));
        assert_eq!(ok("a//./b.dds").unwrap(), Path::new(&base).join("a").join("b.dds"));
        // any ".." substring, also inside a name
        assert!(ok("../x.dds").is_none());
        assert!(ok("a/../x.dds").is_none());
        assert!(ok("a..b.dds").is_none());
        assert!(ok("a\\..\\x.dds").is_none());
        // the base itself is allowed, a sibling with the base as a string prefix is not reachable
        assert_eq!(ok("").unwrap(), Path::new(&base));
        // a base that spells ".." itself is resolved first
        let spelled = format!("{base}{}x{}..", std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
        assert_eq!(resolve_export_output_path(&spelled, "f.dds").unwrap(), Path::new(&base).join("f.dds"));
    }

    #[cfg(windows)]
    #[test]
    fn output_path_rejects_a_drive_letter_escape() {
        assert!(resolve_export_output_path("C:\\out", "D:/evil.dds").is_none());
    }

    #[test]
    fn commontextures_is_a_whole_segment_case_insensitively() {
        assert!(in_commontextures("variantmeshes\\wm_tex\\commontextures\\a.dds"));
        assert!(in_commontextures("CommonTextures/a.dds"));
        assert!(in_commontextures("a\\commontextures"));
        assert!(!in_commontextures("a\\commontextures2\\a.dds"));
        assert!(!in_commontextures("a\\xcommontextures\\a.dds"));
        assert!(!in_commontextures("a\\commontextures.dds"));
    }

    #[test]
    fn flat_names_take_the_last_segment() {
        assert_eq!(flat_name("a\\b\\C.dds"), "C.dds");
        assert_eq!(flat_name("C.dds"), "C.dds");
        assert_eq!(flat_name("a/b/C.dds"), "C.dds");
    }

    #[test]
    fn duplicates_keep_the_first_position_and_the_last_spelling() {
        let paths: Vec<String> = ["A\\x.dds", "", "b.dds", "a\\X.DDS", "  "].iter().map(|s| s.to_string()).collect();
        // "  " normalizes to the empty key and is dropped like "" is
        assert_eq!(unique_requested_paths(&paths), ["a\\X.DDS", "b.dds"]);
    }

    fn pack_with(dir: &Path, name: &str, entries: &[(&str, &[u8])]) -> String {
        // the header the session tests use: PFH5, no compression, an index of `name\0` records
        let mut index = Vec::new();
        for (entry, payload) in entries {
            index.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(entry.as_bytes());
            index.push(0);
        }
        let mut out = b"PFH5".to_vec();
        for n in [3u32, 0, 0, entries.len() as u32, index.len() as u32] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for (_, payload) in entries {
            out.extend_from_slice(payload);
        }
        let path = dir.join(name);
        std::fs::write(&path, out).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// A pack that opens fine can still be cut short before a payload is read (the file shrank in between). The
    /// TypeScript ignored `readSync`'s count and wrote garbage; here the file is skipped with the error.
    #[test]
    fn a_short_read_is_a_skip_with_the_error_and_nothing_is_written() {
        let dir = std::env::temp_dir().join(format!("whmm-extract-short-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pack = pack_with(&dir, "m.pack", &[("a\\ok.dds", b"0123456789"), ("a\\cut.dds", b"abcdefghijklmnopqrst")]);
        let session = VisualsSession::new(
            "s".into(),
            whmm_core::pack::PackGame::from_id("wh3").unwrap(),
            Vec::new(),
            vec![pack.clone()],
            String::new(),
            String::new(),
        );
        let target = |name: &str, out: &str| {
            let found = session.resolve(name, false, None).found.unwrap();
            (
                found.pack.clone(),
                Target { requested_path: name.to_string(), entry: found.entry, output_path: dir.join(out) },
            )
        };
        let (pack_index, ok) = target("a\\ok.dds", "ok.dds");
        let (_, cut) = target("a\\cut.dds", "cut.dds");
        // the file loses its last five bytes after the index was read
        let length = std::fs::metadata(&pack).unwrap().len();
        std::fs::OpenOptions::new().write(true).open(&pack).unwrap().set_len(length - 5).unwrap();
        let group = Group { pack: pack_index, files: vec![ok, cut] };
        let (mut written, mut skipped, mut errors) = (0, Vec::new(), Vec::new());
        write_group(&group, &mut written, &mut skipped, &mut errors);
        assert_eq!(written, 1);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].name, "a\\cut.dds");
        assert!(!skipped[0].reason.is_empty());
        assert_eq!(std::fs::read(dir.join("ok.dds")).unwrap(), b"0123456789");
        assert!(!dir.join("cut.dds").exists(), "no garbage file is written");
        // more files than the write limit still all land
        let many: Vec<Target> = (0..20)
            .map(|i| Target {
                requested_path: format!("f{i}"),
                entry: group.files[0].entry,
                output_path: dir.join(format!("many{i}.bin")),
            })
            .collect();
        let group = Group { pack: group.pack.clone(), files: many };
        let (mut written, mut skipped, mut errors) = (0, Vec::new(), Vec::new());
        write_group(&group, &mut written, &mut skipped, &mut errors);
        assert_eq!((written, skipped.len(), errors.len()), (20, 0, 0));
        // a write that fails is an error line `<requestedPath>: <message>`
        let bad = Group {
            pack: group.pack.clone(),
            files: vec![Target {
                requested_path: "w".into(),
                entry: 0,
                output_path: dir.join("missing_dir").join("x"),
            }],
        };
        let (mut written, mut skipped, mut errors) = (0, Vec::new(), Vec::new());
        write_group(&bad, &mut written, &mut skipped, &mut errors);
        assert_eq!((written, skipped.len()), (0, 0));
        assert!(errors[0].starts_with("w: "), "{errors:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
