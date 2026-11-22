use std::io::Write;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::vanilla_loc_cache::{build_vanilla_loc_cache, LocBuildError, LocPackSpec};

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn checksum_is_fnv1a() {
    assert_eq!(checksum_bytes(b""), 0x811c9dc5);
    assert_eq!(checksum_bytes(b"a"), 0xe40c292c);
    assert_eq!(checksum_bytes(b"foobar"), 0xbf9cf968);
}

#[test]
fn numeric_bitpacked() {
    // rows 3, encoding 0, minimum 1.0 as f64, width 2, values 0,1,2 -> 00 01 10 00
    assert_eq!(encode_numeric_column(&[1.0, 2.0, 3.0]), [3, 0, 0, 0, 0, 0, 0, 0, 0xf0, 0x3f, 2, 0x18]);
    // a constant column has width 0 and no packed bytes
    assert_eq!(encode_numeric_column(&[7.0, 7.0]), [2, 0, 0, 0, 0, 0, 0, 0, 0x1c, 0x40, 0]);
    // negative minimum
    assert_eq!(encode_numeric_column(&[-1.0, 0.0]), [2, 0, 0, 0, 0, 0, 0, 0, 0xf0, 0xbf, 1, 0x40]);
}

#[test]
fn numeric_float_choices() {
    assert_eq!(encode_numeric_column(&[]), [0, 2]);
    assert_eq!(encode_numeric_column(&[0.5, 1.5]), [2, 1, 0, 0, 0, 0x3f, 0, 0, 0xc0, 0x3f]);
    assert_eq!(encode_numeric_column(&[0.1]), [1, 2, 0x9a, 0x99, 0x99, 0x99, 0x99, 0x99, 0xb9, 0x3f]);
    // -0 is not an integer; it is exact in f32
    assert_eq!(encode_numeric_column(&[-0.0]), [1, 1, 0, 0, 0, 0x80]);
    // NaN keeps its payload and sign (what V8 does), and goes through f64
    assert_eq!(encode_numeric_column(&[f64::NAN]), [1, 2, 0, 0, 0, 0, 0, 0, 0xf8, 0x7f]);
    let payload = f64::from_bits(0xfff8_0000_0000_0001);
    assert_eq!(encode_numeric_column(&[payload]), [1, 2, 1, 0, 0, 0, 0, 0, 0xf8, 0xff]);
    // integers spanning more than 32 bits fall to float (2^40 is exact in f32)
    let wide = encode_numeric_column(&[0.0, 1099511627776.0]);
    assert_eq!(wide[..2], [2, 1]);
    // not exact in f32 and too wide: f64
    let wider = encode_numeric_column(&[0.0, 1099511627777.0]);
    assert_eq!(wider[..2], [2, 2]);
    assert_eq!(wider.len(), 2 + 16);
}

#[test]
fn dictionary_and_i64() {
    // rows 3, enc 3, 2 distinct (5, +4), width 1, indices 0,0,1
    assert_eq!(encode_dictionary_column(&[5, 5, 9]), [3, 3, 2, 5, 4, 1, 0x20]);
    assert_eq!(encode_dictionary_column(&[]), [0, 3, 0, 0]);
    assert_eq!(encode_dictionary_column(&[300]), [1, 3, 1, 0xac, 0x02, 0]);
    let i64s = encode_i64_column(&[1, -1, i64::MIN]);
    assert_eq!(i64s[..4], [3, 0, 0, 0]);
    assert_eq!(i64s[4..12], [1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(i64s[12..20], [0xff; 8]);
    assert_eq!(i64s[20..28], [0, 0, 0, 0, 0, 0, 0, 0x80]);
}

#[test]
fn front_coded_blocks() {
    let block = build_front_coded_block(&[units(""), units("a"), units("ab"), units("b")]);
    assert_eq!(block.bytes, [0, 0, 0, 1, 0x61, 1, 1, 0x62, 0, 1, 0x62]);
    assert_eq!(block.checkpoints, [0]);
    assert_eq!(block.count, 4);

    // a shared prefix never splits a surrogate pair
    let pair = build_front_coded_block(&[units("\u{1F600}"), units("\u{1F601}")]);
    assert_eq!(pair.bytes, [0, 4, 0xf0, 0x9f, 0x98, 0x80, 0, 4, 0xf0, 0x9f, 0x98, 0x81]);
    assert_eq!(shared_prefix_length(&units("\u{1F600}x"), &units("\u{1F600}y")), 2);

    // every 64th entry is stored whole
    let many: Vec<Vec<u16>> = (0..130).map(|i| units(&format!("key{i:04}"))).collect();
    let block = build_front_coded_block(&many);
    assert_eq!(block.checkpoints.len(), 3);
    let at = block.checkpoints[1] as usize;
    assert_eq!(block.bytes[at..at + 2], [0, 7]);
    let at2 = block.checkpoints[2] as usize;
    assert_eq!(block.bytes[at2..at2 + 2], [0, 7]);
    // entry 1 shares "key000" with entry 0
    assert_eq!(block.bytes[9..11], [6, 1]);
}

struct E {
    name: String,
    payload: Vec<u8>,
}

fn build_pack(entries: &[E]) -> Vec<u8> {
    let mut index = Vec::new();
    for e in entries {
        index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(e.name.as_bytes());
        index.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"PFH5");
    for n in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for e in entries {
        out.extend_from_slice(&e.payload);
    }
    out
}

fn temp_pack(tag: &str, entries: &[E]) -> String {
    let path = std::env::temp_dir().join(format!("whmm-vdbc-{}-{tag}.pack", std::process::id()));
    std::fs::File::create(&path).unwrap().write_all(&build_pack(entries)).unwrap();
    path.to_string_lossy().into_owned()
}

fn u16le(s: &[u16]) -> Vec<u8> {
    s.iter().flat_map(|u| u.to_le_bytes()).collect()
}

fn loc_file(rows: &[(&str, &str)]) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (key, value) in rows {
        let (k, v) = (units(key), units(value));
        out.extend_from_slice(&(k.len() as u16).to_le_bytes());
        out.extend_from_slice(&u16le(&k));
        out.extend_from_slice(&(v.len() as u16).to_le_bytes());
        out.extend_from_slice(&u16le(&v));
        out.push(0);
    }
    out
}

fn db_table(rows: &[(&str, i32)]) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for (s, n) in rows {
        let u = units(s);
        out.extend_from_slice(&(u.len() as u16).to_le_bytes());
        out.extend_from_slice(&u16le(&u));
        out.extend_from_slice(&n.to_le_bytes());
    }
    out
}

const SCHEMA: &str = r#"{"definitions":{"t_tables":[{"version":0,"fields":[
  {"name":"k","field_type":"StringU16","is_key":true},{"name":"n","field_type":"I32","is_key":false}]}],
  "u_tables":[{"version":0,"fields":[{"name":"x","field_type":"OptionalI32","is_key":false}]}]}}"#;

fn spec(index: usize, name: &str, db_name: &str) -> EntrySpec {
    EntrySpec { index, name: name.into(), db_name: db_name.into() }
}

#[test]
fn builds_tables_pool_in_utf16_order_and_skips() {
    let astral = "\u{1F600}";
    let bmp = "\u{FF61}";
    let entries = vec![
        E { name: "db\\t_tables\\a".into(), payload: db_table(&[(bmp, 1), (astral, 2), ("", 3)]) },
        E { name: "db\\t_tables\\b".into(), payload: vec![0, 1] },
        E { name: "db\\u_tables\\c".into(), payload: db_table(&[]) },
        E { name: "db\\none_tables\\d".into(), payload: db_table(&[]) },
    ];
    let path = temp_pack("build", &entries);
    let schema = Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap();
    let specs = vec![
        spec(0, "db\\t_tables\\a", "t_tables"),
        spec(1, "db\\t_tables\\b", "t_tables"),
        spec(2, "db\\u_tables\\c", "u_tables"),
        spec(3, "db\\none_tables\\d", "none_tables"),
    ];
    let out = build_vanilla_db_cache(&path, PackGame::Wh3, &specs, &schema, Some(2), &AtomicBool::new(false)).unwrap();
    assert_eq!(out.table_count, 1);
    assert_eq!(
        out.skipped,
        vec![
            ("db\\t_tables\\b".to_string(), "parse failed: Truncated DB preamble marker or table flag at 0: need 4 bytes, have 2".to_string()),
            ("db\\u_tables\\c".to_string(), "unsupported field type OptionalI32".to_string()),
            ("db\\none_tables\\d".to_string(), "no matching schema".to_string()),
        ]
    );
    // pool: "", astral (D83D...), bmp (FF61) -- UTF-16 order, not UTF-8 byte order
    let meta: Value = serde_json::from_str(&out.meta_json).unwrap();
    assert_eq!(meta["pool"]["count"], 3);
    assert_eq!(out.payload[..2], [0, 0]);
    assert_eq!(out.payload[2..8], [0, 4, 0xf0, 0x9f, 0x98, 0x80]);
    assert_eq!(out.payload[8..13], [0, 3, 0xef, 0xbd, 0xa1]);
    assert_eq!(meta["payloadBytes"], out.payload.len());
    assert_eq!(meta["tables"][0]["columns"][0]["fieldType"], "StringU16");
    assert_eq!(meta["tables"][0]["columns"][0]["isKey"], true);
    assert!(meta["tables"][0]["columns"][1].get("isKey").is_none());
    assert!(meta["tables"][0].get("guid").is_none());

    // cancel is honoured
    let canceled = AtomicBool::new(true);
    assert!(matches!(
        build_vanilla_db_cache(&path, PackGame::Wh3, &specs, &schema, None, &canceled),
        Err(BuildError::Canceled)
    ));
    // a mismatched name is rejected
    let bad = vec![spec(0, "db\\t_tables\\zzz", "t_tables")];
    assert!(matches!(
        build_vanilla_db_cache(&path, PackGame::Wh3, &bad, &schema, None, &AtomicBool::new(false)),
        Err(BuildError::Failed(_))
    ));
    // duplicate normalized paths are an error
    let dup = vec![spec(0, "db\\t_tables\\a", "t_tables"), spec(0, "db\\t_tables\\a", "t_tables")];
    match build_vanilla_db_cache(&path, PackGame::Wh3, &dup, &schema, None, &AtomicBool::new(false)) {
        Err(BuildError::Failed(m)) => assert_eq!(m, "Duplicate normalized DB table path: db\\t_tables\\a"),
        other => panic!("{:?}", other.map(|o| o.table_count)),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn version_resolution() {
    let schema = Schema::from_json_bytes(
        br#"{"definitions":{"t":[{"version":2,"fields":[]},{"version":0,"fields":[]}]}}"#,
    )
    .unwrap();
    let v = |p| resolve_parsed_db_version(p, schema.versions("t")).map(|v| v.version);
    assert_eq!(v(None), Some(0));
    assert_eq!(v(Some(2)), Some(2));
    assert_eq!(v(Some(1)), None); // falls back to 0, which is older than the table
    assert_eq!(v(Some(3)), None);
    assert_eq!(v(Some(-1)), Some(0));
    assert_eq!(resolve_parsed_db_version(None, None).map(|v| v.version), None);
}

#[test]
fn loc_cache_layout_and_last_wins() {
    let p1 = temp_pack(
        "loc1",
        &[E { name: "text\\db\\a.loc".into(), payload: loc_file(&[("k1", "one"), ("", "skipped"), ("k2", "")]) }],
    );
    let p2 = temp_pack(
        "loc2",
        &[E { name: "text\\db\\b.loc".into(), payload: loc_file(&[("k1", "uno"), ("\u{1F600}", "x"), ("\u{FF61}", "y")]) }],
    );
    let packs = vec![
        LocPackSpec { path: p1.clone(), entries: vec!["text\\db\\a.loc".into()] },
        LocPackSpec { path: p2.clone(), entries: vec!["text\\db\\b.loc".into()] },
    ];
    let out = build_vanilla_loc_cache(PackGame::Wh3, &packs, Some(2), &AtomicBool::new(false)).unwrap();
    assert_eq!(out.count, 4);
    let b = &out.bytes;
    assert_eq!(&b[..4], b"WLCC");
    assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 4);
    assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), 4);
    // keys by UTF-16 order: k1, k2 (ASCII) < astral (D83D) < U+FF61
    let key_len = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    assert_eq!(
        b[36..36 + key_len],
        [0, 2, b'k', b'1', 1, 1, b'2', 0, 4, 0xf0, 0x9f, 0x98, 0x80, 0, 3, 0xef, 0xbd, 0xa1]
    );
    // k1 was overridden by the later pack: its row index is 0 and its source is the second label
    let total = b.len();
    let row_indices = &b[total - 16..];
    assert_eq!(row_indices, [0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);

    let canceled = AtomicBool::new(true);
    assert!(matches!(build_vanilla_loc_cache(PackGame::Wh3, &packs, None, &canceled), Err(LocBuildError::Canceled)));
    let _ = std::fs::remove_file(&p1);
    let _ = std::fs::remove_file(&p2);
}
