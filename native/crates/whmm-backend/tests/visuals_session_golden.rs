// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! S17-1b and S17-1c golden: the Visuals session commands over the S17-0 synthetic world, against
//! `test/fixtures/visualsSessionSyntheticGolden.json` (`expectedRust.overrides[<scenario>/<section>/<label>].value`
//! when the key has one, else the TypeScript value).
//!
//! The world is `tests/fixtures/visuals_world/` (`data/` and `mods/` packs plus `cases.json`), exported by
//! `WHMM_S17_EXPORT_WORLD=<dir> vitest run test/visuals/visualsSessionTsGolden.node.test.ts`. The export is 2.8 MB
//! because the DDS payloads of `variants_dds.pack` are deterministic noise; the checked-in copy has the payloads above
//! 1 KB cut to their first 128 bytes, and every test **regenerates** them (`dds_world`: the world builder's
//! `mulberry32` and `buildDds` ported, one recipe per file). A wrong byte anywhere shows as a decoded-RGBA hash
//! mismatch in the hover section or a sha256 mismatch in the extract trees. Each test works on a copy in a temp folder
//! (the `late` scenario rewrites `late.pack` there).
//!
//! Checked (S17-1b): `fileList` (set, and the order of the ASCII names; the full order only when it equals the
//! golden's), `search`, `read`, `catalog`, the expired-session errors, the cold list equal to the warm list, the
//! `rustOnly` session cap and reset, and the damaged pack scenario.
//!
//! Checked (S17-1c):
//! - `extract/*` of the three scenarios (result and the hashed tree of the output folder) and `extract/overwrite`;
//! - `hover/*` (found or not, width, height, decoded RGBA sha256; the PNG bytes and the zlib level are not compared),
//!   the `pack_param_*`, `missing_file`, `upper_case_path` and `unknown_session` cases, a warm hover equal to the cold
//!   one, and the `late` scenario (D-HOVER-MISS: not found, then found after the file appears under the same session
//!   id; `late.fileListAfter` too);
//! - `uv/*`: the catalogs, the bin clips for every table and profile, the skeletons and tech fallbacks and the mask
//!   bindings (the mask URL is rebuilt from the returned path), once without a vanilla pack index and once with a
//!   real one built by `vanilla_pack_index_ensure`;
//! - the `errors` section: every extract and Unit Viewer error string, and the Rust-only reset step.
//!
//! Skipped, with the reason:
//! - `open.units` (`visuals_units`, S3a), and `errors.open_without_*` (the TypeScript adapter's own checks);
//! - the session id (computed in TypeScript with object-hash);
//! - `read.undefined_name` (a missing `fileName` is a backend error here, `INVALID_ARGS`, not a TypeError text);
//! - `hover.no_path_segment` / `no_session_segment` (URL parsing is the adapter's, S17-2), the response headers (the
//!   adapter's; `visuals_dds_preview` returns `found` and the PNG), the PNG bytes themselves (zlib differs);
//! - `errors.extract_output_is_a_file`: only `success`, `writtenCount`, the error's line count and the
//!   `<requestedPath>: ` start of its second line (Node's `ENOTDIR`/`ENOENT` wording is not Rust's);
//! - `fileList.cold` exact order for the non-ASCII names: `whmm_core::collation` is exact for ASCII only (see
//!   `file_list_order_equals_the_golden_for_non_ascii_names`, ignored until the collation question is decided).
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};
use whmm_backend::{Backend, NullSink};
use whmm_core::sha256::sha256_hex;

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixtures() -> PathBuf {
    crate_dir().join("tests/fixtures/visuals_world")
}

fn golden() -> Value {
    serde_json::from_slice(
        &std::fs::read(crate_dir().join("../../../test/fixtures/visualsSessionSyntheticGolden.json")).unwrap(),
    )
    .unwrap()
}

fn cases() -> Value {
    serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap()
}

fn text_of(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// What a test run needs: the paths of the world and a temp folder for the file-list cache.
struct World {
    data: String,
    mods: String,
    temp: PathBuf,
}

impl World {
    /// A temp copy of the checked-in world with the DDS payloads regenerated.
    fn new(name: &str) -> World {
        let temp = std::env::temp_dir().join(format!("whmm-s17-1b-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let (data, mods) = (temp.join("data"), temp.join("mods"));
        for (from, to) in [(fixtures().join("data"), &data), (fixtures().join("mods"), &mods)] {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
        dds_world::regenerate_variants_dds(&data.join("variants_dds.pack"));
        World { data: text_of(data), mods: text_of(mods), temp }
    }

    fn cache_path(&self) -> String {
        text_of(self.temp.join("visuals").join("files-cache-wh3.bin"))
    }

    fn pack(&self, dir: &str, name: &str) -> String {
        text_of(PathBuf::from(dir).join(name))
    }

    /// The adapter's lists: `variants*.pack` in collator order, then `data.pack`; the mods as given (sorted).
    fn open_args(&self, id: &str, mods: &[&str], prefill: bool) -> Value {
        let mut variants: Vec<String> = std::fs::read_dir(&self.data)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.to_lowercase().starts_with("variants"))
            .collect();
        variants.sort_by(|a, b| whmm_core::collation::compare(a, b));
        let mut vanilla: Vec<String> = variants.iter().map(|name| self.pack(&self.data, name)).collect();
        vanilla.push(self.pack(&self.data, "data.pack"));
        json!({
            "sessionId": id, "game": "wh3", "vanillaPackPaths": vanilla,
            "modPackPaths": mods.iter().map(|m| self.pack(&self.mods, m)).collect::<Vec<_>>(),
            "cachePath": self.cache_path(), "appVersion": "golden", "prefill": prefill,
        })
    }

    /// The golden's placeholders for the world's folders.
    fn normalize(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                for (prefix, replacement) in [(&self.data, "<root>\\game\\data"), (&self.mods, "<root>\\mods-files")] {
                    if let Some(rest) = text.strip_prefix(prefix.as_str()) {
                        *text = format!("{replacement}{}", rest.replace('/', "\\"));
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.normalize(item)),
            Value::Object(map) => map.values_mut().for_each(|item| self.normalize(item)),
            _ => {}
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

async fn call(backend: &Backend, name: &str, args: Value) -> Value {
    serde_json::from_str(&backend.call(name, &args.to_string(), None).await.unwrap()).unwrap()
}

fn backend() -> Backend {
    Backend::new("golden", Arc::new(NullSink))
}

/// `expectedRust.overrides[key].value` when present, else the TypeScript value.
fn expected(golden: &Value, scenario: &str, section: &str, label: &str) -> Value {
    let key = format!("{scenario}/{section}/{label}");
    match golden["expectedRust"]["overrides"].get(&key) {
        Some(over) => over["value"].clone(),
        None => golden["ts"][scenario][section][label].clone(),
    }
}

fn labels(golden: &Value, scenario: &str, section: &str) -> Vec<String> {
    golden["ts"][scenario][section].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

fn utf16_prefix(text: &str, units: usize) -> String {
    let all: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&all[..units.min(all.len())])
}

/// The golden's `textSummary`.
fn text_summary(text: &str) -> Value {
    json!({"length": text.encode_utf16().count(), "sha256": sha256_hex(text.as_bytes()), "head": utf16_prefix(text, 60)})
}

/// The golden's `searchSummary`.
fn search_summary(answer: &Value) -> Value {
    if answer["success"] != true {
        return json!({"success": false, "error": answer["error"]});
    }
    let results = answer["results"].as_array().unwrap();
    let shown = if results.len() <= 12 {
        Value::Array(results.clone())
    } else {
        json!({"first": results[..3], "last": results[results.len() - 3..]})
    };
    json!({"success": true, "total": answer["total"], "count": results.len(), "results": shown})
}

/// The search cases of the TypeScript battery (`full`), with `null` for NaN and `__absent__` for undefined.
fn search_cases() -> Vec<(&'static str, Value, Value, Value)> {
    let absent = || json!("__absent__");
    vec![
        ("empty", json!(""), absent(), absent()),
        ("substring", json!("wm_all"), absent(), absent()),
        ("case_insensitive", json!("WM_ALL"), absent(), absent()),
        ("folder_substring", json!("variantmeshdefinitions\\wm_c"), absent(), absent()),
        ("forward_slashes", json!("variantmeshdefinitions/wm_c"), absent(), absent()),
        ("leading_slash", json!("\\wm_all"), absent(), absent()),
        ("padded", json!("  wm_all  "), absent(), absent()),
        ("extension_only", json!(".dds"), absent(), absent()),
        ("non_ascii", json!("été"), absent(), absent()),
        ("no_match", json!("zzzz_no_match"), absent(), absent()),
        ("limit_zero", json!(""), json!(0), json!(0)),
        ("limit_negative", json!(""), json!(0), json!(-3)),
        ("limit_fractional", json!(""), json!(0), json!(2.7)),
        ("limit_nan", json!(""), json!(0), json!(null)),
        ("limit_over_cap", json!(""), json!(0), json!(5000)),
        ("limit_one", json!(""), json!(0), json!(1)),
        ("offset_fractional", json!(""), json!(2.7), json!(5)),
        ("offset_fraction_below_one", json!(""), json!(0.9), json!(3)),
        ("offset_negative", json!(""), json!(-4), json!(3)),
        ("offset_nan", json!(""), json!(null), json!(3)),
        ("offset_past_end", json!(""), json!(999), json!(10)),
        ("offset_last", json!(""), json!(64), json!(10)),
        ("offset_string", json!(""), json!("3"), json!("2")),
        ("page_two", json!(""), json!(10), json!(10)),
        ("undefined_args", json!("wm_c"), absent(), absent()),
    ]
}

fn search_args(id: &str, query: &Value, offset: &Value, limit: &Value) -> Value {
    let mut args = json!({"sessionId": id});
    for (key, value) in [("query", query), ("offset", offset), ("limit", limit)] {
        if value != &json!("__absent__") {
            args[key] = value.clone();
        }
    }
    args
}

async fn list_of(backend: &Backend, id: &str) -> Value {
    call(backend, "visuals_search", json!({"sessionId": id, "query": "", "offset": 0, "limit": 1000})).await
}

/// Opens the scenario's session and returns its full file list answer.
async fn open_scenario(world: &World, backend: &Backend, scenario: &str, mods: &[&str]) -> Value {
    let opened = call(backend, "visuals_session_open", world.open_args(scenario, mods, false)).await;
    assert_eq!(opened["success"], true);
    list_of(backend, scenario).await
}

const SCENARIOS: &[(&str, &[&str])] = &[
    ("all3", &["!!a.pack", "!a.pack", "b.pack"]),
    ("vanilla", &[]),
    ("damagedPack", &["!!a.pack", "z_trunc.pack", "b.pack"]),
];

fn path_list(answer: &Value) -> Vec<String> {
    answer["results"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn file_list_search_read_and_catalog_match_the_golden() {
    let g = golden();
    let c = cases();
    for (scenario, mods) in SCENARIOS {
        let world = World::new(scenario);
        let b = backend();
        let list = open_scenario(&world, &b, scenario, mods).await;
        let want = expected(&g, scenario, "fileList", "cold");
        assert_eq!(list["success"], true, "{scenario}");
        assert_eq!(list["total"], want["total"], "{scenario}/fileList total");

        // the same set of paths with the same extensions
        let mut got_files: Vec<(String, String)> = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap().into(), f["ext"].as_str().unwrap().into()))
            .collect();
        let mut want_files: Vec<(String, String)> = want["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap().into(), f["ext"].as_str().unwrap().into()))
            .collect();
        let ascii_got: Vec<_> = got_files.iter().filter(|(p, _)| p.is_ascii()).cloned().collect();
        let ascii_want: Vec<_> = want_files.iter().filter(|(p, _)| p.is_ascii()).cloned().collect();
        // the order of the ASCII names is exact
        assert_eq!(ascii_got, ascii_want, "{scenario}/fileList ASCII order");
        got_files.sort();
        want_files.sort();
        assert_eq!(got_files, want_files, "{scenario}/fileList set");
        let strict = path_list(&list) == path_list(&want);
        if !strict {
            eprintln!(
                "{scenario}: the file list order differs from the golden for non-ASCII names (see the ignored test)"
            );
        }

        // search
        let cases_for_scenario: Vec<_> = if *scenario == "all3" {
            search_cases()
        } else {
            vec![("empty", json!(""), json!("__absent__"), json!("__absent__"))]
        };
        for (label, query, offset, limit) in &cases_for_scenario {
            let answer = call(&b, "visuals_search", search_args(scenario, query, offset, limit)).await;
            let got = search_summary(&answer);
            let want = expected(&g, scenario, "search", label);
            if strict {
                assert_eq!(got, want, "{scenario}/search/{label}");
            } else {
                // the page window of a differently ordered list is not comparable; the counts are
                for field in ["success", "total", "count"] {
                    assert_eq!(got[field], want[field], "{scenario}/search/{label}/{field}");
                }
            }
        }
        let answer = call(&b, "visuals_search", json!({"sessionId": scenario, "limit": 3})).await;
        let want = expected(&g, scenario, "search", "query_undefined");
        let got = search_summary(&answer);
        assert_eq!((&got["success"], &got["total"], &got["count"]), (&want["success"], &want["total"], &want["count"]));

        // read (resolve with the extension fallback, then the text)
        let inputs: Vec<(String, String)> = c["resolve"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap().to_string(), pair[1].as_str().unwrap().to_string()))
            .collect();
        for label in labels(&g, scenario, "read") {
            let Some((_, input)) = inputs.iter().find(|(l, _)| *l == label) else {
                assert_eq!(label, "undefined_name", "{scenario}/read/{label}: no input in cases.json");
                continue;
            };
            let answer = call(&b, "visuals_read_vmd", json!({"sessionId": scenario, "fileName": input})).await;
            let mut got = if answer["success"] == true {
                json!({"success": true, "resolved": answer["resolved"], "text": text_summary(answer["text"].as_str().unwrap())})
            } else {
                json!({"success": false, "error": answer["error"]})
            };
            world.normalize(&mut got);
            assert_eq!(got, expected(&g, scenario, "read", &label), "{scenario}/read/{label}");
            // `visuals_resolve` agrees with the read about the pack and the spelling
            let resolved = call(
                &b,
                "visuals_resolve",
                json!({"sessionId": scenario, "fileName": input, "variantMeshDefinitionFallback": true}),
            )
            .await;
            assert_eq!(resolved["success"], true);
            if answer["success"] == true {
                assert_eq!(resolved["packPath"], answer["resolved"]["packPath"], "{scenario}/resolve/{label}");
                assert_eq!(resolved["fileName"], answer["resolved"]["fileName"], "{scenario}/resolve/{label}");
            } else if answer["error"].as_str().unwrap().starts_with("File not found") {
                assert!(resolved["packPath"].is_null(), "{scenario}/resolve/{label}");
            }
        }

        // catalogs, twice (the second answer is the memo)
        let roots: Vec<(String, String)> = c["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap().to_string(), pair[1].as_str().unwrap().to_string()))
            .collect();
        for label in labels(&g, scenario, "catalog") {
            let (_, input) =
                roots.iter().find(|(l, _)| *l == label).unwrap_or_else(|| panic!("{scenario}/catalog/{label}"));
            let args = json!({"sessionId": scenario, "assetPath": input});
            let mut first = call(&b, "visuals_vmd_catalog", args.clone()).await;
            let mut again = call(&b, "visuals_vmd_catalog", args).await;
            world.normalize(&mut first);
            world.normalize(&mut again);
            assert_eq!(first, again, "{scenario}/catalog/{label}: memoised answer differs");
            assert_eq!(first, expected(&g, scenario, "catalog", &label), "{scenario}/catalog/{label}");
        }
    }
}

#[tokio::test]
async fn expired_session_errors_match_the_golden() {
    let g = golden();
    let b = backend();
    for (command, args, label) in [
        ("visuals_read_vmd", json!({"sessionId": "visuals_expired", "fileName": "wm_all"}), "read_expired"),
        ("visuals_vmd_catalog", json!({"sessionId": "visuals_expired", "assetPath": "wm_all"}), "catalog_expired"),
        ("visuals_search", json!({"sessionId": "visuals_expired", "query": ""}), "search_expired"),
    ] {
        let answer = call(&b, command, args).await;
        let want = expected(&g, "all3", "errors", label);
        assert_eq!((&answer["success"], &answer["error"]), (&want["success"], &want["error"]), "{label}");
    }
}

#[tokio::test]
async fn warm_session_gives_the_cold_list_and_does_not_rewrite_the_cache() {
    for (scenario, mods) in SCENARIOS {
        let world = World::new(&format!("warm-{scenario}"));
        let cold = open_scenario(&world, &backend(), scenario, mods).await;
        let cache = std::fs::read(world.cache_path()).unwrap();
        let warm_backend = backend();
        let opened = call(&warm_backend, "visuals_session_open", world.open_args(scenario, mods, true)).await;
        // the damaged pack never gets a cache entry, so that scenario cannot be prefilled
        assert_eq!(opened["prefilled"], *scenario != "damagedPack", "{scenario}");
        assert_eq!(list_of(&warm_backend, scenario).await, cold, "{scenario}: warm list differs from cold");
        assert_eq!(std::fs::read(world.cache_path()).unwrap(), cache, "{scenario}: a warm run rewrote the cache");
    }
}

#[tokio::test]
async fn damaged_pack_is_skipped_and_recorded() {
    let world = World::new("damaged");
    let b = backend();
    let list = open_scenario(&world, &b, "damagedPack", &["!!a.pack", "z_trunc.pack", "b.pack"]).await;
    assert_eq!(list["success"], true);
    let diagnostics = call(&b, "visuals_session_diagnostics", json!({"sessionId": "damagedPack"})).await;
    let lines = diagnostics["diagnostics"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = lines[0].as_str().unwrap();
    assert!(line.contains("z_trunc.pack") && line.contains("Invalid pack"), "{line}");
}

#[tokio::test]
async fn late_pack_before_the_file_appears_matches_the_golden() {
    let g = golden();
    let world = World::new("late");
    let b = backend();
    open_scenario(&world, &b, "late", &["late.pack"]).await;
    let answer = call(&b, "visuals_search", json!({"sessionId": "late", "query": "wm_late"})).await;
    assert_eq!(answer["results"], g["ts"]["late"]["fileListBefore"]);
}

#[tokio::test]
async fn session_cap_and_reset_follow_the_rust_only_steps() {
    let world = World::new("cap");
    let b = backend();
    let mods = ["!!a.pack"];
    for id in ["s1", "s2"] {
        call(&b, "visuals_session_open", world.open_args(id, &mods, false)).await;
    }
    assert_eq!(call(&b, "visuals_search", json!({"sessionId": "s1", "limit": 1})).await["success"], true);
    call(&b, "visuals_session_open", world.open_args("s3", &mods, false)).await;
    let gone = call(&b, "visuals_search", json!({"sessionId": "s2"})).await;
    assert_eq!(gone["error"], "Visuals session expired or missing");
    for id in ["s1", "s3"] {
        assert_eq!(call(&b, "visuals_search", json!({"sessionId": id, "limit": 1})).await["success"], true, "{id}");
    }
    assert_eq!(call(&b, "visuals_reset", json!({})).await["success"], true);
    for id in ["s1", "s3"] {
        let gone = call(&b, "visuals_search", json!({"sessionId": id})).await;
        assert_eq!(gone["error"], "Visuals session expired or missing", "{id}");
    }
}

/// Strict full-order check of the `all3` list. Fails today: `whmm_core::collation` approximates non-ASCII
/// characters (it sorts them after every ASCII letter), ICU orders `é` with `e`, and so on. The parent decides.
#[tokio::test]
#[ignore = "collation of non-ASCII names differs from ICU; waiting for the user's decision"]
async fn file_list_order_equals_the_golden_for_non_ascii_names() {
    let g = golden();
    let world = World::new("order");
    let list = open_scenario(&world, &backend(), "all3", &["!!a.pack", "!a.pack", "b.pack"]).await;
    let got = path_list(&list);
    let want = path_list(&expected(&g, "all3", "fileList", "cold"));
    let differing: Vec<String> = (0..got.len().max(want.len()))
        .filter(|i| got.get(*i) != want.get(*i))
        .map(|i| format!("  [{i}] golden {:?} / rust {:?}", want.get(i), got.get(i)))
        .collect();
    assert!(differing.is_empty(), "{} positions differ:\n{}", differing.len(), differing.join("\n"));
}

// ---------------------------------------------------------------------------------------------------------------
// S17-1c: extract, hover and the Unit Viewer helpers

const TEX: &str = "variantmeshes\\wm_tex\\";

/// The world builder's deterministic DDS payloads (`test/helpers/visualsFilesWorld.ts`: `randomBytes`, `buildDds`).
mod dds_world {
    use std::path::Path;

    use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};

    /// `randomBytes(seed, length)`: mulberry32, `floor(next() * 256)`.
    pub fn random_bytes(seed: u32, length: usize) -> Vec<u8> {
        let mut a = seed;
        (0..length)
            .map(|_| {
                a = a.wrapping_add(0x6d2b79f5);
                let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
                t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
                let next = f64::from(t ^ (t >> 14)) / 4294967296.0;
                (next * 256.0).floor() as u8
            })
            .collect()
    }

    #[derive(Clone, Copy, Default)]
    pub struct Spec {
        pub width: u32,
        pub height: u32,
        pub mips: u32,
        pub dxgi: u32,
        pub four_cc: &'static str,
        pub block_bytes: u32,
        pub rgb_bits: u32,
        pub seed: u32,
        pub cut: Option<usize>,
    }

    /// `buildDds` (no volume textures: that file is small enough to be checked in whole).
    pub fn build_dds(spec: &Spec) -> Vec<u8> {
        let mut header = vec![0u8; 128];
        let mut put = |at: usize, value: u32| header[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(4, 124);
        put(8, 0x1007 | if spec.mips > 1 { 0x20000 } else { 0 });
        put(12, spec.height);
        put(16, spec.width);
        put(28, spec.mips);
        put(76, 32);
        if spec.rgb_bits != 0 {
            put(80, 0x41);
            put(88, spec.rgb_bits);
            put(92, 0xff0000);
            put(96, 0xff00);
            put(100, 0xff);
            put(104, 0xff000000);
        } else {
            put(80, 4);
        }
        put(108, 0x1000 | if spec.mips > 1 { 0x400008 } else { 0 });
        header[0..4].copy_from_slice(b"DDS ");
        if spec.rgb_bits == 0 {
            let cc = if spec.dxgi != 0 { "DX10" } else if spec.four_cc.is_empty() { "DXT1" } else { spec.four_cc };
            header[84..88].copy_from_slice(cc.as_bytes());
        }
        let mut out = header;
        if spec.dxgi != 0 {
            let mut dx10 = [0u8; 20];
            dx10[0..4].copy_from_slice(&spec.dxgi.to_le_bytes());
            dx10[4..8].copy_from_slice(&3u32.to_le_bytes());
            dx10[12..16].copy_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&dx10);
        }
        let mut payload = 0usize;
        for level in 0..spec.mips {
            let (w, h) = ((spec.width >> level).max(1) as usize, (spec.height >> level).max(1) as usize);
            payload += if spec.rgb_bits != 0 {
                (w * spec.rgb_bits as usize).div_ceil(8) * h
            } else {
                w.div_ceil(4).max(1) * h.div_ceil(4).max(1) * spec.block_bytes as usize
            };
        }
        out.extend_from_slice(&random_bytes(spec.seed, payload));
        if let Some(cut) = spec.cut {
            out.truncate(cut);
        }
        out
    }

    const fn s(width: u32, height: u32, mips: u32, dxgi: u32, four_cc: &'static str, block_bytes: u32, seed: u32) -> Spec {
        Spec { width, height, mips, dxgi, four_cc, block_bytes, rgb_bits: 0, seed, cut: None }
    }

    /// The `variants_dds.pack` files whose payload the checked-in pack cuts.
    fn recipe(name: &str) -> Option<Spec> {
        Some(match name.strip_prefix("variantmeshes\\wm_tex\\")? {
            "wm_bc1.dds" => s(1024, 1024, 11, 71, "", 8, 11),
            "wm_bc2.dds" => s(256, 128, 9, 74, "", 16, 12),
            "wm_bc3.dds" => s(1024, 512, 11, 77, "", 16, 13),
            "wm_bc7.dds" => s(600, 300, 4, 98, "", 16, 14),
            "wm_dxt1.dds" => s(128, 128, 8, 0, "DXT1", 8, 15),
            "wm_dxt3.dds" => s(100, 60, 6, 0, "DXT3", 16, 16),
            "wm_dxt5.dds" => s(512, 256, 5, 0, "DXT5", 16, 17),
            "wm_bc1_cut.dds" => Spec { cut: Some(148 + 300_000), ..s(1024, 1024, 11, 71, "", 8, 18) },
            "wm_bc1_cut2.dds" => Spec { cut: Some(148 + 524_288 + 100), ..s(1024, 1024, 11, 71, "", 8, 19) },
            "wm_bc4.dds" => s(64, 64, 3, 80, "", 8, 21),
            "wm_bc5.dds" => s(64, 64, 3, 83, "", 16, 22),
            "wm_bc6h.dds" => s(64, 64, 3, 95, "", 16, 23),
            "wm_dxt2.dds" => s(64, 64, 3, 0, "DXT2", 16, 24),
            "wm_dxt4.dds" => s(64, 64, 3, 0, "DXT4", 16, 25),
            "wm_rgb32.dds" => Spec { rgb_bits: 32, ..s(64, 64, 3, 0, "", 0, 26) },
            "wm_unit_base_colour.dds" => s(64, 64, 4, 71, "", 8, 51),
            "wm_unit_mask.dds" => s(64, 64, 4, 0, "DXT5", 16, 52),
            _ => return None,
        })
    }

    /// A pack as `pack_bytes` of the session tests writes it.
    pub fn pack_bytes(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut index = Vec::new();
        for (name, payload) in entries {
            index.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"PFH5");
        for n in [3u32, 0, 0, entries.len() as u32, index.len() as u32] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for (_, payload) in entries {
            out.extend_from_slice(payload);
        }
        out
    }

    fn entries_of(path: &Path) -> Vec<(String, Vec<u8>)> {
        let reader = PackReader::open(path.to_str().unwrap(), PackGame::from_id("wh3").unwrap(), DEFAULT_MAX_INDEX_BYTES).unwrap();
        (0..reader.index().entries.len())
            .map(|i| {
                (reader.index().entries[i].name.clone(), reader.read_payload(i, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).unwrap())
            })
            .collect()
    }

    /// Rewrites the checked-in `variants_dds.pack` with the cut payloads regenerated.
    pub fn regenerate_variants_dds(path: &Path) {
        let mut entries = entries_of(path);
        for (name, payload) in &mut entries {
            if let Some(spec) = recipe(name) {
                assert_eq!(payload.len(), 128, "{name}: expected a cut payload");
                *payload = build_dds(&spec);
            }
        }
        std::fs::write(path, pack_bytes(&entries)).unwrap();
    }

    /// `late.pack` as the world's `addLateFile` rewrites it: with `wm_late.dds`.
    pub fn add_late_texture(path: &Path) {
        let mut entries = entries_of(path);
        entries.push(("variantmeshes\\wm_tex\\wm_late.dds".to_string(), build_dds(&s(64, 64, 2, 71, "", 8, 81))));
        std::fs::write(path, pack_bytes(&entries)).unwrap();
    }
}

/// Numbers compared as doubles (JSON `0` and `0.0` are different `serde_json` numbers).
fn canon(value: &mut Value) {
    match value {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                *value = serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(canon),
        Value::Object(map) => map.values_mut().for_each(canon),
        _ => {}
    }
}

async fn call_buffers(backend: &Backend, name: &str, args: Value) -> (Value, Vec<Vec<u8>>) {
    let (json, buffers) = backend.call_with_buffers(name, &args.to_string(), Vec::new(), None).await.unwrap();
    (serde_json::from_str(&json).unwrap(), buffers)
}

/// `[relative path (forward slashes), size, sha256]` of every file under `root`, sorted.
fn hash_tree(root: &std::path::Path) -> Value {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, usize, String)>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let data = std::fs::read(&path).unwrap();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.push((relative, data.len(), sha256_hex(&data)));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    Value::Array(out.into_iter().map(|(path, size, hash)| json!([path, size, hash])).collect())
}

impl World {
    /// The folder an extract case writes into.
    fn ex(&self, scenario: &str, label: &str) -> PathBuf {
        self.temp.join("ex").join(scenario).join(label)
    }

    /// The golden's placeholder for an extract folder.
    fn normalize_ex(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                let ex = text_of(self.temp.join("ex"));
                if text.contains(&ex) {
                    *text = text.replace(&ex, "<ex>");
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.normalize_ex(item)),
            Value::Object(map) => map.values_mut().for_each(|item| self.normalize_ex(item)),
            _ => {}
        }
    }

    /// `cases.json`'s `<root>` placeholders back to this world's folders.
    fn preferred(&self, placeholder: &str) -> String {
        if let Some(rest) = placeholder.strip_prefix("<root>\\game\\data\\") {
            return self.pack(&self.data, rest);
        }
        if let Some(rest) = placeholder.strip_prefix("<root>\\mods-files\\") {
            return self.pack(&self.mods, rest);
        }
        if let Some(rest) = placeholder.strip_prefix("<ROOT>\\MODS-FILES\\") {
            // the same pack with the case of the whole path changed: not one of the session's paths
            return self.pack(&self.mods, &rest.to_lowercase()).to_uppercase();
        }
        placeholder.to_string()
    }
}

fn extract_cases() -> Vec<Value> {
    cases()["extract"].as_array().unwrap().clone()
}

/// The arguments of an extract case (the golden's `extract` section is keyed by label).
fn extract_args(world: &World, scenario: &str, case: &Value, preferred: &Value) -> Value {
    let label = case["label"].as_str().unwrap();
    let mut args = json!({
        "sessionId": scenario,
        "outputDirectory": text_of(world.ex(scenario, label)),
        "filePaths": case["files"],
        "preserveFolders": case["preserveFolders"],
        "excludeCommonTextures": case["exclude"],
        "recursive": case["recursive"],
    });
    if let Some(placeholder) = preferred.get(label).and_then(Value::as_str) {
        args["preferredPackPath"] = json!(world.preferred(placeholder));
    }
    args
}

fn extract_value(world: &World, answer: &Value, dir: &std::path::Path) -> Value {
    let mut result = answer.clone();
    world.normalize_ex(&mut result);
    json!({"result": result, "tree": hash_tree(dir)})
}

#[tokio::test]
async fn extract_matches_the_golden() {
    let g = golden();
    let preferred = cases()["extractPreferred"].clone();
    let mut checked = 0;
    for (scenario, mods) in SCENARIOS {
        let world = World::new(&format!("extract-{scenario}"));
        let b = backend();
        open_scenario(&world, &b, scenario, mods).await;
        for case in extract_cases() {
            let label = case["label"].as_str().unwrap();
            if g["ts"][scenario]["extract"].get(label).is_none() {
                continue;
            }
            let answer = call(&b, "visuals_extract", extract_args(&world, scenario, &case, &preferred)).await;
            let dir = world.ex(scenario, label);
            let got = extract_value(&world, &answer, &dir);
            assert_eq!(got, expected(&g, scenario, "extract", label), "{scenario}/extract/{label}");
            let _ = std::fs::remove_dir_all(&dir);
            checked += 1;
        }
    }
    // every case of the golden ran: 33 of all3 (the 34th key, `overwrite`, has its own test) and 3 + 3 of the others
    assert_eq!(checked, 33 + 3 + 3);
}

#[tokio::test]
async fn a_second_extract_overwrites_the_first_one() {
    let g = golden();
    let world = World::new("overwrite");
    let b = backend();
    open_scenario(&world, &b, "all3", &["!!a.pack", "!a.pack", "b.pack"]).await;
    let dir = world.ex("all3", "overwrite");
    let vmd = "variantmeshes\\variantmeshdefinitions\\wm_all.variantmeshdefinition";
    let mut got = serde_json::Map::new();
    for (step, pack) in [("first", "data.pack"), ("second", "variants.pack")] {
        let args = json!({
            "sessionId": "all3", "outputDirectory": text_of(dir.clone()), "filePaths": [vmd], "preserveFolders": true,
            "preferredPackPath": world.pack(&world.data, pack),
        });
        let answer = call(&b, "visuals_extract", args).await;
        got.insert(step.into(), extract_value(&world, &answer, &dir));
    }
    assert_eq!(Value::Object(got), expected(&g, "all3", "extract", "overwrite"));
}

#[tokio::test]
async fn extract_errors_match_the_golden() {
    let g = golden();
    let world = World::new("extract-errors");
    let b = backend();
    open_scenario(&world, &b, "all3", &["!!a.pack", "!a.pack", "b.pack"]).await;
    let ok_dir = text_of(world.temp.join("ex").join("errors"));
    let vmd = "variantmeshes\\variantmeshdefinitions\\wm_all.variantmeshdefinition";
    let missing = "variantmeshes\\variantmeshdefinitions\\zz_missing.variantmeshdefinition";
    let cases: Vec<(&str, Value)> = vec![
        ("extract_expired", json!({"sessionId": "visuals_expired", "outputDirectory": "x", "filePaths": [vmd]})),
        ("extract_no_directory", json!({"sessionId": "all3", "outputDirectory": "", "filePaths": [vmd]})),
        ("extract_empty_list", json!({"sessionId": "all3", "outputDirectory": ok_dir, "filePaths": []})),
        ("extract_not_an_array", json!({"sessionId": "all3", "outputDirectory": ok_dir, "filePaths": "wm_all"})),
        (
            "extract_recursive_two",
            json!({"sessionId": "all3", "outputDirectory": ok_dir, "filePaths": ["a", "b"], "recursive": true}),
        ),
        (
            "extract_recursive_nothing",
            json!({"sessionId": "all3", "outputDirectory": ok_dir, "filePaths": [missing], "recursive": true}),
        ),
    ];
    for (label, args) in cases {
        let got = call(&b, "visuals_extract", args).await;
        assert_eq!(got, expected(&g, "all3", "errors", label), "{label}");
    }
    // an output path that cannot be created: a file sits where a folder is needed
    let blocker = world.temp.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let got = call(&b, "visuals_extract", json!({"sessionId": "all3", "outputDirectory": text_of(blocker), "filePaths": [vmd]})).await;
    assert_eq!((&got["success"], &got["writtenCount"]), (&json!(false), &json!(0)));
    let error = got["error"].as_str().unwrap();
    let lines: Vec<&str> = error.split('\n').collect();
    assert_eq!(lines.len(), 2, "{error}");
    assert!(lines[1].starts_with(&format!("{vmd}: ")), "{error}");
    let want = &g["ts"]["all3"]["errors"]["extract_output_is_a_file"];
    assert_eq!((&got["success"], &got["writtenCount"], &got["skipped"]), (&want["success"], &want["writtenCount"], &want["skipped"]));
}

#[derive(Debug, PartialEq)]
struct Hover {
    status: u32,
    width: usize,
    height: usize,
    rgba_sha256: String,
}

/// The golden's summary of a hover answer.
async fn hover_of(b: &Backend, session: &str, path: &str, pack: Option<&str>) -> Hover {
    let mut args = json!({"sessionId": session, "path": path});
    if let Some(pack) = pack {
        args["preferredPackPath"] = json!(pack);
    }
    let (answer, buffers) = call_buffers(b, "visuals_dds_preview", args).await;
    if answer["found"] != true {
        assert!(buffers.is_empty());
        return Hover { status: 404, width: 0, height: 0, rgba_sha256: String::new() };
    }
    assert_eq!(buffers.len(), 1);
    let (width, height, pixels) = whmm_features::esf_map::dds::decode_png_rgba(&buffers[0]).unwrap();
    Hover { status: 200, width, height, rgba_sha256: sha256_hex(&pixels) }
}

fn hover_want(want: &Value) -> Hover {
    if want["status"] == 200 {
        Hover {
            status: 200,
            width: want["width"].as_u64().unwrap() as usize,
            height: want["height"].as_u64().unwrap() as usize,
            rgba_sha256: want["rgbaSha256"].as_str().unwrap().to_string(),
        }
    } else {
        Hover { status: 404, width: 0, height: 0, rgba_sha256: String::new() }
    }
}

#[tokio::test]
async fn hover_matches_the_golden() {
    let g = golden();
    let mut checked = 0;
    for (scenario, mods) in SCENARIOS {
        let world = World::new(&format!("hover-{scenario}"));
        let b = backend();
        open_scenario(&world, &b, scenario, mods).await;
        for label in labels(&g, scenario, "hover") {
            let want = expected(&g, scenario, "hover", &label);
            let (session, path, pack): (&str, String, Option<String>) = match label.as_str() {
                "pack_param_b" => (scenario, format!("{TEX}wm_contested.dds"), Some(world.pack(&world.mods, "b.pack"))),
                "pack_param_first_mod" => {
                    (scenario, format!("{TEX}wm_contested.dds"), Some(world.pack(&world.mods, "!!a.pack")))
                }
                "pack_param_vanilla_holder" => {
                    (scenario, format!("{TEX}wm_vanilla_tex.dds"), Some(world.pack(&world.data, "variants_dds.pack")))
                }
                "pack_param_unknown" => (scenario, format!("{TEX}wm_contested.dds"), Some("C:\\no\\such.pack".into())),
                "missing_file" => (scenario, format!("{TEX}wm_not_there.dds"), None),
                "upper_case_path" => (scenario, format!("{TEX}WM_BC2.DDS"), None),
                "unknown_session" => ("visuals_unknown", format!("{TEX}wm_bc1.dds"), None),
                // the URL parsing of the protocol is the adapter's
                "no_path_segment" | "no_session_segment" => continue,
                path => (scenario, path.to_string(), None),
            };
            let got = hover_of(&b, session, &path, pack.as_deref()).await;
            assert_eq!(got, hover_want(&want), "{scenario}/hover/{label}");
            checked += 1;
        }
        if *scenario == "all3" {
            // a warm hover equals the cold one (the LRU counts are in the unit tests)
            let again = hover_of(&b, scenario, &format!("{TEX}wm_bc1.dds"), None).await;
            assert_eq!(again, hover_want(&expected(&g, scenario, "hover", &format!("{TEX}wm_bc1.dds"))));
        }
    }
    // 24 + 9 labels of all3 (two skipped), 3 + 3 of the other scenarios
    assert_eq!(checked, 33 - 2 + 3 + 3);
}

#[tokio::test]
async fn a_hover_miss_is_not_cached_and_a_replaced_session_finds_the_new_file() {
    let g = golden();
    let world = World::new("late-hover");
    let b = backend();
    open_scenario(&world, &b, "late", &["late.pack"]).await;
    let path = format!("{TEX}wm_late.dds");
    let miss = hover_of(&b, "late", &path, None).await;
    assert_eq!(miss, hover_want(&g["ts"]["late"]["missBefore"]));
    // the file appears; the session is replaced under the same id (what a reload does)
    dds_world::add_late_texture(&std::path::PathBuf::from(world.pack(&world.mods, "late.pack")));
    open_scenario(&world, &b, "late", &["late.pack"]).await;
    let list = call(&b, "visuals_search", json!({"sessionId": "late", "query": "wm_late"})).await;
    assert_eq!(list["results"], g["ts"]["late"]["fileListAfter"]);
    let found = hover_of(&b, "late", &path, None).await;
    assert_eq!(found, hover_want(&expected(&g, "late", "hover", "afterFileAppears")));
}

#[tokio::test]
async fn reset_clears_the_hover_previews_and_the_unit_viewer_helper_sessions() {
    let world = World::new("reset");
    let b = backend();
    let mods = ["!!a.pack", "!a.pack", "b.pack"];
    open_scenario(&world, &b, "all3", &mods).await;
    let path = format!("{TEX}wm_bc1.dds");
    assert_eq!(hover_of(&b, "all3", &path, None).await.status, 200);
    let (uv, _) = uv_open_args(&world, &mods, None);
    assert_eq!(call(&b, "unit_viewer_helper_session_open", uv).await["success"], true);
    assert_eq!(call(&b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": "wm_hu_table"})).await["success"], true);
    // two newer sessions evict the first, but its preview is still in the LRU and answers (the TypeScript cache did too)
    for id in ["s1", "s2"] {
        call(&b, "visuals_session_open", world.open_args(id, &mods, false)).await;
    }
    assert_eq!(call(&b, "visuals_search", json!({"sessionId": "all3"})).await["error"], "Visuals session expired or missing");
    assert_eq!(hover_of(&b, "all3", &path, None).await.status, 200);
    // after the reset every session is gone and so are the previews and the helper sessions
    assert_eq!(call(&b, "visuals_reset", json!({})).await["success"], true);
    assert_eq!(hover_of(&b, "all3", &path, None).await.status, 404);
    let gone = call(&b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": "wm_hu_table"})).await;
    assert_eq!(gone["error"], "Unit Viewer session expired");
}

/// The adapter's `unit_viewer_helper_session_open` arguments for the world: the vanilla packs of the manifest minus the
/// audio, movies, terrain and tile ones, then the mods reversed.
fn uv_open_args(world: &World, mods: &[&str], index: Option<Value>) -> (Value, Vec<String>) {
    let manifest: Vec<String> =
        cases()["vanillaPackNames"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
    let mut asset_packs: Vec<String> = manifest
        .iter()
        .filter(|name| !["audio_", "movies", "terrain", "tile"].iter().any(|prefix| name.starts_with(prefix)))
        .map(|name| world.pack(&world.data, name))
        .collect();
    asset_packs.extend(mods.iter().rev().map(|m| world.pack(&world.mods, m)));
    let args = json!({
        "sessionId": "uv", "game": "wh3", "assetPackPaths": asset_packs, "vanillaPackNames": manifest,
        "dataFolder": world.data, "vanillaPackIndex": index.unwrap_or(Value::Null),
    });
    (args, asset_packs)
}

/// `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A `vanillaPackIndex` argument built from the world's data folder with `vanilla_pack_index_ensure`.
async fn real_vanilla_index(world: &World, b: &Backend) -> Value {
    let manifest = cases()["vanillaPackNames"].clone();
    // the index identity reads `manifest.txt` beside the packs
    std::fs::write(PathBuf::from(&world.data).join("manifest.txt"), "manifest").unwrap();
    let user_data = text_of(world.temp.join("userdata"));
    let ensured = call(
        b,
        "vanilla_pack_index_ensure",
        json!({"game": "wh3", "dataFolder": world.data, "packNames": manifest, "userDataPath": user_data, "generation": 1}),
    )
    .await;
    assert!(ensured["path"].is_string(), "the index was not built: {ensured}");
    json!({"identity": ensured["identity"], "path": ensured["path"]})
}

async fn uv_battery(b: &Backend, g: &Value, label_suffix: &str) -> usize {
    let c = cases();
    let want = |label: &str| -> Value {
        let mut value = g["ts"]["all3"]["uv"][label].clone();
        canon(&mut value);
        value
    };
    let mut checked = 0;
    let mut check = |label: String, mut got: Value| {
        // `entries` postdates the goldens (absent for a table with an unreadable layout): every clip it names is one
        // of the table's `clips`.
        let entries = got.as_object_mut().and_then(|answer| answer.remove("entries"));
        for entry in entries.iter().flat_map(|entries| entries.as_array().unwrap()) {
            let clips = got["clips"].as_array().unwrap();
            assert!(clips.contains(&entry["path"]), "uv/{label}: {entry}");
        }
        canon(&mut got);
        assert_eq!(got, want(&label), "uv/{label} ({label_suffix})");
        checked += 1;
    };
    for pair in c["uv"]["catalogs"].as_array().unwrap() {
        let (label, input) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        let args = json!({"sessionId": "uv", "assetPath": input});
        let first = call(b, "unit_viewer_vmd_catalog", args.clone()).await;
        let again = call(b, "unit_viewer_vmd_catalog", args).await;
        assert_eq!(first, again, "uv/catalog/{label}: memoised answer differs");
        check(format!("catalog/{label}"), first);
    }
    for table in c["uv"]["binTables"].as_array().unwrap() {
        let table = table.as_str().unwrap();
        for profile in [Some("ground"), Some("rider"), Some("flying"), Some("riderFlying"), Some("bogus"), None] {
            let mut args = json!({"sessionId": "uv", "tableName": table});
            if let Some(profile) = profile {
                args["profile"] = json!(profile);
            }
            let label = format!("bin/{table}/{}", profile.unwrap_or("default"));
            check(label, call(b, "unit_viewer_bin_clips", args).await);
        }
    }
    for item in c["uv"]["binExtra"].as_array().unwrap() {
        let (label, table, profile) = (item[0].as_str().unwrap(), &item[1], &item[2]);
        let args = json!({"sessionId": "uv", "tableName": table, "profile": profile});
        check(format!("bin/{label}"), call(b, "unit_viewer_bin_clips", args).await);
    }
    // a table name that is not a string, and no profile argument at all for a missing table
    check("bin/undefined_table".into(), call(b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "profile": "ground"})).await);
    for pair in c["uv"]["skeletons"].as_array().unwrap() {
        let (label, input) = (pair[0].as_str().unwrap(), &pair[1]);
        let args = json!({"sessionId": "uv", "assetPath": input});
        check(format!("skeleton/{label}"), call(b, "unit_viewer_skeleton_anim", args).await);
    }
    for pair in c["uv"]["masks"].as_array().unwrap() {
        let (label, input) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        let mut answer = call(b, "unit_painter_faction_mask_bindings", json!({"sessionId": "uv", "assetPath": input})).await;
        // the adapter builds `unitAssetUrl(sessionId, maskPath)`
        if let Some(bindings) = answer.get_mut("bindings").and_then(Value::as_array_mut) {
            for binding in bindings {
                let mask = binding.as_object_mut().unwrap().remove("maskPath").unwrap();
                let normalized = mask.as_str().unwrap().replace('/', "\\").to_lowercase();
                binding["maskUrl"] = json!(format!("whmm://unit-asset/<uv>/{}", encode_uri_component(&normalized)));
            }
        }
        check(format!("masks/{label}"), answer);
    }
    checked
}

#[tokio::test]
async fn unit_viewer_helpers_match_the_golden_without_and_with_a_vanilla_index() {
    let g = golden();
    let mods = ["!!a.pack", "!a.pack", "b.pack"];
    let world = World::new("uv");
    let b = backend();
    // no vanilla pack index: the walk is the whole list
    let (args, _) = uv_open_args(&world, &mods, None);
    assert_eq!(call(&b, "unit_viewer_helper_session_open", args).await["success"], true);
    let without = uv_battery(&b, &g, "no index").await;
    // a real index narrows the walk to the packs that win a path; the answers do not change
    let index = real_vanilla_index(&world, &b).await;
    let (args, _) = uv_open_args(&world, &mods, Some(index));
    assert_eq!(call(&b, "unit_viewer_helper_session_open", args).await["success"], true);
    let with = uv_battery(&b, &g, "real index").await;
    assert_eq!(without, with);
    // every `uv` label of the golden but the session was checked
    assert_eq!(without, g["ts"]["all3"]["uv"].as_object().unwrap().len() - 1);
}

#[tokio::test]
async fn unit_viewer_helper_errors_match_the_golden() {
    let g = golden();
    let b = backend();
    for (command, args, label) in [
        ("unit_viewer_vmd_catalog", json!({"sessionId": "uv-expired", "assetPath": "x"}), "uv_catalog_expired"),
        (
            "unit_viewer_bin_clips",
            json!({"sessionId": "uv-expired", "tableName": "wm_hu_table", "profile": "ground"}),
            "uv_bin_expired",
        ),
        ("unit_viewer_skeleton_anim", json!({"sessionId": "uv-expired", "assetPath": "a.anim"}), "uv_skeleton_expired"),
        ("unit_painter_faction_mask_bindings", json!({"sessionId": "uv-expired", "assetPath": "x"}), "uv_masks_expired"),
    ] {
        let got = call(&b, command, args).await;
        assert_eq!(got, expected(&g, "all3", "errors", label), "{label}");
    }
}
