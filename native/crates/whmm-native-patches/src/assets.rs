//! `effectiveAssetBytes` of `planner.ts`: a required asset is read from the effective content packs.
use whmm_core::json::Json;

use crate::hashing::sha256_hex;
use crate::index::NativePatchPack;
use crate::jsx::{get, js_string, pack_file_key};
use crate::payloads::MAX_TOTAL_PAYLOAD_BYTES;
use crate::plan::PlanContext;

/// `[...packs].sort((first, second) => first.priority - second.priority)`: stable, by priority.
pub fn sort_effective_packs(mut packs: Vec<NativePatchPack>) -> Vec<NativePatchPack> {
    packs.sort_by_key(|pack| pack.priority);
    packs
}

/// `effectiveAssetBytes`: the last pack (in priority order) holding the asset wins; a pack holding it twice is an error
/// even when another pack would win.
pub fn effective_asset_bytes(asset: &Json, sorted_packs: &[NativePatchPack], context: &PlanContext) -> Result<Vec<u8>, String> {
    let virtual_path = js_string(get(asset, "virtual_path"));
    let key = pack_file_key(&virtual_path);
    let mut winner: Option<(&NativePatchPack, &crate::decode::PackedFile)> = None;
    for pack in sorted_packs {
        let matches: Vec<_> = pack.entries.iter().filter(|entry| pack_file_key(&entry.name) == key).collect();
        if matches.len() > 1 {
            return Err(format!("duplicate normalized asset '{virtual_path}' in {}", pack.path));
        }
        if let Some(entry) = matches.first() {
            winner = Some((pack, entry));
        }
    }
    let Some((pack, entry)) = winner else { return Err(format!("required native patch asset is missing: {virtual_path}")) };
    let bytes = context.read_entry(&pack.path, entry, MAX_TOTAL_PAYLOAD_BYTES, None)?;
    if sha256_hex(&bytes) != whmm_core::js::lower(&js_string(get(asset, "sha256"))) {
        return Err(format!("required native patch asset hash mismatch: {virtual_path}"));
    }
    Ok(bytes)
}
