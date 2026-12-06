//! WVPI v2 builder and encoder. This mirrors `buildVanillaPackIndex` and `encodeVanillaPackIndex`.
use std::collections::HashMap;

use crate::json::{obj, Json};
use crate::vanilla_db_cache::{build_front_coded_block, checkpoint_bytes};

use super::{
    normalize_path, PackIndexIdentity, VanillaPackIndex, FORMAT_VERSION, HEADER_BYTES, MAGIC,
};

const MAX_INDEXED_PACKS: usize = 0xffff;

fn u32_len(name: &str, len: usize) -> Result<u32, String> {
    u32::try_from(len).map_err(|_| format!("WVPI {name} exceeds the v2 format limit"))
}

/// Builds the uncompressed v2 index bytes. Each tuple is a successful pack in manifest order and contains its
/// basename and file paths in pack index order. Invalid/absent packs are omitted by the caller; an empty valid pack
/// remains in `packs` and therefore retains its pack id.
pub fn build_bytes(
    identity: &PackIndexIdentity,
    packs: &[(String, Vec<String>)],
) -> Result<Vec<u8>, String> {
    if packs.len() > MAX_INDEXED_PACKS {
        return Err(format!(
            "WVPI pack count {} exceeds {MAX_INDEXED_PACKS}",
            packs.len()
        ));
    }

    let mut pack_names = Vec::with_capacity(packs.len());
    let mut winners: HashMap<Vec<u16>, u16> = HashMap::new();
    for (pack_id, (pack_name, paths)) in packs.iter().enumerate() {
        let pack_id = u16::try_from(pack_id).map_err(|_| "WVPI pack id exceeds u16".to_string())?;
        pack_names.push(pack_name.as_str());
        for path in paths {
            winners.insert(normalize_path(path), pack_id);
        }
    }

    let mut entries: Vec<(Vec<u16>, u16)> = winners.into_iter().collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let keys: Vec<&[u16]> = entries.iter().map(|(key, _)| key.as_slice()).collect();
    let block = build_front_coded_block(&keys);
    let checkpoints = checkpoint_bytes(&block.checkpoints);
    let pack_ids: Vec<u8> = entries
        .iter()
        .flat_map(|(_, id)| id.to_le_bytes())
        .collect();
    let names = pack_names.join("\n");
    let identity_json = obj([
        ("game", Json::from(identity.game.clone())),
        ("dataFolder", Json::from(identity.data_folder.clone())),
        ("manifestSize", Json::from(identity.manifest_size)),
        ("manifestMtimeMs", Json::from(identity.manifest_mtime_ms)),
        ("packCount", Json::from(identity.pack_count)),
    ])
    .to_json_string();

    let identity_bytes = identity_json.as_bytes();
    let name_bytes = names.as_bytes();
    let lengths = [
        u32_len("identity", identity_bytes.len())?,
        u32_len("entry count", entries.len())?,
        u32_len("front-coded block", block.bytes.len())?,
        u32_len("checkpoint region", checkpoints.len())?,
        u32_len("pack-id region", pack_ids.len())?,
        u32_len("pack-name region", name_bytes.len())?,
    ];
    let total = HEADER_BYTES
        .checked_add(identity_bytes.len())
        .and_then(|n| n.checked_add(block.bytes.len()))
        .and_then(|n| n.checked_add(checkpoints.len()))
        .and_then(|n| n.checked_add(pack_ids.len()))
        .and_then(|n| n.checked_add(name_bytes.len()))
        .ok_or_else(|| "WVPI output length overflow".to_string())?;
    let mut out = Vec::with_capacity(total);
    for word in [
        MAGIC,
        FORMAT_VERSION,
        lengths[0],
        lengths[1],
        lengths[2],
        lengths[3],
        lengths[4],
        lengths[5],
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(identity_bytes);
    out.extend_from_slice(&block.bytes);
    out.extend_from_slice(&checkpoints);
    out.extend_from_slice(&pack_ids);
    out.extend_from_slice(name_bytes);

    // Validate the complete output before callers publish it.
    VanillaPackIndex::open_bytes(&out)
        .map_err(|error| format!("WVPI encoder produced an invalid index: {error:?}"))?;
    // Keep an explicit check against accidental alternate sorting/normalization at the API boundary.
    debug_assert!(entries.windows(2).all(|pair| pair[0].0 < pair[1].0));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_builder_keeps_manifest_order_winners_and_empty_successful_packs() {
        let identity = PackIndexIdentity {
            game: "wh3".into(),
            data_folder: "<TMP>".into(),
            manifest_size: 62.0,
            manifest_mtime_ms: 1_700_000_000_000.0,
            pack_count: 4.0,
        };
        let packs = vec![
            (
                "z-first.pack".into(),
                vec![
                    "DB/alpha.bin".into(),
                    "db/😀.bin".into(),
                    "db/shared.bin".into(),
                ],
            ),
            (
                "a-later.pack".into(),
                vec!["db/￿.bin".into(), "db/shared.bin".into()],
            ),
            ("empty.pack".into(), vec![]),
        ];
        let bytes = build_bytes(&identity, &packs).unwrap();
        let index = VanillaPackIndex::open_bytes(&bytes).unwrap();
        assert_eq!(index.identity_json()["dataFolder"], "<TMP>");
        assert_eq!(
            index.pack_names(),
            ["z-first.pack", "a-later.pack", "empty.pack"]
        );
        assert_eq!(index.file_count(), 4);
        assert_eq!(
            super::super::find_pack_containing(&index, "DB/ALPHA.BIN"),
            Some("z-first.pack")
        );
        assert_eq!(
            super::super::find_pack_containing(&index, "db/shared.bin"),
            Some("a-later.pack")
        );
        assert_eq!(
            super::super::find_pack_containing(&index, "db/😀.bin"),
            Some("z-first.pack")
        );
        assert_eq!(
            super::super::find_pack_containing(&index, "db/￿.bin"),
            Some("a-later.pack")
        );
        let identity_text = std::str::from_utf8(
            &bytes[32..32 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize],
        )
        .unwrap();
        assert_eq!(
            identity_text,
            r#"{"game":"wh3","dataFolder":"<TMP>","manifestSize":62,"manifestMtimeMs":1700000000000,"packCount":4}"#
        );
    }
}
