// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The data overwrite packs of the launch (`prepare_overwrite_packs`, `create_overwrite_pack`): the guarantees of the
//! TypeScript `launchOverwrites`, `launchOverwriteHeaders`, `overwriteWriteErrors`, `overwriteMissingTables`,
//! `overwriteLocTargets` and `overwritePackGoldens` tests, on the code a launch runs. All inputs are synthetic.

use super::*;
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};

const COMPLETE: &str = "db\\other_tables\\complete";
const PARTIAL: &str = "db\\main_units_tables\\b_partial";

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(path)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("whmm-overwrite-{tag}-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn field_json(name: &str, field_type: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name, "field_type": field_type, "is_key": name == "key", "default_value": "", "is_filename": false,
        "is_reference": [], "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {},
    })
}

/// Tables of (`key`, `val`) StringU8 columns, one version each; `key_type` replaces the first column's type.
fn schema_with(tables: &[(&str, i32, &str)]) -> Schema {
    let definitions: serde_json::Map<String, serde_json::Value> = tables
        .iter()
        .map(|(name, version, key_type)| {
            let fields = [field_json("key", key_type), field_json("val", "StringU8")];
            ((*name).to_owned(), serde_json::json!([{ "version": version, "fields": fields }]))
        })
        .collect();
    Schema::from_json_bytes(serde_json::json!({ "definitions": definitions }).to_string().as_bytes()).unwrap()
}

fn text8(value: &str) -> Vec<u8> {
    let mut out = (value.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(value.as_bytes());
    out
}

fn rows_bytes(rows: &[(&str, &str)]) -> Vec<u8> {
    rows.iter().flat_map(|(key, value)| [text8(key), text8(value)].concat()).collect()
}

const GUID: &str = "0123456789abcdef0123456789abcdef0123";

#[derive(Clone, Copy)]
struct Header {
    guid: bool,
    version: Option<i32>,
    version_first: bool,
    flag: u8,
}

const PLAIN: Header = Header { guid: false, version: None, version_first: false, flag: 1 };
const fn versioned(version: i32) -> Header {
    Header { version: Some(version), ..PLAIN }
}

/// A DB file; `declared` larger than the rows given makes the reader stop partway.
fn table(header: Header, rows: &[(&str, &str)], declared: usize) -> Vec<u8> {
    let mut markers: Vec<Vec<u8>> = Vec::new();
    if header.guid {
        // The reader takes the guid's length in two-byte units.
        markers.push([&[0xfd, 0xfe, 0xfc, 0xff, (GUID.len() / 2) as u8, 0][..], GUID.as_bytes()].concat());
    }
    if let Some(version) = header.version {
        markers.push([&[0xfc, 0xfd, 0xfe, 0xff][..], &version.to_le_bytes()].concat());
    }
    if header.version_first {
        markers.reverse();
    }
    let mut out = markers.concat();
    out.push(header.flag);
    out.extend_from_slice(&(declared as i32).to_le_bytes());
    out.extend(rows_bytes(rows));
    out
}

const TWO_ROWS: &[(&str, &str)] = &[("o1", "30"), ("o2", "40")];
fn complete() -> Vec<u8> {
    table(versioned(1), TWO_ROWS, 2)
}

fn pack(path: &Path, entries: &[(&str, Vec<u8>)], compressed: &[&str]) {
    let files = entries
        .iter()
        .map(|(name, bytes)| {
            // A compressed entry is its length followed by the compressed bytes.
            if compressed.contains(name) {
                // One stored (uncompressed) block of a raw deflate stream.
                let size = bytes.len() as u16;
                let mut stored = (bytes.len() as i32).to_le_bytes().to_vec();
                stored.push(1);
                stored.extend_from_slice(&size.to_le_bytes());
                stored.extend_from_slice(&(!size).to_le_bytes());
                stored.extend_from_slice(bytes);
                PackWriteEntry::buffer(*name, stored, true)
            } else {
                PackWriteEntry::buffer(*name, bytes.clone(), false)
            }
        })
        .collect();
    write_pack_sorted(&path.to_string_lossy(), PackGame::Wh3, files, &[], PackType::Mod).unwrap();
}

fn entry(path: &Path, name: &str) -> Vec<u8> {
    let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
    let index = reader.index().entries.iter().position(|e| e.name == name).unwrap();
    reader.read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).unwrap()
}

fn rule(table: &str, operation: &str, key: &str, value: Option<&str>) -> Json {
    let mut rule = serde_json::json!({
        "packFilePath": table, "columnsId": "key", "columnIndices": [0], "columnValues": [key], "operation": operation,
    });
    if let Some(value) = value {
        rule["overwriteIndex"] = 1.into();
        rule["overwriteData"] = value.into();
    }
    Json::parse(&rule.to_string()).unwrap()
}

fn remove(table: &str, key: &str) -> Json {
    rule(table, "REMOVE", key, None)
}

/// Every file and folder under `dir` with its bytes.
fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for item in std::fs::read_dir(&current).into_iter().flatten().flatten() {
            let path = item.path();
            if path.is_dir() {
                out.insert(path.clone(), None);
                pending.push(path);
            } else {
                out.insert(path.clone(), Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    out
}

/// Packs in `<temp>/packs`, the overwrite folder `<temp>/game/whmm_overwrites` not made yet.
struct World {
    temp: TempDir,
    mods: Vec<(String, String)>,
    overwrites: HashMap<String, Vec<Json>>,
    directory: PathBuf,
}

impl World {
    fn new(tag: &str) -> Self {
        let temp = TempDir::new(tag);
        std::fs::create_dir_all(temp.0.join("packs")).unwrap();
        std::fs::create_dir_all(temp.0.join("game")).unwrap();
        let directory = temp.0.join("game/whmm_overwrites");
        Self { temp, mods: Vec::new(), overwrites: HashMap::new(), directory }
    }

    /// A mod with a REMOVE of `o1` on each of `targets`.
    fn add(&mut self, name: &str, entries: &[(&str, Vec<u8>)], targets: &[&str]) -> PathBuf {
        let path = self.temp.0.join("packs").join(name);
        pack(&path, entries, &[]);
        let text = path.to_string_lossy().into_owned();
        self.mods.push((text.clone(), name.to_owned()));
        self.overwrites.insert(text, targets.iter().map(|table| remove(table, "o1")).collect());
        path
    }

    fn prepare(&self, schema: &Schema) -> Result<(Vec<OverwritePack>, Vec<String>), String> {
        prepare_overwrite_packs(&self.mods, &self.overwrites, &self.directory, "wh3", schema)
    }

    /// The refusal message; nothing was made or changed.
    fn refused(&self, schema: &Schema) -> String {
        let before = snapshot(&self.temp.0);
        let message = self.prepare(schema).err().expect("a refusal");
        assert!(!self.directory.exists(), "no overwrite folder is made");
        assert_eq!(snapshot(&self.temp.0), before);
        message
    }

    fn old_files(&self, names: &[&str]) {
        std::fs::create_dir_all(&self.directory).unwrap();
        for name in names {
            std::fs::write(self.directory.join(name), format!("old {name}")).unwrap();
        }
    }
}

fn two_tables_schema() -> Schema {
    schema_with(&[("main_units_tables", 1, "StringU8"), ("other_tables", 1, "StringU8")])
}

const ORDERS: [[&str; 3]; 3] =
    [["bad.pack", "ok1.pack", "ok2.pack"], ["ok1.pack", "bad.pack", "ok2.pack"], ["ok1.pack", "ok2.pack", "bad.pack"]];

#[test]
fn a_partly_read_or_unreadable_target_writes_nothing() {
    let rows: &[(&str, &str)] = &[("w1", "1"), ("w2", "2")];
    let cases: [(&str, &str, Vec<u8>, &str); 5] = [
        ("partial", PARTIAL, table(versioned(1), TWO_ROWS, 3), "it was only partly read ("),
        (
            "unsupported",
            "db\\weird_tables\\data",
            table(versioned(1), rows, 2),
            "could not be read (its schema version 1 has the unsupported field type NoSuchCodecType)",
        ),
        (
            "older",
            "db\\old_tables\\data",
            table(versioned(1), rows, 2),
            "could not be read (no schema version matches its file version 1)",
        ),
        (
            "newer",
            "db\\new_tables\\data",
            table(versioned(5), rows, 2),
            "could not be read (no schema version matches its file version 5)",
        ),
        (
            "unmarked",
            "db\\bare_tables\\data",
            table(PLAIN, rows, 2),
            "could not be read (it has no version marker and no schema version 0 exists)",
        ),
    ];
    let schema = schema_with(&[
        ("main_units_tables", 1, "StringU8"),
        ("other_tables", 1, "StringU8"),
        ("weird_tables", 1, "NoSuchCodecType"),
        ("old_tables", 3, "StringU8"),
        ("new_tables", 1, "StringU8"),
        ("bare_tables", 1, "StringU8"),
    ]);
    for (kind, name, bytes, reason) in cases {
        for order in ORDERS {
            let mut world = World::new(kind);
            let mut bad = PathBuf::new();
            for mod_name in order {
                if mod_name == "bad.pack" {
                    bad = world.add(mod_name, &[(name, bytes.clone()), (COMPLETE, complete())], &[name]);
                } else {
                    world.add(mod_name, &[(COMPLETE, complete())], &[COMPLETE]);
                }
            }
            let message = world.refused(&schema);
            let location = format!("table '{name}' in bad.pack ({})", bad.display());
            assert!(message.contains(&location), "{kind}: {message}");
            assert!(message.contains(reason), "{kind}: {message}");
            assert_eq!(message.contains("partly read"), kind == "partial", "{message}");
        }
        // Existing overwrite files stay byte for byte.
        let mut world = World::new(kind);
        world.add("ok.pack", &[(COMPLETE, complete())], &[COMPLETE]);
        world.add("bad.pack", &[(name, bytes.clone())], &[name]);
        world.old_files(&["ok.pack", "bad.pack"]);
        let before = snapshot(&world.temp.0);
        assert!(world.prepare(&schema).is_err());
        assert_eq!(snapshot(&world.temp.0), before);

        // Not targeted, or behind an empty rule list: no refusal, and the bytes are carried over.
        let mut world = World::new(kind);
        world.add("ok.pack", &[(name, bytes.clone()), (COMPLETE, complete())], &[COMPLETE]);
        world.add("empty.pack", &[(name, bytes.clone())], &[]);
        let (packs, _) = world.prepare(&schema).unwrap_or_else(|message| panic!("{kind}: {message}"));
        assert_eq!(packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["ok.pack"]);
        assert_eq!(entry(&world.directory.join("ok.pack"), name), bytes, "{kind}");
    }
}

#[test]
fn the_writer_checks_again_before_touching_its_target() {
    let cases: [(Vec<u8>, Schema, &str); 3] = [
        (table(versioned(1), TWO_ROWS, 5), two_tables_schema(), "partly read"),
        (table(versioned(7), TWO_ROWS, 2), two_tables_schema(), "no schema version matches its file version 7"),
        (complete(), schema_with(&[("other_tables", 1, "NoSuchCodecType")]), "unsupported field type NoSuchCodecType"),
    ];
    for (bytes, schema, reason) in cases {
        let world = World::new("recheck");
        let source = world.temp.0.join("packs/a.pack");
        pack(&source, &[(COMPLETE, bytes)], &[]);
        world.old_files(&["a.pack"]);
        let target = world.directory.join("a.pack");
        let before = snapshot(&world.temp.0);
        match create_overwrite_pack(&source, &target, &[remove(COMPLETE, "o1")], "wh3", &schema) {
            Err(OverwriteFailure::Refused(message)) => assert!(message.contains(reason), "{message}"),
            _ => panic!("expected a refusal: {reason}"),
        }
        assert_eq!(snapshot(&world.temp.0), before);
    }
}

#[test]
fn an_empty_table_is_rebuilt_and_a_table_without_a_schema_is_left_alone() {
    let unknown = "db\\not_a_real_tables\\data";
    let unknown_bytes = table(PLAIN, &[("u1", "1")], 1);
    let empty = table(versioned(1), &[], 0);
    let mut world = World::new("unknown");
    world.add("a.pack", &[(unknown, unknown_bytes.clone()), (COMPLETE, empty.clone())], &[unknown, COMPLETE]);
    let (packs, _) = world.prepare(&two_tables_schema()).unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(entry(&world.directory.join("a.pack"), unknown), unknown_bytes);
    assert_eq!(entry(&world.directory.join("a.pack"), COMPLETE), empty);
}

#[test]
fn a_rebuilt_table_keeps_its_own_header() {
    const TARGET: &str = "db\\hdr_tables\\target";
    const NEIGHBOUR: &str = "db\\neighbour_tables\\data";
    const BLOB: &str = "text\\blob.bin";
    let rows: &[(&str, &str)] = &[("o1", "10"), ("o2", "20"), ("o3", "30")];
    let neighbour = table(PLAIN, &[("n1", "1")], 1);
    let blob = vec![0, 255, 1, 254, 0xfc, 0xfd, 0xfe, 0xff, 9, 0, 0, 7];
    let mut headers: Vec<Header> = Vec::new();
    for version in [None, Some(0), Some(3)] {
        for guid in [false, true] {
            headers.push(Header { guid, version, ..PLAIN });
        }
    }
    headers.push(Header { guid: true, version: Some(0), version_first: true, flag: 1 });
    headers.push(Header { guid: true, version: Some(3), version_first: true, flag: 1 });
    headers.push(Header { flag: 0, ..PLAIN });
    headers.push(Header { flag: 7, ..PLAIN });
    headers.push(Header { guid: true, flag: 7, ..versioned(3) });
    let edit = rule(TARGET, "EDIT", "o2", Some("99"));
    let every: Vec<Json> = rows.iter().map(|(key, _)| remove(TARGET, key)).collect();
    type Run<'a> = (Vec<Json>, Vec<(&'a str, &'a str)>);
    let runs: [Run; 3] = [
        (vec![remove(TARGET, "o1")], rows[1..].to_vec()),
        (vec![edit], vec![("o1", "10"), ("o2", "99"), ("o3", "30")]),
        (every, Vec::new()),
    ];
    for (number, header) in headers.into_iter().enumerate() {
        let schema = schema_with(&[("hdr_tables", header.version.unwrap_or(0), "StringU8")]);
        for compressed in [false, true] {
            let world = World::new("header");
            let source = world.temp.0.join("packs/a.pack");
            let entries = [
                (TARGET, table(header, rows, rows.len())),
                (NEIGHBOUR, neighbour.clone()),
                (BLOB, blob.clone()),
            ];
            pack(&source, &entries, if compressed { &[TARGET] } else { &[] });
            for (rules, expected) in &runs {
                let target = world.temp.0.join("out.pack");
                let done = create_overwrite_pack(&source, &target, rules, "wh3", &schema);
                match done {
                    Ok((true, skipped)) => assert!(skipped.is_empty(), "header {number}: {skipped:?}"),
                    Ok((false, skipped)) => panic!("header {number} {compressed}: nothing written {skipped:?}"),
                    Err(OverwriteFailure::Failed(reason) | OverwriteFailure::Refused(reason)) => {
                        panic!("header {number} {compressed}: {reason}")
                    }
                }
                assert_eq!(entry(&target, TARGET), table(header, expected, expected.len()), "header {number}");
                assert_eq!(entry(&target, NEIGHBOUR), neighbour);
                assert_eq!(entry(&target, BLOB), blob);
            }
        }
    }
}

#[test]
fn a_write_failure_removes_the_packs_of_this_call() {
    let mut world = World::new("write-failure");
    world.add("a.pack", &[(COMPLETE, complete())], &[COMPLETE]);
    world.add("b.pack", &[(COMPLETE, complete())], &[COMPLETE]);
    std::fs::create_dir_all(world.directory.join("b.pack")).unwrap();
    let message = world.prepare(&two_tables_schema()).err().unwrap();
    assert!(message.starts_with("Could not write the data overwrite pack for b.pack"), "{message}");
    assert!(!world.directory.join("a.pack").exists());
    assert!(world.directory.join("b.pack").is_dir());
}

#[test]
fn missing_target_tables_are_skipped_with_a_warning() {
    const GONE: &str = "db\\other_tables\\renamed_away";
    const GONE_TOO: &str = "db\\other_tables\\removed";
    let schema = two_tables_schema();

    let mut world = World::new("all-gone");
    let source = world.add("mod.pack", &[(COMPLETE, complete())], &[GONE, GONE_TOO]);
    world.old_files(&["mod.pack"]);
    let target = world.directory.join("mod.pack");
    match create_overwrite_pack(&source, &target, &[remove(GONE, "o1"), remove(GONE_TOO, "o1")], "wh3", &schema) {
        Ok((false, skipped)) => {
            assert_eq!(skipped.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), [GONE, GONE_TOO])
        }
        _ => panic!("nothing is written"),
    }
    assert_eq!(std::fs::read(&target).unwrap(), b"old mod.pack");
    let (packs, warnings) = world.prepare(&schema).unwrap();
    assert!(packs.is_empty());
    assert_eq!(warnings.len(), 1);
    for part in ["mod.pack", GONE, GONE_TOO, "the original mod is loaded"] {
        assert!(warnings[0].contains(part), "{part}: {}", warnings[0]);
    }
    assert!(!target.exists(), "the stale pack is removed");

    let mut world = World::new("some-gone");
    let source = world.add("mod.pack", &[(COMPLETE, complete())], &[COMPLETE, GONE]);
    let (packs, warnings) = world.prepare(&schema).unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains(GONE) && !warnings[0].contains(COMPLETE));
    assert!(!warnings[0].contains("original mod is loaded"));
    let written = world.directory.join("mod.pack");
    assert_eq!(entry(&written, COMPLETE), table(versioned(1), &TWO_ROWS[1..], 1));
    assert_eq!(entry(&source, COMPLETE), complete(), "the source is not changed");

    let mut world = World::new("none-gone");
    world.add("mod.pack", &[(COMPLETE, complete())], &[COMPLETE]);
    let (packs, warnings) = world.prepare(&schema).unwrap();
    assert_eq!((packs.len(), warnings.len()), (1, 0));
}

#[test]
fn a_loc_target_is_skipped_and_carried_over_unchanged() {
    const LOC: &str = "text\\db\\overwrite_target.loc";
    const TARGET: &str = "db\\hdr_tables\\target";
    const AFTER: &str = "script\\after.lua";
    let text16 = |value: &str| {
        let units: Vec<u16> = value.encode_utf16().collect();
        let mut out = (units.len() as u16).to_le_bytes().to_vec();
        out.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        out
    };
    let mut loc = vec![0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00];
    loc.extend_from_slice(&1i32.to_le_bytes());
    loc.extend_from_slice(&1i32.to_le_bytes());
    loc.extend([text16("k1"), text16("one"), vec![1]].concat());
    let schema = schema_with(&[("hdr_tables", 0, "StringU8")]);
    let world = World::new("loc");
    let source = world.temp.0.join("packs/a.pack");
    let after = b"print('after')\n".to_vec();
    pack(&source, &[(TARGET, table(PLAIN, &[("o1", "10")], 1)), (LOC, loc.clone()), (AFTER, after.clone())], &[]);
    let target = world.temp.0.join("out.pack");
    let refused = (LOC.to_owned(), "localisation (.loc) tables cannot be overwritten".to_owned());

    let done = create_overwrite_pack(&source, &target, &[remove(LOC, "k1")], "wh3", &schema);
    assert!(matches!(done, Ok((false, ref skipped)) if skipped == std::slice::from_ref(&refused)));
    assert!(!target.exists());

    let rules = [remove(TARGET, "o1"), remove(LOC, "k1")];
    let done = create_overwrite_pack(&source, &target, &rules, "wh3", &schema);
    assert!(matches!(done, Ok((true, ref skipped)) if skipped == std::slice::from_ref(&refused)));
    assert_eq!(entry(&target, LOC), loc);
    assert_eq!(entry(&target, AFTER), after);
}

/// The launch's overwrite packs, byte for byte as `createOverwritePack` wrote them
/// (`test/fixtures/overwritePack`, sources recorded by `test/overwritePackGoldens.node.test.ts`).
#[test]
fn overwrite_packs_match_the_typescript_goldens() {
    let dir = repo("test/fixtures/overwritePack");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let mut compared = 0;
    for case in manifest.as_array().unwrap().iter().filter(|case| case["mode"] == "overwrite") {
        let id = case["id"].as_str().unwrap();
        let tables: Vec<(&str, i32, &str)> = case["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "table")
            .map(|entry| {
                let name = entry["name"].as_str().unwrap().split('\\').nth(1).unwrap();
                (name, entry["version"].as_i64().unwrap_or(0) as i32, "StringU8")
            })
            .collect();
        let rules: Vec<Json> = case["overwrites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                let text = |key: &str| o[key].as_str();
                rule(text("table").unwrap(), text("operation").unwrap(), text("key").unwrap(), text("value"))
            })
            .collect();
        let temp = TempDir::new("golden");
        let target = temp.0.join("out.pack");
        let source = dir.join(format!("{id}.source.pack"));
        let game = case["game"].as_str().unwrap();
        let done = create_overwrite_pack(&source, &target, &rules, game, &schema_with(&tables));
        match case["file"].as_str() {
            Some(file) => {
                assert!(matches!(done, Ok((true, _))), "{id}");
                assert_eq!(std::fs::read(&target).unwrap(), std::fs::read(dir.join(file)).unwrap(), "{id}");
            }
            None => {
                assert!(matches!(done, Ok((false, _))), "{id}");
                assert!(!target.exists(), "{id}");
            }
        }
        compared += 1;
    }
    assert_eq!(compared, 12);
}
