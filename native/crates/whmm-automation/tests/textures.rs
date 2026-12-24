//! The texture inventory where the parity corpus does not reach. Ports the applicable cases of
//! `test/automation/textures.node.test.ts`.
mod common;
#[path = "common/db.rs"]
mod db;

use common::{context, Workspace};
use db::{file, write_pack};
use serde_json::{json, Value as J};
use whmm_automation::registry::execute;
use whmm_automation::Json;

fn inventory(source: &str) -> (J, Vec<String>) {
    let request = json!({"operation": "pack_textures", "packPath": source}).to_string();
    let outcome = execute(
        &context(None, None),
        &serde_json::from_str::<Json>(&request).unwrap(),
    )
    .unwrap();
    let codes = outcome
        .diagnostics
        .iter()
        .filter_map(|item| match item.get("code") {
            Some(whmm_automation::Value::Str(code)) => Some(code.clone()),
            _ => None,
        })
        .collect();
    (
        serde_json::from_str(&outcome.data.to_json()).unwrap(),
        codes,
    )
}

/// A DX10 BC1 texture with `bytes` of blocks.
fn dds(width: u32, height: u32, mips: u32, dxgi: u32, bytes: usize) -> Vec<u8> {
    let mut out = vec![0u8; 148 + bytes];
    let mut put = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    for (at, value) in [
        (4, 124),
        (8, 0x21007),
        (12, height),
        (16, width),
        (28, mips),
        (76, 32),
        (80, 4),
        (128, dxgi),
        (132, 3),
        (140, 1),
    ] {
        put(at, value);
    }
    out[..4].copy_from_slice(b"DDS ");
    out[84..88].copy_from_slice(b"DX10");
    out
}

#[test]
fn malformed_truncated_and_unknown_formats_get_no_invented_estimate() {
    let space = Workspace::new();
    let source = space.path("textures.pack");
    let unknown = dds(4, 4, 1, 12345, 8);
    // 8x4 with four mips is 40 bytes of blocks; only 16 are stored.
    let truncated = dds(8, 4, 4, 71, 16);
    let invalid = b"not a DDS".to_vec();
    write_pack(
        &source,
        &[
            file("textures\\unknown.dds", &unknown),
            file("textures\\truncated.dds", &truncated),
            file("textures\\invalid.dds", &invalid),
        ],
    );
    let (data, codes) = inventory(&source);
    assert_eq!(data["complete"], false, "{data}");
    assert_eq!(data["total"], 3);
    assert_eq!(
        data["totals"]["logicalBytes"],
        unknown.len() + truncated.len() + invalid.len()
    );
    assert_eq!(data["totals"]["unknownEstimates"], 2);
    assert_eq!(data["totals"]["unknownLogicalSizes"], 0);
    let files = &data["files"];
    assert_eq!(files[0]["status"], "invalid", "{files}");
    assert_eq!(files[0]["estimatedDdsPayloadBytes"], J::Null);
    assert_eq!(files[1]["complete"], false);
    assert_eq!(files[1]["estimatedDdsPayloadBytes"], 40);
    assert_eq!(files[2]["format"], "DXGI_12345");
    assert_eq!(files[2]["layoutSupported"], false);
    assert_eq!(files[2]["estimatedDdsPayloadBytes"], J::Null);
    for code in [
        "INVALID_DDS",
        "TRUNCATED_DDS_CHAIN",
        "UNSUPPORTED_DDS_LAYOUT",
    ] {
        assert!(codes.iter().any(|found| found == code), "{code}: {codes:?}");
    }
}

#[test]
fn the_depth_of_a_volume_is_part_of_its_dimensions() {
    let space = Workspace::new();
    let source = space.path("volume.pack");
    let mut volume = dds(4, 4, 1, 71, 24);
    for (at, value) in [(24, 3_u32), (112, 0x20_0000), (132, 4)] {
        volume[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    write_pack(&source, &[file("textures\\volume.dds", &volume)]);
    let (data, _) = inventory(&source);
    assert_eq!(data["complete"], true, "{data}");
    assert_eq!(data["totals"]["powerOfTwo"], 0);
    assert_eq!(data["totals"]["nonPowerOfTwo"], 1);
    assert_eq!(data["totals"]["estimatedDdsPayloadBytes"], 24);
    assert_eq!(data["totals"]["dimensions"]["4x4x3"], 1);
    assert_eq!(data["files"][0]["resourceDimension"], "3D");
    assert_eq!(data["files"][0]["depth"], 3);
    assert_eq!(data["files"][0]["isPowerOfTwo"], false);
}
