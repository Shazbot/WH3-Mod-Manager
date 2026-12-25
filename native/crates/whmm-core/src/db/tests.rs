use proptest::prelude::*;

use super::*;

fn schema(types: &[FieldType]) -> DbVersion {
    DbVersion {
        version: 7,
        fields: types
            .iter()
            .enumerate()
            .map(|(i, t)| DbField { name: format!("f{i}"), field_type: t.clone(), is_key: i == 0, is_reference: None })
            .collect(),
    }
}

fn table_bytes(version: Option<i32>, flag: u8, rows: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    if let Some(v) = version {
        b.extend_from_slice(&[0xfc, 0xfd, 0xfe, 0xff]);
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(flag);
    b.extend_from_slice(&rows.to_le_bytes());
    b.extend_from_slice(body);
    b
}

fn msg<T: std::fmt::Debug>(r: Result<T, DbError>) -> String {
    r.expect_err("expected an error").0
}

#[test]
fn preamble_variants() {
    let guid = [0xfd, 0xfe, 0xfc, 0xff, 2, 0, b'a', b'b', b'c', 0xff];
    let mut buf = guid.to_vec();
    buf.extend_from_slice(&table_bytes(Some(3), 9, 2, &[]));
    let p = read_preamble(&buf).unwrap();
    assert_eq!(p.guid.as_deref(), Some("abc\u{fffd}"));
    assert_eq!(p.version, Some(3));
    assert_eq!(p.row_count, 2);
    assert_eq!(buf[p.bytes_len - 1], 9, "flag byte is kept in the preamble bytes");
    let plain = read_preamble(&table_bytes(None, 1, 0, &[])).unwrap();
    assert_eq!((plain.guid, plain.version, plain.bytes_len), (None, None, 1));
}

#[test]
fn preamble_errors() {
    assert_eq!(msg(read_preamble(&[1, 2, 3])), "Truncated DB preamble marker or table flag at 0: need 4 bytes, have 3");
    assert_eq!(msg(read_preamble(&[0xfd, 0xfe, 0xfc, 0xff, 1])), "Truncated DB GUID length at 4: need 2 bytes, have 1");
    assert_eq!(msg(read_preamble(&[0xfd, 0xfe, 0xfc, 0xff, 0xff, 0xff, 0, 0, 0, 0])), "Invalid negative DB GUID length -1");
    assert_eq!(msg(read_preamble(&[0xfd, 0xfe, 0xfc, 0xff, 3, 0, 1, 2])), "Truncated DB GUID data at 6: need 6 bytes, have 2");
    let mut dup = vec![0xfd, 0xfe, 0xfc, 0xff, 0, 0, 0xfd, 0xfe, 0xfc, 0xff, 0, 0];
    dup.extend_from_slice(&[1, 0, 0, 0, 0]);
    assert_eq!(msg(read_preamble(&dup)), "DB preamble contains duplicate GUID markers");
    let mut dupv = vec![0xfc, 0xfd, 0xfe, 0xff, 1, 0, 0, 0, 0xfc, 0xfd, 0xfe, 0xff, 1, 0, 0, 0];
    dupv.extend_from_slice(&[1, 0, 0, 0, 0]);
    assert_eq!(msg(read_preamble(&dupv)), "DB preamble contains duplicate version markers");
    assert_eq!(msg(read_preamble(&[0xfc, 0xfd, 0xfe, 0xff, 1, 2])), "Truncated DB version at 4: need 4 bytes, have 2");
    assert_eq!(msg(read_preamble(&[1, 0, 0, 0])), "Truncated DB row count at 1: need 4 bytes, have 3");
    assert_eq!(msg(read_preamble(&[1, 0xff, 0xff, 0xff, 0xff])), "Invalid negative DB row count -1");
}

#[test]
fn parse_errors() {
    let s = schema(&[FieldType::I32]);
    let mismatch = table_bytes(Some(3), 1, 0, &[]);
    assert_eq!(msg(parse_db_table(&mismatch, &s)), "DB table declares version 3, but explicit schema version 7 was provided");
    assert_eq!(
        msg(parse_db_table_ctx(&mismatch, &s, Some("wh3"))),
        "DB table declares version 3, but explicit schema version 7 was provided for wh3"
    );
    assert_eq!(msg(parse_db_table(&table_bytes(None, 1, 1, &[]), &schema(&[]))), "Cannot parse DB rows with an empty schema");
    assert!(parse_db_table(&table_bytes(None, 1, 0, &[]), &schema(&[])).is_ok());
    assert_eq!(msg(parse_db_table(&table_bytes(None, 1, 5, &[0; 19]), &s)), "DB row count 5 cannot fit in the remaining payload");
    assert!(parse_db_table(&table_bytes(None, 1, 5, &[0; 20]), &s).is_ok());
    let unknown = schema(&[FieldType::Unknown("Weird".into())]);
    assert_eq!(msg(parse_db_table(&table_bytes(None, 1, 1, &[0]), &unknown)), "Unsupported DB field type Weird");
}

#[test]
fn field_errors() {
    let one = |t: FieldType, body: &[u8]| parse_db_table(&table_bytes(None, 1, 1, body), &schema(&[t]));
    assert_eq!(msg(one(FieldType::Boolean, &[2])), "Invalid Boolean value 2 at 5");
    assert_eq!(msg(one(FieldType::OptionalStringU8, &[2])), "Invalid OptionalStringU8 flag 2 at 5");
    assert_eq!(msg(one(FieldType::StringU8, &[0xff, 0xff])), "Truncated StringU8 data at 7: need 65535 bytes, have 0");
    assert_eq!(msg(one(FieldType::StringU8, &[1, 0, 0xff])), "The encoded data was not valid for encoding utf-8");
    assert_eq!(msg(one(FieldType::OptionalStringU8, &[1, 5])), "Truncated StringU8 length at 6: need 2 bytes, have 1");
    assert_eq!(msg(one(FieldType::StringU16, &[3, 0, 1, 0])), "Truncated StringU16 data at 7: need 6 bytes, have 2");
    assert_eq!(msg(one(FieldType::StringU16, &[3])), "DB row count 1 cannot fit in the remaining payload");
    for (t, n) in [(FieldType::I16, 2), (FieldType::I32, 4), (FieldType::F32, 4), (FieldType::I64, 8), (FieldType::F64, 8), (FieldType::ColourRGB, 4)] {
        let name = t.name().to_string();
        // Pad so the row-count fit check passes and the field read itself fails.
        let r = parse_db_table(&table_bytes(None, 1, 0, &[]), &schema(&[t.clone()])).unwrap();
        assert!(r.rows.is_empty());
        let e = msg(parse_db_table(&table_bytes(None, 1, 1, &vec![0; n - 1]), &schema(&[t])));
        assert!(e.starts_with("DB row count 1 cannot fit") || e.starts_with(&format!("Truncated {name}")), "{e}");
    }
    // Unknown field after the fit check was skipped: truncation inside a fixed field.
    let two = schema(&[FieldType::StringU8, FieldType::I32]);
    assert_eq!(msg(parse_db_table(&table_bytes(None, 1, 1, &[2, 0, 97, 98, 1, 2, 3]), &two)), "Truncated I32 at 9: need 4 bytes, have 3");
}

#[test]
fn bom_and_values_kept() {
    let s = schema(&[FieldType::StringU8, FieldType::OptionalStringU8, FieldType::F32, FieldType::I64]);
    let mut body = vec![3, 0, 0xef, 0xbb, 0xbf, 1, 1, 0, b'x'];
    body.extend_from_slice(&f32::NAN.to_le_bytes());
    body.extend_from_slice(&i64::MIN.to_le_bytes());
    let t = parse_db_table(&table_bytes(None, 1, 1, &body), &s).unwrap();
    assert_eq!(t.rows[0][0].value, CellValue::StringU8("\u{feff}".into()));
    assert_eq!(t.rows[0][1].value, CellValue::OptionalStringU8(Some("x".into())));
    assert_eq!(t.rows[0][3].value, CellValue::I64(i64::MIN));
    assert!(matches!(t.rows[0][2].value, CellValue::F32(v) if v.is_nan()));
}

fn loc(rows: &[(&str, &str, u8)], flag: u8) -> Vec<u8> {
    let mut b = vec![0xff, 0xfe, b'L', b'O', b'C', flag, 1, 0, 0, 0];
    b.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (k, t, tip) in rows {
        for s in [k, t] {
            let u: Vec<u16> = s.encode_utf16().collect();
            b.extend_from_slice(&(u.len() as u16).to_le_bytes());
            u.iter().for_each(|x| b.extend_from_slice(&x.to_le_bytes()));
        }
        b.push(*tip);
    }
    b
}

#[test]
fn loc_parse_and_errors() {
    let buf = loc(&[("a", "b\u{1f600}", 1), ("", "", 0)], 0);
    let t = parse_loc_table(&buf).unwrap();
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.preamble.bytes_len, 10);
    assert_eq!(t.preamble.version, Some(1));
    assert_eq!(&buf[t.rows[0][0].range.clone()], &[1, 0, b'a', 0]);
    assert_eq!(t.trailing, buf.len()..buf.len());
    assert_eq!(msg(parse_loc_table(&buf[..13])), "Truncated LOC header at 0: need 14 bytes, have 13");
    let mut bad = buf.clone();
    bad[0] = 0;
    assert_eq!(msg(parse_loc_table(&bad)), "LOC header has no FF FE marker");
    let mut bad = buf.clone();
    bad[3] = b'X';
    assert_eq!(msg(parse_loc_table(&bad)), "LOC header marker is invalid");
    let mut hi = buf.clone();
    hi[2] |= 0x80; // ascii decoding drops the high bit
    assert!(parse_loc_table(&hi).is_ok());
    let mut bad = buf.clone();
    bad[6] = 2;
    assert_eq!(msg(parse_loc_table(&bad)), "Unsupported LOC version 2");
    // Errors inside rows report positions of the synthetic buffer, like TypeScript.
    let mut bad = buf.clone();
    bad[14] = 9;
    assert_eq!(msg(parse_loc_table(&bad)), "Truncated StringU16 data at 7: need 18 bytes, have 16");
}

#[test]
fn rewrite_and_patch() {
    let s = schema(&[FieldType::I32, FieldType::StringU8]);
    let buf = table_bytes(None, 1, 2, &[1, 0, 0, 0, 1, 0, b'a', 2, 0, 0, 0, 0, 0]);
    let mut buf = buf;
    buf.extend_from_slice(&[9, 9]);
    let t = parse_db_table(&buf, &s).unwrap();
    assert_eq!(&buf[t.trailing.clone()], &[9, 9]);
    let same: Vec<Vec<RowCell>> = t.rows.iter().map(|r| r.iter().map(|c| RowCell::Original(c.range.clone())).collect()).collect();
    assert_eq!(rewrite_rows(&buf, &t, &s, &same).unwrap(), buf);
    assert_eq!(patch_cells(&buf, &t, &s, &[]).unwrap(), buf);
    let p = |r: f64, f: f64, v| CellPatch { row_index: r, field_index: f, value: v };
    let out = patch_cells(&buf, &t, &s, &[p(1.0, 1.0, CellValue::StringU8("zz".into()))]).unwrap();
    assert_eq!(&out[out.len() - 6..], &[2, 0, b'z', b'z', 9, 9]);
    assert_eq!(msg(patch_cells(&buf, &t, &s, &[p(2.0, 0.0, CellValue::I32(0))])), "DB row index 2 is outside the parsed table");
    assert_eq!(msg(patch_cells(&buf, &t, &s, &[p(0.5, 0.0, CellValue::I32(0))])), "DB row index 0.5 is outside the parsed table");
    assert_eq!(msg(patch_cells(&buf, &t, &s, &[p(0.0, -1.0, CellValue::I32(0))])), "DB field index -1 is outside the parsed schema");
    assert_eq!(
        msg(patch_cells(&buf, &t, &s, &[p(0.0, 0.0, CellValue::I32(0)), p(0.0, 0.0, CellValue::I32(1))])),
        "Duplicate DB cell patch for 0:0"
    );
    // Row topology: dropping a row rewrites the count, a short row errors.
    let one = vec![same[0].clone()];
    let out = rewrite_rows(&buf, &t, &s, &one).unwrap();
    assert_eq!(&out[1..5], &1u32.to_le_bytes());
    assert_eq!(msg(rewrite_rows(&buf, &t, &s, &[vec![RowCell::Original(0..1)]])), "Row 0 has 1 cells; schema requires 2");
    assert_eq!(
        msg(rewrite_rows(&buf, &t, &s, &[vec![RowCell::Value(CellValue::I32(1)), RowCell::Value(CellValue::StringU8("a".repeat(70000)))]])),
        "StringU8 value is too long: 70000 bytes"
    );
    let long = CellValue::StringU16(vec![0; 70000]);
    let mut o = Vec::new();
    assert_eq!(msg(serialize_cell(&FieldType::StringU16, &long, &mut o)), "StringU16 value is too long: 70000");
    assert_eq!(msg(serialize_cell(&FieldType::I32, &CellValue::I16(1), &mut o)), "Value does not match DB field type I32");
    assert!(rewrite_rows(&buf, &t, &s, &[vec![RowCell::Original(0..9999), RowCell::Original(0..1)]]).is_err());
}

#[test]
fn schema_selection_and_order() {
    let json = br#"{"definitions":{"b_tables":[{"version":1,"fields":[],"x":1},{"version":3,"fields":[{"name":"a","field_type":"I32","is_key":true,"extra":5}]},{"version":0,"fields":[]}],
        "a_tables":[],"b_tables":[{"version":2,"fields":[]},{"version":0,"fields":[{"name":"z","field_type":"Weird"}]},{"version":2,"fields":[]}]},"other":1}"#;
    let s = Schema::from_json_bytes(json).unwrap();
    assert_eq!(s.table_names(), ["b_tables", "a_tables"]);
    let v: Vec<i32> = s.versions("b_tables").unwrap().iter().map(|v| v.version).collect();
    assert_eq!(v, [2, 2, 0], "duplicate key keeps first position, last value; sorted descending");
    assert_eq!(s.select_version("b_tables", None).unwrap().fields[0].name, "z");
    assert_eq!(s.select_version("b_tables", Some(2)).unwrap().version, 2);
    assert!(s.select_version("b_tables", Some(5)).is_none());
    assert!(s.select_version("a_tables", None).is_none());
    assert!(s.select_version("nope", None).is_none());
    assert_eq!(selection_error(&s, "b_tables", Some(5)).0, "No exact supported schema version 5 exists for table b_tables");
    assert_eq!(selection_error(&s, "a_tables", None).0, "No bundled schema exists for table a_tables");
    assert!(Schema::from_json_bytes(b"{}").unwrap().table_names().is_empty());
    assert!(Schema::from_json_bytes(b"nope").is_err());
}

#[test]
fn parse_with_schema_errors() {
    let s = Schema::from_json_bytes(br#"{"definitions":{"t_tables":[{"version":1,"fields":[{"name":"a","field_type":"I32","is_key":true}]},{"version":0,"fields":[]}]}}"#).unwrap();
    let e = |buf: &[u8], table: &str| parse_with_schema(buf, &s, table, None, Some("db\\t_tables\\x")).unwrap_err().0;
    assert_eq!(e(&[], "missing"), "No bundled schema exists for table missing");
    assert_eq!(e(&[1], "t_tables"), "Invalid DB preamble db\\t_tables\\x: Truncated DB preamble marker or table flag at 0: need 4 bytes, have 1");
    assert_eq!(e(&table_bytes(Some(9), 1, 0, &[]), "t_tables"), "No exact supported schema version 9 exists for table t_tables");
    assert_eq!(e(&table_bytes(Some(1), 1, 1, &[]), "t_tables"), "Invalid DB table db\\t_tables\\x: DB row count 1 cannot fit in the remaining payload");
    assert!(parse_with_schema(&table_bytes(None, 1, 0, &[]), &s, "t_tables", None, None).is_ok());
    let empty = Schema::default();
    assert_eq!(parse_with_schema(&[], &empty, "t", None, None).unwrap_err().0, "Bundled WH3 DB schema is unavailable");
}

#[test]
fn json_encodings() {
    let s = schema(&[FieldType::StringU16, FieldType::F32, FieldType::I64, FieldType::OptionalStringU8]);
    let mut body = vec![2, 0, 0x00, 0xd8, 0x41, 0x00]; // lone high surrogate then 'A'
    body.extend_from_slice(&(-0.0f32).to_le_bytes());
    body.extend_from_slice(&i64::MAX.to_le_bytes());
    body.push(0);
    let buf = table_bytes(None, 1, 1, &body);
    let j: serde_json::Value = serde_json::from_str(&parse_db_table_to_json(&buf, &s).unwrap()).unwrap();
    let cells = &j["rows"][0]["cells"];
    assert_eq!(cells[0]["fields"][0]["val"]["u16"], serde_json::json!([0xd800, 0x41]));
    assert_eq!(cells[1]["fields"][0]["val"].as_f64().unwrap().to_bits(), (-0.0f64).to_bits());
    assert_eq!(cells[2]["fields"][0]["val"], "9223372036854775807");
    assert_eq!(j["preamble"]["bytes"], "AQ==");
    let patched = rewrite_db_table_patched(
        &buf,
        &s,
        r#"[{"rowIndex":0,"fieldIndex":0,"value":{"u16":[55296,66]}},{"rowIndex":0,"fieldIndex":1,"value":"NaN"}]"#,
    )
    .unwrap();
    assert_eq!(&patched[5..11], &[2, 0, 0x00, 0xd8, 0x42, 0x00]);
    assert_eq!(base64_str(b"abcd"), "YWJjZA==");
}

fn base64_str(b: &[u8]) -> String {
    let mut s = String::new();
    base64_encode(b, &mut s);
    s
}

#[derive(Debug, Clone)]
enum Gen {
    Bool(bool),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(u32),
    F64(u64),
    S8(String),
    Opt(Option<String>),
    S16(Vec<u16>),
}

fn type_strategy() -> impl Strategy<Value = FieldType> {
    prop::sample::select(vec![
        FieldType::Boolean,
        FieldType::OptionalStringU8,
        FieldType::StringU8,
        FieldType::F32,
        FieldType::I16,
        FieldType::I32,
        FieldType::I64,
        FieldType::F64,
        FieldType::ColourRGB,
        FieldType::StringU16,
    ])
}

fn value_strategy(t: &FieldType) -> BoxedStrategy<Gen> {
    match t {
        FieldType::Boolean => any::<bool>().prop_map(Gen::Bool).boxed(),
        FieldType::I16 => any::<i16>().prop_map(Gen::I16).boxed(),
        FieldType::I32 | FieldType::ColourRGB => any::<i32>().prop_map(Gen::I32).boxed(),
        FieldType::I64 => any::<i64>().prop_map(Gen::I64).boxed(),
        FieldType::F32 => any::<u32>().prop_map(Gen::F32).boxed(),
        FieldType::F64 => any::<u64>().prop_map(Gen::F64).boxed(),
        FieldType::StringU8 => any::<String>().prop_map(Gen::S8).boxed(),
        FieldType::OptionalStringU8 => prop::option::of(any::<String>()).prop_map(Gen::Opt).boxed(),
        FieldType::StringU16 => prop::collection::vec(any::<u16>(), 0..12).prop_map(Gen::S16).boxed(),
        FieldType::Unknown(_) => unreachable!(),
    }
}

fn to_value(g: &Gen) -> CellValue {
    match g {
        Gen::Bool(b) => CellValue::Boolean(u8::from(*b)),
        Gen::I16(v) => CellValue::I16(*v),
        Gen::I32(v) => CellValue::I32(*v),
        Gen::I64(v) => CellValue::I64(*v),
        Gen::F32(b) => CellValue::F32(f32::from_bits(*b)),
        Gen::F64(b) => CellValue::F64(f64::from_bits(*b)),
        Gen::S8(s) => CellValue::StringU8(s.clone()),
        Gen::Opt(s) => CellValue::OptionalStringU8(s.clone()),
        Gen::S16(u) => CellValue::StringU16(u.clone()),
    }
}

/// Bitwise equality, so NaN payloads and -0 count.
fn same(a: &CellValue, b: &CellValue) -> bool {
    match (a, b) {
        (CellValue::F32(x), CellValue::F32(y)) => x.to_bits() == y.to_bits(),
        (CellValue::F64(x), CellValue::F64(y)) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
}

proptest! {
    #[test]
    fn round_trip_generated_tables(
        (types, rows, version, flag, trailing) in prop::collection::vec(type_strategy(), 1..6).prop_flat_map(|types| {
            let row = types.iter().map(value_strategy).collect::<Vec<_>>();
            (
                Just(types),
                prop::collection::vec(row, 0..8),
                prop::option::of(0..20i32),
                any::<u8>(),
                prop::collection::vec(any::<u8>(), 0..4),
            )
        })
    ) {
        let s = DbVersion { version: version.unwrap_or(0), ..schema(&types) };
        let mut buf = Vec::new();
        if let Some(v) = version {
            buf.extend_from_slice(&[0xfc, 0xfd, 0xfe, 0xff]);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.push(flag);
        // A first byte equal to a marker prefix would be read as a marker; keep the flag out of that.
        prop_assume!(version.is_some() || ![0xfc, 0xfd].contains(&flag));
        buf.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        let mut expected = Vec::new();
        for row in &rows {
            let mut cells = Vec::new();
            for (t, g) in types.iter().zip(row) {
                let v = to_value(g);
                serialize_cell(t, &v, &mut buf).unwrap();
                cells.push(v);
            }
            expected.push(cells);
        }
        buf.extend_from_slice(&trailing);
        let table = parse_db_table(&buf, &s).unwrap();
        prop_assert_eq!(table.rows.len(), expected.len());
        for (row, exp) in table.rows.iter().zip(&expected) {
            for (cell, v) in row.iter().zip(exp) {
                prop_assert!(same(&cell.value, v));
            }
        }
        prop_assert_eq!(&buf[table.trailing.clone()], &trailing[..]);
        // Re-serialising every parsed value reproduces the input.
        let rows_again: Vec<Vec<RowCell>> = table.rows.iter().map(|r| r.iter().map(|c| RowCell::Value(c.value.clone())).collect()).collect();
        prop_assert_eq!(rewrite_rows(&buf, &table, &s, &rows_again).unwrap(), buf.clone());
        // The JSON is valid.
        serde_json::from_str::<serde_json::Value>(&parsed_table_to_json(&buf, &table, &s)).unwrap();
    }

    #[test]
    fn arbitrary_bytes_never_panic(buf in prop::collection::vec(any::<u8>(), 0..300), types in prop::collection::vec(type_strategy(), 0..5)) {
        let s = schema(&types);
        if let Ok(t) = parse_db_table(&buf, &s) {
            let _ = parsed_table_to_json(&buf, &t, &s);
            let _ = patch_cells(&buf, &t, &s, &[]);
        }
        let _ = read_preamble(&buf);
        let mut loc = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
        loc.extend_from_slice(&buf);
        if let Ok(t) = parse_loc_table(&loc) {
            let _ = parsed_table_to_json(&loc, &t, &loc_version());
        }
        let _ = parse_loc_table(&buf);
    }
}

// ---- S4a: from-scratch encoder and GUI parse ----

fn rows_of(types: &[FieldType], t: &ParsedTable) -> Vec<Vec<CellValue>> {
    let _ = types;
    t.rows.iter().map(|r| r.iter().map(|c| c.value.clone()).collect()).collect()
}

#[test]
fn encode_db_table_round_trips_every_type() {
    let types = [
        FieldType::Boolean,
        FieldType::I16,
        FieldType::I32,
        FieldType::I64,
        FieldType::F32,
        FieldType::F64,
        FieldType::StringU8,
        FieldType::OptionalStringU8,
        FieldType::OptionalStringU8,
        FieldType::StringU16,
        FieldType::ColourRGB,
    ];
    let s = schema(&types);
    let rows = vec![
        vec![
            CellValue::Boolean(1),
            CellValue::I16(-5),
            CellValue::I32(i32::MIN),
            CellValue::I64(i64::MAX),
            CellValue::F32(1.5),
            CellValue::F64(-0.25),
            CellValue::StringU8("h\u{e9}llo \u{4e16}\u{754c}".into()),
            CellValue::OptionalStringU8(None),
            CellValue::OptionalStringU8(Some("\u{feff}bom".into())),
            CellValue::StringU16("\u{4e16}x".encode_utf16().collect()),
            CellValue::I32(7),
        ],
        vec![
            CellValue::Boolean(0),
            CellValue::I16(0),
            CellValue::I32(0),
            CellValue::I64(-1),
            CellValue::F32(0.0),
            CellValue::F64(0.0),
            CellValue::StringU8(String::new()),
            CellValue::OptionalStringU8(Some(String::new())),
            CellValue::OptionalStringU8(None),
            CellValue::StringU16(vec![0xd800]),
            CellValue::I32(-1),
        ],
    ];
    for header in [
        DbHeader::default(),
        DbHeader { version: Some(7), ..DbHeader::default() },
        DbHeader { guid: Some("abc".encode_utf16().collect()), version: Some(7), table_flag: 1, preamble: None },
    ] {
        let bytes = encode_db_table(&header, &s, &rows).unwrap();
        let parsed = parse_db_table(&bytes, &s).unwrap();
        assert_eq!(rows_of(&types, &parsed), rows);
        assert_eq!(parsed.preamble.version, header.version);
        assert_eq!(parsed.preamble.row_count, 2);
        assert!(parsed.trailing.is_empty());
        let again = encode_db_table(&DbHeader { preamble: Some(bytes[..parsed.preamble.bytes_len].to_vec()), ..DbHeader::default() }, &s, &rows).unwrap();
        assert_eq!(again, bytes);
    }
    // Layout of the plain header: version marker, version, flag 1, row count.
    let bytes = encode_db_table(&DbHeader { version: Some(7), ..DbHeader::default() }, &schema(&[FieldType::I32]), &[vec![CellValue::I32(9)]]).unwrap();
    assert_eq!(bytes, [0xfc, 0xfd, 0xfe, 0xff, 7, 0, 0, 0, 1, 1, 0, 0, 0, 9, 0, 0, 0]);
    // A GUID is the marker, the UTF-16 unit count and the units.
    let g = encode_db_table(&DbHeader { guid: Some(vec![0x41]), ..DbHeader::default() }, &schema(&[]), &[]).unwrap();
    assert_eq!(g, [0xfd, 0xfe, 0xfc, 0xff, 1, 0, 0x41, 0, 1, 0, 0, 0, 0]);
}

#[test]
fn encode_db_table_errors() {
    let s = schema(&[FieldType::I32, FieldType::StringU8]);
    assert_eq!(msg(encode_db_table(&DbHeader::default(), &s, &[vec![CellValue::I32(1)]])), "Row 0 has 1 fields; schema requires 2");
    assert_eq!(msg(encode_db_table(&DbHeader::default(), &schema(&[]), &[vec![]])), "Cannot serialize rows with an empty schema");
    // The length is in UTF-8 bytes: 32768 two-byte chars do not fit, 65535 ASCII bytes do.
    let wide = CellValue::StringU8("\u{e9}".repeat(32768));
    assert_eq!(msg(encode_db_table(&DbHeader::default(), &s, &[vec![CellValue::I32(1), wide]])), "StringU8 value is too long: 65536 bytes");
    let ok = CellValue::StringU8("a".repeat(65535));
    assert!(encode_db_table(&DbHeader::default(), &s, &[vec![CellValue::I32(1), ok]]).is_ok());
    let opt = schema(&[FieldType::OptionalStringU8]);
    assert_eq!(
        msg(encode_db_table(&DbHeader::default(), &opt, &[vec![CellValue::OptionalStringU8(Some("a".repeat(65536)))]])),
        "OptionalStringU8 value is too long: 65536 bytes"
    );
    assert_eq!(
        msg(encode_db_table(&DbHeader::default(), &s, &[vec![CellValue::I16(1), CellValue::StringU8(String::new())]])),
        "Value does not match DB field type I32"
    );
}

#[test]
fn encode_loc_table_round_trips() {
    let rows = vec![
        vec![CellValue::StringU16("key_a".encode_utf16().collect()), CellValue::StringU16("T\u{e4}xt \u{1f600}".encode_utf16().collect()), CellValue::Boolean(1)],
        vec![CellValue::StringU16(vec![]), CellValue::StringU16(vec![0xdc00]), CellValue::Boolean(0)],
    ];
    let bytes = encode_loc_table(&rows).unwrap();
    assert_eq!(&bytes[..14], &[0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00, 1, 0, 0, 0, 2, 0, 0, 0]);
    let parsed = parse_loc_table(&bytes).unwrap();
    assert_eq!(rows_of(&[], &parsed), rows);
    assert_eq!(parsed.preamble.row_count, 2);
    assert_eq!(encode_loc_table(&[]).unwrap(), [0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(reencode_loc_table_gui(&bytes).unwrap(), bytes);
}

#[test]
fn gui_parse_falls_back_to_latin1_and_keeps_original_bytes() {
    let s = schema(&[FieldType::StringU8, FieldType::Boolean]);
    // "caf\xe9" is invalid UTF-8; the second row holds a Boolean byte of 2 (strict rejects it).
    let body = [4, 0, b'c', b'a', b'f', 0xe9, 1, 3, 0, 0xe4, 0xb8, 0x96, 2];
    let buf = table_bytes(None, 1, 2, &body);
    assert_eq!(msg(parse_db_table(&buf, &s)), "The encoded data was not valid for encoding utf-8");
    let t = parse_db_table_gui(&buf, &s).unwrap();
    assert_eq!(t.rows[0][0].value, CellValue::StringU8("caf\u{e9}".into()));
    assert_eq!(t.rows[1][0].value, CellValue::StringU8("\u{4e16}".into()));
    assert_eq!(t.rows[1][1].value, CellValue::Boolean(2));
    // Untouched cells keep their bytes through rewrite_rows; re-encoding the Latin-1 text writes UTF-8.
    let originals: Vec<Vec<RowCell>> = t.rows.iter().map(|r| r.iter().map(|c| RowCell::Original(c.range.clone())).collect()).collect();
    assert_eq!(rewrite_rows(&buf, &t, &s, &originals).unwrap(), buf);
    let re = reencode_db_table_gui(&buf, &s).unwrap();
    assert_ne!(re, buf);
    assert_eq!(&re[5..5 + 7], &[5, 0, b'c', b'a', b'f', 0xc3, 0xa9]);
    assert_eq!(decode_legacy_gui_string_u8(&[0xff, 0xfe]), "\u{ff}\u{fe}");
    assert_eq!(decode_legacy_gui_string_u8(&[0xef, 0xbb, 0xbf, b'a']), "\u{feff}a");
}

/// The cases of `test/stringU8Encoding.node.test.ts` the tests above do not cover.
#[test]
fn string_u8_cells_round_trip_byte_identically_and_encode_utf8() {
    let text = "caf\u{e9} \u{fc}n\u{ef} \u{65e5}\u{672c}";
    let cell = |bytes: &[u8]| [&[bytes.len() as u8, 0][..], bytes].concat();
    for (ty, bytes) in [
        (FieldType::StringU8, cell(text.as_bytes())),
        (FieldType::OptionalStringU8, [vec![1], cell(text.as_bytes())].concat()),
        (FieldType::StringU8, cell(b"plain_key")),
        (FieldType::OptionalStringU8, vec![0]),
    ] {
        let (value, next) = parse_field_mode(&bytes, 0, &ty, ParseMode::Gui).unwrap();
        assert_eq!(next, bytes.len());
        let mut out = Vec::new();
        serialize_cell(&ty, &value, &mut out).unwrap();
        assert_eq!(out, bytes, "{value:?}");
    }
    let mut out = Vec::new();
    serialize_cell(&FieldType::StringU8, &CellValue::StringU8("\u{e9}".into()), &mut out).unwrap();
    assert_eq!(out, [2, 0, 0xc3, 0xa9]);
}

#[test]
fn encode_json_bridge() {
    let json = r#"{"schema":{"version":3,"fields":[{"name":"a","field_type":"I32","is_key":true},{"name":"b","field_type":"OptionalStringU8","is_key":false}]},
        "rows":[[5,"x"],[6,null]],"version":3,"guid":"g"}"#;
    let bytes = encode_db_table_json(json).unwrap();
    let s = schema(&[FieldType::I32, FieldType::OptionalStringU8]);
    let mut s3 = s.clone();
    s3.version = 3;
    let t = parse_db_table(&bytes, &s3).unwrap();
    assert_eq!(t.preamble.version, Some(3));
    assert_eq!(t.rows.len(), 2);
    assert_eq!(base64_decode("AQID").unwrap(), [1, 2, 3]);
    let loc = encode_loc_table_json(r#"{"rows":[["k","v",1]]}"#).unwrap();
    assert_eq!(parse_loc_table(&loc).unwrap().rows.len(), 1);
}

// ---- GUI partial parse (S4b-1) ----

#[test]
fn gui_partial_keeps_complete_rows_and_reports_the_failing_cell() {
    let s = schema(&[FieldType::I32, FieldType::StringU8]);
    // two complete rows, a third with its string cut short
    let mut body = Vec::new();
    for (n, text) in [(1i32, "a"), (2, "bc")] {
        body.extend_from_slice(&n.to_le_bytes());
        body.extend_from_slice(&(text.len() as u16).to_le_bytes());
        body.extend_from_slice(text.as_bytes());
    }
    body.extend_from_slice(&3i32.to_le_bytes());
    body.extend_from_slice(&5u16.to_le_bytes());
    body.extend_from_slice(b"xy");
    let buf = table_bytes(Some(7), 1, 4, &body);
    let partial = parse_db_table_gui_partial(&buf, &s).unwrap();
    assert_eq!(partial.table.rows.len(), 2);
    assert_eq!(partial.table.rows[1][1].value, CellValue::StringU8("bc".into()));
    assert!(partial.error.unwrap().0.contains("Truncated StringU8 data"));
    assert_eq!(partial.partial_row.len(), 1);
    assert_eq!(partial.partial_row[0].value, CellValue::I32(3));
    // the strict GUI parse fails the whole table
    assert!(parse_db_table_gui(&buf, &s).is_err());
    // trailing starts after the last complete row
    assert_eq!(partial.table.trailing.start, buf.len() - 4 - 2 - 2);
}

#[test]
fn gui_partial_complete_table_has_no_error_and_matches_the_gui_parse() {
    let s = schema(&[FieldType::Boolean, FieldType::OptionalStringU8, FieldType::I64]);
    let mut body = Vec::new();
    body.extend_from_slice(&[1, 0]);
    body.extend_from_slice(&5i64.to_le_bytes());
    body.extend_from_slice(&[0, 1, 2, 0, b'h', b'i']);
    body.extend_from_slice(&(-7i64).to_le_bytes());
    let buf = table_bytes(None, 0, 2, &body);
    let partial = parse_db_table_gui_partial(&buf, &s).unwrap();
    let full = parse_db_table_gui(&buf, &s).unwrap();
    assert!(partial.error.is_none());
    assert_eq!(partial.table, full);
}

#[test]
fn gui_partial_keeps_an_optional_flag_above_one_raw() {
    let s = schema(&[FieldType::OptionalStringU8, FieldType::I16]);
    let buf = table_bytes(None, 0, 1, &[7, 9, 0]);
    let partial = parse_db_table_gui_partial(&buf, &s).unwrap();
    assert!(partial.error.is_none());
    let row = &partial.table.rows[0];
    assert_eq!(row[0].value, CellValue::OptionalStringU8(None));
    assert_eq!(buf[row[0].range.start], 7);
    assert_eq!(row[1].value, CellValue::I16(9));
    assert!(parse_db_table_gui(&buf, &s).is_err());
}

#[test]
fn gui_partial_preamble_failure_is_an_error() {
    assert!(parse_db_table_gui_partial(&[1, 2], &schema(&[FieldType::I32])).is_err());
}

#[test]
fn loc_partial_follows_read_loc() {
    let mut buf = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 9, 0, 0, 0, 3, 0, 0, 0];
    for (k, t) in [("k1", "one"), ("k2", "two")] {
        for s in [k, t] {
            buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
            for u in s.encode_utf16() {
                buf.extend_from_slice(&u.to_le_bytes());
            }
        }
        buf.push(1);
    }
    // third row cut after its key
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&[b'z', 0]);
    let partial = parse_loc_table_gui_partial(&buf).unwrap();
    // the version field (9 here) is not checked, only the marker bytes are
    assert_eq!(partial.table.rows.len(), 2);
    assert!(partial.error.is_some());
    assert_eq!(partial.table.rows[1][1].value, CellValue::StringU16("two".encode_utf16().collect()));
    buf[0] = 0;
    assert!(parse_loc_table_gui_partial(&buf).is_err());
}

/// The edge cases of `test/packCore/dbCodec.native.node.test.ts` the tests above do not cover.
#[test]
fn strict_edge_values_of_both_codecs() {
    let one = |t: FieldType, body: &[u8]| parse_db_table(&table_bytes(None, 1, 1, body), &schema(&[t]));
    for bad in [&[0xff, 0xfe][..], &[0xe2, 0x82], &[0xed, 0xa0, 0x80], &[0xc0, 0x80], &[0xf4, 0x90, 0x80, 0x80], &[0x80]] {
        let cell = [&[bad.len() as u8, 0][..], bad].concat();
        for (ty, body) in [(FieldType::StringU8, cell.clone()), (FieldType::OptionalStringU8, [vec![1], cell.clone()].concat())] {
            assert_eq!(msg(one(ty, &body)), "The encoded data was not valid for encoding utf-8", "{bad:?}");
        }
    }
    assert_eq!(msg(one(FieldType::OptionalStringU8, &[255, 0, 0])), "Invalid OptionalStringU8 flag 255 at 5");
    assert_eq!(msg(one(FieldType::Boolean, &[255])), "Invalid Boolean value 255 at 5");
    // Every bit pattern of a number is kept through a rewrite, NaN payloads and -0 included.
    for (ty, body) in [
        (FieldType::F32, 0xffc0_0001u32.to_le_bytes().to_vec()),
        (FieldType::F32, (-0.0f32).to_le_bytes().to_vec()),
        (FieldType::F32, f32::NEG_INFINITY.to_le_bytes().to_vec()),
        (FieldType::F64, (-0.0f64).to_le_bytes().to_vec()),
        (FieldType::StringU16, vec![1, 0, 0x00, 0xd8]),
    ] {
        let buf = table_bytes(None, 1, 1, &body);
        let s = schema(&[ty]);
        let table = parse_db_table(&buf, &s).unwrap();
        let rows = vec![vec![RowCell::Value(table.rows[0][0].value.clone())]];
        assert_eq!(rewrite_rows(&buf, &table, &s, &rows).unwrap(), buf, "{body:?}");
    }

    // LOC: the failures not covered by `loc_parse_and_errors`, and patching one.
    let good = loc(&[("key", "text", 1), ("k2", "t2", 0)], 0);
    assert!(parse_loc_table(&good[..14]).is_err(), "rows are promised but missing");
    for (at, value) in [(10usize, -1i32), (10, 99_999)] {
        let mut bad = good.clone();
        bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(parse_loc_table(&bad).is_err(), "{value}");
    }
    let mut bad = good.clone();
    *bad.last_mut().unwrap() = 2;
    assert!(parse_loc_table(&bad).is_err(), "tooltip flag 2");
    let loc_schema = schema(&[FieldType::StringU16, FieldType::StringU16, FieldType::Boolean]);
    let table = parse_loc_table(&good).unwrap();
    assert_eq!(patch_cells(&good, &table, &loc_schema, &[]).unwrap(), good);
    let patch = |row_index: f64, field_index: f64, value| CellPatch { row_index, field_index, value };
    let out = patch_cells(&good, &table, &loc_schema, &[patch(1.0, 1.0, CellValue::StringU16(vec![0xd800, 0x41])), patch(0.0, 2.0, CellValue::Boolean(0))]).unwrap();
    let patched = parse_loc_table(&out).unwrap();
    assert_eq!(patched.rows[1][1].value, CellValue::StringU16(vec![0xd800, 0x41]));
    assert_eq!(patched.rows[0][2].value, CellValue::Boolean(0));
    assert_eq!(msg(patch_cells(&good, &table, &loc_schema, &[patch(9.0, 0.0, CellValue::StringU16(vec![]))])), "DB row index 9 is outside the parsed table");
}

#[test]
fn base64_edges() {
    use super::{base64_decode, base64_string};
    for (bytes, text) in [(&b""[..], ""), (b"M", "TQ=="), (b"Ma", "TWE="), (b"Man", "TWFu"), (&[0xfb, 0xff, 0xfe], "+//+")] {
        assert_eq!(base64_string(bytes), text);
        assert_eq!(base64_decode(text).unwrap(), bytes);
    }
    for len in [1usize, 2, 3, 63, 64, 65, 200] {
        let bytes: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
        let text = base64_string(&bytes);
        assert_eq!(text.len(), len.div_ceil(3) * 4);
        assert_eq!(base64_decode(&text).unwrap(), bytes);
    }
}
