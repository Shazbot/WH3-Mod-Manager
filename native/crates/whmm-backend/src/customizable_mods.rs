//! Customizable-mod table matching with the legacy plain JSON cache format.
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use whmm_core::fs_safe::write_file_safely;
use whmm_core::js::node_mtime_ms;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

const CACHE_FILE: &str = "customizable-mods-cache.json";
const CANONICAL_TABLES: [&str; 4] = [
    "units_to_groupings_military_permissions_tables",
    "building_culture_variants_tables",
    "faction_agent_permitted_subtypes_tables",
    "campaign_group_unique_agents_tables",
];

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomizableModsPack {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomizableModsScanArgs {
    pub game: String,
    pub user_data_path: String,
    pub tables: Vec<String>,
    pub packs: Vec<CustomizableModsPack>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomizableModsCacheCurrentArgs {
    pub user_data_path: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomizableModsMatch {
    pub path: String,
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomizableModsCacheCurrent {
    pub path: String,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheEntry {
    size: f64,
    last_changed_local: f64,
    customizable_tables: Vec<String>,
    /// Added by Rust. Missing means a legacy TypeScript record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tables: Option<Vec<String>>,
}

#[derive(Default)]
struct CacheState {
    initialized: bool,
    dirty: bool,
    entries: HashMap<String, CacheEntry>,
    by_normalized_path: HashMap<String, String>,
}

static CACHE: OnceLock<Mutex<HashMap<String, CacheState>>> = OnceLock::new();

fn normalized_path(path: &str) -> String {
    let resolved = crate::file_identity::node_resolve(path);
    if cfg!(windows) {
        resolved.to_lowercase()
    } else {
        resolved
    }
}

fn cache_path(user_data_path: &str) -> PathBuf {
    Path::new(user_data_path).join(CACHE_FILE)
}

fn ensure_loaded(state: &mut CacheState, path: &Path) {
    if state.initialized {
        return;
    }
    state.entries = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HashMap<String, CacheEntry>>(&bytes).ok())
        .unwrap_or_default();
    state.by_normalized_path = state
        .entries
        .keys()
        .map(|raw| (normalized_path(raw), raw.clone()))
        .collect();
    state.initialized = true;
}

fn persist(state: &CacheState, path: &Path) -> Result<(), CommandError> {
    let json = serde_json::to_vec_pretty(&state.entries)
        .map_err(|error| CommandError::internal(error.to_string()))?;
    write_file_safely(path, &json).map_err(|error| CommandError::internal(error.to_string()))
}

fn matches_table(name: &str, table: &str) -> bool {
    name.starts_with(&format!("db\\{table}\\"))
}

fn is_flow(name: &str) -> bool {
    let trimmed = name.trim_matches(|c: char| {
        let mut units = [0u16; 2];
        c.encode_utf16(&mut units)
            .iter()
            .all(|unit| whmm_core::js::is_js_whitespace(*unit))
    });
    let normalized = trimmed.replace('/', "\\").to_lowercase();
    normalized.starts_with("whmmflows\\")
}

fn canonical_matches_legacy(result: &[String]) -> bool {
    let allowed: Vec<String> = CANONICAL_TABLES
        .iter()
        .map(|table| format!("db\\{table}\\"))
        .chain(std::iter::once("whmmflows\\".to_owned()))
        .collect();
    let mut next = 0;
    result.iter().all(|entry| {
        if let Some(offset) = allowed[next..]
            .iter()
            .position(|candidate| candidate == entry)
        {
            next += offset + 1;
            true
        } else {
            false
        }
    })
}

fn matches_cache_scope(entry: &CacheEntry, tables: &[String]) -> bool {
    match entry.tables.as_deref() {
        Some(scope) => scope == tables,
        None => {
            tables.iter().map(String::as_str).eq(CANONICAL_TABLES)
                && canonical_matches_legacy(&entry.customizable_tables)
        }
    }
}

pub(crate) fn scan(args: CustomizableModsScanArgs) -> Result<Vec<CustomizableModsMatch>, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args("unknown pack game"))?;
    let path = cache_path(&args.user_data_path);
    let mut caches = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| CommandError::internal("customizable-mods cache lock poisoned"))?;
    let cache_key = normalized_path(&path.to_string_lossy());
    let cache = caches.entry(cache_key).or_default();
    ensure_loaded(cache, &path);
    let mut dirty = false;
    let mut result = Vec::new();
    for pack in args.packs {
        let Ok(metadata) = fs::metadata(&pack.path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Some(mtime) = metadata.modified().ok().and_then(node_mtime_ms) else {
            continue;
        };
        let normalized = normalized_path(&pack.path);
        let cached_key = if cache.entries.contains_key(&pack.path) {
            Some(pack.path.clone())
        } else {
            cache.by_normalized_path.get(&normalized).cloned()
        };
        let existing = cached_key.as_ref().and_then(|key| cache.entries.get(key));
        let found = existing
            .filter(|entry| {
                entry.size == metadata.len() as f64
                    && entry.last_changed_local == mtime
                    && matches_cache_scope(entry, &args.tables)
            })
            .map(|entry| entry.customizable_tables.clone());
        let found = match found {
            Some(found) => found,
            None => {
                let Ok(reader) = PackReader::open(&pack.path, game, DEFAULT_MAX_INDEX_BYTES) else {
                    continue;
                };
                let mut found: Vec<String> = args
                    .tables
                    .iter()
                    .filter(|table| {
                        reader
                            .index()
                            .entries
                            .iter()
                            .any(|entry| matches_table(&entry.name, table))
                    })
                    .map(|table| format!("db\\{table}\\"))
                    .collect();
                if reader
                    .index()
                    .entries
                    .iter()
                    .any(|entry| is_flow(&entry.name))
                {
                    found.push("whmmflows\\".into());
                }
                let key = cached_key.unwrap_or_else(|| pack.path.clone());
                cache.entries.insert(
                    key.clone(),
                    CacheEntry {
                        size: metadata.len() as f64,
                        last_changed_local: mtime,
                        customizable_tables: found.clone(),
                        tables: Some(args.tables.clone()),
                    },
                );
                cache.by_normalized_path.insert(normalized, key.clone());
                dirty = true;
                found
            }
        };
        if !found.is_empty() {
            result.push(CustomizableModsMatch {
                path: pack.path,
                tables: found,
            });
        }
    }
    cache.dirty |= dirty;
    if cache.dirty {
        match persist(cache, &path) {
            Ok(()) => cache.dirty = false,
            Err(error) => log::error!("Failed to save customizable-mods cache: {error}"),
        }
    }
    Ok(result)
}

pub(crate) fn cache_current(
    args: CustomizableModsCacheCurrentArgs,
) -> Result<Vec<CustomizableModsCacheCurrent>, CommandError> {
    let path = cache_path(&args.user_data_path);
    let mut caches = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| CommandError::internal("customizable-mods cache lock poisoned"))?;
    let cache_key = normalized_path(&path.to_string_lossy());
    let cache = caches.entry(cache_key).or_default();
    ensure_loaded(cache, &path);
    let result = args
        .paths
        .into_iter()
        .map(|raw| {
            let normalized = normalized_path(&raw);
            let entry = if let Some(entry) = cache.entries.get(&raw) {
                Some(entry)
            } else {
                cache
                    .by_normalized_path
                    .get(&normalized)
                    .and_then(|key| cache.entries.get(key))
            };
            let current = fs::metadata(&raw)
                .ok()
                .and_then(|metadata| {
                    let mtime = metadata.modified().ok().and_then(node_mtime_ms)?;
                    Some(
                        metadata.is_file()
                            && entry.is_some_and(|entry| {
                                entry.size == metadata.len() as f64
                                    && entry.last_changed_local == mtime
                            }),
                    )
                })
                .unwrap_or(false);
            CustomizableModsCacheCurrent { path: raw, current }
        })
        .collect();
    Ok(result)
}

pub(crate) fn invalidate(args: CustomizableModsCacheCurrentArgs) -> Result<u32, CommandError> {
    let path = cache_path(&args.user_data_path);
    let mut caches = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| CommandError::internal("customizable-mods cache lock poisoned"))?;
    let cache_key = normalized_path(&path.to_string_lossy());
    let cache = caches.entry(cache_key).or_default();
    ensure_loaded(cache, &path);
    let mut removed = 0;
    for raw in args.paths {
        let normalized = normalized_path(&raw);
        cache.by_normalized_path.remove(&normalized);
        let keys: Vec<String> = cache
            .entries
            .keys()
            .filter(|key| normalized_path(key) == normalized)
            .cloned()
            .collect();
        for key in keys {
            removed += u32::from(cache.entries.remove(&key).is_some());
        }
    }
    if removed > 0 {
        cache.dirty = true;
    }
    if cache.dirty {
        persist(cache, &path)?;
        cache.dirty = false;
    }
    Ok(removed)
}

#[specta::specta]
pub async fn customizable_mods_scan(
    ctx: CommandContext,
    args: CustomizableModsScanArgs,
) -> Result<Vec<CustomizableModsMatch>, CommandError> {
    ctx.backend().spawn_cpu(move || scan(args)).await?
}

#[specta::specta]
pub async fn customizable_mods_cache_current(
    ctx: CommandContext,
    args: CustomizableModsCacheCurrentArgs,
) -> Result<Vec<CustomizableModsCacheCurrent>, CommandError> {
    ctx.backend().spawn_cpu(move || cache_current(args)).await?
}

#[specta::specta]
pub async fn customizable_mods_invalidate(
    ctx: CommandContext,
    args: CustomizableModsCacheCurrentArgs,
) -> Result<u32, CommandError> {
    ctx.backend().spawn_cpu(move || invalidate(args)).await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        customizable_mods_scan,
        customizable_mods_cache_current,
        customizable_mods_invalidate
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "whmm-customizable-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pack_bytes(names: &[&str]) -> Vec<u8> {
        let mut index = Vec::new();
        for name in names {
            index.extend_from_slice(&0i32.to_le_bytes());
            index.push(0); // WH3 compression flag
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut bytes = b"PFH5".to_vec();
        bytes.extend_from_slice(&0i32.to_le_bytes()); // byte mask
        bytes.extend_from_slice(&0i32.to_le_bytes()); // reference count
        bytes.extend_from_slice(&0i32.to_le_bytes()); // dependency bytes
        bytes.extend_from_slice(&(names.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&(index.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&index);
        bytes
    }

    fn args(user_data: &Path, pack: &Path, tables: &[&str]) -> CustomizableModsScanArgs {
        CustomizableModsScanArgs {
            game: "wh3".into(),
            user_data_path: user_data.to_string_lossy().into_owned(),
            tables: tables.iter().map(|table| (*table).to_owned()).collect(),
            packs: vec![CustomizableModsPack {
                path: pack.to_string_lossy().into_owned(),
            }],
        }
    }

    #[test]
    fn same_pack_stamp_with_a_different_table_set_is_recomputed() {
        let dir = temp_dir("table-set");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(
            &pack,
            pack_bytes(&[
                "db\\a_tables\\data__",
                "db\\b_tables\\data__",
                "whmmflows\\f.json",
            ]),
        )
        .unwrap();
        let a = scan(args(&user_data, &pack, &["a_tables"])).unwrap();
        assert_eq!(a[0].tables, vec!["db\\a_tables\\", "whmmflows\\"]);
        let b = scan(args(&user_data, &pack, &["b_tables"])).unwrap();
        assert_eq!(b[0].tables, vec!["db\\b_tables\\", "whmmflows\\"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_entry_only_hits_for_canonical_scope_and_consistent_results() {
        let legacy = CacheEntry {
            size: 12.0,
            last_changed_local: 5.0,
            customizable_tables: vec!["db\\arbitrary_tables\\".into()],
            tables: None,
        };
        assert!(!matches_cache_scope(
            &legacy,
            &CANONICAL_TABLES
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
        ));
        let safe = CacheEntry {
            customizable_tables: vec!["whmmflows\\".into()],
            ..legacy
        };
        assert!(matches_cache_scope(
            &safe,
            &CANONICAL_TABLES
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
        ));
        assert!(!matches_cache_scope(&safe, &["other_tables".into()]));
        let out_of_order = CacheEntry {
            customizable_tables: vec![
                "db\\campaign_group_unique_agents_tables\\".into(),
                "db\\units_to_groupings_military_permissions_tables\\".into(),
            ],
            ..safe
        };
        assert!(!matches_cache_scope(
            &out_of_order,
            &CANONICAL_TABLES
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
        ));
    }

    #[test]
    fn cache_current_restats_without_opening_pack_index() {
        let dir = temp_dir("freshness");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(&pack, pack_bytes(&["db\\a_tables\\data__"])).unwrap();
        scan(args(&user_data, &pack, &["a_tables"])).unwrap();
        let current = cache_current(CustomizableModsCacheCurrentArgs {
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: vec![pack.to_string_lossy().into_owned()],
        })
        .unwrap();
        assert!(current[0].current);
        fs::OpenOptions::new()
            .append(true)
            .open(&pack)
            .unwrap()
            .write_all(b"changed")
            .unwrap();
        let stale = cache_current(CustomizableModsCacheCurrentArgs {
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: vec![pack.to_string_lossy().into_owned()],
        })
        .unwrap();
        assert!(!stale[0].current);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalidation_removes_customizable_record_even_when_stamp_is_unchanged() {
        let dir = temp_dir("invalidate");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(&pack, pack_bytes(&["db\\a_tables\\data__"])).unwrap();
        scan(args(&user_data, &pack, &["a_tables"])).unwrap();
        assert_eq!(
            invalidate(CustomizableModsCacheCurrentArgs {
                user_data_path: user_data.to_string_lossy().into_owned(),
                paths: vec![pack.to_string_lossy().into_owned()],
            })
            .unwrap(),
            1
        );
        let current = cache_current(CustomizableModsCacheCurrentArgs {
            user_data_path: user_data.to_string_lossy().into_owned(),
            paths: vec![pack.to_string_lossy().into_owned()],
        })
        .unwrap();
        assert!(!current[0].current);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_cache_publish_keeps_scan_results_and_retries_on_warm_call() {
        let dir = temp_dir("publish-retry");
        let user_data = dir.join("userData");
        fs::create_dir_all(&user_data).unwrap();
        let cache_dir = user_data.join(CACHE_FILE);
        fs::create_dir(&cache_dir).unwrap();
        let pack = dir.join("mod.pack");
        fs::write(&pack, pack_bytes(&["db\\a_tables\\data__"])).unwrap();
        let args = args(&user_data, &pack, &["a_tables"]);
        let first = scan(args.clone()).unwrap();
        assert_eq!(first[0].tables, vec!["db\\a_tables\\"]);
        assert!(cache_dir.is_dir());
        fs::remove_dir(&cache_dir).unwrap();
        let warm = scan(args).unwrap();
        assert_eq!(warm[0].tables, vec!["db\\a_tables\\"]);
        assert!(cache_dir.is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}
