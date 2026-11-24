//! End-to-end tests of the search engine on small hand-built packs written to a temp directory.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use whmm_core::db::Schema;
use whmm_core::pack::PackGame;
use whmm_search::*;

const SCHEMA: &str = r#"{"definitions": {
  "kinds_tables": [{"version":0,"fields":[
    {"name":"flag","field_type":"Boolean","is_key":false},
    {"name":"i16","field_type":"I16","is_key":false},
    {"name":"i32","field_type":"I32","is_key":false},
    {"name":"i64","field_type":"I64","is_key":false},
    {"name":"f32","field_type":"F32","is_key":false},
    {"name":"f64","field_type":"F64","is_key":false},
    {"name":"colour","field_type":"ColourRGB","is_key":false},
    {"name":"u8","field_type":"StringU8","is_key":false},
    {"name":"opt","field_type":"OptionalStringU8","is_key":false},
    {"name":"u16","field_type":"StringU16","is_key":false}]}],
  "names_tables": [{"version":0,"fields":[
    {"name":"id","field_type":"I32","is_key":false},{"name":"name","field_type":"StringU8","is_key":false}]}]
}}"#;

enum Cell<'a> {
    Bool(u8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    S8(&'a str),
    Opt(Option<&'a str>),
    S16(&'a str),
}

fn table(rows: &[Vec<Cell>]) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&0i32.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for row in rows {
        for cell in row {
            match cell {
                Cell::Bool(v) => out.push(*v),
                Cell::I16(v) => out.extend_from_slice(&v.to_le_bytes()),
                Cell::I32(v) => out.extend_from_slice(&v.to_le_bytes()),
                Cell::I64(v) => out.extend_from_slice(&v.to_le_bytes()),
                Cell::F32(v) => out.extend_from_slice(&v.to_le_bytes()),
                Cell::F64(v) => out.extend_from_slice(&v.to_le_bytes()),
                Cell::S8(s) => {
                    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
                Cell::Opt(None) => out.push(0),
                Cell::Opt(Some(s)) => {
                    out.push(1);
                    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
                Cell::S16(s) => {
                    out.extend_from_slice(&(s.encode_utf16().count() as u16).to_le_bytes());
                    out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
                }
            }
        }
    }
    out
}

fn loc(rows: &[(&str, &str)]) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for (key, text) in rows {
        for s in [key, text] {
            out.extend_from_slice(&(s.encode_utf16().count() as u16).to_le_bytes());
            out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        }
        out.push(1);
    }
    out
}

fn pack_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut index = Vec::new();
    for (name, payload) in files {
        index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"PFH5");
    out.extend_from_slice(&3i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&(files.len() as i32).to_le_bytes());
    out.extend_from_slice(&(index.len() as i32).to_le_bytes());
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for (_, payload) in files {
        out.extend_from_slice(payload);
    }
    out
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("whmm-search-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn pack(&self, name: &str, files: &[(&str, Vec<u8>)]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, pack_bytes(files)).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Collect {
    batches: Mutex<Vec<usize>>,
    progress: Mutex<Vec<SearchProgress>>,
    cancel: AtomicBool,
    /// Cancel after this many progress reports.
    cancel_after_progress: Option<usize>,
}

impl Report for Collect {
    fn progress(&self, progress: &SearchProgress) {
        let mut all = self.progress.lock().unwrap();
        all.push(progress.clone());
        if self.cancel_after_progress.is_some_and(|n| all.len() >= n) {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }
    fn results(&self, batch: &[SearchResult]) {
        self.batches.lock().unwrap().push(batch.len());
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

fn pack_target(path: &str, label: &str, kinds: &[ResultKind]) -> SearchTarget {
    SearchTarget { kind: TargetKind::Pack, path: Some(path.to_string()), label: label.to_string(), kinds: kinds.to_vec(), has_unsaved_changes: None }
}

fn input(query: &str, regex: bool, case_sensitive: bool, targets: Vec<SearchTarget>) -> SearchInput {
    SearchInput {
        search_id: "s".into(),
        query: query.encode_utf16().collect(),
        case_sensitive,
        regex,
        loc_search_in: LocSearchIn::Both,
        max_results: DEFAULT_MAX_RESULTS,
        max_results_per_target: DEFAULT_MAX_RESULTS_PER_TARGET,
        max_results_per_file: DEFAULT_MAX_RESULTS_PER_FILE,
        max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        targets,
        game: PackGame::from_id("wh3").unwrap(),
        schema: Some(Arc::new(Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap())),
        vanilla_db: None,
        vanilla_loc: None,
        vanilla_index: None,
        vanilla_pack_paths: Vec::new(),
        byte_chunk_bytes: scan::DEFAULT_CHUNK_BYTES,
        byte_overlap_bytes: scan::DEFAULT_OVERLAP_BYTES,
    }
}

const ALL: [ResultKind; 4] = [ResultKind::Db, ResultKind::Loc, ResultKind::Text, ResultKind::RigidModel];

fn db_values(response: &SearchResponse) -> Vec<(String, u32, String)> {
    response
        .results
        .iter()
        .filter_map(|r| match r {
            SearchResult::Db(d) => Some((d.column_name.clone(), d.row_index, d.value.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn empty_invalid_and_long_queries_fail_in_the_typescript_order() {
    let report = Collect::default();
    let run_query = |query: &str, regex: bool| run(&input(query, regex, false, Vec::new()), &report);
    let r = run_query("", false);
    assert_eq!((r.success, r.error.as_deref()), (false, Some("Search query is empty.")));
    let r = run_query("(", true);
    assert_eq!(r.error.as_deref(), Some("Search query is not a valid regular expression."));
    let long = "a".repeat(513);
    assert_eq!(run_query(&long, false).error.as_deref(), Some("Search query is too long."));
    // a regex that is too long is reported as invalid first: it is never compiled
    assert_eq!(run_query(&long, true).error.as_deref(), Some("Search query is not a valid regular expression."));
    assert!(run_query("a", false).success);
}

#[test]
fn db_cells_resolve_like_resolve_search_field_value() {
    let dir = Dir::new();
    let rows = vec![
        vec![Cell::Bool(0), Cell::I16(-3), Cell::I32(7), Cell::I64(9007199254740993), Cell::F32(0.1), Cell::F64(2.0005), Cell::I32(0), Cell::S8(""), Cell::Opt(None), Cell::S16("")],
        vec![Cell::Bool(1), Cell::I16(5), Cell::I32(-8), Cell::I64(-1), Cell::F32(2.5), Cell::F64(-0.0004), Cell::I32(-65536), Cell::S8("héllo"), Cell::Opt(Some("")), Cell::S16("wide")],
        vec![Cell::Bool(1), Cell::I16(0), Cell::I32(0), Cell::I64(0), Cell::F32(0.0), Cell::F64(0.0), Cell::I32(1), Cell::S8("x"), Cell::Opt(Some("y")), Cell::S16("z")],
    ];
    let path = dir.pack("m.pack", &[("db\\kinds_tables\\data__", table(&rows))]);
    let mut i = input("^", true, false, vec![pack_target(&path, "m", &[ResultKind::Db])]);
    i.max_results_per_file = 1000.0;
    let r = run(&i, &Collect::default());
    assert!(r.success && !r.truncated, "{:?}", r.error);
    let values: Vec<String> = db_values(&r).into_iter().map(|(_, _, v)| v).collect();
    let expected = [
        // row 0: a false Boolean is "0", an absent optional string and an empty string are empty
        "0", "-3", "7", "9007199254740993", "0.100", "2.001", "0", "", "", "",
        // row 1: a present but empty optional string reads as its flag "1"
        "1", "5", "-8", "-1", "2.500", "-0.000", "-65536", "héllo", "1", "wide",
        "1", "0", "0", "0", "0.000", "0.000", "1", "x", "y", "z",
    ];
    assert_eq!(values, expected);
    let cells = db_values(&r);
    assert_eq!(cells[0].0, "flag");
    assert_eq!((cells[10].0.as_str(), cells[10].1), ("flag", 1));
    assert_eq!(r.counts.db, 30);
    assert_eq!(r.files_scanned, 1);
}

#[test]
fn tables_without_a_schema_are_skipped_and_counted_once() {
    let dir = Dir::new();
    let names = table(&[vec![Cell::I32(1), Cell::S8("needle")]]);
    let path = dir.pack(
        "m.pack",
        &[
            ("db\\names_tables\\data__", names.clone()),
            ("db\\unknown_tables\\data__", names.clone()),
            ("db\\empty_tables\\data__", vec![]),
            ("unusedtables\\names_tables\\spare", names),
            ("text\\db\\x.loc", loc(&[("k", "needle")])),
        ],
    );
    let r = run(&input("needle", false, false, vec![pack_target(&path, "Mod", &[ResultKind::Db])]), &Collect::default());
    let found: Vec<_> = db_values(&r).into_iter().map(|(c, _, v)| (c, v)).collect();
    assert_eq!(found.len(), 2, "the live table and the spare copy");
    assert_eq!(r.warnings, vec!["Mod: 2 DB table(s) skipped (no schema).".to_string()]);
    // every table file is marked, the loc file is not
    assert_eq!(r.files_scanned, 4);
    let folders: Vec<_> = r.results.iter().map(|r| match r { SearchResult::Db(d) => d.db_folder.clone(), _ => String::new() }).collect();
    assert_eq!(folders, ["db", "unusedtables"]);
}

#[test]
fn loc_search_in_and_stop_file_per_entry() {
    let dir = Dir::new();
    let path = dir.pack("m.pack", &[("text\\db\\a.loc", loc(&[("needle_key", "plain"), ("other", "has needle"), ("both_needle", "needle too"), ("", "needle")]))]);
    let find = |search_in: LocSearchIn| {
        let mut i = input("NEEDLE", false, false, vec![pack_target(&path, "m", &[ResultKind::Loc])]);
        i.loc_search_in = search_in;
        let r = run(&i, &Collect::default());
        r.results
            .iter()
            .filter_map(|r| match r {
                SearchResult::Loc(l) => Some((l.key.clone(), l.matched_in)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        find(LocSearchIn::Both),
        vec![
            ("needle_key".to_string(), MatchedIn::Key),
            ("other".to_string(), MatchedIn::Value),
            ("both_needle".to_string(), MatchedIn::Key),
            ("both_needle".to_string(), MatchedIn::Value),
        ],
        "the entry with an empty key is skipped"
    );
    assert_eq!(find(LocSearchIn::Keys).len(), 2);
    assert_eq!(find(LocSearchIn::Values).len(), 2);
    // a per-file limit of 3: the key hit of the fourth result is refused and the second hit of that entry is skipped
    let mut i = input("needle", false, false, vec![pack_target(&path, "m", &[ResultKind::Loc])]);
    i.max_results_per_file = 3.0;
    let r = run(&i, &Collect::default());
    assert_eq!(r.results.len(), 3);
    assert!(r.truncated);
}

#[test]
fn text_and_rigid_files_with_skips_and_limits() {
    let dir = Dir::new();
    let mut rigid = vec![0u8; 5];
    rigid.extend_from_slice(b"findme");
    rigid.extend("findme".encode_utf16().flat_map(u16::to_le_bytes));
    let big = vec![b'a'; 100];
    let path = dir.pack(
        "m.pack",
        &[
            ("script\\a.lua", b"\xef\xbb\xbfline one\r\nfind ME here\nlast findme".to_vec()),
            ("script\\b.txt", [&[0xffu8, 0xfe][..], &"FindMe".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat()),
            ("models\\m.rigid_model_v2", rigid),
            ("script\\huge.lua", big),
            ("data\\not_text.bin", b"findme".to_vec()),
        ],
    );
    let mut i = input("findme", false, false, vec![pack_target(&path, "m", &[ResultKind::Text, ResultKind::RigidModel])]);
    i.max_file_bytes = 50.0;
    let r = run(&i, &Collect::default());
    assert_eq!(r.skipped_files.len(), 1);
    assert_eq!((r.skipped_files[0].file_path.as_str(), r.skipped_files[0].reason), ("script\\huge.lua", SkipReason::TooLarge));
    // marked: a.lua, b.txt, m.rigid_model_v2; not marked: huge.lua and the binary
    assert_eq!(r.files_scanned, 3);
    let text: Vec<_> = r
        .results
        .iter()
        .filter_map(|r| match r {
            SearchResult::Text(t) => Some((t.file_path.clone(), t.line, t.column, t.offset)),
            _ => None,
        })
        .collect();
    assert_eq!(
        text,
        vec![("script\\a.lua".into(), 3, 6, 29), ("script\\b.txt".into(), 1, 1, 0)]
    );
    let rigid: Vec<_> = r
        .results
        .iter()
        .filter_map(|r| match r {
            SearchResult::RigidModel(m) => Some((m.offset, m.encoding)),
            _ => None,
        })
        .collect();
    assert_eq!(rigid, vec![(5, RigidEncoding::Utf8), (11, RigidEncoding::Utf16le)]);
    // per file limit 1 truncates and keeps one per file
    let mut i = input("findme", false, false, vec![pack_target(&path, "m", &[ResultKind::Text])]);
    i.max_results_per_file = 1.0;
    let r = run(&i, &Collect::default());
    assert_eq!(r.counts.text, 2);
    assert!(!r.truncated, "each file has exactly one match, so nothing was cut");
    let mut i = input("e", false, false, vec![pack_target(&path, "m", &[ResultKind::Text])]);
    i.max_results_per_file = 1.0;
    let r = run(&i, &Collect::default());
    assert_eq!(r.counts.text, 2);
    assert!(r.truncated);
}

#[test]
fn limits_global_and_per_target() {
    let dir = Dir::new();
    let files: Vec<(String, Vec<u8>)> = (0..5).map(|n| (format!("script\\f{n}.lua"), b"x x x".to_vec())).collect();
    let borrowed: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    let a = dir.pack("a.pack", &borrowed);
    let b = dir.pack("b.pack", &borrowed);
    let targets = vec![pack_target(&a, "a", &[ResultKind::Text]), pack_target(&b, "b", &[ResultKind::Text])];
    // per target: stops that target, continues with the next
    let mut i = input("x", false, true, targets.clone());
    i.max_results_per_target = 4.0;
    let r = run(&i, &Collect::default());
    assert_eq!((r.results.len(), r.truncated, r.targets_searched), (8, true, 2));
    // global: stops the run
    let mut i = input("x", false, true, targets.clone());
    i.max_results = 5.0;
    let r = run(&i, &Collect::default());
    assert_eq!((r.results.len(), r.truncated, r.targets_searched), (5, true, 1));
    // exactly at the limit with nothing more to find is still truncated (the limit stops the target first)
    let mut i = input("x", false, true, targets[..1].to_vec());
    i.max_results = 15.0;
    let r = run(&i, &Collect::default());
    assert_eq!((r.results.len(), r.truncated), (15, true));
    // batches: flushed at the end, in order
    let report = Collect::default();
    let r = run(&input("x", false, true, targets), &report);
    assert_eq!(report.batches.lock().unwrap().iter().sum::<usize>(), r.results.len());
}

#[test]
fn unsaved_warning_missing_vanilla_sources_and_progress() {
    let dir = Dir::new();
    let path = dir.pack("m.pack", &[("script\\a.lua", b"needle".to_vec())]);
    let mut pack = pack_target(&path, "Mod", &ALL);
    pack.has_unsaved_changes = Some(true);
    let vanilla = SearchTarget { kind: TargetKind::Vanilla, path: None, label: "Vanilla".into(), kinds: ALL.to_vec(), has_unsaved_changes: None };
    let report = Collect::default();
    let r = run(&input("needle", false, false, vec![vanilla, pack]), &report);
    assert_eq!(
        r.warnings,
        vec![
            "Base game DB cache unavailable.".to_string(),
            "Base game localisation cache unavailable.".to_string(),
            "Base game pack file index unavailable.".to_string(),
            "Mod: unsaved viewer changes are not included; search uses saved data.".to_string(),
        ]
    );
    assert!(r.success && r.results.len() == 1);
    let stages: Vec<Stage> = report.progress.lock().unwrap().iter().map(|p| p.stage).collect();
    assert_eq!(stages.first(), Some(&Stage::Planning));
    assert_eq!(stages.last(), Some(&Stage::Done));
    assert!(stages.contains(&Stage::VanillaDb) && stages.contains(&Stage::VanillaLoc));
}

#[test]
fn cancel_returns_the_results_so_far() {
    let dir = Dir::new();
    let files: Vec<(String, Vec<u8>)> = (0..40).map(|n| (format!("script\\f{n:02}.lua"), b"x".to_vec())).collect();
    let borrowed: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    let a = dir.pack("a.pack", &borrowed);
    let report = Collect { cancel_after_progress: Some(2), ..Collect::default() };
    let r = run(&input("x", false, true, vec![pack_target(&a, "a", &[ResultKind::Text])]), &report);
    assert!(r.success && r.canceled);
    assert!(r.results.len() < 40);
    // a run cancelled before it starts finds nothing
    let report = Collect { cancel: AtomicBool::new(true), ..Collect::default() };
    let r = run(&input("x", false, true, vec![pack_target(&a, "a", &[ResultKind::Text])]), &report);
    assert!(r.canceled && r.results.is_empty());
}

#[test]
fn a_missing_pack_warns_for_files_but_not_for_tables() {
    let dir = Dir::new();
    let missing = dir.0.join("nope.pack").to_string_lossy().into_owned();
    let r = run(&input("x", false, false, vec![pack_target(&missing, "Gone", &[ResultKind::Db, ResultKind::Loc])]), &Collect::default());
    assert!(r.warnings.is_empty());
    let r = run(&input("x", false, false, vec![pack_target(&missing, "Gone", &[ResultKind::Text])]), &Collect::default());
    assert_eq!(r.warnings.len(), 1);
    assert!(r.warnings[0].starts_with("Gone: could not read pack (ENOENT: no such file or directory, open '"), "{:?}", r.warnings);
}
