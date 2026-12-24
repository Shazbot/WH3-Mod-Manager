// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Real-corpus flow goldens (`test/fixtures/flowParityCorpus`), opt-in with `WHMM_FLOW_CORPUS=1`: the installed mods and
//! the game's vanilla packs are read in place and every output goes to a temp game folder. A case whose inputs changed
//! since it was recorded is skipped.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};
use whmm_core::db::{DbVersion, Schema};

use crate::flow_parity_tests::{call_launch, describe_output_files, snapshot, Labels, NOW_ISO, RANDOM_SEED};
use crate::parity_support::{difference, fixtures_root, read_json};
use crate::s24_test_support::TempRoot;
use crate::{Backend, NullSink};

/// The ten recorded cases.
const CASES: usize = 10;

fn env_or(name: &str, fallback: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| fallback.to_string()))
}

/// `(pack name, Workshop id)`; `None` is a pack in the game's data folder.
const MODS: &[(&str, Option<&str>)] = &[
    ("bjg_basic_custom_garrison.pack", Some("3249979615")),
    ("pj_unitmultiplier_sem_hp.pack", Some("3630614272")),
    ("pj_unitmultiplier.pack", Some("3624585761")),
    ("pj_auto_skill_dump.pack", Some("3635962584")),
    ("bjg_core_lib.pack", Some("3617792711")),
    ("pj_automatic_variant_selector.pack", Some("3629192206")),
    ("bjg_vp_ui_panel.pack", None),
    ("!!!Sigmars_Heirs_LITE.pack", Some("3179981583")),
    ("@xou_dogs_of_war.pack", Some("3400152543")),
    ("target_test_flow.pack", None),
];

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Size, `mtimeMs` and (with `hash`) SHA-256 of an input pack.
fn changed(recorded: &Value, file: &Path) -> Option<String> {
    let name = recorded["name"].as_str().unwrap();
    let Ok(metadata) = fs::metadata(file) else { return Some(format!("{name} is missing")) };
    let modified = metadata.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
    let mtime_ms = modified.as_secs() as f64 * 1000.0 + f64::from(modified.subsec_nanos()) / 1e6;
    let same = recorded["size"].as_u64() == Some(metadata.len())
        && recorded["mtimeMs"].as_f64() == Some(mtime_ms)
        && recorded["sha256"].as_str().is_none_or(|hash| hash == whmm_core::sha256::sha256_hex(&fs::read(file).unwrap()));
    (!same).then(|| format!("{name} changed"))
}

/// Names, sizes and mtimes of a folder's direct entries.
fn listing(folder: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((entry.file_name().to_string_lossy().into_owned(), metadata.len(), metadata.modified().ok()?))
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
#[ignore = "reads the installed game and mods; set WHMM_FLOW_CORPUS=1"]
async fn the_real_corpus_launches_match_their_frozen_goldens() {
    if std::env::var("WHMM_FLOW_CORPUS").as_deref() != Ok("1") {
        eprintln!("set WHMM_FLOW_CORPUS=1");
        return;
    }
    let game_root = env_or("WHMM_FLOW_CORPUS_GAME", r"K:\SteamLibrary\steamapps\common\Total War WARHAMMER III");
    let workshop = env_or("WHMM_FLOW_CORPUS_WORKSHOP", r"K:\SteamLibrary\steamapps\workshop\content\1142710");
    let golden_root = std::env::var_os("WHMM_FLOW_CORPUS_GOLDEN_DIR").map_or_else(|| fixtures_root().join("flowParityCorpus"), PathBuf::from);
    let data = game_root.join("data");
    let manifest = fs::read_to_string(data.join("manifest.txt")).unwrap();
    let vanilla: Vec<&str> = manifest.split('\n').filter_map(|line| line.split_whitespace().next()).filter(|name| name.ends_with(".pack")).collect();
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema/schema_wh3.json.zst");
    let schema = Schema::load_zst(&schema_path).unwrap();
    let schemas: BTreeMap<String, Vec<DbVersion>> =
        schema.table_names().iter().map(|name| (name.clone(), schema.versions(name).unwrap().to_vec())).collect();

    let mut goldens: Vec<PathBuf> = fs::read_dir(&golden_root).unwrap().map(|entry| entry.unwrap().path()).collect();
    goldens.sort();
    assert_eq!(goldens.len(), CASES, "corpus case count");
    let backend = Backend::with_commands("0.0.0-flow-corpus", Arc::new(NullSink), crate::commands::all_commands());
    let mut failures = Vec::new();
    for file in goldens {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let golden = read_json(&file);
        let inputs = &golden["inputs"];
        let mods: Vec<(String, PathBuf)> = inputs["mods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| {
                let pack = record["name"].as_str().unwrap();
                let (_, id) = MODS.iter().find(|(known, _)| *known == pack).unwrap_or_else(|| panic!("{name}: unknown mod {pack}"));
                let path = id.map_or_else(|| data.join(pack), |id| workshop.join(id).join(pack));
                (pack.to_string(), path)
            })
            .collect();
        let existing: Vec<&str> = vanilla.iter().copied().filter(|pack| data.join(pack).exists()).collect();
        let stale = inputs["mods"]
            .as_array()
            .unwrap()
            .iter()
            .zip(&mods)
            .find_map(|(record, (_, path))| changed(record, path))
            .or_else(|| (inputs["vanillaPackCount"].as_u64() != Some(existing.len() as u64)).then(|| "the vanilla pack list changed".into()))
            .or_else(|| inputs["vanilla"].as_array().unwrap().iter().find_map(|record| changed(record, &data.join(record["name"].as_str().unwrap()))));
        if let Some(reason) = stale {
            eprintln!("{name}: skipped, {reason}");
            continue;
        }
        let watched: Vec<PathBuf> = [data.clone(), game_root.join("whmm_flows")]
            .into_iter()
            .chain(mods.iter().filter(|(_, path)| path.starts_with(&workshop)).map(|(_, path)| path.parent().unwrap().to_path_buf()))
            .chain(std::env::var_os("APPDATA").map(|folder| PathBuf::from(folder).join("wh3mm")))
            .collect();
        let before_real: Vec<_> = watched.iter().map(|folder| listing(folder)).collect();

        let temp = TempRoot::new("flowcorpus");
        let game = temp.join("game");
        fs::create_dir_all(&game).unwrap();
        let refs: Vec<Value> = mods.iter().map(|(name, path)| json!({ "name": name, "path": text(path) })).collect();
        let mut order = mods.clone();
        order.sort();
        let request = json!({
            "environment": {
                "context": "launch",
                "gamePath": text(&game),
                "dataFolder": text(&data),
                "modsFolder": "",
                "appData": { "currentGame": "wh3", "enabledMods": refs, "allMods": refs, "allVanillaPackNames": vanilla, "moddersPrefix": "" },
                "schemaPath": text(&schema_path),
                "userDataPath": text(temp.path()),
                "modLoadOrder": order.iter().map(|(_, path)| text(path)).collect::<Vec<_>>(),
                "onnxRuntimePath": crate::flow_parity_tests::onnx_runtime_path(),
                "nativePatchPacks": refs,
                "deterministic": { "nowIso": NOW_ISO, "randomSeed": RANDOM_SEED, "timeZone": "UTC" },
                "utcOffsetMinutes": 0,
                "runs": [],
            },
            "mods": refs,
            "launch": { "userFlowOptions": {}, "packPathSubstitutes": {} },
        });
        let labels = Labels::new(&[
            (&game, "<GAME>"),
            (temp.path(), "<TMP>"),
            (&data, "<DATA>"),
            (&workshop, "<WORKSHOP>"),
            (&game_root, "<REALGAME>"),
        ]);
        let before = snapshot(temp.path());
        match call_launch(&backend, request).await {
            Ok(response) => {
                let files = describe_output_files(temp.path(), &before, &snapshot(temp.path()), &labels, &schemas, true);
                let observation = json!({ "runs": [], "launch": labels.json(&response["launch"]), "files": files });
                let mut expected = golden["observation"].clone();
                expected["launch"].as_object_mut().unwrap().remove("cache");
                failures.extend(difference(&observation, &expected, false).map(|found| format!("{name}: {found}")));
            }
            Err(error) => failures.push(format!("{name}: {error}")),
        }
        assert_eq!(watched.iter().map(|folder| listing(folder)).collect::<Vec<_>>(), before_real, "{name}: a real folder changed");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
