use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A folder of the test's own; removed with `remove_dir_all`, which follows no link.
struct Sandbox(PathBuf);

impl Sandbox {
    fn under(base: &Path) -> Self {
        let root = base.join(format!("whmm-safe-delete-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }
    fn p(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
    fn write(&self, relative: &str) -> PathBuf {
        let path = self.p(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, relative).unwrap();
        path
    }
    /// Every entry below `relative` with its contents, so "untouched" means untouched.
    fn listing(&self, relative: &str) -> Vec<String> {
        fn walk(path: &Path, out: &mut Vec<String>) {
            let metadata = fs::symlink_metadata(path).unwrap();
            if metadata.is_dir() {
                out.push(format!("{}/", path.display()));
                for entry in fs::read_dir(path).unwrap() {
                    walk(&entry.unwrap().path(), out);
                }
            } else {
                out.push(format!("{} {}", path.display(), fs::read_to_string(path).unwrap_or_default()));
            }
        }
        let mut out = Vec::new();
        walk(&self.p(relative), &mut out);
        out.sort();
        out
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn refusal(result: Result<(), RemoveError>) -> String {
    match result {
        Err(RemoveError::Refused(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_tree_goes_and_links_in_it_go_as_links() {
    let sb = Sandbox::new();
    sb.write("outside/keep");
    sb.write("tree/a/b/file");
    sb.write("tree/back\\slash");
    let shm = Sandbox::under(Path::new("/dev/shm"));
    shm.write("keep");
    for (target, link) in [(sb.p("outside"), "tree/a/to-folder"), (sb.p("outside/keep"), "tree/a/to-file"), (shm.p(""), "tree/a/b/other-system"), (sb.p("gone"), "tree/dangling")] {
        symlink(target, sb.p(link)).unwrap();
    }
    // names that are not UTF-8 are removed as they are
    fs::write(sb.p("tree/a").join(OsStr::from_bytes(b"\xff\xfe")), "x").unwrap();
    let before = (sb.listing("outside"), shm.listing(""));
    remove_tree(&sb.p("tree"), &[]).unwrap();
    assert!(!sb.p("tree").exists());
    assert_eq!((sb.listing("outside"), shm.listing("")), before);
    remove_tree(&sb.p("tree"), &[]).unwrap();
}

#[test]
fn a_tree_reached_through_a_linked_root_on_another_file_system_goes() {
    let shm = Sandbox::under(Path::new("/dev/shm"));
    shm.write("content/1/a");
    let sb = Sandbox::new();
    symlink(shm.p("content"), sb.p("content")).unwrap();
    remove_tree(&sb.p("content/1"), &[sb.p("content")]).unwrap();
    assert!(!shm.p("content/1").exists() && shm.p("content").is_dir() && sb.p("content").is_dir());
}

#[test]
fn a_file_or_link_of_that_name_and_unclear_paths_are_refused() {
    let sb = Sandbox::new();
    sb.write("real/a");
    sb.write("file");
    symlink(sb.p("real"), sb.p("link")).unwrap();
    for path in [sb.p("file"), sb.p("link"), sb.p("real/../real"), PathBuf::from("real"), PathBuf::from("/")] {
        refusal(remove_tree(&path, &[]));
    }
    assert!(sb.p("real/a").exists() && sb.p("file").exists());
}

#[test]
fn a_protected_folder_its_parents_and_the_home_folder_are_refused() {
    let sb = Sandbox::new();
    sb.write("a/root/keep");
    sb.write("a/home/me/keep");
    let protected = vec![sb.p("a/root/")];
    let before = sb.listing("a");
    for path in ["a", "a/root"] {
        assert!(refusal(remove_tree(&sb.p(path), &protected)).contains("protected"), "{path}");
    }
    TEST_HOME.with(|home| *home.borrow_mut() = Some(sb.p("a/home/me")));
    for path in ["a", "a/home", "a/home/me"] {
        assert!(refusal(remove_tree(&sb.p(path), &[])).contains("protected"), "{path}");
    }
    TEST_HOME.with(|home| *home.borrow_mut() = None);
    assert_eq!(sb.listing("a"), before);
}

#[test]
fn home_folders_hold_the_environment_and_the_password_database_folder() {
    let homes = home_folders();
    assert!(!homes.is_empty());
    if let Some(home) = std::env::var_os("HOME") {
        assert!(homes.contains(&PathBuf::from(home)));
    }
}

#[test]
fn a_protected_folder_is_found_by_device_and_inode() {
    let sb = Sandbox::new();
    // the root is configured through a link but really lies in the tree
    sb.write("tree/sub/userData/keep");
    symlink(sb.p("tree/sub/userData"), sb.p("configured")).unwrap();
    sb.write("tree/a");
    let before = sb.listing("tree");
    let reason = refusal(remove_tree(&sb.p("tree"), &[sb.p("configured")]));
    assert!(reason.contains("userData is a protected folder"), "{reason}");
    // the tree is another name of the root's parent
    symlink(sb.p("tree"), sb.p("alias")).unwrap();
    refusal(remove_tree(&sb.p("tree/sub"), &[sb.p("alias/sub/userData")]));
    // and with no folder of the root's own name in there
    assert!(refusal(remove_tree(&sb.p("tree/sub"), &[sb.p("alias/sub/not-there")])).contains("protected"));
    assert_eq!(sb.listing("tree"), before);
    // by name alone, as for a root on a drive that is not there
    assert!(check_not_protected(&sb.p("absent"), &[sb.p("absent/root")]).is_err());
}

#[test]
fn a_folder_without_write_permission_is_refused_before_anything_goes() {
    let sb = Sandbox::new();
    sb.write("tree/a");
    sb.write("tree/locked/b");
    sb.write("tree/z/c");
    set_mode(&sb.p("tree/locked"), 0o555);
    let before = sb.listing("tree");
    let reason = refusal(remove_tree(&sb.p("tree"), &[]));
    assert!(reason.contains("locked") && reason.contains("nothing was deleted"), "{reason}");
    assert_eq!(sb.listing("tree"), before);
    assert_eq!(fs::metadata(sb.p("tree/locked")).unwrap().permissions().mode() & 0o777, 0o555);
    // unreadable is refused too
    set_mode(&sb.p("tree/locked"), 0o000);
    refusal(remove_tree(&sb.p("tree"), &[]));
    // a read-only file, or an empty read-only folder, in a writable folder is no obstacle
    set_mode(&sb.p("tree/locked"), 0o755);
    set_mode(&sb.p("tree/locked/b"), 0o444);
    fs::create_dir(sb.p("tree/empty")).unwrap();
    set_mode(&sb.p("tree/empty"), 0o555);
    remove_tree(&sb.p("tree"), &[]).unwrap();
}

#[test]
fn losing_permission_halfway_says_that_part_is_gone() {
    let sb = Sandbox::new();
    sb.write("tree/locked/b");
    let locked = sb.p("tree/locked");
    let result = remove_tree_with(&sb.p("tree"), &[], Some(Box::new(move || set_mode(&locked, 0o555))));
    let Err(RemoveError::Failed(error)) = result else { panic!("expected a failure") };
    let text = error.to_string();
    assert!(text.contains("only part of the folder was deleted") && text.contains("locked/b"), "{text}");
    assert!(sb.p("tree/locked/b").exists());
    set_mode(&sb.p("tree/locked"), 0o755);
}

#[test]
fn a_folder_swapped_for_a_link_after_the_check_is_not_walked_into() {
    let sb = Sandbox::new();
    sb.write("outside/keep");
    sb.write("tree/sub/file");
    let before = sb.listing("outside");
    let (sub, stash, outside) = (sb.p("tree/sub"), sb.p("stash"), sb.p("outside"));
    remove_tree_with(
        &sb.p("tree"),
        &[],
        Some(Box::new(move || {
            fs::rename(&sub, stash).unwrap();
            symlink(outside, sub).unwrap();
        })),
    )
    .unwrap();
    assert_eq!(sb.listing("outside"), before);
    assert!(sb.p("stash/file").exists() && !sb.p("tree").exists());
}

#[test]
fn a_racing_swap_of_folders_for_links_never_reaches_outside() {
    let sb = Sandbox::new();
    for index in 0..40 {
        sb.write(&format!("outside/keep{index}"));
    }
    // the test itself can write through a swapped-in link, so only the files that were there before count
    let kept = |sb: &Sandbox| sb.listing("outside").into_iter().filter(|line| line.contains("keep")).collect::<Vec<_>>();
    let before = kept(&sb);
    let stop = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (stop, tree, stash, outside) = (stop.clone(), sb.p("tree"), sb.p("stash"), sb.p("outside"));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                for index in 0..4 {
                    let sub = tree.join(format!("sub{index}"));
                    let _ = fs::remove_dir_all(&stash);
                    if fs::rename(&sub, &stash).is_ok() {
                        let _ = symlink(&outside, &sub);
                        for _ in 0..20 {
                            std::thread::yield_now();
                        }
                        let _ = fs::remove_file(&sub);
                        let _ = fs::rename(&stash, &sub);
                    }
                }
            }
        })
    };
    let mut removed = 0;
    for _ in 0..1500 {
        for index in 0..4 {
            let _ = fs::create_dir_all(sb.p(&format!("tree/sub{index}/deep")));
            let _ = fs::write(sb.p(&format!("tree/sub{index}/deep/file")), "x");
        }
        removed += u32::from(remove_tree(&sb.p("tree"), &[]).is_ok());
    }
    stop.store(true, Ordering::Relaxed);
    swapper.join().unwrap();
    assert_eq!(kept(&sb), before);
    assert!(removed > 0);
}

#[test]
fn pipes_and_sockets_are_removed_without_being_opened() {
    let sb = Sandbox::new();
    sb.write("tree/a");
    let pipe = c_name(sb.p("tree/pipe").as_os_str()).unwrap();
    // SAFETY: a NUL terminated path.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let _socket = std::os::unix::net::UnixListener::bind(sb.p("tree/socket")).unwrap();
    remove_tree(&sb.p("tree"), &[]).unwrap();
    assert!(!sb.p("tree").exists());
}

fn mount(arguments: &[&OsStr]) {
    assert!(Command::new("mount").args(arguments).status().unwrap().success(), "mount failed");
}

/// Runs inside a user and mount namespace of its own (`unshare -Urm`), so the mounts need no root and end with it.
#[test]
fn a_mount_anywhere_in_the_tree_is_refused() {
    const CHILD: &str = "WHMM_SAFE_DELETE_MOUNTS";
    if std::env::var_os(CHILD).is_none() {
        if !Command::new("unshare").args(["-Urm", "true"]).status().is_ok_and(|status| status.success()) {
            eprintln!("SKIPPED: user namespaces are not available");
            return;
        }
        let output = Command::new("unshare")
            .arg("-Urm")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "safe_delete::tests::a_mount_anywhere_in_the_tree_is_refused", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    let bind = OsStr::new("--bind");
    // same device (only the mount id tells), another file system, a file, and the tree itself
    let sb = Sandbox::new();
    let shm = Sandbox::under(Path::new("/dev/shm"));
    sb.write("outside/keep");
    shm.write("keep");
    for (case, source, target) in [
        ("same device", sb.p("outside"), "tree/sub"),
        ("other file system", shm.p(""), "tree/sub"),
        ("a file", sb.p("outside/keep"), "tree/sub/file"),
        ("the tree itself", sb.p("outside"), "tree"),
    ] {
        sb.write("tree/a");
        if target == "tree/sub/file" {
            sb.write(target);
        } else {
            fs::create_dir_all(sb.p(target)).unwrap();
        }
        mount(&[bind, source.as_os_str(), sb.p(target).as_os_str()]);
        let reason = refusal(remove_tree(&sb.p("tree"), &[]));
        assert!(reason.contains("another file system or a mount point"), "{case}: {reason}");
        assert!(sb.p("outside/keep").exists() && shm.p("keep").exists(), "{case}");
        assert!(Command::new("umount").arg(sb.p(target)).status().unwrap().success());
        assert!(target == "tree" || sb.p("tree/a").exists(), "{case}: nothing else was deleted");
        remove_tree(&sb.p("tree"), &[]).unwrap();
    }
}
