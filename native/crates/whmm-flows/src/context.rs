//! The execution context of a flow run: one per mod in a launch (as in TypeScript), one per manual run. It holds the
//! facts the request hands over (no Electron or appData reads happen inside Rust), the injected clock and random
//! stream, and the counter state. Read caches (packs, tables, the vanilla caches) join it with the nodes that use them.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;

use crate::determinism::Determinism;
use crate::json::Json;
use crate::taint::CounterTaint;
use whmm_core::vanilla_pack_index::PackIndexIdentity;

/// Identity TS captured while resolving WVPI. A `None` path means an index was built or requested but its file was
/// not confirmed; Rust must then use the vanilla packs in `app_data`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexArg {
    pub identity: PackIndexIdentity,
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunKind {
    /// The editor's Run (`isManualRun`).
    Manual,
    /// A game launch.
    Launch,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ModRef {
    pub name: String,
    pub path: String,
}

/// The slice of `appData` the flows read.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    pub current_game: String,
    pub enabled_mods: Vec<ModRef>,
    pub all_mods: Vec<ModRef>,
    pub all_vanilla_pack_names: Vec<String>,
    pub modders_prefix: String,
}

/// Request-level facts shared by every run of a request. Read only.
#[derive(Clone, Debug)]
pub struct FlowEnvironment {
    pub kind: RunKind,
    pub game_path: String,
    pub data_folder: String,
    pub mods_folder: String,
    pub app_data: AppData,
    /// `DBNameToDBVersions[appData.currentGame]`: table name to its schema versions.
    pub schemas: Json,
    /// `getDefaultTableVersions()`: table name to its default version (`null` when the app has none).
    pub default_table_versions: Json,
    /// The vanilla DB cache file TS ensured (`getVanillaDbCacheReader`), when it got a reader.
    pub vanilla_db_cache_path: Option<String>,
    /// `sortByNameAndLoadOrder(appData.enabledMods)` as paths, lowest priority first: the order the game loads the mods
    /// (TypeScript hands it over; the name sort, pinned positions and load order rules are not recomputed here).
    pub mod_load_order: Vec<String>,
    /// `appData.packsData` then the non-deleted `appData.allMods` with a path: the packs an explicitly selected Native Patch
    /// template pack is looked up in (TypeScript hands the list over).
    pub native_patch_packs: Vec<ModRef>,
    /// Deep Clone's reference data as TypeScript computed it (`getReferencesForGame`, `getDBFieldsReferencedByForGame`,
    /// `gameToTablesWithNumericIds`): `{referencedColumnsByTable, reverseReferencesByTable, numericIdFieldByTable}`.
    pub deep_clone_references: Json,
    /// TS's confirmed vanilla pack index file and the identity it must match.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// The absolute path of the ONNX Runtime library `onnxruntime-node` ships (the ONNX node loads it; set for a graph with an ONNX node).
    pub onnx_runtime_path: Option<String>,
}

/// A saved file a manual run opens: in the viewer (`openModInViewer`), with the shell (`shell.openPath`), or both.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub path: String,
    pub in_viewer: bool,
    pub in_windows: bool,
}

/// The members of one `Set<number>` of `globalCounterTracking`. A counter normally holds integers; a start number a flow
/// option made a string puts strings in the set too (kept apart, as a JS set keeps them apart from numbers).
#[derive(Clone, Debug, Default)]
pub struct UsedNumbers {
    /// `f64` bits, `-0` as `0` and every `NaN` the same (`SameValueZero`).
    pub numbers: HashSet<u64>,
    pub strings: HashSet<String>,
}

impl UsedNumbers {
    pub fn number_key(value: f64) -> u64 {
        if value == 0.0 {
            0
        } else if value.is_nan() {
            f64::NAN.to_bits()
        } else {
            value.to_bits()
        }
    }
}

/// `globalCounterTracking`: the numbers a counter column has used, per source column. It spans every flow of a launch
/// and is cleared by `resetCounters` (audit E1). The shape is finalised with the counter producers (S7-2).
#[derive(Clone, Debug, Default)]
pub struct CounterState {
    pub used: HashMap<String, UsedNumbers>,
    pub taint: CounterTaint,
}

impl CounterState {
    /// `resetCounterTracking`: the used numbers and their taint.
    pub fn reset(&mut self) {
        self.used.clear();
        self.taint.reset();
    }
}

/// The determinism and the counters outlive a context (they were process globals in TypeScript), so a fresh context
/// (`start_new_context`) keeps both and drops what belongs to one mod's run: the flow identity now, the read caches and
/// the in-memory output packs when the nodes that fill them land.
#[derive(Debug)]
pub struct FlowContext {
    pub env: Arc<FlowEnvironment>,
    /// Editor runs also use caches; only explicitly manual runs may open saved output files.
    pub is_manual_run: bool,
    pub flow_file_name: Option<String>,
    pub flow_source_pack_path: Option<String>,
    pub flow_source_pack_name: Option<String>,
    pub determinism: Determinism,
    pub counters: CounterState,
    pub pack_path_substitutes: HashMap<String, String>,
    /// The table read caches of this context.
    pub caches: crate::tables::TableCaches,
    /// `outputPackByPath`: what Save Changes has put (or loaded) into each output pack in this context.
    pub output_packs: HashMap<String, Vec<crate::output::OutFile>>,
    /// Saved files the adapter opens after the run (`openSavedFileForManualRun`), in the order they were saved.
    pub opens: Vec<OpenRequest>,
    /// Set when a block of the vanilla DB cache failed its checksum: the reason. The adapter then runs TS's discard.
    pub vanilla_db_cache_corrupt: Option<String>,
}

impl FlowContext {
    pub fn new(env: Arc<FlowEnvironment>, determinism: Determinism) -> Self {
        let is_manual_run = env.kind == RunKind::Manual;
        Self {
            env,
            is_manual_run,
            flow_file_name: None,
            flow_source_pack_path: None,
            flow_source_pack_name: None,
            determinism,
            counters: CounterState::default(),
            pack_path_substitutes: HashMap::new(),
            caches: crate::tables::TableCaches::default(),
            output_packs: HashMap::new(),
            opens: Vec::new(),
            vanilla_db_cache_corrupt: None,
        }
    }
}

impl FlowContext {
    /// A new `FlowExecutionContext` for the next mod of a launch (the run's `freshContext`).
    pub fn start_new_context(&mut self) {
        self.flow_file_name = None;
        self.flow_source_pack_path = None;
        self.flow_source_pack_name = None;
        self.caches.clear();
        self.output_packs.clear();
    }
}
