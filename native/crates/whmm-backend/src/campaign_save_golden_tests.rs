// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replay of `test/fixtures/s22CampaignSaveGolden.json` on the saves, edits and slot-template packs
//! `campaignSaveGolden.node.test.ts` froze.
use std::collections::HashMap;
use std::sync::Arc;

use whmm_core::db::{self, CellValue, DbHeader, FieldType, Schema};
use whmm_core::json::Json;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};
use whmm_core::sha256::sha256_hex;

use crate::golden_support::{assert_equal, at, golden, items, keys, object, schema_dir, text, World};
use crate::s24_test_support::base64_decode;
use crate::{Backend, CommandError, EventSink};

struct Silent;
impl EventSink for Silent {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

struct Saves {
    world: World,
    backend: Backend,
    files: std::cell::Cell<u32>,
}

impl Saves {
    fn new() -> Saves {
        Saves { world: World::load("campaignSave"), backend: Backend::new("1.0.0", Arc::new(Silent)), files: Default::default() }
    }

    fn temp(&self, bytes: Option<&[u8]>) -> String {
        self.files.set(self.files.get() + 1);
        let file = self.world.path(&format!("f-{}.save", self.files.get()));
        if let Some(bytes) = bytes {
            std::fs::write(&file, bytes).unwrap();
        }
        file
    }

    async fn call(&self, command: &str, args: Json) -> Result<Json, CommandError> {
        let answer = self.backend.call(command, &args.to_json_string(), None).await?;
        Ok(Json::parse(&answer).unwrap())
    }

    /// The signature of a Buildings model whose `slot_templates_tables` comes from `pack`.
    async fn model(&self, pack: &str) -> String {
        let pack = self.world.path(pack);
        let string = |s: &str| Json::Str(s.to_string());
        let args = object([
            ("game", string("wh3")),
            ("language", string("en")),
            ("schemaPath", string(&schema_dir().join("schema_wh3.json.zst").to_string_lossy())),
            ("dbPackPath", string(&pack)),
            ("vanillaTablePackPaths", Json::Arr(vec![string(&pack)])),
            ("vanillaPackIndex", Json::Null),
            ("vanillaPackPaths", Json::Arr(vec![string(&pack)])),
            ("mods", Json::Arr(Vec::new())),
            ("startposSlotTemplateRows", Json::Arr(Vec::new())),
            ("modelCachePath", string(&format!("{pack}.model.bin"))),
            ("cachePath", string(&format!("{pack}.core.bin"))),
            ("appVersion", string("s22-test")),
        ]);
        text(at(&self.call("buildings_build", args).await.unwrap(), &["signature"])).to_string()
    }

    fn failure(&self, error: CommandError) -> String {
        error.message.replace(&self.world.root_text(), "<DIR>")
    }

    async fn write(&self, source: &str, output: &str, edits_json: &str) -> Result<Json, String> {
        let args = object([
            ("sourcePath", Json::Str(source.to_string())),
            ("outputPath", Json::Str(output.to_string())),
            ("editsJson", Json::Str(edits_json.to_string())),
        ]);
        self.call("campaign_save_write", args).await.map_err(|e| self.failure(e))
    }

    async fn read(&self, file: &str, signature: Option<&String>) -> Result<Json, String> {
        let mut args = object([("filePath", Json::Str(file.to_string()))]);
        if let Some(signature) = signature {
            args.as_obj_mut().unwrap().insert("buildingsSignature", Json::Str(signature.clone()));
        }
        self.call("campaign_save_read", args).await.map_err(|e| self.failure(e))
    }
}

/// The distinct `"health":<number>` texts, sorted.
fn health_texts(state: &str) -> Vec<Json> {
    let mut found: Vec<String> = state
        .match_indices("\"health\":")
        .map(|(at, _)| {
            let rest = &state[at..];
            rest[..rest.find([',', '}']).unwrap()].to_string()
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(Json::Str).collect()
}

fn strings(value: &Json) -> Vec<String> {
    items(value).iter().map(|v| text(v).to_string()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn campaign_save_reads_are_the_golden_ones() {
    let saves = Saves::new();
    let expected = golden("s22CampaignSaveGolden.json");
    let reads = items(at(&saves.world.inputs, &["reads"])).clone();
    let mut ids: Vec<String> = reads.iter().map(|r| text(at(r, &["id"])).to_string()).collect();
    ids.sort();
    let mut expected_ids = keys(at(&expected, &["reads"]));
    expected_ids.sort();
    assert_eq!(ids, expected_ids);

    let mut models: HashMap<String, String> = HashMap::new();
    for input in &reads {
        let id = text(at(input, &["id"]));
        let signature = match input.get("resources").and_then(Json::as_str) {
            Some(pack) => {
                if !models.contains_key(pack) {
                    models.insert(pack.to_string(), saves.model(pack).await);
                }
                models.get(pack)
            }
            None => None,
        };
        let file = saves.temp(Some(&base64_decode(text(at(input, &["bytes"])))));
        let record = match saves.read(&file, signature).await {
            Ok(reply) => {
                let state = text(at(&reply, &["text"]));
                let mut record = object([
                    ("ok", Json::Bool(true)),
                    ("campaignKey", at(&reply, &["campaignKey"]).clone()),
                    ("textLength", Json::Num(state.encode_utf16().count() as f64)),
                    ("textSha256", Json::Str(sha256_hex(state.as_bytes()))),
                    ("warnings", at(&reply, &["warnings"]).clone()),
                ]);
                if id.starts_with("health:") || id.starts_with("compressed:health:") {
                    record.as_obj_mut().unwrap().insert("textContains", Json::Arr(health_texts(state)));
                }
                record
            }
            Err(error) => object([("ok", Json::Bool(false)), ("error", Json::Str(error))]),
        };
        assert_equal(&record, at(&expected, &["reads", id]), id);
    }

    // what the golden pins about JavaScript number text
    let health = |id: &str| strings(at(&expected, &["reads", id, "textContains"]));
    assert_eq!(health("health:tiny-exponent"), ["\"health\":100", "\"health\":2.3283064370807974e-8"]);
    assert!(health("health:1e-7-band").iter().any(|t| t.ends_with("e-7")));
    assert_eq!(health("health:above-max-clamped"), ["\"health\":100"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn campaign_save_writes_and_failures_are_the_golden_ones() {
    let saves = Saves::new();
    let expected = golden("s22CampaignSaveGolden.json");
    let edits = items(at(&saves.world.inputs, &["edits"])).clone();
    let mut ids: Vec<String> = edits.iter().map(|r| text(at(r, &["id"])).to_string()).collect();
    ids.sort();
    let mut expected_ids = keys(at(&expected, &["edits"]));
    expected_ids.sort();
    assert_eq!(ids, expected_ids);
    for case in &edits {
        let id = text(at(case, &["id"]));
        let bytes = base64_decode(text(at(case, &["bytes"])));
        let source = saves.temp(Some(&bytes));
        let output = saves.temp(None);
        let record = match saves.write(&source, &output, text(at(case, &["edits"]))).await {
            Ok(result) => {
                let written = std::fs::read(&output).unwrap();
                object([
                    ("ok", Json::Bool(true)),
                    ("applied", at(&result, &["applied"]).clone()),
                    ("skipped", at(&result, &["skipped"]).clone()),
                    ("sha256", Json::Str(sha256_hex(&written))),
                    ("size", Json::Num(written.len() as f64)),
                    ("changed", Json::Bool(written != bytes)),
                ])
            }
            Err(error) => object([
                ("ok", Json::Bool(false)),
                ("error", Json::Str(error)),
                ("outputCreated", Json::Bool(std::path::Path::new(&output).exists())),
            ]),
        };
        assert_equal(&record, at(&expected, &["edits", id]), id);
    }

    let plain = base64_decode(text(at(&saves.world.inputs, &["plain"])));
    let missing = saves.world.path("does-not-exist.save");
    let actual = [
        ("read:missing-file", saves.read(&missing, None).await),
        ("read:path-is-directory", saves.read(&saves.world.root_text(), None).await),
        ("write:missing-source", saves.write(&missing, &saves.temp(None), r#"{"actions":[]}"#).await),
        (
            "write:output-directory-missing",
            saves
                .write(
                    &saves.temp(Some(&plain)),
                    &saves.world.path("no-such-dir/out.save"),
                    r#"{"ownership":{"test_region_altdorf":"emp_talabecland"},"actions":[]}"#,
                )
                .await,
        ),
    ];
    // the golden holds the Windows wording of the system errors
    if cfg!(windows) {
        for (id, answer) in actual {
            assert_eq!(answer.expect_err(id), text(at(&expected, &["failures", id])), "{id}");
        }
    } else {
        for (id, answer) in actual {
            answer.expect_err(id);
        }
    }

    let combined = text(at(&saves.world.inputs, &["combined"])).to_string();
    let not_esf: &[u8] = b"this is not an esf file at all, really";
    for (id, source, edits) in
        [("success-replaces", plain.as_slice(), combined.as_str()), ("codec-failure-leaves-existing", not_esf, r#"{"actions":[]}"#)]
    {
        let source = saves.temp(Some(source));
        let output = saves.temp(Some(b"PREVIOUS OUTPUT"));
        let answer = saves.write(&source, &output, edits).await;
        let untouched = std::fs::read(&output).unwrap() == b"PREVIOUS OUTPUT";
        let mut record = object([("ok", Json::Bool(answer.is_ok())), ("outputUntouched", Json::Bool(untouched))]);
        if let Err(error) = answer {
            record.as_obj_mut().unwrap().insert("error", Json::Str(error));
        }
        assert_equal(&record, at(&expected, &["existingOutput", id]), id);
    }
}

/// A pack with `slot_templates_tables` holding `rows`; the other columns are empty.
fn write_slot_templates(path: &str, rows: &[Json]) {
    let schema = Schema::load_zst(schema_dir().join("schema_wh3.json.zst")).unwrap();
    let version = schema.versions("slot_templates_tables").unwrap()[0].clone();
    let cells: Vec<Vec<CellValue>> = rows
        .iter()
        .map(|row| {
            version
                .fields
                .iter()
                .map(|field| {
                    let value = row.get(&field.name).and_then(Json::as_str).unwrap_or_default().to_string();
                    match field.field_type {
                        FieldType::Boolean => CellValue::Boolean(0),
                        FieldType::I16 => CellValue::I16(0),
                        FieldType::I32 | FieldType::ColourRGB => CellValue::I32(0),
                        FieldType::I64 => CellValue::I64(0),
                        FieldType::F32 => CellValue::F32(0.0),
                        FieldType::F64 => CellValue::F64(0.0),
                        FieldType::OptionalStringU8 => CellValue::OptionalStringU8((!value.is_empty()).then_some(value)),
                        _ => CellValue::StringU8(value),
                    }
                })
                .collect()
        })
        .collect();
    let header = DbHeader { preamble: None, guid: None, version: Some(version.version), table_flag: 1 };
    let table = db::encode_db_table(&header, &version, &cells).unwrap();
    let entry = PackWriteEntry::buffer("db\\slot_templates_tables\\data__", table, false);
    write_pack_sorted(path, PackGame::Wh3, vec![entry], &[], PackType::Mod).unwrap();
}

/// The rows go through a Buildings model, which drops the empty ones, as a save read does.
#[tokio::test(flavor = "multi_thread")]
async fn slot_template_resource_maps_are_the_golden_ones() {
    let saves = Saves::new();
    let expected = golden("s22CampaignSaveGolden.json");
    let cases = items(at(&expected, &["resourceMaps"]));
    assert_eq!(cases.len(), 1);
    write_slot_templates(&saves.world.path("resources.pack"), items(at(&cases[0], &["rows"])));
    let signature = saves.model("resources.pack").await;
    let answer = saves.call("buildings_slot_template_resources", object([("signature", Json::Str(signature))])).await.unwrap();
    let rows = items(at(&answer, &["resources"]))
        .iter()
        .map(|row| crate::buildings::BuildingsSlotTemplateResource {
            key: text(at(row, &["key"])).to_string(),
            resource: text(at(row, &["resource"])).to_string(),
        })
        .collect();
    let map = crate::campaign_save::map_resources(rows);
    let expected_map: HashMap<String, String> =
        at(&cases[0], &["map"]).as_obj().unwrap().iter().map(|(k, v)| (k.clone(), text(v).to_string())).collect();
    assert_eq!(map, expected_map);
}
