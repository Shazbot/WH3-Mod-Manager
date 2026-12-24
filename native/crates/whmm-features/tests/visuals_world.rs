// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! S17-0 golden, pure-parser part: the Visuals catalogs, the animation bins and skeletons and the faction mask
//! bindings of the synthetic world, over an in-memory reader (no pack code, no sessions).
//!
//! `fixtures/visuals/blob.bin` + `index.json` hold the world's non-DDS files (read out of the packs the TypeScript golden
//! test exports with `WHMM_S17_EXPORT_WORLD`). The expected values are
//! `test/fixtures/visualsSessionSyntheticGolden.json`: `expectedRust.overrides[<key>].value` when the key has one,
//! else the TypeScript value.
//!
//! Skipped on purpose (they need the resolution layer or the handlers, which come later): the `damagedPack`, `vanilla`
//! and `late` scenarios, handler argument checks (empty or missing paths, invalid names and profiles, `bogus`), extract,
//! hover, the file list, resolve, search and read, and the table-name lookups of `binExtra` (case-insensitive names,
//! `.bin.bin`). The tech fallback cases run over every file of the world as the candidate list.
use std::collections::HashMap;

use serde_json::Value;
use whmm_features::visuals::normalize_pack_file_path;
use whmm_features::visuals::to_variant_mesh_definition_path;
use whmm_features::visuals::tw_anim_bin::{extract_bin_anim_clip_paths, pick_bin_standing_entry, AnimationProfile};
use whmm_features::visuals::tw_anim_skeleton::{find_tech_animation_fallback, parse_tw_anim_skeleton};
use whmm_features::visuals::variant_mesh::{build_variant_mesh_catalog, ReadResult};

mod common;
use common::{decode_text, mask_bindings};

struct File {
    pack: String,
    path: String,
    bytes: Vec<u8>,
}

fn dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn load_world() -> Vec<File> {
    let index: Value =
        serde_json::from_slice(&std::fs::read(dir().join("tests/fixtures/visuals/index.json")).unwrap()).unwrap();
    let blob = std::fs::read(dir().join("tests/fixtures/visuals/blob.bin")).unwrap();
    index
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let offset = e["offset"].as_u64().unwrap() as usize;
            let length = e["length"].as_u64().unwrap() as usize;
            File {
                pack: e["pack"].as_str().unwrap().to_string(),
                path: e["path"].as_str().unwrap().to_string(),
                bytes: blob[offset..offset + length].to_vec(),
            }
        })
        .collect()
}

fn load_golden() -> Value {
    let root = dir().join("../../../test/fixtures/visualsSessionSyntheticGolden.json");
    serde_json::from_slice(&std::fs::read(root).unwrap()).unwrap()
}

/// Packs in search order: the mods in sorted order (the first sorted mod wins), then `data.pack`, then the `variants*`
/// packs backwards in collator order (`_` sorts before `.`, which sorts before digits: `variants_dds`, `variants`,
/// `variants2` ascending), as `visuals_session` searches and the S17-0 golden orders them.
const SEARCH_ORDER: &[&str] =
    &["!!a.pack", "!a.pack", "b.pack", "data.pack", "variants2.pack", "variants.pack", "variants_dds.pack"];

/// The Unit Viewer helpers' order: the first sorted mod, then the vanilla packs of the manifest backwards
/// (`data.pack` is first in the manifest, so it comes last).
const UV_SEARCH_ORDER: &[&str] =
    &["!!a.pack", "!a.pack", "b.pack", "variants_dds.pack", "variants2.pack", "variants.pack", "data.pack"];

struct World {
    order: &'static [&'static str],
    files: Vec<File>,
    /// lower-cased normalized path to file index, per pack in search order.
    by_key: HashMap<(usize, String), usize>,
}

impl World {
    fn new(order: &'static [&'static str]) -> World {
        let files = load_world();
        let mut by_key = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            if let Some(rank) = order.iter().position(|p| *p == f.pack) {
                by_key.entry((rank, normalize_pack_file_path(&f.path).to_lowercase())).or_insert(i);
            }
        }
        World { order, files, by_key }
    }

    /// `findPackedFileCaseInsensitive` over the packs in order.
    fn find(&self, path: &str) -> Option<&File> {
        let key = normalize_pack_file_path(path).to_lowercase();
        (0..self.order.len()).find_map(|rank| self.by_key.get(&(rank, key.clone())).map(|&i| &self.files[i]))
    }

    /// The Visuals reader: the `.variantmeshdefinition` fallback, then the first pack that has the file.
    fn visuals_read(&self, path: &str) -> ReadResult {
        let mut requested = normalize_pack_file_path(path);
        if requested.is_empty() {
            return ReadResult::Missing;
        }
        let lowered = requested.to_lowercase();
        let has_other_extension = lowered
            .rsplit_once('.')
            .is_some_and(|(_, ext)| !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            && !lowered.ends_with(".variantmeshdefinition");
        if !has_other_extension {
            requested = to_variant_mesh_definition_path(&requested);
        }
        self.find(&requested).map_or(ReadResult::Missing, |f| ReadResult::Text(decode_text(&f.bytes)))
    }

    /// The Unit Viewer reader: no fallback. Returns the stored name and the bytes.
    fn uv_asset(&self, path: &str) -> Option<&File> {
        let normalized = normalize_pack_file_path(path);
        (!normalized.is_empty()).then(|| self.find(&normalized)).flatten()
    }
}

/// Deep equality where numbers compare as f64 (the golden prints `1`, serde prints `1.0`).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn expected<'a>(golden: &'a Value, scenario: &str, section: &str, label: &str) -> &'a Value {
    let key = format!("{scenario}/{section}/{label}");
    match golden["expectedRust"]["overrides"].get(&key) {
        Some(o) => &o["value"],
        None => &golden["ts"][scenario][section][label],
    }
}

fn cases() -> Value {
    // The labels and inputs of the world's cases, as the TypeScript test exported them.
    let golden = load_golden();
    golden["ts"]["all3"].clone()
}

#[test]
fn visuals_catalogs_match_the_golden() {
    let world = World::new(SEARCH_ORDER);
    let golden = load_golden();
    let all3 = cases();
    let mut checked = 0;
    for (label, ts) in all3["catalog"].as_object().unwrap() {
        // Handler argument check (`Missing variantmeshdefinition path`), not part of the catalog.
        if label == "empty_path" {
            continue;
        }
        let want = expected(&golden, "all3", "catalog", label);
        assert_eq!(want["success"], true, "{label}: {ts}");
        let path = catalog_path(&golden, label);
        let got = build_variant_mesh_catalog(&path, |p| world.visuals_read(p));
        let got = serde_json::to_value(&got).unwrap();
        assert!(same(&want["catalog"], &got), "catalog {label}\nwant {}\n got {got}", want["catalog"]);
        checked += 1;
    }
    assert_eq!(checked, 20);
}

/// The asset path of a catalog label (the golden keeps results, the inputs are in each catalog's `assetPath`).
fn catalog_path(golden: &Value, label: &str) -> String {
    match label {
        "no_extension_fallback" => "wm_all".to_string(),
        _ => golden["ts"]["all3"]["catalog"][label]["catalog"]["assetPath"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| panic!("no assetPath for {label}")),
    }
}

#[test]
fn unit_viewer_catalogs_match_the_golden() {
    let world = World::new(UV_SEARCH_ORDER);
    let golden = load_golden();
    let mut checked = 0;
    for (label, ts) in golden["ts"]["all3"]["uv"].as_object().unwrap() {
        let Some(name) = label.strip_prefix("catalog/") else { continue };
        if name == "empty_path" {
            continue;
        }
        let want = expected(&golden, "all3", "uv", label);
        let asset = if name == "no_extension_is_not_completed" { "wm_all" } else { name };
        let path = if name == "no_extension_is_not_completed" {
            asset.to_string()
        } else {
            golden["ts"]["all3"]["uv"][label]["catalog"]["assetPath"].as_str().unwrap_or(asset).to_string()
        };
        let got = build_variant_mesh_catalog(&path, |p| {
            world.uv_asset(p).map_or(ReadResult::Missing, |f| ReadResult::Text(decode_text(&f.bytes)))
        });
        let got = serde_json::to_value(&got).unwrap();
        assert!(same(&want["catalog"], &got), "uv catalog {label}\nwant {}\n got {got}\n{ts}", want["catalog"]);
        checked += 1;
    }
    assert_eq!(checked, 21);
}

#[test]
fn bin_clips_and_standing_entries_match_the_golden() {
    let world = World::new(UV_SEARCH_ORDER);
    let golden = load_golden();
    let mut checked = 0;
    for table in ["wm_hu_table", "wm_v2_table", "wm_bad_table", "wm_noanim_table"] {
        let file = world.uv_asset(&format!("animations\\database\\battle\\bin\\{table}.bin")).unwrap();
        for profile in ["ground", "rider", "flying", "riderFlying", "default"] {
            let want = expected(&golden, "all3", "uv", &format!("bin/{table}/{profile}"));
            let family = AnimationProfile::from_name(if profile == "default" { "ground" } else { profile }).unwrap();
            let standing = pick_bin_standing_entry(&file.bytes, family);
            let mut got = serde_json::json!({
                "success": true,
                "clips": extract_bin_anim_clip_paths(&file.bytes),
                "fragmentPath": format!("animations/database/battle/bin/{table}.bin"),
            });
            if let Some(s) = standing {
                got["standingClip"] = s.clip.into();
                if let Some(m) = s.metadata_path {
                    got["standingClipMetadataPath"] = m.into();
                }
            }
            assert!(same(want, &got), "bin {table}/{profile}\nwant {want}\n got {got}");
            checked += 1;
        }
    }
    assert_eq!(checked, 20);
}

fn skeleton_result(world: &World, path: &str) -> Value {
    let normalized = normalize_pack_file_path(path);
    if !normalized.to_lowercase().ends_with(".anim") {
        return serde_json::json!({"success": false, "error": "Not an animation path"});
    }
    let mut asset = world.uv_asset(&normalized);
    let lowered = normalized.to_lowercase();
    let in_tech = lowered
        .rsplit_once('\\')
        .is_some_and(|(folder, name)| folder.ends_with("\\tech") && name.ends_with(".anim") && name.len() > 5);
    if asset.is_none() && in_tech {
        let folder = &lowered[..lowered.rfind('\\').unwrap() + 1];
        let available: Vec<&str> = world
            .files
            .iter()
            .filter(|f| f.path.to_lowercase().replace('/', "\\").starts_with(folder))
            .map(|f| f.path.as_str())
            .collect();
        if let Some(fallback) = find_tech_animation_fallback(&normalized, available) {
            asset = world.uv_asset(&fallback);
        }
    }
    let Some(asset) = asset else { return serde_json::json!({"success": false, "error": "Animation not found"}) };
    match parse_tw_anim_skeleton(&asset.bytes) {
        Ok(bones) => serde_json::json!({"success": true, "bones": bones, "resolvedPath": asset.path}),
        Err(error) => serde_json::json!({"success": false, "error": error}),
    }
}

#[test]
fn skeletons_match_the_golden() {
    let world = World::new(UV_SEARCH_ORDER);
    let golden = load_golden();
    let mut checked = Vec::new();
    for label in golden["ts"]["all3"]["uv"].as_object().unwrap().keys() {
        let Some(name) = label.strip_prefix("skeleton/") else { continue };
        let want = expected(&golden, "all3", "uv", label);
        let path = SKELETON_PATHS.iter().find(|(l, _)| *l == name).map(|(_, p)| *p);
        let Some(path) = path else { continue };
        let got = skeleton_result(&world, path);
        assert!(same(want, &got), "skeleton {name}\nwant {want}\n got {got}");
        checked.push(name.to_string());
    }
    assert_eq!(checked.len(), 17, "{checked:?}");
}

/// `uv.skeletons` of the exported cases (the golden has labels only).
const SKELETON_PATHS: &[(&str, &str)] = &[
    ("v8", "animations\\skeletons\\wm_skel_v8.anim"),
    ("v6", "animations\\skeletons\\wm_skel_v6.anim"),
    ("v7", "animations\\skeletons\\wm_skel_v7.anim"),
    ("unsupported_version", "animations\\skeletons\\wm_skel_v3.anim"),
    ("truncated", "animations\\skeletons\\wm_skel_cut.anim"),
    ("upper_case_path", "animations\\skeletons\\WM_SKEL_V8.ANIM"),
    ("forward_slashes", "animations/skeletons/wm_skel_v8.anim"),
    ("not_an_animation", "animations\\skeletons\\wm_skel_v8.txt"),
    ("missing", "animations\\skeletons\\wm_missing.anim"),
    ("missing_in_tech_folder_found_by_fallback", "variantmeshes\\wh_variantmodels\\wm\\tech\\wm_requested.anim"),
    ("tech_direct", "variantmeshes\\wh_variantmodels\\wm\\tech\\wm_actual.anim"),
    ("tech_two_candidates", "variantmeshes\\wh_variantmodels\\wm2\\tech\\three.anim"),
    ("tech_fallback_in_mod", "variantmeshes\\wh_variantmodels\\wmmod\\tech\\mod_requested.anim"),
    ("tech_candidates_in_two_packs", "variantmeshes\\wh_variantmodels\\wm4\\tech\\q.anim"),
    ("tech_same_file_in_two_packs", "variantmeshes\\wh_variantmodels\\wm5\\tech\\w.anim"),
    ("tech_folder_without_anims", "variantmeshes\\wh_variantmodels\\wm3\\tech\\none.anim"),
    ("tech_requested_not_in_tech_folder", "variantmeshes\\wh_variantmodels\\wm\\techx\\wm_actual.anim"),
];

#[test]
fn faction_mask_bindings_match_the_golden() {
    let world = World::new(UV_SEARCH_ORDER);
    let golden = load_golden();
    let roots = [
        ("tree", "variantmeshes\\variantmeshdefinitions\\wm_tree.variantmeshdefinition"),
        ("all", "variantmeshes\\variantmeshdefinitions\\wm_all.variantmeshdefinition"),
        ("cycle_a", "variantmeshes\\variantmeshdefinitions\\wm_cycle_a.variantmeshdefinition"),
        ("wsmodel_root", "variantmeshes\\wm_models\\wm_unit.wsmodel"),
        ("material_root", "variantmeshes\\wm_models\\wm_unit.xml.material"),
        ("half_material_root", "variantmeshes\\wm_models\\wm_half.xml.material"),
        ("unsupported_root", "variantmeshes\\wm_parts\\unit.rigid_model_v2"),
        ("missing", "variantmeshes\\variantmeshdefinitions\\zz_missing.variantmeshdefinition"),
    ];
    for (label, root) in roots {
        let want = expected(&golden, "all3", "uv", &format!("masks/{label}"));
        let got = serde_json::json!({
            "success": true,
            "bindings": mask_bindings(root, &mut |p| world.uv_asset(p).map(|f| decode_text(&f.bytes))),
        });
        // The golden's mask URL is `whmm://unit-asset/<uv>/<encoded path>`; compare the path.
        let mut want = want.clone();
        for b in want["bindings"].as_array_mut().unwrap() {
            let url = b["maskUrl"].as_str().unwrap().to_string();
            let encoded = url.strip_prefix("whmm://unit-asset/<uv>/").unwrap();
            b.as_object_mut().unwrap().remove("maskUrl");
            b["maskPath"] = encoded.replace("%5C", "\\").into();
        }
        assert!(same(&want, &got), "masks {label}\nwant {want}\n got {got}");
    }
}

#[test]
fn canonical_number_formatting_is_ecmascripts() {
    // `String(Number(input))` printed by node 24.
    let cases: &[(&str, &str)] = &[
        ("1.36048126220703125", "1.3604812622070312"),
        ("0.071216583251953125", "0.07121658325195312"),
        ("0.70230865478515625", "0.7023086547851562"),
        ("0.1", "0.1"),
        ("-0", "0"),
        ("1e21", "1e+21"),
        ("1e-7", "1e-7"),
        ("123456789012345680000", "123456789012345680000"),
        ("5e-324", "5e-324"),
        ("0.000001", "0.000001"),
        ("1.7976931348623157e308", "1.7976931348623157e+308"),
        ("9007199254740993", "9007199254740992"),
        ("-1.5", "-1.5"),
    ];
    for (input, want) in cases {
        assert_eq!(common::js_number(input.parse().unwrap()), *want, "{input}");
    }
}
