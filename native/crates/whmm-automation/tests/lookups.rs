//! The read-only reference operations where the parity corpus does not reach. Ports the applicable cases of
//! `test/automation/{materials,visualCache,lookups}.node.test.ts`.
mod common;
#[path = "../../whmm-core/src/rmv2/testmodel.rs"]
mod testmodel;

use common::{context, Workspace};
use serde_json::{json, Value as J};
use testmodel::{model, TestPart};
use whmm_automation::references::rows::Session;
use whmm_automation::references::store::Store;
use whmm_automation::references::{incoming, prepare, units, Inputs};
use whmm_automation::registry::execute;
use whmm_automation::{Code, Json};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

fn pack(path: &str, files: &[(&str, &[u8])]) {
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
}

fn run(request: J) -> Result<J, Code> {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    let context = context(None, None);
    match execute(&context, &input) {
        Ok(outcome) => Ok(serde_json::from_str(&outcome.data.to_json()).unwrap()),
        Err(error) => Err(error.code),
    }
}

fn rmv2(texture: &str) -> Vec<u8> {
    let part = TestPart {
        textures: vec![(0, texture.to_string())],
        ..TestPart::new()
    };
    model(&[vec![part]], &[0], 0, &[], None)
}

fn codes(data: &J) -> Vec<&str> {
    data["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["code"].as_str().unwrap())
        .collect()
}

const MODEL: &str = "models\\pair.rigid_model_v2";
const WS: &str = "variantmeshes\\via.wsmodel";
const DIRECT: &str = "variantmeshes\\direct.variantmeshdefinition";

/// One model loaded twice by a variant mesh definition and once through a WS model.
fn mixed(path: &str) {
    let direct = format!(
        "<root><SLOT><VARIANT_MESH_REFERENCE>{MODEL}</VARIANT_MESH_REFERENCE>\
         <VARIANT_MESH_REFERENCE>{MODEL}</VARIANT_MESH_REFERENCE></SLOT></root>"
    );
    let ws = format!(
        "<model><geometry>{MODEL}</geometry><materials><material lod_index=\"0\" part_index=\"0\">\
         materials\\via.xml.material</material></materials></model>"
    );
    let material = "<material><name>skin_alpha_on</name><shader>shaders\\skin.xml</shader><textures>\
        <texture><slot>t_xml_base_colour</slot><source>textures\\declared.dds</source></texture>\
        <texture><slot>t_xml_dither</slot><source>textures\\declared.dds</source></texture></textures>\
        <params><param><name>roughness</name><type>float</type><value>0.5</value></param></params></material>";
    pack(
        path,
        &[
            (MODEL, &rmv2("textures\\old_embedded.dds")),
            (DIRECT, direct.as_bytes()),
            (WS, ws.as_bytes()),
            ("materials\\via.xml.material", material.as_bytes()),
            ("textures\\declared.dds", b"dds"),
        ],
    );
}

#[test]
fn direct_and_ws_materials_stay_apart_and_bindings_are_bounded() {
    let space = Workspace::new();
    let source = space.path("mixed.pack");
    mixed(&source);
    let data = run(
        json!({"operation": "asset_materials", "packPaths": [&source],
                          "assetPaths": [DIRECT, WS]}),
    )
    .unwrap();
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{data}");
    let direct: Vec<&J> = items.iter().filter(|i| i["loadMode"] == "direct").collect();
    assert_eq!(direct.len(), 2);
    assert!(direct.iter().all(|i| i["partComplete"] == false));
    assert_eq!(direct[0]["conditional"][0]["choiceIndex"], 0);
    assert_eq!(direct[1]["conditional"][0]["choiceIndex"], 1);
    let ws = items.iter().find(|i| i["loadMode"] == "wsmodel").unwrap();
    assert_eq!(ws["partComplete"], true, "{ws}");
    assert_eq!(ws["embeddedTextures"][0]["resolution"]["status"], "missing");
    assert_eq!(ws["materialSource"]["name"], "skin_alpha_on");
    assert_eq!(ws["effectiveTextures"][1]["typeId"], J::Null);
    assert_eq!(ws["effectiveTextures"][1]["recognized"], false);
    assert_eq!(data["complete"], false);

    let reverse = run(
        json!({"operation": "asset_find_references", "packPaths": [&source],
                             "targetPath": MODEL}),
    )
    .unwrap();
    assert_eq!(
        reverse["coverage"]["loaderCounts"],
        json!({"direct": 2, "wsmodel": 1})
    );
    let modes: Vec<&J> = reverse["references"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| &edge["loadMode"])
        .collect();
    assert_eq!(modes, ["direct", "direct", "wsmodel"]);

    let bounded = run(
        json!({"operation": "asset_materials", "packPaths": [&source],
                             "assetPaths": [DIRECT], "maxBindings": 1}),
    )
    .unwrap();
    assert_eq!(bounded["total"], 1);
    assert_eq!(bounded["complete"], false);
    assert!(codes(&bounded).contains(&"ASSET_MATERIALS_BINDING_LIMIT"));
}

#[test]
fn ws_documents_without_one_geometry_are_incomplete_and_textures_are_no_roots() {
    let space = Workspace::new();
    for (name, xml) in [
        ("none.pack", "<model><materials/></model>"),
        (
            "two.pack",
            "<model><geometry>a.rigid_model_v2</geometry><geometry>b.rigid_model_v2</geometry><materials/></model>",
        ),
    ] {
        let source = space.path(name);
        pack(&source, &[(WS, xml.as_bytes())]);
        let data = run(json!({"operation": "asset_materials", "packPaths": [&source],
                              "assetPaths": [WS]}))
        .unwrap();
        assert_eq!(data["complete"], false);
        assert_eq!(data["total"], 0);
        let found = codes(&data);
        assert_eq!(
            found.iter().filter(|c| **c == "INVALID_WSMODEL_GEOMETRY").count(),
            1,
            "{data}"
        );
        assert_eq!(
            run(json!({"operation": "asset_materials", "packPaths": [&source],
                       "assetPaths": ["textures\\a.dds"]})),
            Err(Code::InvalidArgument)
        );
    }
}

/// Edges, scanned sources and diagnostics of the incoming index of `targets`.
fn index_of(source: &str, targets: &[&str]) -> (bool, usize, usize, usize) {
    let context = context(None, None);
    let inputs = Inputs {
        mod_packs: vec![source],
        visuals_only: true,
        ..Inputs::default()
    };
    let store = Store::new(&context, prepare(&context, &inputs).unwrap());
    let session = Session::new(&store);
    let targets: Vec<String> = targets.iter().map(|t| t.to_string()).collect();
    let index = incoming::create(&session, &targets, 10, 1).unwrap();
    (
        index.complete,
        index.edges(),
        index.scanned_sources,
        index.diagnostics.len(),
    )
}

#[test]
fn only_requested_textures_count_against_the_edge_budget() {
    let space = Workspace::new();
    let source = space.path("textures.pack");
    let mut xml = String::from("<root>");
    let names: Vec<String> = (0..2000)
        .map(|i| format!("textures\\unrelated_{i}.dds"))
        .collect();
    for name in &names {
        xml.push_str(&format!("<source>{name}</source>"));
    }
    xml.push_str("<source>textures/target.dds</source></root>");
    let mut files: Vec<(&str, &[u8])> = vec![
        ("variantmeshes\\many.wsmodel", xml.as_bytes()),
        ("textures\\target.dds", b"target"),
    ];
    files.extend(names.iter().map(|name| (name.as_str(), b"u".as_slice())));
    pack(&source, &files);
    assert_eq!(index_of(&source, &["textures/target.dds"]), (true, 1, 1, 0));
    // A texture nothing provides needs no source to be read.
    assert_eq!(
        index_of(&source, &["textures/missing.dds"]),
        (true, 0, 0, 0)
    );
}

#[test]
fn unit_categories_fall_back_from_group_to_caste_to_category() {
    assert_eq!(
        units::classify("lord", "cavalry", "infantry"),
        "InfantryMissile"
    );
    assert_eq!(units::classify(" Lord ", "cavalry", ""), "Lord");
    assert_eq!(units::classify("", "war_beast", ""), "MonsterBeast");
    assert_eq!(units::classify("", "", ""), "Unknown");
}

#[test]
fn embedded_textures_a_ws_model_replaces_are_not_followed() {
    let space = Workspace::new();
    let source = space.path("ws-only.pack");
    let ws = format!(
        "<model><geometry>{MODEL}</geometry><materials><material lod_index=\"0\" part_index=\"0\">\
         materials\\valid.xml.material</material></materials></model>"
    );
    pack(
        &source,
        &[
            (MODEL, &rmv2("textures\\missing-obsolete.dds")),
            (WS, ws.as_bytes()),
            (
                "materials\\valid.xml.material",
                b"<material><name>regular</name><textures><texture><slot>diffuse</slot>\
                  <source>textures\\valid.dds</source></texture></textures></material>",
            ),
            ("textures\\valid.dds", b"dds"),
        ],
    );
    let data = run(
        json!({"operation": "asset_materials", "packPaths": [&source],
                          "assetPaths": [WS]}),
    )
    .unwrap();
    assert_eq!(data["complete"], true, "{data}");
    assert_eq!(data["total"], 1);
    assert_eq!(data["items"][0]["loadMode"], "wsmodel");
    assert_eq!(data["items"][0]["partComplete"], true);
}
