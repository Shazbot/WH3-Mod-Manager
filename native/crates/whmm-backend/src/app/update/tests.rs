//! Every run uses folders under `<temp>/t10a-*` and a fake release server on 127.0.0.1.
#[cfg(windows)]
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use reqwest::Url;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use super::release::{self, Asset, Endpoint};
use super::unpack::{self, UnpackLimits};
use super::*;
use crate::http_lookup::NeverCancel;

/// A pid no process has: the helper has nothing to wait for.
const NO_PID: u32 = 3_999_999;
const LIMITS: UnpackLimits = UnpackLimits {
    entries: 1000,
    bytes: 1 << 26,
};

fn temp(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "t10a-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (index, (name, data)) in entries.iter().enumerate() {
        let method = if index % 2 == 0 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        let options = SimpleFileOptions::default().compression_method(method);
        writer.start_file(name.to_string(), options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

// ---- The fake release server -------------------------------------------------------------------------------------

enum Answer {
    Reply(&'static str, Vec<(String, String)>, Vec<u8>),
    /// Announces more bytes than it sends, then closes.
    Cut(Vec<u8>),
    Stall,
}

fn ok(body: impl Into<Vec<u8>>) -> Answer {
    Answer::Reply("200 OK", Vec::new(), body.into())
}

fn redirect(to: String) -> Answer {
    Answer::Reply("302 Found", vec![("Location".into(), to)], Vec::new())
}

/// Returns `http://127.0.0.1:<port>`. `answer` gets the path and that base address.
fn serve(answer: impl Fn(&str, &str) -> Answer + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let own = base.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                request.push(byte[0]);
            }
            let path = String::from_utf8_lossy(&request)
                .split(' ')
                .nth(1)
                .unwrap_or("")
                .to_owned();
            match answer(&path, &own) {
                Answer::Reply(status, headers, body) => {
                    let mut head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    let _ = stream.write_all(format!("{head}\r\n").as_bytes());
                    let _ = stream.write_all(&body);
                }
                Answer::Cut(body) => {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len() + 100
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                }
                Answer::Stall => {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc");
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        }
    });
    base
}

fn release_json(asset_url: &str, name: &str, bytes: &[u8]) -> Vec<u8> {
    serde_json::json!({
        "tag_name": "v9.0.0",
        "html_url": "https://github.com/notes",
        "assets": [{ "name": name, "browser_download_url": asset_url, "size": bytes.len(),
                     "digest": format!("sha256:{}", sha256(bytes)) }],
    })
    .to_string()
    .into_bytes()
}

/// A release server with one Windows zip; returns the endpoint and the asset address.
fn release_server(zip: Vec<u8>) -> (Endpoint, String) {
    let base = serve(move |path, base| match path {
        "/release" => ok(release_json(&format!("{base}/asset.zip"), "WH3MM-win32-x64.zip", &zip)),
        _ => ok(zip.clone()),
    });
    (
        Endpoint {
            release_url: format!("{base}/release"),
            loopback: true,
        },
        format!("{base}/asset.zip"),
    )
}

fn context(root: &Path, endpoint: Endpoint) -> UpdateContext {
    let mut context = UpdateContext::new(false, "1.0.0".into(), &root.to_string_lossy());
    context.windows = true;
    context.install_dir = root.join("install");
    context.exe_name = "wh3mm.exe".into();
    context.temp_root = root.join("tmp");
    context.log_path = root.join("update.log");
    context.pid = NO_PID;
    context.endpoint = endpoint;
    context.stall_timeout = Duration::from_secs(2);
    context.process_wait_seconds = 2;
    context.retry_seconds = 2;
    context.show_window = false;
    fs::create_dir_all(&context.install_dir).unwrap();
    fs::create_dir_all(&context.temp_root).unwrap();
    context
}

fn small_zip() -> Vec<u8> {
    zip_of(&[("wh3mm.exe", b"MZ new"), ("resources/data.txt", b"new")])
}

// ---- Release and download ----------------------------------------------------------------------------------------

#[test]
fn only_a_zip_named_for_the_system_counts() {
    let select = |assets: serde_json::Value, tag: &str, platform: &str| {
        let body = serde_json::json!({"tag_name": tag, "html_url": "n", "assets": assets}).to_string();
        release::select_update(body.as_bytes(), "1.0.0+build.1", platform).map(|(data, _)| data.download_url)
    };
    let zip = |name: &str| serde_json::json!({"name": name, "browser_download_url": name});
    let both = serde_json::json!([zip("a-linux-x64.zip"), zip("a-win32-x64.zip")]);
    assert_eq!(
        select(both.clone(), "v2.0.0", "win32").unwrap().as_deref(),
        Some("a-win32-x64.zip")
    );
    assert_eq!(
        select(both.clone(), "v2.0.0", "linux").unwrap().as_deref(),
        Some("a-linux-x64.zip")
    );
    for assets in [
        vec![zip("a-linux-x64.zip")],
        vec![zip("release.zip")],
        vec![zip("a-windows.exe")],
    ] {
        assert_eq!(select(assets.into(), "2.0.0", "win32").unwrap(), None);
    }
    assert_eq!(select(both.clone(), "1.0.0+build.2", "win32").unwrap(), None);
    assert!(select(both.clone(), "not-a-version", "win32").is_err());
    let notes = release::select_update(br#"{"tag_name":"2.0.0","html_url":"n","assets":[]}"#, "1.0.0", "win32")
        .unwrap()
        .0;
    assert_eq!(
        notes,
        AppUpdateData {
            update_exists: false,
            download_url: None,
            release_notes_url: Some("n".into())
        }
    );
}

#[test]
fn the_progress_bar_of_the_helper_gets_visual_styles_before_the_window() {
    // Without them a marquee bar stays empty.
    let script = include_str!("helper.ps1");
    let styles = script.find("[System.Windows.Forms.Application]::EnableVisualStyles()");
    let window = script.find("New-Object System.Windows.Forms.Form");
    assert!(styles.is_some() && styles < window);
}

#[test]
fn downloads_go_only_to_github_over_https() {
    let endpoint = Endpoint {
        release_url: String::new(),
        loopback: false,
    };
    let allows = |url: &str| endpoint.allows(&Url::parse(url).unwrap());
    assert!(allows("https://github.com/a.zip"));
    assert!(allows("https://objects.githubusercontent.com/a"));
    assert!(allows("https://release-assets.githubusercontent.com/a"));
    for url in [
        "http://github.com/a.zip",
        "https://github.com.evil.test/a",
        "https://evil.test/a",
        "https://user@github.com/a",
        "https://github.com:444/a",
        "http://127.0.0.1/a",
    ] {
        assert!(!allows(url), "{url}");
    }
}

#[test]
fn the_download_checks_status_size_digest_and_redirects() {
    let body = b"zip bytes".to_vec();
    let served = body.clone();
    let base = serve(move |path, base| match path {
        "/ok" => ok(served.clone()),
        "/hop" => redirect(format!("{base}/ok")),
        "/away" => redirect(base.replace("127.0.0.1", "localhost") + "/ok"),
        "/loop" => redirect(format!("{base}/loop")),
        "/404" => Answer::Reply("404 Not Found", Vec::new(), served.clone()),
        "/500" => Answer::Reply("500 Internal Server Error", Vec::new(), served.clone()),
        "/html" => ok("<html>an error page</html>"),
        "/cut" => Answer::Cut(served.clone()),
        _ => Answer::Stall,
    });
    let endpoint = Endpoint {
        release_url: String::new(),
        loopback: true,
    };
    let target = temp("download").join("update.zip");
    // The short limit is only for the request that must stall: a loaded machine can pause longer than that in one that
    // must succeed.
    let get = |path: &str, size: Option<u64>, digest: Option<String>, max: u64| {
        let stall = Duration::from_secs(if path == "/stall" { 1 } else { 60 });
        let asset = Asset {
            url: format!("{base}{path}"),
            size,
            sha256: digest,
        };
        run(release::download(
            &NeverCancel,
            &endpoint,
            &asset,
            &target,
            max,
            stall,
        ))
    };
    let size = body.len() as u64;
    for path in ["/ok", "/hop"] {
        get(path, Some(size), Some(sha256(&body)), 100).unwrap();
        assert_eq!(fs::read(&target).unwrap(), body);
    }
    let expect = |result: Result<(), String>, text: &str| {
        let error = result.unwrap_err();
        assert!(error.contains(text), "{error} does not say {text}");
    };
    expect(get("/away", Some(size), None, 100), "forbidden");
    expect(get("/loop", Some(size), None, 100), "too many redirects");
    expect(get("/404", Some(size), None, 100), "404");
    expect(get("/500", Some(size), None, 100), "500");
    expect(get("/html", Some(size), None, 100), "larger");
    expect(get("/cut", Some(size + 100), None, 1000), "error");
    expect(get("/ok", Some(size + 1), None, 100), "incomplete");
    expect(get("/ok", Some(size - 1), None, 100), "larger");
    expect(get("/ok", None, None, 100), "how large");
    expect(get("/ok", Some(size), None, 3), "too large");
    expect(get("/ok", Some(size), Some(sha256(b"other")), 100), "checksum");
    // Last: the server answers one request at a time.
    expect(get("/stall", Some(10), None, 100), "stalled");
}

// ---- Unpacking ---------------------------------------------------------------------------------------------------

fn unpack_bytes(bytes: &[u8], limits: UnpackLimits) -> (PathBuf, Result<PathBuf, String>) {
    let root = temp("unpack");
    let zip = root.join("u.zip");
    fs::write(&zip, bytes).unwrap();
    let staging = root.join("staging");
    let result = unpack::unpack(&zip, &staging, limits).and_then(|_| unpack::update_source_dir(&staging, true));
    (root, result)
}

#[test]
fn unpacks_flat_archives_one_top_folder_and_backslashes() {
    let (root, result) = unpack_bytes(
        &zip_of(&[("wh3mm.exe", b"MZ"), ("resources\\sub\\data.txt", b"x")]),
        LIMITS,
    );
    assert_eq!(result.unwrap(), root.join("staging"));
    assert_eq!(fs::read(root.join("staging/resources/sub/data.txt")).unwrap(), b"x");

    let (root, result) = unpack_bytes(&zip_of(&[("app/wh3mm.exe", b"MZ"), ("app/a.txt", b"a")]), LIMITS);
    assert_eq!(result.unwrap(), root.join("staging").join("app"));
}

#[test]
fn refuses_archives_without_the_program() {
    for entries in [
        vec![("a.txt", &b"a"[..])],
        vec![("wh3mm.exe", &b""[..])],
        vec![("wh3mm.exe", &b"<html>"[..])],
        vec![("one/wh3mm.exe", &b"MZ"[..]), ("two/a.txt", &b"a"[..])],
    ] {
        let error = unpack_bytes(&zip_of(&entries), LIMITS).1.unwrap_err();
        assert!(error.contains("wh3mm.exe"), "{entries:?}: {error}");
    }
}

#[test]
fn refuses_entries_that_leave_the_staging_folder() {
    for name in [
        "../escape.txt",
        "a/../../escape.txt",
        "a\\..\\..\\escape.txt",
        "..\\escape.txt",
        "/abs.txt",
        "\\abs.txt",
        "\\\\server\\share\\x",
        "C:/x.txt",
        "C:x.txt",
        "file.txt:stream",
        "CON",
        "dir/nul.txt",
        "com1",
        "lpt9.log",
        "trailing.",
        "trailing ",
        "a//b",
        "./a",
        "a?b",
    ] {
        let bytes = zip_of(&[("wh3mm.exe", b"MZ"), (name, b"x")]);
        let (root, result) = unpack_bytes(&bytes, LIMITS);
        let error = result.expect_err(name);
        assert!(error.contains("unsafe entry"), "{name}: {error}");
        assert!(
            !root.join("staging").exists() && !root.join("escape.txt").exists(),
            "{name}"
        );
    }
}

#[test]
fn refuses_links_duplicates_damage_and_oversize() {
    let fails = |bytes: &[u8], limits: UnpackLimits| unpack_bytes(bytes, limits).1.unwrap_err();

    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink("link", "C:/Windows", SimpleFileOptions::default())
        .unwrap();
    assert!(fails(&writer.finish().unwrap().into_inner(), LIMITS).contains("link"));

    let case = zip_of(&[("wh3mm.exe", b"MZ"), ("A.txt", b"1"), ("a.TXT", b"2")]);
    assert!(fails(&case, LIMITS).contains("twice"));
    // The writer refuses an exact duplicate, so one name is patched afterwards.
    let mut exact = zip_of(&[("wh3mm.exe", b"MZ"), ("a.txt", b"1"), ("b.txt", b"2")]);
    for at in 0..exact.len() - 5 {
        if &exact[at..at + 5] == b"b.txt" {
            exact[at] = b'a';
        }
    }
    assert!(fails(&exact, LIMITS).contains("twice"));
    assert!(fails(&zip_of(&[("a", b"1"), ("a/b", b"2")]), LIMITS).contains("file and a folder"));

    let good = small_zip();
    assert!(fails(&good[..good.len() - 30], LIMITS).contains("cannot be read"));
    let mut bad_crc = zip_of(&[("x.txt", b"first"), ("wh3mm.exe", b"MZ stored content")]);
    let at = bad_crc.windows(6).position(|window| window == b"stored").unwrap();
    bad_crc[at] ^= 1;
    assert!(fails(&bad_crc, LIMITS).contains("cannot be read"));
    assert!(fails(&good, UnpackLimits { entries: 1, ..LIMITS }).contains("entries"));
    assert!(fails(&good, UnpackLimits { bytes: 5, ..LIMITS }).contains("too much"));
}

// ---- Prepare, cancel, stale folders ------------------------------------------------------------------------------

#[test]
fn prepare_refuses_development_other_systems_and_no_write_access() {
    let root = temp("refuse");
    let slot = Arc::new(UpdateSlot::default());
    // No server: a refusal comes before any request.
    let endpoint = Endpoint {
        release_url: "http://127.0.0.1:9/release".into(),
        loopback: true,
    };
    let base = context(&root, endpoint);
    let refusal = |context: &UpdateContext| {
        run(prepare(&slot, context, "u", &NeverCancel))
            .unwrap_err()
            .message
    };
    let mut dev = base.clone();
    dev.is_dev = true;
    assert_eq!(refusal(&dev), "Updates not available in development mode");
    let mut other = base.clone();
    other.windows = false;
    // Linux takes only the packaged app, and these folders are not one.
    let expected = if cfg!(target_os = "linux") {
        "only for the packaged Linux app"
    } else {
        "not supported on this system"
    };
    assert!(refusal(&other).contains(expected));
    let mut unwritable = base.clone();
    unwritable.install_dir = root.join("missing");
    assert!(refusal(&unwritable).starts_with("Cannot write to the installation directory"));
    assert!(matches!(*slot.lock(), Slot::Idle));
}

#[test]
fn prepare_accepts_only_the_release_asset_and_runs_once() {
    let root = temp("prepare");
    let (endpoint, url) = release_server(small_zip());
    let context = context(&root, endpoint);
    let slot = Arc::new(UpdateSlot::default());
    let temp_dir = context.temp_dir();

    for wrong in ["https://github.com/other.zip".to_owned(), format!("{url}?x")] {
        let error = run(prepare(&slot, &context, &wrong, &NeverCancel)).unwrap_err();
        assert!(error.message.contains("latest release"), "{}", error.message);
        assert!(!temp_dir.exists());
    }
    run(prepare(&slot, &context, &url, &NeverCancel)).unwrap();
    for file in [
        script::SCRIPT_NAME,
        script::BOOTSTRAP_NAME,
        "staging/wh3mm.exe",
        "update.zip",
    ] {
        assert!(temp_dir.join(file).is_file(), "{file}");
    }
    assert!(
        fs::read(temp_dir.join(script::SCRIPT_NAME))
            .unwrap()
            .starts_with(b"\xef\xbb\xbf$ErrorActionPreference")
    );
    let second = run(prepare(&slot, &context, &url, &NeverCancel)).unwrap_err();
    assert_eq!(second.message, "An update is already in progress.");
    // The first update is left as it was.
    assert!(matches!(&*slot.lock(), Slot::Prepared(path) if path == &temp_dir));
    assert!(temp_dir.join("update.zip").is_file());
    cancel(&slot);
    assert!(!temp_dir.exists());
    assert!(matches!(*slot.lock(), Slot::Idle));
    assert!(apply(&slot, &context).is_err());
}

struct Cancelled;
impl Cancel for Cancelled {
    fn cancelled(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::ready(()))
    }
}

#[test]
fn a_failed_or_cancelled_prepare_leaves_nothing_and_frees_the_slot() {
    let slot = Arc::new(UpdateSlot::default());
    let root = temp("failed");
    let (endpoint, url) = release_server(zip_of(&[("a.txt", b"a")]));
    let context_ = context(&root, endpoint);
    let error = run(prepare(&slot, &context_, &url, &NeverCancel)).unwrap_err();
    assert!(error.message.contains("wh3mm.exe"), "{}", error.message);
    assert!(!context_.temp_dir().exists() && matches!(*slot.lock(), Slot::Idle));

    let error = run(prepare(&slot, &context_, &url, &Cancelled)).unwrap_err();
    assert_eq!(error.code, crate::error::CANCELLED);
    assert!(!context_.temp_dir().exists() && matches!(*slot.lock(), Slot::Idle));

    let linux = serve(|_, base| ok(release_json(&format!("{base}/l.zip"), "WH3MM-linux-x64.zip", b"x")));
    let context_ = context(
        &root,
        Endpoint {
            release_url: format!("{linux}/release"),
            loopback: true,
        },
    );
    assert!(run(prepare(&slot, &context_, &format!("{linux}/l.zip"), &NeverCancel)).is_err());
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new("cmd.exe")
        .raw_arg(format!(
            "/d /c mklink /J \"{}\" \"{}\"",
            link.display(),
            target.display()
        ))
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[cfg(windows)]
fn only_abandoned_update_folders_are_removed() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = temp("stale");
    let outside = temp("outside");
    fs::write(outside.join("keep.txt"), "keep").unwrap();
    let dir = |name: &str| {
        fs::create_dir_all(root.join(name).join("staging")).unwrap();
        fs::write(root.join(name).join("update.zip"), "zip").unwrap();
        root.join(name)
    };
    let stale = dir("wh3mm-update-3999998");
    fs::write(stale.join(script::LOCK_NAME), "").unwrap();
    let kept = [
        dir(&format!("wh3mm-update-{NO_PID}")),
        dir(&format!("wh3mm-update-{}", std::process::id())),
        dir("wh3mm-update-not-a-pid"),
        dir("wh3mm-update-+5"),
        dir("wh3mm-update5"),
        dir("wh3mm-cache"),
        dir("wh3mm-update-3999997"),
    ];
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .open(kept[6].join(script::LOCK_NAME))
        .unwrap();
    fs::write(root.join("wh3mm-update-99"), "a file").unwrap();
    junction(&root.join("wh3mm-update-3999996"), &outside);

    remove_stale_temp_dirs(&root, NO_PID);

    assert!(!stale.exists());
    for path in &kept {
        assert!(path.join("update.zip").is_file(), "{}", path.display());
    }
    assert!(root.join("wh3mm-update-99").is_file());
    assert!(root.join("wh3mm-update-3999996").exists());
    assert!(outside.join("keep.txt").is_file());
    drop(lock);
    remove_stale_temp_dirs(&root.join("missing"), NO_PID);
}

// ---- The real helper, run with PowerShell on temporary folders ---------------------------------------------------

#[cfg(target_os = "linux")]
#[path = "tests_linux.rs"]
mod linux_app;

#[cfg(windows)]
mod helper {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::{Child, Command};
    use std::sync::OnceLock;

    /// A small `wh3mm.exe` that appends `version` to `started.txt` beside itself; with `sleep.flag` there it stays.
    fn stand_in(version: &str) -> &'static [u8] {
        static BUILT: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
        let built = BUILT.get_or_init(|| {
            let dir = temp("standin");
            ["old", "new"].map(|version| {
                let exe = dir.join(format!("{version}.exe"));
                let code = format!(
                    "class P {{ static void Main() {{ var d = System.AppDomain.CurrentDomain.BaseDirectory; \
                     if (System.IO.File.Exists(d + \"sleep.flag\")) {{ System.Threading.Thread.Sleep(60000); return; }} \
                     System.IO.File.AppendAllText(d + \"started.txt\", \"{version}\"); }} }}"
                );
                let source = dir.join(format!("{version}.cs"));
                fs::write(&source, code).unwrap();
                let command = format!(
                    "Add-Type -OutputType WindowsApplication -OutputAssembly {} -TypeDefinition (Get-Content -Raw -LiteralPath {})",
                    script::quote(&exe.to_string_lossy()),
                    script::quote(&source.to_string_lossy())
                );
                let status = Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command", &command])
                    .status()
                    .unwrap();
                assert!(status.success());
                fs::read(exe).unwrap()
            })
        });
        &built[usize::from(version == "new")]
    }

    fn write(root: &Path, name: &str, data: &[u8]) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    /// Every file under `root` except what the started stand-in writes.
    fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if path.is_dir() {
                    into.insert(format!("{name}/"), Vec::new());
                    walk(root, &path, into);
                } else if name != "started.txt" {
                    into.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(root, root, &mut files);
        files
    }

    struct Setup {
        install: PathBuf,
        temp_dir: PathBuf,
        log: PathBuf,
        options: script::ScriptOptions,
        before: BTreeMap<String, Vec<u8>>,
    }

    const NEW_FILES: [(&str, &str); 5] = [
        ("a.txt", "new a"),
        ("m.txt", "new m"),
        ("resources/data.txt", "new data"),
        ("resources/added/more.txt", "added"),
        ("z.txt", "new z"),
    ];

    /// An installation and a staged update under `root/<sub>`.
    fn setup(sub: &str) -> Setup {
        let root = temp("helper").join(sub);
        let install = root.join("in stall");
        for (name, data) in [
            ("a.txt", "old a"),
            ("m.txt", "old m"),
            ("resources/data.txt", "old data"),
            ("z.txt", "old z"),
        ] {
            write(&install, name, data.as_bytes());
        }
        write(&install, "resources/user.cfg", b"mine");
        write(&install, "mine/notes.txt", b"mine too");
        write(&install, "wh3mm.exe", stand_in("old"));
        let temp_dir = root.join(format!("wh3mm-update-{NO_PID}"));
        let source = temp_dir.join("staging");
        for (name, data) in NEW_FILES {
            write(&source, name, data.as_bytes());
        }
        write(&source, "wh3mm.exe", stand_in("new"));
        let log = root.join("data").join("update.log");
        let options = script::ScriptOptions {
            app_pid: NO_PID,
            source_dir: source,
            app_dir: install.clone(),
            exe_name: "wh3mm.exe".into(),
            log_path: log.clone(),
            temp_dir: temp_dir.clone(),
            process_wait_seconds: 2,
            retry_seconds: 1,
            show_window: false,
            before_undo: String::new(),
        };
        let before = snapshot(&install);
        Setup {
            install,
            temp_dir,
            log,
            options,
            before,
        }
    }

    /// Runs the helper as the app does. Returns whether it succeeded and the log.
    fn launch(setup: &Setup) -> (bool, String) {
        script::write_helper(&setup.options).unwrap();
        let status = script::spawn_helper(&setup.temp_dir, &setup.log).unwrap().wait().unwrap();
        (status.success(), log_of(setup))
    }

    fn log_of(setup: &Setup) -> String {
        String::from_utf8_lossy(&fs::read(&setup.log).unwrap_or_default()).into_owned()
    }

    fn wait_for_log(setup: &Setup, helper: &mut Child, text: &str) {
        for _ in 0..1200 {
            if log_of(setup).contains(text) {
                return;
            }
            assert!(helper.try_wait().unwrap().is_none(), "ended without {text}: {}", log_of(setup));
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no {text}: {}", log_of(setup));
    }

    fn started(install: &Path) -> String {
        // The helper still has the files to install; a loaded machine needs longer than it looks.
        for _ in 0..1200 {
            match fs::read_to_string(install.join("started.txt")) {
                Ok(text) if !text.is_empty() => return text,
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        panic!("nothing was started");
    }

    fn assert_updated(setup: &Setup) {
        let after = snapshot(&setup.install);
        for (name, data) in NEW_FILES {
            assert_eq!(after[name], data.as_bytes(), "{name}");
        }
        assert_eq!(after["wh3mm.exe"], stand_in("new"));
        assert_eq!(after["resources/user.cfg"], b"mine");
        assert_eq!(after["mine/notes.txt"], b"mine too");
        let left: Vec<_> = after.keys().filter(|name| name.contains("wh3mm-")).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn installs_into_a_path_with_unusual_characters() {
        let setup = setup("a b 'c' %TEMP% &d ü Я \u{2019}q");
        let (success, log) = launch(&setup);
        assert!(success, "{log}");
        assert_updated(&setup);
        assert_eq!(started(&setup.install), "new");
        assert!(!setup.temp_dir.exists());
    }

    #[test]
    fn installs_files_with_long_paths() {
        let setup = setup("long");
        let deep = format!("{}/{}/{}/file.txt", "d".repeat(90), "e".repeat(90), "f".repeat(60));
        write(&setup.options.source_dir, &deep, b"deep");
        let (success, log) = launch(&setup);
        assert!(success, "{log}");
        assert_eq!(fs::read(setup.install.join(&deep)).unwrap(), b"deep");
    }

    #[test]
    fn keeps_every_log_line_while_the_log_is_being_read() {
        let setup = setup("read-log");
        write(setup.log.parent().unwrap(), "update.log", b"");
        let reader = fs::File::open(&setup.log).unwrap();
        let (success, log) = launch(&setup);
        drop(reader);
        assert!(success, "{log}");
        for line in ["Updater started", "All application processes closed", "Update installed"] {
            assert!(log.contains(line), "no {line}: {log}");
        }
    }

    fn lock(path: &Path) -> fs::File {
        fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap()
    }

    #[test]
    fn a_locked_file_leaves_the_previous_installation() {
        let setup = setup("locked");
        let held = lock(&setup.install.join("m.txt"));
        let (success, log) = launch(&setup);
        drop(held);
        assert!(!success && log.contains("previous version was restored"), "{log}");
        assert_eq!(log.matches("Retrying backup of").count(), 1, "{log}");
        assert_eq!(started(&setup.install), "old");
        assert_eq!(snapshot(&setup.install), setup.before, "{log}");
    }

    #[test]
    fn a_lock_released_during_the_swap_lets_the_update_succeed() {
        let mut setup = setup("brief-lock");
        setup.options.retry_seconds = 30;
        let held = lock(&setup.install.join("m.txt"));
        script::write_helper(&setup.options).unwrap();
        let mut helper = script::spawn_helper(&setup.temp_dir, &setup.log).unwrap();
        wait_for_log(&setup, &mut helper, "Retrying backup of");
        drop(held);
        assert!(helper.wait().unwrap().success(), "{}", log_of(&setup));
        assert_updated(&setup);
    }

    #[test]
    fn a_lock_released_during_the_undo_still_restores_everything() {
        let mut setup = setup("brief-undo-lock");
        setup.options.retry_seconds = 5;
        let permanent = lock(&setup.install.join("m.txt"));
        script::write_helper(&setup.options).unwrap();
        let mut helper = script::spawn_helper(&setup.temp_dir, &setup.log).unwrap();
        // `a.txt` is already the new one while `m.txt` is retried.
        wait_for_log(&setup, &mut helper, "Retrying backup of");
        let brief = lock(&setup.install.join("a.txt"));
        wait_for_log(&setup, &mut helper, "Retrying removal of new");
        drop(brief);
        assert!(!helper.wait().unwrap().success());
        drop(permanent);
        assert!(log_of(&setup).contains("previous version was restored"), "{}", log_of(&setup));
        assert_eq!(started(&setup.install), "old");
        assert_eq!(snapshot(&setup.install), setup.before, "{}", log_of(&setup));
    }

    #[test]
    fn a_failing_undo_keeps_the_backup_and_starts_nothing() {
        let mut setup = setup("undo");
        setup.options.before_undo =
            "$hold = [IO.File]::Open([IO.Path]::Combine($appDir, 'a.txt'), 'Open', 'Read', 'Read')".into();
        let held = lock(&setup.install.join("m.txt"));
        let (success, log) = launch(&setup);
        drop(held);
        assert!(!success && log.contains("could not be restored completely"), "{log}");
        let after = snapshot(&setup.install);
        let backup = after
            .keys()
            .find(|name| name.starts_with(".wh3mm-update-backup-") && name.ends_with("/files/a.txt"))
            .unwrap_or_else(|| panic!("{log}"));
        assert_eq!(after[backup], b"old a");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!setup.install.join("started.txt").exists());
    }

    struct Sleeper(Child);
    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn sleeper(install: &Path) -> Sleeper {
        write(install, "tool/helper-tool.exe", stand_in("old"));
        write(install, "tool/sleep.flag", b"");
        Sleeper(Command::new(install.join("tool/helper-tool.exe")).spawn().unwrap())
    }

    #[test]
    fn a_program_still_running_from_the_folder_stops_the_update() {
        let setup = setup("running");
        let running = sleeper(&setup.install);
        let before = snapshot(&setup.install);
        let (success, log) = launch(&setup);
        assert!(!success, "{log}");
        assert!(
            log.contains(&format!("helper-tool (process {})", running.0.id())),
            "{log}"
        );
        assert_eq!(started(&setup.install), "old");
        assert_eq!(snapshot(&setup.install), before);
    }

    #[test]
    fn the_cancel_marker_changes_nothing() {
        let setup = setup("cancel");
        fs::write(setup.temp_dir.join(script::CANCEL_NAME), "x").unwrap();
        let (success, log) = launch(&setup);
        assert!(!success && log.contains("cancelled the update"), "{log}");
        assert_eq!(snapshot(&setup.install), setup.before);
        assert!(!setup.install.join("started.txt").exists());
    }

    #[test]
    fn a_junction_is_not_written_through() {
        let setup = setup("junction");
        let outside = temp("junction-target");
        fs::write(outside.join("data.txt"), "outside").unwrap();
        fs::remove_dir_all(setup.install.join("resources")).unwrap();
        junction(&setup.install.join("resources"), &outside);
        let (success, log) = launch(&setup);
        assert!(!success && log.contains("is a link"), "{log}");
        assert_eq!(fs::read_to_string(outside.join("data.txt")).unwrap(), "outside");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        assert_eq!(fs::read(setup.install.join("a.txt")).unwrap(), b"old a");
        assert_eq!(started(&setup.install), "old");
    }

    #[test]
    fn a_folder_where_a_file_goes_is_a_failure() {
        let setup = setup("folder");
        fs::remove_file(setup.install.join("z.txt")).unwrap();
        fs::create_dir(setup.install.join("z.txt")).unwrap();
        let before = snapshot(&setup.install);
        let (success, log) = launch(&setup);
        assert!(!success && log.contains("is a folder"), "{log}");
        assert_eq!(snapshot(&setup.install), before);
    }

    #[test]
    fn prepare_and_apply_update_an_installation() {
        let zip = zip_of(&[("app/wh3mm.exe", stand_in("new")), ("app/a.txt", b"new a")]);
        let (endpoint, url) = release_server(zip);
        let mut context = context(&temp("flow").join("fl ow ü '&"), endpoint);
        fs::write(context.install_dir.join("wh3mm.exe"), stand_in("old")).unwrap();
        context.ready_timeout = Duration::from_secs(60);
        let slot = Arc::new(UpdateSlot::default());
        run(prepare(&slot, &context, &url, &NeverCancel)).unwrap();
        apply(&slot, &context).unwrap();
        assert!(matches!(*slot.lock(), Slot::Busy));
        assert_eq!(started(&context.install_dir), "new");
        assert_eq!(fs::read(context.install_dir.join("a.txt")).unwrap(), b"new a");
    }

    #[test]
    fn apply_names_a_program_running_from_the_folder() {
        let (endpoint, url) = release_server(zip_of(&[("wh3mm.exe", b"MZ new")]));
        let context = context(&temp("apply-running"), endpoint);
        let slot = Arc::new(UpdateSlot::default());
        run(prepare(&slot, &context, &url, &NeverCancel)).unwrap();
        // A child of this process, but not one the app's exit stops.
        let running = sleeper(&context.install_dir);
        let error = apply(&slot, &context).unwrap_err();
        let expected = format!("helper-tool.exe (process {})", running.0.id());
        assert!(error.message.contains(&expected), "{}", error.message);
        assert!(!context.temp_dir().exists() && matches!(*slot.lock(), Slot::Idle));
    }

    #[test]
    fn a_helper_that_is_not_ready_in_time_is_cancelled() {
        let (endpoint, url) = release_server(zip_of(&[("wh3mm.exe", b"MZ new")]));
        let mut context = context(&temp("timeout"), endpoint);
        context.ready_timeout = Duration::ZERO;
        let slot = Arc::new(UpdateSlot::default());
        run(prepare(&slot, &context, &url, &NeverCancel)).unwrap();
        let error = apply(&slot, &context).unwrap_err();
        assert!(error.message.contains("did not become ready"), "{}", error.message);
        assert!(context.temp_dir().join(script::CANCEL_NAME).is_file());
        assert!(fs::read_to_string(&context.log_path).unwrap().contains("gave up"));
        assert!(matches!(*slot.lock(), Slot::Idle));
    }
}
