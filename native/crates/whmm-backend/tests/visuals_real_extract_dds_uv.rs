//! S17-1c real-corpus check (not part of the normal run): the extract, DDS hover and Unit Viewer helper parts of the S17-0
//! real dump, produced by the Rust commands over the game packs and the profiling mods (read only) in the same JSON-lines
//! format as the TypeScript oracle, to be compared with `compareDumps` (`test/helpers/visualsSessionCompare.ts`).
//!
//!   WHMM_S17_SETUP     the 1a setup JSON: `{dataFolder, variants, dataPack, mods, uvVanilla}`
//!   WHMM_S17_ORACLE    the folder of the TypeScript oracle (`ts-oracle`): the inputs of the cases come from it
//!   WHMM_S17_REAL_DIR  output folder (the extracts go to a `work` folder in it and are deleted)
//!
//!   cargo test --release -p whmm-backend --test visuals_real_extract_dds_uv -- --ignored --nocapture
//!
//! Written: `extract.jsonl` (the six roots of the oracle), `dds.jsonl` (the 49 sampled hovers, decoded RGBA hashed),
//! `closures.jsonl` (`closure-real/*`: the closure over `visuals_read_vmd` and `visuals_resolve`), `anim.jsonl` (the
//! `anim/self-check` of 20 bins and 20 skeletons through the Unit Viewer handlers) and `masks.jsonl`
//! (`masks-real/emp_ch_karl` and `masks/self-check`). Not written: `dds/enumeration` (a classification of every vanilla
//! DDS header, not a command).
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use whmm_backend::{Backend, NullSink};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::sha256::sha256_hex;
use whmm_features::esf_map::dds::decode_png_rgba;
use whmm_features::visuals::dependencies::{
    collect_visual_dependency_closure, get_supported_visual_dependency_extension, normalize_pack_file_path_key,
    ResolvedVisualDependency, SupportedExtension,
};

#[path = "../../whmm-features/tests/common/mod.rs"]
mod common;
use common::{canonical_sha, normalize_asset_path};

const KARL: &str = "variantmeshes\\variantmeshdefinitions\\emp_ch_karl.variantmeshdefinition";

struct Run {
    rt: tokio::runtime::Runtime,
    backend: Backend,
    dir: PathBuf,
}

impl Run {
    fn call(&self, name: &str, args: Value) -> Value {
        self.rt.block_on(async {
            serde_json::from_str(&self.backend.call(name, &args.to_string(), None).await.unwrap()).unwrap()
        })
    }

    fn hover(&self, session: &str, path: &str) -> Option<Vec<u8>> {
        self.rt.block_on(async {
            let args = json!({"sessionId": session, "path": path}).to_string();
            let (json, mut buffers) =
                self.backend.call_with_buffers("visuals_dds_preview", &args, Vec::new(), None).await.unwrap();
            let found = serde_json::from_str::<Value>(&json).unwrap()["found"] == true;
            found.then(|| buffers.remove(0))
        })
    }

    fn write(&self, file: &str, record: &Value) {
        use std::io::Write;
        let mut f =
            std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join(format!("{file}.jsonl"))).unwrap();
        writeln!(f, "{}", serde_json::to_string(record).unwrap()).unwrap();
    }
}

fn strings(setup: &Value, key: &str) -> Vec<String> {
    setup[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}

fn records(oracle: &Path, file: &str) -> Vec<Value> {
    std::fs::read_to_string(oracle.join(format!("{file}.jsonl")))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// `[relative path, size, sha256]` of every file under `root`, sorted by UTF-16 code units.
fn hash_tree(root: &Path) -> Value {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, usize, String)>) {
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
    out.sort_by(|a, b| whmm_core::js::cmp_utf16(&a.0, &b.0));
    Value::Array(out.into_iter().map(|(path, size, hash)| json!([path, size, hash])).collect())
}

fn open_session(run: &Run, id: &str, vanilla: &[String], mods: &[String]) {
    let args = json!({
        "sessionId": id, "game": "wh3", "vanillaPackPaths": vanilla, "modPackPaths": mods,
        "cachePath": run.dir.join("cache").join("files-cache-wh3.bin").to_string_lossy(), "appVersion": "s17-1c",
    });
    assert_eq!(run.call("visuals_session_open", args)["success"], true);
}

/// The first mod-only variant mesh definition, as the harness picks it: mods in order, names in index order, the first
/// `.variantmeshdefinition` no vanilla pack carries.
fn mod_only_vmd(vanilla: &[String], mods: &[String]) -> Option<String> {
    let names = |path: &String| -> Vec<String> {
        let reader = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        reader
            .index()
            .entries
            .iter()
            .filter(|e| e.name.to_lowercase().ends_with(".variantmeshdefinition"))
            .map(|e| e.name.clone())
            .collect()
    };
    let vanilla_keys: HashSet<String> =
        vanilla.iter().flat_map(names).map(|n| normalize_pack_file_path_key(&n)).collect();
    mods.iter().flat_map(names).find(|name| !vanilla_keys.contains(&normalize_pack_file_path_key(name)))
}

/// The first three `.wsmodel` / `.xml.material` names of the vanilla packs whose last segment is `flat_name`, in pack
/// and index order (the harness's `baseNames` group); the group's tail must be what the oracle skipped.
fn flat_collision_names(vanilla: &[String], flat_name: &str, skipped: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for path in vanilla {
        let reader = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        for entry in &reader.index().entries {
            let lowered = entry.name.to_lowercase();
            if (lowered.ends_with(".wsmodel") || lowered.ends_with(".xml.material"))
                && lowered.rsplit('\\').next() == Some(flat_name)
            {
                names.push(entry.name.clone());
            }
        }
    }
    names.truncate(3);
    assert_eq!(&names[1..], skipped, "the rebuilt names do not end with the oracle's skipped ones");
    names
}

#[test]
#[ignore = "reads the game packs and the profiling mods: set WHMM_S17_SETUP, WHMM_S17_ORACLE and WHMM_S17_REAL_DIR"]
fn write_extract_dds_and_unit_viewer_sections() {
    let (Ok(setup), Ok(oracle), Ok(dir)) =
        (std::env::var("WHMM_S17_SETUP"), std::env::var("WHMM_S17_ORACLE"), std::env::var("WHMM_S17_REAL_DIR"))
    else {
        return;
    };
    let (oracle, dir) = (PathBuf::from(oracle), PathBuf::from(dir));
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["extract", "dds", "closures", "anim", "masks"] {
        let _ = std::fs::remove_file(dir.join(format!("{file}.jsonl")));
    }
    let setup: Value = serde_json::from_slice(&std::fs::read(setup).unwrap()).unwrap();
    let run = Run {
        rt: tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap(),
        backend: Backend::new("real", Arc::new(NullSink)),
        dir: dir.clone(),
    };
    let start = Instant::now();
    let mut vanilla = strings(&setup, "variants");
    vanilla.push(setup["dataPack"].as_str().unwrap().to_string());
    let mods = strings(&setup, "mods");
    open_session(&run, "all", &vanilla, &mods);
    open_session(&run, "vanilla", &vanilla, &[]);
    let work = dir.join("work");

    // ---- extract: the six cases of the oracle, inputs rebuilt from its results
    let mod_vmd = mod_only_vmd(&vanilla, &mods);
    for record in records(&oracle, "extract") {
        let id = record["id"].as_str().unwrap().to_string();
        let case = id.strip_prefix("extract/").unwrap();
        let tree_paths: Vec<String> =
            record["tree"].as_array().unwrap().iter().map(|e| e[0].as_str().unwrap().replace('/', "\\")).collect();
        let skipped: Vec<String> = record["result"]["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect();
        let (files, preserve, exclude, recursive): (Vec<String>, bool, bool, bool) = match case {
            "karl-recursive-folder" => (vec![KARL.into()], true, false, true),
            "karl-recursive-flat" => (vec![KARL.into()], false, false, true),
            "karl-recursive-exclude-common" => (vec![KARL.into()], true, true, true),
            "mod-vmd-recursive" => (vec![mod_vmd.clone().expect("a mod-only vmd")], true, false, true),
            // the harness takes the first three vanilla names with one flat name; the flat tree only has that name, so
            // they are found again in the vanilla packs (in order) and must start with the skipped ones after the first
            "flat-collision" => (flat_collision_names(&vanilla, &tree_paths[0], &skipped), false, false, false),
            _ => (tree_paths.iter().chain(&skipped).cloned().collect(), true, false, false),
        };
        let out = work.join(case);
        let _ = std::fs::remove_dir_all(&out);
        let t = Instant::now();
        let answer = run.call(
            "visuals_extract",
            json!({
                "sessionId": "all", "outputDirectory": out.to_string_lossy(), "filePaths": files,
                "preserveFolders": preserve, "excludeCommonTextures": exclude, "recursive": recursive,
            }),
        );
        let ms = t.elapsed().as_millis();
        let tree = hash_tree(&out);
        let _ = std::fs::remove_dir_all(&out);
        let bytes: u64 = tree.as_array().unwrap().iter().map(|e| e[1].as_u64().unwrap()).sum();
        let files_written = tree.as_array().unwrap().len();
        run.write(
            "extract",
            &json!({
                "id": id, "kind": "extract", "sha256": canonical_sha(&json!({"result": answer, "tree": tree})),
                "ms": ms, "files": files_written, "bytes": bytes, "result": answer, "tree": tree,
            }),
        );
        println!("[s17-1c] extract {case}: {files_written} files, {bytes} bytes in {ms}ms");
    }
    let _ = std::fs::remove_dir_all(&work);

    // ---- dds: the oracle's sampled hovers on the vanilla session
    let mut hovers = 0;
    for record in records(&oracle, "dds").into_iter().filter(|r| r["kind"] == "dds") {
        let path = record["path"].as_str().unwrap();
        let (status, width, height, rgba, png_sha, png_bytes) = match run.hover("vanilla", path) {
            Some(png) => {
                let (w, h, pixels) = decode_png_rgba(&png).unwrap();
                (200, json!(w), json!(h), json!(sha256_hex(&pixels)), json!(sha256_hex(&png)), json!(png.len()))
            }
            None => (404, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null),
        };
        // `undefined` fields are absent from the TypeScript record and from its hash
        let hashed = if status == 200 {
            json!({"status": 200, "width": width, "height": height, "rgbaSha256": rgba})
        } else {
            json!({"status": 404})
        };
        let mut out = json!({
            "id": record["id"], "kind": "dds", "sha256": canonical_sha(&hashed),
            "path": path, "format": record["format"], "group": record["group"], "mips": record["mips"], "status": status,
        });
        if status == 200 {
            out["width"] = width;
            out["height"] = height;
            out["rgbaSha256"] = rgba;
            out["pngSha256"] = png_sha;
            out["pngBytes"] = png_bytes;
        }
        run.write("dds", &out);
        hovers += 1;
    }
    println!("[s17-1c] dds: {hovers} hovers ({:?})", start.elapsed());

    // ---- closure-real: the closure over the Visuals read and resolve commands
    let mut closures = 0;
    for record in records(&oracle, "closures") {
        let id = record["id"].as_str().unwrap();
        let Some(rest) = id.strip_prefix("closure-real/") else { continue };
        let (label, root) = rest.split_once('/').unwrap();
        let session = if label == "vanilla" { "vanilla" } else { "all" };
        let closure = collect_visual_dependency_closure(root, |requested| {
            let walked = matches!(
                get_supported_visual_dependency_extension(requested),
                Some(
                    SupportedExtension::VariantMeshDefinition
                        | SupportedExtension::WsModel
                        | SupportedExtension::XmlMaterial
                )
            );
            if walked {
                let answer = run.call("visuals_read_vmd", json!({"sessionId": session, "fileName": requested}));
                if answer["success"] != true {
                    return None;
                }
                return Some(ResolvedVisualDependency {
                    resolved_path: answer["resolved"]["fileName"].as_str().unwrap().to_string(),
                    text: Some(answer["text"].as_str().unwrap().to_string()),
                });
            }
            // the harness resolves these with the model (no text)
            let answer = run.call("visuals_resolve", json!({"sessionId": session, "fileName": requested}));
            Some(ResolvedVisualDependency { resolved_path: answer["fileName"].as_str()?.to_string(), text: None })
        });
        run.write(
            "closures",
            &json!({
                "id": id, "kind": "closure",
                "sha256": canonical_sha(&json!({"paths": closure.paths, "missing": closure.missing})),
                "paths": closure.paths.len(), "missing": closure.missing.len(),
            }),
        );
        closures += 1;
    }
    println!("[s17-1c] closure-real: {closures} roots ({:?})", start.elapsed());

    // ---- Unit Viewer helpers: the session over the real pack list (no vanilla index: the whole list is walked)
    let uv_vanilla = strings(&setup, "uvVanilla");
    let mut asset_packs = uv_vanilla.clone();
    asset_packs.extend(mods.iter().rev().cloned());
    let names: Vec<String> = uv_vanilla.iter().map(|p| p.rsplit(['\\', '/']).next().unwrap().to_string()).collect();
    let opened = run.call(
        "unit_viewer_helper_session_open",
        json!({
            "sessionId": "uv", "game": "wh3", "assetPackPaths": asset_packs, "vanillaPackNames": names,
            "dataFolder": setup["dataFolder"], "vanillaPackIndex": null,
        }),
    );
    assert_eq!(opened["success"], true);
    let anim = records(&oracle, "anim");
    let spread = |items: Vec<&Value>, n: usize| -> Vec<Value> {
        (0..n.min(items.len())).map(|i| items[i * items.len() / n.min(items.len())].clone()).collect()
    };
    let mut mismatches = 0;
    for record in spread(anim.iter().filter(|r| r["kind"] == "bin").collect(), 20) {
        let key = record["id"].as_str().unwrap().strip_prefix("bin/").unwrap();
        let table = key.rsplit('\\').next().unwrap().trim_end_matches(".bin");
        let answer =
            run.call("unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": table, "profile": "ground"}));
        let want = record["standing"]["ground"]["clip"].as_str();
        if answer["success"] != true || answer["standingClip"].as_str() != want {
            mismatches += 1;
            println!("[s17-1c] bin mismatch {key}: {answer}");
        }
    }
    for record in spread(anim.iter().filter(|r| r["kind"] == "skeleton").collect(), 20) {
        let key = record["id"].as_str().unwrap().strip_prefix("skeleton/").unwrap();
        let answer = run.call("unit_viewer_skeleton_anim", json!({"sessionId": "uv", "assetPath": key}));
        let bad = if record.get("error").is_some() {
            answer["success"] == true
        } else {
            answer["success"] != true || canonical_sha(&answer["bones"]) != record["sha256"].as_str().unwrap()
        };
        if bad {
            mismatches += 1;
            println!("[s17-1c] skeleton mismatch {key}");
        }
    }
    run.write("anim", &json!({"id": "anim/self-check", "kind": "selfcheck", "sha256": mismatches.to_string(), "mismatches": mismatches}));
    println!("[s17-1c] anim self-check: {mismatches} mismatches ({:?})", start.elapsed());

    // masks: Karl and a sample of the oracle's roots through the handler, each against the oracle's own binding hash
    let masks = records(&oracle, "masks");
    let by_id = |id: &str| masks.iter().find(|r| r["id"] == id).cloned();
    let mut sample: Vec<String> = vec![KARL.to_string()];
    sample.extend(
        spread(masks.iter().filter(|r| r["kind"] == "masks" && r["id"] != "masks-real/emp_ch_karl").collect(), 30)
            .iter()
            .map(|r| r["id"].as_str().unwrap().strip_prefix("masks/").unwrap().to_string()),
    );
    let mut mismatches = 0;
    for root in &sample {
        let answer = run.call("unit_painter_faction_mask_bindings", json!({"sessionId": "uv", "assetPath": root}));
        let via_handler: Vec<Value> = answer["bindings"]
            .as_array()
            .map(|bindings| {
                bindings
                    .iter()
                    .map(|b| {
                        json!({
                            "baseColourSourcePath": b["baseColourSourcePath"],
                            "baseColourPreviewFileNames": b["baseColourPreviewFileNames"],
                            "maskPath": normalize_asset_path(b["maskPath"].as_str().unwrap()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let sha = canonical_sha(&Value::Array(via_handler.clone()));
        let want = by_id(&format!("masks/{}", normalize_pack_file_path_key(root)));
        if answer["success"] != true || want.as_ref().is_none_or(|w| w["sha256"] != sha.as_str()) {
            mismatches += 1;
            println!("[s17-1c] masks mismatch {root}");
        }
        if root == KARL {
            run.write(
                "masks",
                &json!({"id": "masks-real/emp_ch_karl", "kind": "masks", "sha256": sha, "count": via_handler.len(), "bindings": via_handler}),
            );
        }
    }
    run.write(
        "masks",
        &json!({"id": "masks/self-check", "kind": "selfcheck", "sha256": mismatches.to_string(), "mismatches": mismatches, "sampled": sample.len()}),
    );
    println!("[s17-1c] masks self-check: {mismatches} mismatches over {} roots ({:?})", sample.len(), start.elapsed());
}
