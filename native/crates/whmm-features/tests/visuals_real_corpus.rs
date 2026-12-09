//! S17-1a real-corpus check (not part of the normal run): writes the pure-parser sections of the S17-0 real dump
//! (`catalogs`, `closures`, `anim`, `masks`) in the same JSON-lines format, from the vanilla packs and the profiling mods,
//! read only. The records are compared with the TypeScript oracle by `compareDumps` (`test/helpers/visualsSessionCompare.ts`).
//!
//!   WHMM_S17_SETUP     JSON of the pack lists: `{dataFolder, variants, dataPack, mods, uvVanilla}` (paths; `variants` in the
//!                      TypeScript's collator order, `mods` in `sortByNameAndLoadOrder` order, `uvVanilla` low to high)
//!   WHMM_S17_REAL_DIR  output folder
//!
//!   cargo test --release -p whmm-features --test visuals_real_corpus -- --ignored --nocapture
//!
//! Not written here (they need the resolution layer or the handlers): the `contested` lists, the `selfcheck` records, the
//! `closure-real` records and the sample payloads.
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::rc::Rc;
use std::time::Instant;

use serde_json::{json, Value};
use whmm_core::js::cmp_utf16;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_features::visuals::dependencies::{
    collect_visual_dependency_closure, get_supported_visual_dependency_extension, normalize_pack_file_path_key,
    ResolvedVisualDependency, SupportedExtension,
};
use whmm_features::visuals::normalize_pack_file_path;
use whmm_features::visuals::to_variant_mesh_definition_path;
use whmm_features::visuals::tw_anim_bin::{extract_bin_anim_clip_paths, pick_bin_standing_entry, AnimationProfile};
use whmm_features::visuals::tw_anim_skeleton::parse_tw_anim_skeleton;
use whmm_features::visuals::variant_mesh::{build_variant_mesh_catalog, ReadResult};

mod common;
use common::{canonical_sha, decode_text, mask_bindings};

const VISUALS_EXTENSIONS: &[&str] = &[".xml.material", ".variantmeshdefinition", ".wsmodel", ".rigid_model_v2", ".dds"];
const UV_EXTENSIONS: &[&str] = &[".xml.material", ".variantmeshdefinition", ".wsmodel", ".bin", ".anim"];

/// One pack's index, filtered by name like the harness's `loadIdx`.
struct Idx {
    path: String,
    reader: Rc<PackReader>,
    is_mod: bool,
    names: Vec<String>,
    exact: HashSet<String>,
    by_key: HashMap<String, String>,
    entries: HashMap<String, usize>,
}

impl Idx {
    fn build(path: &str, reader: &Rc<PackReader>, is_mod: bool, extensions: &[&str]) -> Idx {
        let mut idx = Idx {
            path: path.to_string(),
            reader: reader.clone(),
            is_mod,
            names: Vec::new(),
            exact: HashSet::new(),
            by_key: HashMap::new(),
            entries: HashMap::new(),
        };
        for (i, entry) in reader.index().entries.iter().enumerate() {
            let lowered = entry.name.to_lowercase();
            if !extensions.iter().any(|e| lowered.ends_with(e)) {
                continue;
            }
            idx.names.push(entry.name.clone());
            idx.exact.insert(entry.name.clone());
            idx.entries.entry(entry.name.clone()).or_insert(i);
            idx.by_key.entry(normalize_pack_file_path_key(&entry.name)).or_insert_with(|| entry.name.clone());
        }
        idx
    }

    fn find(&self, target: &str) -> Option<&str> {
        if self.exact.contains(target) {
            return self.exact.get(target).map(String::as_str);
        }
        self.by_key.get(&normalize_pack_file_path_key(target)).map(String::as_str)
    }
}

/// `completeRequest`.
fn complete_request(file_name: &str, vmd_fallback: bool) -> String {
    let mut requested = normalize_pack_file_path(file_name);
    if requested.is_empty() || !vmd_fallback {
        return requested;
    }
    let lowered = requested.to_lowercase();
    let other_extension = lowered
        .rsplit_once('.')
        .is_some_and(|(_, ext)| !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        && !lowered.ends_with(".variantmeshdefinition");
    if !other_extension {
        requested = to_variant_mesh_definition_path(&requested);
    }
    requested
}

/// A search order (highest priority first) with a text cache.
struct Model {
    order: Vec<Idx>,
    texts: HashMap<(usize, String), Option<String>>,
}

impl Model {
    fn resolve(&self, file_name: &str, vmd_fallback: bool) -> Option<(usize, String)> {
        let requested = complete_request(file_name, vmd_fallback);
        if requested.is_empty() {
            return None;
        }
        self.order.iter().enumerate().find_map(|(i, pack)| pack.find(&requested).map(|n| (i, n.to_string())))
    }

    /// `readTextAt`: a read error is no text.
    fn text(&mut self, pack: usize, name: &str) -> Option<String> {
        let key = (pack, name.to_string());
        if let Some(cached) = self.texts.get(&key) {
            return cached.clone();
        }
        let idx = &self.order[pack];
        let text = idx
            .entries
            .get(name)
            .and_then(|&i| idx.reader.read_payload(i, 1 << 30).ok())
            .map(|bytes| decode_text(&bytes));
        self.texts.insert(key, text.clone());
        text
    }

    /// The vmd roots as `rootsOf`: one per key, the last spelling in low-to-high order, sorted.
    fn roots(&self, low_to_high: &[usize]) -> Vec<String> {
        let mut order: Vec<String> = Vec::new();
        let mut spelling: HashMap<String, String> = HashMap::new();
        for &p in low_to_high {
            for name in &self.order[p].names {
                if !name.to_lowercase().ends_with(".variantmeshdefinition") {
                    continue;
                }
                let key = normalize_pack_file_path_key(name);
                if spelling.insert(key.clone(), name.clone()).is_none() {
                    order.push(key);
                }
            }
        }
        let mut roots: Vec<String> = order.into_iter().map(|k| spelling.remove(&k).unwrap()).collect();
        roots.sort_by(|a, b| cmp_utf16(a, b));
        roots
    }
}

fn paths(setup: &Value, key: &str) -> Vec<String> {
    setup[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}

fn open(path: &str, cache: &mut HashMap<String, Rc<PackReader>>) -> Rc<PackReader> {
    cache
        .entry(path.to_string())
        .or_insert_with(|| {
            Rc::new(
                PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
                    .unwrap_or_else(|e| panic!("{path}: {e}")),
            )
        })
        .clone()
}

struct Out {
    dir: String,
    counts: HashMap<&'static str, usize>,
}

impl Out {
    fn write(&mut self, file: &'static str, record: Value) {
        let mut f =
            std::fs::OpenOptions::new().create(true).append(true).open(format!("{}/{file}.jsonl", self.dir)).unwrap();
        writeln!(f, "{}", serde_json::to_string(&record).unwrap()).unwrap();
        *self.counts.entry(file).or_default() += 1;
    }
}

fn is_walked(extension: Option<SupportedExtension>) -> bool {
    matches!(
        extension,
        Some(SupportedExtension::VariantMeshDefinition | SupportedExtension::WsModel | SupportedExtension::XmlMaterial)
    )
}

#[test]
#[ignore = "reads the game packs and the profiling mods: set WHMM_S17_SETUP and WHMM_S17_REAL_DIR"]
fn write_pure_parser_sections() {
    let (Ok(setup), Ok(dir)) = (std::env::var("WHMM_S17_SETUP"), std::env::var("WHMM_S17_REAL_DIR")) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["catalogs", "closures", "anim", "masks"] {
        let _ = std::fs::remove_file(format!("{dir}/{file}.jsonl"));
    }
    let setup: Value = serde_json::from_slice(&std::fs::read(setup).unwrap()).unwrap();
    let mut out = Out { dir, counts: HashMap::new() };
    let mut readers: HashMap<String, Rc<PackReader>> = HashMap::new();
    let start = Instant::now();

    // The Visuals session's list, low to high: variants*, data.pack, the sorted mods. D-PRIORITY order: the mods first
    // (sorted), then the vanilla packs in today's relative order (data.pack first, the variants backwards).
    let variants = paths(&setup, "variants");
    let data_pack = setup["dataPack"].as_str().map(str::to_string);
    let mods = paths(&setup, "mods");
    let visuals_model = |with_mods: bool, readers: &mut HashMap<String, Rc<PackReader>>| -> (Model, Vec<usize>) {
        let mut low_to_high: Vec<(String, bool)> = variants.iter().map(|p| (p.clone(), false)).collect();
        low_to_high.extend(data_pack.iter().map(|p| (p.clone(), false)));
        if with_mods {
            low_to_high.extend(mods.iter().map(|p| (p.clone(), true)));
        }
        let idxs: Vec<Idx> =
            low_to_high.iter().map(|(p, m)| Idx::build(p, &open(p, readers), *m, VISUALS_EXTENSIONS)).collect();
        let mut order_of: Vec<usize> = (0..idxs.len()).filter(|&i| idxs[i].is_mod).collect();
        order_of.extend((0..idxs.len()).rev().filter(|&i| !idxs[i].is_mod));
        // Keep `low_to_high` indexes for `roots`; the model's own order is the D-PRIORITY order.
        let positions: Vec<usize> =
            (0..idxs.len()).map(|low| order_of.iter().position(|&o| o == low).unwrap()).collect();
        let mut slots: Vec<Option<Idx>> = idxs.into_iter().map(Some).collect();
        let order = order_of.iter().map(|&i| slots[i].take().unwrap()).collect();
        (Model { order, texts: HashMap::new() }, positions)
    };

    // ---- catalogs and closures
    for (label, with_mods) in [("vanilla", false), ("all", true)] {
        let (mut model, low_to_high) = visuals_model(with_mods, &mut readers);
        let roots = model.roots(&low_to_high);
        println!("[s17-1a] {label}: {} vmd roots ({:?})", roots.len(), start.elapsed());
        for root in &roots {
            let catalog = {
                let model = std::cell::RefCell::new(&mut model);
                build_variant_mesh_catalog(root, |p| {
                    let mut model = model.borrow_mut();
                    match model.resolve(p, true) {
                        Some((pack, name)) => model.text(pack, &name).map_or(ReadResult::Missing, ReadResult::Text),
                        None => ReadResult::Missing,
                    }
                })
            };
            let value = serde_json::to_value(&catalog).unwrap();
            out.write(
                "catalogs",
                json!({
                    "id": format!("catalog/{label}/{}", normalize_pack_file_path_key(root)),
                    "kind": "catalog",
                    "sha256": canonical_sha(&json!({"catalog": value})),
                    "slots": catalog.slots.len(),
                    "diagnostics": catalog.diagnostics.len(),
                }),
            );
        }
        println!("[s17-1a] catalogs/{label} done ({:?})", start.elapsed());
        for root in &roots {
            let closure = {
                let model = std::cell::RefCell::new(&mut model);
                collect_visual_dependency_closure(root, |requested| {
                    let mut model = model.borrow_mut();
                    let extension = get_supported_visual_dependency_extension(requested);
                    let (pack, name) =
                        model.resolve(requested, extension == Some(SupportedExtension::VariantMeshDefinition))?;
                    let text = if is_walked(get_supported_visual_dependency_extension(&name)) {
                        model.text(pack, &name)
                    } else {
                        None
                    };
                    Some(ResolvedVisualDependency { resolved_path: name, text })
                })
            };
            out.write(
                "closures",
                json!({
                    "id": format!("closure/{label}/{}", normalize_pack_file_path_key(root)),
                    "kind": "closure",
                    "sha256": canonical_sha(&json!({"paths": closure.paths, "missing": closure.missing})),
                    "paths": closure.paths.len(),
                    "missing": closure.missing.len(),
                }),
            );
        }
        println!("[s17-1a] closures/{label} done ({:?})", start.elapsed());
    }

    // ---- the Unit Viewer order, highest priority first: the sorted mods, then the vanilla packs backwards
    let uv_vanilla = paths(&setup, "uvVanilla");
    let mut uv_order: Vec<Idx> =
        mods.iter().map(|p| Idx::build(p, &open(p, &mut readers), true, UV_EXTENSIONS)).collect();
    uv_order.extend(uv_vanilla.iter().rev().map(|p| Idx::build(p, &open(p, &mut readers), false, UV_EXTENSIONS)));
    println!("[s17-1a] unit viewer index done ({:?})", start.elapsed());
    let mut uv = Model { order: uv_order, texts: HashMap::new() };

    // ---- anim: the winner of every bin and skeleton, parsed from the pack bytes
    let wanted = |name: &str| {
        let l = name.to_lowercase();
        let file_in = |folder: &str, ext: &str| {
            l.strip_prefix(folder)
                .is_some_and(|rest| !rest.contains('\\') && rest.len() > ext.len() && rest.ends_with(ext))
        };
        file_in("animations\\database\\battle\\bin\\", ".bin")
            || file_in("animations\\skeletons\\", ".anim")
            || l.rsplit_once('\\')
                .is_some_and(|(dir, file)| dir.ends_with("\\tech") && file.len() > 5 && file.ends_with(".anim"))
    };
    let mut winners: HashMap<String, (usize, String)> = HashMap::new();
    for (p, pack) in uv.order.iter().enumerate().rev() {
        for name in &pack.names {
            if wanted(name) {
                winners.insert(normalize_pack_file_path_key(name), (p, name.clone()));
            }
        }
    }
    let mut keys: Vec<&String> = winners.keys().collect();
    keys.sort_by(|a, b| cmp_utf16(a, b));
    let (mut bins, mut skeletons) = (0, 0);
    for key in keys {
        let (p, name) = &winners[key];
        let idx = &uv.order[*p];
        let Some(&entry) = idx.entries.get(name) else { continue };
        let Ok(bytes) = idx.reader.read_payload(entry, 1 << 30) else {
            out.write("anim", json!({"id": format!("read-error/{key}"), "kind": "read-error", "sha256": "unreadable"}));
            continue;
        };
        if name.to_lowercase().ends_with(".bin") {
            bins += 1;
            let clips = extract_bin_anim_clip_paths(&bytes);
            let mut standing = serde_json::Map::new();
            for (label, profile) in [
                ("ground", AnimationProfile::Ground),
                ("rider", AnimationProfile::Rider),
                ("flying", AnimationProfile::Flying),
                ("riderFlying", AnimationProfile::RiderFlying),
            ] {
                let value = match pick_bin_standing_entry(&bytes, profile) {
                    Some(s) => {
                        let mut o = serde_json::Map::new();
                        o.insert("clip".into(), s.clip.into());
                        if let Some(m) = s.metadata_path {
                            o.insert("metadataPath".into(), m.into());
                        }
                        Value::Object(o)
                    }
                    None => Value::Null,
                };
                standing.insert(label.into(), value);
            }
            let standing = Value::Object(standing);
            out.write(
                "anim",
                json!({
                    "id": format!("bin/{key}"),
                    "kind": "bin",
                    "sha256": canonical_sha(&json!({"clips": clips, "standing": standing})),
                    "packPath": idx.path,
                    "clipCount": clips.len(),
                    "standing": standing,
                }),
            );
        } else {
            skeletons += 1;
            match parse_tw_anim_skeleton(&bytes) {
                Ok(bones) => {
                    let mut sums = [0.0f64; 7];
                    for bone in &bones {
                        for i in 0..3 {
                            sums[i] += bone.translation[i];
                        }
                        for i in 0..4 {
                            sums[3 + i] += bone.rotation[i];
                        }
                    }
                    let structure: Vec<Value> = bones.iter().map(|b| json!([b.name, b.parent])).collect();
                    out.write(
                        "anim",
                        json!({
                            "id": format!("skeleton/{key}"),
                            "kind": "skeleton",
                            "sha256": canonical_sha(&serde_json::to_value(&bones).unwrap()),
                            "packPath": idx.path,
                            "boneCount": bones.len(),
                            "first": bones.first().map(|b| b.name.clone()),
                            "last": bones.last().map(|b| b.name.clone()),
                            "structureSha256": canonical_sha(&Value::Array(structure)),
                            "floatSums": sums,
                        }),
                    );
                }
                Err(error) => out.write(
                    "anim",
                    json!({
                        "id": format!("skeleton/{key}"),
                        "kind": "skeleton",
                        "sha256": canonical_sha(&json!({"error": error})),
                        "packPath": idx.path,
                        "error": error,
                    }),
                ),
            }
        }
    }
    println!("[s17-1a] anim: {bins} bins, {skeletons} skeletons ({:?})", start.elapsed());

    // ---- masks: every vmd root of the vanilla and the all-mods models, over the Unit Viewer order
    let mut all_roots: Vec<String> = Vec::new();
    for with_mods in [false, true] {
        let (model, low_to_high) = visuals_model(with_mods, &mut readers);
        all_roots.extend(model.roots(&low_to_high));
    }
    let unique: HashSet<String> = all_roots.into_iter().collect();
    let mut roots: Vec<String> = unique.into_iter().collect();
    roots.sort_by(|a, b| cmp_utf16(a, b));
    for root in &roots {
        let bindings = {
            let uv = std::cell::RefCell::new(&mut uv);
            mask_bindings(root, &mut |requested| {
                let mut uv = uv.borrow_mut();
                let (pack, name) = uv.resolve(&normalize_pack_file_path(requested).to_lowercase(), false)?;
                uv.text(pack, &name)
            })
        };
        out.write(
            "masks",
            json!({
                "id": format!("masks/{}", normalize_pack_file_path_key(root)),
                "kind": "masks",
                "sha256": canonical_sha(&Value::Array(bindings.clone())),
                "count": bindings.len(),
            }),
        );
    }
    println!("[s17-1a] masks: {} roots ({:?})", roots.len(), start.elapsed());
    println!("[s17-1a] records: {:?}", out.counts);
}
