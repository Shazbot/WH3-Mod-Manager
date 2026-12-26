//! The memory cache. Ports the applicable cases of `test/automation/{cacheService,visualCache}.node.test.ts`; those
//! about disk caches and the app's cache files have nothing to test here.
mod common;
#[path = "../../whmm-core/src/rmv2/testmodel.rs"]
mod testmodel;

use std::fs::File;
use std::sync::Arc;

use common::Workspace;
use serde_json::{json, Value as J};
use testmodel::{model, TestPart};
use whmm_automation::cache::{Key, Kind, MemoryCache};
use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::references::disk::DiskReferences;
use whmm_automation::registry::execute;
use whmm_automation::tables::cached_table;
use whmm_automation::{AutomationError, CancelToken, Code, Context, Json};
use whmm_platform::file_identity;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

const TABLE: &str = "db\\_kv_rules_tables\\data";
const MODEL: &str = "variantmeshes\\a.rigid_model_v2";

fn pack(path: &str, files: &[(&str, &[u8])]) {
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let entries: Vec<PackWriteEntry> = files
        .iter()
        .map(|(name, bytes)| PackWriteEntry::buffer(*name, bytes.to_vec(), false))
        .collect();
    write_raw_pack(path, &entries, &metadata).unwrap();
}

/// `_kv_rules_tables` version 0: `key: StringU8, value: F32`.
fn table(key: &str) -> Vec<u8> {
    let mut out = vec![1];
    out.extend(1_i32.to_le_bytes());
    out.extend((key.len() as u16).to_le_bytes());
    out.extend(key.bytes());
    out.extend(1.5_f32.to_le_bytes());
    out
}

fn context(cache: Option<&Arc<MemoryCache>>) -> Context {
    let mut context = common::context(None, None);
    if let Some(cache) = cache {
        context.set_cache(cache.clone());
    }
    context
}

fn run(context: &Context, request: &J) -> Result<String, Code> {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    execute(context, &input)
        .map(|outcome| outcome.data.to_json())
        .map_err(|error| error.code)
}

fn read(path: &str) -> J {
    json!({"operation": "pack_read_table", "packPath": path, "tablePath": TABLE})
}

fn stat(cache: &MemoryCache, path: &[&str]) -> u64 {
    let stats: J = serde_json::from_str(&cache.stats().to_json()).unwrap();
    path.iter()
        .fold(&stats, |value, key| &value[*key])
        .as_u64()
        .unwrap()
}

#[test]
fn a_second_request_hits_and_gives_the_same_result() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    pack(&path, &[(TABLE, &table("one")), ("text\\a.txt", b"a")]);
    let cache = Arc::new(MemoryCache::new(1, false));

    let first = run(&context(Some(&cache)), &read(&path)).unwrap();
    assert_eq!(stat(&cache, &["misses", "packIndexes"]), 1);
    assert_eq!(stat(&cache, &["misses", "typedTables"]), 1);
    assert_eq!(stat(&cache, &["sourceFallbacks"]), 1);
    let second = run(&context(Some(&cache)), &read(&path)).unwrap();
    assert_eq!(stat(&cache, &["hits", "packIndexes"]), 1);
    assert_eq!(stat(&cache, &["hits", "typedTables"]), 1);
    assert_eq!(stat(&cache, &["sourceFallbacks"]), 1);
    assert_eq!(first, second);
    assert_eq!(first, run(&context(None), &read(&path)).unwrap());
    assert!(cache.retained_bytes() > 0);

    // Another payload limit is another table.
    let mut limited = context(Some(&cache));
    limited.max_payload_bytes = 1 << 20;
    assert_eq!(first, run(&limited, &read(&path)).unwrap());
    assert_eq!(stat(&cache, &["sourceFallbacks"]), 2);
}

#[test]
fn a_file_replaced_with_the_same_size_and_time_is_read_again() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    pack(&path, &[(TABLE, &table("old"))]);
    let cache = Arc::new(MemoryCache::new(8, false));
    let old = run(&context(Some(&cache)), &read(&path)).unwrap();
    let meta = std::fs::metadata(&path).unwrap();

    let other = workspace.path("b.pack");
    pack(&other, &[(TABLE, &table("new"))]);
    std::fs::rename(&other, &path).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(meta.modified().unwrap())
        .unwrap();
    let replaced = std::fs::metadata(&path).unwrap();
    assert_eq!(replaced.len(), meta.len());
    assert_eq!(replaced.modified().unwrap(), meta.modified().unwrap());

    let new = run(&context(Some(&cache)), &read(&path)).unwrap();
    assert!(old.contains("\"old\"") && new.contains("\"new\""), "{new}");
    assert_eq!(stat(&cache, &["hits", "packIndexes"]), 0);
    assert_eq!(stat(&cache, &["hits", "typedTables"]), 0);
    // Nothing of the old file is left.
    assert_eq!(stat(&cache, &["entries", "packIndexes"]), 1);
    assert_eq!(stat(&cache, &["entries", "typedTables"]), 1);
}

#[test]
fn the_least_recently_used_are_evicted_and_an_oversized_value_is_not_kept() {
    let workspace = Workspace::new();
    let file = workspace.write("a", b"a");
    let identity = file_identity::stat(file.as_ref()).unwrap();
    let key = |entry| Key::new(&file, &identity, Kind::Table, entry, 1);
    let cache = MemoryCache::new(1, false);
    let half = 500 * 1024;
    cache.insert(key(0), Arc::new(0_u32), half);
    cache.insert(key(1), Arc::new(1_u32), half);
    assert_eq!(cache.get::<u32>(&key(0)).as_deref(), Some(&0));
    cache.insert(key(2), Arc::new(2_u32), half);
    assert!(cache.get::<u32>(&key(1)).is_none());
    assert!(cache.get::<u32>(&key(0)).is_some() && cache.get::<u32>(&key(2)).is_some());
    assert!(cache.retained_bytes() <= 1 << 20);

    cache.insert(key(3), Arc::new(3_u32), 1 << 20);
    assert!(cache.get::<u32>(&key(3)).is_none());
    assert!(cache.get::<u32>(&key(0)).is_some());
    assert_eq!(stat(&cache, &["entries", "typedTables"]), 2);
}

#[test]
fn a_table_larger_than_the_cache_is_not_kept() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    let mut rows = vec![1];
    rows.extend(20_000_i32.to_le_bytes());
    for _ in 0..20_000 {
        rows.extend(&table("row")[5..]);
    }
    pack(&path, &[(TABLE, &rows)]);
    let cache = Arc::new(MemoryCache::new(1, false));
    run(&context(Some(&cache)), &read(&path)).unwrap();
    assert_eq!(stat(&cache, &["entries", "typedTables"]), 0);
    assert!(cache.retained_bytes() <= 1 << 20);
}

#[test]
fn a_cancelled_or_failed_load_is_not_kept() {
    let workspace = Workspace::new();
    let file = workspace.write("a", b"a");
    let identity = file_identity::stat(file.as_ref()).unwrap();
    let cache = Arc::new(MemoryCache::new(8, false));
    let context = context(Some(&cache));
    let load = |payload: Result<Vec<u8>, AutomationError>| {
        cached_table(&context, &file, Some(&identity), 0, TABLE, || payload)
            .map(|table| table.rows.len())
            .map_err(|error| error.code)
    };
    let cancelled = Err(AutomationError::cancelled());
    assert_eq!(load(cancelled), Err(Code::Cancelled));
    assert!(load(Ok(vec![1, 9, 0, 0, 0])).is_err());
    assert_eq!(cache.retained_bytes(), 0);
    assert_eq!(load(Ok(table("one"))), Ok(1));
    // Kept now, so nothing is loaded.
    assert_eq!(load(Err(AutomationError::cancelled())), Ok(1));
}

#[test]
fn requests_at_the_same_time_give_the_same_result() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    pack(&path, &[(TABLE, &table("one"))]);
    let cache = Arc::new(MemoryCache::new(8, false));
    let results: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| run(&context(Some(&cache)), &read(&path)).unwrap()))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(results.iter().all(|result| *result == results[0]));
    assert_eq!(stat(&cache, &["entries", "packIndexes"]), 1);
    assert_eq!(stat(&cache, &["entries", "typedTables"]), 1);
}

#[test]
fn the_roots_of_a_request_apply_to_what_is_kept() {
    let workspace = Workspace::new();
    let path = workspace.path("packs/a.pack");
    workspace.mkdir("packs");
    pack(&path, &[(TABLE, &table("one"))]);
    let cache = Arc::new(MemoryCache::new(8, false));
    run(&context(Some(&cache)), &read(&path)).unwrap();

    let elsewhere = workspace.mkdir("elsewhere");
    let mut limited = Context::new(FilesystemPolicy::new(
        Some(vec![elsewhere]),
        None,
        CancelToken::default(),
    ));
    limited.set_cache(cache.clone());
    assert_eq!(run(&limited, &read(&path)), Err(Code::IoAccess));
}

#[test]
fn byte_sensitive_operations_do_not_use_the_cache() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    pack(&path, &[(TABLE, &table("one"))]);
    let cache = Arc::new(MemoryCache::new(8, false));
    for request in [
        json!({"operation": "pack_validate", "packPath": path}),
        json!({"operation": "pack_diff", "beforePath": path, "afterPath": path}),
        json!({"operation": "pack_clone", "packPath": path, "outputPath": workspace.path("copy.pack")}),
    ] {
        run(&context(Some(&cache)), &request).unwrap();
    }
    assert_eq!(cache.retained_bytes(), 0);
    assert_eq!(stat(&cache, &["misses", "packIndexes"]), 0);
}

#[test]
fn references_are_kept_for_a_long_lived_process_and_follow_the_file() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    let write = |texture: &str| {
        let part = TestPart {
            textures: vec![(0, texture.to_string())],
            ..TestPart::new()
        };
        let bytes = model(&[vec![part]], &[0], 0, &[], None);
        let mesh = format!("<m><VARIANT_MESH model=\"{MODEL}\"/></m>");
        pack(
            &path,
            &[
                (MODEL, &bytes),
                ("variantmeshes\\a.variantmeshdefinition", mesh.as_bytes()),
                (texture, b"dds"),
            ],
        );
    };
    write("textures\\one.dds");
    let find = |texture: &str| json!({"operation": "asset_find_references", "packPaths": [path], "targetPath": texture});
    let one_shot = Arc::new(MemoryCache::new(8, false));
    let long = Arc::new(MemoryCache::new(8, true));
    let request = find("textures\\one.dds");
    let plain = run(&context(None), &request).unwrap();
    for cache in [&one_shot, &long] {
        for _ in 0..2 {
            assert_eq!(plain, run(&context(Some(cache)), &request).unwrap());
        }
    }
    assert!(stat(&long, &["visuals", "referenceHits"]) >= 2);

    // The file is replaced by one that uses another texture.
    std::fs::remove_file(&path).unwrap();
    write("textures\\two.dds");
    let request = find("textures\\two.dds");
    let new = run(&context(Some(&long)), &request).unwrap();
    assert_eq!(new, run(&context(None), &request).unwrap());
    assert_ne!(new, plain);
}

/// A pack with one mesh that loads one model, which uses `texture`.
fn visual_pack(path: &str, texture: &str) {
    let part = TestPart {
        textures: vec![(0, texture.to_string())],
        ..TestPart::new()
    };
    let bytes = model(&[vec![part]], &[0], 0, &[], None);
    let mesh = format!("<m><VARIANT_MESH model=\"{MODEL}\"/></m>");
    pack(
        path,
        &[
            (MODEL, &bytes),
            ("variantmeshes\\a.variantmeshdefinition", mesh.as_bytes()),
            (texture, b"dds"),
        ],
    );
}

/// One request of a new process: its result and its statistics.
fn process(path: &str, cache_dir: &str, write_roots: Option<Vec<String>>) -> (String, J, bool) {
    let mut context = Context::new(FilesystemPolicy::new(
        None,
        write_roots,
        CancelToken::default(),
    ));
    let cache = Arc::new(MemoryCache::new(8, false));
    context.set_cache(cache.clone());
    context.disk = DiskReferences::new(Some(cache_dir), None);
    let request = json!({
        "operation": "asset_find_references",
        "packPaths": [path],
        "targetPath": "textures\\one.dds",
    });
    let result = run(&context, &request).unwrap();
    let stats = serde_json::from_str(&cache.stats().to_json()).unwrap();
    (result, stats, context.disk.take_unavailable())
}

fn reference_files(cache_dir: &str) -> Vec<std::path::PathBuf> {
    let folder = std::path::Path::new(cache_dir).join("headless/visuals/references");
    std::fs::read_dir(folder)
        .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default()
}

#[test]
fn references_are_reused_from_disk_until_the_pack_changes() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    visual_pack(&path, "textures\\one.dds");
    let cache_dir = workspace.path("cache");
    let plain = run(
        &context(None),
        &json!({"operation": "asset_find_references", "packPaths": [path], "targetPath": "textures\\one.dds"}),
    )
    .unwrap();

    let (cold, stats, _) = process(&path, &cache_dir, None);
    assert_eq!(cold, plain);
    assert_eq!(stats["visuals"]["sourceParses"], 2);
    assert_eq!(stats["persistentWrites"], 1);
    let files = reference_files(&cache_dir);
    assert_eq!(files.len(), 1);

    let (warm, stats, _) = process(&path, &cache_dir, None);
    assert_eq!(warm, plain);
    assert_eq!(stats["visuals"]["referenceHits"], 2);
    assert_eq!(stats["visuals"]["sourceParses"], 0);
    assert_eq!(stats["persistentWrites"], 0);

    // A damaged file is a miss and is written again.
    std::fs::write(&files[0], b"not a cache").unwrap();
    let (again, stats, _) = process(&path, &cache_dir, None);
    assert_eq!(again, plain);
    assert_eq!(stats["visuals"]["sourceParses"], 2);
    assert_eq!(stats["persistentWrites"], 1);

    // So is the file of an earlier state of the pack.
    std::fs::remove_file(&path).unwrap();
    visual_pack(&path, "textures\\two.dds");
    let (changed, stats, _) = process(&path, &cache_dir, None);
    assert_ne!(changed, plain);
    assert_eq!(stats["visuals"]["referenceHits"], 0);
}

#[test]
fn a_file_that_may_not_be_written_leaves_the_result_and_the_pack_alone() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    visual_pack(&path, "textures\\one.dds");
    let cache_dir = workspace.path("cache");
    let elsewhere = workspace.mkdir("elsewhere");
    let (denied, stats, unavailable) = process(&path, &cache_dir, Some(vec![elsewhere]));
    assert!(unavailable);
    assert_eq!(stats["persistentWrites"], 0);
    assert!(reference_files(&cache_dir).is_empty());

    // The destination is the input pack under another name.
    let (result, ..) = process(&path, &cache_dir, None);
    assert_eq!(result, denied);
    let file = reference_files(&cache_dir).remove(0);
    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(&path, &file).unwrap();
    let before = std::fs::read(&path).unwrap();
    let (aliased, _, unavailable) = process(&path, &cache_dir, None);
    assert_eq!(aliased, denied);
    assert!(unavailable);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn what_a_scan_reads_only_takes_free_room() {
    let workspace = Workspace::new();
    let file = workspace.write("a", b"a");
    let identity = file_identity::stat(file.as_ref()).unwrap();
    let key = |entry| Key::new(&file, &identity, Kind::Model, entry, 1);
    let cache = MemoryCache::new(1, true);
    let half = 500 * 1024;
    cache.insert(key(0), Arc::new(0_u32), half);
    cache.insert_if_room(key(1), Arc::new(1_u32), half);
    cache.insert_if_room(key(2), Arc::new(2_u32), half);
    assert!(cache.get::<u32>(&key(0)).is_some() && cache.get::<u32>(&key(1)).is_some());
    assert!(cache.get::<u32>(&key(2)).is_none());
}

#[test]
fn two_tables_of_one_pack_are_both_kept() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    let other = "db\\_kv_rules_tables\\other";
    pack(&path, &[(TABLE, &table("one")), (other, &table("two"))]);
    let cache = Arc::new(MemoryCache::new(8, false));
    let second = json!({"operation": "pack_read_table", "packPath": path, "tablePath": other});
    for _ in 0..2 {
        run(&context(Some(&cache)), &read(&path)).unwrap();
        run(&context(Some(&cache)), &second).unwrap();
    }
    assert_eq!(stat(&cache, &["entries", "typedTables"]), 2);
    assert_eq!(stat(&cache, &["hits", "typedTables"]), 2);
}

#[test]
fn a_cancelled_request_writes_no_reference_file() {
    let workspace = Workspace::new();
    let path = workspace.path("a.pack");
    visual_pack(&path, "textures\\one.dds");
    let cache_dir = workspace.path("cache");
    let cancel = CancelToken::default();
    cancel.cancel();
    let mut context = Context::new(FilesystemPolicy::new(None, None, cancel));
    context.set_cache(Arc::new(MemoryCache::new(8, false)));
    context.disk = DiskReferences::new(Some(&cache_dir), None);
    let request = json!({"operation": "asset_find_references", "packPaths": [path],
                         "targetPath": "textures\\one.dds"});
    assert_eq!(run(&context, &request), Err(Code::Cancelled));
    assert!(reference_files(&cache_dir).is_empty());
}
