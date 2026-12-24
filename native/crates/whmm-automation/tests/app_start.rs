//! Finding and starting the app. This test has its own `main`: a copy of it named `wh3mm` is the app that is started.
//! Nothing else is ever started.
mod app_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use app_support::{context, endpoint, run, Folder};
use whmm_automation::app_client::Link;
use whmm_automation::{Code, Context};

/// How long the fake app stays after writing that it started.
const LIVES: Duration = Duration::from_secs(4);
const PARENT: &str = "--start-the-app-in";

/// Writes beside itself where it runs and whether it has an output, and later that it is still there.
fn fake_app(executable: &Path) {
    let folder = executable.parent().unwrap();
    let here = std::env::current_dir().unwrap();
    let text = format!("{}\n{}", here.display(), has_output());
    std::fs::write(folder.join("started.tmp"), text).unwrap();
    std::fs::rename(folder.join("started.tmp"), folder.join("started")).unwrap();
    std::thread::sleep(LIVES);
    let _ = std::fs::write(folder.join("survived"), "");
}

#[cfg(windows)]
fn has_output() -> bool {
    use std::os::windows::io::AsRawHandle as _;
    !std::io::stdout().as_raw_handle().is_null()
}

#[cfg(unix)]
fn has_output() -> bool {
    std::fs::read_link("/proc/self/fd/1").is_ok_and(|target| target != Path::new("/dev/null"))
}

/// A folder holding a copy of this program as the app.
fn installed(folder: &Folder) -> PathBuf {
    let app = folder
        .0
        .join(if cfg!(windows) { "wh3mm.exe" } else { "wh3mm" });
    std::fs::copy(std::env::current_exe().unwrap(), &app).unwrap();
    app
}

/// Asks for something that needs the app, with a start timeout that the fake app lets run out.
fn ask(context: &Context, app_path: Option<&str>) -> String {
    let app_path = app_path.map_or(String::new(), |path| {
        format!(
            r#","appPath":{}"#,
            whmm_automation::Json::Str(path.into()).to_json_string()
        )
    });
    let request = format!(r#"{{"operation":"mods_list","startTimeoutSeconds":1{app_path}}}"#);
    let error = run(context, &request).unwrap_err();
    assert_eq!(error.code, Code::IoAccess);
    error.message
}

fn wait_for(file: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(text) = std::fs::read_to_string(file) {
            return text;
        }
        assert!(Instant::now() < deadline, "no {}", file.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

const TIMED_OUT: &str = "WHMM did not finish loading within 1 seconds";

/// Starts the app the way `name` says and checks that it ran in its own folder without a stream of this process.
fn starts(name: &str, arrange: impl FnOnce(&Folder, &Path, &mut Context) -> Option<String>) {
    let folder = Folder::new();
    let install = Folder::new();
    let app = installed(&install);
    let mut context = context(&folder, Link::Endpoint(endpoint(&folder)));
    let app_path = arrange(&folder, &app, &mut context);
    assert_eq!(ask(&context, app_path.as_deref()), TIMED_OUT, "{name}");
    let started = wait_for(&install.0.join("started"));
    let (here, output) = started.split_once('\n').unwrap();
    assert_eq!(
        Path::new(here).canonicalize().unwrap(),
        install.0.canonicalize().unwrap(),
        "{name}"
    );
    assert_eq!(output, "false", "{name}: the app has an output");
    // Let it end before its folder is removed.
    wait_for(&install.0.join("survived"));
    std::thread::sleep(Duration::from_millis(200));
    println!("ok: started through {name}");
}

fn every_way_to_find_the_app() {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    starts("appPath", |_, app, _| Some(text(app)));
    starts("WHMM_APP_PATH", |_, app, context| {
        context
            .environment
            .insert("WHMM_APP_PATH".into(), text(app));
        None
    });
    starts("the folder of the tool", |_, app, context| {
        context.app.as_mut().unwrap().tool_directory = app.parent().map(PathBuf::from);
        None
    });
    starts("the info file", |folder, app, _| {
        let data = if cfg!(windows) {
            folder.0.join("user/wh3mm")
        } else if cfg!(target_os = "macos") {
            folder.0.join("user/Library/Application Support/wh3mm")
        } else {
            folder.0.join("user/wh3mm")
        };
        std::fs::create_dir_all(&data).unwrap();
        let info = format!(
            r#"{{"exePath":{},"protocolVersion":1}}"#,
            whmm_automation::Json::Str(text(app)).to_json_string()
        );
        std::fs::write(data.join("app-control.json"), info).unwrap();
        None
    });
}

fn a_missing_app_is_an_error() {
    let folder = Folder::new();
    let context = context(&folder, Link::Endpoint(endpoint(&folder)));
    let missing = folder.text("nowhere");
    assert_eq!(
        ask(&context, Some(&missing)),
        format!("Could not start WHMM: spawn {missing} ENOENT")
    );
    assert!(ask(&context, None).contains("executable is unknown"));
    println!("ok: a missing app");
}

/// The tool ends right after starting the app. Whoever reads the tool's output must see its end at once, and the app
/// must run on.
fn the_app_outlives_the_tool_and_holds_none_of_its_streams() {
    let install = Folder::new();
    let app = installed(&install);
    let start = Instant::now();
    let output = Command::new(std::env::current_exe().unwrap())
        .arg(PARENT)
        .arg(&app)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        start.elapsed() < LIVES,
        "the output stayed open for {:?}",
        start.elapsed()
    );
    assert!(!install.0.join("survived").exists());
    wait_for(&install.0.join("survived"));
    std::thread::sleep(Duration::from_millis(200));
    println!("ok: the app outlives the tool");
}

fn main() {
    let executable = std::env::current_exe().unwrap();
    if executable.file_stem().is_some_and(|name| name == "wh3mm") {
        return fake_app(&executable);
    }
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some(PARENT) {
        let app = arguments.next().unwrap();
        let folder = Folder::new();
        let context = context(&folder, Link::Endpoint(endpoint(&folder)));
        assert_eq!(ask(&context, Some(&app)), TIMED_OUT);
        return;
    }
    // A test filter is for the other test programs.
    every_way_to_find_the_app();
    a_missing_app_is_an_error();
    the_app_outlives_the_tool_and_holds_none_of_its_streams();
}
