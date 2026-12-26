//! The updater of the Linux package, on temporary folders: a small compiled stand-in as the app, the real launcher as
//! `wh3mm` and as the helper, and the fake release server.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Instant;
use zip::write::SimpleFileOptions;

/// `wh3mm-launcher` beside the test program's folder. `cargo test --workspace` has built it; for this crate alone it
/// is built here when missing (rebuild it by hand after changing it).
fn launcher() -> &'static [u8] {
    static BUILT: OnceLock<Vec<u8>> = OnceLock::new();
    BUILT.get_or_init(|| {
        let tests = std::env::current_exe().unwrap();
        // The profile folder (`target/debug`), however deep cargo puts test programs below it.
        let profile = tests
            .ancestors()
            .find(|folder| folder.ends_with("debug") || folder.ends_with("release"))
            .unwrap();
        let program = profile.join("wh3mm-launcher");
        if !program.is_file() {
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", "whmm-launcher", "--target-dir"])
                .arg(profile.parent().unwrap())
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(status.success());
        }
        fs::read(&program).unwrap_or_else(|error| panic!("{}: {error}", program.display()))
    })
}

/// A program that appends its version to `started.txt` beside itself; with the argument `sleep` it stays.
fn stand_in(version: &str) -> &'static [u8] {
    static BUILT: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    let built = BUILT.get_or_init(|| {
        let dir = temp("standin");
        ["old", "new"].map(|version| {
            let source = dir.join(format!("{version}.rs"));
            let code = format!(
                "fn main() {{ if std::env::args().any(|a| a == \"sleep\") {{ \
                 std::thread::sleep(std::time::Duration::from_secs(60)); return; }} \
                 let file = std::env::current_exe().unwrap().with_file_name(\"started.txt\"); \
                 let line = format!(\"{version} {{}}\\n\", std::env::var(\"T10L4_MARK\").unwrap_or_default()); \
                 std::io::Write::write_all(&mut std::fs::File::options().create(true).append(true).open(file)\
                 .unwrap(), line.as_bytes()).unwrap(); }}"
            );
            fs::write(&source, code).unwrap();
            let exe = dir.join(version);
            let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
                .args(["-o"])
                .arg(&exe)
                .arg(&source)
                .status()
                .unwrap();
            assert!(status.success());
            fs::read(exe).unwrap()
        })
    });
    &built[usize::from(version == "new")]
}

/// The files of a package of `version`, with their permissions.
fn package(version: &str) -> Vec<(&'static str, Vec<u8>, u32)> {
    let program = stand_in(version).to_vec();
    let mut files = vec![
        ("wh3mm", launcher().to_vec(), 0o755),
        ("wh3mm-app", program.clone(), 0o755),
        ("node", program.clone(), 0o755),
        ("lib/webkit2gtk-4.1/WebKitWebProcess", program.clone(), 0o755),
        ("lib/webkit2gtk-4.1/WebKitNetworkProcess", program, 0o755),
        ("resources/data.txt", version.as_bytes().to_vec(), 0o644),
    ];
    files.push((
        if version == "new" {
            "lib/libnew.so"
        } else {
            "lib/libold.so"
        },
        b"library".to_vec(),
        0o755,
    ));
    let names: Vec<&str> = files.iter().map(|file| file.0).chain(["package-files.txt"]).collect();
    files.push(("package-files.txt", names.join("\n").into_bytes(), 0o644));
    files
}

fn zip_with(files: &[(&str, Vec<u8>, u32)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, mode) in files {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .unix_permissions(*mode);
        writer.start_file(name.to_string(), options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn put(root: &Path, name: &str, data: &[u8], mode: u32) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
}

struct Setup {
    context: UpdateContext,
    url: String,
    install: PathBuf,
    slot: Arc<UpdateSlot>,
}

/// An installed "old" package, reached through a link, and a release with a "new" one.
fn setup() -> Setup {
    let root = temp("linux é 'q' x");
    let zip = zip_with(&package("new"));
    let base = serve(move |path, base| match path {
        "/release" => ok(release_json(
            &format!("{base}/asset.zip"),
            "wh3mm-linux-x64-9.0.0.zip",
            &zip,
        )),
        _ => ok(zip.clone()),
    });
    let endpoint = Endpoint {
        release_url: format!("{base}/release"),
        loopback: true,
    };
    let mut context = context(&root, endpoint);
    let install = context.install_dir.clone();
    for (name, data, mode) in package("old") {
        put(&install, name, &data, mode);
    }
    put(&install, "mine/notes.txt", b"the user's", 0o600);
    std::os::unix::fs::symlink(&install, root.join("link")).unwrap();
    context.windows = false;
    context.helper_env = vec![("HOME", root.join("home")), ("WHMM_USER_DATA", root.join("userData"))];
    context.install_dir = root.join("link");
    context.exe_name = "wh3mm-app".into();
    context.launcher = Some(root.join("link/wh3mm"));
    Setup {
        url: format!("{base}/asset.zip"),
        context,
        install,
        slot: Arc::new(UpdateSlot::default()),
    }
}

impl Setup {
    fn prepare(&self) -> Result<(), CommandError> {
        run(prepare(&self.slot, &self.context, &self.url, &NeverCancel))
    }

    fn apply(&self) -> Result<(), CommandError> {
        apply(&self.slot, &self.context)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.install.join(name)).unwrap_or_default()
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.context.log_path).unwrap_or_default()
    }

    fn mode(&self, name: &str) -> u32 {
        fs::metadata(self.install.join(name)).unwrap().permissions().mode() & 0o7777
    }

    fn backups(&self) -> usize {
        fs::read_dir(&self.install)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".wh3mm-update-backup-"))
            .count()
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    // Long: `fsync` waits for whatever the machine is writing.
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Sleeper(Child);
impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sleeper(program: &Path) -> Sleeper {
    // Another thread may be writing a program while this one forks ("text file busy").
    for _ in 0..100 {
        match Command::new(program).arg("sleep").spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            child => return Sleeper(child.unwrap()),
        }
    }
    panic!("{} stays busy", program.display());
}

/// Retried for the same reason as `sleeper`.
fn apply_when_free(setup: &Setup) -> Result<(), CommandError> {
    for _ in 0..100 {
        match setup.apply() {
            Err(error) if error.message.contains("Text file busy") => {
                setup.prepare().unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return other,
        }
    }
    setup.apply()
}

#[test]
fn each_system_takes_only_its_own_zip() {
    let zip = |name: &str| serde_json::json!({"name": name, "browser_download_url": name});
    let (linux, windows) = ("wh3mm-linux-x64-9.0.0.zip", "wh3mm-win32-x64-9.0.0.zip");
    for (assets, on_linux, on_windows) in [
        (vec![zip(linux), zip(windows)], Some(linux), Some(windows)),
        (vec![zip(windows), zip(linux)], Some(linux), Some(windows)),
        (vec![zip(linux)], Some(linux), None),
        (vec![zip(windows)], None, Some(windows)),
        (vec![zip("wh3mm-darwin-x64.zip")], None, None),
        (vec![], None, None),
    ] {
        let body = serde_json::json!({"tag_name": "9.0.0", "html_url": "n", "assets": assets}).to_string();
        for (platform, expected) in [("linux", on_linux), ("win32", on_windows)] {
            let (data, asset) = release::select_update(body.as_bytes(), "1.0.0", platform).unwrap();
            assert_eq!(data.download_url.as_deref(), expected, "{body} {platform}");
            assert_eq!(data.update_exists, expected.is_some());
            assert_eq!(asset.is_some(), expected.is_some());
        }
    }
}

#[test]
fn only_the_whole_packaged_app_is_updated() {
    let setup = setup();
    let refusal = |context: &UpdateContext| {
        run(prepare(&setup.slot, context, &setup.url, &NeverCancel))
            .unwrap_err()
            .message
    };
    // Electron, a development build, a copy of the program elsewhere.
    for (exe, launcher) in [
        ("electron", setup.context.launcher.clone()),
        ("wh3mm-app", None),
        ("wh3mm-app", Some(PathBuf::from("/usr/bin/true"))),
    ] {
        let mut other = setup.context.clone();
        other.exe_name = exe.into();
        other.launcher = launcher;
        assert!(refusal(&other).contains("only for the packaged Linux app"), "{exe}");
    }
    fs::remove_file(setup.install.join("resources/data.txt")).unwrap();
    assert!(refusal(&setup.context).contains("resources/data.txt is missing"));
    fs::remove_file(setup.install.join("package-files.txt")).unwrap();
    assert!(refusal(&setup.context).contains("package-files.txt is missing"));
    assert!(!setup.context.temp_dir().exists() && matches!(*setup.slot.lock(), Slot::Idle));
}

#[test]
fn unpacking_takes_only_the_executable_bit_and_wants_linux_programs() {
    let unpacked = |files: &[(&str, Vec<u8>, u32)]| {
        let root = temp("modes");
        let zip = root.join("u.zip");
        fs::write(&zip, zip_with(files)).unwrap();
        let staging = root.join("staging");
        unpack::unpack(&zip, &staging, LIMITS)
            .and_then(|_| unpack::update_source_dir(&staging, false))
            .map(|source| (root, source))
    };
    let mut files = package("new");
    // Setuid, group write, nothing at all.
    for (name, _, mode) in &mut files {
        match *name {
            "wh3mm" => *mode = 0o4755,
            "wh3mm-app" => *mode = 0o777,
            "resources/data.txt" => *mode = 0o600,
            "lib/libnew.so" => *mode = 0o2000,
            _ => {}
        }
    }
    let (_root, source) = unpacked(&files).unwrap();
    for (name, mode) in [
        ("wh3mm", 0o755),
        ("wh3mm-app", 0o755),
        ("resources/data.txt", 0o644),
        ("lib/libnew.so", 0o644),
    ] {
        let found = fs::metadata(source.join(name)).unwrap().permissions().mode();
        assert_eq!(found & 0o7777, mode, "{name}");
    }

    let broken = |change: &dyn Fn(&mut Vec<(&str, Vec<u8>, u32)>)| {
        let mut files = package("new");
        change(&mut files);
        unpacked(&files).map(|_| ()).unwrap_err()
    };
    for program in [
        "wh3mm",
        "wh3mm-app",
        "node",
        "lib/webkit2gtk-4.1/WebKitWebProcess",
        "lib/webkit2gtk-4.1/WebKitNetworkProcess",
    ] {
        let not_elf = broken(&|files| files.iter_mut().find(|f| f.0 == program).unwrap().1 = b"#!/bin/sh".to_vec());
        let other_machine = broken(&|files| files.iter_mut().find(|f| f.0 == program).unwrap().1[18] = 183);
        let not_executable = broken(&|files| files.iter_mut().find(|f| f.0 == program).unwrap().2 = 0o644);
        let missing = broken(&|files| files.retain(|f| f.0 != program));
        for error in [not_elf, other_machine, not_executable, missing] {
            assert!(error.contains(program), "{error}");
        }
    }
    assert!(broken(&|files| files.retain(|f| f.0 != "lib/libnew.so")).contains("lib/libnew.so is missing"));
    assert!(broken(&|files| files.retain(|f| f.0 != "package-files.txt")).contains("package-files.txt"));
}

#[test]
fn links_and_special_files_in_the_archive_are_refused() {
    let root = temp("special");
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink("wh3mm", "/bin/sh", SimpleFileOptions::default())
        .unwrap();
    let link = writer.finish().unwrap().into_inner();
    let plain = zip_with(&[("pipe", b"x".to_vec(), 0o644)]);
    // The type bits of the one entry, in the central directory: a regular file becomes a pipe.
    let mut pipe = plain.clone();
    let central = pipe.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    pipe[central + 40..central + 42].copy_from_slice(&0o010644u16.to_le_bytes());
    for (name, bytes, expected) in [("link", link, "link"), ("pipe", pipe, "special file")] {
        let zip = root.join(format!("{name}.zip"));
        fs::write(&zip, bytes).unwrap();
        let error = unpack::unpack(&zip, &root.join(name), LIMITS).unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(!root.join(name).exists(), "something was written");
    }
}

#[test]
fn prepare_and_apply_update_an_installation() {
    let mut setup = setup();
    // Without an app to wait for, the helper can finish and remove its ready marker before `apply` sees it.
    let outside = temp("app");
    put(&outside, "app", stand_in("old"), 0o755);
    let app = sleeper(&outside.join("app"));
    setup.context.pid = app.0.id();
    setup.prepare().unwrap();
    let temp_dir = setup.context.temp_dir();
    assert_eq!(
        fs::metadata(&temp_dir).unwrap().permissions().mode() & 0o7777,
        0o700
    );
    assert!(temp_dir.join(super::super::linux::PLAN_NAME).is_file());
    apply_when_free(&setup).unwrap();
    drop(app);
    wait_for("restart", || setup.read("started.txt").starts_with("new"));
    assert_eq!(setup.read("resources/data.txt"), "new");
    assert_eq!(setup.mode("wh3mm"), 0o755);
    assert_eq!(setup.mode("resources/data.txt"), 0o644);
    assert!(setup.install.join("lib/libnew.so").is_file());
    assert!(!setup.install.join("lib/libold.so").exists());
    assert_eq!(setup.read("mine/notes.txt"), "the user's");
    assert_eq!(setup.mode("mine/notes.txt"), 0o600);
    assert_eq!(setup.backups(), 0);
    assert!(!temp_dir.exists(), "{}", setup.log());
}

#[test]
fn a_program_running_from_the_folder_stops_the_update_by_name() {
    let setup = setup();
    setup.prepare().unwrap();
    // As the CLI or an MCP server would, started through the link, with its file replaced meanwhile.
    let running = sleeper(&setup.context.install_dir.join("node"));
    let node = setup.install.join("node");
    fs::rename(&node, setup.install.join("node.old")).unwrap();
    put(&setup.install, "node", stand_in("old"), 0o755);
    fs::remove_file(setup.install.join("node.old")).unwrap();
    let error = setup.apply().unwrap_err();
    let expected = format!("node.old (process {})", running.0.id());
    let deleted = format!("node (process {})", running.0.id());
    assert!(
        error.message.contains(&expected) || error.message.contains(&deleted),
        "{}",
        error.message
    );
    assert!(!setup.context.temp_dir().exists());
    assert_eq!(setup.read("resources/data.txt"), "old");
    assert!(processes::is_running(running.0.id()));
}

#[test]
fn the_helper_waits_for_the_app_and_gives_up_on_a_program_that_stays() {
    let mut setup = setup();
    let outside = temp("app");
    put(&outside, "app", stand_in("old"), 0o755);
    let mut app = sleeper(&outside.join("app"));
    setup.context.pid = app.0.id();
    setup.context.process_wait_seconds = 1;
    setup.prepare().unwrap();
    apply_when_free(&setup).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(setup.read("resources/data.txt"), "old", "did not wait for the app");
    // Started after the check of `apply`, and still there when the app has gone.
    let _stays = sleeper(&setup.install.join("node"));
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    wait_for("restart", || setup.read("started.txt").starts_with("old"));
    assert!(setup.log().contains("Still running from the installation folder: node"), "{}", setup.log());
    assert_eq!(setup.read("resources/data.txt"), "old");
    assert_eq!(setup.backups(), 0);
}

#[test]
fn a_cancelled_helper_changes_and_starts_nothing() {
    let mut setup = setup();
    let outside = temp("app");
    put(&outside, "app", stand_in("old"), 0o755);
    let mut app = sleeper(&outside.join("app"));
    setup.context.pid = app.0.id();
    setup.prepare().unwrap();
    apply_when_free(&setup).unwrap();
    fs::write(setup.context.temp_dir().join(script::CANCEL_NAME), "cancelled").unwrap();
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    wait_for("cancel", || setup.log().contains("cancelled the update"));
    assert_eq!(setup.read("resources/data.txt"), "old");
    assert_eq!(setup.read("started.txt"), "");
}

#[test]
fn a_second_helper_is_locked_out() {
    let setup = setup();
    setup.prepare().unwrap();
    let held = fs::File::open(&setup.install).unwrap();
    assert!(!super::super::linux::is_locked(&held));
    let error = apply_when_free(&setup).unwrap_err();
    assert!(error.message.contains("exited before becoming ready"), "{}", error.message);
    assert!(setup.log().contains("Another update of this installation"));
    assert_eq!(setup.read("resources/data.txt"), "old");
}

#[test]
fn a_read_only_installation_is_refused_with_the_reason() {
    let setup = setup();
    fs::set_permissions(&setup.install, fs::Permissions::from_mode(0o555)).unwrap();
    let error = setup.prepare().unwrap_err();
    fs::set_permissions(&setup.install, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(error.message.starts_with("Cannot write to the installation directory"));
    assert!(!setup.context.temp_dir().exists());
}

#[test]
fn only_abandoned_update_folders_are_removed() {
    let root = temp("stale");
    let folder = |name: &str| {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(script::LOCK_NAME), "").unwrap();
        path
    };
    let abandoned = folder(&format!("wh3mm-update-{NO_PID}"));
    let running = folder(&format!("wh3mm-update-{}", std::process::id()));
    let locked = folder("wh3mm-update-3999998");
    let held = fs::File::open(locked.join(script::LOCK_NAME)).unwrap();
    assert!(!super::super::linux::is_locked(&held));
    let outside = temp("kept");
    fs::write(outside.join("file"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("wh3mm-update-3999997")).unwrap();
    remove_stale_temp_dirs(&root, 1);
    assert!(!abandoned.exists());
    assert!(running.exists() && locked.exists() && outside.join("file").exists());
}
