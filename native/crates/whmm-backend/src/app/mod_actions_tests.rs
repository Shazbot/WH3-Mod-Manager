use super::*;
use crate::app::state::test_support as testing;

fn sandbox(tag: &str) -> PathBuf {
    let dir = testing::temp_dir(tag);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A PFH5 pack with one stored entry, written by the launch's copy-pack layout.
fn write_pack(path: &Path) {
    let name = b"a\\x.txt\0";
    let mut bytes = b"PFH5".to_vec();
    for value in [3u32, 0, 0, 1, 4 + 1 + name.len() as u32, 0x7fff_ffff] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&5i32.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(b"hello");
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_failed_rename_keeps_the_mod_and_removes_the_new_copy_or_keeps_the_copy_if_the_mod_is_gone() {
    let dir = sandbox("fake-update-move");
    let pack = dir.join("mod.pack");
    write_pack(&pack);
    let original = std::fs::read(&pack).unwrap();
    let backups = dir.join("whmm_backups");

    let error = fake_update_files(&pack, "mod.pack", "stamp", |_, _| Err(std::io::Error::other("rename failed"))).unwrap_err();
    assert!(error.contains("rename failed"), "{error}");
    assert_eq!(std::fs::read(&pack).unwrap(), original);
    assert_eq!(std::fs::read(backups.join("mod-stamp.pack")).unwrap(), original);
    assert!(!backups.join("mod-NEW-stamp.pack").exists());

    let error = fake_update_files(&pack, "mod.pack", "stamp", |_, destination| {
        std::fs::remove_file(destination)?;
        Err(std::io::Error::other("rename failed"))
    })
    .unwrap_err();
    assert!(error.contains("mod is gone"), "{error}");
    assert!(backups.join("mod-NEW-stamp.pack").is_file());
    assert_eq!(std::fs::read(backups.join("mod-stamp.pack")).unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fake_update_adds_the_marker_and_refuses_an_unreadable_or_cut_short_pack() {
    let dir = sandbox("fake-update");
    let pack = dir.join("mod.pack");
    write_pack(&pack);
    fake_update_files(&pack, "mod.pack", "one", |from, to| std::fs::rename(from, to)).unwrap();
    let names: Vec<String> = read_index(&pack).unwrap().entries.into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["a\\x.txt", "whmm_update.txt"]);

    for (name, bytes) in [("cut.pack", {
        let whole = std::fs::read(&pack).unwrap();
        whole[..whole.len() - 8].to_vec()
    }), ("broken.pack", b"definitely not a pack file".to_vec())] {
        let broken = dir.join(name);
        std::fs::write(&broken, &bytes).unwrap();
        let error = fake_update_files(&broken, name, "two", |from, to| std::fs::rename(from, to)).unwrap_err();
        assert!(error.contains("Fake update failed"), "{error}");
        assert_eq!(std::fs::read(&broken).unwrap(), bytes);
        let left = std::fs::read_dir(dir.join("whmm_backups")).unwrap();
        assert!(!left.flatten().any(|entry| entry.file_name().to_string_lossy().contains("-NEW-")));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_copy_that_lost_data_or_files_does_not_verify() {
    let dir = sandbox("verify-copy");
    let pack = dir.join("copy.pack");
    write_pack(&pack);
    let expected = HashSet::from(["a\\x.txt".to_owned()]);
    verify_copy(&pack, &expected).unwrap();
    let mut more = expected.clone();
    more.insert(FAKE_UPDATE_ENTRY.to_owned());
    assert!(verify_copy(&pack, &more).unwrap_err().contains("expected 2 files, found 1"));
    let whole = std::fs::read(&pack).unwrap();
    std::fs::write(&pack, &whole[..whole.len() - 2]).unwrap();
    assert!(verify_copy(&pack, &expected).unwrap_err().contains("was not written completely"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_locked_destination_keeps_its_bytes_and_the_failure_has_the_node_code() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = sandbox("locked");
    let (source, destination) = (dir.join("s.pack"), dir.join("d.pack"));
    std::fs::write(&source, "new").unwrap();
    std::fs::write(&destination, "old").unwrap();
    // No sharing at all, as a game that holds the pack open.
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&destination).unwrap();
    let error = mod_file_actions::copy_file(&source, &destination).unwrap_err();
    assert!(error.starts_with("EBUSY: resource busy or locked, copyfile '"), "{error}");
    drop(held);
    assert_eq!(std::fs::read(&destination).unwrap(), b"old");
    std::fs::remove_dir_all(dir).unwrap();
}

fn mod_(name: &str, path: &str, kind: &str, source: &str, changed: Option<f64>) -> JsonObject {
    let mut entry = JsonObject::new();
    for (key, value) in [("name", name), ("path", path), ("sourceKind", kind), ("sourceId", source)] {
        entry.insert(key, value.into());
    }
    if let Some(changed) = changed {
        entry.insert("lastChangedLocal", Json::Num(changed));
    }
    entry
}

#[test]
fn sync_takes_the_newest_workshop_copy_and_only_older_custom_copies() {
    let mods = vec![
        mod_("a.pack", "w1", "workshop", "workshop", Some(1.0)),
        mod_("a.pack", "w2", "workshop", "workshop", Some(5.0)),
        mod_("a.pack", "old", "custom", "c1", Some(2.0)),
        mod_("a.pack", "newer", "custom", "c1", Some(9.0)),
        mod_("a.pack", "unknown", "custom", "c1", None),
        mod_("a.pack", "other-folder", "custom", "c2", Some(1.0)),
        mod_("b.pack", "w3", "workshop", "workshop", Some(1.0)),
        mod_("c.pack", "w4", "workshop", "workshop", Some(1.0)),
    ];
    let items: Vec<(String, Option<String>)> = sync_items(&mods, "c1", &["b.pack".to_owned()])
        .iter()
        .map(|item| (text(item.workshop.get("path")), item.custom.map(|custom| text(custom.get("path")))))
        .collect();
    assert_eq!(
        items,
        [("w2".to_owned(), Some("old".to_owned())), ("w2".to_owned(), Some("unknown".to_owned())), ("w3".to_owned(), None)]
    );
}

#[test]
fn names_split_and_ids_look_like_the_typescript_ones() {
    assert_eq!(split_name("my.mod.pack"), ("my.mod", ".pack"));
    assert_eq!(split_name(".pack"), (".pack", ""));
    let id = random_uuid();
    let parts: Vec<usize> = id.split('-').map(str::len).collect();
    assert_eq!((parts, &id[14..15]), (vec![8, 4, 4, 4, 12], "4"));
    assert_ne!(id, random_uuid());
    assert_eq!(random_hex(100).len(), 100);
}

#[tokio::test]
async fn a_destination_that_is_not_absolute_is_refused_before_anything_is_listed() {
    let (state, _) = testing::state();
    let answer = Arc::new(state)
        .copy_mods_to_new_custom_folder(".".to_owned(), vec!["x.pack".to_owned()], true)
        .await;
    assert_eq!(text(answer.get("error")), "Folder does not exist: .");
}
