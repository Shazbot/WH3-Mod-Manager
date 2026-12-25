//! `writeNativePatchLaunchFiles`, `toWinePath` and `ensureHelperInAppData` of `launch.ts`.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use whmm_core::json::Json;

use super::{node_fs_error, LaunchFiles, Platform, MANAGER_ACTIVATION_TIMEOUT_MS};
use crate::compose::package_id;
use crate::hashing::{sha256_hex, Sha256};
use crate::jsx::{get, text};
use crate::plan::{clean_undefined, NativePatchLaunchPlan};
use crate::template::UNDEFINED;

/// The components of a path after its prefix, with `.` and `..` resolved (`path.resolve` / `path.normalize`).
fn normalize_components(rest: &str, separators: &[char]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for part in rest.split(|ch| separators.contains(&ch)) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    parts
}

/// `path.resolve(path)` of the host: an absolute, normalised path, without a trailing separator. Windows hosts use
/// `\` and drive letters, other hosts `/`.
pub fn node_path_resolve(path: &str) -> String {
    #[cfg(windows)]
    {
        let cwd = || std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_else(|_| "C:\\".to_string());
        let normalized = path.replace('/', "\\");
        let bytes = normalized.as_bytes();
        if let Some(unc) = normalized.strip_prefix("\\\\") {
            // UNC: \\server\share\rest
            let mut parts = unc.splitn(3, '\\');
            let server = parts.next().unwrap_or("");
            let share = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("");
            let joined = normalize_components(rest, &['\\']).join("\\");
            return if joined.is_empty() { format!("\\\\{server}\\{share}\\") } else { format!("\\\\{server}\\{share}\\{joined}") };
        }
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            let drive = &normalized[..2];
            let rest = &normalized[2..];
            if rest.starts_with('\\') {
                let joined = normalize_components(rest, &['\\']).join("\\");
                return format!("{drive}\\{joined}");
            }
            // A drive-relative path: relative to the working directory of that drive (the current one is the best guess).
            return node_path_resolve(&format!("{}\\{}", cwd(), rest));
        }
        if normalized.starts_with('\\') {
            let current = cwd();
            let drive: String = current.chars().take(2).collect();
            let joined = normalize_components(&normalized, &['\\']).join("\\");
            return format!("{drive}\\{joined}");
        }
        node_path_resolve(&format!("{}\\{}", cwd(), normalized))
    }
    #[cfg(not(windows))]
    {
        let absolute = if path.starts_with('/') {
            path.to_string()
        } else {
            let cwd = std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".to_string());
            format!("{cwd}/{path}")
        };
        format!("/{}", normalize_components(&absolute, &['/']).join("/"))
    }
}

/// `toWinePath`: `Z:` plus the resolved host path with `/` turned into `\`. (On a Windows host this yields `Z:C:\...`.)
pub fn to_wine_path(absolute_path: &str) -> String {
    format!("Z:{}", node_path_resolve(absolute_path).replace('/', "\\"))
}

/// The units of a game argument as JavaScript holds them: a lone surrogate is representable only this way.
pub fn utf16_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `JSON.stringify` of a JavaScript string given as UTF-16 code units: pairs are written raw, a lone surrogate as `\udXXX`.
fn json_string_of_units(units: &[u16]) -> String {
    let mut out = String::new();
    let mut plain: Vec<u16> = Vec::new();
    let flush = |plain: &mut Vec<u16>, out: &mut String| {
        if !plain.is_empty() {
            let chunk = String::from_utf16_lossy(plain);
            let encoded = Json::Str(chunk).to_json_string();
            out.push_str(&encoded[1..encoded.len() - 1]);
            plain.clear();
        }
    };
    let mut index = 0;
    while index < units.len() {
        let unit = units[index];
        let is_high = (0xD800..0xDC00).contains(&unit);
        let is_low = (0xDC00..0xE000).contains(&unit);
        if is_high && units.get(index + 1).is_some_and(|next| (0xDC00..0xE000).contains(next)) {
            plain.push(unit);
            plain.push(units[index + 1]);
            index += 2;
            continue;
        }
        if is_high || is_low {
            flush(&mut plain, &mut out);
            out.push_str(&format!("\\u{unit:04x}"));
        } else {
            plain.push(unit);
        }
        index += 1;
    }
    flush(&mut plain, &mut out);
    format!("\"{out}\"")
}

fn json_string(value: &str) -> String {
    Json::Str(value.to_string()).to_json_string()
}

pub struct WriteFilesInput<'a> {
    pub plan: &'a NativePatchLaunchPlan,
    pub app_data_path: &'a Path,
    pub platform: &'a Platform,
    /// The launch arguments of the game as UTF-16 units (see [`utf16_units`]).
    pub game_arguments: &'a [Vec<u16>],
    pub game_working_directory: &'a str,
}

fn create_dir_with_mode(path: &Path) -> Result<(), String> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|error| node_fs_error("mkdir", &path.to_string_lossy(), &error))
}

/// `writeFileSync(path, bytes, { flag: "wx", mode: 0o600 })`.
pub(crate) fn create_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let name = path.to_string_lossy();
    let mut file: File = options.open(path).map_err(|error| node_fs_error("open", &name, &error))?;
    file.write_all(bytes).map_err(|error| node_fs_error("write", &name, &error))
}

/// `writeNativePatchLaunchFiles`. The run folder is created without `recursive` (an existing one is an `EEXIST` error and
/// is left alone). D-NP-ORPHAN: any later failure removes the folder this call created, and only that folder.
pub fn write_launch_files(input: &WriteFilesInput) -> Result<LaunchFiles, String> {
    let root = input.app_data_path.join("nativePatchRuns");
    fs::create_dir_all(&root).map_err(|error| node_fs_error("mkdir", &root.to_string_lossy(), &error))?;
    let run_directory = root.join(&input.plan.run_id);
    create_dir_with_mode(&run_directory)?;
    match write_run_folder(input, &run_directory) {
        Ok(files) => Ok(files),
        Err(error) => {
            let _ = fs::remove_dir_all(&run_directory);
            Err(error)
        }
    }
}

fn write_run_folder(input: &WriteFilesInput, run_directory: &Path) -> Result<LaunchFiles, String> {
    let payload_directory = run_directory.join("payloads");
    create_dir_with_mode(&payload_directory)?;
    let files = LaunchFiles::in_directory(run_directory);
    let to_helper_path = |path: &str| if *input.platform == Platform::Linux { to_wine_path(path) } else { path.to_string() };
    let mut packages: Vec<String> = Vec::new();
    for (package_index, prepared) in input.plan.packages.iter().enumerate() {
        let manifest = &prepared.manifest;
        let mut members: Vec<String> = Vec::new();
        let mut member = |key: &str, value: String| members.push(format!("{}:{value}", json_string(key)));
        member("id", json_string(package_id(manifest)));
        member("version", json_string(get(manifest, "package").and_then(|package| text(package, "version")).unwrap_or("")));
        if let Some(hash) = get(manifest, "target").and_then(|target| text(target, "sha256")) {
            member("targetSha256", json_string(hash));
        }
        let defined = |key: &str| get(manifest, key).filter(|value| !matches!(value, Json::Str(marker) if marker == UNDEFINED));
        if let Some(value) = defined("allocation_policy") {
            member("allocation_policy", clean_undefined(value).to_json_string());
        }
        match defined("signatures") {
            Some(Json::Null) | None => member("signatures", "[]".to_string()),
            Some(value) => member("signatures", clean_undefined(value).to_json_string()),
        }
        for key in ["symbols", "guards", "writes", "fixups", "runtime_functions"] {
            if let Some(value) = defined(key) {
                member(key, clean_undefined(value).to_json_string());
            }
        }
        let mut blocks: Vec<String> = Vec::new();
        for (block_index, block) in prepared.blocks.iter().enumerate() {
            let file_path = payload_directory.join(format!("p{package_index}_b{block_index}.bin"));
            if block.bytes.len() as f64 != block.size {
                return Err(format!("Prepared block {}.{} changed size", package_id(manifest), block.id));
            }
            create_new_file(&file_path, &block.bytes)?;
            blocks.push(format!(
                "{{\"id\":{},\"size\":{},\"alignment\":{},\"protection\":{},\"payload_path\":{},\"sha256\":{}}}",
                json_string(&block.id),
                Json::Num(block.size).to_json_string(),
                Json::Num(block.alignment).to_json_string(),
                json_string(&block.protection),
                json_string(&to_helper_path(&file_path.to_string_lossy())),
                json_string(&sha256_hex(&block.bytes)),
            ));
        }
        member("blocks", format!("[{}]", blocks.join(",")));
        packages.push(format!("{{{}}}", members.join(",")));
    }
    let mut plan_members = vec![
        "\"protocol\":1".to_string(),
        format!("\"runId\":{}", json_string(&input.plan.run_id)),
        format!("\"targetPath\":{}", json_string(&to_helper_path(&input.plan.target_path))),
        format!("\"targetWorkingDirectory\":{}", json_string(&to_helper_path(input.game_working_directory))),
    ];
    if let Some(hash) = &input.plan.target_sha256 {
        plan_members.push(format!("\"targetSha256\":{}", json_string(hash)));
    }
    plan_members.push(format!("\"targetArguments\":[{}]", input.game_arguments.iter().map(|argument| json_string_of_units(argument)).collect::<Vec<_>>().join(",")));
    plan_members.push(format!("\"sessionTimeoutMs\":{MANAGER_ACTIVATION_TIMEOUT_MS}"));
    plan_members.push(format!("\"packages\":[{}]", packages.join(",")));
    create_new_file(&files.plan_path, format!("{{{}}}", plan_members.join(",")).as_bytes())?;
    Ok(files)
}

/// SHA-256 of a whole file; a directory fails with Node's `readFileSync` text.
pub(crate) fn hash_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let name = path.to_string_lossy();
    if path.is_dir() {
        return Err("EISDIR: illegal operation on a directory, read".into());
    }
    let mut file = File::open(path).map_err(|error| node_fs_error("open", &name, &error))?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut chunk).map_err(|error| node_fs_error("read", &name, &error))?;
        if count == 0 {
            break;
        }
        hasher.update(&chunk[..count]);
    }
    Ok(hasher.finalize_hex())
}

/// `ensureHelperInAppData`: the helper copy in `<appData>/nativePatchHelper`, copied only when its SHA-256 differs.
pub fn ensure_helper_in_app_data(app_data_path: &Path, source_path: &Path) -> Result<PathBuf, String> {
    if !source_path.is_file() {
        return Err(format!("Native patch helper is missing: {}", source_path.to_string_lossy()));
    }
    let target_directory = app_data_path.join("nativePatchHelper");
    fs::create_dir_all(&target_directory).map_err(|error| node_fs_error("mkdir", &target_directory.to_string_lossy(), &error))?;
    let target_path = target_directory.join("WH3NativePatchHelper.exe");
    let source_hash = hash_file(source_path)?;
    let existing_hash = if target_path.exists() { Some(hash_file(&target_path)?) } else { None };
    if existing_hash.as_deref() != Some(source_hash.as_str()) {
        fs::copy(source_path, &target_path).map_err(|error| format!("{}, copyfile '{}' -> '{}'", node_fs_error_code(&error), source_path.to_string_lossy(), target_path.to_string_lossy()))?;
    }
    Ok(target_path)
}

fn node_fs_error_code(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => "ENOENT: no such file or directory".into(),
        ErrorKind::PermissionDenied => "EACCES: permission denied".into(),
        _ => error.to_string(),
    }
}
