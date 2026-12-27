//! Batched, main-process pack header scans and the compatible zstd JSON cache.
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use whmm_core::fs_safe::write_file_safely;
use whmm_core::js::{is_js_whitespace_char as is_js_trim_space, js_trim, node_mtime_ms};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};

use crate::error::CommandError;

const CACHE_FILE: &str = "pack-headers-cache.bin";
const HEADER_SIZE: u64 = 28;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackHeadersScanArgs {
    pub game: String,
    pub user_data_path: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackHeaderData {
    pub path: String,
    pub is_movie: bool,
    pub has_startpos: bool,
    pub has_load_order_rules: bool,
    pub has_native_patches: bool,
    pub has_flows: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub load_order_rules_file_name: Option<String>,
    pub dependency_packs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackHeadersScanResult {
    pub headers: Vec<PackHeaderData>,
    pub load_order_rules: Vec<PackHeaderLoadOrderRules>,
    pub scanned: u32,
    pub cache_hits: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackHeaderLoadOrderRules {
    pub path: String,
    pub rules: Vec<PackHeaderLoadOrderRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackHeaderLoadOrderRule {
    pub before: String,
    pub after: String,
    pub source_pack_name: String,
    pub subject_pack_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
struct HeaderCacheEntry {
    size: Option<f64>,
    last_changed_local: Option<f64>,
    is_movie: bool,
    has_startpos: Option<bool>,
    dependency_packs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    has_load_order_rules: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    has_native_patches: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    has_flows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    load_order_rules_file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    load_order_rules: Option<Value>,
    /// The pack's Lua scripts (`script_name`), for the Game Log tab. Not sent to the renderer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script_files: Option<Vec<String>>,
    #[serde(flatten)]
    extra: HashMap<String, Value>,
}

#[derive(Default)]
struct CacheState {
    initialized: bool,
    dirty: bool,
    entries: HashMap<String, HeaderCacheEntry>,
    by_normalized_path: HashMap<String, String>,
}

static CACHE_STATE: OnceLock<Mutex<HashMap<String, CacheState>>> = OnceLock::new();

fn state() -> &'static Mutex<HashMap<String, CacheState>> {
    CACHE_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalized_path(path: &str) -> String {
    let resolved = crate::file_identity::node_resolve(path);
    if cfg!(windows) {
        resolved.to_lowercase()
    } else {
        resolved
    }
}

fn cache_file(user_data_path: &str) -> PathBuf {
    Path::new(user_data_path).join(CACHE_FILE)
}

fn ensure_loaded(state: &mut CacheState, path: &Path) {
    if state.initialized {
        return;
    }
    let entries = fs::read(path)
        .ok()
        .and_then(|bytes| whmm_core::zstd_codec::decompress(&bytes).ok())
        .and_then(|bytes| serde_json::from_slice::<HashMap<String, HeaderCacheEntry>>(&bytes).ok())
        .unwrap_or_default();
    state.by_normalized_path = entries
        .keys()
        .map(|raw| (normalized_path(raw), raw.clone()))
        .collect();
    state.entries = entries;
    state.initialized = true;
}

fn persist(state: &CacheState, path: &Path) -> Result<(), CommandError> {
    let json = serde_json::to_vec(&state.entries)
        .map_err(|error| CommandError::internal(error.to_string()))?;
    let compressed = whmm_core::zstd_codec::compress(&json, 1).map_err(CommandError::internal)?;
    write_file_safely(path, &compressed).map_err(|error| CommandError::internal(error.to_string()))
}

fn read_i32(file: &mut File, offset: u64) -> std::io::Result<i32> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes)?;
    Ok(i32::from_le_bytes(bytes))
}

fn index_name(
    index: &[u8],
    position: usize,
    has_compression: bool,
    has_hash: bool,
) -> Option<(String, usize)> {
    let mut next = position.checked_add(4)?;
    if next > index.len() {
        return None;
    }
    if has_hash {
        next = next.checked_add(4)?;
        if next > index.len() {
            return None;
        }
    }
    if has_compression {
        if next >= index.len() {
            return None;
        }
        next += 1;
    }
    let name_end = index.get(next..)?.iter().position(|byte| *byte == 0)? + next;
    Some((
        String::from_utf8_lossy(&index[next..name_end]).into_owned(),
        name_end + 1,
    ))
}

fn is_startpos(name: &str) -> bool {
    let normalized = name.replace('/', "\\").to_lowercase();
    normalized == "startpos.esf" || normalized.ends_with("\\startpos.esf")
}

fn is_load_order_rules(name: &str) -> bool {
    js_trim(name).replace('/', "\\").to_lowercase() == "whmm\\load_order.whmm"
}

fn is_native_patch(name: &str) -> bool {
    whmm_native_patches::discovery::is_native_patch_manifest_packed_file(name)
        || whmm_native_patches::discovery::is_native_patch_contribution_packed_file(name)
}

fn is_flow(name: &str) -> bool {
    let normalized = js_trim(name).replace('/', "\\").to_lowercase();
    normalized.starts_with("whmmflows\\")
}

/// A `.lua` file under `script\`, lower case with backslashes: the form the game's error messages are matched in.
pub(crate) fn script_name(name: &str) -> Option<String> {
    let normalized = name.replace('/', "\\").to_lowercase();
    (normalized.starts_with("script\\") && normalized.ends_with(".lua")).then_some(normalized)
}

/// The header flags, and the pack's scripts. The scripts are `None` when the file could not be read, so that the next
/// scan reads it again.
fn read_header(path: &str, game: PackGame) -> (PackHeaderData, Option<Vec<String>>) {
    let mut result = PackHeaderData {
        path: path.into(),
        is_movie: false,
        has_startpos: false,
        has_load_order_rules: false,
        has_native_patches: false,
        has_flows: false,
        load_order_rules_file_name: None,
        dependency_packs: Vec::new(),
    };
    let Ok(mut file) = File::open(path) else {
        return (result, None);
    };
    let Ok(file_size) = file.metadata().map(|metadata| metadata.len()) else {
        return (result, None);
    };
    let Ok(byte_mask) = read_i32(&mut file, 4) else {
        return (result, None);
    };
    result.is_movie = byte_mask == 4;
    let Ok(dependency_size) = read_i32(&mut file, 12) else {
        return (result, None);
    };
    let Ok(file_count) = read_i32(&mut file, 16) else {
        return (result, None);
    };
    let Ok(index_size) = read_i32(&mut file, 20) else {
        return (result, None);
    };
    if dependency_size > 0 {
        if HEADER_SIZE.saturating_add(dependency_size as u64) > file_size {
            return (result, None);
        }
        let mut bytes = vec![0; dependency_size as usize];
        if file.seek(SeekFrom::Start(HEADER_SIZE)).is_ok() && file.read_exact(&mut bytes).is_ok() {
            let mut start = 0;
            for (i, byte) in bytes.iter().enumerate() {
                if *byte == 0 {
                    result
                        .dependency_packs
                        .push(String::from_utf8_lossy(&bytes[start..i]).into_owned());
                    start = i + 1;
                }
            }
        } else {
            return (result, None);
        }
    }
    if file_count <= 0 || index_size <= 0 {
        return (result, Some(Vec::new()));
    }
    let index_start = HEADER_SIZE.saturating_add(dependency_size.max(0) as u64);
    if index_start.saturating_add(index_size as u64) > file_size {
        return (result, None);
    }
    let mut index = vec![0; index_size as usize];
    if file.seek(SeekFrom::Start(index_start)).is_err() || file.read_exact(&mut index).is_err() {
        return (result, None);
    }
    let has_compression = game.supports_compression();
    let has_hash = byte_mask & 0x40 != 0;
    let mut position = 0;
    let mut scripts = Vec::new();
    for _ in 0..file_count {
        let Some((name, next)) = index_name(&index, position, has_compression, has_hash) else {
            break;
        };
        if !result.has_startpos && is_startpos(&name) {
            result.has_startpos = true;
        }
        if !result.has_load_order_rules && is_load_order_rules(&name) {
            result.has_load_order_rules = true;
            result.load_order_rules_file_name = Some(name.clone());
        }
        if !result.has_native_patches && is_native_patch(&name) {
            result.has_native_patches = true;
        }
        if !result.has_flows && is_flow(&name) {
            result.has_flows = true;
        }
        scripts.extend(script_name(&name));
        position = next;
    }
    (result, Some(scripts))
}

fn cache_hit(entry: &HeaderCacheEntry, size: u64, mtime: f64) -> bool {
    entry.size == Some(size as f64)
        && entry.last_changed_local == Some(mtime)
        && entry.has_startpos.is_some()
        && entry.has_load_order_rules.is_some()
        && entry.has_native_patches.is_some()
        && entry.has_flows.is_some()
        && entry.script_files.is_some()
}

fn normalize_rule_pack_name(name: &str) -> String {
    let basename = js_trim(name).rsplit(['/', '\\']).next().unwrap_or("");
    if basename.is_empty() || basename.to_lowercase().ends_with(".pack") {
        basename.into()
    } else {
        format!("{basename}.pack")
    }
}

fn split_rule_columns(line: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut columns = Vec::new();
    let mut token_start = 0;
    let mut i = 0;
    while i < chars.len() {
        if !is_js_trim_space(chars[i].1) {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < chars.len() && is_js_trim_space(chars[i].1) {
            i += 1;
        }
        let split = i - run_start >= 2
            || chars[run_start..i]
                .iter()
                .any(|(_, c)| *c == ' ' || *c == '\t');
        if split {
            let start_byte = chars[run_start].0;
            if token_start < start_byte {
                columns.push(&line[token_start..start_byte]);
            }
            token_start = chars.get(i).map_or(line.len(), |(byte, _)| *byte);
        }
    }
    if token_start < line.len() {
        columns.push(&line[token_start..]);
    }
    columns
}

fn decode_rules_payload(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn parse_load_order_rules(
    text: &str,
    own_pack_name: &str,
    path: &str,
) -> Vec<PackHeaderLoadOrderRule> {
    let own = normalize_rule_pack_name(own_pack_name);
    let mut rules = Vec::new();
    for (line_number, raw) in text.lines().enumerate() {
        let line = js_trim(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let columns = split_rule_columns(line);
        if columns.len() != 2 {
            log::warn!(
                "Invalid load-order rule row in {path} line {}: expected two columns",
                line_number + 1
            );
            continue;
        }
        let relation = columns[0].to_uppercase();
        if relation != "BEFORE" && relation != "AFTER" {
            log::warn!(
                "Invalid load-order rule row in {path} line {}: unknown relation",
                line_number + 1
            );
            continue;
        }
        let target = normalize_rule_pack_name(columns[1]);
        if target.is_empty() {
            log::warn!(
                "Invalid load-order rule row in {path} line {}: missing pack name",
                line_number + 1
            );
            continue;
        }
        if target.to_lowercase() == own.to_lowercase() {
            continue;
        }
        let (before, after) = if relation == "BEFORE" {
            (own.clone(), target)
        } else {
            (target, own.clone())
        };
        rules.push(PackHeaderLoadOrderRule {
            before,
            after,
            source_pack_name: own.clone(),
            subject_pack_name: own.clone(),
        });
    }
    rules
}

fn read_rules(path: &str, game: PackGame, file_name: &str) -> Vec<PackHeaderLoadOrderRule> {
    let Ok(reader) = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) else {
        return Vec::new();
    };
    let wanted = js_trim(file_name).replace('/', "\\").to_lowercase();
    let Some((index, _)) = reader
        .index()
        .entries
        .iter()
        .enumerate()
        .find(|(_, entry)| js_trim(&entry.name).replace('/', "\\").to_lowercase() == wanted)
    else {
        return Vec::new();
    };
    let Ok(payload) = reader.read_payload(index, 16 * 1024 * 1024) else {
        return Vec::new();
    };
    let own_name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);
    parse_load_order_rules(&decode_rules_payload(&payload), own_name, path)
}

/// The load order rules the pack at `path` carries now, read from the file itself.
pub(crate) fn saved_pack_load_order_rules(path: &str, game: PackGame) -> Vec<PackHeaderLoadOrderRule> {
    read_rules(path, game, "whmm\\load_order.whmm")
}

/// For each wanted script (in `script_name` form), the packs of `args.paths` that hold it, in that order.
pub(crate) fn find_scripts(args: PackHeadersScanArgs, wanted: &[String]) -> Result<Vec<Vec<String>>, CommandError> {
    let mut found = vec![Vec::new(); wanted.len()];
    scan_with(args, &mut |path, scripts| {
        let scripts: HashSet<&str> = scripts.iter().map(String::as_str).collect();
        for (packs, script) in found.iter_mut().zip(wanted) {
            if scripts.contains(script.as_str()) {
                packs.push(path.to_owned());
            }
        }
    })?;
    Ok(found)
}

pub(crate) fn scan(args: PackHeadersScanArgs) -> Result<PackHeadersScanResult, CommandError> {
    scan_with(args, &mut |_, _| {})
}

/// `scan`, also handing each readable pack's scripts to `on_scripts`.
fn scan_with(
    args: PackHeadersScanArgs,
    on_scripts: &mut dyn FnMut(&str, &[String]),
) -> Result<PackHeadersScanResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args("unknown pack game"))?;
    let path = cache_file(&args.user_data_path);
    let mut caches = state()
        .lock()
        .map_err(|_| CommandError::internal("pack header cache lock poisoned"))?;
    let cache_key = normalized_path(&path.to_string_lossy());
    let cache = caches.entry(cache_key).or_default();
    ensure_loaded(cache, &path);
    let mut dirty = false;
    let mut scanned = 0;
    let mut cache_hits = 0;
    let mut headers = Vec::with_capacity(args.paths.len());
    let mut load_order_rules = Vec::new();
    for raw_path in args.paths {
        let Ok(metadata) = fs::metadata(&raw_path) else {
            headers.push(PackHeaderData {
                path: raw_path,
                is_movie: false,
                has_startpos: false,
                has_load_order_rules: false,
                has_native_patches: false,
                has_flows: false,
                load_order_rules_file_name: None,
                dependency_packs: Vec::new(),
            });
            continue;
        };
        let size = metadata.len();
        let Some(mtime) = metadata.modified().ok().and_then(node_mtime_ms) else {
            headers.push(PackHeaderData {
                path: raw_path,
                is_movie: false,
                has_startpos: false,
                has_load_order_rules: false,
                has_native_patches: false,
                has_flows: false,
                load_order_rules_file_name: None,
                dependency_packs: Vec::new(),
            });
            continue;
        };
        let normalized = normalized_path(&raw_path);
        let old_key = if cache.entries.contains_key(&raw_path) {
            Some(raw_path.clone())
        } else {
            cache.by_normalized_path.get(&normalized).cloned()
        };
        let old = old_key.as_ref().and_then(|key| cache.entries.get(key));
        if let Some(entry) = old.filter(|entry| cache_hit(entry, size, mtime)) {
            cache_hits += 1;
            on_scripts(&raw_path, entry.script_files.as_deref().unwrap_or_default());
            let header = PackHeaderData {
                path: raw_path,
                is_movie: entry.is_movie,
                has_startpos: entry.has_startpos.unwrap_or(false),
                has_load_order_rules: entry.has_load_order_rules.unwrap_or(false),
                has_native_patches: entry.has_native_patches.unwrap_or(false),
                has_flows: entry.has_flows.unwrap_or(false),
                load_order_rules_file_name: entry.load_order_rules_file_name.clone(),
                dependency_packs: entry.dependency_packs.clone(),
            };
            if header.has_load_order_rules {
                let cached_rules = entry.load_order_rules.as_ref().and_then(|value| {
                    serde_json::from_value::<Vec<PackHeaderLoadOrderRule>>(value.clone()).ok()
                });
                if let Some(rules) = cached_rules {
                    if !rules.is_empty() {
                        load_order_rules.push(PackHeaderLoadOrderRules {
                            path: header.path.clone(),
                            rules,
                        });
                    }
                } else {
                    let name = header
                        .load_order_rules_file_name
                        .as_deref()
                        .unwrap_or("whmm\\load_order.whmm");
                    let rules = read_rules(&header.path, game, name);
                    if !rules.is_empty() {
                        load_order_rules.push(PackHeaderLoadOrderRules {
                            path: header.path.clone(),
                            rules: rules.clone(),
                        });
                    }
                    let entry = cache
                        .entries
                        .get_mut(old_key.as_ref().unwrap())
                        .expect("cache hit has an entry");
                    entry.load_order_rules =
                        Some(serde_json::to_value(rules).unwrap_or(Value::Null));
                    dirty = true;
                }
            }
            headers.push(header);
            continue;
        }
        let (header, script_files) = read_header(&raw_path, game);
        on_scripts(&raw_path, script_files.as_deref().unwrap_or_default());
        let reusable_rules = old
            .filter(|entry| {
                entry.size == Some(size as f64) && entry.last_changed_local == Some(mtime)
            })
            .and_then(|entry| entry.load_order_rules.clone());
        let mut entry = HeaderCacheEntry {
            size: Some(size as f64),
            last_changed_local: Some(mtime),
            is_movie: header.is_movie,
            has_startpos: Some(header.has_startpos),
            dependency_packs: header.dependency_packs.clone(),
            has_load_order_rules: Some(header.has_load_order_rules),
            has_native_patches: Some(header.has_native_patches),
            has_flows: Some(header.has_flows),
            load_order_rules_file_name: header.load_order_rules_file_name.clone(),
            load_order_rules: reusable_rules,
            script_files,
            extra: old.map(|entry| entry.extra.clone()).unwrap_or_default(),
        };
        if header.has_load_order_rules {
            {
                let name = header
                    .load_order_rules_file_name
                    .as_deref()
                    .unwrap_or("whmm\\load_order.whmm");
                let rules = read_rules(&raw_path, game, name);
                if !rules.is_empty() {
                    load_order_rules.push(PackHeaderLoadOrderRules {
                        path: raw_path.clone(),
                        rules: rules.clone(),
                    });
                }
                entry.load_order_rules = Some(serde_json::to_value(rules).unwrap_or(Value::Null));
            }
        }
        let key = old_key.unwrap_or_else(|| raw_path.clone());
        cache.entries.insert(key.clone(), entry);
        cache.by_normalized_path.insert(normalized, key);
        headers.push(header);
        scanned += 1;
        dirty = true;
    }
    cache.dirty |= dirty;
    if cache.dirty {
        match persist(cache, &path) {
            Ok(()) => cache.dirty = false,
            Err(error) => log::error!("Failed to save pack header cache: {error}"),
        }
    }
    Ok(PackHeadersScanResult {
        headers,
        load_order_rules,
        scanned,
        cache_hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "whmm-pack-headers-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_pack(entries: &[(&str, &[u8])], deps: &[u8], byte_mask: i32) -> Vec<u8> {
        let mut index = Vec::new();
        for (name, payload) in entries {
            index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            if byte_mask & 0x40 != 0 {
                index.extend_from_slice(&0x1234u32.to_le_bytes());
            }
            index.push(0); // WH3 compression flag
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut bytes = b"PFH5".to_vec();
        bytes.extend_from_slice(&byte_mask.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&(deps.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&(entries.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&(index.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(deps);
        bytes.extend_from_slice(&index);
        for (_, payload) in entries {
            bytes.extend_from_slice(payload);
        }
        bytes
    }

    #[test]
    fn header_scan_keeps_empty_dependencies_and_movie_mask_is_exact() {
        let dir = temp_dir("empty-dependencies");
        let path = dir.join("mod.pack");
        fs::write(
            &path,
            make_pack(
                &[("startpos.esf", b"x"), ("whmm/load_order.whmm", b"x")],
                b"\0base.pack\0\0",
                0x44,
            ),
        )
        .unwrap();
        let header = read_header(path.to_str().unwrap(), PackGame::Wh3).0;
        assert!(!header.is_movie);
        assert!(header.has_startpos);
        assert!(header.has_load_order_rules);
        assert_eq!(
            header.load_order_rules_file_name.as_deref(),
            Some("whmm/load_order.whmm")
        );
        assert_eq!(header.dependency_packs, vec!["", "base.pack", ""]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_index_stops_scanning_with_partial_header() {
        let dir = temp_dir("malformed");
        let path = dir.join("partial.pack");
        let mut bytes = make_pack(&[("startpos.esf", b"x")], b"", 4);
        bytes[16..20].copy_from_slice(&2i32.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        let header = read_header(path.to_str().unwrap(), PackGame::Wh3).0;
        assert!(header.is_movie);
        assert!(header.has_startpos);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cache_warm_hits_restat_without_rescanning_pack_content() {
        let dir = temp_dir("cache");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(&pack, make_pack(&[("whmmflows\\x.json", b"{}")], b"", 0)).unwrap();
        let args = PackHeadersScanArgs {
            game: "wh3".into(),
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: vec![pack.to_string_lossy().into_owned()],
        };
        assert_eq!(scan(args.clone()).unwrap().scanned, 1);
        let warm = scan(args).unwrap();
        assert_eq!(warm.cache_hits, 1);
        assert_eq!(warm.scanned, 0);
        assert!(warm.headers[0].has_flows);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rules_parser_normalizes_valid_rows_and_skips_self() {
        let rules = parse_load_order_rules("# comment\r\nBEFORE\tOther\r\nafter  own.PACK\r\nwrong relation\r\nAFTER   folder\\Another\r\nBEFORE\u{00a0}single\r\nBEFORE\u{00a0}\u{00a0}Double", "own.pack", "rules.pack");
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].before, "own.pack");
        assert_eq!(rules[0].after, "Other.pack");
        assert_eq!(rules[1].before, "Another.pack");
        assert_eq!(rules[1].after, "own.pack");
        assert_eq!(rules[2].after, "Double.pack");
    }

    #[test]
    fn failed_cache_publish_keeps_scan_results_and_retries_on_warm_call() {
        let dir = temp_dir("publish-retry");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let cache_dir = user_data.join(CACHE_FILE);
        fs::create_dir(&cache_dir).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(&pack, make_pack(&[("startpos.esf", b"x")], b"", 4)).unwrap();
        let args = PackHeadersScanArgs {
            game: "wh3".into(),
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: vec![pack.to_string_lossy().into_owned()],
        };
        let first = scan(args.clone()).unwrap();
        assert!(first.headers[0].has_startpos);
        assert!(cache_dir.is_dir());
        fs::remove_dir(&cache_dir).unwrap();
        let warm = scan(args).unwrap();
        assert_eq!(warm.cache_hits, 1);
        assert!(cache_dir.is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    /// The rest of `packFileHeader.node.test.ts`: which packed names set which flag, per spelling.
    #[test]
    fn each_special_name_sets_its_flag_whatever_the_slashes_and_case() {
        let dir = temp_dir("names");
        let path = dir.join("mod.pack");
        let flags = |names: &[&str], byte_mask: i32| {
            let entries: Vec<(&str, &[u8])> = names.iter().map(|name| (*name, b"x".as_slice())).collect();
            fs::write(&path, make_pack(&entries, b"data.pack\0", byte_mask)).unwrap();
            let header = read_header(path.to_str().unwrap(), PackGame::Wh3).0;
            assert_eq!(header.dependency_packs, ["data.pack"]);
            let found = [header.has_startpos, header.has_load_order_rules, header.has_native_patches, header.has_flows];
            (found, header.load_order_rules_file_name)
        };
        let only = |at: usize| [0, 1, 2, 3].map(|index| index == at);
        assert_eq!(flags(&["db\\units_tables\\data__"], 0), ([false; 4], None));
        assert_eq!(flags(&["db\\units_tables\\data__", "campaigns/main_warhammer/STARTPOS.ESF"], 0).0, only(0));
        for byte_mask in [0x40, 0x41] {
            assert_eq!(flags(&["campaigns\\main_warhammer\\startpos.esf"], byte_mask).0, only(0));
        }
        assert_eq!(flags(&["campaigns\\main_warhammer\\not_startpos.esf"], 0).0, [false; 4]);
        assert_eq!(flags(&["WHMM/Load_Order.WHMM"], 0), (only(1), Some("WHMM/Load_Order.WHMM".into())));
        assert_eq!(flags(&["whmm\\load_order.whmm"], 0x40).0, only(1));
        assert_eq!(flags(&["whmmflows\\thing.json", "db\\whmm\\load_order.whmm", "whmm\\notes.txt"], 0).0, only(3));
        assert_eq!(flags(&["WHMM_Patches\\x.WH3Patch.json"], 0).0, only(2));
        assert_eq!(flags(&["whmm_patch_contributions/v1/a.wh3patchcontrib.json"], 0).0, only(2));
        assert_eq!(flags(&["whmm_patches\\notes.txt"], 0).0, [false; 4]);
        assert_eq!(flags(&["WHMMFlows/my_flow.json"], 0).0, only(3));
        assert_eq!(flags(&["db\\whmmflows\\thing.json"], 0).0, [false; 4]);

        // An index without compression flag bytes (Attila).
        let name = b"campaigns\\main_attila\\startpos.esf\0";
        let mut bytes = b"PFH4".to_vec();
        for value in [3i32, 0, 0, 1, 4 + name.len() as i32, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&1i32.to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.push(b'x');
        fs::write(&path, bytes).unwrap();
        assert!(read_header(path.to_str().unwrap(), PackGame::Attila).0.has_startpos);
        fs::remove_dir_all(dir).unwrap();
    }

    /// `test/headerCustomizableParity.node.test.ts`: the committed goldens of the header scan and the rules parser.
    #[test]
    fn header_and_rules_goldens_replay() {
        let golden = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        let headers = golden(include_str!("../../../../test/fixtures/cacheParity/headers/synthetic/golden.json"));
        let dir = temp_dir("goldens");
        let entry = |name: &str, hashed: bool| {
            let mut out = vec![0; if hashed { 8 } else { 4 }];
            out.push(0);
            out.extend_from_slice(name.as_bytes());
            out.push(0);
            out
        };
        let pack = |name: &str, byte_mask: i32, deps: &[u8], index: Vec<u8>, count: i32| {
            let mut bytes = b"PFH5".to_vec();
            for value in [byte_mask, 0, deps.len() as i32, count, index.len() as i32, 0] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(deps);
            bytes.extend(index);
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let combined = [
            entry("campaigns/startpos.esf", true),
            entry("WHMM/Load_Order.WHMM", true),
            entry("whmm_patches/x.wh3patch.json", true),
            entry("WHMMFlows/thing.json", true),
        ]
        .concat();
        let mut truncated = entry("campaigns/startpos.esf", false);
        truncated.extend_from_slice(&[1, 2]);
        let paths = [
            pack("movie.pack", 4, b"dep.pack\0\0", Vec::new(), 0),
            pack("hash.pack", 0x40, b"", entry("campaigns\\x\\startpos.esf", true), 1),
            pack("combined.pack", 0x44, b"\0dep.pack\0\0", combined, 4),
            pack("truncated.pack", 0, b"", truncated, 3),
        ];
        let header_of = |path: &std::path::Path| {
            let mut value = serde_json::to_value(read_header(path.to_str().unwrap(), PackGame::Wh3).0).unwrap();
            value.as_object_mut().unwrap().remove("path");
            value
        };
        let expected = headers["headers"].as_array().unwrap();
        assert_eq!(expected.len(), paths.len());
        for (path, expected) in paths.iter().zip(expected) {
            assert_eq!(header_of(path), expected["header"], "{}", expected["name"]);
        }
        fs::write(dir.join("short.pack"), b"PFH5\x04").unwrap();
        // The one difference: TypeScript read the 1 byte there is at offset 4 into a zeroed word and called a
        // 5 byte file a movie pack; a header that cannot be read is nothing here.
        let mut corrupt = headers["corrupt"].clone();
        assert_eq!(corrupt["isMovie"], true);
        corrupt["isMovie"] = false.into();
        assert_eq!(header_of(&dir.join("short.pack")), corrupt);
        fs::remove_dir_all(dir).unwrap();

        let rules = golden(include_str!("../../../../test/fixtures/cacheParity/headers/load-order-rules/golden.json"));
        let utf8 = b"# rules\r\nBEFORE\tmods/alpha\r\nafter  beta.pack\r\nSIDEWAYS gamma\r\nBEFORE only-one extra\r\nAFTER\tself.pack\r\nBEFORE\r\n";
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain("BEFORE\tmods\\delta\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        for (bytes, own, key) in [(utf8.as_slice(), "folder/self", "utf8"), (&utf16, "self.pack", "utf16")] {
            let parsed = parse_load_order_rules(&decode_rules_payload(bytes), own, "rules.pack");
            assert_eq!(serde_json::to_value(parsed).unwrap(), rules[key]["rules"], "{key}");
        }
        assert_eq!(decode_rules_payload(&[0xff, 0xfe, 0x41]), rules["invalidUtf16"].as_str().unwrap());
    }

    /// An entry written before a flag existed is read again.
    #[test]
    fn a_cache_entry_without_every_flag_is_not_a_hit() {
        let full = serde_json::json!({"size": 3, "lastChangedLocal": 5, "hasStartpos": false, "hasLoadOrderRules": false, "hasNativePatches": false, "hasFlows": false, "scriptFiles": []});
        let hit = |value: &Value, size: u64, mtime: f64| cache_hit(&serde_json::from_value(value.clone()).unwrap(), size, mtime);
        assert!(hit(&full, 3, 5.0));
        assert!(!hit(&full, 4, 5.0) && !hit(&full, 3, 6.0));
        for missing in ["size", "lastChangedLocal", "hasStartpos", "hasLoadOrderRules", "hasNativePatches", "hasFlows", "scriptFiles"] {
            let mut entry = full.clone();
            entry.as_object_mut().unwrap().remove(missing);
            assert!(!hit(&entry, 3, 5.0), "{missing}");
        }
    }

    #[test]
    fn scripts_are_found_per_pack_and_reread_when_the_entry_or_pack_is_old() {
        let dir = temp_dir("scripts");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let (first, second) = (dir.join("a.pack"), dir.join("b.pack"));
        // The flag files come first: the scripts after them are still read.
        let entries: [(&str, &[u8]); 7] = [
            ("campaigns\\x\\startpos.esf", b"x"),
            ("whmm\\load_order.whmm", b"x"),
            ("whmm_patches\\x.wh3patch.json", b"x"),
            ("whmmflows\\x.json", b"x"),
            ("Script/Campaign/Mod/Wizard.LUA", b"x"),
            ("script\\notes.txt", b"x"),
            ("db\\script\\other.lua", b"x"),
        ];
        fs::write(&first, make_pack(&entries, b"", 0)).unwrap();
        fs::write(&second, make_pack(&[("script\\campaign\\mod\\wizard.lua", b"x")], b"", 0)).unwrap();
        let paths: Vec<String> = [&first, &second].iter().map(|path| path.to_string_lossy().into_owned()).collect();
        let args = PackHeadersScanArgs {
            game: "wh3".into(),
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: paths.clone(),
        };
        let wanted: Vec<String> = ["script\\campaign\\mod\\wizard.lua", "script\\vanilla.lua", "script\\notes.txt"]
            .map(String::from)
            .into();
        let expected = vec![paths.clone(), Vec::new(), Vec::new()];
        assert_eq!(find_scripts(args.clone(), &wanted).unwrap(), expected);
        assert_eq!(scan(args.clone()).unwrap().cache_hits, 2);
        assert_eq!(find_scripts(args.clone(), &wanted).unwrap(), expected);

        // An entry from before the scripts were stored is read again.
        {
            let mut caches = state().lock().unwrap();
            let cache = caches.get_mut(&normalized_path(&cache_file(&args.user_data_path).to_string_lossy())).unwrap();
            cache.entries.get_mut(&paths[0]).unwrap().script_files = None;
        }
        let rescan = scan(args.clone()).unwrap();
        assert_eq!((rescan.scanned, rescan.cache_hits), (1, 1));
        assert_eq!(find_scripts(args.clone(), &wanted).unwrap(), expected);

        fs::write(&first, make_pack(&[("script\\vanilla.lua", b"x")], b"", 0)).unwrap();
        assert_eq!(
            find_scripts(args, &wanted).unwrap(),
            vec![vec![paths[1].clone()], vec![paths[0].clone()], Vec::new()]
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
