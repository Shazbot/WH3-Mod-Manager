//! The launcher with a script in the app's place: which starts are tried, what is remembered, and that exit codes,
//! arguments and signals pass through.
#![cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// A folder with the launcher as `wh3mm` and `script` as `wh3mm-app`; the script appends to `$LOG`.
struct Package {
    root: PathBuf,
}

impl Package {
    fn new(tag: &str, script: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("whmm-launcher é {tag} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_wh3mm-launcher"), root.join("wh3mm")).unwrap();
        let head = "#!/bin/sh\nLOG=\"${0%/*}/calls\"\nmode=normal\n[ -z \"$WHMM_BUNDLE\" ] && mode=system\n\
                    [ \"$WEBKIT_DISABLE_DMABUF_RENDERER\" = 1 ] && mode=safe\necho \"$mode $*\" >> \"$LOG\"\n";
        std::fs::write(root.join("wh3mm-app"), format!("{head}{script}\n")).unwrap();
        std::fs::set_permissions(
            root.join("wh3mm-app"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        Package { root }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.root.join("wh3mm"));
        command
            .args(args)
            .env_clear()
            // No zenity or kdialog: the dialog falls back to the script itself.
            .env("PATH", "/nonexistent")
            .env("HOME", &self.root)
            .env("WHMM_USER_DATA", self.root.join("data"))
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        // Another test may be writing its copy of the launcher while this one forks ("text file busy").
        for _ in 0..50 {
            match self.command(args).output() {
                Err(error) if error.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                other => return other.unwrap(),
            }
        }
        self.command(args).output().unwrap()
    }

    fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.root.join("calls")).unwrap_or_default();
        let _ = std::fs::remove_file(self.root.join("calls"));
        text.lines()
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    fn remembered(&self) -> String {
        std::fs::read_to_string(self.root.join("data/linux-start.txt")).unwrap_or_default()
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const READY: &str = "/bin/echo ready > \"$WHMM_READY_FILE\"; /bin/sleep 0.3";

#[test]
fn a_start_that_reports_ready_is_never_repeated_and_passes_on_the_exit_code() {
    let package = Package::new("ready", &format!("{READY}; exit 7"));
    let output = package.run(&["a b", "--x"]);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(package.calls(), ["normal a b --x"]);
    assert_eq!(
        package.remembered(),
        concat!(env!("CARGO_PKG_VERSION"), " normal\n")
    );
}

#[test]
fn a_failed_start_is_followed_by_safer_graphics_which_is_remembered() {
    let package = Package::new("safe", &format!("[ $mode = safe ] || exit 70; {READY}"));
    assert!(package.run(&[]).status.success());
    assert_eq!(package.calls(), ["normal", "safe"]);
    assert!(package.run(&[]).status.success());
    assert_eq!(package.calls(), ["safe"]);
    // An update forgets it.
    std::fs::write(package.root.join("data/linux-start.txt"), "2.99.0 safe\n").unwrap();
    assert!(package.run(&[]).status.success());
    assert_eq!(package.calls(), ["normal", "safe"]);
}

#[test]
fn a_clean_exit_before_ready_is_not_a_failure() {
    let package = Package::new("second", "exit 0");
    assert!(package.run(&[]).status.success());
    assert_eq!(package.calls(), ["normal"]);
}

#[test]
fn a_crash_before_ready_is_tried_again_and_explained() {
    let package = Package::new(
        "crash",
        "case \"$1\" in --show-start-error) exit 0;; esac; kill -ABRT $$",
    );
    let output = package.run(&[]);
    assert!(!output.status.success());
    let calls = package.calls();
    assert_eq!(calls[0], "normal");
    assert_eq!(calls[1], "safe");
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("could not start") && text.contains("linux-start.log"),
        "{text}"
    );
    assert!(text.contains("The program folder is incomplete"), "{text}");
    assert!(
        std::fs::read_to_string(package.root.join("data/linux-start.log"))
            .unwrap()
            .contains("could not start")
    );
}

#[test]
fn a_chosen_start_is_the_only_one_and_the_option_is_not_passed_on() {
    let package = Package::new(
        "chosen",
        "case \"$1\" in --show-start-error) exit 0;; esac; exit 70",
    );
    package.run(&["--safe-graphics", "keep"]);
    let calls = package.calls();
    assert_eq!(calls[0], "safe keep");
    // Only the error dialog follows (its text has lines of its own).
    let later = |call: &&String| {
        ["normal ", "safe ", "system "]
            .iter()
            .any(|mode| call.starts_with(mode))
    };
    assert!(
        calls[1..]
            .iter()
            .filter(later)
            .all(|call| call.contains("--show-start-error")),
        "{calls:?}"
    );
    assert_eq!(package.remembered(), "");
}

#[test]
fn no_display_is_told_once_without_trying_anything_else() {
    let package = Package::new("nodisplay", "exit 78");
    let output = package.run(&[]);
    assert_eq!(output.status.code(), Some(78));
    assert_eq!(package.calls(), ["normal"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("No graphical display"));
}

#[test]
fn a_signal_reaches_the_app_and_ends_the_launcher_the_same_way() {
    let package = Package::new("signal", "echo up > \"${0%/*}/up\"; exec /bin/sleep 30");
    let mut child = package.command(&[]).spawn().unwrap();
    for _ in 0..500 {
        if package.root.join("up").is_file() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(Command::new("kill")
        .arg(child.id().to_string())
        .status()
        .unwrap()
        .success());
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(15), "{status}");
    assert_eq!(package.calls(), ["normal"]);
}
