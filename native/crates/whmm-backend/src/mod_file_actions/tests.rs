use super::*;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!("whmm-file-actions-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.join(name);
        fs::write(&file, text).unwrap();
        file
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

fn item(source: &Path, dest: &Path) -> ModFileCopyItem {
    ModFileCopyItem { source_units: units(source), dest_units: units(dest) }
}

fn code(result: &ModFileActionResult) -> Option<&str> {
    match result {
        ModFileActionResult::Error { code, .. } => code.as_deref(),
        ModFileActionResult::Ok => None,
    }
}

fn identity(path: &Path) -> (u64, u64) {
    let stat = crate::file_identity::stat(path).unwrap();
    (stat.dev, stat.ino)
}

#[test]
fn copy_overwrites_in_place_keeping_identity_and_hard_links() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "new bytes");
    let dest = temp.write("dest.pack", "old bytes");
    let link = temp.join("dest-link.pack");
    fs::hard_link(&dest, &link).unwrap();
    let before = identity(&dest);
    assert_eq!(outcome(copy_units(&item(&source, &dest))), ModFileActionResult::Ok);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "new bytes");
    assert_eq!(fs::read_to_string(&link).unwrap(), "new bytes");
    assert_eq!(identity(&dest), before);
    assert_eq!(identity(&link), before);
}

#[test]
fn copy_creates_a_missing_destination() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "bytes");
    let dest = temp.join("fresh.pack");
    assert_eq!(outcome(copy_units(&item(&source, &dest))), ModFileActionResult::Ok);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "bytes");
}

/// `CopyFileExW` copies the last-write time (Node's `CopyFileW` does too); Linux `std::fs::copy` does not.
#[cfg(windows)]
#[test]
fn copy_copies_the_last_write_time() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "bytes");
    let past = SystemTime::UNIX_EPOCH + Duration::from_millis(1_577_934_245_678);
    fs::File::options().write(true).open(&source).unwrap().set_modified(past).unwrap();
    let dest = temp.write("dest.pack", "old");
    assert_eq!(outcome(copy_units(&item(&source, &dest))), ModFileActionResult::Ok);
    assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), past);
}

#[test]
fn copy_writes_through_a_symlink_destination() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "through");
    let target = temp.write("target.pack", "old target");
    let link = temp.join("link.pack");
    if create_symlink(&target, &link).is_err() {
        eprintln!("file symlinks need privilege: skipped");
        return;
    }
    assert_eq!(outcome(copy_units(&item(&source, &link))), ModFileActionResult::Ok);
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "through");
}

#[test]
fn copy_of_a_file_onto_itself_fails_on_windows_and_is_a_noop_elsewhere() {
    let temp = Temp::new();
    let file = temp.write("same.pack", "keep me");
    let result = outcome(copy_units(&item(&file, &file)));
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
    if cfg!(windows) {
        assert_eq!(code(&result), Some("EBUSY"), "{result:?}");
    } else {
        assert_eq!(result, ModFileActionResult::Ok);
    }
}

#[test]
fn copy_errors_carry_node_style_codes() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "bytes");
    let missing = temp.join("missing.pack");
    assert_eq!(code(&outcome(copy_units(&item(&missing, &temp.join("out.pack"))))), Some("ENOENT"));
    assert!(!temp.join("out.pack").exists());
    // The destination folder does not exist and is not created.
    assert_eq!(code(&outcome(copy_units(&item(&source, &temp.join("nope").join("out.pack"))))), Some("ENOENT"));
}

#[test]
fn copy_many_keeps_input_order_and_reports_each_failure() {
    let temp = Temp::new();
    let a = temp.write("a.pack", "a");
    let b = temp.write("b.pack", "b");
    let missing = temp.join("missing.pack");
    let out = temp.join("out");
    fs::create_dir(&out).unwrap();
    let items: Vec<ModFileCopyItem> = (0..12)
        .map(|index| match index {
            3 => item(&missing, &out.join("missing.pack")),
            n if n % 2 == 0 => item(&a, &out.join(format!("a{n}.pack"))),
            n => item(&b, &out.join(format!("b{n}.pack"))),
        })
        .collect();
    for concurrency in [1, 4, 64] {
        let results = copy_many(&items, concurrency);
        assert_eq!(results.len(), 12);
        for (index, result) in results.iter().enumerate() {
            if index == 3 {
                assert_eq!(code(result), Some("ENOENT"));
            } else {
                assert_eq!(result, &ModFileActionResult::Ok, "item {index}");
            }
        }
        assert_eq!(fs::read_to_string(out.join("a0.pack")).unwrap(), "a");
        assert_eq!(fs::read_to_string(out.join("b1.pack")).unwrap(), "b");
        assert!(!out.join("missing.pack").exists());
    }
    assert!(copy_many(&[], 4).is_empty());
}

#[test]
fn symlink_never_replaces_and_does_not_create_the_parent() {
    let temp = Temp::new();
    let target = temp.write("target.pack", "target");
    let other = temp.write("other.pack", "other");
    let link = temp.join("link.pack");
    if create_symlink(&target, &link).is_err() {
        eprintln!("file symlinks need privilege: skipped");
        return;
    }
    assert_eq!(fs::read_to_string(&link).unwrap(), "target");
    // An identical link, a link to another pack and a regular file all fail with EEXIST.
    assert_eq!(code(&outcome(create_symlink(&target, &link))), Some("EEXIST"));
    assert_eq!(code(&outcome(create_symlink(&other, &link))), Some("EEXIST"));
    assert_eq!(code(&outcome(create_symlink(&target, &other))), Some("EEXIST"));
    assert_eq!(fs::read_to_string(&link).unwrap(), "target");
    assert_eq!(fs::read_to_string(&other).unwrap(), "other");
    assert_eq!(code(&outcome(create_symlink(&target, &temp.join("nope").join("l.pack")))), Some("ENOENT"));
    assert!(!temp.join("nope").exists());
}

#[test]
fn hard_link_shares_the_file_and_refuses_an_existing_name() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "bytes");
    let link = temp.join("link.pack");
    assert_eq!(outcome(fs::hard_link(&source, &link)), ModFileActionResult::Ok);
    assert_eq!(identity(&source), identity(&link));
    assert_eq!(code(&outcome(fs::hard_link(&source, &link))), Some("EEXIST"));
    assert_eq!(code(&outcome(fs::hard_link(temp.join("missing"), temp.join("l2")))), Some("ENOENT"));
}

#[test]
fn create_directory_is_recursive_and_idempotent() {
    let temp = Temp::new();
    let deep = temp.join("a").join("b").join("c");
    assert_eq!(outcome(fs::create_dir_all(&deep)), ModFileActionResult::Ok);
    assert_eq!(outcome(fs::create_dir_all(&deep)), ModFileActionResult::Ok);
    assert!(deep.is_dir());
    let file = temp.write("file.txt", "x");
    assert!(matches!(outcome(fs::create_dir_all(&file)), ModFileActionResult::Error { .. }));
}

#[test]
fn stat_kinds_reports_kind_and_size_following_links() {
    let temp = Temp::new();
    let file = temp.write("f.png", "12345");
    let folder = temp.join("folder");
    fs::create_dir(&folder).unwrap();
    let entry = |path: &Path| stat_entry(&units(path));
    assert_eq!(entry(&folder), ModFileStatEntry { kind: ModFileStatKind::Directory, size: 0.0 });
    assert_eq!(entry(&file), ModFileStatEntry { kind: ModFileStatKind::File, size: 5.0 });
    assert_eq!(entry(&temp.join("missing")).kind, ModFileStatKind::Missing);
    assert_eq!(stat_entry(&[]).kind, ModFileStatKind::Missing);
    let link = temp.join("link.png");
    if create_symlink(&file, &link).is_ok() {
        assert_eq!(entry(&link), ModFileStatEntry { kind: ModFileStatKind::File, size: 5.0 });
    }
}
