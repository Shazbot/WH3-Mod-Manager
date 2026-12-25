//! Staged edits and Save/Save As on real files (`packStagingParity`, `packDeleteRenameSave`, `saveAsPlan`,
//! `textPackStaging`). Temporary folders only.
use serde_json::{json, Value};

use super::tests::{
    backend, call, loc_file, sample_entries, schema_file, temp_dir, things, write_pack,
};
use crate::Backend;

const TABLE: &str = "db\\things_tables\\data__";
const LOC: &str = "text\\db\\mod.loc";
const SCRIPT: &str = "script\\a.lua";

async fn read(b: &Backend, path: &str, name: &str) -> Option<String> {
    let args = json!({"path": path, "game": "wh3", "fileName": name, "wantBytes": true});
    let reply = call(b, "pack_read_file", args).await.unwrap();
    (reply["found"] == true).then(|| reply["bytesBase64"].as_str().unwrap().to_owned())
}

fn base64(bytes: &[u8]) -> String {
    super::base64(bytes)
}

async fn view(b: &Backend, path: &str, schema: &str, name: &str) -> Value {
    let args = json!({"path": path, "game": "wh3", "schemaPath": schema, "getLocs": true, "selector": {"kind": "files", "fileNames": [name]}});
    let mut file = call(b, "pack_view", args).await.unwrap()["packedFiles"][name].clone();
    file["name"] = name.into();
    file.as_object_mut().unwrap().remove("readOnly");
    file
}

fn edit(mut file: Value, kind: &str) -> Value {
    file["kind"] = kind.into();
    file
}

fn set_cell(file: &mut Value, index: usize, value: Value) {
    let cell = &mut file["schemaFields"][index];
    cell["fields"][0]["val"] = value.clone();
    cell["resolvedKeyValue"] = value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
        .into();
}

async fn stage(
    b: &Backend,
    path: &str,
    schema: &str,
    operations: Value,
) -> Result<Value, crate::CommandError> {
    call(
        b,
        "pack_stage",
        json!({"path": path, "game": "wh3", "schemaPath": schema, "operations": operations}),
    )
    .await
}

async fn staging(b: &Backend, path: &str) -> Value {
    call(b, "pack_staging", json!({"path": path}))
        .await
        .unwrap()
}

async fn save(
    b: &Backend,
    path: &str,
    destination: Option<&str>,
    overwrite: bool,
) -> Result<Value, crate::CommandError> {
    let mut args = json!({"path": path, "game": "wh3", "overwrite": overwrite});
    if let Some(destination) = destination {
        args["destination"] = destination.into();
    }
    call(b, "pack_save", args).await
}

fn nothing() -> Value {
    json!({"upserts": [], "deleted": []})
}

#[tokio::test]
async fn saving_table_edits_keeps_the_untouched_cells_and_entries() {
    let dir = temp_dir("save-edits");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let b = backend();
    let second = read(&b, &path, "db\\things_tables\\data__2").await;
    let mut table = view(&b, &path, &schema, TABLE).await;
    set_cell(&mut table, 5, json!(7));
    let mut loc = view(&b, &path, &schema, LOC).await;
    set_cell(&mut loc, 1, json!("edited"));
    let added = base64(&[42, 0, 127, 255]);
    let staged = stage(
        &b,
        &path,
        &schema,
        json!([
            edit(table, "upsertDb"),
            edit(loc, "upsertLoc"),
            {"kind": "upsertBytes", "name": "data\\added.bin", "bytesBase64": added},
            {"kind": "delete", "name": "SCRIPT/A.lua"},
        ]),
    )
    .await
    .unwrap();
    let names: Vec<&str> = staged["upserts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [TABLE, LOC, "data\\added.bin"]);
    let expected = things(
        &[
            ("a", 1, 1.5, Some("x")),
            ("b", 7, 0.25, None),
            ("c", 3, 2.0, Some("")),
        ],
        0,
    );
    assert_eq!(read(&b, &path, TABLE).await.unwrap(), base64(&expected));
    assert_eq!(read(&b, &path, SCRIPT).await, None);

    // Saving onto the source under its own name needs the overwrite to be agreed to.
    assert_eq!(
        save(&b, &path, Some(&path), false).await.unwrap_err().code,
        "PACK_TARGET_EXISTS"
    );
    assert_eq!(staging(&b, &path).await, staged);
    let saved = save(&b, &path, None, false).await.unwrap();
    assert_eq!(
        (&saved["savedPath"], &saved["replacedOriginal"]),
        (&json!(path), &json!(true))
    );
    assert_eq!(staging(&b, &path).await, nothing());

    let fresh = backend();
    assert_eq!(read(&fresh, &path, TABLE).await.unwrap(), base64(&expected));
    assert_eq!(
        read(&fresh, &path, LOC).await.unwrap(),
        base64(&loc_file(&[("k1", "edited"), ("k2", "two \u{1f600}")]))
    );
    assert_eq!(
        read(&fresh, &path, "db\\things_tables\\data__2").await,
        second
    );
    assert_eq!(read(&fresh, &path, "data\\added.bin").await.unwrap(), added);
    assert_eq!(read(&fresh, &path, SCRIPT).await, None);

    // Removing a row: the other rows keep their cells.
    let mut table = view(&fresh, &path, &schema, TABLE).await;
    table["schemaFields"].as_array_mut().unwrap().drain(0..4);
    stage(&fresh, &path, &schema, json!([edit(table, "upsertDb")]))
        .await
        .unwrap();
    let remaining = things(&[("b", 7, 0.25, None), ("c", 3, 2.0, Some(""))], 0);
    assert_eq!(
        read(&fresh, &path, TABLE).await.unwrap(),
        base64(&remaining)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_batch_with_an_incomplete_table_stages_nothing() {
    let dir = temp_dir("save-partial");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(1));
    let original = std::fs::read(&path).unwrap();
    let b = backend();
    let table = view(&b, &path, &schema, TABLE).await;
    let operations = json!([{"kind": "delete", "name": SCRIPT}, edit(table, "upsertDb")]);
    assert!(stage(&b, &path, &schema, operations).await.is_err());
    assert_eq!(staging(&b, &path).await, nothing());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_reverted_text_is_no_edit_and_save_as_then_copies_the_pack() {
    let dir = temp_dir("save-copy");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let original = std::fs::read(&path).unwrap();
    let b = backend();
    let text = |text: &str| json!([{"kind": "upsertText", "name": "SCRIPT/A.lua", "text": text}]);
    stage(&b, &path, &schema, text("new text")).await.unwrap();
    assert_eq!(read(&b, &path, SCRIPT).await.unwrap(), base64(b"new text"));
    assert_eq!(
        stage(&b, &path, &schema, text("print(1)")).await.unwrap(),
        nothing()
    );

    let copy = dir.join("copied.pack").to_string_lossy().into_owned();
    assert_eq!(
        save(&b, &path, Some(&copy), false).await.unwrap()["replacedOriginal"],
        false
    );
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    // Over an existing pack once agreed to; over itself nothing is written.
    std::fs::write(&copy, b"something else").unwrap();
    assert_eq!(
        save(&b, &path, Some(&copy), false).await.unwrap_err().code,
        "PACK_TARGET_EXISTS"
    );
    save(&b, &path, Some(&copy), true).await.unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    save(&b, &path, Some(&path), true).await.unwrap();
    assert_eq!(
        (
            std::fs::read(&path).unwrap(),
            std::fs::metadata(&path).unwrap().modified().unwrap()
        ),
        (original, before)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn deleting_every_entry_still_writes_a_readable_pack() {
    let dir = temp_dir("save-delete-all");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let b = backend();
    let operations: Vec<Value> = sample_entries(0)
        .iter()
        .map(|entry| json!({"kind": "delete", "name": entry.name}))
        .collect();
    stage(&b, &path, &schema, operations.into()).await.unwrap();
    save(&b, &path, None, false).await.unwrap();
    assert_eq!(
        call(
            &backend(),
            "pack_files_list",
            json!({"path": path, "game": "wh3"})
        )
        .await
        .unwrap(),
        json!([])
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_failed_or_declined_save_keeps_the_staged_edits() {
    let dir = temp_dir("save-failed");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let original = std::fs::read(&path).unwrap();
    let b = backend();
    let memory = "memory://staging-test";
    let added = base64(b"from memory");
    // A memory pack with nothing in it has nothing to write or copy.
    let created = dir.join("created.pack").to_string_lossy().into_owned();
    assert!(save(&b, memory, Some(&created), false).await.is_err());
    assert!(!std::path::Path::new(&created).exists());
    let staged = stage(
        &b,
        memory,
        &schema,
        json!([{"kind": "upsertBytes", "name": "data\\added.bin", "bytesBase64": added}]),
    )
    .await
    .unwrap();
    assert_eq!(
        save(&b, memory, Some(&path), false).await.unwrap_err().code,
        "PACK_TARGET_EXISTS"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let missing = dir
        .join("missing")
        .join("out.pack")
        .to_string_lossy()
        .into_owned();
    assert!(save(&b, memory, Some(&missing), false).await.is_err());
    assert!(save(&b, memory, None, false).await.is_err());
    assert_eq!(staging(&b, memory).await, staged);
    let saved = save(&b, memory, Some(&created), false).await.unwrap();
    assert_eq!(
        (&saved["savedPath"], &saved["replacedOriginal"]),
        (&json!(created), &json!(false))
    );
    assert_eq!(read(&b, &created, "data\\added.bin").await.unwrap(), added);
    assert_eq!(staging(&b, memory).await, nothing());

    // A source that changed under the staged edits is refused until they are discarded.
    let staged = stage(
        &b,
        &path,
        &schema,
        json!([{"kind": "upsertText", "name": SCRIPT, "text": "pending"}]),
    )
    .await
    .unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    assert_eq!(
        save(&b, &path, None, false).await.unwrap_err().code,
        "PACK_SOURCE_CHANGED"
    );
    assert_eq!(
        (std::fs::read(&path).unwrap(), staging(&b, &path).await),
        (original, staged)
    );
    call(&b, "pack_discard", json!({"path": path}))
        .await
        .unwrap();
    assert_eq!(staging(&b, &path).await, nothing());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn only_one_of_two_save_as_to_one_new_name_publishes() {
    let dir = temp_dir("save-race");
    let schema = schema_file(&dir);
    let b = backend();
    let packs = [
        ("memory://left", base64(b"left")),
        ("memory://right", base64(b"right")),
    ];
    for (pack, bytes) in &packs {
        stage(
            &b,
            pack,
            &schema,
            json!([{"kind": "upsertBytes", "name": "data\\added.bin", "bytesBase64": bytes}]),
        )
        .await
        .unwrap();
    }
    let destination = dir.join("winner.pack").to_string_lossy().into_owned();
    let (left, right) = tokio::join!(
        save(&b, packs[0].0, Some(&destination), false),
        save(&b, packs[1].0, Some(&destination), false)
    );
    let won = usize::from(left.is_err());
    let lost = if won == 0 { right } else { left };
    assert_eq!(lost.unwrap_err().code, "PACK_TARGET_EXISTS");
    assert_eq!(
        read(&b, &destination, "data\\added.bin").await.unwrap(),
        packs[won].1
    );
    assert_eq!(
        staging(&b, packs[1 - won].0).await["upserts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// `packWritersIndexSize`: a rename rewrites the pack around a backup; hashed entries cannot be renamed.
#[tokio::test]
async fn a_bulk_rename_keeps_a_backup_and_never_invents_a_filename_hash() {
    use whmm_core::pack::PackGame;
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

    let dir = temp_dir("save-rename");
    let path = dir.join("m.pack").to_string_lossy().into_owned();
    let write = |byte_mask: i32| {
        let entries: Vec<PackWriteEntry> =
            [("a\\one.txt", "the first one"), ("b\\two.bin", "seven b")]
                .iter()
                .enumerate()
                .map(|(index, (name, bytes))| {
                    let mut entry = PackWriteEntry::buffer(*name, bytes.as_bytes().to_vec(), false);
                    entry.file_name_hash =
                        (byte_mask & 0x40 != 0).then_some(0xa0b0_c0d0 + index as u32);
                    entry
                })
                .collect();
        let metadata = PackWriteMetadata {
            game: PackGame::from_id("wh3").unwrap(),
            byte_mask,
            ref_file_count: 0,
            header_buffer: [255, 255, 255, 127],
            dependencies: Vec::new(),
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(&path, &entries, &metadata).unwrap();
        std::fs::read(&path).unwrap()
    };
    let rename = |pattern: &'static str, replacement: &'static str| {
        let args = json!({"path": path, "searchPattern": pattern, "replaceTarget": replacement, "useRegex": false});
        async move { call(&backend(), "pack_bulk_rename", args).await }
    };
    let original = write(0x43);
    assert_eq!(rename("nomatch", "x").await.unwrap()["renamedCount"], 0);
    assert!(rename("one", "uno")
        .await
        .unwrap_err()
        .message
        .contains("filename hash"));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    let original = write(3);
    let renamed = rename("one", "uno").await.unwrap();
    assert_eq!(renamed["renamedCount"], 1);
    assert_eq!(
        std::fs::read(renamed["backupPath"].as_str().unwrap()).unwrap(),
        original
    );
    let b = backend();
    assert_eq!(
        call(&b, "pack_files_list", json!({"path": path, "game": "wh3"}))
            .await
            .unwrap(),
        json!(["a\\uno.txt", "b\\two.bin"])
    );
    assert_eq!(
        read(&b, &path, "a\\uno.txt").await.unwrap(),
        base64(b"the first one")
    );
    assert_eq!(
        read(&b, &path, "b\\two.bin").await.unwrap(),
        base64(b"seven b")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
