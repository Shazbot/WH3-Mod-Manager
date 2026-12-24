//! What unsubscribing and force resubscribing delete (`config/userModDeleteIpc`), with a script standing in for the
//! Steam worker so that it runs on every system. Temporary folders only; Steam is never reached.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use whmm_core::json::Json;

use crate::app::state::test_support::{state, temp_dir, Recorder};
use crate::app::state::AppState;

struct Fixture {
    state: Arc<AppState>,
    events: Arc<Recorder>,
    root: PathBuf,
    content: PathBuf,
}

/// Records its arguments and answers every request with an empty message.
pub(in crate::app) fn worker(root: &Path) -> PathBuf {
    #[cfg(windows)]
    let (name, script) = (
        "worker.cmd",
        "@echo off\r\necho %*>>\"%~dp0calls.log\"\r\necho {\"msg\":{}}\r\n",
    );
    #[cfg(unix)]
    let (name, script) = (
        "worker.sh",
        "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/calls.log\"\necho '{\"msg\":{}}'\n",
    );
    let path = root.join(name);
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn put(path: PathBuf) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"x").unwrap();
    path
}

fn listed(path: &Path, id: &str, kind: &str) -> Value {
    json!({ "name": path.file_name().unwrap().to_string_lossy(), "path": path, "workshopId": id, "sourceKind": kind,
        "isInData": kind == "data", "isDeleted": false, "humanName": "" })
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let (state, events) = state();
        let state = Arc::new(state);
        let root = temp_dir(tag);
        state.steam_sidecar.set(worker(&root)).unwrap();
        let content = root.join("content");
        std::fs::create_dir_all(&content).unwrap();
        Self {
            state,
            events,
            root,
            content,
        }
    }

    fn list(&self, mods: &[Value]) {
        let folders = json!({ "wh3": { "gamePath": self.root.join("game"), "dataFolder": self.root.join("game").join("data"),
            "contentFolder": self.content } });
        self.state.txn(|tx| {
            tx.inner.main_ready = true;
            tx.set("currentGame", "wh3".into());
            tx.set(
                "gamesToGameFolderPaths",
                Json::parse(&folders.to_string()).unwrap(),
            );
            tx.set(
                "allMods",
                Json::parse(&Value::Array(mods.to_vec()).to_string()).unwrap(),
            );
        });
    }

    fn calls(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.root.join("calls.log")).unwrap_or_default();
        log.lines().map(|line| line.trim().to_owned()).collect()
    }

    fn sent(&self, channel: &str) -> Vec<Value> {
        self.events
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(target, name, _)| target == "window:main" && name == channel)
            .map(|(_, _, payload)| serde_json::from_str(payload).unwrap())
            .collect()
    }

    async fn until(&self, what: &str, check: impl Fn(&Self) -> bool) {
        for _ in 0..1500 {
            if check(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "timed out waiting for {what}: {:?} {:?}",
            self.calls(),
            self.sent("handleLog")
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn unsubscribing_removes_only_the_numeric_content_folder_of_the_listed_mod() {
    let f = Fixture::new("unsubscribe-delete");
    let data = put(f.root.join("game").join("data").join("d.pack"));
    let pack = put(f.content.join("1234567").join("w.pack"));
    put(f.content.join("1234567").join("extra.txt"));
    let neighbour = put(f.content.join("123456").join("n.pack"));
    let manual = put(f.content.join("my_manual_copy").join("a.pack"));
    f.list(&[
        listed(&data, "", "data"),
        listed(&pack, "1234567", "workshop"),
        listed(&neighbour, "123456", "workshop"),
        listed(&manual, "my_manual_copy", "workshop"),
    ]);
    // A mod in data has no Workshop entry to resolve.
    f.state.unsubscribe_to_mod(String::new(), "d.pack".into());
    assert!(f.sent("addToast")[0]["messages"][0]
        .as_str()
        .unwrap()
        .starts_with("Unsubscribe refused for d.pack"));
    assert_eq!(f.calls(), Vec::<String>::new());

    f.state
        .unsubscribe_to_mod("1234567".into(), "w.pack".into());
    f.until("the folder removal", |f| {
        !f.content.join("1234567").exists()
    })
    .await;
    assert!(data.is_file() && neighbour.is_file() && manual.is_file());

    f.state
        .unsubscribe_to_mod("my_manual_copy".into(), "a.pack".into());
    f.until("the log line", |f| {
        f.sent("handleLog")
            .iter()
            .any(|line| line.as_str().unwrap().contains("not a numeric"))
    })
    .await;
    assert!(manual.is_file());
    assert!(
        f.calls()
            .iter()
            .any(|call| call.ends_with("unsubscribe my_manual_copy")),
        "{:?}",
        f.calls()
    );
}

#[tokio::test]
async fn force_resubscribe_resolves_ids_in_the_current_games_list_only() {
    let f = Fixture::new("resubscribe-delete");
    let other = put(f.root.join("rome-content").join("777").join("r.pack"));
    let pack = put(f.content.join("888").join("w.pack"));
    f.list(&[listed(&pack, "888", "workshop")]);
    f.state.force_resubscribe_mods(vec!["777".into()]);
    assert!(super::locked(&f.state.workshop.resubscribe).is_empty());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(other.is_file() && f.calls().is_empty());

    f.state.force_resubscribe_mods(vec!["888".into()]);
    assert_eq!(
        *super::locked(&f.state.workshop.resubscribe),
        [("888".to_owned(), "wh3".to_owned())]
    );
    f.until("the folder removal", |f| !f.content.join("888").exists())
        .await;
    assert!(other.is_file());
    assert!(f.calls()[0].ends_with("unsubscribe 888"), "{:?}", f.calls());
}

/// `steamDownloadWait`: one wait per game with that game's folder and app id, nothing without a content folder, and
/// quitting stops them all.
#[tokio::test]
async fn download_waits_are_kept_per_game_with_its_own_folder_and_app_id() {
    let f = Fixture::new("download-waits");
    let events = Arc::new(Recorder::default());
    let backend = crate::backend::Backend::new("test", events);
    f.state.workshop.remember_backend(&backend);
    f.list(&[]);
    let wh2 = f.root.join("wh2-content");
    std::fs::create_dir_all(&wh2).unwrap();
    let folders = |content: &str| {
        json!({ "wh3": { "contentFolder": content }, "wh2": { "contentFolder": wh2 } }).to_string()
    };
    let set = |content: &str| {
        let folders = Json::parse(&folders(content)).unwrap();
        f.state.txn(|tx| tx.set("gamesToGameFolderPaths", folders));
    };
    set("");
    f.state.wait_for_mod_downloads("wh3", vec!["505".into()]);
    assert!(super::locked(&f.state.workshop.waits).is_empty());
    set(&f.content.to_string_lossy());
    f.state.wait_for_mod_downloads("wh3", vec!["101".into()]);
    f.state.wait_for_mod_downloads("wh2", vec!["202".into()]);
    f.until("a request per game", |f| {
        let calls = f.calls();
        calls.iter().any(|call| call == "1142710 download 101")
            && calls.iter().any(|call| call == "594570 download 202")
    })
    .await;
    // The pack of the first game arrives: only its wait ends.
    put(f.content.join("101").join("one.pack"));
    f.until("the finished wait", |f| {
        super::locked(&f.state.workshop.waits)
            .keys()
            .eq(["wh2"].iter())
    })
    .await;
    f.state.stop_download_waits();
    assert!(super::locked(&f.state.workshop.waits).is_empty());
}
