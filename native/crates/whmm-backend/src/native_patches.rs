//! Native patch commands (S8). Diagnostic commands first: `native_patches_decode_entry` runs the planner's payload decoder
//! on one pack entry and `native_patches_inspect_plan` runs the whole planner, both returning sizes and hashes, never
//! payload bytes (large bytes do not cross JSON). Main-only (`src/backend/main.ts`); the typed adapter is
//! `src/utility/nativePatchesNative.ts`.
use std::cell::RefCell;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_native_patches::decode::{read_native_patch_pack_entry_with, PackedFile, ReadHooks, MAX_TOTAL_PAYLOAD_BYTES};
use whmm_native_patches::failure::{NativePatchIdentity, PlanError, SkippedNotice};
use whmm_native_patches::flow_merge::{EnabledPack, RuntimeContribution};
use whmm_native_patches::hashing::{base64_decode_lenient, sha256_hex};
use whmm_native_patches::index::{index_native_patch_pack, path_identity, NativePatchPack};
use whmm_native_patches::plan::{build_native_patch_launch_plan, manifest_json_string, PlanContext, PlanInput};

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

/// A pack of the planner input: an enabled pack, or an effective content pack.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectPackArgs {
    pub path: String,
    pub priority: f64,
    #[serde(default)]
    #[specta(optional)]
    pub display_name: Option<String>,
    /// The original mod paths this pack stands for (D-NP-SOURCE-PATH).
    #[serde(default)]
    #[specta(optional)]
    pub source_paths: Option<Vec<String>>,
    /// A hand-made index (header-less test packs): the file must exist, its entries are these.
    #[serde(default)]
    #[specta(optional)]
    pub entries: Option<Vec<NativePatchEntryArgs>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectContributionArgs {
    pub source_pack_path: String,
    pub source_mod_name: String,
    pub file_name: String,
    /// Diagnostic only: production keeps terminal contribution bytes in backend memory behind a handle (S8-2).
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesInspectPlanArgs {
    pub run_id: String,
    pub target_path: String,
    /// The enabled packs in launch order.
    pub packs: Vec<InspectPackArgs>,
    /// The effective content packs in the order they are indexed (computed lazily, at most once per attempt that needs them).
    pub effective: Vec<InspectPackArgs>,
    pub runtime_contributions: Vec<InspectContributionArgs>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectBytes {
    pub size: f64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectBlock {
    pub id: String,
    pub size: f64,
    pub alignment: f64,
    pub protection: String,
    pub bytes: InspectBytes,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectPackage {
    pub manifest_path: String,
    pub source_pack_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_mod_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_pack_paths: Option<Vec<String>>,
    pub content_hash: String,
    /// `JSON.stringify(manifest)` (the manifest as the plan holds it).
    pub manifest_json: String,
    pub manifest_json_sha256: String,
    pub blocks: Vec<InspectBlock>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectPlan {
    pub protocol: f64,
    pub run_id: String,
    pub target_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub target_sha256: Option<String>,
    pub packages: Vec<InspectPackage>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectNotice {
    pub package_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub package_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_mod_name: Option<String>,
    pub policy: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectIdentity {
    pub package_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub package_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_mod_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InspectError {
    pub message: String,
    /// `package`: a `NativePatchPackageError` (with identities); `pack`: a pack-index error (D-NP-INDEX-ERROR); `plain`.
    pub kind: String,
    pub package_ids: Vec<String>,
    pub packages: Vec<InspectIdentity>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesInspectPlanResult {
    pub engine: String,
    /// `null` when the plan is empty (launch without patches) or failed.
    pub plan: Option<InspectPlan>,
    pub notices: Vec<InspectNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<InspectError>,
    /// The pack files the planner opened to read an entry, first open first, each once.
    pub packs_read: Vec<String>,
    /// How often the effective content packs were computed.
    pub effective_content_calls: f64,
}

fn identity_view(identity: &NativePatchIdentity) -> InspectIdentity {
    InspectIdentity {
        package_id: identity.package_id.clone(),
        package_name: identity.package_name.clone(),
        source_pack_path: identity.source_pack_path.clone(),
        source_mod_name: identity.source_mod_name.clone(),
    }
}

/// `indexNativePatchPack` of `startGame` with its memo: the same path (by identity) is indexed once and its priority is the
/// highest any caller asked for.
#[derive(Default)]
struct Indexer {
    packs: Vec<(String, NativePatchPack)>,
}

impl Indexer {
    fn index(&mut self, args: &InspectPackArgs) -> Result<usize, String> {
        let key = path_identity(&args.path);
        let priority = args.priority as i64;
        if let Some(position) = self.packs.iter().position(|(existing, _)| *existing == key) {
            let pack = &mut self.packs[position].1;
            pack.priority = pack.priority.max(priority);
            return Ok(position);
        }
        let mut pack = match &args.entries {
            Some(entries) => {
                if !std::fs::metadata(&args.path).map(|meta| meta.is_file()).unwrap_or(false) {
                    return Err(format!("Final WH3 pack is missing: {}", args.path));
                }
                NativePatchPack { path: args.path.clone(), entries: entries.iter().cloned().map(PackedFile::from).collect(), priority, display_name: None }
            }
            None => index_native_patch_pack(&args.path, priority)?,
        };
        pack.display_name = args.display_name.clone();
        self.packs.push((key, pack));
        Ok(self.packs.len() - 1)
    }
}

fn inspect_plan(args: NativePatchesInspectPlanArgs) -> NativePatchesInspectPlanResult {
    let context = PlanContext::new();
    let notices: RefCell<Vec<InspectNotice>> = RefCell::new(Vec::new());
    let effective_calls = RefCell::new(0u32);
    let finish = |plan: Option<InspectPlan>, error: Option<InspectError>, notices: Vec<InspectNotice>, effective_calls: u32, context: &PlanContext| NativePatchesInspectPlanResult {
        engine: "rust".into(),
        plan,
        notices,
        error,
        packs_read: context.packs_read(),
        effective_content_calls: f64::from(effective_calls),
    };
    let pack_error = |message: String| InspectError { message, kind: "pack".into(), package_ids: Vec::new(), packages: Vec::new() };

    let indexer = RefCell::new(Indexer::default());
    // The enabled packs are indexed first, in launch order; a repeated pack is one pack.
    let mut enabled_positions: Vec<usize> = Vec::new();
    let mut source_paths: Vec<Vec<String>> = Vec::new();
    for pack in &args.packs {
        let position = match indexer.borrow_mut().index(pack) {
            Ok(position) => position,
            Err(message) => return finish(None, Some(pack_error(message)), Vec::new(), 0, &context),
        };
        let slot = match enabled_positions.iter().position(|existing| *existing == position) {
            Some(slot) => slot,
            None => {
                enabled_positions.push(position);
                source_paths.push(Vec::new());
                enabled_positions.len() - 1
            }
        };
        source_paths[slot].extend(pack.source_paths.iter().flatten().cloned());
    }
    let enabled_packs: Vec<EnabledPack> = {
        let indexer = indexer.borrow();
        enabled_positions.iter().zip(source_paths).map(|(position, source_paths)| EnabledPack { pack: Arc::new(indexer.packs[*position].1.clone()), source_paths }).collect()
    };
    let runtime_contributions: Vec<RuntimeContribution> = args
        .runtime_contributions
        .iter()
        .map(|item| RuntimeContribution {
            source_pack_path: item.source_pack_path.clone(),
            source_mod_name: item.source_mod_name.clone(),
            file_name: item.file_name.clone(),
            bytes: base64_decode_lenient(&item.bytes_base64),
        })
        .collect();
    let input = PlanInput { run_id: args.run_id.clone(), target_path: args.target_path.clone(), enabled_packs, runtime_contributions };
    let mut effective = || -> Result<Vec<NativePatchPack>, String> {
        *effective_calls.borrow_mut() += 1;
        let mut positions = Vec::new();
        for item in &args.effective {
            positions.push(indexer.borrow_mut().index(item)?);
        }
        let indexer = indexer.borrow();
        Ok(positions.into_iter().map(|position| indexer.packs[position].1.clone()).collect())
    };
    let mut on_skipped = |notice: SkippedNotice| {
        notices.borrow_mut().push(InspectNotice {
            package_id: notice.identity.package_id,
            package_name: notice.identity.package_name,
            source_pack_path: notice.identity.source_pack_path,
            source_mod_name: notice.identity.source_mod_name,
            policy: notice.policy,
            message: notice.message,
        });
    };
    let outcome = build_native_patch_launch_plan(&input, &mut effective, &mut on_skipped, &context);
    let calls = *effective_calls.borrow();
    let notices = notices.into_inner();
    match outcome {
        Ok(None) => finish(None, None, notices, calls, &context),
        Ok(Some(plan)) => {
            let packages = plan
                .packages
                .iter()
                .map(|package| {
                    let manifest_json = manifest_json_string(&package.manifest);
                    InspectPackage {
                        manifest_path: package.manifest_path.clone(),
                        source_pack_path: package.source_pack_path.clone(),
                        source_mod_name: package.source_mod_name.clone(),
                        source_pack_paths: package.source_pack_paths.clone(),
                        content_hash: package.content_hash.clone(),
                        manifest_json_sha256: sha256_hex(manifest_json.as_bytes()),
                        manifest_json,
                        blocks: package
                            .blocks
                            .iter()
                            .map(|block| InspectBlock {
                                id: block.id.clone(),
                                size: block.size,
                                alignment: block.alignment,
                                protection: block.protection.clone(),
                                bytes: InspectBytes { size: block.bytes.len() as f64, sha256: sha256_hex(&block.bytes) },
                            })
                            .collect(),
                    }
                })
                .collect();
            let view = InspectPlan { protocol: f64::from(plan.protocol), run_id: plan.run_id.clone(), target_path: plan.target_path.clone(), target_sha256: plan.target_sha256.clone(), packages };
            finish(Some(view), None, notices, calls, &context)
        }
        Err(error) => {
            let view = match error {
                PlanError::Package(error) => InspectError { message: error.message, kind: "package".into(), package_ids: error.package_ids, packages: error.packages.iter().map(identity_view).collect() },
                PlanError::Plain(message) => InspectError { message, kind: "plain".into(), package_ids: Vec::new(), packages: Vec::new() },
                PlanError::Pack(message) => pack_error(message),
            };
            finish(None, Some(view), notices, calls, &context)
        }
    }
}

/// The whole planner on a described set of packs (`buildNativePatchLaunchPlan`), reporting the plan as sizes and hashes.
#[specta::specta]
pub async fn native_patches_inspect_plan(ctx: CommandContext, args: NativePatchesInspectPlanArgs) -> Result<NativePatchesInspectPlanResult, CommandError> {
    ctx.backend().spawn_cpu(move || inspect_plan(args)).await
}

pub fn commands() -> Vec<Command> {
    collect_commands![native_patches_decode_entry, native_patches_inspect_plan]
}
