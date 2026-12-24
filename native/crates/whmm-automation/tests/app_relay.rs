//! The WSL relay, with fake `powershell.exe` and `wslpath` scripts given by their full paths. Nothing here reaches
//! Windows.
#![cfg(target_os = "linux")]
mod app_support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use app_support::{context, run, Folder};
use whmm_automation::app_client::Link;
use whmm_automation::{Code, Context};
use whmm_core::db::{base64_decode, base64_encode};

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// `powershell` records each script it is given in `calls`, then does `body`; `$n` is the number of the call.
fn relay(folder: &Folder, body: &str) -> Context {
    let mut context = context(folder, Link::WindowsRelay);
    let calls = folder.0.join("calls");
    std::fs::create_dir(&calls).unwrap();
    script(
        &folder.0.join("powershell.exe"),
        &format!(
            "n=$(/bin/ls {calls} | /usr/bin/wc -l)\nfor last; do :; done\n\
             printf %s \"$last\" > {calls}/$n\n{body}",
            calls = calls.display()
        ),
    );
    script(
        &folder.0.join("wslpath"),
        "if [ \"$1\" = -w ]; then printf '%s\\n' \"C:\\\\Tom's\\\\wh3mm.exe\"; else printf '%s\\n' \"$FAKE_LOCAL\"; fi",
    );
    let host = context.app.as_mut().unwrap();
    host.powershell = folder.0.join("powershell.exe");
    host.wslpath = folder.0.join("wslpath");
    context
}

/// The PowerShell text of call `n`.
fn call(folder: &Folder, n: usize) -> String {
    let encoded = std::fs::read_to_string(folder.0.join(format!("calls/{n}"))).unwrap();
    let bytes = base64_decode(&encoded).unwrap();
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn answer(response: &str) -> String {
    let mut encoded = String::new();
    base64_encode(response.as_bytes(), &mut encoded);
    format!("printf %s {encoded}")
}

const STATUS: &str = r#"{"operation":"app_status"}"#;

#[test]
fn a_request_goes_through_powershell() {
    let folder = Folder::new();
    let context = relay(&folder, &answer(r#"{"ok":true,"result":{"game":"wh3 é"}}"#));
    let (data, _) = run(&context, STATUS).unwrap();
    assert_eq!(data, r#"{"running":true,"game":"wh3 é"}"#);
    let text = call(&folder, 0);
    assert!(text.contains("$name='wh3mm-control-'+$env:USERNAME.ToLower()"));
    let start = text.find("FromBase64String('").unwrap() + "FromBase64String('".len();
    let request = &text[start..start + text[start..].find('\'').unwrap()];
    let request = String::from_utf8(base64_decode(request).unwrap()).unwrap();
    assert!(request.contains(r#""method":"status""#), "{request}");
}

#[test]
fn the_exit_codes_of_the_script() {
    for (exit, expected) in [
        (3, None),
        (
            4,
            Some((
                Code::Internal,
                "WHMM closed the connection without answering",
            )),
        ),
        (
            7,
            Some((
                Code::IoAccess,
                "Could not reach WHMM through powershell.exe (exit 7)",
            )),
        ),
    ] {
        let folder = Folder::new();
        let context = relay(&folder, &format!("exit {exit}"));
        match (run(&context, STATUS), expected) {
            (Ok((data, _)), None) => assert_eq!(data, r#"{"running":false}"#),
            (Err(error), Some(expected)) => {
                assert_eq!((error.code, error.message.as_str()), expected)
            }
            (result, _) => panic!("exit {exit}: {result:?}"),
        }
    }
}

#[test]
fn a_missing_powershell_is_an_access_error() {
    let folder = Folder::new();
    let context = context(&folder, Link::WindowsRelay);
    let error = run(&context, STATUS).unwrap_err();
    assert_eq!(error.code, Code::IoAccess);
    assert!(error.message.ends_with("no-powershell ENOENT"), "{error}");
}

#[test]
fn a_cancel_kills_the_child() {
    let folder = Folder::new();
    let pid = folder.text("pid");
    let context = relay(&folder, &format!("echo $$ > {pid}\nexec /bin/sleep 30"));
    let cancel = context.cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        cancel.cancel();
    });
    let start = Instant::now();
    let error = run(&context, STATUS).unwrap_err();
    assert_eq!(error.code, Code::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(3));
    canceller.join().unwrap();
    let pid = std::fs::read_to_string(pid).unwrap();
    let status = format!("/proc/{}/status", pid.trim());
    let deadline = Instant::now() + Duration::from_secs(2);
    // Gone, or a zombie that waits to be reaped.
    while std::fs::read_to_string(&status).is_ok_and(|text| !text.contains("State:\tZ")) {
        assert!(Instant::now() < deadline, "the child is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `/bin/true` stands for the app: it exists and is never started, only named to `Start-Process`.
#[test]
fn the_app_is_started_through_powershell_with_its_path_quoted() {
    let folder = Folder::new();
    // Relay: not running. Then the start. Then the app answers.
    let body = format!(
        "case $n in 0) exit 3;; 1) exit 0;; *) {};; esac",
        answer(r#"{"ok":true,"result":{}}"#)
    );
    let context = relay(&folder, &body);
    let (data, _) = run(
        &context,
        r#"{"operation":"presets_list","appPath":"/bin/true"}"#,
    )
    .unwrap();
    assert_eq!(data, r#"{"startedApp":true}"#);
    assert_eq!(
        call(&folder, 1),
        r"Start-Process -FilePath 'C:\Tom''s\wh3mm.exe'"
    );
}

#[test]
fn the_recorded_path_is_found_through_the_windows_profile() {
    let folder = Folder::new();
    let data = folder.0.join("profile/wh3mm");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("app-control.json"),
        r#"{"exePath":"/bin/true","protocolVersion":1}"#,
    )
    .unwrap();
    let body = format!(
        "case $n in 0) exit 3;; 1) printf %s 'C:\\Users\\x';; 2) exit 0;; *) {};; esac",
        answer(r#"{"ok":true,"result":{}}"#)
    );
    let mut context = relay(&folder, &body);
    // The fake `wslpath -u` answers with this folder.
    let host = context.app.as_mut().unwrap();
    script(
        &host.wslpath,
        &format!(
            "if [ \"$1\" = -w ]; then echo 'C:\\wh3mm.exe'; else echo {}; fi",
            folder.text("profile")
        ),
    );
    let (result, _) = run(&context, r#"{"operation":"presets_list"}"#).unwrap();
    assert_eq!(result, r#"{"startedApp":true}"#);
    assert!(call(&folder, 1).contains("GetFolderPath('ApplicationData')"));
}
