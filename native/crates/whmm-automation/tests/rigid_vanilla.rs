//! Model shapes of the vanilla packs through `pack_validate` and the other model operations.
#[path = "../../whmm-core/src/rmv2/testmodel.rs"]
mod testmodel;

use serde_json::{json, Value as J};
use testmodel::{
    billboard_model, custom_terrain_model, non_finite_uv_model, short_material_model, TestPart,
    BILLBOARD_VERTICES,
};
use whmm_automation::context::Context;
use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::registry::execute;
use whmm_automation::Json;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

const MODEL: &str = "models\\a.rigid_model_v2";

/// A pack holding one model, removed when dropped.
struct Pack(std::path::PathBuf);

impl Pack {
    fn new(name: &str, model: &[u8]) -> Self {
        let folder =
            std::env::temp_dir().join(format!("whmm-vanilla-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let pack = Pack(folder);
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0xff, 0xff, 0xff, 0x7f],
            dependencies: Vec::new(),
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        let entries = [PackWriteEntry::buffer(
            MODEL.to_string(),
            model.to_vec(),
            false,
        )];
        write_raw_pack(&pack.file("source.pack"), &entries, &metadata).expect("source");
        pack
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    fn run(&self, mut request: J) -> Result<J, String> {
        let source = self.file("source.pack");
        match request["operation"].as_str() {
            Some("asset_materials") => request["packPaths"] = json!([source]),
            _ => request["packPath"] = json!(source),
        }
        let context = Context::new(FilesystemPolicy::new(None, None, Default::default()));
        let request = Json::parse(&request.to_string()).expect("request");
        match execute(&context, &request) {
            Ok(outcome) => Ok(serde_json::from_str(&outcome.data.to_json()).expect("data")),
            Err(error) => Err(error.message),
        }
    }

    fn validate(&self) -> J {
        self.run(json!({"operation": "pack_validate"}))
            .expect("validate")
    }
}

impl Drop for Pack {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn with_code<'a>(data: &'a J, code: &str) -> Vec<&'a str> {
    data["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|item| item["code"] == code)
        .map(|item| item["message"].as_str().expect("message"))
        .collect()
}

#[test]
fn non_finite_uvs_warn_and_non_finite_positions_fail() {
    let mut model = non_finite_uv_model();
    let data = Pack::new("uv", &model).validate();
    assert_eq!(data["valid"], true, "{data}");
    assert_eq!(data["validationComplete"], true);
    assert_eq!(
        with_code(&data, "NON_FINITE_RMV2_UV"),
        ["LOD 0 part 0: 2 vertex UVs are not finite"]
    );

    let vertices = 168 + u32::from_le_bytes(model[176..180].try_into().unwrap()) as usize;
    model[vertices..vertices + 2].copy_from_slice(&0x7c00u16.to_le_bytes());
    let data = Pack::new("position", &model).validate();
    assert_eq!(data["valid"], false);
    assert_eq!(
        with_code(&data, "INVALID_RMV2_MODEL"),
        ["vertex position contains a non-finite number"]
    );
}

#[test]
fn tree_billboards_are_validated_inspected_and_never_patched() {
    for below in [0, 24] {
        let model = billboard_model(below);
        let pack = Pack::new(&format!("billboard{below}"), &model);
        let data = pack.validate();
        assert_eq!(data["valid"], true, "{data}");
        assert_eq!(data["validationComplete"], true);
        assert_eq!(data["unsupportedRigidPartCount"], 0);
        // The billboard's three textures are references; the other part has two.
        assert_eq!(with_code(&data, "MISSING_RMV2_TEXTURE").len(), 5);

        let data = pack
            .run(json!({"operation": "rigid_inspect", "filePath": MODEL}))
            .expect("inspect");
        let part = &data["items"][1];
        assert_eq!(part["vertexCount"], BILLBOARD_VERTICES);
        assert_eq!(part["textures"].as_array().unwrap().len(), 3);
        assert_eq!(part["uvRanges"][0]["min"], json!([0.5, 0]));

        let patch = |edits: J| {
            pack.run(json!({"operation": "rigid_patch", "filePath": MODEL,
                            "outputPath": pack.file("output.pack"), "edits": edits}))
        };
        let textures = json!([{"type": 27, "path": "base.dds"}]);
        for edits in [
            json!([{"textures": textures}]),
            json!([{"lodIndex": 1, "textures": textures}]),
            json!([{"lodIndex": 0, "materialType": 89}]),
            json!([{"lodIndex": 1, "materialType": "weighted"}]),
        ] {
            let error = patch(edits).expect_err("refused");
            assert!(error.contains("tree_billboard_material"), "{error}");
        }
        patch(json!([{"lodIndex": 0, "textures": textures}])).expect("patch");
        let written = PackReader::open(
            &pack.file("output.pack"),
            PackGame::Wh3,
            DEFAULT_MAX_INDEX_BYTES,
        )
        .expect("output")
        .read_payload(0, 1 << 24)
        .expect("model");
        let billboard = |bytes: &[u8]| {
            let at = u32::from_le_bytes(bytes[180..184].try_into().unwrap()) as usize;
            bytes[at..].to_vec()
        };
        assert_eq!(billboard(&written), billboard(&model));
        assert!(written.len() > model.len());
    }
}

#[test]
fn a_bad_embedded_path_warns_and_the_later_slots_are_checked() {
    let part = TestPart {
        textures: vec![
            (0, "/bworm_01_base_colour.dds".into()),
            (1, "gone.dds".into()),
        ],
        ..TestPart::new()
    };
    let model = testmodel::model(&[vec![part]], &[0], 0, &[], None);
    let pack = Pack::new("path", &model);
    let data = pack.validate();
    assert_eq!(data["valid"], true, "{data}");
    assert_eq!(data["unresolvedRigidTextureCount"], 2);
    assert_eq!(
        with_code(&data, "INVALID_RMV2_TEXTURE_PATH"),
        ["invalid embedded texture path at LOD 0 part 0 slot 0: /bworm_01_base_colour.dds"]
    );
    assert_eq!(with_code(&data, "MISSING_RMV2_TEXTURE").len(), 1);

    let data = pack
        .run(json!({"operation": "asset_materials", "assetPaths": [MODEL]}))
        .expect("materials");
    let textures = &data["items"][0]["effectiveTextures"];
    assert_eq!(textures[0]["resolution"]["status"], "invalid", "{data}");
    assert_eq!(textures[1]["resolution"]["status"], "missing");
}

#[test]
fn only_the_short_blend_material_is_unsupported() {
    let data = Pack::new("short96", &short_material_model(96)).validate();
    assert_eq!(data["valid"], true, "{data}");
    assert_eq!(data["validationComplete"], false);
    assert_eq!(
        with_code(&data, "UNSUPPORTED_RMV2_PART"),
        ["LOD 0 part 0: Unsupported short RMV2 weighted_texture_blend terrain material"]
    );
    let data = Pack::new("short65", &short_material_model(65)).validate();
    assert_eq!(data["valid"], false);
    assert_eq!(
        with_code(&data, "INVALID_RMV2_MODEL"),
        ["weighted material header exceeds the material span"]
    );
}

#[test]
fn packed_custom_terrain_normals_are_not_read_as_floats() {
    let data = Pack::new("terrain", &custom_terrain_model()).validate();
    assert_eq!(data["valid"], true, "{data}");
    assert_eq!(data["validationComplete"], true);
}
