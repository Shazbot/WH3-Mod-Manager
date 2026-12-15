//! Tests of the saves (listing, pack names, the saves watcher and its replacement).
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::saves::{pack_names_in, saves_folder_in_for_test};
use super::state::test_support::*;
use super::state::AppState;

const TIMEOUT: Duration = Duration::from_secs(15);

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
        let saves = dir.join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        state.saves.override_folder(&saves);
        Self { state, recorder, dir }
    }

    fn saves(&self) -> PathBuf {
        self.dir.join("saves")
    }

    /// The `savesPopulated` payloads so far, each as the sorted names it lists.
    fn populated(&self) -> Vec<Vec<String>> {
        self.sent("savesPopulated")
            .iter()
            .map(|json| {
                let mut names: Vec<String> =
                    serde_json::from_str::<Vec<serde_json::Value>>(json).unwrap().iter().map(|save| save["name"].as_str().unwrap().to_owned()).collect();
                names.sort();
                names
            })
            .collect()
    }

    fn sent(&self, channel: &str) -> Vec<String> {
        self.recorder.0.lock().unwrap().iter().filter(|event| event.1 == channel && event.0 == "window:main").map(|event| event.2.clone()).collect()
    }

    async fn until(&self, what: &str, condition: impl Fn(&Fixture) -> bool) {
        let started = std::time::Instant::now();
        while started.elapsed() < TIMEOUT {
            if condition(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for {what}; populated {:?}", self.populated());
    }

    async fn stays(&self, what: &str, condition: impl Fn(&Fixture) -> bool) {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(condition(self), "{what}");
        }
    }

    fn last(&self) -> Vec<String> {
        self.populated().last().cloned().unwrap_or_default()
    }
}

#[test]
fn pack_names_are_every_nul_led_name_ending_in_dot_pack() {
    assert_eq!(pack_names_in(b"\0first.pack\0second.pack\0"), ["first.pack", "second.pack"]);
    // Lazy: the first ".pack" ends a name; the rest of the run is no name.
    assert_eq!(pack_names_in(b"\0a.pack.pack\0b.pack"), ["a.pack", "b.pack"]);
    // A name needs a character before ".pack", and no NUL inside.
    assert!(pack_names_in(b"\0.pack").is_empty());
    assert!(pack_names_in(b"\0ab\0cd.pack\0").len() == 1);
    assert!(pack_names_in(b"no.pack at all").is_empty());
    assert!(pack_names_in(b"").is_empty());
    // A NUL that ended one failed attempt starts the next.
    assert_eq!(pack_names_in(b"\0junk\0good.pack"), ["good.pack"]);
    // The high bit is dropped (Node's "ascii"): 0xE1 reads as 'a'.
    assert_eq!(pack_names_in(&[0, 0xE1, b'.', b'p', b'a', b'c', b'k']), ["a.pack"]);
}

#[test]
fn the_saves_folder_follows_the_platform() {
    let windows = saves_folder_in_for_test("wh3", Path::new("C:/Users/x/AppData/Roaming"), None, None);
    assert_eq!(windows, Path::new("C:/Users/x/AppData/Roaming").join("The Creative Assembly").join("Warhammer3").join("save_games"));
    let library = Path::new("/mnt/games/steamapps");
    let tail = Path::new("compatdata").join("1142710").join("pfx").join("drive_c").join("users").join("steamuser").join("AppData").join("Roaming");
    let linux = saves_folder_in_for_test("wh3", Path::new("/unused"), Some(Path::new("/home/t")), Some(library.to_str().unwrap()));
    assert_eq!(linux, library.join(tail).join("The Creative Assembly").join("Warhammer3").join("save_games"));
    let fallback = saves_folder_in_for_test("wh2", Path::new("/unused"), Some(Path::new("/home/t")), None);
    assert_eq!(
        fallback,
        Path::new("/home/t").join(".local/share/Steam/steamapps/compatdata/594570/pfx/drive_c/users/steamuser/AppData/Roaming").join("The Creative Assembly").join("Warhammer2").join("save_games")
    );
}

#[tokio::test]
async fn request_saves_lists_every_entry_with_its_time() {
    let fixture = Fixture::new("saves-list");
    std::fs::write(fixture.saves().join("a.save"), b"x").unwrap();
    std::fs::write(fixture.saves().join("notes.txt"), b"x").unwrap();
    std::fs::create_dir_all(fixture.saves().join("folder")).unwrap();
    fixture.state.request_saves().await;
    assert_eq!(fixture.populated(), vec![vec!["a.save".to_owned(), "folder".to_owned(), "notes.txt".to_owned()]]);
    let payload: Vec<serde_json::Value> = serde_json::from_str(&fixture.sent("savesPopulated")[0]).unwrap();
    assert!(payload.iter().all(|save| save["lastChanged"].as_f64().unwrap() > 1.0e12));
    // A folder that cannot be read gives an empty list.
    fixture.state.saves.override_folder(&fixture.dir.join("missing"));
    fixture.state.request_saves().await;
    assert_eq!(fixture.last(), Vec::<String>::new());
}

#[tokio::test]
async fn packs_in_a_save_are_read_from_the_saves_folder_only() {
    let fixture = Fixture::new("saves-packs");
    std::fs::write(fixture.saves().join("one.save"), b"\0first.pack\0second.pack\0").unwrap();
    std::fs::write(fixture.dir.join("outside.save"), b"\0secret.pack\0").unwrap();
    assert_eq!(fixture.state.packs_in_save("one.save").await, ["first.pack", "second.pack"]);
    assert!(fixture.state.packs_in_save("missing.save").await.is_empty());
    assert!(fixture.state.packs_in_save("..\\outside.save").await.is_empty());
    assert!(fixture.state.packs_in_save("../outside.save").await.is_empty());
    fixture.state.send_packs_in_save("one.save").await;
    assert_eq!(fixture.sent("packsInSave"), vec![r#"["first.pack","second.pack"]"#.to_owned()]);
}

#[tokio::test]
async fn the_watcher_reports_added_changed_and_removed_saves_once_per_game() {
    let fixture = Fixture::new("saves-watch");
    fixture.state.saves.enable();
    std::fs::write(fixture.saves().join("old.save"), b"x").unwrap();
    fixture.state.start_saves("wh3").await;
    assert_eq!(fixture.populated(), vec![vec!["old.save".to_owned()]]);
    // Once per game.
    fixture.state.start_saves("wh3").await;
    assert_eq!(fixture.populated().len(), 1);

    std::fs::write(fixture.saves().join("new.save"), b"x").unwrap();
    fixture.until("the added save", |f| f.last() == ["new.save", "old.save"]).await;
    let count = fixture.populated().len();
    std::fs::write(fixture.saves().join("ignored.txt"), b"x").unwrap();
    fixture.stays("a file that is no save is ignored", |f| f.populated().len() == count).await;

    std::fs::write(fixture.saves().join("new.save"), b"changed content").unwrap();
    fixture.until("the changed save", |f| f.populated().len() > count).await;
    assert_eq!(fixture.last(), ["new.save", "old.save"]);

    std::fs::remove_file(fixture.saves().join("old.save")).unwrap();
    fixture.until("the removed save", |f| f.last() == ["new.save"]).await;
    assert_eq!(fixture.state.saves.current().len(), 1);
}

#[tokio::test]
async fn a_replaced_watcher_reports_nothing_and_a_new_game_sets_up_again() {
    let fixture = Fixture::new("saves-replace");
    fixture.state.saves.enable();
    let second = fixture.dir.join("saves2");
    std::fs::create_dir_all(&second).unwrap();
    fixture.state.start_saves("wh3").await;
    // The game switch clears the watched game; the next scan sets up the new game's folder.
    fixture.state.saves.forget_watched_game();
    fixture.state.saves.override_folder(&second);
    fixture.state.start_saves("wh2").await;
    let count = fixture.populated().len();
    std::fs::write(fixture.saves().join("late.save"), b"x").unwrap();
    fixture.stays("the old folder reports nothing", |f| f.populated().len() == count).await;
    std::fs::write(second.join("fresh.save"), b"x").unwrap();
    fixture.until("the new folder reports", |f| f.last() == ["fresh.save"]).await;
}

#[tokio::test]
async fn closing_the_watcher_stops_reports_and_racing_setups_leave_one() {
    let fixture = Fixture::new("saves-close");
    fixture.state.saves.enable();
    fixture.state.start_saves("wh3").await;
    let count = fixture.populated().len();
    fixture.state.close_watchers().await;
    std::fs::write(fixture.saves().join("after.save"), b"x").unwrap();
    fixture.stays("nothing after close", |f| f.populated().len() == count).await;
    // Two setups that race leave one watcher: a save is reported once, not once per watcher.
    tokio::join!(fixture.state.setup_saves_watcher("wh3"), fixture.state.setup_saves_watcher("wh3"));
    std::fs::write(fixture.saves().join("again.save"), b"x").unwrap();
    fixture.until("the save is reported", |f| f.populated().len() > count).await;
    let reported = fixture.populated().len();
    fixture.stays("reported once", |f| f.populated().len() == reported).await;
    // A close after a setup started leaves no watcher.
    fixture.state.close_watchers().await;
    std::fs::write(fixture.saves().join("last.save"), b"x").unwrap();
    fixture.stays("nothing after the second close", |f| f.populated().len() == reported).await;
}
