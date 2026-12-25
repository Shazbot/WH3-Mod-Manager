//! `buildNativePatchLaunchPlan` of `planner.ts`: discovery, flow merging, version selection, then the retry loop that
//! validates the composition, loads every payload, checks the assets and the target hash, and drops optional packages
//! that fail. The finished plan keeps its block bytes in memory (`Arc`); only a diagnostic view is ever serialised.
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::sync::Arc;

use whmm_core::json::Json;

use crate::assets::{effective_asset_bytes, sort_effective_packs};
use crate::compose::{package_id, validate_selected_composition};
use crate::decode::{node_open_error, read_native_patch_pack_entry_with, PackedFile, ReadHooks};
use crate::discovery::{resolve_package_candidates, Candidate};
use crate::failure::{skip_failed_native_patches, NativePatchPackageError, PlanError, SkippedNotice};
use crate::flow_merge::{resolve_flow_contribution_candidates, EnabledPack, RuntimeContribution};
use crate::hashing::Sha256;
use crate::index::NativePatchPack;
use crate::jsx::{array, get, number, text};
use crate::payloads::{load_candidate_payloads, PreparedPackage, MAX_TOTAL_PAYLOAD_BYTES};
use crate::select::choose_highest_priority_version;

/// Shared state of one planning run: the packs it opened to read an entry (first open first, each once).
#[derive(Default)]
pub struct PlanContext {
    reads: RefCell<Vec<String>>,
}

impl PlanContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// `readNativePatchPackEntry`, recording the pack file it opens.
    pub fn read_entry(&self, pack_path: &str, entry: &PackedFile, max_decoded: f64, expected: Option<f64>) -> Result<Vec<u8>, String> {
        let record = |path: &str| {
            let mut reads = self.reads.borrow_mut();
            if !reads.iter().any(|existing| existing == path) {
                reads.push(path.to_string());
            }
        };
        read_native_patch_pack_entry_with(pack_path, entry, max_decoded, expected, ReadHooks { on_open: Some(&record), ..ReadHooks::default() })
    }

    /// Notes a file the planner opens that is not a pack entry read (the target exe it hashes).
    pub fn note_open(&self, path: &str) {
        let mut reads = self.reads.borrow_mut();
        if !reads.iter().any(|existing| existing == path) {
            reads.push(path.to_string());
        }
    }

    pub fn packs_read(&self) -> Vec<String> {
        self.reads.borrow().clone()
    }
}

/// What `buildNativePatchLaunchPlan` takes besides the effective-content callback and the skipped-package sink.
pub struct PlanInput {
    pub run_id: String,
    pub target_path: String,
    pub enabled_packs: Vec<EnabledPack>,
    pub runtime_contributions: Vec<RuntimeContribution>,
}

/// `NativePatchLaunchPlan`.
#[derive(Debug, Clone)]
pub struct NativePatchLaunchPlan {
    pub protocol: u8,
    pub run_id: String,
    pub target_path: String,
    pub target_sha256: Option<String>,
    pub packages: Vec<Arc<PreparedPackage>>,
}

/// SHA-256 of a file, read in chunks. A directory or a missing file fails with Node's `readFileSync` text.
fn hash_target(path: &str, context: &PlanContext) -> Result<String, String> {
    context.note_open(path);
    if std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return Err("EISDIR: illegal operation on a directory, read".into());
    }
    let mut file = File::open(path).map_err(|error| node_open_error(path, &error))?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut chunk).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        hasher.update(&chunk[..count]);
    }
    Ok(hasher.finalize_hex())
}

struct RunState {
    prepared: HashMap<usize, Arc<PreparedPackage>>,
    effective: Option<Vec<NativePatchPack>>,
    target_hash: Option<String>,
}

enum Failure {
    /// A pack-index error: the plan aborts (D-NP-INDEX-ERROR).
    Index(String),
    /// Anything else: `active` are the packages it implicates when it is not a `NativePatchPackageError`.
    Plan { error: PlanError, active: Vec<String> },
}

fn attempt(
    selected: &[Candidate],
    input: &PlanInput,
    effective_content: &mut dyn FnMut() -> Result<Vec<NativePatchPack>, String>,
    state: &mut RunState,
    context: &PlanContext,
) -> Result<NativePatchLaunchPlan, Failure> {
    let plan_error = |error: PlanError, active: &[String]| Failure::Plan { error, active: active.to_vec() };
    validate_selected_composition(selected).map_err(|error| plan_error(error, &[]))?;
    let payload_size: f64 = selected.iter().map(|candidate| array(&candidate.manifest, "blocks").iter().map(|block| number(block, "size").unwrap_or(f64::NAN)).sum::<f64>()).sum();
    if payload_size > MAX_TOTAL_PAYLOAD_BYTES {
        let message = format!("selected native patch payloads exceed the {}-byte total limit", whmm_core::js::number_to_string(MAX_TOTAL_PAYLOAD_BYTES));
        return Err(plan_error(PlanError::Package(NativePatchPackageError { message, package_ids: Vec::new(), packages: Vec::new() }), &[]));
    }
    let mut selected_packages: Vec<Arc<PreparedPackage>> = Vec::new();
    for candidate in selected {
        let active = vec![package_id(&candidate.manifest).to_string()];
        let prepared = match state.prepared.get(&candidate.uid) {
            Some(prepared) => Arc::clone(prepared),
            None => {
                let prepared = Arc::new(load_candidate_payloads(candidate, context).map_err(|message| plan_error(PlanError::Plain(message), &active))?);
                state.prepared.insert(candidate.uid, Arc::clone(&prepared));
                prepared
            }
        };
        for asset in array(&prepared.manifest, "assets") {
            if state.effective.is_none() {
                let packs = effective_content().map_err(Failure::Index)?;
                state.effective = Some(sort_effective_packs(packs));
            }
            let packs = state.effective.as_deref().unwrap_or(&[]);
            effective_asset_bytes(asset, packs, context).map_err(|message| plan_error(PlanError::Plain(message), &active))?;
        }
        let expected = get(&prepared.manifest, "target").and_then(|target| text(target, "sha256")).filter(|hash| !hash.is_empty());
        if let Some(expected) = expected {
            if state.target_hash.is_none() {
                state.target_hash = Some(hash_target(&input.target_path, context).map_err(|message| plan_error(PlanError::Plain(message), &active))?);
            }
            let actual = state.target_hash.clone().unwrap_or_default();
            if actual != expected {
                return Err(plan_error(PlanError::Plain(format!("Warhammer3.exe SHA-256 mismatch: expected {expected}, found {actual}")), &active));
            }
        }
        selected_packages.push(prepared);
    }
    let target_sha256 = selected_packages.iter().find_map(|item| get(&item.manifest, "target").and_then(|target| text(target, "sha256")).filter(|hash| !hash.is_empty()).map(str::to_string));
    Ok(NativePatchLaunchPlan { protocol: 1, run_id: input.run_id.clone(), target_path: input.target_path.clone(), target_sha256, packages: selected_packages })
}

/// `buildNativePatchLaunchPlan`. `effective_content` is called at most once per attempt that needs it (and again after a
/// failed call, like the TS `effectivePacks ??=`). `None`: every package was skipped, launch without patches.
pub fn build_native_patch_launch_plan(
    input: &PlanInput,
    effective_content: &mut dyn FnMut() -> Result<Vec<NativePatchPack>, String>,
    on_skipped_package: &mut dyn FnMut(SkippedNotice),
    context: &PlanContext,
) -> Result<Option<NativePatchLaunchPlan>, PlanError> {
    let packs: Vec<Arc<NativePatchPack>> = input.enabled_packs.iter().map(|enabled| Arc::clone(&enabled.pack)).collect();
    let standalone = resolve_package_candidates(&packs, on_skipped_package, context)?;
    let flow = resolve_flow_contribution_candidates(&input.enabled_packs, &standalone, &input.runtime_contributions, context)?;
    let mut candidates: Vec<Candidate> = standalone.into_iter().chain(flow).collect();
    for (uid, candidate) in candidates.iter_mut().enumerate() {
        candidate.uid = uid;
    }
    let mut selected = choose_highest_priority_version(candidates);
    let mut state = RunState { prepared: HashMap::new(), effective: None, target_hash: None };
    while !selected.is_empty() {
        match attempt(&selected, input, effective_content, &mut state, context) {
            Ok(plan) => return Ok(Some(plan)),
            Err(Failure::Index(message)) => return Err(PlanError::Pack(message)),
            Err(Failure::Plan { error, active }) => {
                let (package_ids, message) = match &error {
                    PlanError::Package(error) => (error.package_ids.clone(), error.message.clone()),
                    other => (active, other.message().to_string()),
                };
                selected = skip_failed_native_patches(selected, &package_ids, &message, on_skipped_package).map_err(PlanError::Package)?;
            }
        }
    }
    Ok(None)
}

/// A manifest value as `JSON.stringify` sees it: the `undefined` marker of a format-1 manifest's `signatures` key is dropped.
pub fn clean_undefined(value: &Json) -> Json {
    match value {
        Json::Obj(object) => Json::Obj(object.iter().filter(|(_, item)| !matches!(item, Json::Str(text) if text == crate::template::UNDEFINED)).map(|(key, item)| (key.clone(), clean_undefined(item))).collect()),
        Json::Arr(items) => Json::Arr(items.iter().map(clean_undefined).collect()),
        other => other.clone(),
    }
}

/// `JSON.stringify(manifest)`.
pub fn manifest_json_string(manifest: &Json) -> String {
    clean_undefined(manifest).to_json_string()
}
