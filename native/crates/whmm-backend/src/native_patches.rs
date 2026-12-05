//! Native patch commands (S8). Diagnostic commands first: `native_patches_decode_entry` runs the planner's payload decoder
//! on one pack entry and returns sizes and hashes, never the payload (large bytes do not cross JSON). Main-only
//! (`src/backend/main.ts`); the typed adapter is `src/utility/nativePatchesNative.ts`.
use serde::{Deserialize, Serialize};
use whmm_native_patches::decode::{read_native_patch_pack_entry_with, PackedFile, ReadHooks, MAX_TOTAL_PAYLOAD_BYTES};
use whmm_native_patches::hashing::sha256_hex;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

/// A `PackedFile` of the planner's index. The numbers are `f64` because a hand-made index can hold what JavaScript holds.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub struct NativePatchEntryArgs {
    pub name: String,
    pub file_size: f64,
    pub start_pos: f64,
    pub is_compressed: bool,
}

impl From<NativePatchEntryArgs> for PackedFile {
    fn from(entry: NativePatchEntryArgs) -> Self {
        PackedFile { name: entry.name, file_size: entry.file_size, start_pos: entry.start_pos, is_compressed: entry.is_compressed }
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesDecodeEntryArgs {
    pub pack_path: String,
    pub entry: NativePatchEntryArgs,
    /// Default 512 MiB.
    #[serde(default)]
    #[specta(optional)]
    pub max_decoded_bytes: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub expected_decoded_bytes: Option<f64>,
    /// Test only: the read of the stored bytes comes back this many bytes short (the TS harness stubs `readSync`).
    #[serde(default)]
    #[specta(optional)]
    pub simulate_short_read_by: Option<u32>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesDecodeEntryResult {
    /// Always `rust`: the parity harness refuses a result that does not carry it.
    pub engine: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub length: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

/// `readNativePatchPackEntry` on one entry: `{ok, length, sha256}` or `{ok: false, error}`.
#[specta::specta]
pub async fn native_patches_decode_entry(ctx: CommandContext, args: NativePatchesDecodeEntryArgs) -> Result<NativePatchesDecodeEntryResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let hooks = ReadHooks { short_read_by: args.simulate_short_read_by.unwrap_or(0) as usize, ..ReadHooks::default() };
            let entry = PackedFile::from(args.entry);
            match read_native_patch_pack_entry_with(&args.pack_path, &entry, args.max_decoded_bytes.unwrap_or(MAX_TOTAL_PAYLOAD_BYTES), args.expected_decoded_bytes, hooks) {
                Ok(bytes) => NativePatchesDecodeEntryResult { engine: "rust".into(), ok: true, length: Some(bytes.len() as f64), sha256: Some(sha256_hex(&bytes)), error: None },
                Err(error) => NativePatchesDecodeEntryResult { engine: "rust".into(), ok: false, length: None, sha256: None, error: Some(error) },
            }
        })
        .await
}

pub fn commands() -> Vec<Command> {
    collect_commands![native_patches_decode_entry]
}
