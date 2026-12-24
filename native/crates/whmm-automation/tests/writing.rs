//! The operations that write: what stays byte for byte, what is refused, and that a refusal leaves nothing behind.
//! Ports the applicable cases of `test/automation/{operations,extract}.node.test.ts`.
mod common;

use std::fs::{self, File};
use std::path::Path;

use common::{context, link_dir, Workspace};
use serde_json::{json, Value as J};
use whmm_automation::registry::execute;
use whmm_automation::{Code, Context, Json};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

fn run(context: &Context, request: J) -> Result<J, Code> {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    match execute(context, &input) {
        Ok(outcome) => {
            let mut data: J = serde_json::from_str(&outcome.data.to_json()).unwrap();
            let diagnostics: Vec<J> = outcome
                .diagnostics
                .iter()
                .map(|d| serde_json::from_str(&d.to_json()).unwrap())
                .collect();
            data["__diagnostics"] = J::Array(diagnostics);
            Ok(data)
        }
        Err(error) => Err(error.code),
    }
}

fn open(path: &str) -> PackReader {
    PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap()
}

fn raw(reader: &PackReader, name: &str) -> Vec<u8> {
    let index = reader
        .index()
        .entries
        .iter()
        .position(|e| e.name == name)
        .unwrap();
    reader.read_raw(index).unwrap()
}

fn metadata(byte_mask: i32) -> PackWriteMetadata {
    PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask,
        ref_file_count: 0,
        header_buffer: [1, 2, 3, 4],
        dependencies: Vec::new(),
        // Two names and an empty one, which a rebuilt dependency index would drop.
        dependency_bytes: Some(b"base.pack\0\0other.pack\0".to_vec()),
        trailing_bytes: Some(b"trailing data".to_vec()),
        pack_type: None,
    }
}

fn pack(path: &str, files: &[(&str, &[u8])]) {
    let entries: Vec<PackWriteEntry> = files
        .iter()
        .map(|(name, bytes)| PackWriteEntry::buffer(*name, bytes.to_vec(), false))
        .collect();
    let mut plain = metadata(3);
    plain.dependency_bytes = None;
    plain.trailing_bytes = None;
    write_raw_pack(path, &entries, &plain).unwrap();
}

const TABLE: &str = "db\\_kv_rules_tables\\data";

fn string_u8(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u16).to_le_bytes());
    out.extend(text.as_bytes());
}

/// `_kv_rules_tables` version 0 is `key: StringU8, value: F32`; with a GUID, an odd table flag and trailing bytes.
fn table(rows: &[(&str, u32)]) -> Vec<u8> {
    let mut out = vec![0xfd, 0xfe, 0xfc, 0xff, 2, 0, b'a', 0, b'b', 0, 7];
    out.extend((rows.len() as i32).to_le_bytes());
    for (key, bits) in rows {
        string_u8(&mut out, key);
        out.extend(bits.to_le_bytes());
    }
    out.extend([0xde, 0xad]);
    out
}

/// A pack with compressed and hashed entries, odd dependencies, an odd header and trailing bytes.
fn special_source(path: &str, byte_mask: i32, rows: &[u8]) {
    let mut entries = vec![
        PackWriteEntry::buffer(TABLE, rows.to_vec(), false),
        // Not a real frame: it can only survive by being copied.
        PackWriteEntry::buffer("asset\\opaque.bin", vec![0xfa, 0xce, 0xb0, 0x0c, 1], true),
        PackWriteEntry::buffer("script\\a.lua", b"return 1".to_vec(), false),
    ];
    for (number, entry) in entries.iter_mut().enumerate() {
        entry.file_name_hash = (byte_mask & 0x40 != 0).then_some(0xfeed_0000 + number as u32);
    }
    write_raw_pack(path, &entries, &metadata(byte_mask)).unwrap();
}

fn assert_kept(source: &str, written: &str, names: &[&str]) {
    let (before, after) = (open(source), open(written));
    let (a, b) = (before.index(), after.index());
    assert_eq!(a.header.byte_mask, b.header.byte_mask);
    assert_eq!(a.header.header_buffer, b.header.header_buffer);
    assert_eq!(a.dependency_bytes, b.dependency_bytes);
    assert_eq!(a.trailing_bytes, b.trailing_bytes);
    for name in names {
        let find = |entries: &[whmm_core::pack::PackEntry]| {
            entries.iter().find(|e| e.name == *name).cloned().unwrap()
        };
        let (x, y) = (find(&a.entries), find(&b.entries));
        assert_eq!(x.is_compressed, y.is_compressed, "{name}");
        assert_eq!(x.file_name_hash, y.file_name_hash, "{name}");
        assert_eq!(raw(&before, name), raw(&after, name), "{name}");
    }
}

#[test]
fn a_patch_keeps_every_other_byte() {
    for byte_mask in [3, 0x43] {
        let space = Workspace::new();
        let source = space.path("source.pack");
        // A signalling NaN payload would change if the cell were decoded and written again.
        let rows = [("alpha", 1.5f32.to_bits()), ("nan", 0x7fa0_0001)];
        special_source(&source, byte_mask, &table(&rows));
        let output = space.path("patched.pack");
        run(
            &context(None, None),
            json!({"operation": "pack_patch_table", "packPath": source, "tablePath": TABLE, "outputPath": output,
                   "patches": [{"op": "update", "where": [{"field": "key", "op": "eq", "value": "alpha"}],
                                "set": {"value": 2.5}}]}),
        )
        .unwrap();
        assert_kept(&source, &output, &["asset\\opaque.bin", "script\\a.lua"]);
        let written = open(&output);
        let expected = table(&[("alpha", 2.5f32.to_bits()), rows[1]]);
        assert_eq!(raw(&written, TABLE), expected);
        let hash = |reader: &PackReader| {
            reader
                .index()
                .entries
                .iter()
                .find(|e| e.name == TABLE)
                .unwrap()
                .file_name_hash
        };
        assert_eq!(hash(&open(&source)), hash(&written));
    }
}

#[test]
fn writing_files_and_cloning_keep_every_other_byte() {
    let space = Workspace::new();
    let source = space.path("source.pack");
    special_source(&source, 3, &table(&[("a", 0)]));
    let context = context(None, None);
    let output = space.path("written.pack");
    run(
        &context,
        json!({"operation": "pack_write_files", "packPath": source, "outputPath": output,
               "files": [{"op": "replace", "path": "script/a.lua", "text": "return 2"},
                         {"op": "add", "path": "script/b.lua", "text": "return 3"}]}),
    )
    .unwrap();
    assert_kept(&source, &output, &["asset\\opaque.bin", TABLE]);
    assert_eq!(raw(&open(&output), "script\\a.lua"), b"return 2");

    let cloned = space.path("cloned.pack");
    let result = run(
        &context,
        json!({"operation": "pack_clone", "packPath": source, "outputPath": cloned, "verifySha256": true}),
    )
    .unwrap();
    assert_eq!(fs::read(&source).unwrap(), fs::read(&cloned).unwrap());
    assert_eq!(result["sha256"].as_str().unwrap().len(), 64);
}

fn leftovers(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect()
}

#[test]
fn refused_patches_and_aliases_publish_nothing() {
    let space = Workspace::new();
    let source = space.path("source.pack");
    special_source(&source, 3, &table(&[("alpha", 0), ("beta", 0)]));
    let before = fs::read(&source).unwrap();
    let context = context(None, None);
    let patch = |patches: J, output: &str| {
        run(
            &context,
            json!({"operation": "pack_patch_table", "packPath": source, "tablePath": TABLE, "outputPath": output,
                   "patches": patches}),
        )
    };
    let output = space.path("out.pack");
    assert_eq!(
        patch(json!([{"op": "delete", "where": []}]), &output),
        Err(Code::Conflict)
    );
    let rename = json!([{"op": "update", "where": [{"field": "key", "op": "eq", "value": "alpha"}],
                         "set": {"key": "beta"}}]);
    assert_eq!(patch(rename, &output), Err(Code::Conflict));
    assert!(!Path::new(&output).exists());

    let linked = space.path("linked.pack");
    fs::hard_link(&source, &linked).unwrap();
    for output in [&source, &linked] {
        let clone = json!({"operation": "pack_clone", "packPath": source, "outputPath": output, "overwrite": true});
        assert_eq!(run(&context, clone), Err(Code::Conflict));
    }
    // A created pack that fails its checks leaves the previous output alone.
    let existing = space.write("existing.pack", b"old");
    let create = json!({"operation": "pack_create", "outputPath": existing, "overwrite": true,
                        "files": [{"path": "a.xml", "text": "<a>"}]});
    assert_eq!(run(&context, create), Err(Code::Validation));
    assert_eq!(fs::read(&existing).unwrap(), b"old");
    assert_eq!(fs::read(&source).unwrap(), before);
    assert!(leftovers(&space.0).is_empty());
}

#[test]
fn a_source_that_changes_is_noticed() {
    let space = Workspace::new();
    let source = space.pack("source.pack", &["a"]);
    let context = context(None, None);
    let pack = whmm_automation::pack_access::open_source_pack(&context, &source).unwrap();
    assert!(pack.check_unchanged("changed").is_ok());
    std::io::Write::write_all(
        &mut File::options().append(true).open(&source).unwrap(),
        b"more",
    )
    .unwrap();
    assert_eq!(
        pack.check_unchanged("changed").unwrap_err().code,
        Code::Conflict
    );
}

fn extract(context: &Context, packs: &[&str], output: &str, extra: J) -> Result<J, Code> {
    let mut request =
        json!({"operation": "pack_extract", "packPaths": packs, "outputPath": output});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    run(context, request)
}

#[test]
fn extraction_exports_tables_and_keeps_the_rest() {
    let space = Workspace::new();
    let source = space.path("a.pack");
    let mut loc = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0, 1, 0, 0, 0];
    for text in ["hello", "a\nb"] {
        loc.extend((text.len() as u16).to_le_bytes());
        loc.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    }
    loc.push(0);
    let rows = table(&[("a", 1.25f32.to_bits())]);
    pack(
        &source,
        &[
            (TABLE, &rows),
            ("db\\unknown_tables\\data", b"opaque"),
            ("text\\db\\example.loc", &loc),
            ("ui\\icon.dds", &[0, 255, 1]),
            ("script\\a.lua", b"first"),
            ("scripts\\no.lua", b"no"),
        ],
    );
    let later = space.path("b.pack");
    pack(&later, &[("SCRIPT\\a.lua", b"last")]);
    let output = space.path("out");
    space.write("out/extra.txt", b"retain");
    let context = context(None, None);
    let result = extract(
        &context,
        &[&source, &later],
        &output,
        json!({"folders": ["DB/", "text", "ui", "script", "script/"], "keysFirst": true}),
    )
    .unwrap();
    assert_eq!(result["extractedFiles"], 5);
    assert_eq!(result["tsvFiles"], 2);
    assert_eq!(result["unsupportedTables"], 1);
    assert_eq!(result["shadowedFiles"], 1);
    let read = |name: &str| fs::read_to_string(space.path(&format!("out/{name}"))).unwrap();
    assert_eq!(
        read("db/_kv_rules_tables/data.tsv"),
        "key\tvalue\n#_kv_rules_tables;0;db/_kv_rules_tables/data\t\na\t1.2500\n"
    );
    assert_eq!(
        read("text/db/example.loc.tsv"),
        "key\ttext\ttooltip\n#Loc;1;text/db/example.loc\t\t\nhello\ta\\\\nb\tfalse\n"
    );
    assert_eq!(read("db/unknown_tables/data"), "opaque");
    assert_eq!(read("SCRIPT/a.lua"), "last");
    assert_eq!(read("extra.txt"), "retain");
    assert!(!Path::new(&space.path("out/scripts")).exists());
    assert_eq!(
        extract(&context, &[&source], &output, json!({})),
        Err(Code::Conflict)
    );
    assert!(extract(&context, &[&source], &output, json!({"overwrite": true})).is_ok());
}

#[test]
fn colliding_names_are_found_before_anything_is_written() {
    let space = Workspace::new();
    let context = context(None, None);
    let rows = table(&[]);
    let mut unknown = vec![0xfc, 0xfd, 0xfe, 0xff, 42, 0, 0, 0, 1, 0, 0, 0, 0];
    unknown.extend([0; 4]);
    // Two files and whether the report goes where the first one is extracted.
    type Case<'a> = (&'a str, &'a [u8], &'a str, &'a [u8], bool);
    let cases: [Case; 3] = [
        (
            TABLE,
            &rows,
            "db\\_kv_rules_tables\\data.tsv",
            &unknown,
            false,
        ),
        ("script\\a", b"file", "script\\a\\b", b"child", false),
        ("script\\a", b"file", "script\\a\\b", b"child", true),
    ];
    for (number, (first, a, second, b, report)) in cases.into_iter().enumerate() {
        let source = space.path(&format!("{number}.pack"));
        pack(&source, &[(first, a), (second, b)]);
        let output = space.path(&format!("out{number}"));
        let extra = match report {
            true => json!({"reportPath": space.path(&format!("out{number}/script/a"))}),
            false => json!({}),
        };
        assert_eq!(
            extract(&context, &[&source], &output, extra),
            Err(Code::Conflict)
        );
        assert!(!Path::new(&output).exists(), "case {number}");
    }
}

#[test]
fn unsafe_names_are_refused() {
    let space = Workspace::new();
    let context = context(None, None);
    let invalid = [
        "..\\escape",
        "../escape",
        "a\\..\\..\\escape",
        "C:\\escape",
        "c:escape",
        "\\\\server\\share\\x",
        "//server/share/x",
        "\\escape",
        "/etc/escape",
    ];
    let unsafe_on_windows = [
        "con",
        "a\\NUL",
        "Prn.txt",
        "aux.tar.gz",
        "com1.lua",
        "LPT9",
        "d\\COM\u{b9}",
        "CONIN$",
        "conout$.log",
        "nul .txt",
        "a.",
        "a \\b",
        "dir.\\x",
        "dir \\x",
        "ab:stream",
        "ab::$DATA",
        "a<b",
        "a|b",
        "a?b",
        "a*b",
        "a\"b",
        "a\u{1}b",
    ];
    for (names, code) in [
        (&invalid[..], Code::InvalidArgument),
        (&unsafe_on_windows[..], Code::Validation),
    ] {
        for name in names {
            let source = space.path("unsafe.pack");
            pack(&source, &[("ok\\first", b"1"), (name, b"2")]);
            let output = space.path("out/deep");
            assert_eq!(
                extract(&context, &[&source], &output, json!({})),
                Err(code),
                "{name:?}"
            );
            assert!(!Path::new(&output).exists(), "{name:?}");
        }
    }
    assert!(!Path::new(&space.path("escape")).exists());
    // Names that differ only in case would be one file on Windows.
    let source = space.path("case.pack");
    pack(&source, &[("dir\\Name", b"1"), ("DIR\\name", b"2")]);
    let output = space.path("case-out");
    assert_eq!(
        extract(&context, &[&source], &output, json!({})),
        Err(Code::Conflict)
    );
    assert!(!Path::new(&output).exists());
}

#[test]
fn extraction_stays_inside_the_roots_and_never_replaces_a_source() {
    let space = Workspace::new();
    let source = space.path("source.pack");
    pack(&source, &[("script\\a", b"value")]);
    let output = space.mkdir("out");
    let outside = space.mkdir("outside");
    let root = space.0.to_string_lossy().into_owned();
    let scoped = context(Some(&[&root]), Some(&[&output]));
    assert_eq!(
        extract(&scoped, &[&source], &outside, json!({})),
        Err(Code::IoAccess)
    );
    let link = space.path("out/script");
    link_dir(&outside, &link);
    assert_eq!(
        extract(&scoped, &[&source], &output, json!({})),
        Err(Code::IoAccess)
    );
    // Without roots a linked folder still leads out of the output folder.
    let open = context(None, None);
    assert_eq!(
        extract(&open, &[&source], &output, json!({})),
        Err(Code::IoAccess)
    );
    #[cfg(windows)]
    fs::remove_dir(&link).unwrap();
    #[cfg(unix)]
    fs::remove_file(&link).unwrap();
    space.mkdir("out/script");
    fs::hard_link(&source, space.path("out/script/a")).unwrap();
    let before = fs::read(&source).unwrap();
    assert_eq!(
        extract(&open, &[&source], &output, json!({"overwrite": true})),
        Err(Code::Conflict)
    );
    assert_eq!(fs::read(&source).unwrap(), before);
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
}

#[test]
fn bad_files_are_skipped_and_the_others_extracted() {
    let space = Workspace::new();
    let first = space.path("first.pack");
    let entries = vec![
        PackWriteEntry::buffer("db\\_kv_rules_tables\\bad_header", vec![255], false),
        PackWriteEntry::buffer(
            "db\\_kv_rules_tables\\bad_rows",
            table(&[("a", 0)])[..18].to_vec(),
            false,
        ),
        PackWriteEntry::buffer("text\\bad.loc", b"invalid".to_vec(), false),
        PackWriteEntry::buffer("script\\bad", vec![255; 12], true),
        PackWriteEntry::buffer("script\\after", b"after".to_vec(), false),
    ];
    write_raw_pack(&first, &entries, &metadata(3)).unwrap();
    let second = space.path("second.pack");
    pack(&second, &[("script\\later", b"later")]);
    let output = space.path("out");
    space.write("out/script/bad", b"retain previous export");
    let report = space.path("report.json");
    let result = extract(
        &context(None, None),
        &[&first, &second],
        &output,
        json!({"overwrite": true, "reportPath": report}),
    )
    .unwrap();
    assert_eq!(result["extractedFiles"], 2);
    assert_eq!(result["skippedFiles"], 4);
    assert_eq!(result["complete"], false);
    assert_eq!(result["__diagnostics"].as_array().unwrap().len(), 4);
    assert_eq!(
        fs::read(space.path("out/script/bad")).unwrap(),
        b"retain previous export"
    );
    assert!(!Path::new(&space.path("out/text/bad.loc.tsv")).exists());
    let report: J = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
    assert_eq!(report["failures"].as_array().unwrap().len(), 4);
    assert_eq!(report["diagnostics"].as_array().unwrap().len(), 4);
}

/// A context that does something when the first file has been extracted.
fn on_first_file(context: &mut Context, act: impl Fn() + Send + Sync + 'static) {
    context.progress = Some(Box::new(move |update| {
        if update.stage == "extract" && update.completed == Some(1) {
            act();
        }
    }));
}

#[test]
fn a_change_during_extraction_and_cancellation_end_it() {
    let space = Workspace::new();
    let source = space.path("source.pack");
    pack(&source, &[("script\\a", b"a"), ("script\\b", b"b")]);

    let mut cancelled = context(None, None);
    let token = cancelled.cancel.clone();
    on_first_file(&mut cancelled, move || token.cancel());
    let output = space.path("cancelled");
    assert_eq!(
        extract(&cancelled, &[&source], &output, json!({})),
        Err(Code::Cancelled)
    );
    assert_eq!(
        fs::read_dir(space.path("cancelled/script"))
            .unwrap()
            .count(),
        1
    );

    let mut changed = context(None, None);
    let path = source.clone();
    on_first_file(&mut changed, move || {
        let mut file = File::options().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut file, b"changed").unwrap();
    });
    assert_eq!(
        extract(&changed, &[&source], &space.path("changed"), json!({})),
        Err(Code::Conflict)
    );
}

#[test]
fn vanilla_extraction_follows_the_manifest() {
    let space = Workspace::new();
    for (name, value) in [
        ("data", "base"),
        ("local_en", "English"),
        ("local_fr", "French"),
        ("mod", "mod"),
    ] {
        pack(
            &space.path(&format!("{name}.pack")),
            &[
                ("text\\message.txt", value.as_bytes()),
                ("text\\build_info", b"packed"),
            ],
        );
    }
    space.write(
        "manifest.txt",
        b"data.pack\t1\t1\r\nlocal_en.pack\t1\t1\r\nlocal_fr.pack\t1\t1\r\ntext/build_info\t5\t0\r\n",
    );
    space.write("text/build_info", b"loose");
    let root = space.0.to_string_lossy().into_owned();
    let context = context(None, None);
    let read = |name: &str| fs::read_to_string(space.path(name)).unwrap();
    for (language, expected) in [("en", "English"), ("fr", "French")] {
        let output = space.path(language);
        let extra = json!({"withVanilla": true, "gameDataPath": root, "language": language,
                           "looseFiles": ["text/build_info"]});
        extract(&context, &[], &output, extra).unwrap();
        assert_eq!(read(&format!("{language}/text/message.txt")), expected);
        assert_eq!(read(&format!("{language}/text/build_info")), "loose");
    }
    let mod_pack = space.path("mod.pack");
    let extra = json!({"gameDataPath": root, "looseFiles": ["text/build_info"]});
    extract(&context, &[&mod_pack], &space.path("over"), extra).unwrap();
    assert_eq!(read("over/text/build_info"), "packed");
    for (extra, code) in [
        (
            json!({"gameDataPath": root, "language": "ge"}),
            Code::Validation,
        ),
        (
            json!({"gameDataPath": root, "looseFiles": ["text/missing"]}),
            Code::Validation,
        ),
    ] {
        assert_eq!(extract(&context, &[], &space.path("bad"), extra), Err(code));
    }
    let extra = json!({"gameDataPath": root, "looseFiles": ["text/build_info"], "overwrite": true});
    assert_eq!(extract(&context, &[], &root, extra), Err(Code::Conflict));
    space.write("manifest.txt", b"../escape.pack\n");
    assert_eq!(
        extract(
            &context,
            &[],
            &space.path("bad"),
            json!({"gameDataPath": root})
        ),
        Err(Code::Validation)
    );
}
