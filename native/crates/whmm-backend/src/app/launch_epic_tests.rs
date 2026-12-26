use super::*;

#[test]
fn the_argument_tail_is_everything_after_the_executable_verbatim() {
    let tail = r#"-eglv2 -AUTH_PASSWORD=code "-epicusername=A Name" -epiclocale=en"#;
    assert_eq!(argument_tail(&format!(r#""I:\games\Troy Saga\Launcher.exe" {tail}"#)), tail);
    assert_eq!(argument_tail(&format!(r"I:\games\Troy Saga\launcher\Launcher.exe {tail}")), tail);
    assert_eq!(argument_tail(&format!("Launcher.EXE {tail}")), tail);
    assert_eq!(argument_tail(r#""C:\x\Launcher.exe""#), "");
}

#[test]
fn only_a_plain_app_name_makes_a_url() {
    assert_eq!(
        launch_url("Ab_1-2").as_deref(),
        Some("com.epicgames.launcher://apps/Ab_1-2?action=launch&silent=true")
    );
    for bad in ["", "a b", "a?x=1", "a/..", "a&b", "a%20"] {
        assert_eq!(launch_url(bad), None, "{bad}");
    }
}

#[test]
fn a_secret_shows_nothing() {
    let secret = Secret::new("-AUTH_PASSWORD=hunter2");
    assert_eq!(format!("{secret:?} {:#?}", Some(&secret)).matches("hunter2").count(), 0);
}

/// The Windows calls, on a process the test starts itself (a copy of `cmd.exe` in its own folder).
#[cfg(windows)]
#[test]
fn a_process_in_the_folder_is_listed_read_and_stopped() {
    use std::os::windows::process::CommandExt;

    let folder = crate::app::state::test_support::temp_dir("epic-process");
    let executable = folder.join("Launcher.exe");
    let system = std::env::var("SystemRoot").unwrap();
    std::fs::copy(Path::new(&system).join("System32").join("cmd.exe"), &executable).unwrap();
    let host = SystemEpicHost;
    let tail = r#"/d /c "pause & rem -AUTH_PASSWORD=x "-epicusername=A Name"""#;
    let since = host.now();
    let mut child = std::process::Command::new(&executable)
        .raw_arg(tail)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let listed = host.processes_in(&folder);
    assert_eq!(listed.iter().map(|process| process.pid).collect::<Vec<_>>(), [child.id()]);
    assert!(listed[0].created >= since, "{} < {since}", listed[0].created);
    let line = host.command_line(child.id()).unwrap();
    assert_eq!(argument_tail(line.expose()), tail);
    host.terminate(child.id());
    assert!(child.try_wait().unwrap().is_some(), "stopped");
    std::fs::remove_dir_all(folder).unwrap();
}
