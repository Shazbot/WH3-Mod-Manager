use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

use super::*;

const DAY: u64 = 24 * 60 * 60 * 1000;
const T0: u64 = 1_800_000_000_000;

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whmm-low-detail-cache-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A data folder with one small source pack, `skyboxes.pack`, holding one texture.
fn data_folder(root: &Path) -> PathBuf {
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    write_sky(&data, 256);
    fs::write(data.join("manifest.txt"), "data.pack\r\nskyboxes.pack 1\r\nvariants.pack\r\n").unwrap();
    data
}

fn write_sky(data: &Path, side: u32) {
    let mut dds = vec![0; 128];
    dds[..4].copy_from_slice(b"DDS ");
    for (at, value) in [(12, side), (16, side), (28, 2)] {
        dds[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT1");
    let side = u64::from(side);
    dds.resize(128 + ((side / 4).pow(2) + (side / 8).pow(2)) as usize * 8, 1);
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 1,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let entries = [PackWriteEntry::buffer("skyboxes\\a.dds", dds, false)];
    write_raw_pack(data.join("skyboxes.pack").to_str().unwrap(), &entries, &metadata).unwrap();
}

fn build_in(dir: &Path, data: &Path, now: u64, free: u64) -> Result<PathBuf, BuildError> {
    let (packs, key) = sources(PackGame::Wh3, data).unwrap();
    let request = BuildRequest { game: PackGame::Wh3, dir, sources: &packs, key, now, free_space: &|_| Ok(free) };
    build(request, &|| false, &|_| {})
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|entries| entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn the_cache_is_built_used_and_rebuilt_when_the_game_changes() {
    let root = temp_dir("key");
    let (data, dir) = (data_folder(&root), root.join(CACHE_DIR));
    let (packs, key) = sources(PackGame::Wh3, &data).unwrap();
    // the manifest's data.pack is no source and variants.pack is not there
    assert_eq!(packs.len(), 1);
    assert_eq!(use_cached(&dir, &key, T0), None);
    build_in(&dir, &data, T0, u64::MAX).unwrap();
    assert_eq!(names(&dir), ["cache.json", PACK_NAME]);
    assert_eq!(use_cached(&dir, &key, T0 + DAY), Some(dir.join(PACK_NAME)));
    assert_eq!(read_meta(&dir).unwrap().last_used_ms, T0 + DAY);

    // a truncated pack is not used
    let meta = read_meta(&dir).unwrap();
    let pack = fs::read(dir.join(PACK_NAME)).unwrap();
    fs::write(dir.join(PACK_NAME), &pack[1..]).unwrap();
    assert_eq!(use_cached(&dir, &key, T0), None);
    fs::write(dir.join(PACK_NAME), &pack).unwrap();

    // another generator version
    let mut old = meta.clone();
    old.key.generator += 1;
    write_meta(&dir, &old).unwrap();
    assert_eq!(use_cached(&dir, &key, T0), None);
    clean(&dir, None, T0, false).unwrap();
    assert!(!dir.exists());

    // a game update changes a source pack
    build_in(&dir, &data, T0, u64::MAX).unwrap();
    write_sky(&data, 512);
    let changed = sources(PackGame::Wh3, &data).unwrap().1;
    assert_ne!(changed, key);
    assert_eq!(use_cached(&dir, &changed, T0), None);
    clean(&dir, Some(&changed), T0, false).unwrap();
    assert!(!dir.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_unused_cache_expires_after_seven_days_at_start_only() {
    let root = temp_dir("expiry");
    let (data, dir) = (data_folder(&root), root.join(CACHE_DIR));
    let (_, key) = sources(PackGame::Wh3, &data).unwrap();
    build_in(&dir, &data, T0, u64::MAX).unwrap();
    // exactly seven days, a clock that went back, and a launch check keep it
    for (now, expire) in [(T0 + 7 * DAY, true), (T0 - 30 * DAY, true), (T0 + 30 * DAY, false)] {
        clean(&dir, Some(&key), now, expire).unwrap();
        assert!(dir.join(PACK_NAME).exists(), "{now} {expire}");
    }
    // a use moves the date
    use_cached(&dir, &key, T0 + 5 * DAY).unwrap();
    clean(&dir, Some(&key), T0 + 12 * DAY, true).unwrap();
    assert!(dir.join(PACK_NAME).exists());
    // unreadable game packs do not make it outdated
    clean(&dir, None, T0 + 12 * DAY, true).unwrap();
    assert!(dir.join(PACK_NAME).exists());
    clean(&dir, Some(&key), T0 + 12 * DAY + 1, true).unwrap();
    assert!(!dir.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cleanup_removes_only_its_own_files_and_follows_no_link() {
    let root = temp_dir("delete");
    let dir = root.join(CACHE_DIR);
    let outside = root.join("outside");
    fs::create_dir_all(dir.join("folder.tmp")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    for folder in [&dir, &outside, &root] {
        for name in [PACK_NAME, META_NAME, PACK_TEMP, SPOOL_TEMP, "mine.txt"] {
            fs::write(folder.join(name), "x").unwrap();
        }
    }
    fs::write(dir.join("folder.tmp").join(PACK_NAME), "x").unwrap();
    // no meta that can be read: the whole cache goes
    clean(&dir, None, T0, true).unwrap();
    assert_eq!(names(&dir), ["folder.tmp", "mine.txt"]);
    assert_eq!(names(&dir.join("folder.tmp")), [PACK_NAME]);
    assert_eq!(names(&outside).len(), 5);
    assert!(root.join(PACK_NAME).exists());

    // the cache folder replaced by a link to another folder: nothing in the target is touched
    let linked = root.join("linked");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &linked).unwrap();
    // a junction needs no privilege
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&linked)
        .arg(&outside)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!is_real_dir(&linked));
    clean(&linked, None, T0 + 30 * DAY, true).unwrap();
    delete_cache(&linked).unwrap();
    let (data, cache) = (data_folder(&root), linked.clone());
    assert!(matches!(build_in(&cache, &data, T0, u64::MAX), Err(BuildError::Failed(_))));
    assert_eq!(names(&outside).len(), 5);
    fs::remove_dir(&linked).or_else(|_| fs::remove_file(&linked)).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn leftover_temporaries_go_and_a_failed_or_canceled_build_leaves_nothing() {
    let root = temp_dir("leftovers");
    let (data, dir) = (data_folder(&root), root.join(CACHE_DIR));
    build_in(&dir, &data, T0, u64::MAX).unwrap();
    fs::write(dir.join("cache.json.1.2.tmp"), "x").unwrap();
    fs::write(dir.join(SPOOL_TEMP), "x").unwrap();
    let (packs, key) = sources(PackGame::Wh3, &data).unwrap();
    clean(&dir, Some(&key), T0, false).unwrap();
    assert_eq!(names(&dir), ["cache.json", PACK_NAME]);

    let message = match build_in(&dir, &data, T0, 100 << 20) {
        Err(BuildError::Failed(message)) => message,
        other => panic!("{other:?}"),
    };
    assert!(message.contains("2 GB of free space") && message.contains("100 MB are free"), "{message}");
    assert!(!dir.exists());

    let request = BuildRequest { game: PackGame::Wh3, dir: &dir, sources: &packs, key, now: T0, free_space: &|_| Ok(u64::MAX) };
    assert_eq!(build(request, &|| true, &|_| {}), Err(BuildError::Canceled));
    assert!(!dir.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_pack_is_the_last_of_the_mod_list() {
    let listing = Listing { base: Some(PACK_NAME), ..Default::default() };
    let lines = mod_list_lines(Path::new("/u/lowDetailAssets"), LaunchPlatform::Linux, &listing);
    let text = crate::launch_io::build_structured_mod_list(
        vec!["add_working_directory \"d\";".encode_utf16().collect()],
        vec!["!first.pack".encode_utf16().collect(), "zzz_last.pack".encode_utf16().collect()],
        lines.last,
    );
    assert_eq!(
        String::from_utf16(&text).unwrap(),
        "add_working_directory \"d\";\nmod \"!first.pack\";\nmod \"zzz_last.pack\";\n\
         add_working_directory \"Z:/u/lowDetailAssets\";\nmod \"zzzz_whmm_low_detail.pack\";"
    );
}

#[test]
fn a_build_leaves_two_processor_threads_free() {
    assert_eq!([1, 2, 4, 6, 8, 12, 32].map(build_threads), [1, 2, 4, 4, 6, 10, 16]);
}
