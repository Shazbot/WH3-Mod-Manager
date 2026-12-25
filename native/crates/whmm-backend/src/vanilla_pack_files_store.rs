//! Main-process WVFC writer. The readers stay in `vanilla_pack_cache`; this module batches manifest pack reads,
//! merges decoded v4 entries, then publishes one zstd level-1 file.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::fs_safe::write_file_streaming_opt_with;
use whmm_core::js::node_mtime_ms;
use whmm_core::pack::{DEFAULT_MAX_INDEX_BYTES, PackGame, PackReader};
use whmm_core::vanilla_pack_files_cache::{
    self as wvfc, Entry, ExpandedEntry, PackedFile, VanillaPackFilesCache,
};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::VanillaPackFilesCacheProgress;
use crate::file_identity::node_resolve;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{CacheRegistry, GuardedRename, registry_key};

static WRITER_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static GENERATIONS: OnceLock<Mutex<HashMap<String, (String, u64)>>> = OnceLock::new();

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheEnsureArgs {
    pub game: String,
    pub data_folder: String,
    pub pack_names: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub pack_paths: Option<Vec<String>>,
    pub user_data_path: String,
    #[specta(type = f64)]
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheSkipped {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheEnsureResult {
    pub status: String,
    pub path: String,
    pub refreshed: u32,
    pub kept: u32,
    pub skipped: Vec<VanillaPackFilesCacheSkipped>,
    pub detail: Option<String>,
}

#[derive(Clone)]
struct WorkItem {
    path: String,
    key: String,
    stamp: Option<(u64, f64)>,
}
struct ReadResult {
    path: String,
    entry: Option<Entry>,
    reason: Option<String>,
}

#[cfg(test)]
fn is_stamp_hit(entry: &Entry, size: u64, mtime: f64) -> bool {
    match entry {
        Entry::Expanded(e) => e.size == size as f64 && e.last_changed_local == mtime,
        Entry::NamesOnly(_) => false,
    }
}

fn generation_key(user_data_path: &str) -> String {
    let path = PathBuf::from(user_data_path).join("vanilla-pack-files-cache.bin");
    node_resolve(&path.to_string_lossy())
}

fn generation_current(user_data_path: &str, game: &str, generation: u64) -> bool {
    let key = generation_key(user_data_path);
    GENERATIONS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map(|state| state.get(&key) == Some(&(game.to_owned(), generation)))
        .unwrap_or(false)
}

fn progress(ctx: &CommandContext, phase: &str, done: u32, total: u32) {
    ctx.emit(&VanillaPackFilesCacheProgress {
        request_id: ctx.request_id().map(str::to_owned),
        phase: phase.to_owned(),
        done,
        total,
    });
}

fn failed(path: &str, detail: impl Into<String>) -> VanillaPackFilesCacheEnsureResult {
    VanillaPackFilesCacheEnsureResult {
        status: "failed".into(),
        path: path.into(),
        refreshed: 0,
        kept: 0,
        skipped: Vec::new(),
        detail: Some(detail.into()),
    }
}

fn pack_entry(path: &str, game: PackGame) -> Result<(u64, f64, Entry), String> {
    let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("path is not a regular file".into());
    }
    let size = metadata.len();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(node_mtime_ms)
        .ok_or_else(|| "mtime is unavailable".to_string())?;
    if size > ((1u64 << 53) - 1) {
        return Err("file size exceeds JavaScript safe integer range".into());
    }
    let reader =
        PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES).map_err(|e| e.to_string())?;
    let index = reader.index();
    let header = &index.header;
    let ref_file_count = u32::try_from(header.ref_file_count)
        .map_err(|_| "reference count is out of range".to_string())?;
    let pack_file_count =
        u32::try_from(header.file_count).map_err(|_| "file count is out of range".to_string())?;
    let dependency_index_size = u32::try_from(header.dependency_index_size)
        .map_err(|_| "dependency index size is out of range".to_string())?;
    let entry = Entry::Expanded(ExpandedEntry {
        size: size as f64,
        last_changed_local: mtime,
        header: header.signature.to_vec(),
        byte_mask: header.byte_mask,
        ref_file_count,
        pack_file_index_size: dependency_index_size,
        pack_file_count,
        header_buffer: header.header_buffer.to_vec(),
        dependency_packs: index.dependencies.clone(),
        packed_files: index
            .entries
            .iter()
            .map(|e| PackedFile {
                name: e.name.clone(),
                file_size: e.file_size,
                start_pos: e.start_pos as f64,
                is_compressed: e.is_compressed,
            })
            .collect(),
    });
    Ok((size, mtime, entry))
}

fn current_stamp(path: &str) -> Option<(u64, f64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime = metadata.modified().ok().and_then(node_mtime_ms)?;
    Some((metadata.len(), mtime))
}

fn write_cache(
    path: &Path,
    bytes: &[u8],
    user_data_path: &str,
    game: &str,
    generation: u64,
    registry: &CacheRegistry,
    cancelled: &impl Fn() -> bool,
) -> Result<bool, String> {
    let compressed = whmm_core::zstd_codec::compress(bytes, 1)?;
    if cancelled() {
        return Ok(false);
    }
    let path_text = path.to_string_lossy().into_owned();
    let declined = std::cell::Cell::new(false);
    let mut fs = GuardedRename(|from: &Path, to: &Path| {
        let current = GENERATIONS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .map_err(|_| std::io::Error::other("WVFC generation lock poisoned"))?;
        if cancelled()
            || current.get(&generation_key(user_data_path)) != Some(&(game.to_owned(), generation))
        {
            declined.set(true);
            return Err(std::io::Error::other("publish declined"));
        }
        registry.release(&registry_key(&path_text));
        let result = std::fs::rename(from, to);
        drop(current);
        result
    });
    match write_file_streaming_opt_with(&mut fs, path, false, |sink| sink(&compressed)) {
        Ok(()) => Ok(true),
        Err(_) if declined.get() => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

fn ensure_inner(
    args: VanillaPackFilesCacheEnsureArgs,
    ctx: CommandContext,
    registry: &CacheRegistry,
) -> VanillaPackFilesCacheEnsureResult {
    let cache_path = PathBuf::from(&args.user_data_path).join("vanilla-pack-files-cache.bin");
    let cache_path_text = cache_path.to_string_lossy().into_owned();
    if ctx.is_cancelled() || !generation_current(&args.user_data_path, &args.game, args.generation)
    {
        return VanillaPackFilesCacheEnsureResult {
            status: "cancelled".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: 0,
            skipped: Vec::new(),
            detail: None,
        };
    }
    let Some(game) = PackGame::from_id(&args.game) else {
        return failed(&cache_path_text, format!("unsupported game {}", args.game));
    };

    let mut manifest = Vec::new();
    for name in &args.pack_names {
        let resolved = node_resolve(&Path::new(&args.data_folder).join(name).to_string_lossy());
        let stamp = current_stamp(&resolved);
        manifest.push(WorkItem {
            key: resolved.to_lowercase().replace('/', "\\"),
            path: resolved,
            stamp,
        });
    }
    let selected_keys = match &args.pack_paths {
        Some(paths) => {
            let manifest_keys: std::collections::HashSet<_> =
                manifest.iter().map(|item| item.key.clone()).collect();
            let mut selected = std::collections::HashSet::new();
            let mut ordered = Vec::new();
            for path in paths {
                let key = node_resolve(path).to_lowercase().replace('/', "\\");
                if !manifest_keys.contains(&key) {
                    return failed(
                        &cache_path_text,
                        format!("pack path is not in the manifest: {path}"),
                    );
                }
                if selected.insert(key.clone()) {
                    ordered.push(key);
                }
            }
            Some(ordered)
        }
        None => None,
    };

    let mut skipped = Vec::new();
    let (cache_reader, cache_reset) = match VanillaPackFilesCache::open_path(&cache_path) {
        Ok(cache) => (Some(cache), false),
        Err(whmm_core::vanilla_db_cache::reader::OpenFailure::Miss(reason))
            if reason == "file not found" =>
        {
            (None, false)
        }
        Err(whmm_core::vanilla_db_cache::reader::OpenFailure::Miss(reason)) => {
            skipped.push(VanillaPackFilesCacheSkipped {
                path: cache_path_text.clone(),
                reason,
            });
            (None, true)
        }
        Err(whmm_core::vanilla_db_cache::reader::OpenFailure::Io(reason)) => {
            return failed(&cache_path_text, reason);
        }
    };

    let work: Vec<_> = if let Some(selected) = selected_keys {
        selected
            .iter()
            .filter_map(|key| manifest.iter().find(|item| &item.key == key))
            .cloned()
            .collect()
    } else {
        manifest
            .iter()
            .filter(|item| item.stamp.is_some())
            .cloned()
            .collect()
    };
    let mut pending = Vec::new();
    for item in work.iter().cloned() {
        if let (Some((size, mtime)), Some(cache)) = (item.stamp, cache_reader.as_ref()) {
            if let Some(record) = cache.find_record(&item.path) {
                if record.has_expanded_index
                    && record.size == size as f64
                    && record.last_changed_local == mtime
                {
                    continue;
                }
            }
        }
        pending.push(item);
    }
    if ctx.is_cancelled() || !generation_current(&args.user_data_path, &args.game, args.generation)
    {
        return VanillaPackFilesCacheEnsureResult {
            status: "cancelled".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: cache_reader
                .as_ref()
                .map_or(0, |cache| cache.records().len() as u32),
            skipped,
            detail: None,
        };
    }
    if pending.is_empty() && !cache_reset {
        return VanillaPackFilesCacheEnsureResult {
            status: "hit".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: cache_reader
                .as_ref()
                .map_or(0, |cache| cache.records().len() as u32),
            skipped,
            detail: None,
        };
    }
    if let Err(error) = std::fs::create_dir_all(&args.user_data_path) {
        return failed(&cache_path_text, error.to_string());
    }

    let mut total = pending.len() as u32;
    progress(&ctx, "reading-packs", 0, total);
    let done = std::sync::atomic::AtomicU32::new(0);
    let generation_game = args.game.clone();
    let generation_id = args.generation;
    let read_results: Vec<ReadResult> = pending
        .par_iter()
        .map(|item| {
            if ctx.is_cancelled()
                || !generation_current(&args.user_data_path, &generation_game, generation_id)
            {
                return ReadResult {
                    path: item.path.clone(),
                    entry: None,
                    reason: Some("cancelled".into()),
                };
            }
            let result = pack_entry(&item.path, game).and_then(|(size, mtime, entry)| {
                if current_stamp(&item.path) != Some((size, mtime)) {
                    return Err("pack changed while its index was read".into());
                }
                wvfc::validate_entry(&entry)?;
                Ok(entry)
            });
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress(&ctx, "reading-packs", n, total);
            match result {
                Ok(entry) => ReadResult {
                    path: item.path.clone(),
                    entry: Some(entry),
                    reason: None,
                },
                Err(reason) => ReadResult {
                    path: item.path.clone(),
                    entry: None,
                    reason: Some(reason),
                },
            }
        })
        .collect();

    if ctx.is_cancelled() || !generation_current(&args.user_data_path, &args.game, args.generation)
    {
        progress(
            &ctx,
            "complete",
            done.load(std::sync::atomic::Ordering::Relaxed),
            total,
        );
        return VanillaPackFilesCacheEnsureResult {
            status: "cancelled".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: cache_reader
                .as_ref()
                .map_or(0, |cache| cache.records().len() as u32),
            skipped,
            detail: None,
        };
    }
    let mut refreshed = Vec::new();
    for result in read_results {
        if let Some(entry) = result.entry {
            refreshed.push((result.path, entry));
        } else if let Some(reason) = result.reason.filter(|reason| reason != "cancelled") {
            skipped.push(VanillaPackFilesCacheSkipped {
                path: result.path,
                reason,
            });
        }
    }
    if refreshed.is_empty() && !cache_reset {
        return VanillaPackFilesCacheEnsureResult {
            status: "hit".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: cache_reader
                .as_ref()
                .map_or(0, |cache| cache.records().len() as u32),
            skipped,
            detail: None,
        };
    }
    let mut cache = Vec::new();
    let mut cache_order = Vec::new();
    if let Some(reader) = cache_reader {
        let mut malformed_keys = std::collections::HashSet::new();
        for record in reader.records() {
            cache_order.push(record.pack_path.clone());
            match reader.decode_record(record) {
                Ok(entry) => cache.push((record.pack_path.clone(), entry)),
                Err(reason) => {
                    malformed_keys.insert(record.pack_path.to_lowercase().replace('/', "\\"));
                    skipped.push(VanillaPackFilesCacheSkipped {
                        path: record.pack_path.clone(),
                        reason,
                    });
                }
            }
        }
        let refreshed_keys: std::collections::HashSet<_> = refreshed
            .iter()
            .map(|(path, _)| path.to_lowercase().replace('/', "\\"))
            .collect();
        let repair: Vec<_> = work
            .iter()
            .filter(|item| {
                malformed_keys.contains(&item.key)
                    && !refreshed_keys.contains(&item.key)
                    && item.stamp.is_some()
            })
            .cloned()
            .collect();
        if !repair.is_empty() {
            total = total.saturating_add(repair.len() as u32);
            progress(
                &ctx,
                "reading-packs",
                done.load(std::sync::atomic::Ordering::Relaxed),
                total,
            );
            for item in repair {
                if ctx.is_cancelled()
                    || !generation_current(&args.user_data_path, &args.game, args.generation)
                {
                    progress(
                        &ctx,
                        "complete",
                        done.load(std::sync::atomic::Ordering::Relaxed),
                        total,
                    );
                    return VanillaPackFilesCacheEnsureResult {
                        status: "cancelled".into(),
                        path: cache_path_text,
                        refreshed: 0,
                        kept: cache.len() as u32,
                        skipped,
                        detail: None,
                    };
                }
                match pack_entry(&item.path, game).and_then(|(size, mtime, entry)| {
                    if current_stamp(&item.path) != Some((size, mtime)) {
                        return Err("pack changed while its index was read".into());
                    }
                    wvfc::validate_entry(&entry)?;
                    Ok(entry)
                }) {
                    Ok(entry) => refreshed.push((item.path.clone(), entry)),
                    Err(reason) => skipped.push(VanillaPackFilesCacheSkipped {
                        path: item.path.clone(),
                        reason,
                    }),
                }
                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                progress(&ctx, "reading-packs", n, total);
            }
        }
    }
    if refreshed.is_empty() && cache_reset {
        // A corrupt directory cannot be merged; publish a valid empty cache so it is not retried forever.
    } else if refreshed.is_empty() {
        return VanillaPackFilesCacheEnsureResult {
            status: "hit".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: cache.len() as u32,
            skipped,
            detail: None,
        };
    }
    progress(&ctx, "writing", total, total);
    let refreshed_count = refreshed.len();
    let merged = wvfc::merge_with_order(cache_order, cache, refreshed);
    let encoded = match wvfc::encode(&merged) {
        Ok(encoded) => encoded,
        Err(error) => return failed(&cache_path_text, error),
    };
    let publish = write_cache(
        &cache_path,
        &encoded,
        &args.user_data_path,
        &args.game,
        args.generation,
        registry,
        &|| ctx.is_cancelled(),
    );
    let result = match publish {
        Ok(true) => VanillaPackFilesCacheEnsureResult {
            status: "written".into(),
            path: cache_path_text,
            refreshed: refreshed_count as u32,
            kept: merged.len().saturating_sub(refreshed_count) as u32,
            skipped,
            detail: None,
        },
        Ok(false) => VanillaPackFilesCacheEnsureResult {
            status: "cancelled".into(),
            path: cache_path_text,
            refreshed: 0,
            kept: merged.len() as u32,
            skipped,
            detail: None,
        },
        Err(error) => failed(&cache_path_text, error),
    };
    progress(&ctx, "complete", total, total);
    result
}

/// Builds the current game's missing or stale WVFC records, then publishes at most once.
#[specta::specta]
pub async fn vanilla_pack_files_cache_ensure(
    ctx: CommandContext,
    args: VanillaPackFilesCacheEnsureArgs,
) -> Result<VanillaPackFilesCacheEnsureResult, CommandError> {
    {
        let generation_key = generation_key(&args.user_data_path);
        let mut current = GENERATIONS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .map_err(|_| CommandError::internal("WVFC generation lock poisoned"))?;
        if current
            .get(&generation_key)
            .is_some_and(|(_, generation)| args.generation < *generation)
        {
            return Ok(VanillaPackFilesCacheEnsureResult {
                status: "cancelled".into(),
                path: PathBuf::from(&args.user_data_path)
                    .join("vanilla-pack-files-cache.bin")
                    .to_string_lossy()
                    .into_owned(),
                refreshed: 0,
                kept: 0,
                skipped: Vec::new(),
                detail: None,
            });
        }
        current.insert(generation_key, (args.game.clone(), args.generation));
    }
    let _writer = WRITER_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let backend = ctx.backend().clone();
    let state = backend.clone();
    let user_data_path = args.user_data_path.clone();
    let game = args.game.clone();
    let generation = args.generation;
    backend
        .spawn_heavy(move || {
            if ctx.is_cancelled() || !generation_current(&user_data_path, &game, generation) {
                return VanillaPackFilesCacheEnsureResult {
                    status: "cancelled".into(),
                    path: PathBuf::from(&args.user_data_path)
                        .join("vanilla-pack-files-cache.bin")
                        .to_string_lossy()
                        .into_owned(),
                    refreshed: 0,
                    kept: 0,
                    skipped: Vec::new(),
                    detail: None,
                };
            }
            ensure_inner(args, ctx, &state.shared.caches)
        })
        .await
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![vanilla_pack_files_cache_ensure]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn generation_is_scoped_to_game_and_number() {
        GENERATIONS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap()
            .insert(generation_key("temp-a"), ("wh3".into(), 5));
        assert!(generation_current("temp-a", "wh3", 5));
        assert!(!generation_current("temp-a", "wh2", 5));
        assert!(!generation_current("temp-a", "wh3", 4));
        assert!(!generation_current("temp-b", "wh3", 5));
    }

    #[test]
    fn stamp_hit_requires_expanded_entry_and_exact_size_and_mtime() {
        let expanded = Entry::Expanded(ExpandedEntry {
            size: 12.0,
            last_changed_local: 1700000000000.5,
            header: Vec::new(),
            byte_mask: 0,
            ref_file_count: 0,
            pack_file_index_size: 0,
            pack_file_count: 0,
            header_buffer: Vec::new(),
            dependency_packs: Vec::new(),
            packed_files: Vec::new(),
        });
        let names = Entry::NamesOnly(whmm_core::vanilla_pack_files_cache::NamesOnlyEntry {
            size: 12.0,
            last_changed_local: 1700000000000.5,
            packed_file_names: vec!["a".into()],
        });
        assert!(is_stamp_hit(&expanded, 12, 1700000000000.5));
        assert!(!is_stamp_hit(&expanded, 13, 1700000000000.5));
        assert!(!is_stamp_hit(&expanded, 12, 1700000000001.0));
        assert!(!is_stamp_hit(&names, 12, 1700000000000.5));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "whmm-wvfc-{}-{tag}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn names_entry(name: &str) -> Entry {
        Entry::NamesOnly(whmm_core::vanilla_pack_files_cache::NamesOnlyEntry {
            size: 12.0,
            last_changed_local: 1700000000000.5,
            packed_file_names: vec![name.into()],
        })
    }

    #[test]
    fn publish_releases_the_registry_handle_before_atomic_replace() {
        use crate::vanilla_cache::{Entry as RegistryEntry, Reader};
        let root = temp_dir("registry");
        let path = root.join("vanilla-pack-files-cache.bin");
        let user_data = root.to_string_lossy().into_owned();
        let old_raw = wvfc::encode(&[("old".into(), names_entry("old"))]).unwrap();
        let old_compressed = whmm_core::zstd_codec::compress(&old_raw, 1).unwrap();
        std::fs::write(&path, old_compressed).unwrap();
        let reader = Arc::new(VanillaPackFilesCache::open_path(&path).unwrap());
        let registry = CacheRegistry::default();
        let key = registry_key(&path.to_string_lossy());
        registry.insert(
            key.clone(),
            RegistryEntry {
                reader: Reader::PackFiles(reader),
                stamp: None,
                identity: None,
                index_identity: None,
            },
        );
        GENERATIONS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap()
            .insert(generation_key(&user_data), ("wh3".into(), 7));
        let new_raw = wvfc::encode(&[("new".into(), names_entry("new"))]).unwrap();
        assert!(write_cache(&path, &new_raw, &user_data, "wh3", 7, &registry, &|| false).unwrap());
        assert!(registry.get(&key).is_none());
        let result = VanillaPackFilesCache::open_path(&path)
            .unwrap()
            .decode_all()
            .unwrap();
        assert_eq!(result[0].0, "new");
        std::fs::remove_dir_all(root).unwrap();
    }

    fn copy_fixture_pack(data_folder: &Path, name: &str, fixture: &str) -> String {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../test/fixtures/overwritePack")
            .join(fixture);
        let destination = data_folder.join(name);
        std::fs::copy(source, &destination).unwrap();
        destination.to_string_lossy().into_owned()
    }

    fn command_args(
        data: &Path,
        user_data: &Path,
        names: &[&str],
        paths: Option<Vec<String>>,
        generation: u64,
    ) -> String {
        serde_json::json!({
            "game": "wh3", "dataFolder": data, "packNames": names, "packPaths": paths,
            "userDataPath": user_data, "generation": generation
        })
        .to_string()
    }

    #[tokio::test]
    async fn concurrent_ensure_commands_merge_both_pack_batches() {
        let root = temp_dir("concurrent");
        let data = root.join("data");
        let user_data = root.join("userData");
        std::fs::create_dir(&data).unwrap();
        std::fs::create_dir(&user_data).unwrap();
        let one = copy_fixture_pack(&data, "one.pack", "pfh5-two-tables.pack");
        let two = copy_fixture_pack(&data, "two.pack", "pfh5-several-operations-one-table.pack");
        let backend = crate::Backend::new("test", Arc::new(crate::NullSink));
        let first_args = command_args(
            &data,
            &user_data,
            &["one.pack", "two.pack"],
            Some(vec![one]),
            41,
        );
        let second_args = command_args(
            &data,
            &user_data,
            &["one.pack", "two.pack"],
            Some(vec![two]),
            41,
        );
        let first = backend.call("vanilla_pack_files_cache_ensure", &first_args, Some("one"));
        let second = backend.call("vanilla_pack_files_cache_ensure", &second_args, Some("two"));
        let (first, second) = tokio::join!(first, second);
        let first: VanillaPackFilesCacheEnsureResult =
            serde_json::from_str(&first.unwrap()).unwrap();
        let second: VanillaPackFilesCacheEnsureResult =
            serde_json::from_str(&second.unwrap()).unwrap();
        assert_eq!(first.status, "written");
        assert_eq!(second.status, "written");
        let cache =
            VanillaPackFilesCache::open_path(&user_data.join("vanilla-pack-files-cache.bin"))
                .unwrap();
        let entries = cache.decode_all().unwrap();
        assert_eq!(entries.len(), 2);
        for (_, entry) in entries {
            let Entry::Expanded(expanded) = entry else {
                panic!("expected expanded pack record")
            };
            assert_eq!(expanded.header, b"PFH5");
            assert_eq!(
                expanded.pack_file_count as usize,
                expanded.packed_files.len()
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn explicit_subset_order_is_preserved_in_the_written_cache() {
        let root = temp_dir("subset-order");
        let data = root.join("data");
        let user_data = root.join("userData");
        std::fs::create_dir(&data).unwrap();
        std::fs::create_dir(&user_data).unwrap();
        let one = copy_fixture_pack(&data, "one.pack", "pfh5-two-tables.pack");
        let two = copy_fixture_pack(&data, "two.pack", "pfh5-several-operations-one-table.pack");
        let backend = crate::Backend::new("test", Arc::new(crate::NullSink));
        let args = command_args(
            &data,
            &user_data,
            &["one.pack", "two.pack"],
            Some(vec![two.clone(), one.clone(), two.clone()]),
            42,
        );
        let result: VanillaPackFilesCacheEnsureResult = serde_json::from_str(
            &backend
                .call(
                    "vanilla_pack_files_cache_ensure",
                    &args,
                    Some("subset-order"),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result.status, "written");
        let cache =
            VanillaPackFilesCache::open_path(&user_data.join("vanilla-pack-files-cache.bin"))
                .unwrap();
        let entries = cache.decode_all().unwrap();
        let expected = [node_resolve(&two), node_resolve(&one)];
        let actual: Vec<_> = entries.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(actual, expected);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[derive(Default)]
    struct CancelOnReadProgress {
        backend: Mutex<Option<crate::Backend>>,
    }

    impl crate::EventSink for CancelOnReadProgress {
        fn emit(&self, name: &str, payload_json: String) {
            if name != "vanilla_pack_files_cache_progress" {
                return;
            }
            let payload: serde_json::Value = serde_json::from_str(&payload_json).unwrap();
            if payload["phase"] == "reading-packs" && payload["done"] == 0 {
                if let (Some(backend), Some(request_id)) = (
                    self.backend.lock().unwrap().as_ref(),
                    payload["requestId"].as_str(),
                ) {
                    backend.cancel(request_id);
                }
            }
        }
    }

    #[tokio::test]
    async fn cancellation_during_reading_leaves_existing_cache_bytes_unchanged() {
        let root = temp_dir("cancel");
        let data = root.join("data");
        let user_data = root.join("userData");
        std::fs::create_dir(&data).unwrap();
        std::fs::create_dir(&user_data).unwrap();
        copy_fixture_pack(&data, "one.pack", "pfh5-two-tables.pack");
        let cache_path = user_data.join("vanilla-pack-files-cache.bin");
        let initial = whmm_core::zstd_codec::compress(
            &wvfc::encode(&[("legacy.pack".into(), names_entry("keep"))]).unwrap(),
            1,
        )
        .unwrap();
        std::fs::write(&cache_path, &initial).unwrap();
        let sink = Arc::new(CancelOnReadProgress::default());
        let backend = crate::Backend::new("test", sink.clone());
        *sink.backend.lock().unwrap() = Some(backend.clone());
        let response = backend
            .call(
                "vanilla_pack_files_cache_ensure",
                &command_args(&data, &user_data, &["one.pack"], None, 42),
                Some("cancel-wvfc"),
            )
            .await
            .unwrap();
        let response: VanillaPackFilesCacheEnsureResult = serde_json::from_str(&response).unwrap();
        assert_eq!(response.status, "cancelled");
        assert_eq!(std::fs::read(&cache_path).unwrap(), initial);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn obsolete_cache_is_rebuilt_and_malformed_records_are_salvaged_around() {
        let root = temp_dir("corrupt");
        let data = root.join("data");
        let user_data = root.join("userData");
        std::fs::create_dir(&data).unwrap();
        std::fs::create_dir(&user_data).unwrap();
        let one = copy_fixture_pack(&data, "one.pack", "pfh5-two-tables.pack");
        let two = copy_fixture_pack(&data, "two.pack", "pfh5-several-operations-one-table.pack");
        let cache_path = user_data.join("vanilla-pack-files-cache.bin");

        // A directory-level version miss is disposable; the current manifest is warmed into a new v4 file.
        std::fs::write(&cache_path, b"obsolete cache bytes").unwrap();
        let backend = crate::Backend::new("test", Arc::new(crate::NullSink));
        let args = command_args(&data, &user_data, &["one.pack", "two.pack"], None, 43);
        let response = backend
            .call(
                "vanilla_pack_files_cache_ensure",
                &args,
                Some("repair-obsolete"),
            )
            .await
            .unwrap();
        let response: VanillaPackFilesCacheEnsureResult = serde_json::from_str(&response).unwrap();
        assert_eq!(response.status, "written");
        assert_eq!(
            VanillaPackFilesCache::open_path(&cache_path)
                .unwrap()
                .decode_all()
                .unwrap()
                .len(),
            2
        );

        // Make one indexed record malformed while keeping the record directory readable. A later write must retain
        // the independent legacy entry and rebuild the current manifest record whose directory stamp looked current.
        let (size, mtime, entry) = pack_entry(&one, PackGame::Wh3).unwrap();
        let (_, _, mut stale_entry) = pack_entry(&two, PackGame::Wh3).unwrap();
        let Entry::Expanded(stale) = &mut stale_entry else {
            panic!("expected expanded stale record")
        };
        stale.last_changed_local -= 1.0;
        let mut bytes = wvfc::encode(&[
            (one.clone(), entry),
            ("foreign/legacy.pack".into(), names_entry("keep-me")),
            (two.clone(), stale_entry),
        ])
        .unwrap();
        let first_record_end = 17 + u32::from_le_bytes(bytes[13..17].try_into().unwrap()) as usize;
        bytes[first_record_end - 1] = 2;
        std::fs::write(
            &cache_path,
            whmm_core::zstd_codec::compress(&bytes, 1).unwrap(),
        )
        .unwrap();
        let response = backend
            .call(
                "vanilla_pack_files_cache_ensure",
                &args,
                Some("repair-record"),
            )
            .await
            .unwrap();
        let response: VanillaPackFilesCacheEnsureResult = serde_json::from_str(&response).unwrap();
        assert_eq!(response.status, "written");
        assert!(response.skipped.iter().any(|skipped| skipped.path == one));
        let result = VanillaPackFilesCache::open_path(&cache_path)
            .unwrap()
            .decode_all()
            .unwrap();
        assert_eq!(
            result
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            [one.as_str(), "foreign/legacy.pack", two.as_str()]
        );
        assert!(matches!(result[1].1, Entry::NamesOnly(_)));
        let Entry::Expanded(repaired) = &result[0].1 else {
            panic!("expected rebuilt record")
        };
        assert_eq!(repaired.size, size as f64);
        assert_eq!(repaired.last_changed_local, mtime);
        std::fs::remove_dir_all(root).unwrap();
    }
}
