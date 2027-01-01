//! Race and flow tests of the mod folder watchers (real temp folders, real file system events).
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use whmm_core::json::Json;

use super::state::test_support::*;
use super::state::AppState;
use super::watchers::{Kind, SetEvent, Watched};

/// `until` returns as soon as its condition holds, so this only catches an event that never arrives. It is this long
/// because a new pack is listed only after the pack header cache is written with `fsync`, under one process-wide lock:
/// with the whole suite writing, one such write of a few hundred bytes has taken 19 s on a WSL2 disk.
const TIMEOUT: Duration = Duration::from_secs(120);

struct Fixture {
    state: Arc<AppState>,
    recorder: Arc<Recorder>,
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = temp_dir(tag);
        let recorder = Arc::new(Recorder::default());
        let state = Arc::new(AppState::new(recorder.clone()));
        state.init_with(facts(&dir), true, true).unwrap();
        state.send_api_exists().unwrap();
        state.watchers.enable_with_stability(100);
        state.txn(|tx| {
            let mut all = tx
                .get("gamesToGameFolderPaths")
                .and_then(Json::as_obj)
                .cloned()
                .unwrap();
            for game in ["wh3", "wh2"] {
                let root = dir.join(game);
                std::fs::create_dir_all(root.join("data")).unwrap();
                std::fs::create_dir_all(root.join("content")).unwrap();
                let mut paths = all.get(game).and_then(Json::as_obj).cloned().unwrap();
                paths.insert("gamePath", root.to_string_lossy().as_ref().into());
                paths.insert(
                    "dataFolder",
                    root.join("data").to_string_lossy().as_ref().into(),
                );
                paths.insert(
                    "contentFolder",
                    root.join("content").to_string_lossy().as_ref().into(),
                );
                all.insert(game, Json::Obj(paths));
            }
            tx.set("gamesToGameFolderPaths", Json::Obj(all));
        });
        Self {
            state,
            recorder,
            dir,
        }
    }

    fn data(&self, game: &str) -> PathBuf {
        self.dir.join(game).join("data")
    }

    fn content(&self, game: &str) -> PathBuf {
        self.dir.join(game).join("content")
    }

    /// Scans the current game, which installs its watchers once the (hook-less) tail is done.
    async fn scan(&self) {
        self.state.scan_mods(None).await;
    }

    fn sent(&self, channel: &str) -> Vec<String> {
        self.recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.1 == channel && event.0.starts_with("window:"))
            .map(|event| event.2.clone())
            .collect()
    }

    fn listed(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .state
            .read(|inner| {
                inner
                    .fields
                    .get("allMods")
                    .and_then(Json::as_arr)
                    .cloned()
                    .unwrap_or_default()
            })
            .iter()
            .map(|mod_| {
                mod_.get("name")
                    .and_then(Json::as_str)
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        names.sort();
        names
    }

    async fn until(&self, what: &str, condition: impl Fn(&Fixture) -> bool) {
        let started = std::time::Instant::now();
        while started.elapsed() < TIMEOUT {
            if condition(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "timed out waiting for {what}; listed {:?}, addMod {:?}, removeMod {:?}",
            self.listed(),
            self.sent("addMod").len(),
            self.sent("removeMod")
        );
    }

    /// Waits a while and then checks that `condition` still holds (nothing unexpected arrived).
    async fn stays(&self, what: &str, condition: impl Fn(&Fixture) -> bool) {
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(condition(self), "{what}");
        }
    }

    async fn finish(self) {
        self.state.close_watchers().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn symlink(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_file(target, link);
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    result.is_ok()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn adding_changing_and_removing_a_pack_update_the_list_once_each() {
    let f = Fixture::new("watch-cycle");
    write(&f.data("wh3").join("a.pack"), b"a");
    f.scan().await;
    assert_eq!(f.listed(), ["a.pack"]);
    // The watchers are ready once the scan returned: the first scan found a.pack, no event for it.
    f.stays("an existing pack is not an event", |f| {
        f.sent("addMod").is_empty()
    })
    .await;

    write(&f.data("wh3").join("b.pack"), b"bb");
    f.until("the add", |f| {
        f.listed() == ["a.pack", "b.pack"] && f.sent("addMod").len() == 1
    })
    .await;
    f.stays("one add", |f| {
        f.sent("addMod").len() == 1 && f.sent("removeMod").is_empty()
    })
    .await;
    assert_eq!(f.sent("addToast").len(), 1);

    // A change lists the pack again: one removal and one addition.
    write(&f.data("wh3").join("b.pack"), b"bbbbbb");
    f.until("the change", |f| {
        f.sent("addMod").len() == 2 && f.sent("removeMod").len() == 1
    })
    .await;
    f.stays("one change", |f| {
        f.sent("addMod").len() == 2 && f.sent("removeMod").len() == 1
    })
    .await;
    assert_eq!(f.listed(), ["a.pack", "b.pack"]);

    std::fs::remove_file(f.data("wh3").join("b.pack")).unwrap();
    f.until("the removal", |f| {
        f.listed() == ["a.pack"] && f.sent("removeMod").len() == 2
    })
    .await;
    f.stays("one removal", |f| {
        f.sent("removeMod").len() == 2 && f.sent("addMod").len() == 2
    })
    .await;
    f.finish().await;
}

#[tokio::test]
async fn tauri_watcher_marks_external_pack_changes_stale_but_consumes_the_matching_app_write() {
    let f = Fixture::new("watch-viewer-stale");
    let pack = f.data("wh3").join("a.pack");
    write(&pack, b"original");
    let alias_dir = f.data("wh3").join("alias-dir");
    std::fs::create_dir_all(&alias_dir).unwrap();
    let alias = alias_dir.join("..").join("a.pack");
    f.state
        .viewer
        .lock()
        .unwrap()
        .0
        .entry("viewer".into())
        .or_default()
        .snapshot
        .open_pack_paths
        .push(alias.to_string_lossy().into_owned());
    f.scan().await;
    f.state.close_watchers().await; // Drive the same handler directly below, without racing a native fs event.
                                    // The handler runs with no hook enabled.
    f.state.hooks.set_enabled(false);
    let scope = f.state.capture_scope();

    write(&pack, b"app-owned write");
    f.state
        .note_programmatic_pack_write(alias.to_string_lossy().as_ref());
    f.state
        .pack_changed_on_disk(pack.to_string_lossy().as_ref(), true, &scope)
        .await;
    assert!(
        f.sent("viewerPackChangedOnDisk").is_empty(),
        "the matching app write must not mark its tab stale"
    );

    write(&pack, b"later external write");
    f.state
        .pack_changed_on_disk(pack.to_string_lossy().as_ref(), true, &scope)
        .await;
    assert_eq!(
        f.sent("viewerPackChangedOnDisk"),
        [serde_json::json!(alias.to_string_lossy()).to_string()]
    );
    f.finish().await;
}

#[tokio::test]
async fn a_pack_in_the_downloads_folder_connects_to_steam_once_and_is_not_listed() {
    let fixture = Fixture::new("watch-downloads");
    // As Steam lays them out: `workshop/content/<app id>` and `workshop/downloads/<app id>`.
    let workshop = fixture.dir.join("workshop");
    let (content, downloads) = (workshop.join("content").join("1142710"), workshop.join("downloads").join("1142710"));
    std::fs::create_dir_all(&content).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    fixture.state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get("wh3").and_then(Json::as_obj).cloned().unwrap();
        paths.insert("contentFolder", content.to_string_lossy().as_ref().into());
        all.insert("wh3", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
    fixture.scan().await;
    fixture.until("the watchers", |f| f.state.watchers.take_for_test_peek().is_some()).await;
    let set = fixture.state.watchers.take_for_test_peek().unwrap();
    assert!(fixture.state.watchers.when_ready(&set).await);
    let worker = super::workshop::delete_tests::worker(&fixture.dir);
    fixture.state.steam_sidecar.set(worker).unwrap();
    let runs = |f: &Fixture| {
        let calls = std::fs::read_to_string(f.dir.join("calls.log")).unwrap_or_default();
        calls.lines().filter(|line| line.trim() == "1142710 justRun").count()
    };
    assert_eq!(runs(&fixture), 0);
    write(&downloads.join("505").join("new.txt"), b"x");
    write(&downloads.join("505").join("new.pack"), b"x");
    fixture.until("the Steam run", |f| runs(f) == 1).await;
    fixture.stays("one run, nothing listed", |f| runs(f) == 1 && f.listed().is_empty()).await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_workshop_pack_in_the_content_folder_is_listed_and_unlisted() {
    let f = Fixture::new("watch-content");
    f.scan().await;
    write(&f.content("wh3").join("77").join("w.pack"), b"w");
    f.until("the add", |f| f.listed() == ["w.pack"]).await;
    std::fs::remove_dir_all(f.content("wh3").join("77")).unwrap();
    f.until("the removal", |f| f.listed().is_empty()).await;
    f.stays("one removal", |f| f.sent("removeMod").len() == 1)
        .await;
    f.finish().await;
}

#[tokio::test]
async fn an_event_after_a_game_switch_is_ignored() {
    let f = Fixture::new("watch-switch");
    f.scan().await;
    // Control: the watchers deliver while the game is current.
    write(&f.data("wh3").join("early.pack"), b"x");
    f.until("the control add", |f| f.sent("addMod").len() == 1)
        .await;
    f.state.txn(|tx| tx.set("currentGame", "wh2".into()));
    write(&f.data("wh3").join("late.pack"), b"x");
    f.stays("the old game's add is ignored", |f| {
        f.sent("addMod").len() == 1 && f.listed() == ["early.pack"]
    })
    .await;
    f.finish().await;
}

#[tokio::test]
async fn a_delete_never_touches_the_new_games_data_folder() {
    let f = Fixture::new("watch-delete-new-game");
    let old_pack = f.content("wh3").join("77").join("w.pack");
    write(&old_pack, b"w");
    f.scan().await;
    assert_eq!(f.listed(), ["w.pack"]);
    // Control: a content delete is handled while the game is current.
    let control = f.content("wh3").join("88").join("c.pack");
    write(&control, b"c");
    f.until("the control add", |f| f.listed() == ["c.pack", "w.pack"])
        .await;
    std::fs::remove_file(&control).unwrap();
    f.until("the control delete", |f| f.sent("removeMod").len() == 1)
        .await;
    // The new game's data folder holds a link of the same name that points at the old game's pack (the games share
    // the folder here, the worst case: the unlink would find the link right where the old handler looks).
    let link = f.data("wh3").join("w.pack");
    if !symlink(&old_pack, &link) {
        eprintln!("skipped: cannot create symbolic links here");
        return f.finish().await;
    }
    let shared = f.data("wh3").to_string_lossy().into_owned();
    f.state.txn(|tx| {
        let mut all = tx
            .get("gamesToGameFolderPaths")
            .and_then(Json::as_obj)
            .cloned()
            .unwrap();
        let mut paths = all.get("wh2").and_then(Json::as_obj).cloned().unwrap();
        paths.insert("dataFolder", shared.as_str().into());
        all.insert("wh2", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
        tx.set("currentGame", "wh2".into());
    });
    std::fs::remove_file(&old_pack).unwrap();
    f.stays("the old game's delete is ignored", |f| {
        std::fs::symlink_metadata(f.data("wh3").join("w.pack")).is_ok()
            && f.sent("removeMod").len() == 1
    })
    .await;
    f.finish().await;
}

#[tokio::test]
async fn a_handler_that_started_before_a_switch_leaves_the_new_games_link_alone() {
    let f = Fixture::new("watch-delete-handler");
    let old_pack = f.content("wh3").join("77").join("w.pack");
    write(&old_pack, b"w");
    f.scan().await;
    let new_link = f.data("wh2").join("w.pack");
    if !symlink(&old_pack, &new_link) {
        eprintln!("skipped: cannot create symbolic links here");
        return f.finish().await;
    }
    let scope = f.state.capture_scope();
    f.state.txn(|tx| tx.set("currentGame", "wh2".into()));
    std::fs::remove_file(&old_pack).unwrap();
    // The handler of the old game runs after the switch: it publishes nothing and unlinks nothing.
    f.state
        .pack_deleted(&old_pack.to_string_lossy(), true, &scope)
        .await;
    assert!(std::fs::symlink_metadata(&new_link).is_ok());
    assert!(f.sent("removeMod").is_empty());
    f.finish().await;
}

// Windows only: the checked removals of `mod_files.rs` accept Windows paths only, so on Linux no link is removed.
#[cfg(windows)]
#[tokio::test]
async fn a_data_link_is_removed_only_when_it_points_at_the_deleted_pack() {
    let f = Fixture::new("watch-delete-link");
    let pack = f.content("wh3").join("77").join("w.pack");
    let other = f.content("wh3").join("88").join("w.pack");
    write(&pack, b"w");
    write(&other, b"o");
    f.scan().await;
    // A link of the same name to ANOTHER pack stays.
    let link = f.data("wh3").join("w.pack");
    if !symlink(&other, &link) {
        eprintln!("skipped: cannot create symbolic links here");
        return f.finish().await;
    }
    let scope = f.state.capture_scope();
    f.state
        .pack_deleted(&pack.to_string_lossy(), true, &scope)
        .await;
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "a link to another pack must stay"
    );
    // A link that points at the deleted pack goes.
    std::fs::remove_file(&link).unwrap();
    assert!(symlink(&pack, &link));
    f.state
        .pack_deleted(&pack.to_string_lossy(), true, &scope)
        .await;
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "the link to the deleted pack goes"
    );
    f.finish().await;
}

#[tokio::test]
async fn replacing_a_set_with_the_same_folders_loses_no_events() {
    let f = Fixture::new("watch-replace");
    write(&f.data("wh3").join("a.pack"), b"a");
    f.scan().await;
    let first = f.state.watchers.take_for_test_peek().unwrap();
    // A handler that started under the first set is still valid under the second: same game and folders.
    let scope = f.state.capture_scope();
    f.scan().await;
    let second = f.state.watchers.take_for_test_peek().unwrap();
    assert_ne!(first.id(), second.id());
    assert!(!f.state.watcher_is_live(&first) && f.state.watcher_is_live(&second));
    f.state
        .pack_found(
            &f.data("wh3").join("a.pack").to_string_lossy(),
            false,
            &scope,
        )
        .await;
    assert_eq!(
        f.sent("addMod").len(),
        1,
        "the handler of the old set still publishes"
    );
    // The new set sees new files once.
    write(&f.data("wh3").join("b.pack"), b"b");
    f.until("the new set's add", |f| {
        f.listed() == ["a.pack", "b.pack"] && f.sent("addMod").len() == 2
    })
    .await;
    f.stays("no second add", |f| f.sent("addMod").len() == 2)
        .await;
    f.finish().await;
}

#[tokio::test]
async fn the_rescan_after_the_watchers_are_ready_runs_once_and_deletes_nothing() {
    let f = Fixture::new("watch-rescan");
    write(&f.data("wh3").join("a.pack"), b"a");
    let content_pack = f.content("wh3").join("77").join("gone.pack");
    write(&content_pack, b"g");
    f.scan().await;
    let run = f.state.read(|inner| inner.scan_generation);
    let first: Vec<_> = f
        .state
        .read(|inner| {
            inner
                .fields
                .get("allMods")
                .and_then(Json::as_arr)
                .cloned()
                .unwrap_or_default()
        })
        .into_iter()
        .filter_map(|mod_| {
            if let Json::Obj(mod_) = mod_ {
                Some(mod_)
            } else {
                None
            }
        })
        .collect();
    // A link in data that points at a pack which vanishes while the app was not looking.
    let link = f.data("wh3").join("gone.pack");
    let linked = symlink(&content_pack, &link);
    // `late.pack` appeared after the first scan: the watchers ignore what existed when they started.
    write(&f.data("wh3").join("late.pack"), b"l");
    // `gone.pack` vanished after the first scan.
    std::fs::remove_dir_all(f.content("wh3").join("77")).unwrap();
    f.state.install_watchers(run, "wh3", Some(first)).await;
    let of = |channel: &str, name: &str| {
        f.sent(channel)
            .into_iter()
            .filter(|payload| payload.contains(name))
            .count()
    };
    f.until("the re-scan", |f| {
        f.listed().contains(&"late.pack".to_owned())
            && f.sent("removeMod").iter().any(|path| path.contains("77"))
    })
    .await;
    f.stays("it runs once", |f| {
        let count = |channel: &str, name: &str| {
            f.sent(channel)
                .into_iter()
                .filter(|payload| payload.contains(name))
                .count()
        };
        count("addMod", "late.pack") == 1 && count("removeMod", "gone.pack") == 1
    })
    .await;
    assert_eq!(of("addMod", "late.pack"), 1);
    // Nothing on disk was deleted by it.
    assert!(f.data("wh3").join("a.pack").exists() && f.data("wh3").join("late.pack").exists());
    if linked {
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "the re-scan never deletes a link"
        );
    }
    f.finish().await;
}

#[tokio::test]
async fn a_newer_scan_cancels_the_installation_of_an_older_one() {
    let f = Fixture::new("watch-stale-run");
    f.scan().await;
    let run = f.state.read(|inner| inner.scan_generation);
    f.scan().await;
    let before = f.state.watchers.take_for_test_peek().unwrap().id();
    // The first run is not current any more: nothing is installed or replaced.
    f.state.install_watchers(run, "wh3", None).await;
    assert_eq!(f.state.watchers.take_for_test_peek().unwrap().id(), before);
    f.finish().await;
}

/// A copy publishes by rename (T9g): the watchers still see a new pack and a replaced one, and nothing of its
/// temporary file, in the data folder and in a custom mod folder.
#[tokio::test]
async fn a_copied_pack_is_noticed_when_new_and_when_replaced() {
    let f = Fixture::new("watch-copy");
    let custom = f.dir.join("custom");
    std::fs::create_dir_all(&custom).unwrap();
    let source = f.dir.join("source").join("a.pack");
    f.state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get("wh3").and_then(Json::as_obj).cloned().unwrap();
        let folders = serde_json::json!([{ "id": "c1", "path": custom.to_string_lossy() }]).to_string();
        paths.insert("customModFolders", Json::parse(&folders).unwrap());
        all.insert("wh3", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
    f.scan().await;
    for (number, (folder, name)) in [(f.data("wh3"), "in-data.pack"), (custom.clone(), "in-custom.pack")].into_iter().enumerate() {
        let target = folder.join(name);
        write(&source, b"first");
        crate::mod_file_actions::copy_file(&source, &target).unwrap();
        f.until("the new copy", |f| f.listed().contains(&name.to_owned()) && f.sent("addMod").len() == number * 2 + 1).await;
        write(&source, b"second, longer");
        crate::mod_file_actions::copy_file(&source, &target).unwrap();
        f.until("the replaced copy", |f| f.sent("addMod").len() == number * 2 + 2).await;
        f.stays("one add per copy", |f| f.sent("addMod").len() == number * 2 + 2).await;
        assert!(f.sent("addMod").last().unwrap().contains("14"), "the new size is listed: {:?}", f.sent("addMod").last());
    }
    assert_eq!(f.listed(), ["in-custom.pack", "in-data.pack"]);
    f.finish().await;
}

/// A vanilla pack that the game updates in the data folder is never listed as a mod; the same name elsewhere is.
#[tokio::test]
async fn a_vanilla_pack_name_is_ignored_in_the_data_folder_only() {
    let f = Fixture::new("watch-vanilla");
    f.scan().await;
    // Let the one rescan that follows the watchers getting ready go by: it lists by the game's own vanilla list.
    tokio::time::sleep(Duration::from_secs(2)).await;
    f.state.lock().all_vanilla_pack_names = vec!["vanilla.pack".to_owned()];
    write(&f.data("wh3").join("vanilla.pack"), b"game update");
    std::fs::create_dir_all(f.data("wh3").join("whmm_backups")).unwrap();
    write(&f.data("wh3").join("whmm_backups").join("old.pack"), b"backup");
    write(&f.data("wh3").join("mine.pack"), b"mod");
    f.until("the mod", |f| f.listed() == ["mine.pack"] && f.sent("addMod").len() == 1).await;
    f.stays("only the mod", |f| f.listed() == ["mine.pack"] && f.sent("addMod").len() == 1).await;
    f.finish().await;
}

impl Fixture {
    /// Scans and waits until the watchers see new files; an image written during their first walk is not an event.
    async fn scan_and_watch(&self) {
        self.scan().await;
        let set = self.state.watchers.take_for_test_peek().expect("a watcher set");
        assert!(self.state.watchers.when_ready(&set).await);
    }

    /// The `imgPath` of the listed pack.
    fn thumbnail(&self, pack: &Path) -> String {
        let all = self.state.read(|inner| inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default());
        let listed = all.iter().find(|mod_| mod_.get("path").and_then(Json::as_str) == Some(&*pack.to_string_lossy()));
        listed.and_then(|mod_| mod_.get("imgPath")).and_then(Json::as_str).expect("a listed pack").to_owned()
    }

    fn thumbnail_messages(&self) -> Vec<Vec<serde_json::Value>> {
        self.sent("setModThumbnails").iter().map(|message| serde_json::from_str(message).unwrap()).collect()
    }

    /// Waits for message number `count` and returns its `(path, imgPath, imgVersion)` entries, sorted.
    async fn thumbnails(&self, count: usize) -> Vec<(String, String, f64)> {
        self.until(&format!("thumbnail message {count}"), |f| f.sent("setModThumbnails").len() >= count).await;
        let mut entries: Vec<_> = self.thumbnail_messages()[count - 1]
            .iter()
            .map(|entry| {
                let text = |key: &str| entry[key].as_str().unwrap().to_owned();
                (text("path"), text("imgPath"), entry["imgVersion"].as_f64().unwrap())
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }
}

#[tokio::test]
async fn an_image_in_the_data_folder_updates_the_listed_packs_thumbnail() {
    let f = Fixture::new("watch-thumb");
    let pack = f.data("wh3").join("a.pack");
    let modding = f.data("wh3").join("modding").join("m.pack");
    let copy = f.content("wh3").join("123").join("a.pack");
    let workshop_image = f.content("wh3").join("123").join("thumb.png");
    write(&pack, b"a");
    write(&modding, b"m");
    write(&copy, b"a");
    write(&workshop_image, b"workshop");
    f.scan_and_watch().await;
    let shared = workshop_image.to_string_lossy().into_owned();
    assert_eq!(f.thumbnail(&pack), shared);

    let image = f.data("wh3").join("a.png");
    let text = image.to_string_lossy().into_owned();
    let pack_text = pack.to_string_lossy().into_owned();
    write(&image, b"one");
    let added = f.thumbnails(1).await;
    assert_eq!((added[0].0.as_str(), added[0].1.as_str(), added.len()), (pack_text.as_str(), text.as_str(), 1));
    assert!(added[0].2 > 0.0);
    assert_eq!(f.thumbnail(&pack), text);
    assert!(f.state.is_mod_thumbnail(&text));

    tokio::time::sleep(Duration::from_millis(50)).await;
    write(&image, b"two, longer");
    let overwritten = f.thumbnails(2).await;
    assert_eq!(overwritten[0].1, text);
    assert!(overwritten[0].2 > added[0].2);

    // Without its own image the data copy shows the Workshop one again.
    std::fs::remove_file(&image).unwrap();
    assert_eq!(f.thumbnails(3).await[0].1, shared);
    assert_eq!(f.thumbnail(&pack), shared);

    // A data/modding pack looks for its image in data; without one the thumbnail is cleared.
    let image = f.data("wh3").join("m.jpg");
    write(&image, b"m");
    assert_eq!(f.thumbnails(4).await[0].1, image.to_string_lossy());
    std::fs::remove_file(&image).unwrap();
    assert_eq!(f.thumbnails(5).await, [(modding.to_string_lossy().into_owned(), String::new(), 0.0)]);
    assert_eq!(f.thumbnail(&modding), "");

    // An image of no listed mod says nothing, and no image is ever a pack.
    write(&f.data("wh3").join("nobody.png"), b"x");
    f.stays("only the thumbnail messages", |f| {
        f.sent("setModThumbnails").len() == 5 && f.sent("addMod").is_empty() && f.sent("removeMod").is_empty()
    })
    .await;
    assert!(f.sent("addToast").is_empty());
    f.finish().await;
}

#[tokio::test]
async fn custom_folder_images_are_coalesced_and_upload_folders_are_ignored() {
    let f = Fixture::new("watch-thumb-custom");
    let custom = f.dir.join("custom");
    let (one, two) = (custom.join("one.pack"), custom.join("sub").join("two.pack"));
    write(&one, b"1");
    write(&two, b"2");
    f.state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get("wh3").and_then(Json::as_obj).cloned().unwrap();
        let folders = serde_json::json!([{ "id": "c1", "path": custom.to_string_lossy() }]).to_string();
        paths.insert("customModFolders", Json::parse(&folders).unwrap());
        all.insert("wh3", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
    f.scan_and_watch().await;

    write(&custom.join("whmm_uploads_5").join("one.png"), b"linked");
    f.stays("our upload folder is not watched for images", |f| f.sent("setModThumbnails").is_empty()).await;

    // Any image beside a custom pack counts; one of its own name wins.
    let own = custom.join("one.png");
    let other = custom.join("sub").join("Cover.JPG");
    write(&own, b"one");
    write(&other, b"cover");
    let entries = f.thumbnails(1).await;
    let pairs: Vec<_> = entries.iter().map(|(path, image, _)| (path.clone(), image.clone())).collect();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    assert_eq!(pairs, [(text(&one), text(&own)), (text(&two), text(&other))]);
    f.stays("one message for the burst", |f| {
        f.sent("setModThumbnails").len() == 1 && f.sent("addMod").is_empty() && f.sent("removeMod").is_empty()
    })
    .await;
    f.finish().await;
}

#[tokio::test]
async fn sustained_image_events_still_refresh_and_pack_events_are_handled_in_between() {
    let f = Fixture::new("watch-thumb-sustained");
    let pack = f.data("wh3").join("a.pack");
    let image = f.data("wh3").join("a.png");
    write(&pack, b"a");
    write(&image, b"one");
    f.scan_and_watch().await;
    let set = f.state.watchers.take_for_test_peek().expect("a watcher set");

    // A second consumer, fed by hand: the same image again and again, never pausing for the quiet delay.
    let (events, receiver) = tokio::sync::mpsc::unbounded_channel();
    let consumer = tokio::spawn(f.state.clone().consume_events(set, receiver));
    let send = |watched, kind, path: &Path| {
        let path = path.to_string_lossy().into_owned();
        let sent = events.send(SetEvent { watched, kind, path, is_directory: false });
        assert!(sent.is_ok(), "the consumer is running");
    };
    let started = std::time::Instant::now();
    let pack_copy = f.content("wh3").join("9").join("b.pack");
    let mut sent_pack = false;
    while f.sent("setModThumbnails").len() < 2 {
        assert!(started.elapsed() < TIMEOUT, "the batch is never refreshed");
        send(Watched::Data, Kind::Change, &image);
        if !sent_pack && !f.sent("setModThumbnails").is_empty() {
            write(&pack_copy, b"b");
            send(Watched::Content, Kind::Add, &pack_copy);
            sent_pack = true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f.until("the pack between the images is listed", |f| !f.sent("addMod").is_empty()).await;
    assert_eq!(f.thumbnails(1).await.len(), 1);
    drop(events);
    consumer.await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn a_thumbnail_goes_to_the_first_mod_listed_at_its_path() {
    let f = Fixture::new("watch-thumb-duplicate");
    let pack = f.data("wh3").join("a.pack");
    write(&pack, b"a");
    f.scan_and_watch().await;
    f.state.txn(|tx| {
        let mut all = tx.get("allMods").and_then(Json::as_arr).cloned().unwrap();
        all.push(all[0].clone());
        tx.set("allMods", Json::Arr(all));
    });

    let image = f.data("wh3").join("a.png");
    write(&image, b"one");
    // Both rows of the path report it; only the first row listed takes it.
    assert_eq!(f.thumbnails(1).await.len(), 2);
    let images: Vec<String> = f.state.read(|inner| {
        let all = inner.fields.get("allMods").and_then(Json::as_arr).unwrap();
        all.iter().map(|mod_| mod_.as_obj().unwrap().get("imgPath").and_then(Json::as_str).unwrap_or_default().to_owned()).collect()
    });
    assert_eq!(images, [image.to_string_lossy().into_owned(), String::new()]);
    f.finish().await;
}

/// An Epic game has no content folder; its `<game>\mods` folder is watched two levels down.
#[tokio::test]
async fn an_epic_game_is_watched_without_a_content_folder() {
    let f = Fixture::new("watch-epic");
    let mods = f.dir.join("wh2").join("mods");
    std::fs::create_dir_all(mods.join("one").join("two")).unwrap();
    f.state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get("wh2").and_then(Json::as_obj).cloned().unwrap();
        paths.insert("store", "epic".into());
        paths.insert("contentFolder", "".into());
        all.insert("wh2", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
        tx.set("currentGame", "wh2".into());
    });
    f.scan().await;
    assert!(f.listed().is_empty());

    write(&mods.join("one").join("two").join("deep.pack"), b"d");
    f.until("the add", |f| f.listed() == ["deep.pack"]).await;
    f.finish().await;
}
