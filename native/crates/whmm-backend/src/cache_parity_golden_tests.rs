// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The part of `cacheParity.node.test.ts` that reads TypeScript-written caches: its WVPI, WDBC and WLCC files and the
//! reader answers, frozen under `test/fixtures/goldenInputs/cacheParity`, plus the `cacheParity` goldens of the two
//! synthetic caches. (WVFC is replayed in `whmm-core`, flow keys and table versions in `whmm-flows`/`schema_cache`.)
use std::sync::Arc;

use whmm_core::json::Json;

use crate::golden_support::{assert_equal, at, golden, items, object, text, World};
use crate::{Backend, EventSink};

struct Silent;
impl EventSink for Silent {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn caches_written_by_the_typescript_builders_read_as_before() {
    let world = World::load("cacheParity");
    // the index on disk is the zstd frame of the encoded index
    let index = world.path("wvpi.raw");
    let packed = whmm_core::zstd_codec::compress(&std::fs::read(&index).unwrap(), 1).unwrap();
    std::fs::write(&index, packed).unwrap();
    let backend = Backend::new("1.0.0", Arc::new(Silent));
    let mut answers: Vec<(String, Json)> = Vec::new();
    for (number, call) in items(at(&world.inputs, &["calls"])).iter().enumerate() {
        let command = text(at(call, &["command"]));
        let mut args = at(call, &["args"]).clone();
        if let Some(file) = args.get("path").and_then(Json::as_str).map(|file| world.path(file)) {
            args.as_obj_mut().unwrap().insert("path", Json::Str(file));
        }
        let answer = backend.call(command, &args.to_json_string(), None).await;
        let label = format!("{number} {command}");
        if call.get("error").is_some() {
            assert!(answer.is_err(), "{label}");
            continue;
        }
        let answer = Json::parse(&answer.unwrap_or_else(|error| panic!("{label}: {}", error.message))).unwrap();
        assert_equal(&answer, at(call, &["answer"]), &label);
        answers.push((command.to_string(), answer));
    }
    let first = |name: &str| &answers.iter().find(|(command, _)| command == name).expect(name).1;

    let db = golden("cacheParity/wdbc/synthetic/golden.json");
    assert_equal(at(first("vanilla_db_cache_typed_rows"), &["rows"]), at(&db, &["rows"]), "wdbc rows");
    let meta = first("vanilla_db_cache_table_meta");
    assert_equal(at(meta, &["packedFilePath"]), at(&db, &["tablePath"]), "wdbc table path");
    for key in ["rowCount", "schemaVersion", "packedFileVersion", "guid"] {
        assert_equal(at(meta, &[key]), at(&db, &[key]), key);
    }

    let loc = golden("cacheParity/wlcc/ordered-overrides/golden.json");
    let entries = items(at(first("vanilla_loc_cache_entries"), &["entries"]));
    let rows = entries.iter().map(|entry| {
        Json::Arr(["key", "rank", "sourceLabel", "rowIndex"].iter().map(|key| entry.get(key).cloned().unwrap_or(Json::Null)).collect())
    });
    assert_equal(&Json::Arr(rows.collect()), at(&loc, &["entries"]), "wlcc entries");
    let keys = items(at(&world.inputs, &["calls"])).iter().find(|call| text(at(call, &["command"])) == "vanilla_loc_cache_get");
    let shared = items(at(keys.unwrap(), &["args", "keys"])).iter().position(|key| text(key) == "shared_key").unwrap();
    let values = items(at(first("vanilla_loc_cache_get"), &["values"]));
    assert_equal(&object([("value", values[shared].clone())]), &object([("value", at(&loc, &["override"]).clone())]), "wlcc override");
}
