//! The swap on temporary folders, with a failure or a cut at every step.
use super::*;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "t10l4 é '{name}' {}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn write(root: &Path, name: &str, data: &str, mode: u32) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Every file and folder: content, permissions and, for files, the time of the last change.
fn snapshot(root: &Path) -> BTreeMap<String, (String, u32, Option<SystemTime>)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let mode = meta.permissions().mode();
            if meta.is_dir() {
                pending.push(path);
                found.insert(name, ("<dir>".to_owned(), mode, None));
            } else if meta.is_symlink() {
                let target = fs::read_link(&path).unwrap().display().to_string();
                found.insert(name, (target, mode, None));
            } else {
                let data = fs::read_to_string(&path).unwrap();
                found.insert(name, (data, mode, Some(meta.modified().unwrap())));
            }
        }
    }
    found
}

struct Setup {
    app: PathBuf,
    source: PathBuf,
    log: Log,
}

fn setup(name: &str) -> Setup {
    let root = temp(name);
    let (app, source) = (root.join("app"), root.join("new"));
    write(
        &app,
        FILE_LIST,
        "lib/a.so\nlib/old.so\nlib/gone.so\nwh3mm\n../escape\n",
        0o644,
    );
    write(&app, "wh3mm", "old launcher", 0o755);
    write(&app, "wh3mm-app", "old app", 0o755);
    write(&app, "lib/a.so", "old a", 0o755);
    write(&app, "lib/old.so", "old library", 0o755);
    write(&app, "lib/mine.so", "the user's", 0o600);
    write(&app, "notes/mine.txt", "the user's", 0o640);
    write(&app, "resources/data.txt", "old data", 0o600);
    let past = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for name in [
        "wh3mm",
        "wh3mm-app",
        "lib/a.so",
        "lib/old.so",
        "resources/data.txt",
    ] {
        let file = fs::File::options()
            .write(true)
            .open(app.join(name))
            .unwrap();
        file.set_times(fs::FileTimes::new().set_modified(past))
            .unwrap();
    }
    write(
        &source,
        FILE_LIST,
        "lib/a.so\nlib/sub/new.so\nwh3mm\n",
        0o644,
    );
    write(&source, "wh3mm", "new launcher", 0o755);
    write(&source, "wh3mm-app", "new app", 0o755);
    write(&source, "lib/a.so", "new a", 0o755);
    write(&source, "lib/sub/new.so", "new library", 0o755);
    write(&source, "resources/data.txt", "new data", 0o644);
    let log = Log {
        path: root.join("update.log"),
        home: None,
    };
    Setup { app, source, log }
}

fn assert_updated(setup: &Setup) {
    let after = snapshot(&setup.app);
    for (name, data, mode) in [
        ("wh3mm", "new launcher", 0o755),
        ("wh3mm-app", "new app", 0o755),
        ("lib/a.so", "new a", 0o755),
        ("lib/sub/new.so", "new library", 0o755),
        ("resources/data.txt", "new data", 0o644),
        ("lib/mine.so", "the user's", 0o600),
        ("notes/mine.txt", "the user's", 0o640),
    ] {
        let found = &after[name];
        assert_eq!(
            (found.0.as_str(), found.1 & 0o7777),
            (data, mode),
            "{name}"
        );
    }
    assert!(!after.contains_key("lib/old.so"), "old library left");
    assert!(
        after
            .keys()
            .all(|name| !name.contains(".wh3mm-new-") && !name.starts_with(BACKUP_PREFIX)),
        "{:?}",
        after.keys()
    );
}

/// Runs the update with `fail` deciding, by number and name of the step, which steps fail.
fn run(setup: &Setup, mut fail: impl FnMut(usize, &str) -> bool) -> (Outcome, usize) {
    let mut steps = 0;
    let outcome = install(&setup.source, &setup.app, &setup.log, &mut |step| {
        steps += 1;
        match fail(steps, step) {
            true => Err(io::Error::other(format!("failed at step {steps}: {step}"))),
            false => Ok(()),
        }
    });
    (outcome, steps)
}

#[test]
fn installs_and_removes_only_the_old_packages_own_libraries() {
    let setup = setup("success");
    assert!(matches!(run(&setup, |_, _| false).0, Outcome::Installed));
    assert_updated(&setup);
}

#[test]
fn a_failure_at_any_step_leaves_the_installation_as_it_was() {
    let steps = run(&setup("count"), |_, _| false).1;
    assert!(steps > 15, "{steps}");
    for at in 1..=steps {
        let setup = setup("fail");
        let before = snapshot(&setup.app);
        let (outcome, _) = run(&setup, |step, _| step == at);
        assert!(
            matches!(outcome, Outcome::Unchanged(_)),
            "{at}: {outcome:?}"
        );
        assert_eq!(snapshot(&setup.app), before, "step {at}");
    }
}

#[test]
fn a_cut_at_any_step_is_noticed_and_repaired() {
    let steps = run(&setup("count"), |_, _| false).1;
    let mut noticed = 0;
    for at in 1..=steps {
        let setup = setup("cut");
        let before = snapshot(&setup.app);
        let mut names = Vec::new();
        let cut = catch_unwind(AssertUnwindSafe(|| {
            run(&setup, |step, name| {
                names.push(name.to_owned());
                assert!(step != at, "cut");
                false
            })
        }));
        assert!(cut.is_err());
        // Nothing of the installation is ever missing, but for the old files being removed.
        for name in ["wh3mm", "wh3mm-app", "lib/a.so", "resources/data.txt"] {
            assert!(setup.app.join(name).is_file(), "step {at}: {name}");
        }
        match interrupted(&setup.app) {
            Some(backup) => {
                noticed += 1;
                repair(&setup.app, &backup, &setup.log).unwrap();
            }
            // Cut before the journal was complete: at most an empty backup folder is left.
            None => {
                assert!(names.len() < 3, "step {at}: {names:?}");
                for entry in fs::read_dir(&setup.app).unwrap().flatten() {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(BACKUP_PREFIX)
                    {
                        fs::remove_dir_all(entry.path()).unwrap();
                    }
                }
            }
        }
        assert!(interrupted(&setup.app).is_none());
        assert_eq!(snapshot(&setup.app), before, "step {at}");
    }
    assert!(noticed >= steps - 2, "{noticed} of {steps}");
}

#[test]
fn a_failing_undo_keeps_the_originals_and_can_be_repaired() {
    let setup = setup("undo");
    let before = snapshot(&setup.app);
    let mut replaced = 0;
    let (outcome, _) = run(&setup, |_, step| {
        replaced += usize::from(step == "replace a file");
        (step == "replace a file" && replaced == 4) || step == "restore a file"
    });
    let Outcome::Broken { backup, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(interrupted(&setup.app).as_deref(), Some(backup.as_path()));
    assert_eq!(
        fs::read_to_string(backup.join("files/lib/a.so")).unwrap(),
        "old a"
    );
    let message = broken_message(&setup.app, &backup);
    assert!(
        message.contains(REPAIR_FLAG) && message.contains("'\\''"),
        "{message}"
    );
    repair(&setup.app, &backup, &setup.log).unwrap();
    assert_eq!(snapshot(&setup.app), before);
}

#[test]
fn links_and_mismatches_are_refused_before_anything_changes() {
    for case in ["file link", "folder link", "folder for a file"] {
        let setup = setup("refuse");
        let outside = temp("outside");
        write(&outside, "a.so", "outside", 0o644);
        match case {
            "file link" => {
                fs::remove_file(setup.app.join("lib/a.so")).unwrap();
                std::os::unix::fs::symlink(outside.join("a.so"), setup.app.join("lib/a.so"))
                    .unwrap();
            }
            "folder link" => {
                fs::remove_dir_all(setup.app.join("resources")).unwrap();
                std::os::unix::fs::symlink(&outside, setup.app.join("resources")).unwrap();
            }
            _ => {
                fs::remove_file(setup.app.join("resources/data.txt")).unwrap();
                fs::create_dir(setup.app.join("resources/data.txt")).unwrap();
            }
        }
        let before = snapshot(&setup.app);
        let (outcome, steps) = run(&setup, |_, _| false);
        assert!(
            matches!(outcome, Outcome::Unchanged(_)),
            "{case}: {outcome:?}"
        );
        assert_eq!(steps, 0, "{case}");
        assert_eq!(snapshot(&setup.app), before, "{case}");
        assert_eq!(fs::read_to_string(outside.join("a.so")).unwrap(), "outside");
    }
}

#[test]
fn a_read_only_folder_changes_nothing() {
    for folder in ["", "lib", "resources"] {
        let setup = setup("readonly");
        let before = snapshot(&setup.app);
        let target = setup.app.join(folder);
        let mode = fs::metadata(&target).unwrap().permissions();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o555)).unwrap();
        let (outcome, _) = run(&setup, |_, _| false);
        fs::set_permissions(&target, mode).unwrap();
        assert!(
            matches!(outcome, Outcome::Unchanged(_)),
            "{folder}: {outcome:?}"
        );
        assert_eq!(snapshot(&setup.app), before, "{folder}");
    }
}

#[test]
fn without_hard_links_the_copy_keeps_content_permissions_and_time() {
    let setup = setup("copy");
    let original = setup.app.join("resources/data.txt");
    let backup = setup.app.join("saved");
    // An existing name makes the hard link fail, as a file system without them would.
    fs::write(&backup, "in the way").unwrap();
    keep(&original, &backup).unwrap();
    let after = snapshot(&setup.app);
    assert_eq!(after["saved"], after["resources/data.txt"]);
}

#[test]
fn the_plan_is_read_and_the_log_hides_the_home_folder() {
    let bytes =
        b"app_pid\x0012\x00source\x00/a b\x00app_dir\x00/c\x00temp_dir\x00/t\x00log\x00/l\x00";
    let plan = Plan::parse(bytes).unwrap();
    assert_eq!((plan.app_pid, plan.source), (12, PathBuf::from("/a b")));
    assert!(Plan::parse(b"app_pid\x0012\x00source\x00relative\x00").is_none());

    let log = Log {
        path: temp("log").join("update.log"),
        home: Some("/home/somebody".into()),
    };
    log.line("cannot write /home/somebody/apps/wh3mm");
    let text = fs::read_to_string(&log.path).unwrap();
    assert!(
        text.contains("cannot write ~/apps/wh3mm") && !text.contains("somebody"),
        "{text}"
    );
}
