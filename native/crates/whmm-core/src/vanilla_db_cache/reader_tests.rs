use std::io::Write;

use serde_json::json;

use super::decode::*;
use super::reader::*;
use super::{build_front_coded_block, checkpoint_bytes, checksum_bytes, encode_dictionary_column, encode_i64_column, encode_numeric_column};

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn numeric_columns_decode_hand_computed_bytes() {
    // rows 3, bitpacked, minimum 1.0, width 2, values 0,1,2
    assert_eq!(decode_numeric_column(&[3, 0, 0, 0, 0, 0, 0, 0, 0xf0, 0x3f, 2, 0x18]).unwrap(), [1.0, 2.0, 3.0]);
    // constant column, width 0
    assert_eq!(decode_numeric_column(&[2, 0, 0, 0, 0, 0, 0, 0, 0x1c, 0x40, 0]).unwrap(), [7.0, 7.0]);
    // float32 0.5, 1.5
    assert_eq!(decode_numeric_column(&[2, 1, 0, 0, 0, 0x3f, 0, 0, 0xc0, 0x3f]).unwrap(), [0.5, 1.5]);
    // float64 NaN and -0
    let nan = decode_numeric_column(&[1, 2, 0, 0, 0, 0, 0, 0, 0xf8, 0x7f]).unwrap();
    assert!(nan[0].is_nan());
    let negative_zero = decode_numeric_column(&[1, 1, 0, 0, 0, 0x80]).unwrap();
    assert!(negative_zero[0] == 0.0 && negative_zero[0].is_sign_negative());
    // empty
    assert_eq!(decode_numeric_column(&[0, 2]).unwrap(), Vec::<f64>::new());
    // unknown encoding and a DataView read past the end
    assert_eq!(decode_numeric_column(&[1, 9]).unwrap_err(), "Unknown numeric column encoding: 9");
    assert_eq!(decode_numeric_column(&[1]).unwrap_err(), "Unknown numeric column encoding: undefined");
    assert_eq!(decode_numeric_column(&[2, 1, 0, 0]).unwrap_err(), "Offset is outside the bounds of the DataView");
}

#[test]
fn dictionary_and_i64_columns_decode() {
    assert_eq!(decode_dictionary_column(&[3, 3, 2, 5, 4, 1, 0x20]).unwrap(), [5, 5, 9]);
    assert_eq!(decode_dictionary_column(&[0, 3, 0, 0]).unwrap(), Vec::<u32>::new());
    assert_eq!(decode_dictionary_column(&[1, 3, 1, 0xac, 0x02, 0]).unwrap(), [300]);
    assert_eq!(decode_dictionary_column(&[1, 2]).unwrap_err(), "Expected a dictionary column, got encoding 2");
    let mut i64s = vec![3, 0, 0, 0];
    for v in [1i64, -1, i64::MIN] {
        i64s.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(decode_i64_column(&i64s).unwrap(), ["1", "-1", "-9223372036854775808"]);
    assert_eq!(decode_i64_column(&[1, 0]).unwrap_err(), "Truncated I64 column count");
    assert_eq!(decode_i64_column(&[1, 0, 0, 0, 5]).unwrap_err(), "Invalid I64 column length");
}

#[test]
fn front_coded_walk_keeps_utf16_prefixes() {
    // "ab", "abc" (shared 2, suffix "c"), "b" (shared 0)
    let bytes = [0, 2, b'a', b'b', 2, 1, b'c', 0, 1, b'b'];
    let mut seen = Vec::new();
    front_coded_entries(&bytes, 3, |rank, value| seen.push((rank, String::from_utf16_lossy(value))));
    assert_eq!(seen, [(0, "ab".to_string()), (1, "abc".to_string()), (2, "b".to_string())]);
    // a walk past the end reads zeros: empty values, like TypeScript's undefined bytes
    let mut tail = Vec::new();
    front_coded_entries(&bytes[..2], 2, |_, value| tail.push(value.len()));
    assert_eq!(tail, [0, 0]);
}

struct Col {
    name: &'static str,
    field_type: &'static str,
    is_key: bool,
    payload: Vec<u8>,
    present: Option<Vec<u8>>,
}

struct Built {
    bytes: Vec<u8>,
    identity: DbCacheIdentity,
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// A WDBC file by hand: the compact metadata of `encodeVanillaDbCacheMeta` and the layout of the format docs.
fn assemble(pool_values: &[&str], tables: Vec<(&str, usize, Vec<Col>)>) -> Built {
    let mut sorted: Vec<Vec<u16>> = pool_values.iter().map(|s| units(s)).collect();
    sorted.sort();
    sorted.dedup();
    let block = build_front_coded_block(&sorted);
    let checkpoints = checkpoint_bytes(&block.checkpoints);
    let mut payload = block.bytes.clone();
    payload.extend_from_slice(&checkpoints);
    let chunk_checksums: Vec<u32> = block
        .checkpoints
        .iter()
        .enumerate()
        .map(|(i, start)| {
            let end = block.checkpoints.get(i + 1).map(|e| *e as usize).unwrap_or(block.bytes.len());
            checksum_bytes(&block.bytes[*start as usize..end])
        })
        .collect();

    let mut field_types: Vec<&str> = Vec::new();
    let mut table_json = Vec::new();
    for (path, rows, columns) in &tables {
        let mut column_json = Vec::new();
        for column in columns {
            let index = field_types.iter().position(|f| *f == column.field_type).unwrap_or_else(|| {
                field_types.push(column.field_type);
                field_types.len() - 1
            });
            payload.extend_from_slice(&column.payload);
            let mut entry = vec![
                json!(column.name),
                json!(index),
                json!(column.payload.len()),
                json!(checksum_bytes(&column.payload)),
                json!(u32::from(column.is_key) | if column.present.is_some() { 2 } else { 0 }),
            ];
            if let Some(present) = &column.present {
                payload.extend_from_slice(present);
                entry.push(json!(present.len()));
                entry.push(json!(checksum_bytes(present)));
            }
            if matches!(column.field_type, "StringU8" | "StringU16" | "OptionalStringU8") {
                while entry.len() < 7 {
                    entry.push(json!(0));
                }
                entry.push(json!(checksum_bytes(&column.payload[..column.payload.len().min(2048)])));
            }
            column_json.push(serde_json::Value::Array(entry));
        }
        table_json.push(json!([path, rows, 1, null, null, column_json]));
    }
    let identity = DbCacheIdentity {
        game: "wh3".into(),
        db_pack_path: "K:\\game\\db.pack".into(),
        db_pack_size: 123.0,
        db_pack_mtime_ms: 456.5,
        db_pack_mtime_ns: Some("456500000".into()),
        db_pack_ctime_ns: None,
        db_pack_dev: None,
        db_pack_ino: None,
        schema_hash: "abc".into(),
        source_format: Some("packCore-exact".into()),
        decoder_revision: Some("packCore-db-v2".into()),
    };
    let meta = json!({
        "game": "wh3", "dbPackPath": "K:\\game\\db.pack", "dbPackSize": 123, "dbPackMtimeMs": 456.5,
        "dbPackMtimeNs": "456500000", "schemaHash": "abc", "sourceFormat": "packCore-exact",
        "decoderRevision": "packCore-db-v2", "payloadBytes": payload.len(), "fieldTypes": field_types,
        "pool": [block.bytes.len(), sorted.len(), checkpoints.len(), checksum_bytes(&block.bytes), checksum_bytes(&checkpoints), chunk_checksums],
        "tables": table_json,
    });
    let meta_block = gzip(meta.to_string().as_bytes());
    let mut bytes = b"WDBC".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&(meta_block.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&meta_block);
    bytes.extend_from_slice(&payload);
    Built { bytes, identity }
}

fn dictionary(pool_values: &[&str], per_row: &[&str]) -> Vec<u8> {
    let mut sorted: Vec<Vec<u16>> = pool_values.iter().map(|s| units(s)).collect();
    sorted.sort();
    sorted.dedup();
    let ids: Vec<u32> = per_row.iter().map(|v| sorted.iter().position(|s| *s == units(v)).unwrap() as u32).collect();
    encode_dictionary_column(&ids)
}

const POOL: [&str; 4] = ["", "a", "b\u{1F600}", "\u{FF61}"];

fn sample() -> Built {
    let key = dictionary(&POOL, &["a", "b\u{1F600}", ""]);
    let opt = dictionary(&POOL, &["a", "", "\u{FF61}"]);
    assemble(
        &POOL,
        vec![(
            "db\\sample_tables\\data__",
            3,
            vec![
                Col { name: "key", field_type: "StringU8", is_key: true, payload: key, present: None },
                Col {
                    name: "opt",
                    field_type: "OptionalStringU8",
                    is_key: false,
                    payload: opt,
                    present: Some(encode_numeric_column(&[1.0, 0.0, 1.0])),
                },
                Col {
                    name: "flag",
                    field_type: "Boolean",
                    is_key: false,
                    payload: encode_numeric_column(&[1.0, 0.0, 1.0]),
                    present: None,
                },
                Col {
                    name: "n",
                    field_type: "F32",
                    is_key: false,
                    payload: encode_numeric_column(&[f64::from(0.1f32), -0.0, 2.5]),
                    present: None,
                },
                Col {
                    name: "big",
                    field_type: "I64",
                    is_key: false,
                    payload: encode_i64_column(&[i64::MIN, 0, i64::MAX]),
                    present: None,
                },
            ],
        )],
    )
}

fn open(built: &Built) -> VanillaDbCache {
    VanillaDbCache::open_bytes(built.bytes.clone(), Some(&built.identity), DEFAULT_DECODED_CACHE_BYTES).expect("opens")
}

#[test]
fn reads_typed_rows_columns_and_pool() {
    let built = sample();
    let cache = open(&built);
    assert_eq!(cache.table_paths(), ["db\\sample_tables\\data__"]);
    // path matching is normalised
    let meta = cache.table_meta("DB/SAMPLE_tables/data__").expect("table");
    assert_eq!(meta.db_name, "sample_tables");
    assert!(meta.columns[0].is_key && !meta.columns[1].is_key);

    let table = cache.typed_table("db\\sample_tables\\data__").unwrap().unwrap();
    assert_eq!(table.row_count, 3);
    let names: Vec<&str> = table.columns.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["key", "opt", "flag", "n", "big"]);
    match &table.columns[0].1 {
        TypedColumn::Strings(v) => assert_eq!(v, &["a", "b\u{1F600}", ""]),
        _ => panic!("key"),
    }
    match &table.columns[1].1 {
        TypedColumn::OptionalStrings(v, present) => {
            assert_eq!(v, &["a", "", "\u{FF61}"]);
            assert_eq!(present, &[true, false, true]);
        }
        _ => panic!("opt"),
    }
    match &table.columns[2].1 {
        TypedColumn::Booleans(v) => assert_eq!(v, &[true, false, true]),
        _ => panic!("flag"),
    }
    match &table.columns[3].1 {
        TypedColumn::Numbers(v) => {
            // f32 widened, not 0.1
            assert_eq!(v[0], f64::from(0.1f32));
            assert!(v[1] == 0.0 && v[1].is_sign_negative());
        }
        _ => panic!("n"),
    }
    match &table.columns[4].1 {
        TypedColumn::I64(v) => assert_eq!(v, &["-9223372036854775808", "0", "9223372036854775807"]),
        _ => panic!("big"),
    }

    assert_eq!(cache.column_strings("db\\sample_tables\\data__", "key").unwrap().unwrap(), ["a", "b\u{1F600}", ""]);
    assert!(cache.column_strings("db\\sample_tables\\data__", "flag").unwrap().is_none());
    assert!(cache.column_numbers("db\\sample_tables\\data__", "key").unwrap().is_none());
    assert!(cache.column_numbers("db\\sample_tables\\data__", "nope").unwrap().is_none());
    assert!(cache.typed_table("db\\none\\data__").unwrap().is_none());
    assert_eq!(cache.column_numbers("db\\sample_tables\\data__", "big").unwrap().unwrap()[0], -9223372036854775808.0);
    assert_eq!(cache.column_i64_strings("db\\sample_tables\\data__", "big").unwrap().unwrap()[2], "9223372036854775807");

    // UTF-16 order: U+FF61 sorts before the astral character
    let mut pool = Vec::new();
    cache.for_each_pool_value(|value, id| {
        pool.push((id, value.to_string()));
        true
    })
    .unwrap();
    assert_eq!(pool, [(0, "".to_string()), (1, "a".to_string()), (2, "b\u{1F600}".to_string()), (3, "\u{FF61}".to_string())]);
    assert_eq!(cache.resolve_pool_value(2).unwrap().as_deref(), Some("b\u{1F600}"));
    assert_eq!(cache.resolve_pool_value(4).unwrap(), None);
    assert!(cache.stats().bytes_read > 0);
}

#[test]
fn per_row_pool_ids_of_string_columns() {
    let built = sample();
    let cache = open(&built);
    let path = "db\\sample_tables\\data__";
    // pool: "" = 0, "a" = 1, "b<astral>" = 2, U+FF61 = 3
    assert_eq!(*cache.column_pool_ids_per_row(path, "key").unwrap().unwrap(), [1, 2, 0]);
    assert_eq!(*cache.column_pool_ids_per_row(path, "opt").unwrap().unwrap(), [1, 0, 3]);
    assert!(cache.column_pool_ids_per_row(path, "flag").unwrap().is_none());
    assert!(cache.column_pool_ids_per_row(path, "nope").unwrap().is_none());
    assert!(cache.column_pool_ids_per_row("db\\none\\data__", "key").unwrap().is_none());
}

#[test]
fn pool_search_walks_the_pool_then_columns_in_order() {
    let built = sample();
    let cache = open(&built);
    let path = "db\\sample_tables\\data__";
    // "a" is pool id 1 and appears in `key` row 0 and `opt` row 0; columns are walked in meta order (key, then opt)
    let found = cache.search_pool(|v| v == "a", 10.0, || false).unwrap();
    let cells: Vec<_> = found.matches.iter().map(|m| (m.column_name.as_str(), m.row_index, m.value.as_str())).collect();
    assert_eq!(cells, [("key", 0, "a"), ("opt", 0, "a")]);
    assert!(!found.truncated && !found.canceled);
    assert!(found.matches.iter().all(|m| m.packed_file_path == path));
    // the empty string is id 0: key row 2 and opt row 1 (an absent optional string is stored as the empty string)
    let found = cache.search_pool(|v| v.is_empty(), 10.0, || false).unwrap();
    let cells: Vec<_> = found.matches.iter().map(|m| (m.column_name.as_str(), m.row_index)).collect();
    assert_eq!(cells, [("key", 2), ("opt", 1)]);
    // truncated as soon as the count reaches the limit, with no look ahead (exactly two matches, limit two)
    let found = cache.search_pool(|v| v == "a", 2.0, || false).unwrap();
    assert_eq!((found.matches.len(), found.truncated), (2, true));
    let found = cache.search_pool(|v| v == "a", 3.0, || false).unwrap();
    assert_eq!((found.matches.len(), found.truncated), (2, false));
    // nothing matches
    let found = cache.search_pool(|v| v == "zzz", 10.0, || false).unwrap();
    assert!(found.matches.is_empty() && !found.truncated && !found.canceled);
    // cancelled on the first poll
    let found = cache.search_pool(|_| true, 10.0, || true).unwrap();
    assert!(found.canceled && found.matches.is_empty());
    // a limit of 0 still keeps the first match, then reports truncated
    let found = cache.search_pool(|v| v == "a", 0.0, || false).unwrap();
    assert_eq!((found.matches.len(), found.truncated), (1, true));
}

#[test]
fn identity_and_header_misses() {
    let built = sample();
    let mut other = built.identity.clone();
    other.schema_hash = "changed".into();
    assert!(matches!(
        VanillaDbCache::open_bytes(built.bytes.clone(), Some(&other), 1 << 20),
        Err(OpenFailure::Miss(_))
    ));
    assert!(VanillaDbCache::open_bytes(built.bytes.clone(), None, 1 << 20).is_ok());
    for bytes in [vec![], vec![0u8; 64], b"not a cache at all".to_vec(), built.bytes[..built.bytes.len() - 1].to_vec()] {
        assert!(matches!(VanillaDbCache::open_bytes(bytes, None, 1 << 20), Err(OpenFailure::Miss(_))));
    }
    let mut old = built.bytes.clone();
    old[4] = 3;
    assert!(matches!(VanillaDbCache::open_bytes(old, None, 1 << 20), Err(OpenFailure::Miss(_))));
}

#[test]
fn a_flipped_column_byte_is_an_integrity_error_naming_the_block() {
    let built = sample();
    let cache = open(&built);
    let meta = cache.meta().clone();
    let column = &meta.tables[0].columns[3];
    let header_len = u32::from_le_bytes(built.bytes[8..12].try_into().unwrap()) as usize;
    let mut bytes = built.bytes.clone();
    bytes[12 + header_len + column.offset as usize] ^= 0x55;
    let cache = VanillaDbCache::open_bytes(bytes, None, 1 << 20).expect("opens: blocks are read lazily");
    let error = cache.column_numbers("db\\sample_tables\\data__", "n").unwrap_err();
    assert_eq!(error, ReadError::Integrity("db\\sample_tables\\data__:n".into()));
    assert_eq!(error.message(), "vanilla DB cache block failed its checksum: db\\sample_tables\\data__:n");
    // untouched columns still read
    assert!(cache.column_strings("db\\sample_tables\\data__", "key").is_ok());
    assert!(matches!(cache.typed_table("db\\sample_tables\\data__"), Err(ReadError::Integrity(_))));
}

#[test]
fn a_flipped_checkpoint_byte_is_a_miss_but_a_pool_chunk_is_integrity() {
    let built = sample();
    let meta = open(&built).meta().clone();
    let header_len = u32::from_le_bytes(built.bytes[8..12].try_into().unwrap()) as usize;
    let payload = 12 + header_len;
    let mut bytes = built.bytes.clone();
    bytes[payload + meta.pool.checkpoints_offset as usize] ^= 1;
    assert!(matches!(VanillaDbCache::open_bytes(bytes, None, 1 << 20), Err(OpenFailure::Miss(_))));

    let mut bytes = built.bytes.clone();
    bytes[payload + meta.pool.offset as usize] ^= 1;
    let cache = VanillaDbCache::open_bytes(bytes, None, 1 << 20).unwrap();
    assert_eq!(cache.resolve_pool_value(0).unwrap_err(), ReadError::Integrity("string pool chunk 0".into()));
}

#[test]
fn typed_rows_reject_what_typescript_rejects() {
    let nan = f64::from_bits(0x7ff8_0000_0000_0000);
    let build = |field_type: &'static str, values: &[f64]| {
        assemble(
            &[""],
            vec![("db\\bad_tables\\data__", values.len(), vec![Col {
                name: "v",
                field_type,
                is_key: false,
                payload: encode_numeric_column(values),
                present: None,
            }])],
        )
    };
    let cache = open(&build("F64", &[1.0, nan]));
    assert_eq!(
        cache.typed_table("db\\bad_tables\\data__").err().map(|e| e.message()).unwrap(),
        "Non-finite numeric value NaN in column v"
    );
    // the legacy numeric API still serves the NaN
    assert!(cache.column_numbers("db\\bad_tables\\data__", "v").unwrap().unwrap()[1].is_nan());
    let cache = open(&build("F64", &[f64::INFINITY]));
    assert_eq!(
        cache.typed_table("db\\bad_tables\\data__").err().map(|e| e.message()).unwrap(),
        "Non-finite numeric value Infinity in column v"
    );
    let cache = open(&build("Boolean", &[7.0]));
    assert_eq!(
        cache.typed_table("db\\bad_tables\\data__").err().map(|e| e.message()).unwrap(),
        "Invalid Boolean value 7 in column v"
    );
    // row count drift: the table says 2 rows, the column holds 1
    let drift = assemble(
        &[""],
        vec![("db\\drift_tables\\data__", 2, vec![Col {
            name: "v",
            field_type: "I32",
            is_key: false,
            payload: encode_numeric_column(&[1.0]),
            present: None,
        }])],
    );
    assert_eq!(
        open(&drift).typed_table("db\\drift_tables\\data__").err().map(|e| e.message()).unwrap(),
        "Numeric column v has 1 rows; expected 2"
    );
}

#[test]
fn a_decoded_byte_cap_keeps_answers_correct() {
    let built = sample();
    // 1 byte: nothing is retained, everything is re-read
    let cache = VanillaDbCache::open_bytes(built.bytes.clone(), Some(&built.identity), 1).unwrap();
    for _ in 0..2 {
        assert_eq!(cache.column_strings("db\\sample_tables\\data__", "key").unwrap().unwrap(), ["a", "b\u{1F600}", ""]);
    }
    assert_eq!(cache.stats().decoded_bytes, 0);
}

#[test]
fn duplicate_normalised_table_paths_are_a_miss() {
    let col = || vec![Col { name: "v", field_type: "I32", is_key: false, payload: encode_numeric_column(&[1.0]), present: None }];
    let built = assemble(&[""], vec![("db\\same_tables\\data__", 1, col()), ("DB/same_tables/data__", 1, col())]);
    assert!(matches!(VanillaDbCache::open_bytes(built.bytes, None, 1 << 20), Err(OpenFailure::Miss(_))));
}

#[test]
fn metadata_acceptance_matches_typescript() {
    let ok = r#"{"payloadBytes":0,"fieldTypes":[],"pool":[0,0,0,0,0,[]],"tables":[]}"#;
    assert!(decode_meta(ok).is_some());
    // missing pieces, a payload total that disagrees, non-integer checksums
    for bad in [
        "not json",
        "[]",
        r#"{"payloadBytes":0,"fieldTypes":[],"pool":[0,0,0,0,0,[]]}"#,
        r#"{"payloadBytes":1,"fieldTypes":[],"pool":[0,0,0,0,0,[]],"tables":[]}"#,
        r#"{"payloadBytes":0,"fieldTypes":[],"pool":[0,0,0,0.5,0,[]],"tables":[]}"#,
        r#"{"payloadBytes":0,"fieldTypes":[],"pool":[0,0,0,0,0,{}],"tables":[]}"#,
        r#"{"payloadBytes":3,"fieldTypes":["I32"],"pool":[0,0,0,0,0,[]],"tables":[["db\\a_tables\\d",1,1,null,null,[["c",0,3,1.5,0]]]]}"#,
    ] {
        assert!(decode_meta(bad).is_none(), "{bad}");
    }
    let one = r#"{"payloadBytes":3,"fieldTypes":["I32"],"pool":[0,0,0,0,0,[]],"tables":[["db\\a_tables\\d",1,1,7,"g",[["c",0,3,9,1]]]]}"#;
    let meta = decode_meta(one).unwrap();
    assert_eq!(meta.tables[0].db_name, "a_tables");
    assert_eq!(meta.tables[0].packed_file_version, Some(7.0));
    assert_eq!(meta.tables[0].guid.as_deref(), Some("g"));
    assert!(meta.tables[0].columns[0].is_key);
}
