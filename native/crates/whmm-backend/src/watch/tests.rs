use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::fsops::{Info, StatFailure};
use super::tree::{Mode, OutKind, RootState, Settle};
use crate::{Backend, CommandError, EventSink};

// --- the rules, with a fake clock -------------------------------------------------------------------------------

fn file(size: u64, mtime_ms: f64) -> Info {
    Info { is_dir: false, is_file: true, is_symlink: false, size, mtime_ms, ino: Some(1) }
}

fn state(settle: bool) -> (RootState, Instant) {
    let settle = settle.then_some(Settle { stability: Duration::from_millis(200), poll: Duration::from_millis(50) });
    let mut root = RootState::new("r".into(), PathBuf::from("/w"), 0, false, settle, Duration::from_millis(100));
    root.attached = true;
    root.ready = true;
    (root, Instant::now())
}

fn kinds(root: &mut RootState) -> Vec<OutKind> {
    std::mem::take(&mut root.out).into_iter().map(|out| out.kind).collect()
}

#[test]
fn rules_initial_scan_is_silent_and_later_files_are_reported() {
    let (mut root, t0) = state(false);
    root.present(PathBuf::from("/w/a.pack"), file(1, 1.0), t0, Mode::Initial);
    assert!(kinds(&mut root).is_empty());
    root.present(PathBuf::from("/w/b.pack"), file(1, 1.0), t0, Mode::Event);
    assert_eq!(kinds(&mut root), vec![OutKind::Added]);
    // The same observation again, and a deeper path, are dropped.
    root.present(PathBuf::from("/w/b.pack"), file(1, 1.0), t0, Mode::Event);
    root.present(PathBuf::from("/w/s/c/x.pack"), file(1, 1.0), t0, Mode::Event);
    assert!(kinds(&mut root).is_empty());
    root.present(PathBuf::from("/w/b.pack"), file(2, 1.0), t0, Mode::Event);
    assert_eq!(kinds(&mut root), vec![OutKind::Changed]);
}

#[test]
fn rules_removal_is_held_and_a_return_inside_the_window_is_one_change() {
    let (mut root, t0) = state(false);
    let path = PathBuf::from("/w/a.pack");
    root.present(path.clone(), file(1, 1.0), t0, Mode::Initial);
    root.missing(path.clone(), t0, Mode::Event);
    assert!(kinds(&mut root).is_empty());
    root.present(path.clone(), file(2, 2.0), t0 + Duration::from_millis(50), Mode::Event);
    root.expire_held(t0 + Duration::from_millis(200));
    assert_eq!(kinds(&mut root), vec![OutKind::Changed]);
    // A return after the window is a remove and an add.
    root.missing(path.clone(), t0, Mode::Event);
    root.expire_held(t0 + Duration::from_millis(150));
    root.present(path, file(3, 3.0), t0 + Duration::from_millis(160), Mode::Event);
    assert_eq!(kinds(&mut root), vec![OutKind::Removed, OutKind::Added]);
}

#[test]
fn rules_settle_waits_for_a_stable_size_and_swallows_repeat_triggers() {
    let (mut root, t0) = state(true);
    let path = PathBuf::from("/w/big.pack");
    root.present(path.clone(), file(10, 1.0), t0, Mode::Event);
    assert!(kinds(&mut root).is_empty());
    assert_eq!(root.due_polls(t0), Vec::<PathBuf>::new());
    let step = |ms: u64| t0 + Duration::from_millis(ms);
    root.apply_poll(path.clone(), Ok((10, 1.0)), step(50));
    // A growing size restarts the wait.
    root.apply_poll(path.clone(), Ok((20, 2.0)), step(100));
    root.apply_poll(path.clone(), Ok((20, 2.0)), step(250));
    assert!(kinds(&mut root).is_empty());
    root.present(path.clone(), file(20, 3.0), step(260), Mode::Event);
    root.apply_poll(path.clone(), Ok((20, 3.0)), step(300));
    assert!(kinds(&mut root).is_empty());
    root.apply_poll(path.clone(), Ok((20, 3.0)), step(450));
    assert!(kinds(&mut root).is_empty());
    root.apply_poll(path.clone(), Ok((20, 3.0)), step(470));
    let out = std::mem::take(&mut root.out);
    assert_eq!(out.len(), 1);
    assert_eq!((out[0].kind, out[0].info.size), (OutKind::Added, 20));
}

#[test]
fn rules_removal_while_settling() {
    let (mut root, t0) = state(true);
    let added = PathBuf::from("/w/new.pack");
    root.present(added.clone(), file(1, 1.0), t0, Mode::Event);
    root.apply_poll(added.clone(), Err(StatFailure::Missing), t0 + Duration::from_millis(50));
    root.expire_held(t0 + Duration::from_secs(1));
    assert!(kinds(&mut root).is_empty());

    let changed = PathBuf::from("/w/old.pack");
    root.present(changed.clone(), file(1, 1.0), t0, Mode::Initial);
    root.present(changed.clone(), file(2, 2.0), t0, Mode::Event);
    root.missing(changed.clone(), t0, Mode::Event);
    root.expire_held(t0 + Duration::from_secs(1));
    assert_eq!(kinds(&mut root), vec![OutKind::Removed]);
    // A stat that fails some other way drops the event and reports an error.
    root.present(added.clone(), file(1, 1.0), t0, Mode::Event);
    root.apply_poll(added, Err(StatFailure::Failed("EBUSY".into(), "busy".into())), t0);
    assert!(kinds(&mut root).is_empty());
    assert_eq!(root.errors.len(), 1);
}

#[test]
fn rules_directory_removal_reports_children_first() {
    let mut root = RootState::new("r".into(), PathBuf::from("/w"), 1, false, None, Duration::ZERO);
    let t0 = Instant::now();
    let dir = Info { is_dir: true, is_file: false, is_symlink: false, size: 0, mtime_ms: 0.0, ino: None };
    root.present(PathBuf::from("/w/d"), dir, t0, Mode::Initial);
    root.present(PathBuf::from("/w/d/x.pack"), file(1, 1.0), t0, Mode::Initial);
    root.missing(PathBuf::from("/w/d"), t0, Mode::Event);
    assert_eq!(kinds(&mut root), vec![OutKind::Removed, OutKind::RemovedDir]);
    assert_eq!(root.unwatch, vec![PathBuf::from("/w/d")]);
}

// --- the command, against real folders ----------------------------------------------------------------------------

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("whmm-watch-core-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&path).unwrap();
        Temp(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn units(path: &Path) -> Vec<u16> {
    super::units_of(path)
}

fn root_json(id: &str, path: &Path, depth: u32, follow: bool, settle: bool) -> Value {
    json!({
        "rootId": id, "pathUnits": units(path), "depth": depth, "followSymlinks": follow,
        "settle": if settle { json!({"stabilityMs": 250, "pollMs": 25}) } else { Value::Null },
    })
}

type Task = tokio::task::JoinHandle<Result<String, CommandError>>;

struct Watch {
    backend: Backend,
    rec: Arc<Recorder>,
    task: Option<Task>,
    id: String,
}

impl Watch {
    async fn start(roots: Vec<Value>, extra: Value) -> Watch {
        let rec = Arc::new(Recorder::default());
        let backend = Backend::with_commands("t", rec.clone(), crate::watch::commands());
        let id = format!("watch-test-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut args = json!({"roots": roots, "atomicMs": 100, "polling": null, "ignoreSubstrings": [], "fileExtensions": []});
        for (key, value) in extra.as_object().into_iter().flatten() {
            args[key] = value.clone();
        }
        let (b, request, text) = (backend.clone(), id.clone(), args.to_string());
        let task = tokio::spawn(async move { b.call("watch_start", &text, Some(&request)).await });
        let watch = Watch { backend, rec, task: Some(task), id };
        let count = watch.roots_len(&args);
        watch.wait(|w| w.names("watch_ready").len() == count, "ready").await;
        watch
    }

    fn roots_len(&self, args: &Value) -> usize {
        args["roots"].as_array().unwrap().len()
    }

    fn names(&self, name: &str) -> Vec<Value> {
        self.rec.0.lock().unwrap().iter().filter(|(n, _)| n == name).map(|(_, json)| serde_json::from_str(json).unwrap()).collect()
    }

    /// `(kind, path)` of every event item, in arrival order.
    fn events(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for batch in self.names("watch_events") {
            assert_eq!(batch["requestId"], self.id.as_str());
            for item in batch["events"].as_array().unwrap() {
                let units: Vec<u16> = item["pathUnits"].as_array().unwrap().iter().map(|u| u.as_u64().unwrap() as u16).collect();
                out.push((item["kind"].as_str().unwrap().to_string(), String::from_utf16(&units).unwrap()));
            }
        }
        out
    }

    fn seq(&self, path: &Path) -> Vec<String> {
        let want = path.to_string_lossy().to_string();
        self.events().into_iter().filter(|(_, p)| *p == want).map(|(k, _)| k).collect()
    }

    async fn wait(&self, condition: impl Fn(&Watch) -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", self.events());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn stop(&mut self) -> CommandError {
        self.backend.cancel(&self.id);
        self.task.take().unwrap().await.unwrap().unwrap_err()
    }
}

async fn sleep(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test]
async fn add_change_remove_and_existing_files_stay_silent() {
    let temp = Temp::new();
    fs::write(temp.join("existing.pack"), "old").unwrap();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    sleep(300).await;
    assert!(watch.events().is_empty());
    let pack = temp.join("new.pack");
    fs::write(&pack, "pack").unwrap();
    watch.wait(|w| w.seq(&pack) == ["added"], "added").await;
    fs::write(&pack, "pack with more bytes").unwrap();
    watch.wait(|w| w.seq(&pack) == ["added", "changed"], "changed").await;
    fs::remove_file(&pack).unwrap();
    watch.wait(|w| w.seq(&pack) == ["added", "changed", "removed"], "removed").await;
    let item = watch.names("watch_events").pop().unwrap();
    assert_eq!(item["events"][0]["isFile"], true);
    assert_eq!(watch.names("watch_ready").len(), 1);
    assert_eq!(watch.stop().await.code, "CANCELLED");
}

#[tokio::test]
async fn rename_is_a_removal_and_an_add() {
    let temp = Temp::new();
    fs::write(temp.join("old.pack"), "content").unwrap();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    fs::rename(temp.join("old.pack"), temp.join("new.pack")).unwrap();
    watch.wait(|w| !w.seq(&temp.join("new.pack")).is_empty() && !w.seq(&temp.join("old.pack")).is_empty(), "rename").await;
    sleep(300).await;
    assert_eq!(watch.seq(&temp.join("old.pack")), ["removed"]);
    assert_eq!(watch.seq(&temp.join("new.pack")), ["added"]);
    let events = watch.events();
    assert_eq!(events[0].0, "removed");
    watch.stop().await;
}

#[tokio::test]
async fn atomic_replace_and_quick_recreate_are_one_change() {
    let temp = Temp::new();
    let pack = temp.join("a.pack");
    fs::write(&pack, "old").unwrap();
    fs::write(temp.join("a.pack.tmp"), "replacement of another size").unwrap();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    fs::rename(temp.join("a.pack.tmp"), &pack).unwrap();
    watch.wait(|w| !w.seq(&pack).is_empty(), "replace").await;
    sleep(400).await;
    assert_eq!(watch.seq(&pack), ["changed"]);
    fs::remove_file(&pack).unwrap();
    fs::write(&pack, "another new content").unwrap();
    watch.wait(|w| w.seq(&pack).len() == 2, "recreate").await;
    sleep(400).await;
    assert_eq!(watch.seq(&pack), ["changed", "changed"]);
    // A recreate after the window is a removal, then an add.
    fs::remove_file(&pack).unwrap();
    sleep(400).await;
    fs::write(&pack, "late").unwrap();
    watch.wait(|w| w.seq(&pack).len() == 4, "late recreate").await;
    assert_eq!(&watch.seq(&pack)[2..], ["removed", "added"]);
    watch.stop().await;
}

#[tokio::test]
async fn chunked_write_gives_one_add_after_the_last_write() {
    let temp = Temp::new();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    let pack = temp.join("big.pack");
    for chunk in 0..6u8 {
        use std::io::Write;
        fs::OpenOptions::new().create(true).append(true).open(&pack).unwrap().write_all(&[chunk; 4096]).unwrap();
        sleep(100).await;
    }
    let last = Instant::now();
    watch.wait(|w| w.seq(&pack) == ["added"], "settled add").await;
    assert!(last.elapsed() >= Duration::from_millis(150), "settle lasted {:?}", last.elapsed());
    sleep(500).await;
    assert_eq!(watch.seq(&pack), ["added"]);
    watch.stop().await;
}

#[tokio::test]
async fn removal_while_settling() {
    let temp = Temp::new();
    let changed = temp.join("changed.pack");
    fs::write(&changed, "old").unwrap();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    let added = temp.join("added.pack");
    fs::write(&added, "x").unwrap();
    fs::write(&changed, "another size").unwrap();
    sleep(80).await;
    fs::remove_file(&added).unwrap();
    fs::remove_file(&changed).unwrap();
    watch.wait(|w| w.seq(&changed) == ["removed"], "changed removal").await;
    sleep(600).await;
    assert!(watch.seq(&added).is_empty());
    assert_eq!(watch.seq(&changed), ["removed"]);
    assert!(watch.names("watch_error").is_empty());
    watch.stop().await;
}

#[tokio::test]
async fn depth_zero_and_one() {
    let temp = Temp::new();
    fs::create_dir_all(temp.join("sub").join("deep")).unwrap();
    let mut shallow = Watch::start(vec![root_json("d0", &temp.0, 0, true, false)], json!({})).await;
    let top = temp.join("top.pack");
    let nested = temp.join("sub").join("x.pack");
    fs::write(&nested, "x").unwrap();
    fs::write(&top, "x").unwrap();
    shallow.wait(|w| w.seq(&top) == ["added"], "top").await;
    sleep(300).await;
    assert!(shallow.seq(&nested).is_empty());
    shallow.stop().await;

    let mut deeper = Watch::start(vec![root_json("d1", &temp.0, 1, true, false)], json!({})).await;
    let grandchild = temp.join("sub").join("y.pack");
    let too_deep = temp.join("sub").join("deep").join("z.pack");
    fs::write(&too_deep, "x").unwrap();
    fs::write(&grandchild, "x").unwrap();
    deeper.wait(|w| w.seq(&grandchild) == ["added"], "grandchild").await;
    sleep(300).await;
    assert!(deeper.seq(&too_deep).is_empty());
    deeper.stop().await;
}

#[tokio::test]
async fn filters_skip_ignored_paths_and_other_extensions() {
    let temp = Temp::new();
    fs::create_dir_all(temp.join("whmm_backups")).unwrap();
    let mut watch = Watch::start(
        vec![root_json("custom", &temp.0, 1, false, false)],
        json!({"ignoreSubstrings": ["whmm_backups"], "fileExtensions": [".pack", "_legacy.bin"]}),
    )
    .await;
    let files = ["a.PACK", "b.txt", "c_legacy.bin", "whmm_backups/old.pack"].map(|name| temp.join(name));
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    watch.wait(|w| w.seq(&files[0]) == ["added"] && w.seq(&files[2]) == ["added"], "pack and bin").await;
    sleep(300).await;
    assert!(watch.seq(&files[1]).is_empty() && watch.seq(&files[3]).is_empty());
    watch.stop().await;
}

#[tokio::test]
async fn missing_root_reports_what_appears_one_or_two_levels_down() {
    let temp = Temp::new();
    let one = temp.join("downloads");
    let two = temp.join("gap").join("downloads");
    let mut watch = Watch::start(
        vec![root_json("one", &one, 1, true, true), root_json("two", &two, 1, true, true)],
        json!({}),
    )
    .await;
    fs::create_dir_all(&one).unwrap();
    fs::create_dir_all(&two).unwrap();
    sleep(150).await;
    // A pack already inside when the folder is found is reported too; later ones as usual.
    let late_one = one.join("x.pack");
    let late_two = two.join("y.pack");
    fs::write(&late_one, "x").unwrap();
    fs::write(&late_two, "y").unwrap();
    watch.wait(|w| w.seq(&late_one) == ["added"] && w.seq(&late_two) == ["added"], "late packs").await;
    sleep(300).await;
    assert_eq!(watch.names("watch_ready").len(), 2);
    assert_eq!(watch.seq(&late_one), ["added"]);
    watch.stop().await;
}

#[tokio::test]
async fn packs_in_a_folder_created_with_content_are_reported() {
    let temp = Temp::new();
    let folder = temp.join("later");
    let mut watch = Watch::start(vec![root_json("later", &folder, 0, false, false)], json!({})).await;
    let staged = temp.join("staged");
    fs::create_dir_all(&staged).unwrap();
    fs::write(staged.join("a.pack"), "x").unwrap();
    fs::rename(&staged, &folder).unwrap();
    let pack = folder.join("a.pack");
    watch.wait(|w| w.seq(&pack) == ["added"], "pack inside a moved-in folder").await;
    watch.stop().await;
}

/// Removes what `make_dir_link` made: a junction is a folder, a symbolic link is a file.
fn remove_dir_link(link: &Path) {
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}

fn make_dir_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[tokio::test]
async fn a_linked_folder_is_not_entered_without_following() {
    let temp = Temp::new();
    let custom = temp.join("custom");
    let elsewhere = temp.join("elsewhere");
    fs::create_dir_all(&custom).unwrap();
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("inner.pack"), "x").unwrap();
    let mut watch = Watch::start(vec![root_json("custom", &custom, 1, false, false)], json!({"fileExtensions": [".pack"]})).await;
    let link = custom.join("sub");
    assert!(make_dir_link(&link, &elsewhere), "creating a junction or directory link failed");
    let sibling = custom.join("sibling.pack");
    fs::write(&sibling, "x").unwrap();
    fs::write(elsewhere.join("later.pack"), "x").unwrap();
    watch.wait(|w| w.seq(&sibling) == ["added"], "sibling").await;
    sleep(400).await;
    assert_eq!(watch.events().len(), 1, "{:?}", watch.events());
    watch.stop().await;
    remove_dir_link(&link);
}

#[tokio::test]
async fn a_followed_linked_folder_is_traversed_without_a_filter_and_dropped_with_one() {
    let temp = Temp::new();
    let content = temp.join("content");
    let target = temp.join("target");
    fs::create_dir_all(&content).unwrap();
    fs::create_dir_all(&target).unwrap();
    let link = content.join("123");
    assert!(make_dir_link(&link, &target));
    let mut open = Watch::start(vec![root_json("open", &content, 1, true, false)], json!({})).await;
    let mut filtered = Watch::start(vec![root_json("filtered", &content, 1, true, false)], json!({"fileExtensions": [".pack"]})).await;
    fs::write(target.join("new.pack"), "x").unwrap();
    let through_link = link.join("new.pack");
    open.wait(|w| w.seq(&through_link) == ["added"], "followed junction").await;
    let item = open.names("watch_events").remove(0);
    assert_eq!(item["events"][0]["isFile"], true);
    sleep(400).await;
    // The link is not named .pack, so the filter never enters it.
    assert!(filtered.events().is_empty(), "{:?}", filtered.events());
    open.stop().await;
    filtered.stop().await;
    remove_dir_link(&link);
}

#[tokio::test]
async fn file_links_are_entries_and_a_dangling_one_is_nothing() {
    let temp = Temp::new();
    let folder = temp.join("data");
    fs::create_dir_all(&folder).unwrap();
    let target = temp.join("target.pack");
    fs::write(&target, "target content").unwrap();
    let mut watch = Watch::start(vec![root_json("data", &folder, 0, false, true)], json!({})).await;
    let link = folder.join("x.pack");
    let dangling = folder.join("dangling.pack");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link).is_ok()
        && std::os::windows::fs::symlink_file(temp.join("missing.pack"), &dangling).is_ok();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link).is_ok() && std::os::unix::fs::symlink(temp.join("missing.pack"), &dangling).is_ok();
    if !made {
        eprintln!("file symlinks need privilege here: skipped");
        watch.stop().await;
        return;
    }
    watch.wait(|w| w.seq(&link) == ["added"], "link").await;
    sleep(400).await;
    assert!(watch.seq(&dangling).is_empty());
    let item = watch.names("watch_events").remove(0);
    assert_eq!(item["events"][0]["isSymlink"], true);
    watch.stop().await;
}

#[tokio::test]
async fn polling_reports_add_change_and_removal_without_an_initial_change() {
    let temp = Temp::new();
    let existing = temp.join("script_log_old.txt");
    fs::write(&existing, "line\n").unwrap();
    let mut watch = Watch::start(
        vec![root_json("logs", &temp.0, 0, true, true)],
        json!({"polling": {"intervalMs": 40}, "fileExtensions": [".txt"]}),
    )
    .await;
    sleep(300).await;
    assert!(watch.events().is_empty());
    let log = temp.join("script_log_new.txt");
    fs::write(&log, "line\n").unwrap();
    fs::write(temp.join("notes.log"), "x").unwrap();
    watch.wait(|w| w.seq(&log) == ["added"], "polled add").await;
    fs::write(&log, "line\nmore lines\n").unwrap();
    watch.wait(|w| w.seq(&log) == ["added", "changed"], "polled change").await;
    fs::remove_file(&log).unwrap();
    watch.wait(|w| w.seq(&log) == ["added", "changed", "removed"], "polled removal").await;
    assert_eq!(watch.events().len(), 3);
    watch.stop().await;
}

#[tokio::test]
async fn cancel_returns_cancelled_and_nothing_follows() {
    let temp = Temp::new();
    let mut watch = Watch::start(vec![root_json("data", &temp.0, 0, false, true)], json!({})).await;
    fs::write(temp.join("pending.pack"), "x").unwrap();
    sleep(60).await;
    assert_eq!(watch.stop().await.code, "CANCELLED");
    let seen = watch.events().len();
    fs::write(temp.join("late.pack"), "x").unwrap();
    sleep(600).await;
    assert_eq!(watch.events().len(), seen);
    assert!(watch.events().is_empty());
}

#[tokio::test]
async fn invalid_arguments() {
    let rec = Arc::new(Recorder::default());
    let backend = Backend::with_commands("t", rec, crate::watch::commands());
    let args = json!({"roots": [], "atomicMs": 100, "polling": null}).to_string();
    assert_eq!(backend.call("watch_start", &args, None).await.unwrap_err().code, "INVALID_ARGS");
    let relative = json!({"roots": [root_json("r", Path::new("relative"), 0, false, false)], "atomicMs": 0, "polling": null}).to_string();
    assert_eq!(backend.call("watch_start", &relative, Some("a")).await.unwrap_err().code, "INVALID_ARGS");
    let temp = Temp::new();
    let twice = json!({"roots": [root_json("r", &temp.0, 0, false, false), root_json("r", &temp.0, 0, false, false)], "atomicMs": 0, "polling": null}).to_string();
    assert_eq!(backend.call("watch_start", &twice, Some("b")).await.unwrap_err().code, "INVALID_ARGS");
}
