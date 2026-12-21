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
use whmm_native_patches::helper::LaunchOutcome;
use whmm_native_patches::messages::{native_patch_user_message, Outcome};
use whmm_native_patches::plan::{build_native_patch_launch_plan, manifest_json_string, NativePatchLaunchPlan, PlanContext, PlanInput};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::native_patch_templates::native_patches_list_flow_templates;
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

/// What one planner run reports, whoever asked for it.
struct CoreOutcome {
    result: Result<Option<NativePatchLaunchPlan>, PlanError>,
    effective_calls: u32,
    packs_read: Vec<String>,
}

/// The planner as `startGame` runs it: index the enabled packs (memoised), then `buildNativePatchLaunchPlan`.
fn plan_core(
    run_id: &str,
    target_path: &str,
    packs: &[InspectPackArgs],
    effective_packs: &[InspectPackArgs],
    runtime_contributions: Vec<RuntimeContribution>,
    on_skipped: &mut dyn FnMut(SkippedNotice),
) -> CoreOutcome {
    let context = PlanContext::new();
    let effective_calls = RefCell::new(0u32);
    let indexer = RefCell::new(Indexer::default());
    // The enabled packs are indexed first, in launch order; a repeated pack is one pack.
    let mut enabled_positions: Vec<usize> = Vec::new();
    let mut source_paths: Vec<Vec<String>> = Vec::new();
    for pack in packs {
        let position = match indexer.borrow_mut().index(pack) {
            Ok(position) => position,
            Err(message) => return CoreOutcome { result: Err(PlanError::Pack(message)), effective_calls: 0, packs_read: context.packs_read() },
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
    let input = PlanInput { run_id: run_id.to_string(), target_path: target_path.to_string(), enabled_packs, runtime_contributions };
    let mut effective = || -> Result<Vec<NativePatchPack>, String> {
        *effective_calls.borrow_mut() += 1;
        let mut positions = Vec::new();
        for item in effective_packs {
            positions.push(indexer.borrow_mut().index(item)?);
        }
        let indexer = indexer.borrow();
        Ok(positions.into_iter().map(|position| indexer.packs[position].1.clone()).collect())
    };
    let result = build_native_patch_launch_plan(&input, &mut effective, on_skipped, &context);
    let calls = *effective_calls.borrow();
    CoreOutcome { result, effective_calls: calls, packs_read: context.packs_read() }
}

/// Internal bridge for the inert helper-protocol diagnostic. Prepared payload bytes stay in Rust and are never added
/// to the public planner diagnostic response.
pub(super) fn plan_for_protocol(args: NativePatchesInspectPlanArgs) -> Result<Option<NativePatchLaunchPlan>, String> {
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
    let outcome = plan_core(&args.run_id, &args.target_path, &args.packs, &args.effective, runtime_contributions, &mut |_| {});
    outcome.result.map_err(|error| match error {
        PlanError::Package(error) => error.message,
        PlanError::Plain(message) | PlanError::Pack(message) => message,
    })
}

fn notice_view(notice: SkippedNotice) -> InspectNotice {
    InspectNotice {
        package_id: notice.identity.package_id,
        package_name: notice.identity.package_name,
        source_pack_path: notice.identity.source_pack_path,
        source_mod_name: notice.identity.source_mod_name,
        policy: notice.policy,
        message: notice.message,
    }
}

fn error_view(error: PlanError) -> InspectError {
    match error {
        PlanError::Package(error) => InspectError { message: error.message, kind: "package".into(), package_ids: error.package_ids, packages: error.packages.iter().map(identity_view).collect() },
        PlanError::Plain(message) => InspectError { message, kind: "plain".into(), package_ids: Vec::new(), packages: Vec::new() },
        PlanError::Pack(message) => InspectError { message, kind: "pack".into(), package_ids: Vec::new(), packages: Vec::new() },
    }
}

fn inspect_plan(args: NativePatchesInspectPlanArgs) -> NativePatchesInspectPlanResult {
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
    let mut notices: Vec<InspectNotice> = Vec::new();
    let outcome = plan_core(&args.run_id, &args.target_path, &args.packs, &args.effective, runtime_contributions, &mut |notice| notices.push(notice_view(notice)));
    let finish = |plan: Option<InspectPlan>, error: Option<InspectError>| NativePatchesInspectPlanResult {
        engine: "rust".into(),
        plan,
        notices,
        error,
        packs_read: outcome.packs_read.clone(),
        effective_content_calls: f64::from(outcome.effective_calls),
    };
    match outcome.result {
        Ok(None) => finish(None, None),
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
            finish(Some(view), None)
        }
        Err(error) => finish(None, Some(error_view(error))),
    }
}

/// The whole planner on a described set of packs (`buildNativePatchLaunchPlan`), reporting the plan as sizes and hashes.
#[specta::specta]
pub async fn native_patches_inspect_plan(ctx: CommandContext, args: NativePatchesInspectPlanArgs) -> Result<NativePatchesInspectPlanResult, CommandError> {
    ctx.backend().spawn_cpu(move || inspect_plan(args)).await
}

// ---- The launch path (S8-2 step 2): prepare, launch, discard ----

/// A pack of `native_patches_prepare`: the same fields as the diagnostic planner input minus the hand-made index.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PreparePackArgs {
    pub path: String,
    pub priority: f64,
    #[serde(default)]
    #[specta(optional)]
    pub display_name: Option<String>,
    /// The original mod paths this pack stands for (D-NP-SOURCE-PATH).
    #[serde(default)]
    #[specta(optional)]
    pub source_paths: Option<Vec<String>>,
}

impl From<PreparePackArgs> for InspectPackArgs {
    fn from(pack: PreparePackArgs) -> Self {
        InspectPackArgs { path: pack.path, priority: pack.priority, display_name: pack.display_name, source_paths: pack.source_paths, entries: None }
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesPrepareArgs {
    pub run_id: String,
    pub target_path: String,
    /// The enabled packs in launch order.
    pub packs: Vec<PreparePackArgs>,
    /// The effective content packs in the order they are indexed (computed lazily).
    pub effective: Vec<PreparePackArgs>,
    /// The `nativePatchContributionsHandle` of `flows_run_launch`; consumed (dropped) by this call, also on failure.
    #[serde(default)]
    #[specta(optional)]
    pub contributions_handle: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PreparedPackageInfo {
    pub id: String,
    pub version: String,
    pub source_pack_path: String,
    pub manifest_path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesPrepareResult {
    /// `null` when no package is left (launch without patches) or the plan failed. Pass it to `native_patches_launch` or
    /// `native_patches_discard`; it lives in backend memory until one of them takes it.
    pub plan_handle: Option<String>,
    pub packages: Vec<PreparedPackageInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<InspectError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub user_message: Option<String>,
}

/// One skipped-package notice, as `native_patches_skipped` carries it.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesSkipped {
    pub request_id: Option<String>,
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
    pub log_message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub user_message: Option<String>,
}

impl crate::events::BackendEvent for NativePatchesSkipped {
    const NAME: &'static str = "native_patches_skipped";
}

/// A helper start attempt (`onAttempt`): the command and arguments about to be spawned.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesAttempt {
    pub request_id: Option<String>,
    pub command: String,
    pub args: Vec<String>,
}

impl crate::events::BackendEvent for NativePatchesAttempt {
    const NAME: &'static str = "native_patches_attempt";
}

pub(crate) fn skipped_event(request_id: Option<&str>, notice: SkippedNotice) -> NativePatchesSkipped {
    let identity = notice.identity;
    let source = identity.source_mod_name.as_deref().filter(|name| !name.is_empty())
        .or_else(|| identity.source_pack_path.as_deref().filter(|path| !path.is_empty()))
        .unwrap_or("unknown mod");
    let log_message = format!(
        "Native patch '{}' from '{}' was skipped: {}", identity.package_id, source, notice.message
    );
    let user_message = (notice.policy == "warn").then(|| {
        native_patch_user_message(std::slice::from_ref(&identity), Outcome::Skipped)
    });
    NativePatchesSkipped {
        request_id: request_id.map(str::to_owned),
        package_id: identity.package_id,
        package_name: identity.package_name,
        source_pack_path: identity.source_pack_path,
        source_mod_name: identity.source_mod_name,
        policy: notice.policy,
        message: notice.message,
        log_message,
        user_message,
    }
}

fn prepare_failure_user_message(error: &PlanError) -> String {
    match error {
        PlanError::Pack(message) => format!("The game wasn't started because a pack couldn't be read. {message}"),
        PlanError::Package(error) => native_patch_user_message(&error.packages, Outcome::Stopped),
        PlanError::Plain(_) => native_patch_user_message(&[], Outcome::Stopped),
    }
}

/// `buildNativePatchLaunchPlan` for a launch: indexes the packs, merges the terminal contributions kept behind
/// `contributionsHandle`, and keeps the plan (payload bytes included) in backend memory behind `planHandle`.
/// `native_patches_skipped` events are emitted in order before this resolves. The contributions handle is consumed.
#[specta::specta]
pub async fn native_patches_prepare(ctx: CommandContext, args: NativePatchesPrepareArgs) -> Result<NativePatchesPrepareResult, CommandError> {
    let task_ctx = ctx.clone();
    prepare_plan(ctx.backend(), args, Arc::new(move |notice| task_ctx.emit(&skipped_event(task_ctx.request_id(), notice)))).await
}

/// A skipped-package notice sink (called on a worker thread, in order).
pub(crate) type SkippedSink = Arc<dyn Fn(SkippedNotice) + Send + Sync>;
/// A helper start attempt sink.
pub(crate) type AttemptSink = Arc<dyn Fn(&whmm_native_patches::helper::Invocation) + Send + Sync>;

/// `native_patches_prepare` with the notices handed to `on_skipped` (the launch reports them itself).
pub(crate) async fn prepare_plan(backend: &crate::backend::Backend, args: NativePatchesPrepareArgs, on_skipped: SkippedSink) -> Result<NativePatchesPrepareResult, CommandError> {
    let contributions = match &args.contributions_handle {
        Some(handle) => crate::native_patch_handles::take_contributions(handle).map_err(CommandError::invalid_args)?,
        None => Vec::new(),
    };
    let result = backend
        .spawn_cpu(move || {
            let packs: Vec<InspectPackArgs> = args.packs.into_iter().map(Into::into).collect();
            let effective: Vec<InspectPackArgs> = args.effective.into_iter().map(Into::into).collect();
            plan_core(&args.run_id, &args.target_path, &packs, &effective, contributions, &mut |notice| on_skipped(notice)).result
        })
        .await?;
    Ok(match result {
        Ok(None) => NativePatchesPrepareResult { plan_handle: None, packages: Vec::new(), error: None, user_message: None },
        Ok(Some(plan)) => {
            let packages = plan.packages.iter().map(|package| {
                let identity = package.manifest.get("package");
                PreparedPackageInfo {
                    id: identity.and_then(|item| item.get("id")).and_then(|item| item.as_str()).unwrap_or_default().to_owned(),
                    version: identity.and_then(|item| item.get("version")).and_then(|item| item.as_str()).unwrap_or_default().to_owned(),
                    source_pack_path: package.source_pack_path.clone(),
                    manifest_path: package.manifest_path.clone(),
                }
            }).collect();
            let handle = crate::native_patch_handles::store_plan(Arc::new(plan));
            NativePatchesPrepareResult { plan_handle: Some(handle), packages, error: None, user_message: None }
        }
        Err(error) => NativePatchesPrepareResult {
            plan_handle: None,
            packages: Vec::new(),
            user_message: Some(prepare_failure_user_message(&error)),
            error: Some(error_view(error)),
        },
    })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesLaunchArgs {
    /// From `native_patches_prepare`; consumed (dropped) by this call whatever the outcome.
    pub plan_handle: String,
    pub app_data_path: String,
    /// `process.platform`.
    pub platform: String,
    pub steam_id: String,
    pub game_arguments: Vec<String>,
    pub game_working_directory: String,
    /// The packaged helper, or the explicit path when no development candidate is supplied.
    pub helper_resource_path: String,
    #[serde(default)]
    #[specta(optional)]
    pub helper_development_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesLaunchResult {
    /// `started`, `unpatched` or `failed`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub cancellation_acknowledged: Option<bool>,
    pub packages: Vec<InspectIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub user_message: Option<String>,
}

/// `launchNativePatchPlan`: starts the helper for the prepared plan, retrying with smaller package sets. Runs on its own
/// thread (it waits up to minutes). Events during the call: `native_patches_skipped` and `native_patches_attempt`.
/// The plan handle is dropped when the call ends, whatever the outcome.
#[specta::specta]
pub async fn native_patches_launch(ctx: CommandContext, args: NativePatchesLaunchArgs) -> Result<NativePatchesLaunchResult, CommandError> {
    let (skipped_ctx, attempt_ctx, cancel_ctx) = (ctx.clone(), ctx.clone(), ctx.clone());
    launch_prepared(
        Arc::new(CancelHost { inner: whmm_native_patches::helper::SystemHost::new(), cancelled: Arc::new(move || cancel_ctx.is_cancelled()) }),
        args,
        Arc::new(move |notice| skipped_ctx.emit(&skipped_event(skipped_ctx.request_id(), notice))),
        Arc::new(move |invocation| attempt_ctx.emit(&NativePatchesAttempt { request_id: attempt_ctx.request_id().map(str::to_owned), command: invocation.command.clone(), args: invocation.args.clone() })),
    )
    .await
}

/// A host stopped by a cancelled request (the application is quitting): the state machine tells the helper to cancel,
/// which releases the game it holds, the way every other failed attempt does, and does not retry.
pub(crate) struct CancelHost<H> {
    pub(crate) inner: H,
    pub(crate) cancelled: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl<H: whmm_native_patches::helper::LaunchHost> whmm_native_patches::helper::LaunchHost for CancelHost<H> {
    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }
    fn sleep_ms(&self, ms: u64) {
        self.inner.sleep_ms(ms)
    }
    fn find_executable(&self, command: &str) -> Option<String> {
        self.inner.find_executable(command)
    }
    fn probe_flatpak(&self, flatpak: &str) -> bool {
        self.inner.probe_flatpak(flatpak)
    }
    fn spawn(&self, request: &whmm_native_patches::helper::SpawnRequest) -> Result<Box<dyn whmm_native_patches::helper::HelperProcess>, String> {
        self.inner.spawn(request)
    }
    fn new_run_id(&self) -> String {
        self.inner.new_run_id()
    }
    fn before_cleanup(&self, run_directory: &std::path::Path) {
        self.inner.before_cleanup(run_directory)
    }
    fn cancelled(&self) -> bool {
        (self.cancelled)()
    }
}

/// `launchNativePatchPlan` on its own thread (it waits up to minutes) with the given host and notice sinks.
pub(crate) async fn launch_prepared(
    host: Arc<dyn whmm_native_patches::helper::LaunchHost + Send + Sync>,
    args: NativePatchesLaunchArgs,
    on_skipped: SkippedSink,
    on_attempt: AttemptSink,
) -> Result<NativePatchesLaunchResult, CommandError> {
    let plan = crate::native_patch_handles::take_plan(&args.plan_handle).map_err(CommandError::invalid_args)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("native-patch-launch".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                launch_with_host(host.as_ref(), &plan, &args, &mut |notice| on_skipped(notice), &mut |invocation| on_attempt(invocation))
            }));
            let _ = sender.send(result);
        })
        .map_err(|error| CommandError::internal(error.to_string()))?;
    match receiver.await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(_)) => Err(CommandError::internal("native patch launch panicked")),
        Err(_) => Err(CommandError::internal("native patch launch was dropped")),
    }
}

fn launch_result_view(outcome: LaunchOutcome) -> NativePatchesLaunchResult {
    match outcome {
        LaunchOutcome::Started => NativePatchesLaunchResult { kind: "started".into(), message: None, cancellation_acknowledged: None, packages: Vec::new(), user_message: None },
        LaunchOutcome::Unpatched => NativePatchesLaunchResult { kind: "unpatched".into(), message: None, cancellation_acknowledged: None, packages: Vec::new(), user_message: None },
        LaunchOutcome::Failed { message, cancellation_acknowledged, packages } => NativePatchesLaunchResult {
            kind: "failed".into(),
            message: Some(message),
            cancellation_acknowledged: Some(cancellation_acknowledged),
            user_message: Some(native_patch_user_message(
                &packages,
                if cancellation_acknowledged { Outcome::Stopped } else { Outcome::Unknown },
            )),
            packages: packages.iter().map(identity_view).collect(),
        },
    }
}

pub(crate) fn launch_with_host(
    host: &dyn whmm_native_patches::helper::LaunchHost,
    plan: &NativePatchLaunchPlan,
    args: &NativePatchesLaunchArgs,
    on_skipped: &mut dyn FnMut(SkippedNotice),
    on_attempt: &mut dyn FnMut(&whmm_native_patches::helper::Invocation),
) -> NativePatchesLaunchResult {
    use whmm_native_patches::helper::{launch_plan, LaunchPlanInput, Platform, Timings};
    let game_arguments: Vec<Vec<u16>> = args.game_arguments.iter().map(|item| item.encode_utf16().collect()).collect();
    let platform = Platform::parse(&args.platform);
    let app_data = std::path::PathBuf::from(&args.app_data_path);
    let packaged = std::path::Path::new(&args.helper_resource_path);
    let helper = match args.helper_development_path.as_deref() {
        Some(development) if !packaged.exists() => std::path::Path::new(development),
        _ => packaged,
    };
    let input = LaunchPlanInput {
        plan,
        app_data_path: &app_data,
        platform: &platform,
        steam_id: &args.steam_id,
        game_arguments: &game_arguments,
        game_working_directory: &args.game_working_directory,
        helper_resource_path: helper,
        timings: Timings::default(),
    };
    let outcome = launch_plan(
        host,
        &input,
        on_skipped,
        on_attempt,
    );
    launch_result_view(outcome)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesDiscardArgs {
    pub handle: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesDiscardResult {
    /// False when the handle was already gone (discarding is idempotent).
    pub discarded: bool,
}

/// Drops a plan or contributions handle; for the TypeScript failure paths between flows, prepare and launch.
#[specta::specta]
pub async fn native_patches_discard(_ctx: CommandContext, args: NativePatchesDiscardArgs) -> Result<NativePatchesDiscardResult, CommandError> {
    Ok(NativePatchesDiscardResult { discarded: crate::native_patch_handles::discard(&args.handle) })
}

pub fn commands() -> Vec<Command> {
    collect_commands![native_patches_decode_entry, native_patches_inspect_plan, native_patches_prepare, native_patches_launch, native_patches_discard, native_patches_list_flow_templates]
}
