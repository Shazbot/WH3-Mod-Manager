// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays test/fixtures/s24RpfmTsvGolden.json (S24-0, produced by the TypeScript `rpfmTsv.ts`).
//!
//! Intentional differences from the frozen TypeScript, each asserted explicitly below:
//! - D-TSV-PROTO: tables named `constructor` / `__proto__` give `No schema for RPFM TSV ...` (the TS threw a
//!   `TypeError: ...find is not a function`).
//! - D-TSV-INT-RANGE: four cells that the TS converted and the pack writer rejected with a Node `RangeError` are now
//!   conversion errors (`int64-max-literal-rounds-up-and-fails-to-serialize`, `i32-overflow-fails-to-serialize`,
//!   `i16-overflow-fails-to-serialize`, `i16-huge-integer-literal-fails-to-serialize`).
//! - D-TSV-VERSION: metadata lines `#t;1e2;x`, `#t;0x10;x`, `#example_tables;;x` and `#example_tables; ;x` are
//!   invalid (the TS read them as versions 100, 16 and 0).
use serde_json::{json, Value};

use super::*;
use crate::s24_test_support::{base64_decode, materialize};

const FIXTURE: &str = include_str!("../../../../test/fixtures/s24RpfmTsvGolden.json");

fn fixture() -> Value {
    let value: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(value["schema"], "s24-rpfm-tsv/1");
    value
}

/// The fixture's minimal columns as a game schema JSON.
pub(crate) fn schema_json(set: &Value) -> String {
    let mut definitions = serde_json::Map::new();
    for (table, versions) in set.as_object().unwrap() {
        let versions: Vec<Value> = versions
            .as_array()
            .unwrap()
            .iter()
            .map(|version| {
                let fields: Vec<Value> = version["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|column| {
                        json!({
                            "name": column["name"],
                            "field_type": column["type"],
                            "default_value": column["default"].as_str().unwrap_or(""),
                            "is_key": column["key"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect();
                json!({ "version": version["version"], "fields": fields })
            })
            .collect();
        definitions.insert(table.clone(), Value::Array(versions));
    }
    json!({ "definitions": definitions }).to_string()
}

pub(crate) fn schema_for(fixture: &Value, set: &str) -> TsvSchema {
    TsvSchema::from_json_bytes(schema_json(&fixture["schemaSets"][set]).as_bytes()).unwrap()
}

#[test]
fn metadata_cases_match_the_fixture() {
    let fixture = fixture();
    // D-TSV-VERSION: lines Number() accepted that are not decimal digits.
    let now_invalid = ["#t;1e2;x", "#t;0x10;x", "#example_tables;;x", "#example_tables; ;x"];
    let mut seen = 0;
    for case in fixture["metadata"].as_array().unwrap() {
        let line = case["line"].as_str().unwrap();
        let fallback = case["fallback"].as_str().unwrap();
        let got = get_rpfm_tsv_metadata(line, fallback);
        if now_invalid.contains(&line) {
            assert!(case["result"].is_object(), "the fixture still freezes the TypeScript result for {line:?}");
            assert_eq!(got, Err(invalid_metadata(line)), "{line:?}");
            seen += 1;
        } else if let Some(error) = case["error"].as_str() {
            assert_eq!(got, Err(error.to_owned()), "{line:?}");
        } else if case["result"].is_null() {
            assert_eq!(got, Ok(None), "{line:?}");
        } else {
            let result = &case["result"];
            assert_eq!(
                got,
                Ok(Some(RpfmTsvMetadata {
                    table_name: result["tableName"].as_str().unwrap().to_owned(),
                    version: result["version"].as_u64().unwrap(),
                    packed_file_name: result["packedFileName"].as_str().unwrap().to_owned(),
                })),
                "{line:?}"
            );
        }
    }
    assert_eq!(seen, now_invalid.len());
}

#[test]
fn convert_cases_match_the_fixture() {
    let fixture = fixture();
    let default_source = fixture["defaultSource"].as_str().unwrap();
    let default_fallback = fixture["defaultFallback"].as_str().unwrap();
    let mut explicit_differences = 0;
    for case in fixture["convert"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let schema = schema_for(&fixture, case["schemas"].as_str().unwrap_or("main"));
        let contents = String::from_utf8(materialize(&case["contents"])).unwrap();
        let fallback = case["fallback"].as_str().unwrap_or(default_fallback);
        let source = case["source"].as_str().unwrap_or(default_source);
        let got = convert_rpfm_tsv(&contents, fallback, &schema, source);
        let expect = &case["expect"];

        // Differences: id -> the message the Rust converter returns instead of the frozen result.
        let range = |value: &str, ty: &str, column: &str| {
            format!("RPFM TSV value {value} is out of range for {ty} column {column} in {default_source}")
        };
        let new_error: Option<String> = match id {
            "int64-max-literal-rounds-up-and-fails-to-serialize" => Some(range("9223372036854775807", "I64", "big")),
            "i32-overflow-fails-to-serialize" => Some(range("2147483648", "I32", "amount")),
            "i16-overflow-fails-to-serialize" => Some(range("40000", "I16", "small")),
            "i16-huge-integer-literal-fails-to-serialize" => Some(range("99999999999999999999", "I16", "small")),
            "error-table-named-like-an-object-prototype-member" => {
                Some(format!("No schema for RPFM TSV constructor version 1 in {default_source}"))
            }
            "error-table-named-proto" => Some(format!("No schema for RPFM TSV __proto__ version 1 in {default_source}")),
            _ => None,
        };
        if let Some(message) = new_error {
            assert!(
                expect["serializeError"].is_string() || expect["message"].is_string(),
                "{id}: the fixture still freezes the TypeScript failure"
            );
            assert_eq!(got, Err(message), "{id}");
            explicit_differences += 1;
            continue;
        }

        match expect["kind"].as_str().unwrap() {
            "undefined" => assert_eq!(got, Ok(None), "{id}"),
            "error" => assert_eq!(got, Err(expect["message"].as_str().unwrap().to_owned()), "{id}"),
            "file" => {
                let file = got.unwrap_or_else(|message| panic!("{id}: {message}")).unwrap_or_else(|| panic!("{id}: not converted"));
                assert_eq!(file.name, expect["name"].as_str().unwrap(), "{id} name");
                assert_eq!(file.version, expect["version"].as_u64().unwrap(), "{id} version");
                assert_eq!(file.bytes, base64_decode(expect["tableBytesBase64"].as_str().unwrap()), "{id} bytes");
            }
            other => panic!("{id}: {other}"),
        }
    }
    assert_eq!(explicit_differences, 6);
}

#[test]
fn schema_lookup_ignores_object_prototype_names_and_picks_the_exact_version() {
    let fixture = fixture();
    let schema = schema_for(&fixture, "main");
    assert!(schema.find("constructor", 1).unwrap().is_none());
    assert!(schema.find("__proto__", 1).unwrap().is_none());
    assert_eq!(schema.find("example_tables", 2).unwrap().unwrap().fields.len(), 2);
    assert!(schema.find("example_tables", 9).unwrap().is_none());
}

#[test]
fn convert_command_reports_not_a_tsv_and_errors() {
    let fixture = fixture();
    let dir = crate::s24_test_support::TempRoot::new("tsv-cmd");
    let schema_path = dir.join("schema.json.zst");
    let json = schema_json(&fixture["schemaSets"]["main"]);
    std::fs::write(&schema_path, whmm_core::zstd_codec::compress(json.as_bytes(), 3).unwrap()).unwrap();
    let backend = crate::Backend::with_commands("t", std::sync::Arc::new(crate::NullSink), commands());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let call = |contents: &str| {
        let args = json!({
            "contents": contents,
            "fallbackPackedFileName": "db\\example_tables\\f__.tsv",
            "sourcePath": "C:/x.tsv",
            "schemaPath": schema_path.to_string_lossy(),
        });
        runtime.block_on(backend.call("rpfm_tsv_convert", &args.to_string(), None))
    };
    assert_eq!(call("just one line").unwrap(), r#"{"converted":null}"#);
    let converted: Value =
        serde_json::from_str(&call("key\tamount\n#example_tables;2;db/example_tables/a__\nx\t5").unwrap()).unwrap();
    assert_eq!(converted["converted"]["name"], "db\\example_tables\\a__");
    assert_eq!(converted["converted"]["version"], 2);
    let error = call("key\n#example_tables;abc;x").unwrap_err();
    assert_eq!((error.code.as_str(), error.message.as_str()), ("RPFM_TSV", "Invalid RPFM TSV metadata: #example_tables;abc;x"));
    let metadata = runtime
        .block_on(backend.call("rpfm_tsv_metadata", r##"{"line":"#t;3;./a/B.TSV","fallbackPackedFileName":"fb"}"##, None))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&metadata).unwrap()["metadata"]["packedFileName"], "a\\B");
}

/// The bundled `schema_wh3.json.zst` holds `"default_value": null` for most columns (1738 of 1745 tables); the
/// conversion must treat that as an empty default, not a schema error.
#[test]
fn null_default_values_in_the_schema_mean_an_empty_default() {
    let schema = TsvSchema::from_json_bytes(
        json!({ "definitions": { "example_tables": [{ "version": 1, "fields": [
            { "name": "key", "field_type": "StringU8", "default_value": null, "is_key": true },
            { "name": "amount", "field_type": "I32", "default_value": null, "is_key": false },
        ] }] } })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let version = schema.find("example_tables", 1).unwrap().unwrap();
    assert_eq!(version.fields.len(), 2);
    assert!(version.fields.iter().all(|field| field.default_value.is_empty()));
}
