use super::*;
use std::sync::atomic::AtomicU64;
#[cfg(windows)]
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

/// The names in a folder: a copy leaves no temporary file behind.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn copy_publishes_a_new_file_and_hard_links_keep_the_previous_one() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "new bytes");
    let dest = temp.write("dest.pack", "old bytes");
    let link = temp.join("dest-link.pack");
    fs::hard_link(&dest, &link).unwrap();
    let before = identity(&dest);
    assert_eq!(outcome(copy_units(&item(&source, &dest))), ModFileActionResult::Ok);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "new bytes");
    assert_eq!(fs::read_to_string(&link).unwrap(), "old bytes");
    assert_eq!(identity(&link), before);
    assert_ne!(identity(&dest), before);
    assert_eq!(names(&temp.0), ["dest-link.pack", "dest.pack", "source.pack"]);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    CreateTemp,
    /// Fails after part of the bytes are written, as a full disk does.
    Copy,
    /// The copy ends short without an error, as with a source that shrank.
    ShortCopy,
    Flush,
    Rename,
}

/// The real steps with one failure.
struct Faulty(Step);

impl CopySteps for Faulty {
    fn create_temp(&mut self, dest: &Path) -> io::Result<PathBuf> {
        if self.0 == Step::CreateTemp {
            return Err(io::Error::other("simulated"));
        }
        RealCopy.create_temp(dest)
    }
    fn copy(&mut self, source: &Path, temp: &Path) -> io::Result<()> {
        match self.0 {
            Step::Copy => {
                fs::write(temp, "part")?;
                Err(io::Error::from(io::ErrorKind::StorageFull))
            }
            Step::ShortCopy => fs::write(temp, "part"),
            _ => RealCopy.copy(source, temp),
        }
    }
    fn flush(&mut self, temp: &Path) -> io::Result<()> {
        if self.0 == Step::Flush {
            return Err(io::Error::other("simulated"));
        }
        RealCopy.flush(temp)
    }
    fn rename(&mut self, temp: &Path, dest: &Path) -> io::Result<()> {
        if self.0 == Step::Rename {
            return Err(io::Error::other("simulated"));
        }
        RealCopy.rename(temp, dest)
    }
}

#[test]
fn each_failing_step_keeps_the_previous_file_and_removes_the_temporary_one() {
    for step in [Step::CreateTemp, Step::Copy, Step::ShortCopy, Step::Flush, Step::Rename] {
        for read_only_source in [false, true] {
            let temp = Temp::new();
            let source = temp.write("source.pack", "new bytes");
            let dest = temp.write("dest.pack", "previous bytes");
            set_read_only(&source, read_only_source).unwrap();
            let error = copy_safely_with(&mut Faulty(step), &source, &dest).unwrap_err();
            assert_eq!(fs::read(&dest).unwrap(), b"previous bytes", "{step:?}");
            assert_eq!(names(&temp.0), ["dest.pack", "source.pack"], "{step:?}");
            if step == Step::ShortCopy {
                assert!(error.to_string().contains("incomplete (4 of 9 bytes)"), "{error}");
            }
            set_read_only(&source, false).unwrap();
        }
    }
}

/// The temporary file is never taken for a mod.
#[test]
fn the_temporary_name_is_a_new_file_without_a_mod_extension() {
    let temp = Temp::new();
    let long = format!("{}.pack", "x".repeat(245));
    for name in ["a.pack", "a.png", "a.jpg", long.as_str()] {
        let first = RealCopy.create_temp(&temp.join(name)).unwrap();
        let second = RealCopy.create_temp(&temp.join(name)).unwrap();
        assert_ne!(first, second);
        for made in [first, second] {
            let made_name = made.file_name().unwrap().to_string_lossy().into_owned();
            assert!(made.is_file() && made.parent() == Some(temp.0.as_path()));
            assert!(![".pack", ".png", ".jpg"].iter().any(|end| made_name.ends_with(end)), "{made_name}");
        }
    }
    // A destination with a name near the limit still copies.
    let source = temp.write("source.pack", "bytes");
    assert_eq!(outcome(copy_units(&item(&source, &temp.join(&long)))), ModFileActionResult::Ok);
    assert_eq!(fs::read(temp.join(&long)).unwrap(), b"bytes");
}

#[test]
fn copy_replaces_a_read_only_nothing_and_keeps_a_folder() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "new");
    let dest = temp.write("dest.pack", "old");
    set_read_only(&dest, true).unwrap();
    let result = outcome(copy_units(&item(&source, &dest)));
    assert_eq!(code(&result), Some("EACCES"), "{result:?}");
    assert_eq!(fs::read(&dest).unwrap(), b"old");
    assert!(fs::metadata(&dest).unwrap().permissions().readonly());
    set_read_only(&dest, false).unwrap();

    let folder = temp.join("folder.pack");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("keep"), "kept").unwrap();
    assert!(code(&outcome(copy_units(&item(&source, &folder)))).is_some());
    assert_eq!(names(&folder), ["keep"]);
    assert_eq!(names(&temp.0), ["dest.pack", "folder.pack", "source.pack"]);

    // A read-only source gives a read-only copy, as an overwrite in place did.
    set_read_only(&source, true).unwrap();
    assert_eq!(outcome(copy_units(&item(&source, &temp.join("fresh.pack")))), ModFileActionResult::Ok);
    assert!(fs::metadata(temp.join("fresh.pack")).unwrap().permissions().readonly());
    set_read_only(&source, false).unwrap();
    set_read_only(&temp.join("fresh.pack"), false).unwrap();
}

#[cfg(windows)]
#[test]
fn a_locked_source_or_destination_keeps_the_previous_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = Temp::new();
    let source = temp.write("source.pack", "new");
    let dest = temp.write("dest.pack", "old");
    // No sharing: an exclusive holder. Read sharing only: a game that keeps the pack open to read it.
    for (locked, share) in [(&source, 0), (&dest, 0), (&dest, 1)] {
        let held = fs::OpenOptions::new().read(true).share_mode(share).open(locked).unwrap();
        let result = outcome(copy_units(&item(&source, &dest)));
        drop(held);
        assert_eq!(code(&result), Some("EBUSY"), "{share}: {result:?}");
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(names(&temp.0), ["dest.pack", "source.pack"]);
    }
}

#[test]
fn copy_never_destroys_a_file_that_is_both_source_and_destination() {
    let temp = Temp::new();
    let file = temp.write("Same.pack", "keep me");
    let hard = temp.join("hard.pack");
    fs::hard_link(&file, &hard).unwrap();
    let mut pairs = vec![(file.clone(), file.clone()), (file.clone(), hard.clone()), (hard, file.clone())];
    if cfg!(windows) {
        pairs.push((file.clone(), temp.join("SAME.PACK")));
        // Through a junction to the same folder (no privilege needed).
        let junction = temp.join("junction");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&junction).arg(&temp.0).output().unwrap();
        assert!(made.status.success(), "mklink /J failed");
        pairs.push((file.clone(), junction.join("Same.pack")));
        pairs.push((junction.join("Same.pack"), file.clone()));
    }
    let link = temp.join("link.pack");
    if create_symlink(&file, &link).is_ok() {
        // The source read through a link, and a link copied onto itself.
        pairs.push((link.clone(), file.clone()));
        pairs.push((link.clone(), link.clone()));
    } else {
        eprintln!("file symlinks need privilege: skipped");
    }
    for (source, dest) in pairs {
        let result = outcome(copy_units(&item(&source, &dest)));
        if cfg!(windows) {
            assert_eq!(code(&result), Some("EBUSY"), "{source:?} -> {dest:?}: {result:?}");
        } else {
            assert_eq!(result, ModFileActionResult::Ok);
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep me", "{source:?} -> {dest:?}");
        assert!(!names(&temp.0).iter().any(|name| name.contains(".whmm-tmp-")));
    }
    let _ = fs::remove_dir(temp.join("junction"));
}

#[test]
fn copies_to_one_name_at_once_leave_one_complete_file() {
    let temp = Temp::new();
    let sources: Vec<PathBuf> =
        (0..4).map(|index| temp.write(&format!("s{index}.pack"), &index.to_string().repeat(300_000))).collect();
    let dest = temp.write("dest.pack", "old");
    for _ in 0..25 {
        let items: Vec<(PathBuf, PathBuf)> = sources.iter().map(|source| (source.clone(), dest.clone())).collect();
        assert_eq!(copy_files(&items, 4), Vec::<String>::new());
        let written = fs::read(&dest).unwrap();
        assert!(written.len() == 300_000 && written.iter().all(|byte| *byte == written[0]));
    }
    assert_eq!(names(&temp.0), ["dest.pack", "s0.pack", "s1.pack", "s2.pack", "s3.pack"]);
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
fn copy_replaces_a_link_and_never_writes_its_target() {
    let temp = Temp::new();
    let source = temp.write("source.pack", "new");
    let target = temp.write("target.pack", "old target");
    let other = temp.join("link.pack");
    if create_symlink(&target, &other).is_err() {
        eprintln!("file symlinks need privilege: skipped");
        return;
    }
    // A link to the very pack being copied (the data link of "copy to data"), and a broken link.
    let to_source = temp.join("to-source.pack");
    let broken = temp.join("broken.pack");
    create_symlink(&source, &to_source).unwrap();
    create_symlink(&temp.join("gone.pack"), &broken).unwrap();
    for link in [other, to_source, broken] {
        assert_eq!(outcome(copy_units(&item(&source, &link))), ModFileActionResult::Ok, "{link:?}");
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_file(), "{link:?}");
        assert_eq!(fs::read_to_string(&link).unwrap(), "new");
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), "old target");
    assert_eq!(fs::read_to_string(&source).unwrap(), "new");
    assert!(!temp.join("gone.pack").exists());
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

#[test]
fn replace_swaps_in_the_new_file_over_an_existing_destination() {
    let temp = Temp::new();
    let source = temp.write("upload.pack", "new bytes");
    let dest = temp.write("mod.pack", "old bytes");
    let old_identity = identity(&dest);
    let source_identity = identity(&source);
    assert_eq!(outcome(replace_file(&source, &dest)), ModFileActionResult::Ok);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "new bytes");
    assert!(!source.exists());
    // The destination is now the uploaded file itself, not the old one rewritten.
    assert_eq!(identity(&dest), source_identity);
    assert_ne!(identity(&dest), old_identity);
    // A destination that does not exist yet is fine too.
    let fresh = temp.write("fresh.pack", "fresh");
    let target = temp.join("target.pack");
    assert_eq!(outcome(replace_file(&fresh, &target)), ModFileActionResult::Ok);
    assert_eq!(fs::read_to_string(&target).unwrap(), "fresh");
}

#[test]
fn replace_with_a_missing_source_fails_and_keeps_the_destination() {
    let temp = Temp::new();
    let dest = temp.write("mod.pack", "old bytes");
    let result = outcome(replace_file(&temp.join("missing.pack"), &dest));
    assert_eq!(code(&result), Some("ENOENT"));
    assert_eq!(fs::read_to_string(&dest).unwrap(), "old bytes");
}

#[cfg(windows)]
#[test]
fn replace_over_a_destination_locked_without_share_delete_fails_and_keeps_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = Temp::new();
    let source = temp.write("upload.pack", "new bytes");
    let dest = temp.write("mod.pack", "old bytes");
    // Share mode 0: nobody else may open, rename or delete the file while the handle lives.
    let handle = fs::OpenOptions::new().read(true).share_mode(0).open(&dest).unwrap();
    let result = outcome(replace_file(&source, &dest));
    assert!(matches!(result, ModFileActionResult::Error { .. }), "{result:?}");
    drop(handle);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "old bytes");
    assert_eq!(fs::read_to_string(&source).unwrap(), "new bytes");
}

#[test]
fn remove_file_removes_a_regular_file_and_accepts_a_missing_one() {
    let temp = Temp::new();
    let file = temp.write("upload.pack", "x");
    assert_eq!(remove_regular_file(&file), ModFileActionResult::Ok);
    assert!(!file.exists());
    assert_eq!(remove_regular_file(&file), ModFileActionResult::Ok);
}

#[test]
fn remove_file_refuses_a_folder_and_leaves_it() {
    let temp = Temp::new();
    let folder = temp.join("folder");
    fs::create_dir(&folder).unwrap();
    let inner = temp.write("folder/inner.txt", "x");
    let result = remove_regular_file(&folder);
    assert_eq!(code(&result), Some("EISDIR"));
    assert!(folder.is_dir() && inner.exists());
}

#[test]
fn remove_file_refuses_links_and_leaves_the_target() {
    let temp = Temp::new();
    let target = temp.write("target.pack", "target");
    let link = temp.join("link.pack");
    if create_symlink(&target, &link).is_ok() {
        assert_eq!(code(&remove_regular_file(&link)), Some("EPERM"));
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(fs::read_to_string(&target).unwrap(), "target");
    } else {
        eprintln!("file symlinks need privilege: skipped");
    }
    #[cfg(windows)]
    {
        let folder = temp.join("linked-folder");
        fs::create_dir(&folder).unwrap();
        let junction = temp.join("junction");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&folder)
            .output()
            .is_ok_and(|output| output.status.success());
        if made {
            assert_eq!(code(&remove_regular_file(&junction)), Some("EPERM"));
            assert!(fs::symlink_metadata(&junction).is_ok() && folder.is_dir());
            let _ = std::process::Command::new("cmd").args(["/C", "rmdir"]).arg(&junction).output();
        }
    }
}

// ---- free bytes (S11-3) ----

#[test]
fn free_bytes_of_a_temp_folder_is_positive_and_a_missing_folder_fails() {
    let temp = Temp::new();
    let bytes = free_bytes(&temp.0).unwrap();
    assert!(bytes > 0);
    let missing = free_bytes(&temp.join("missing")).unwrap_err();
    assert_eq!(action_code(&missing).as_deref(), Some("ENOENT"));
}

/// Linux only: `statfs` of a temp folder agrees with `statvfs` (`f_bavail * f_frsize`) within 64 MiB.
#[cfg(unix)]
#[test]
fn free_bytes_matches_statvfs_on_unix() {
    use std::os::unix::ffi::OsStrExt;
    let temp = Temp::new();
    let c_path = std::ffi::CString::new(temp.0.as_os_str().as_bytes()).unwrap();
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::statvfs(c_path.as_ptr(), &mut vfs) }, 0);
    let expected = (vfs.f_bavail as u64) * (vfs.f_frsize as u64);
    let actual = free_bytes(&temp.0).unwrap();
    assert!(actual.abs_diff(expected) < 64 * 1024 * 1024, "{actual} vs {expected}");
}

#[test]
fn a_move_across_drives_is_reported_as_exdev_on_every_system() {
    let error = io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 });
    assert_eq!(action_code(&error).as_deref(), Some("EXDEV"));
}
