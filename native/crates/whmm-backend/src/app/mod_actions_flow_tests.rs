//! The file actions on mods from the command down to the disk (`config/modFileActionsIpc` and the upload folder of
//! `updateMod`). Temporary folders only; no Steam worker is configured, so nothing is ever started.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use whmm_core::json::Json;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

use crate::app::state::test_support::{facts, temp_dir, Recorder};
use crate::app::state::AppState;
use crate::app::workshop_upload::WorkshopPublish;

struct Fixture {
    state: Arc<AppState>,
    recorder: Arc<Recorder>,
    root: PathBuf,
    game: PathBuf,
    data: PathBuf,
    content: PathBuf,
    custom: PathBuf,
}

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Writes a file, with a fixed past last-write time so that a copy which keeps it is told apart from one which does not.
fn put(path: PathBuf, content: &str) -> PathBuf {
    put_at(path, content, 0)
}

fn put_at(path: PathBuf, content: &str, seconds: u64) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(1_577_934_245_678 + seconds * 1000);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    path
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// A copy keeps its source's last-write time on Windows only: `std::fs::copy` on Linux, like Node's, does not.
fn assert_kept_time(copy: &Path, source: &Path) {
    if cfg!(windows) {
        assert_eq!(modified(copy), modified(source), "{}", copy.display());
    }
}

fn gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn set_read_only(path: &Path, value: bool) {
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(value);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn file_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    if made.is_err() {
        eprintln!("file symlinks need privilege: skipped");
    }
    made.is_ok()
}

fn folder_link(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// A listed mod: the entry of main's list that the actions pick by path.
fn listed(path: &Path) -> Value {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let size = std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    let changed = std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map_or(0, |time| {
            time.duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
        });
    json!({ "name": name, "path": s(path), "size": size, "lastChangedLocal": changed, "isDeleted": false, "imgPath": "" })
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let root = temp_dir(tag);
        let recorder = Arc::new(Recorder::default());
        let state = Arc::new(AppState::new(recorder.clone()));
        state.init_with(facts(&root), true, true).unwrap();
        state.send_api_exists().unwrap();
        let game = root.join("game");
        let (data, content, custom) =
            (game.join("data"), root.join("content"), root.join("custom"));
        for folder in [data.join("modding"), content.clone(), custom.clone()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let fixture = Self {
            state,
            recorder,
            root,
            game,
            data,
            content,
            custom,
        };
        fixture.folders(json!({}));
        fixture.state.txn(|tx| {
            tx.set("currentGame", "wh3".into());
            // An empty game folder is looked up again: never in the machine's own Steam library.
            let steam_apps = json!({ "wh3": s(&fixture.steam_apps()) }).to_string();
            tx.set("gamesToSteamAppsFolderPaths", Json::parse(&steam_apps).unwrap());
        });
        fixture.forget();
        fixture
    }

    fn steam_apps(&self) -> PathBuf {
        self.root.join("steamapps")
    }

    /// The folders of the game; `changed` replaces single keys.
    fn folders(&self, changed: Value) {
        let mut paths = json!({
            "gamePath": s(&self.game), "dataFolder": s(&self.data), "contentFolder": s(&self.content),
            "customModFolders": [{ "id": "c1", "path": s(&self.custom) }],
        });
        for (key, value) in changed.as_object().unwrap() {
            paths[key] = value.clone();
        }
        let paths = Json::parse(&json!({ "wh3": paths }).to_string()).unwrap();
        self.state.txn(|tx| {
            tx.set("gamesToGameFolderPaths", paths);
        });
    }

    fn list(&self, mods: &[Value]) {
        let mods = Json::parse(&Value::Array(mods.to_vec()).to_string()).unwrap();
        self.state.txn(|tx| {
            tx.set("allMods", mods);
        });
    }

    fn workshop(&self, id: &str, name: &str, content: &str) -> PathBuf {
        put(self.content.join(id).join(name), content)
    }

    fn custom_folder_paths(&self) -> Vec<String> {
        self.state.read(|inner| {
            inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get("wh3"))
                .and_then(|folders| folders.get("customModFolders"))
                .and_then(Json::as_arr)
                .map(|list| {
                    list.iter()
                        .map(|folder| {
                            folder
                                .get("path")
                                .and_then(Json::as_str)
                                .unwrap_or_default()
                                .to_owned()
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    fn sent(&self, channel: &str) -> Vec<Value> {
        self.recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.0 == "window:main" && event.1 == channel)
            .map(|event| serde_json::from_str(&event.2).unwrap())
            .collect()
    }

    fn logs(&self) -> Vec<String> {
        self.sent("handleLog")
            .iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect()
    }

    fn toasts(&self) -> Vec<(String, String)> {
        self.sent("addToast")
            .iter()
            .map(|toast| {
                (
                    toast["type"].as_str().unwrap().to_owned(),
                    toast["messages"][0].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn silent(&self) {
        assert_eq!((self.logs(), self.toasts()), (Vec::new(), Vec::new()));
    }

    fn forget(&self) {
        self.recorder.0.lock().unwrap().clear();
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn warning(message: &str) -> (String, String) {
    ("warning".to_owned(), message.to_owned())
}

#[tokio::test]
async fn copy_to_data_copies_the_requested_or_all_outside_packs_with_their_time() {
    let f = Fixture::new("copy-to-data");
    let workshop = f.workshop("1", "w.pack", "workshop");
    let custom = put_at(f.custom.join("c.pack"), "custom", 5);
    let in_data = put(f.data.join("d.pack"), "data");
    f.state.copy_to_data(Some(vec![s(&workshop)])).await;
    assert_eq!(names(&f.data), ["d.pack", "modding", "w.pack"]);
    assert_kept_time(&f.data.join("w.pack"), &workshop);
    assert!(f
        .logs()
        .iter()
        .any(|line| line.starts_with(&format!("COPYING {}", s(&workshop)))));
    put(f.data.join("w.pack"), "stale");
    f.state.copy_to_data(None).await;
    assert_eq!(
        (
            read(&f.data.join("w.pack")).as_str(),
            read(&f.data.join("c.pack")).as_str()
        ),
        ("workshop", "custom")
    );
    assert_kept_time(&f.data.join("c.pack"), &custom);
    assert_eq!(read(&in_data), "data");
    assert_eq!(f.toasts(), []);
    f.finish();
}

#[tokio::test]
async fn copy_to_data_keeps_going_after_a_failure_and_shows_one_toast() {
    let f = Fixture::new("copy-to-data-fail");
    f.workshop("1", "a.pack", "a");
    f.workshop("2", "b.pack", "b");
    // A folder of that name in data cannot be replaced.
    std::fs::create_dir_all(f.data.join("a.pack")).unwrap();
    f.state.copy_to_data(None).await;
    assert_eq!(read(&f.data.join("b.pack")), "b");
    assert_eq!(
        f.logs()
            .iter()
            .filter(|line| line.starts_with("Copy to Data failed: "))
            .count(),
        1
    );
    assert_eq!(f.toasts(), [warning("Copy to Data failed for 1 file(s).")]);

    f.forget();
    f.folders(json!({ "dataFolder": s(&f.root.join("nowhere").join("data")), "gamePath": s(&f.root.join("nowhere")) }));
    f.state.copy_to_data(None).await;
    // The listing itself fails on a missing data folder (Electron listed an empty one and failed per pack).
    assert_eq!(f.toasts(), [warning("Copy to Data failed for 1 file(s).")]);
    assert!(
        f.logs()[0].starts_with("Copy to Data failed: Cannot scan data folder"),
        "{:?}",
        f.logs()
    );
    assert!(!f.root.join("nowhere").exists());

    f.forget();
    f.folders(json!({ "gamePath": "" }));
    f.state.copy_to_data(None).await;
    f.silent();
    f.finish();
}

#[tokio::test]
async fn symbolic_links_in_data_never_replace_and_report_the_new_mods() {
    let f = Fixture::new("link-to-data");
    let pack = f.workshop("1", "a.pack", "a");
    let other = f.workshop("2", "b.pack", "b");
    if !file_link(&pack, &f.root.join("probe")) {
        return f.finish();
    }
    f.state
        .copy_to_data_as_symbolic_link(Some(vec![s(&pack)]))
        .await;
    let link = f.data.join("a.pack");
    assert_eq!(std::fs::read_link(&link).unwrap(), pack);
    assert!(gone(&f.data.join("b.pack")));
    assert!(f
        .logs()
        .iter()
        .any(|line| line.starts_with(&format!("CREATING SYMLINK of {}", s(&pack)))));
    assert!(
        f.logs()
            .iter()
            .any(|line| line.starts_with("MOD ADDED: ") && line.ends_with("a.pack")),
        "{:?}",
        f.logs()
    );

    f.forget();
    put(f.data.join("b.pack"), "mine");
    f.state.copy_to_data_as_symbolic_link(None).await;
    // The existing link and the existing file both stay.
    assert_eq!(
        (
            std::fs::read_link(&link).unwrap(),
            read(&f.data.join("b.pack"))
        ),
        (pack.clone(), "mine".to_owned())
    );
    assert_eq!(read(&other), "b");
    assert!(f
        .logs()
        .iter()
        .all(|line| !line.starts_with("CREATING") || line.contains("data")));

    f.forget();
    // Without a game folder the game is looked up in its Steam library, and the links go there.
    std::fs::remove_file(&link).unwrap();
    let found = put(
        f.steam_apps().join("workshop/content/1142710/3/c.pack"),
        "c",
    );
    let found_data = f.steam_apps().join("common/Total War WARHAMMER III/data");
    std::fs::create_dir_all(&found_data).unwrap();
    f.folders(json!({ "gamePath": "" }));
    f.state.copy_to_data_as_symbolic_link(None).await;
    assert!(gone(&link));
    assert_eq!(read(&found_data.join("c.pack")), "c");
    assert_eq!(names(&found_data), ["c.pack"]);
    assert_eq!(read(&found), "c");
    f.finish();
}

#[tokio::test]
async fn copy_mod_to_data_takes_only_a_listed_pack() {
    let f = Fixture::new("copy-mod");
    let pack = put(f.custom.join("m.pack"), "mine");
    let missing = f.custom.join("missing.pack");
    let destination = put(f.data.join("m.pack"), "old");
    put_at(destination.clone(), "old", 90);
    f.list(&[listed(&pack), listed(&missing)]);
    f.state.copy_mod_to_data(s(&pack)).await;
    assert_eq!(read(&destination), "mine");
    assert_kept_time(&destination, &pack);
    f.silent();

    f.state.copy_mod_to_data(s(&missing)).await;
    assert_eq!(f.logs().len(), 1);
    assert!(
        f.logs()[0].starts_with("Copy to Data failed: ENOENT"),
        "{:?}",
        f.logs()
    );
    assert_eq!(f.toasts(), [warning("Copy to Data failed for 1 file(s).")]);

    f.forget();
    let stranger = put(f.root.join("elsewhere").join("s.pack"), "stranger");
    f.state.copy_mod_to_data(s(&stranger)).await;
    let message = "Copy to Data refused for s.pack: the mod is not in the current mod list";
    assert_eq!(
        (f.logs(), f.toasts()),
        (vec![message.to_owned()], vec![warning(message)])
    );
    assert!(gone(&f.data.join("s.pack")));

    f.forget();
    f.folders(json!({ "dataFolder": "" }));
    f.state.copy_mod_to_data(s(&pack)).await;
    f.silent();
    f.finish();
}

#[tokio::test]
async fn copy_mod_to_data_reaches_a_long_path_and_keeps_a_read_only_destination() {
    let f = Fixture::new("copy-mod-hard");
    let pack = put(f.custom.join("ro.pack"), "new");
    f.list(&[listed(&pack)]);
    let deep = f
        .root
        .join("d".repeat(100))
        .join("e".repeat(100))
        .join("f".repeat(100));
    std::fs::create_dir_all(&deep).unwrap();
    f.folders(json!({ "dataFolder": s(&deep) }));
    f.state.copy_mod_to_data(s(&pack)).await;
    assert_eq!(
        (read(&deep.join("ro.pack")).as_str(), f.toasts()),
        ("new", Vec::new())
    );

    f.folders(json!({}));
    let destination = put(f.data.join("ro.pack"), "old");
    set_read_only(&destination, true);
    f.state.copy_mod_to_data(s(&pack)).await;
    set_read_only(&destination, false);
    assert_eq!(read(&destination), "old");
    assert!(
        f.logs()
            .iter()
            .any(|line| line.starts_with("Copy to Data failed: E")),
        "{:?}",
        f.logs()
    );
    assert_eq!(f.toasts(), [warning("Copy to Data failed for 1 file(s).")]);
    f.finish();
}

#[tokio::test]
async fn a_backup_and_a_fake_update_of_a_listed_pack_only() {
    let f = Fixture::new("backup");
    let pack = put(f.data.join("mod.pack"), "not a pack");
    f.list(&[listed(&pack)]);
    f.state
        .back_up_pack(s(&pack), "mod.pack".into(), false)
        .await;
    let backups = f.data.join("whmm_backups");
    let made = names(&backups);
    assert_eq!(made.len(), 1);
    // mod-dd-MM-yyyy-HH-mm.pack
    let stamp = made[0]
        .strip_prefix("mod-")
        .and_then(|name| name.strip_suffix(".pack"))
        .unwrap();
    assert_eq!(
        stamp.split('-').map(str::len).collect::<Vec<_>>(),
        [2, 2, 4, 2, 2]
    );
    assert_eq!(read(&backups.join(&made[0])), "not a pack");
    assert_kept_time(&backups.join(&made[0]), &pack);
    f.silent();

    // A fake update of an unreadable pack leaves the mod and only the backup, with no toast.
    std::fs::remove_dir_all(&backups).unwrap();
    f.state
        .back_up_pack(s(&pack), "mod.pack".into(), true)
        .await;
    assert_eq!(
        (read(&pack).as_str(), names(&backups).len()),
        ("not a pack", 1)
    );
    f.silent();

    // A listed pack that is gone: the log file only.
    std::fs::remove_dir_all(&backups).unwrap();
    std::fs::remove_file(&pack).unwrap();
    f.state
        .back_up_pack(s(&pack), "mod.pack".into(), false)
        .await;
    assert_eq!(names(&backups), Vec::<String>::new());
    f.silent();

    std::fs::remove_dir_all(&backups).unwrap();
    let stranger = put(f.root.join("s.pack"), "stranger");
    for (fake, operation) in [(false, "Make backup"), (true, "Fake update")] {
        f.forget();
        f.state
            .back_up_pack(s(&stranger), "s.pack".into(), fake)
            .await;
        let message =
            format!("{operation} refused for s.pack: the mod is not in the current mod list");
        assert_eq!(f.toasts(), [warning(&message)]);
    }
    assert_eq!(read(&stranger), "stranger");
    assert!(gone(&f.root.join("whmm_backups")));
    f.finish();
}

/// The pack of the TypeScript byte test of `fakeUpdatePack`, and the digest it recorded.
#[tokio::test]
async fn a_fake_update_writes_the_bytes_the_typescript_wrote_around_the_marker() {
    let f = Fixture::new("fake-bytes");
    let write = |path: &Path, byte_mask: i32, hashed: bool| {
        let entries: Vec<PackWriteEntry> = [
            ("z\\last.lua", b"z".to_vec(), false),
            ("a\\packed.bin", vec![1, 2, 3, 4], true),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, bytes, compressed))| {
            let mut entry = PackWriteEntry::buffer(name, bytes, compressed);
            entry.file_name_hash = hashed.then_some(100 + index as u32);
            entry
        })
        .collect();
        let metadata = PackWriteMetadata {
            game: PackGame::from_id("wh3").unwrap(),
            byte_mask,
            ref_file_count: 0,
            header_buffer: [255, 255, 255, 127],
            dependencies: vec!["dep.pack".into()],
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(&s(path), &entries, &metadata).unwrap();
    };
    let pack = f.data.join("gold.pack");
    write(&pack, 3, false);
    f.list(&[listed(&pack)]);
    f.state
        .back_up_pack(s(&pack), "gold.pack".into(), true)
        .await;
    let mut bytes = std::fs::read(&pack).unwrap();
    let marker = bytes
        .windows(100)
        .position(|window| {
            window
                .iter()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .unwrap();
    bytes[marker..marker + 100].fill(b'0');
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        (bytes.len(), digest.as_str()),
        (
            197,
            "397bb2610a96ab5d3d726215adf7789edc8e151ab3f1c4d01187e01c7351563e"
        )
    );
    // No temporary copy is left beside the backup.
    assert_eq!(names(&f.data.join("whmm_backups")).len(), 1);

    // Filename hashes: no hash can be made for the marker, so the pack stays as it is.
    std::fs::remove_dir_all(f.data.join("whmm_backups")).unwrap();
    let hashed = f.data.join("hashed.pack");
    write(&hashed, 3 | 0x40, true);
    let original = std::fs::read(&hashed).unwrap();
    f.list(&[listed(&hashed)]);
    f.state
        .back_up_pack(s(&hashed), "hashed.pack".into(), true)
        .await;
    assert_eq!(std::fs::read(&hashed).unwrap(), original);
    assert_eq!(names(&f.data.join("whmm_backups")).len(), 1);
    assert_eq!(f.toasts(), []);
    f.finish();
}

#[test]
fn custom_folder_statuses_are_true_for_folders_only() {
    let f = Fixture::new("statuses");
    let file = put(f.root.join("file"), "x");
    let paths = [
        s(&f.custom),
        s(&file),
        s(&f.root.join("gone")),
        "\0".to_owned(),
    ];
    let answer = AppState::custom_mod_folder_statuses(&paths).to_json_string();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    let found: Vec<bool> = paths
        .iter()
        .map(|path| answer[path] == Value::Bool(true))
        .collect();
    assert_eq!(found, [true, false, false, false], "{answer}");
    f.finish();
}

/// Two Workshop packs (the first with a thumbnail) and an empty destination.
fn new_folder(f: &Fixture) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let destination = f.root.join("new-folder");
    std::fs::create_dir_all(&destination).unwrap();
    let first = f.workshop("1", "first.pack", "first");
    let thumbnail = put(f.content.join("1").join("preview.PNG"), "png");
    let second = put_at(f.content.join("2").join("second.pack"), "second", 7);
    let mut with_image = listed(&first);
    with_image["imgPath"] = s(&thumbnail).into();
    f.list(&[with_image, listed(&second)]);
    (destination, first, second, thumbnail)
}

async fn copy_to_folder(
    f: &Fixture,
    destination: &Path,
    mods: &[&PathBuf],
    overwrite: bool,
) -> Value {
    let paths = mods.iter().map(|path| s(path)).collect();
    let answer = f
        .state
        .copy_mods_to_new_custom_folder(s(destination), paths, overwrite)
        .await;
    serde_json::from_str(&answer.to_json_string()).unwrap()
}

#[tokio::test]
async fn copying_to_a_new_custom_folder_adds_it_as_a_source_and_asks_before_replacing() {
    let f = Fixture::new("new-folder");
    let (destination, first, second, _) = new_folder(&f);
    let answer = copy_to_folder(&f, &destination, &[&first, &second], false).await;
    assert_eq!(
        (&answer["success"], &answer["copied"], &answer["failed"]),
        (
            &json!(true),
            &json!(["first.pack", "second.pack"]),
            &json!([])
        )
    );
    assert_eq!(
        names(&destination),
        ["first.pack", "first.png", "second.pack"]
    );
    assert_eq!(read(&destination.join("first.png")), "png");
    for (copy, source) in [("first.pack", &first), ("second.pack", &second)] {
        assert_kept_time(&destination.join(copy), source);
    }
    let added = answer["folderPaths"]["customModFolders"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        (added.len(), added[1]["path"].as_str().unwrap()),
        (2, s(&destination).as_str())
    );
    assert!(added[1]["id"].as_str().unwrap().starts_with("custom-"));
    assert_eq!(f.custom_folder_paths().len(), 2);
    assert_eq!(f.toasts(), []);

    // A name that is there needs `overwrite`; nothing is written before that.
    f.folders(json!({}));
    let other = f.root.join("other");
    let existing = put(other.join("first.pack"), "old first");
    let link = f.root.join("first-link.pack");
    std::fs::hard_link(&existing, &link).unwrap();
    f.list(&[listed(&first), listed(&second)]);
    let refused = copy_to_folder(&f, &other, &[&first, &second], false).await;
    assert_eq!(
        refused,
        json!({ "success": false, "requiresConfirmation": true, "conflicts": ["first.pack"] })
    );
    assert_eq!(
        (read(&existing).as_str(), gone(&other.join("second.pack"))),
        ("old first", true)
    );
    assert_eq!(f.custom_folder_paths().len(), 1);
    f.list(&[listed(&first), listed(&second)]);
    let done = copy_to_folder(&f, &other, &[&first, &second], true).await;
    assert_eq!(done["success"], json!(true));
    // The old file was replaced, not written into.
    assert_eq!(
        (read(&existing).as_str(), read(&link).as_str()),
        ("first", "old first")
    );
    f.finish();
}

#[tokio::test]
async fn copying_to_a_new_custom_folder_refuses_bad_folders_and_reports_each_failure() {
    let f = Fixture::new("new-folder-bad");
    let (destination, first, second, thumbnail) = new_folder(&f);
    let file = put(f.root.join("a-file.txt"), "x");
    let error = |message: String| json!({ "success": false, "error": message });
    assert_eq!(
        copy_to_folder(&f, &f.custom, &[], false).await,
        error("No mods selected.".into())
    );
    let nope = f.root.join("nope");
    assert_eq!(
        copy_to_folder(&f, &nope, &[&first], false).await,
        error(format!("Folder does not exist: {}", s(&nope)))
    );
    assert_eq!(
        copy_to_folder(&f, &file, &[&first], false).await,
        error(format!("Not a directory: {}", s(&file)))
    );
    for (chosen, source) in [
        (&f.data, &f.data),
        (&f.custom, &f.custom),
        (&f.content.join("1"), &f.content),
    ] {
        let answer = copy_to_folder(&f, chosen, &[&first], false).await;
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .starts_with("Folder overlaps another mod source: "),
            "{answer}"
        );
        assert!(
            answer["error"].as_str().unwrap().ends_with(&s(source)),
            "{answer}"
        );
    }

    // An unlisted pack is skipped before the conflicts are looked at.
    let stranger = put(f.root.join("elsewhere").join("stranger.pack"), "stranger");
    let existing = put(destination.join("stranger.pack"), "existing");
    let unlisted =
        json!([{ "path": s(&stranger), "error": "Mod is no longer in the current mod list." }]);
    let empty = f.root.join("unlisted");
    std::fs::create_dir_all(&empty).unwrap();
    let answer = copy_to_folder(&f, &empty, &[&stranger], true).await;
    assert_eq!(
        answer,
        json!({ "success": false, "error": "No mods could be copied.", "failed": unlisted })
    );
    assert_eq!(
        (names(&empty), f.custom_folder_paths().len()),
        (Vec::<String>::new(), 1)
    );

    // A thumbnail that cannot be copied is reported, the pack still counts.
    std::fs::create_dir_all(destination.join("first.png")).unwrap();
    std::fs::remove_file(&second).unwrap();
    let answer = copy_to_folder(&f, &destination, &[&stranger, &second, &first], false).await;
    assert_eq!(
        (&answer["success"], &answer["copied"]),
        (&json!(true), &json!(["first.pack"]))
    );
    let failed: Vec<&str> = answer["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(failed, [s(&stranger), s(&second), s(&thumbnail)]);
    assert!(
        answer["failed"][1]["error"]
            .as_str()
            .unwrap()
            .contains("ENOENT"),
        "{answer}"
    );
    assert_eq!(read(&existing), "existing");

    // Nothing copied at all: the folder is not added.
    let none = f.root.join("none");
    std::fs::create_dir_all(&none).unwrap();
    f.folders(json!({}));
    f.list(&[listed(&second)]);
    let answer = copy_to_folder(&f, &none, &[&second], false).await;
    assert_eq!(
        (&answer["success"], &answer["error"]),
        (&json!(false), &json!("No mods could be copied."))
    );
    assert_eq!(f.custom_folder_paths(), [s(&f.custom)]);
    f.finish();
}

async fn sync(f: &Fixture, id: &str, enabled: &[&str]) -> Value {
    let enabled = enabled.iter().map(|name| (*name).to_owned()).collect();
    let answer = f
        .state
        .sync_workshop_mods_to_custom_folder(id.to_owned(), enabled)
        .await;
    serde_json::from_str(&answer.to_json_string()).unwrap()
}

#[tokio::test]
async fn sync_replaces_older_custom_copies_and_adds_enabled_ones() {
    let f = Fixture::new("sync");
    let newer = put_at(
        f.content.join("1").join("update.pack"),
        "workshop new",
        40_000_000,
    );
    put(f.content.join("1").join("update.png"), "thumb");
    let added = put_at(
        f.content.join("2").join("add.pack"),
        "workshop add",
        50_000_000,
    );
    f.workshop("3", "skip.pack", "not enabled");
    let gone_pack = f.workshop("4", "gone.pack", "gone");
    let custom = put(f.custom.join("update.pack"), "old custom");
    let link = f.root.join("custom-link.pack");
    std::fs::hard_link(&custom, &link).unwrap();
    std::fs::create_dir_all(f.custom.join("gone.pack")).unwrap();
    let answer = sync(&f, "c1", &["add.pack", "gone.pack"]).await;
    assert_eq!(
        (&answer["success"], &answer["updated"], &answer["added"]),
        (&json!(true), &json!(["update.pack"]), &json!(["add.pack"]))
    );
    let failed = answer["failed"].as_array().unwrap();
    assert_eq!(
        (failed.len(), failed[0]["path"].as_str().unwrap()),
        (1, s(&gone_pack).as_str())
    );
    assert!(
        failed[0]["error"].as_str().unwrap().contains("copyfile"),
        "{answer}"
    );
    assert_eq!(
        (read(&custom).as_str(), read(&link).as_str()),
        ("workshop new", "old custom")
    );
    assert_kept_time(&custom, &newer);
    assert_eq!(read(&f.custom.join("add.pack")), "workshop add");
    assert_kept_time(&f.custom.join("add.pack"), &added);
    assert_eq!(read(&f.custom.join("update.png")), "thumb");
    assert!(gone(&f.custom.join("skip.pack")));
    assert_eq!(f.toasts(), []);

    let error = |message: &str| json!({ "success": false, "error": message });
    assert_eq!(
        sync(&f, "nope", &[]).await,
        error("Custom mod folder not found.")
    );
    let file = put(f.root.join("a-file"), "x");
    f.folders(json!({ "customModFolders": [{ "id": "c1", "path": s(&file) }, { "id": "c2", "path": s(&f.root.join("gone")) }] }));
    assert_eq!(
        sync(&f, "c1", &[]).await,
        error("Custom mod folder is not a directory.")
    );
    assert_eq!(
        sync(&f, "c2", &[]).await,
        error("Custom mod folder does not exist.")
    );
    f.finish();
}

#[tokio::test]
async fn clean_data_removes_only_doubled_data_packs_and_the_overwrites_folder() {
    let f = Fixture::new("clean-data");
    let in_data = put(f.data.join("dup.pack"), "data copy");
    set_read_only(&in_data, true);
    let workshop = f.workshop("5", "dup.pack", "workshop copy");
    let own = put(f.data.join("own.pack"), "only in data");
    let modding = put(f.data.join("modding").join("mine.pack"), "modding copy");
    let source = put(f.custom.join("mine.pack"), "custom copy");
    let overwrites = f.game.join("whmm_overwrites");
    put(overwrites.join("o.pack"), "x");
    f.state.clean_data().await;
    assert!(gone(&in_data) && gone(&overwrites));
    for (path, content) in [
        (&workshop, "workshop copy"),
        (&own, "only in data"),
        (&modding, "modding copy"),
        (&source, "custom copy"),
    ] {
        assert_eq!(read(path), content);
    }
    let logs = f.logs();
    assert!(
        logs.contains(&"is in data own.pack".to_owned())
            && logs.contains(&"is in data dup.pack".to_owned())
    );
    let deleting: Vec<&String> = logs
        .iter()
        .filter(|line| line.starts_with("DELETING "))
        .collect();
    assert_eq!(deleting.len(), 1);
    assert!(deleting[0].ends_with("dup.pack"));
    assert_eq!(f.toasts(), []);
    f.finish();
}

#[tokio::test]
async fn clean_data_names_the_newer_packs_it_keeps_and_unlinks_an_overwrites_link() {
    let f = Fixture::new("clean-data-keep");
    let kept: Vec<PathBuf> = (0..7)
        .map(|index| {
            f.workshop(
                &format!("7{index}"),
                &format!("k{index}.pack"),
                "workshop copy",
            );
            put_at(f.data.join(format!("k{index}.pack")), "edited in data", 10)
        })
        .collect();
    f.workshop("80", "same.pack", "same");
    let same = put_at(f.data.join("same.pack"), "same", 10);
    let target = put(f.root.join("kept").join("k.pack"), "keep");
    let link = f.game.join("whmm_overwrites");
    folder_link(target.parent().unwrap(), &link);
    f.state.clean_data().await;
    for path in &kept {
        assert_eq!(read(path), "edited in data");
    }
    assert!(gone(&same));
    assert!(gone(&link), "the link goes");
    assert_eq!(read(&target), "keep", "its target stays");
    assert_eq!(
        f.logs()
            .iter()
            .filter(|line| line.starts_with("DELETING "))
            .count(),
        1
    );
    let toasts = f.toasts();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    let message = &toasts[0].1;
    assert!(
        message.starts_with(
            "Clean Data kept 7 pack(s) in data that are newer or could not be checked: k"
        ),
        "{message}"
    );
    assert!(
        message.ends_with(".pack and 2 more") && message.matches(".pack").count() == 5,
        "{message}"
    );
    f.finish();
}

#[tokio::test]
async fn a_copy_and_a_clean_at_once_lose_nothing() {
    let f = Fixture::new("copy-and-clean");
    let sources: Vec<PathBuf> = (0..8)
        .map(|index| {
            f.workshop(
                &(index + 1).to_string(),
                &format!("m{index}.pack"),
                &format!("m{index}"),
            )
        })
        .collect();
    tokio::join!(f.state.copy_to_data(None), f.state.clean_data());
    for (index, source) in sources.iter().enumerate() {
        assert_eq!(read(source), format!("m{index}"));
    }
    for name in names(&f.data).into_iter().filter(|name| name != "modding") {
        assert_eq!(format!("{}.pack", read(&f.data.join(&name))), name);
    }
    f.finish();
}

#[tokio::test]
async fn cleaning_links_in_data_removes_the_links_and_never_their_targets() {
    let f = Fixture::new("clean-links");
    let target = put(f.root.join("elsewhere").join("t.pack"), "keep");
    let second = put(f.root.join("elsewhere").join("u.pack"), "keep too");
    let link = f.data.join("t.pack");
    if !file_link(&target, &link) {
        return f.finish();
    }
    let modding_link = f.data.join("modding").join("u.pack");
    assert!(file_link(&second, &modding_link));
    let regular = put(f.data.join("real.pack"), "a real pack");
    f.state.clean_symbolic_links_in_data().await;
    assert!(gone(&link) && gone(&modding_link));
    assert_eq!(
        (read(&target), read(&second), read(&regular)),
        ("keep".into(), "keep too".into(), "a real pack".into())
    );
    let removed: Vec<String> = f
        .sent("removeMod")
        .iter()
        .map(|path| path.as_str().unwrap().to_owned())
        .collect();
    for path in [&link, &modding_link] {
        assert!(removed.contains(&s(path)), "{removed:?}");
        assert!(
            f.logs().contains(&format!("DELETING SYMLINK {}", s(path))),
            "{:?}",
            f.logs()
        );
    }
    assert_eq!(f.toasts(), []);
    f.finish();
}

#[tokio::test]
async fn delete_pack_removes_a_listed_data_pack_and_words_a_refusal() {
    let f = Fixture::new("delete-pack");
    let pack = put(f.data.join("gone.pack"), "x");
    set_read_only(&pack, true);
    let custom = put(f.custom.join("kept.pack"), "x");
    f.list(&[listed(&pack), listed(&custom)]);
    f.state.delete_pack(s(&pack)).await;
    f.state.delete_pack(s(&custom)).await;
    assert!(gone(&pack) && custom.is_file());
    let message = "Delete Mod refused for kept.pack: only packs directly in the data folder or its modding folder can be deleted";
    assert_eq!(
        (f.logs(), f.toasts()),
        (vec![message.to_owned()], vec![warning(message)])
    );
    f.finish();
}

// ---- `updateMod`: the upload folder ----------------------------------------------------------------------------------

/// Starts `updateMod` and waits until `done`. Without a Steam worker the upload folder stays where it was made.
async fn update(f: &Fixture, pack: &Path, thumbnail: &Path, done: impl Fn() -> bool) {
    f.state.publish_mod(WorkshopPublish {
        path: s(pack),
        name: "m.pack".into(),
        img_path: s(thumbnail),
        tags: vec!["mod".into()],
        workshop_id: Some("123".into()),
    });
    for _ in 0..500 {
        if done() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(done(), "{:?} {:?}", f.logs(), f.toasts());
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn update_mod_links_the_pack_and_its_own_thumbnail_into_an_emptied_upload_folder() {
    let f = Fixture::new("upload-folder");
    let pack = put(f.data.join("m.pack"), "pack");
    let image = put(f.data.join("m.png"), "png");
    let mut entry = listed(&pack);
    entry["imgPath"] = s(&image).into();
    f.list(&[entry]);
    let folder = f.data.join("whmm_uploads_123");
    put(folder.join("stale.pack"), "old upload");
    update(&f, &pack, &image, || folder.join("m.png").exists()).await;
    assert_eq!(names(&folder), ["m.pack", "m.png"]);
    // Hard links: a write through the source shows in the upload folder.
    std::fs::write(&pack, "changed").unwrap();
    std::fs::write(&image, "changed too").unwrap();
    assert_eq!(
        (read(&folder.join("m.pack")), read(&folder.join("m.png"))),
        ("changed".into(), "changed too".into())
    );

    // The image beside the pack is looked up again and wins over another one a scan registered.
    let scanned = put(f.content.join("9").join("other.png"), "scanned");
    f.state.txn(|tx| {
        tx.inner.mod_thumbnails.insert(s(&scanned));
    });
    std::fs::remove_dir_all(&folder).unwrap();
    update(&f, &pack, &scanned, || folder.join("m.png").exists()).await;
    assert_eq!(names(&folder), ["m.pack", "m.png"]);

    // Without an image of its own the scanned thumbnail is accepted although the listed mod keeps another one.
    assert!(image.is_file());
    std::fs::remove_file(&image).unwrap();
    update(&f, &pack, &scanned, || folder.join("other.png").exists()).await;
    assert_eq!(names(&folder), ["m.pack", "other.png"]);
    assert!(scanned.is_file());
    f.finish();
}

#[tokio::test]
async fn update_mod_stops_before_any_folder_for_a_bad_thumbnail() {
    let f = Fixture::new("upload-refused");
    let pack = put(f.data.join("m.pack"), "pack");
    let big = f.data.join("big.png");
    std::fs::write(&big, vec![0u8; 1024 * 1024 + 1]).unwrap();
    let missing = f.data.join("missing.png");
    let folder = f.data.join("whmm_uploads_123");
    for (image, message) in [
        (&missing, "loc:missingModThumbnail"),
        (&big, "loc:thumbnailTooBig"),
    ] {
        let mut entry = listed(&pack);
        entry["imgPath"] = s(image).into();
        f.list(&[entry]);
        f.forget();
        update(&f, &pack, image, || !f.toasts().is_empty()).await;
        assert_eq!(f.toasts(), [warning(message)]);
        assert!(gone(&folder));
    }

    // Another image than the listed mod's own is refused.
    let foreign = put(f.root.join("foreign.png"), "x");
    f.list(&[listed(&pack)]);
    f.forget();
    update(&f, &pack, &foreign, || !f.toasts().is_empty()).await;
    let message = "Upload folder refused for m.pack: the thumbnail is not the mod's own thumbnail";
    assert_eq!(
        (f.logs(), f.toasts()),
        (vec![message.to_owned()], vec![warning(message)])
    );
    assert!(gone(&folder));

    // A pack that cannot be linked: one log line and one toast.
    let image = put(f.data.join("m.png"), "png");
    let mut entry = listed(&pack);
    entry["imgPath"] = s(&image).into();
    f.list(&[entry]);
    std::fs::remove_file(&pack).unwrap();
    f.forget();
    update(&f, &pack, &image, || !f.toasts().is_empty()).await;
    assert_eq!(f.toasts(), [warning("Upload folder failed for 1 file(s).")]);
    assert!(f
        .logs()
        .iter()
        .any(|line| line.starts_with("Upload folder failed: ")));
    f.finish();
}

/// `isInScannedModFolder`: only a pack in a folder the scan lists may be uploaded.
#[tokio::test]
async fn update_mod_refuses_a_pack_outside_the_scanned_folders_and_a_bad_id() {
    let f = Fixture::new("upload-scope");
    let deep = put(f.custom.join("sub").join("deep").join("x.pack"), "x");
    let pack = put(f.data.join("m.pack"), "pack");
    f.list(&[listed(&deep), listed(&pack)]);
    for (path, id) in [
        (&deep, "12"),
        (&pack, "1\\..\\x"),
        (&f.root.join("elsewhere").join("m.pack"), "12"),
    ] {
        f.forget();
        f.state.publish_mod(WorkshopPublish {
            path: s(path),
            name: "m.pack".into(),
            img_path: String::new(),
            tags: Vec::new(),
            workshop_id: Some(id.into()),
        });
        for _ in 0..200 {
            if !f.toasts().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let message = "Upload folder refused for m.pack: the mod is not in the current mod list or the Workshop id is not numeric";
        assert_eq!(f.toasts(), [warning(message)], "{path:?}");
    }
    assert_eq!(names(&f.data), ["m.pack", "modding"]);
    assert_eq!(names(deep.parent().unwrap()), ["x.pack"]);
    f.finish();
}
