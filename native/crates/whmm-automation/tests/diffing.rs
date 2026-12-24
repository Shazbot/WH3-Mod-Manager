//! Diff, validate and subset where the parity corpus does not reach, and cancellation. Ports the applicable cases of
//! `test/automation/{diffValidate,advanced}.node.test.ts`.
mod common;
#[path = "../../whmm-core/src/rmv2/testmodel.rs"]
mod testmodel;

use common::{context, Workspace};
use serde_json::{json, Value as J};
use testmodel::{model, TestPart};
use whmm_automation::registry::execute;
use whmm_automation::{Code, Json};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

fn pack(path: &str, files: &[(&str, &[u8])]) -> String {
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let entries: Vec<PackWriteEntry> = files
        .iter()
        .map(|(name, bytes)| PackWriteEntry::buffer(*name, bytes.to_vec(), false))
        .collect();
    write_raw_pack(path, &entries, &metadata).unwrap();
    path.to_string()
}

fn run(request: J) -> Result<J, Code> {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    let context = context(None, None);
    match execute(&context, &input) {
        Ok(outcome) => Ok(serde_json::from_str(&outcome.data.to_json()).unwrap()),
        Err(error) => Err(error.code),
    }
}

#[test]
fn moves_pair_equal_contents_and_flag_several_candidates() {
    let work = Workspace::new();
    let before = pack(
        &work.path("before.pack"),
        &[
            ("old\\one.bin", b"same logical content"),
            ("old\\dup-a.bin", b"duplicate"),
            ("old\\dup-b.bin", b"duplicate"),
            ("old\\different.bin", b"old"),
        ],
    );
    let after = pack(
        &work.path("after.pack"),
        &[
            ("new\\one.bin", b"same logical content"),
            ("new\\dup-a.bin", b"duplicate"),
            ("new\\dup-b.bin", b"duplicate"),
            ("new\\different.bin", b"new"),
        ],
    );
    let request = json!({"operation": "pack_diff", "beforePath": before, "afterPath": after});
    let result = run(request.clone()).unwrap();
    assert_eq!(result["summary"]["movedCount"], 3);
    assert_eq!(result["summary"]["added"], 1);
    assert_eq!(result["summary"]["removed"], 1);
    let files = result["files"].as_array().unwrap();
    let ambiguous: Vec<&J> = files.iter().filter(|f| f["ambiguous"] == true).collect();
    assert_eq!(ambiguous.len(), 2);
    assert_eq!(ambiguous[0]["from"], "old\\dup-a.bin");
    assert_eq!(ambiguous[0]["to"], "new\\dup-a.bin");

    let mut plain = request;
    plain["detectMoves"] = json!(false);
    let result = run(plain).unwrap();
    assert_eq!(result["summary"]["added"], 4);
    assert_eq!(result["summary"]["removed"], 4);
    assert!(result["summary"].get("movedCount").is_none());
}

/// A DDS file of BC1 (`DXT1`) or BC3 (`DX10` header) blocks of one value.
fn dds(width: u32, height: u32, mips: u32, surfaces: u32, bc3: bool, fill: u8) -> Vec<u8> {
    let (header, block) = if bc3 { (148, 16) } else { (128, 8) };
    let blocks: u32 = (0..mips)
        .map(|mip| (width >> mip).max(1).div_ceil(4) * (height >> mip).max(1).div_ceil(4))
        .sum();
    let mut bytes = vec![0u8; header];
    bytes.resize(header + (blocks * surfaces) as usize * block, fill);
    let mut put = |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    for (at, value) in [
        (4, 124),
        (12, height),
        (16, width),
        (28, mips),
        (76, 32),
        (80, 4),
    ] {
        put(at, value);
    }
    if bc3 {
        put(128, 77);
        put(132, 3);
        put(140, surfaces);
    }
    bytes[..4].copy_from_slice(b"DDS ");
    bytes[84..88].copy_from_slice(if bc3 { b"DX10" } else { b"DXT1" });
    bytes
}

fn semantic<'j>(result: &'j J, path: &str) -> &'j J {
    &result["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .unwrap()["semantic"]
}

#[test]
fn textures_report_why_pixels_were_not_compared() {
    let work = Workspace::new();
    let truncated = dds(8, 4, 2, 1, false, 1);
    let before = pack(
        &work.path("before.pack"),
        &[
            ("size.dds", &dds(4, 4, 1, 1, false, 0)),
            ("array.dds", &dds(8, 4, 2, 2, true, 0)),
            ("layout.dds", &dds(4, 4, 1, 1, true, 0)),
            ("truncated.dds", &dds(8, 4, 2, 1, false, 0)),
            ("malformed.dds", b"DDS before"),
        ],
    );
    let after = pack(
        &work.path("after.pack"),
        &[
            ("size.dds", &dds(8, 4, 1, 1, false, 0)),
            ("array.dds", &dds(8, 4, 2, 2, true, 0xaa)),
            ("layout.dds", &dds(4, 4, 1, 2, true, 0)),
            ("truncated.dds", &truncated[..truncated.len() - 8]),
            ("malformed.dds", b"DDS after"),
        ],
    );
    let result = run(json!({
        "operation": "pack_diff", "beforePath": before, "afterPath": after,
        "details": true, "semanticLimit": 1,
    }))
    .unwrap();
    assert_eq!(semantic(&result, "size.dds")["pixelComparison"], "skipped");
    assert!(semantic(&result, "size.dds")["reason"]
        .as_str()
        .unwrap()
        .contains("equal width and height"));
    assert!(semantic(&result, "layout.dds")["reason"]
        .as_str()
        .unwrap()
        .contains("same number of array/cubemap surfaces"));
    assert_eq!(semantic(&result, "array.dds")["totalRecords"], 4);
    assert_eq!(semantic(&result, "array.dds")["semanticHasMore"], true);
    assert_eq!(
        semantic(&result, "truncated.dds")["skippedMips"][0]["mipLevel"],
        1
    );
    assert_eq!(semantic(&result, "malformed.dds")["available"], false);
}

#[test]
fn mips_above_the_pixel_limit_are_skipped() {
    let work = Workspace::new();
    let before = pack(
        &work.path("before.pack"),
        &[("cap.dds", &dds(5000, 4000, 2, 1, false, 0))],
    );
    let after = pack(
        &work.path("after.pack"),
        &[("cap.dds", &dds(5000, 4000, 2, 1, false, 7))],
    );
    let result = run(json!({
        "operation": "pack_diff", "beforePath": before, "afterPath": after, "details": true,
    }))
    .unwrap();
    let cap = semantic(&result, "cap.dds");
    assert_eq!(cap["complete"], false);
    assert_eq!(cap["skippedMips"][0]["mipLevel"], 0);
    assert_eq!(cap["recordPreview"][0]["record"]["mipLevel"], 1);
}

#[test]
fn a_baseline_counts_added_and_resolved_diagnostics_one_for_one() {
    let work = Workspace::new();
    let duplicate: (&str, &[u8]) = ("duplicate.xml", b"<duplicate>");
    let baseline = pack(
        &work.path("baseline.pack"),
        &[
            ("unchanged.xml", b"<unchanged>"),
            ("resolved.xml", b"<resolved>"),
            duplicate,
            duplicate,
        ],
    );
    let target = pack(
        &work.path("target.pack"),
        &[
            ("unchanged.xml", b"<unchanged>"),
            ("resolved.xml", b"<resolved/>"),
            ("added.xml", b"<added>"),
            duplicate,
            duplicate,
            duplicate,
        ],
    );
    let report = work.path("report.json");
    let result = run(json!({
        "operation": "pack_validate", "packPath": target, "baselinePackPath": baseline,
        "fullPayloads": true, "limit": 1, "reportPath": report,
        "vanillaPackPaths": [target], "packPaths": [baseline],
    }))
    .unwrap();
    assert_eq!(
        result["textureResolutionPacks"].as_array().unwrap().len(),
        1
    );
    let comparison = &result["baselineComparison"];
    assert_eq!(comparison["added"]["total"], 3);
    assert_eq!(comparison["resolved"]["total"], 1);
    assert_eq!(comparison["regressed"], true);
    assert_eq!(result["diagnostics"], comparison["added"]["items"]);
    let full: J = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    assert_eq!(
        full["baselineComparison"]["added"]["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(full["diagnostics"].as_array().unwrap().len() > 1);
}

#[test]
fn a_new_warning_is_a_regression_of_a_valid_pack() {
    let work = Workspace::new();
    let baseline = pack(&work.path("baseline.pack"), &[]);
    let mut model = vec![0u8; 140];
    model[..4].copy_from_slice(b"RMV2");
    model[4..8].copy_from_slice(&9u32.to_le_bytes());
    let target = pack(
        &work.path("target.pack"),
        &[("models\\unsupported.rigid_model_v2", &model)],
    );
    let result = run(json!({
        "operation": "pack_validate", "packPath": target, "baselinePackPath": baseline,
    }))
    .unwrap();
    assert_eq!(result["valid"], true);
    assert_eq!(result["validationComplete"], false);
    assert_eq!(result["baselineComparison"]["regressed"], true);
    assert_eq!(
        result["baselineComparison"]["added"]["items"][0]["severity"],
        "warning"
    );
}

#[test]
fn a_strict_self_contained_subset_is_not_published_with_an_unreadable_model() {
    let work = Workspace::new();
    let root = "variantmeshes\\root.variantmeshdefinition";
    let source = pack(
        &work.path("source.pack"),
        &[
            (
                root,
                b"<root><geometry>models/unit.rigid_model_v2</geometry></root>",
            ),
            ("models\\unit.rigid_model_v2", &[1, 2]),
        ],
    );
    let output = work.path("output.pack");
    let result = run(json!({
        "operation": "pack_subset", "sourcePackPaths": [source], "paths": [root],
        "closure": "transitive", "mode": "selfContained", "strict": true, "outputPath": output,
    }));
    assert_eq!(result.unwrap_err(), Code::Validation);
    assert!(!std::path::Path::new(&output).exists());
}

fn record<'a>(result: &'a J, path: &str) -> &'a J {
    &semantic(result, path)["recordPreview"][0]["record"]
}

fn details(before: &str, after: &str) -> J {
    run(json!({"operation": "pack_diff", "beforePath": before, "afterPath": after, "details": true}))
        .unwrap()
}

#[test]
fn unchanged_blocks_have_no_pixel_error_and_re_encoded_ones_are_partly_identical() {
    let work = Workspace::new();
    let base = dds(8, 4, 1, 1, false, 0);
    let mut trailing = base.clone();
    trailing.push(0xaa);
    let mut recoloured = base.clone();
    recoloured[128..130].copy_from_slice(&0xe800_u16.to_le_bytes());
    let block = [
        0xc0, 0xff, 0x1f, 0, 0, 0, 0xfe, 0x7f, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut bc7 = dds(8, 4, 1, 1, true, 0);
    bc7[128..132].copy_from_slice(&98_u32.to_le_bytes());
    bc7[148..164].copy_from_slice(&block);
    bc7[164..180].copy_from_slice(&block);
    let mut bc7_changed = bc7.clone();
    bc7_changed[149] ^= 0x10;

    let before = pack(
        &work.path("before.pack"),
        &[("equal.dds", &base), ("bc1.dds", &base), ("bc7.dds", &bc7)],
    );
    let after = pack(
        &work.path("after.pack"),
        &[
            ("equal.dds", &trailing),
            ("bc1.dds", &recoloured),
            ("bc7.dds", &bc7_changed),
        ],
    );
    let result = details(&before, &after);
    let equal = record(&result, "equal.dds");
    assert_eq!(equal["differingTexels"], 0, "{equal}");
    assert_eq!(equal["overall"]["maxError"], 0);
    assert_eq!(equal["overall"]["rmse"], 0);
    assert_eq!(equal["identicalBlocks"], 2);
    assert_eq!(equal["totalBlocks"], 2);
    for path in ["bc1.dds", "bc7.dds"] {
        let changed = record(&result, path);
        assert_eq!(changed["totalBlocks"], 2, "{changed}");
        assert_eq!(changed["identicalBlocks"], 1);
        assert!(changed["overall"]["maxError"].as_f64().unwrap() > 0.0);
    }
    let plain =
        run(json!({"operation": "pack_diff", "beforePath": before, "afterPath": after})).unwrap();
    assert!(plain["files"][0].get("semantic").is_none());
}

#[test]
fn a_bare_reference_of_an_unknown_kind_is_reported_as_unsupported() {
    let work = Workspace::new();
    let file = "variantmeshes\\a.wsmodel";
    let before = pack(
        &work.path("before.pack"),
        &[(file, b"<model><geometry>mesh.unknown</geometry></model>")],
    );
    let after = pack(
        &work.path("after.pack"),
        &[(file, b"<model><geometry>other.unknown</geometry></model>")],
    );
    let result = details(&before, &after);
    let found = semantic(&result, file);
    assert_eq!(found["unsupportedRemovedCount"], 1, "{found}");
    assert_eq!(found["unsupportedAddedCount"], 1);
    assert_eq!(found["recordPreview"][1]["record"]["path"], "mesh.unknown");
}

const LOADED: &str = "models\\loaded.rigid_model_v2";

fn diagnostics(result: &J) -> &Vec<J> {
    result["diagnostics"].as_array().unwrap()
}

#[test]
fn invalid_loader_paths_are_warnings_and_do_not_end_a_validation() {
    let work = Workspace::new();
    let bad = [
        "T:\\branches\\warhammer2\\working_data\\building.rigid_model_v2",
        "../outside.rigid_model_v2",
        "C:drive-relative.rigid_model_v2",
    ];
    let documents: Vec<(String, String)> = bad
        .iter()
        .enumerate()
        .map(|(index, path)| {
            (
                format!("models\\invalid-{index}.wsmodel"),
                format!("<model><geometry>{path}</geometry></model>"),
            )
        })
        .collect();
    let files: Vec<(&str, &[u8])> = documents
        .iter()
        .map(|(name, xml)| (name.as_str(), xml.as_bytes()))
        .collect();
    let vanilla = pack(&work.path("vanilla.pack"), &files);
    let model = model(&[vec![TestPart::new()]], &[0], 0, &[], None);
    let mesh = format!("<root><model>{LOADED}</model></root>");
    let target = pack(
        &work.path("target.pack"),
        &[
            (LOADED, &model),
            (
                "variantmeshes\\valid.variantmeshdefinition",
                mesh.as_bytes(),
            ),
        ],
    );
    let result = run(json!({"operation": "pack_validate", "packPath": target,
                            "vanillaPackPaths": [&vanilla]}))
    .unwrap();
    assert_eq!(result["valid"], true, "{result}");
    assert_eq!(result["validationComplete"], false);
    let invalid = diagnostics(&result)
        .iter()
        .filter(|d| d["code"] == "INVALID_RIGID_LOADER_REFERENCE")
        .count();
    assert_eq!(invalid, 3, "{result}");
    assert!(diagnostics(&result)
        .iter()
        .all(|d| d["severity"] == "warning"));

    let resolve = |root: &str| {
        run(
            json!({"operation": "asset_resolve_references", "packPaths": [&vanilla], "roots": [root]}),
        )
    };
    let graph = resolve("models/invalid-0.wsmodel").unwrap();
    assert_eq!(graph["complete"], false);
    assert!(diagnostics(&graph)
        .iter()
        .any(|d| d["code"] == "INVALID_ASSET_REFERENCE"));
    // A bad root that the caller names is a bad argument.
    assert_eq!(resolve(bad[0]), Err(Code::InvalidArgument));
}

#[test]
fn a_ws_material_is_warned_about_only_when_the_model_is_also_loaded_directly() {
    let work = Workspace::new();
    let model = model(&[vec![TestPart::new()]], &[0], 0, &[], None);
    let mesh = format!("<root><model>{LOADED}</model></root>");
    let ws = format!(
        "<model><geometry>{LOADED}</geometry><materials><material lod_index=\"0\" part_index=\"0\">\
         materials\\bound.xml.material</material></materials></model>"
    );
    let shared: [(&str, &[u8]); 3] = [
        (LOADED, &model),
        ("variantmeshes\\bound.wsmodel", ws.as_bytes()),
        (
            "materials\\bound.xml.material",
            b"<material><name>bound</name></material>",
        ),
    ];
    let validate = |name: &str, files: &[(&str, &[u8])]| {
        let source = pack(&work.path(name), files);
        run(json!({"operation": "pack_validate", "packPath": source})).unwrap()
    };
    let vmd = "variantmeshes\\direct.variantmeshdefinition";
    let mut both = shared.to_vec();
    both.push((vmd, mesh.as_bytes()));
    let proven = validate("both.pack", &both);
    let warning = diagnostics(&proven)
        .iter()
        .find(|d| d["code"] == "IGNORED_WSMODEL_BINDING")
        .unwrap_or_else(|| panic!("{proven}"));
    assert_eq!(warning["path"], LOADED);
    assert!(
        warning["message"].as_str().unwrap().contains(vmd),
        "{warning}"
    );
    let same_name_only = validate("ws.pack", &shared);
    assert!(!diagnostics(&same_name_only)
        .iter()
        .any(|d| d["code"] == "IGNORED_WSMODEL_BINDING"));
}
