//! `rigid_patch` keeps every byte the edits do not name (`rigidOperations.node.test.ts`).
#[path = "../../whmm-core/src/rmv2/testmodel.rs"]
mod testmodel;

use testmodel::{model, TestPart};
use whmm_automation::context::Context;
use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::registry::execute;
use whmm_automation::Json;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
use whmm_core::rmv2::{parse_rmv2, Model, ParseOptions};

const MODEL: &str = "models\\a.rigid_model_v2";

struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("whmm-rigid-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("folder");
        Folder(path)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Patches `bytes` with `edits` and returns the model of the written pack.
fn patch(folder: &Folder, bytes: &[u8], edits: &str) -> Vec<u8> {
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
    let (source, output) = (folder.file("source.pack"), folder.file("output.pack"));
    let entries = [PackWriteEntry::buffer(
        MODEL.to_string(),
        bytes.to_vec(),
        false,
    )];
    write_raw_pack(&source, &entries, &metadata).expect("source");
    let request = format!(
        r#"{{"operation":"rigid_patch","packPath":{},"filePath":{},"outputPath":{},"edits":{edits}}}"#,
        quoted(&source),
        quoted(MODEL),
        quoted(&output)
    );
    let context = Context::new(FilesystemPolicy::new(None, None, Default::default()));
    execute(&context, &Json::parse(&request).expect("request")).expect("patch");
    let written =
        PackReader::open(&output, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).expect("output");
    assert_eq!(written.index().entries.len(), 1);
    written.read_payload(0, 1 << 24).expect("model")
}

fn quoted(text: &str) -> String {
    Json::Str(text.into()).to_json_string()
}

fn parse(bytes: &[u8]) -> Model {
    parse_rmv2(bytes, ParseOptions::default()).expect("model")
}

#[test]
fn geometry_attachments_gaps_padding_and_trailer_are_kept() {
    let folder = Folder::new("bytes");
    let part = TestPart {
        attachments: 2,
        material_padding: 5,
        section_padding: 9,
        ..TestPart::new()
    };
    let lods = vec![vec![part]; 4];
    let original = model(&lods, &[2, 0, 3, 1], 7, &[0xde, 0xad], None);
    let edits = r#"[{"textures":[{"type":"Gloss","path":null},{"type":27,"path":"base.dds"}],
        "materialType":"weighted_skin","alphaMode":"transparent"}]"#;
    let patched = patch(&folder, &original, edits);
    let (before, after) = (parse(&original), parse(&patched));
    let order = |m: &Model| {
        let mut lods: Vec<_> = m.lods.iter().collect();
        lods.sort_by_key(|lod| lod.first_mesh_offset);
        lods.iter().map(|lod| lod.lod_index).collect::<Vec<_>>()
    };
    assert_eq!(order(&before), order(&after));
    assert_eq!(before.trailing.of(&original), after.trailing.of(&patched));
    assert_eq!(before.interstitial.len(), after.interstitial.len());
    for (a, b) in before.interstitial.iter().zip(&after.interstitial) {
        assert_eq!(a.of(&original), b.of(&patched));
    }
    for (a, b) in before.lods.iter().zip(&after.lods) {
        let (a, b) = (&a.parts[0], &b.parts[0]);
        assert_eq!(a.vertices.of(&original), b.vertices.of(&patched));
        assert_eq!(a.indices.of(&original), b.indices.of(&patched));
        assert_eq!(a.padding.of(&original), b.padding.of(&patched));
        let material = |part: &whmm_core::rmv2::Part, bytes: &[u8]| {
            part.material.of(bytes).expect("material").to_vec()
        };
        let (old, new) = (material(a, &original), material(b, &patched));
        // The fixed block but for the two counts, and the attachment points.
        assert_eq!(old[..716], new[..716]);
        assert_eq!(old[732..860 + 168], new[732..860 + 168]);
        assert_eq!(old[old.len() - 5..], new[new.len() - 5..]);
        assert_eq!(b.material_type_id, 70);
        let textures: Vec<_> = b
            .textures
            .iter()
            .flatten()
            .map(|t| (t.type_id, t.path.as_str()))
            .collect();
        assert_eq!(textures, [(Some(0), "diffuse.dds"), (Some(27), "base.dds")]);
    }
}

#[test]
fn an_empty_lod_at_the_file_end_follows_it() {
    let folder = Folder::new("empty");
    let lods = [vec![TestPart::new()], vec![], vec![TestPart::new()]];
    let original = model(&lods, &[2, 0], 0, &[], None);
    let edits = r#"[{"lodIndex":0,"textures":[{"type":27,"path":"base.dds"}]}]"#;
    let patched = patch(&folder, &original, edits);
    assert!(patched.len() > original.len());
    assert_eq!(
        parse(&patched).lods[1].first_mesh_offset as usize,
        patched.len()
    );
}
