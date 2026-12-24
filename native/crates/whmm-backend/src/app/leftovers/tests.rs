use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::clean::{Event, Summary, clean, install_folder};

/// Removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "t10c-{}-{} é",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(path.join("app")).unwrap();
        Scratch(path)
    }

    fn app(&self) -> PathBuf {
        self.0.join("app")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MARKER: &str = "resources/app/package.json";
const PACKAGE: &str = r#"{"name":"wh3mm"}"#;
const LISTED: [(&str, &str); 7] = [
    ("ffmpeg.dll", "ffmpeg bytes"),
    ("version", "31.0.0"),
    ("locales/de.pak", "de pak"),
    ("resources/app/.webpack/main/index.js", "main bundle"),
    ("resources/app/.webpack/renderer/a/b.js", "renderer bundle"),
    ("resources/headless/schema/old.zst", "old schema"),
    (MARKER, PACKAGE),
];

fn list_of(files: &[(&str, &str)]) -> String {
    let mut list = String::from("# test\n");
    for (path, content) in files {
        let mut crc = flate2::Crc::new();
        crc.update(content.as_bytes());
        list.push_str(&format!("{:08x}\t{}\t{path}\n", crc.sum(), content.len()));
    }
    // A folder a release had without files.
    list.push_str("-\t-\tresources/app/node_modules/\n");
    list
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn install(root: &Path) {
    for (path, content) in LISTED {
        write(root, path, content);
    }
}

fn run(root: &Path) -> (Option<Summary>, Vec<Event>) {
    let mut events = Vec::new();
    let summary = clean(root, &list_of(&LISTED), &mut |event| {
        events.push(match event {
            Event::Removed(a, b) => Event::Removed(a.clone(), *b),
            Event::Kept(a, b) => Event::Kept(a.clone(), b),
            Event::Failed(a, b) => Event::Failed(a.clone(), b.clone()),
            Event::RootLeftAlone(a) => Event::RootLeftAlone(a.clone()),
        });
    });
    (summary, events)
}

fn remaining(root: &Path) -> Vec<String> {
    fn walk(root: &Path, folder: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, out);
            } else {
                out.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[test]
fn removes_the_listed_files_and_their_folders_once() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    let user = ["config.json", "my mod.pack", "resources/own.txt", "wh3mm.exe", "resources/whmm-steam.exe"];
    for path in user {
        write(&root, path, "user");
    }
    fs::create_dir(root.join("resources/app/node_modules")).unwrap();
    let (summary, events) = run(&root);
    let summary = summary.unwrap();
    assert_eq!((summary.removed, summary.kept, summary.failed), (7, 0, 0));
    assert_eq!(summary.bytes, LISTED.iter().map(|(_, c)| c.len() as u64).sum::<u64>());
    assert!(matches!(events.last(), Some(Event::Removed(path, _)) if path == MARKER));
    let mut expected: Vec<&str> = user.to_vec();
    expected.sort();
    assert_eq!(remaining(&root), expected);
    assert!(!root.join("locales").exists());
    assert!(!root.join("resources/app").exists());
    assert!(!root.join("resources/headless").exists());
    assert!(root.join("resources").is_dir());
    assert_eq!(run(&root), (None, Vec::new()));
}

#[test]
fn keeps_changed_and_unlisted_files() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    write(&root, "ffmpeg.dll", "FFMPEG bytes"); // same size
    write(&root, "version", "31.0.0 patched");
    write(&root, "locales/mine.txt", "mine");
    fs::remove_file(root.join("locales/de.pak")).unwrap();
    fs::create_dir(root.join("locales/de.pak")).unwrap();
    let (summary, events) = run(&root);
    assert_eq!(summary.unwrap().kept, 3);
    assert!(events.contains(&Event::Kept("ffmpeg.dll".into(), "changed (content)")));
    assert!(events.contains(&Event::Kept("version".into(), "changed (size)")));
    assert!(events.contains(&Event::Kept("locales/de.pak".into(), "is not a file")));
    assert_eq!(remaining(&root), ["ffmpeg.dll", "locales/mine.txt", "version"]);
}

#[test]
fn a_listed_version_of_any_release_is_removed_and_names_are_compared_without_case() {
    let scratch = Scratch::new();
    let root = scratch.app();
    write(&root, "Resources/App/Package.json", PACKAGE);
    write(&root, "FFMPEG.dll", "older ffmpeg");
    let list = format!("{}{}", list_of(&LISTED), list_of(&[("ffmpeg.dll", "older ffmpeg")]));
    assert_eq!(clean(&root, &list, &mut |_| {}).unwrap().removed, 2);
    assert_eq!(remaining(&root), Vec::<String>::new());
}

#[test]
fn a_read_only_file_is_removed() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    for path in ["ffmpeg.dll", "version"] {
        let file = root.join(path);
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
    }
    assert_eq!(run(&root).0.unwrap().removed, 7);
}

#[test]
fn a_locked_file_is_tried_again_at_the_next_start() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    // Shared for reading only, as a loaded library or a scanner holds it.
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(root.join("ffmpeg.dll")).unwrap();
    let (summary, events) = run(&root);
    let summary = summary.unwrap();
    assert_eq!((summary.removed, summary.failed), (5, 1));
    assert!(events.iter().any(|e| matches!(e, Event::Failed(path, _) if path == "ffmpeg.dll")));
    assert_eq!(remaining(&root), ["ffmpeg.dll", MARKER]);
    drop(held);
    let summary = run(&root).0.unwrap();
    assert_eq!((summary.removed, summary.failed), (2, 0));
    assert_eq!(remaining(&root), Vec::<String>::new());
}

#[test]
fn an_interrupted_run_continues_at_the_next_start() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    let mut removed = 0;
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        clean(&root, &list_of(&LISTED), &mut |_| {
            removed += 1;
            assert!(removed < 3, "crash");
        })
    }));
    assert!(crashed.is_err());
    assert!(root.join(MARKER).is_file());
    assert_eq!(run(&root).0.unwrap().removed, 4);
    assert_eq!(remaining(&root), Vec::<String>::new());
}

#[test]
fn another_program_at_the_root_keeps_the_root_files() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    write(&root, "Other Tool.EXE", "x");
    write(&root, "whmm-cli.exe", "shipped");
    let (summary, events) = run(&root);
    assert_eq!(summary.unwrap().removed, 4);
    assert!(events.contains(&Event::RootLeftAlone("Other Tool.EXE".into())));
    assert_eq!(remaining(&root), ["Other Tool.EXE", "ffmpeg.dll", "locales/de.pak", "version", "whmm-cli.exe"]);
}

fn mklink(arguments: &str) -> bool {
    std::process::Command::new("cmd.exe")
        .raw_arg(format!("/d /c mklink {arguments}"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn junctions_are_not_followed_or_removed() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    // The same files, outside the installation, behind junctions.
    let outside = scratch.0.join("outside");
    for (path, content) in [("de.pak", "de pak"), ("a/b.js", "renderer bundle")] {
        write(&outside, path, content);
    }
    fs::remove_dir_all(root.join("locales")).unwrap();
    fs::remove_dir_all(root.join("resources/app/.webpack/renderer")).unwrap();
    for link in ["locales", "resources\\app\\.webpack\\renderer"] {
        assert!(mklink(&format!("/J \"{}\" \"{}\"", root.join(link).display(), outside.display())));
    }
    let (summary, events) = run(&root);
    assert_eq!(summary.unwrap().kept, 2);
    assert!(events.contains(&Event::Kept("locales/de.pak".into(), "in a linked folder")));
    assert_eq!(remaining(&outside), ["a/b.js", "de.pak"]);
    for link in ["locales", "resources/app/.webpack/renderer"] {
        assert!(fs::symlink_metadata(root.join(link)).is_ok(), "{link} was removed");
    }
}

#[test]
fn an_empty_junction_in_a_listed_folder_stays() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    let outside = scratch.0.join("empty");
    fs::create_dir(&outside).unwrap();
    fs::remove_dir_all(root.join("locales")).unwrap();
    assert!(mklink(&format!("/J \"{}\" \"{}\"", root.join("locales").display(), outside.display())));
    run(&root);
    assert!(fs::symlink_metadata(root.join("locales")).is_ok());
}

#[test]
fn a_symbolic_link_as_file_stays_with_its_target() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    write(&scratch.0, "target.dll", "ffmpeg bytes");
    fs::remove_file(root.join("ffmpeg.dll")).unwrap();
    // Needs developer mode or elevation.
    if let Err(error) = std::os::windows::fs::symlink_file(scratch.0.join("target.dll"), root.join("ffmpeg.dll")) {
        eprintln!("SKIPPED, cannot create a symbolic link: {error}");
        return;
    }
    let events = run(&root).1;
    assert!(events.contains(&Event::Kept("ffmpeg.dll".into(), "is a link")));
    assert!(fs::symlink_metadata(root.join("ffmpeg.dll")).is_ok());
    assert!(scratch.0.join("target.dll").is_file());
}

#[test]
fn nothing_happens_without_the_electron_app() {
    let scratch = Scratch::new();
    let root = scratch.app();
    install(&root);
    write(&root, MARKER, r#"{"name":"something-else"}"#);
    assert_eq!(run(&root), (None, Vec::new()));
    fs::remove_file(root.join(MARKER)).unwrap();
    assert_eq!(run(&root), (None, Vec::new()));
    assert_eq!(remaining(&root).len(), 6);
    // A junction as `resources/app` is somebody's own setup.
    let outside = scratch.0.join("app sources");
    write(&outside, "package.json", PACKAGE);
    fs::remove_dir_all(root.join("resources/app")).unwrap();
    assert!(mklink(&format!(
        "/J \"{}\" \"{}\"",
        root.join("resources\\app").display(),
        outside.display()
    )));
    assert_eq!(run(&root), (None, Vec::new()));
}

#[test]
fn only_a_packaged_program_has_an_install_folder() {
    let scratch = Scratch::new();
    let exe = scratch.app().join("WH3MM.exe");
    assert_eq!(install_folder(&exe), Some(scratch.app()));
    // Electron's development run, a test binary, a renamed program.
    for name in ["electron.exe", "whmm_backend-0123.exe", "wh3mm - copy.exe"] {
        assert_eq!(install_folder(&scratch.app().join(name)), None);
    }
    for marker in [".rustc_info.json", "CACHEDIR.TAG"] {
        write(&scratch.0, marker, "");
        assert_eq!(install_folder(&exe), None);
        fs::remove_file(scratch.0.join(marker)).unwrap();
    }
    write(&scratch.app(), ".cargo-lock", "");
    assert_eq!(install_folder(&exe), None);
    // This test binary is in a cargo target folder.
    let built = std::env::current_exe().unwrap().with_file_name("wh3mm.exe");
    assert_eq!(install_folder(&built), None);
}
