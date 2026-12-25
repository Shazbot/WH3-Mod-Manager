//! The mod compatibility check as a backend command (S1b-1, wired into `getCompatData` in S1b-3a). The engine lives
//! in `whmm-compat`; this module is the adapter: argument mapping, the bundled-schema cache, throttled progress
//! events and cancellation.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};
use whmm_compat::result::CheckType;
use whmm_compat::{CompatError, CompatInput, PackCollisions, Report};
use whmm_core::db::Schema;
use whmm_core::pack::PackGame;

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::{BackendEvent, WindowTarget};
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompatCheckOptions {
    /// `appData.isCompatCheckingVanillaPacks`: also analyse the scripts and XML of the vanilla packs.
    #[serde(default)]
    pub is_compat_checking_vanilla_packs: bool,
    /// `appData.allVanillaPackNames`; defaults to the names of `vanillaPackPaths`.
    #[serde(default)]
    pub all_vanilla_pack_names: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompatCheckArgs {
    /// Mod packs in check order.
    pub mod_pack_paths: Vec<String>,
    /// Vanilla packs, checked after the mods.
    pub vanilla_pack_paths: Vec<String>,
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// `schema_<game>.json.zst`; required.
    #[serde(default)]
    pub schema_path: Option<String>,
    /// The vanilla DB cache (`WDBC`); vanilla tables are parsed from `db.pack` when absent or unusable.
    #[serde(default)]
    pub vanilla_db_cache_path: Option<String>,
    #[serde(default)]
    pub options: CompatCheckOptions,
    /// Persistent per-pack analysis cache file. Unreadable or mismatching files are treated as empty.
    #[serde(default)]
    pub analysis_cache_path: Option<String>,
    /// Stored in the analysis cache header; a cache from another app version is ignored.
    #[serde(default)]
    pub app_version: Option<String>,
}

/// `PackCollisionsCheckProgressData`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompatProgress {
    pub request_id: Option<String>,
    pub current_index: u32,
    pub max_index: u32,
    pub first_pack_name: String,
    pub second_pack_name: String,
    #[serde(rename = "type")]
    pub kind: CheckType,
}

impl BackendEvent for CompatProgress {
    const NAME: &'static str = "compat_progress";
}

type SchemaStamp = (u64, Option<SystemTime>);
type SchemaCache = Mutex<HashMap<String, (SchemaStamp, Arc<Schema>)>>;

fn schema_cache() -> &'static SchemaCache {
    static CACHE: OnceLock<SchemaCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The bundled schema, parsed once per file stamp.
pub(crate) fn load_schema(path: &str) -> Result<Arc<Schema>, CommandError> {
    let stamp: SchemaStamp = std::fs::metadata(path)
        .map(|m| (m.len(), m.modified().ok()))
        .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {path}: {e}")))?;
    if let Some((cached_stamp, schema)) = schema_cache().lock().ok().and_then(|c| c.get(path).cloned()) {
        if cached_stamp == stamp {
            return Ok(schema);
        }
    }
    let schema = Arc::new(Schema::load_zst(path).map_err(|e| CommandError::internal(e.to_string()))?);
    if let Ok(mut cache) = schema_cache().lock() {
        cache.insert(path.to_string(), (stamp, schema.clone()));
    }
    Ok(schema)
}

/// Sends `compat_progress` like the app's throttle: stage boundaries and the final report always, others at most
/// every 50 ms.
struct ProgressReporter {
    ctx: CommandContext,
    state: Mutex<(Option<Instant>, Option<CheckType>)>,
    window_progress: bool,
}

/// Whether a report is sent; `last` is the time and stage of the previous one sent.
fn report_due(last: &mut (Option<Instant>, Option<CheckType>), now: Instant, is_final: bool, kind: CheckType) -> bool {
    let recent = last.0.is_some_and(|t| now.duration_since(t).as_millis() < 50);
    if last.1 == Some(kind) && !is_final && recent {
        return false;
    }
    *last = (Some(now), Some(kind));
    true
}

impl Report for ProgressReporter {
    fn progress(&self, current_index: usize, max_index: usize, first: &str, second: &str, kind: CheckType) {
        let now = Instant::now();
        {
            let Ok(mut state) = self.state.lock() else { return };
            if !report_due(&mut state, now, current_index >= max_index, kind) {
                return;
            }
        }
        if self.ctx.is_cancelled() { return; }
        let progress = CompatProgress {
            request_id: self.ctx.request_id().map(str::to_string),
            current_index: current_index as u32,
            max_index: max_index as u32,
            first_pack_name: first.to_string(),
            second_pack_name: second.to_string(),
            kind,
        };
        if self.window_progress {
            let payload = serde_json::json!({"currentIndex": progress.current_index, "maxIndex": progress.max_index,
                "firstPackName": progress.first_pack_name, "secondPackName": progress.second_pack_name, "type": progress.kind});
            self.ctx.backend().shared.sink.emit_window(WindowTarget::Main, "setPackCollisionsCheckProgress", payload.to_string());
        } else {
            self.ctx.emit(&progress);
        }
    }

    fn cancelled(&self) -> bool {
        self.ctx.is_cancelled()
    }
}

#[cfg(any(test, feature = "test-harness"))]
/// Runs the mod compat check over real packs, including DB table reference resolution. Events: `compat_progress`.
#[specta::specta]
pub async fn compat_check(ctx: CommandContext, args: CompatCheckArgs) -> Result<PackCollisions, CommandError> {
    run_compat_check(ctx, args, false).await
}

pub(crate) async fn run_compat_check(ctx: CommandContext, args: CompatCheckArgs, window_progress: bool) -> Result<PackCollisions, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let schema_path =
        args.schema_path.clone().ok_or_else(|| CommandError::invalid_args("schemaPath is required"))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let schema = load_schema(&schema_path)?;
            let input = CompatInput {
                mod_pack_paths: args.mod_pack_paths,
                vanilla_pack_paths: args.vanilla_pack_paths,
                game,
                schema,
                vanilla_db_cache_path: args.vanilla_db_cache_path,
                is_compat_checking_vanilla_packs: args.options.is_compat_checking_vanilla_packs,
                all_vanilla_pack_names: args.options.all_vanilla_pack_names,
                analysis_cache_path: args.analysis_cache_path,
                app_version: args.app_version,
            };
            let reporter = ProgressReporter { ctx, state: Mutex::new((None, None)), window_progress };
            whmm_compat::run(&input, &reporter).map_err(|e| match e {
                CompatError::Cancelled => CommandError::cancelled(),
                CompatError::Failed(message) => CommandError::internal(message),
            })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![compat_check]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn progress_is_throttled_to_50_ms_but_stage_boundaries_and_the_final_report_pass() {
        let mut last = (None, None);
        let mut now = Instant::now();
        let mut sent = Vec::new();
        let mut report = |now: Instant, current: u32, kind: CheckType| {
            if report_due(&mut last, now, current >= 9, kind) {
                sent.push((kind, current));
            }
        };
        report(now, 0, CheckType::MissingKeys);
        now += Duration::from_millis(10);
        report(now, 1, CheckType::MissingKeys);
        now += Duration::from_millis(10);
        report(now, 2, CheckType::MissingKeys);
        now += Duration::from_millis(50);
        report(now, 3, CheckType::MissingKeys);
        report(now, 0, CheckType::Files);
        report(now, 1, CheckType::Files);
        report(now, 9, CheckType::Files);
        assert_eq!(sent, [(CheckType::MissingKeys, 0), (CheckType::MissingKeys, 3), (CheckType::Files, 0), (CheckType::Files, 9)]);
    }
}
