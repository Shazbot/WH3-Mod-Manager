// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
use super::*;
use crate::asset_host_manager::js::JsValue;
use crate::asset_host_manager::sanitize::sanitize_variant_selections;
use std::path::PathBuf;
use whmm_core::pack::{PackGame, PackReader};
use whmm_core::pack_write::{PackType, compare_packed_file_names, write_pack_sorted};
use whmm_core::sha256::sha256_hex;

const ASSET: &str = "variantmeshes\\variantmeshdefinitions\\wh_variantmodels\\hu1\\emp\\emp_ch_karl.variantmeshdefinition";
const BODY: &str = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_body_01_base_colour.dds";
const DECAL: &str = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_armour_01_base_colour.dds";
const NORMAL: &str = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_armour_01_normal.dds";

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn seeded(seed: usize, size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| (i.wrapping_mul(31).wrapping_add(seed)) as u8)
        .collect()
}
fn tile(key: usize) -> Vec<u8> {
    (0..PROJECT_TILE_BYTES).map(|i| (i + key) as u8).collect()
}
fn mask(key: usize) -> Vec<u8> {
    (0..MASK_TILE_BYTES).map(|i| (i * 7 + key) as u8).collect()
}

fn project(faction: bool) -> ProjectState {
    ProjectState {
        active_layer_id: "decal_1".into(),
        used_color_history: Some(vec!["#ff0000".into(), "#00ff00".into()]),
        selected_color: Some("#aabbcc".into()),
        faction_scope: faction.then(|| FactionScope {
            faction: "wh_main_emp_empire".into(),
            unit_key: "wh_main_emp_cha_karl_franz".into(),
            source_variant_name: "emp_karl_franz_01".into(),
            unit_variant_name: "Karl Franz (painted)".into(),
            unit_card: "wh_main_emp_cha_karl_franz".into(),
            tech_folder: "emp_karl".into(),
            variant_filename: "emp_ch_karl".into(),
            low_poly_filename: "emp_ch_karl_low".into(),
            mount_scale: "0x10".into(),
            scale: "1e0".into(),
            scale_variation: "".into(),
            super_low_poly_filename: "".into(),
            new_variant_name: "emp_karl_franz_painted".into(),
            new_variant_filename: "emp_ch_karl_painted".into(),
        }),
        layers: vec![
            ProjectLayer {
                id: "paint_1".into(),
                name: " Base Paint ".into(),
                visible: true,
                opacity: 1.0,
                kind: None,
                textures: vec![ProjectTexture {
                    source_path: BODY.into(),
                    width: 192,
                    height: 128,
                    tiles: vec![(5, tile(5)), (0, tile(0)), (2, tile(2))],
                }],
                decal: None,
            },
            ProjectLayer {
                id: "decal_1".into(),
                name: "Décal".into(),
                visible: false,
                opacity: 0.5,
                kind: Some("decal".into()),
                textures: vec![],
                decal: Some(ProjectDecal {
                    target_source_path: DECAL.into(),
                    normal_source_path: Some(NORMAL.into()),
                    source_name: "badge.png".into(),
                    source_width: 8,
                    source_height: 8,
                    source_bytes: seeded(9, 8 * 8 * 4),
                    center_u: 0.25,
                    center_v: 0.75,
                    width_u: 0.1,
                    height_v: 0.2,
                    rotation_deg: 12.5,
                    tint_enabled: true,
                    tint: [12, 201, 255],
                    affect_normal: true,
                    normal_strength: 0.75,
                    normal_height_source: "alpha".into(),
                    normal_bevel_px: 6.0,
                    normal_softness_px: 1.0,
                    flip_x: true,
                    flip_y: false,
                    placement_mask: Some(ProjectMask {
                        width: 128,
                        height: 128,
                        tiles: vec![(3, mask(3)), (1, mask(1))],
                    }),
                }),
            },
        ],
    }
}

fn host_files(dir: &Path) -> (Vec<PackWriteEntry>, String) {
    let files = [
        (ASSET, 1, 100),
        (
            "variantmeshes\\whmm_unit_painter\\emp_painted\\models\\001_torso.wsmodel",
            2,
            1,
        ),
        (
            "variantmeshes\\whmm_unit_painter\\emp_painted\\materials\\torso.xml.material",
            3,
            4096,
        ),
        (
            "variantmeshes\\whmm_unit_painter\\emp_painted\\textures\\torso_base_colour.dds",
            4,
            100,
        ),
        (
            "variantmeshes\\whmm_unit_painter\\emp_painted\\textures\\torso_normal.dds",
            5,
            4096,
        ),
        ("whmm_unit_painter_manifest_x.json", 6, 100),
    ];
    let mut paths = Vec::new();
    for (name, seed, size) in files {
        let path = name
            .split('\\')
            .fold(dir.to_path_buf(), |p, part| p.join(part));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, seeded(seed, size)).unwrap();
        paths.push(name.to_string());
    }
    generated_game_entries(dir, &paths, ASSET).unwrap()
}

fn variants(golden: &Value) -> Vec<VariantSelection> {
    golden["projectJson"]
        .as_str()
        .map(|text| serde_json::from_str::<Value>(text).unwrap())
        .unwrap()["variantSelections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| VariantSelection {
            slot_path: v["slotPath"].as_str().unwrap().to_string(),
            choice_index: v["choiceIndex"].as_f64().unwrap(),
        })
        .collect()
}

fn canonical_open(project: &OpenProject, buffers: &[Vec<u8>]) -> Value {
    let mut value = serde_json::to_value(project).unwrap();
    let ref_hash = |reference: &Value| {
        let index = reference["$buffer"].as_u64().unwrap() as usize;
        json!({"size":buffers[index].len(),"sha256":sha256_hex(&buffers[index])})
    };
    for layer in value["layers"].as_array_mut().unwrap() {
        for texture in layer["textures"].as_array_mut().unwrap() {
            for tile in texture["tiles"].as_array_mut().unwrap() {
                let hash = ref_hash(&tile["rgbaBytes"]);
                tile.as_object_mut().unwrap().remove("rgbaBytes");
                tile["size"] = hash["size"].clone();
                tile["sha256"] = hash["sha256"].clone();
            }
        }
        if let Some(decal) = layer.get_mut("decal").filter(|v| !v.is_null()) {
            decal["sourceRgbaBytes"] = ref_hash(&decal["sourceRgbaBytes"]);
            if let Some(mask) = decal.get_mut("placementMask").filter(|v| !v.is_null()) {
                for tile in mask["tiles"].as_array_mut().unwrap() {
                    let hash = ref_hash(&tile["maskBytes"]);
                    tile.as_object_mut().unwrap().remove("maskBytes");
                    tile["size"] = hash["size"].clone();
                    tile["sha256"] = hash["sha256"].clone();
                }
            }
        }
    }
    fn js_numbers(value: Value) -> Value {
        match value {
            Value::Number(number) => {
                let n = number.as_f64().unwrap_or_default();
                if n.fract() == 0.0 && n.abs() < 9.0e15 {
                    Value::from(n as i64)
                } else {
                    Value::Number(number)
                }
            }
            Value::Array(values) => Value::Array(values.into_iter().map(js_numbers).collect()),
            Value::Object(values) => Value::Object(
                values
                    .into_iter()
                    .map(|(key, value)| (key, js_numbers(value)))
                    .collect(),
            ),
            other => other,
        }
    }
    js_numbers(value)
}

fn first_difference(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()) {
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => {
                        if let Some(diff) = first_difference(a, b, &format!("{path}.{key}")) {
                            return Some(diff);
                        }
                    }
                    (a, b) => {
                        return Some(format!("{path}.{key}: expected {a:?}, actual {b:?}"));
                    }
                }
            }
            None
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(format!(
                    "{path}: expected {} items, actual {}",
                    a.len(),
                    b.len()
                ));
            }
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                if let Some(diff) = first_difference(a, b, &format!("{path}[{i}]")) {
                    return Some(diff);
                }
            }
            None
        }
        (a, b) if a == b => None,
        (a, b) => Some(format!("{path}: expected {a}, actual {b}")),
    }
}

#[test]
fn malformed_project_manifests_are_checked_from_real_packs() {
    let cases: Vec<(Vec<PackWriteEntry>, &str)> = vec![
        (
            vec![PackWriteEntry::buffer(
                "db\\x_tables\\y",
                vec![1; 10],
                false,
            )],
            "This pack is not an editable WHMM unit-painter project.",
        ),
        (
            vec![PackWriteEntry::buffer(PROJECT_MANIFEST, Vec::new(), false)],
            "The unit painter project manifest has an invalid size.",
        ),
        (
            vec![PackWriteEntry::buffer(
                "whmm_unit_painter/PROJECT.JSON",
                vec![1; 1024 * 1024 + 1],
                false,
            )],
            "The unit painter project manifest has an invalid size.",
        ),
        (
            vec![PackWriteEntry::buffer(
                PROJECT_MANIFEST,
                b"not zstd".to_vec(),
                true,
            )],
            "The unit painter project manifest could not be read.",
        ),
        (
            vec![PackWriteEntry::buffer(
                PROJECT_MANIFEST,
                b"not json".to_vec(),
                false,
            )],
            "The unit painter project manifest is not valid JSON.",
        ),
    ];
    for (index, (entries, error)) in cases.into_iter().enumerate() {
        let temp = Temp(std::env::temp_dir().join(format!(
            "whmm-painter-malformed-{}-{index}",
            std::process::id()
        )));
        let _ = std::fs::remove_dir_all(&temp.0);
        std::fs::create_dir_all(&temp.0).unwrap();
        let path = temp.0.join("malformed.pack");
        write_pack_sorted(
            &path.to_string_lossy(),
            PackGame::Wh3,
            entries,
            &[],
            PackType::Mod,
        )
        .unwrap();
        let (result, buffers) = read_open_project(&path.to_string_lossy()).unwrap();
        assert!(!result.success, "case {index} unexpectedly opened");
        assert_eq!(result.error.as_deref(), Some(error), "case {index}");
        assert!(
            buffers.is_empty(),
            "case {index} should not allocate project buffers"
        );
    }
}

#[test]
fn manifest_slot_order_uses_the_validated_adapter_rank_without_reordering_host_input() {
    let variants = vec![
        VariantSelection {
            slot_path: "z/slot".into(),
            choice_index: 2.0,
        },
        VariantSelection {
            slot_path: "A/slot".into(),
            choice_index: 1.0,
        },
        VariantSelection {
            slot_path: "a/slot".into(),
            choice_index: 0.0,
        },
    ];
    let order = vec![
        "a/slot".to_string(),
        "z/slot".to_string(),
        "A/slot".to_string(),
    ];
    let sorted = order_variant_selections(&variants, Some(&order)).unwrap();
    assert_eq!(
        sorted
            .iter()
            .map(|variant| variant.slot_path.as_str())
            .collect::<Vec<_>>(),
        vec!["a/slot", "z/slot", "A/slot"]
    );
    assert_eq!(
        variants[0].slot_path, "z/slot",
        "host request insertion order remains intact"
    );
    assert!(order_variant_selections(&variants, Some(&order[..2])).is_err());
    assert!(
        order_variant_selections(
            &variants,
            Some(&["z/slot".into(), "z/slot".into(), "A/slot".into()])
        )
        .is_err()
    );
}

#[test]
fn all_six_unit_painter_packs_and_reopened_projects_match_typescript_goldens() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../");
    let golden_path = root.join("test/fixtures/unitPainterGolden.json");
    let golden: Value = serde_json::from_slice(&std::fs::read(&golden_path).unwrap()).unwrap();
    let schema = root
        .join("schema/schema_wh3.json.zst")
        .to_string_lossy()
        .to_string();
    let cases = [
        ("withoutFactionScope", false, false),
        ("withFactionScope", true, false),
        ("projectOnly", false, true),
        ("distinctSlotsWithoutFactionScope", false, false),
        ("distinctSlotsWithFactionScope", true, false),
        ("distinctSlotsProjectOnly", true, true),
    ];
    for (case_index, (name, has_faction, project_only)) in cases.into_iter().enumerate() {
        // The three case-only cases differ from the TypeScript goldens on the Rust path: the export dedupes the repeated
        // slots first (`rustCaseOnlyDeduped`, generated by the TypeScript writer from the deduped list).
        let case_only = !name.contains("distinctSlots");
        let expected = if case_only {
            &golden["rustCaseOnlyDeduped"][name]
        } else {
            &golden["cases"][name]
        };
        let temp = Temp(std::env::temp_dir().join(format!(
            "whmm-painter-golden-{}-{case_index}",
            std::process::id()
        )));
        let _ = std::fs::remove_dir_all(&temp.0);
        std::fs::create_dir_all(&temp.0).unwrap();
        let project = project(has_faction);
        let (variants, variant_order) = if case_only {
            let raw: JsValue = serde_json::from_str(
                r#"[{"slotPath":"head/Hair","choiceIndex":1},{"slotPath":"head/hair","choiceIndex":2},
                    {"slotPath":"Body/armour","choiceIndex":0},{"slotPath":"body/Armour","choiceIndex":3}]"#,
            )
            .unwrap();
            let sanitized = sanitize_painter_variant_selections(&raw);
            // The adapter's case-sensitive localeCompare order still lists every spelling.
            let adapter_order = ["body/Armour", "Body/armour", "head/hair", "head/Hair"]
                .map(String::from)
                .to_vec();
            let order = drop_case_duplicate_order_entries(adapter_order, &sanitized);
            let mut by_slot = sanitized.clone();
            by_slot.sort_by(|a, b| a.slot_path.cmp(&b.slot_path));
            assert_eq!(variants(expected), by_slot, "{name} deduped selections");
            (sanitized, order)
        } else {
            let variants = variants(expected);
            let order = variants.iter().map(|v| v.slot_path.clone()).collect::<Vec<_>>();
            (variants, order)
        };
        let mut entries = if project_only {
            Vec::new()
        } else {
            let generated = temp.0.join("generated");
            let (mut files, _) = host_files(&generated);
            if let Some(scope) = &project.faction_scope {
                let root = normalize_asset_virtual_path(ASSET);
                let root_file = files
                    .iter_mut()
                    .find(|f| normalize_asset_virtual_path(&f.name) == root)
                    .unwrap();
                root_file.name = format!(
                    "variantmeshes\\variantmeshdefinitions\\{}.variantmeshdefinition",
                    scope.new_variant_filename
                );
                files.extend(faction_entries(scope, &schema).unwrap());
            }
            files
        };
        entries.extend(
            build_project_entries(ASSET, &variants, &project, Some(&variant_order)).unwrap(),
        );
        entries.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
        let pack_path = temp.0.join("result.pack").to_string_lossy().to_string();
        write_pack_sorted(&pack_path, PackGame::Wh3, entries, &[], PackType::Mod).unwrap();
        let packed = std::fs::read(&pack_path).unwrap();
        assert_eq!(
            packed.len(),
            expected["packBytes"].as_u64().unwrap() as usize,
            "{name} size"
        );
        assert_eq!(
            sha256_hex(&packed),
            expected["packSha256"].as_str().unwrap(),
            "{name} pack hash"
        );
        let reader = PackReader::open(&pack_path, PackGame::Wh3, 512 * 1024 * 1024).unwrap();
        let mut entries_out = Vec::new();
        let mut file_names = Vec::new();
        let mut manifest = None;
        for (index, entry) in reader.index().entries.iter().enumerate() {
            let bytes = reader.read_payload(index, 512 * 1024 * 1024).unwrap();
            if entry.name == PROJECT_MANIFEST {
                manifest = Some(String::from_utf8(bytes.clone()).unwrap());
            }
            entries_out
                .push(json!({"name":entry.name,"size":bytes.len(),"sha256":sha256_hex(&bytes)}));
            file_names.push(entry.name.clone());
        }
        assert_eq!(
            entries_out,
            expected["entries"].as_array().unwrap().clone(),
            "{name} ordered members"
        );
        assert_eq!(
            file_names,
            expected["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect::<Vec<_>>(),
            "{name} files"
        );
        let manifest = manifest.expect("project manifest entry");
        assert_eq!(
            manifest,
            expected["projectJson"].as_str().unwrap(),
            "{name} manifest"
        );
        let (opened, buffers) = read_open_project(&pack_path).unwrap();
        {
            assert!(opened.success, "{name}: {:?}", opened.error);
            let canonical = canonical_open(opened.project.as_ref().unwrap(), &buffers);
            assert_eq!(
                canonical,
                expected["openedProject"],
                "{name} reopened bytes: {}",
                first_difference(&expected["openedProject"], &canonical, "project")
                    .unwrap_or_default()
            );
        }
    }
}

#[test]
fn painter_export_dedupes_case_only_slots_and_keeps_exact_duplicate_and_visuals_semantics() {
    let raw: JsValue = serde_json::from_str(
        r#"[{"slotPath":" A/Slot ","choiceIndex":1},{"slotPath":"b","choiceIndex":0},
            {"slotPath":"a/slot","choiceIndex":5},{"slotPath":"B","choiceIndex":2},{"slotPath":"b","choiceIndex":7},
            {"slotPath":"","choiceIndex":1},{"slotPath":"c","choiceIndex":-1}]"#,
    )
    .unwrap();
    let painter = sanitize_painter_variant_selections(&raw);
    let pairs = |list: &[VariantSelection]| {
        list.iter()
            .map(|v| (v.slot_path.clone(), v.choice_index))
            .collect::<Vec<_>>()
    };
    // Last spelling and choice win, at the first entry's position.
    assert_eq!(pairs(&painter), vec![("a/slot".to_string(), 5.0), ("b".to_string(), 7.0)]);
    // Exact duplicates behave as before (last wins, first position), and Visuals stays case sensitive.
    let exact: JsValue = serde_json::from_str(
        r#"[{"slotPath":"x","choiceIndex":1},{"slotPath":"y","choiceIndex":2},{"slotPath":"x","choiceIndex":3}]"#,
    )
    .unwrap();
    let expected = vec![("x".to_string(), 3.0), ("y".to_string(), 2.0)];
    assert_eq!(pairs(&sanitize_painter_variant_selections(&exact)), expected);
    assert_eq!(pairs(&sanitize_variant_selections(&exact)), expected);
    assert_eq!(
        pairs(&sanitize_variant_selections(&raw)),
        vec![
            ("A/Slot".to_string(), 1.0),
            ("b".to_string(), 7.0),
            ("a/slot".to_string(), 5.0),
            ("B".to_string(), 2.0)
        ]
    );
    // An order from the adapter that still names the dropped spellings is accepted; a bogus one is not.
    let order = vec!["A/Slot", "a/slot", "B", "b"].into_iter().map(String::from).collect::<Vec<_>>();
    let cleaned = drop_case_duplicate_order_entries(order, &painter);
    assert_eq!(cleaned, vec!["a/slot".to_string(), "b".to_string()]);
    assert!(order_variant_selections(&painter, Some(&cleaned)).is_ok());
    let bogus = drop_case_duplicate_order_entries(vec!["a/slot".into(), "zzz".into()], &painter);
    assert!(order_variant_selections(&painter, Some(&bogus)).is_err());
}

#[test]
fn case_only_duplicate_painter_export_reopens_through_the_rust_reader_with_deduped_selections() {
    let raw: JsValue = serde_json::from_str(
        r#"[{"slotPath":"head/Hair","choiceIndex":1},{"slotPath":"body/x","choiceIndex":4},{"slotPath":"head/hair","choiceIndex":2}]"#,
    )
    .unwrap();
    let variants = sanitize_painter_variant_selections(&raw);
    let order = drop_case_duplicate_order_entries(
        vec!["body/x".into(), "head/Hair".into(), "head/hair".into()],
        &variants,
    );
    let temp = Temp(std::env::temp_dir().join(format!("whmm-painter-dedupe-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&temp.0);
    std::fs::create_dir_all(&temp.0).unwrap();
    let entries = build_project_entries(ASSET, &variants, &project(false), Some(&order)).unwrap();
    let pack_path = temp.0.join("dedupe.pack").to_string_lossy().to_string();
    write_pack_sorted(&pack_path, PackGame::Wh3, entries, &[], PackType::Mod).unwrap();
    let (opened, _) = read_open_project(&pack_path).unwrap();
    assert!(opened.success, "{:?}", opened.error);
    let slots = opened
        .project
        .unwrap()
        .variant_selections
        .iter()
        .map(|v| (v.slot_path.clone(), v.choice_index))
        .collect::<Vec<_>>();
    assert_eq!(slots, vec![("body/x".to_string(), 4), ("head/hair".to_string(), 2)]);
}

#[test]
fn old_formats_and_malformed_manifest_metadata_are_rejected() {
    let manifest = |version: u32, colors: Value, textures: Value| {
        let mut manifest = serde_json::json!({
            "formatVersion": version,
            "sourceVariantMeshDefinition": "variantmeshes\\variantmeshdefinitions\\unit.variantmeshdefinition",
            "variantSelections": [],
            "activeLayerId": "layer-1",
            "selectedColor": "#abcdef",
            "layers": [{ "id": "layer-1", "name": "Paint 1", "visible": true, "opacity": 1, "textures": textures }]
        });
        manifest["usedColorHistory"] = colors;
        parse_manifest(&manifest.to_string()).map(|_| ()).err()
    };
    let none = serde_json::json!([]);
    assert_eq!(manifest(3, none.clone(), none.clone()), None, "the base manifest is valid");
    for version in [1, 2] {
        let error = manifest(version, none.clone(), none.clone()).unwrap();
        assert!(error.contains("Expected version 3"), "{error}");
    }
    let repeated_tile = serde_json::json!([{
        "sourceVirtualPath": "variantmeshes\\unit\\body_base_colour.dds",
        "width": 4096, "height": 4096, "tileSize": 64, "tileKeys": [0, 0],
        "filePath": "whmm_unit_painter\\layers\\01_layer-1\\textures\\001.tiles.zst",
        "encoding": "zstd"
    }]);
    let error = manifest(3, none.clone(), repeated_tile).unwrap();
    assert!(error.to_lowercase().contains("tile"), "{error}");
    let error = manifest(3, serde_json::json!(["#123456", "not-a-color"]), none).unwrap();
    assert!(error.contains("used-colour"), "{error}");
}
