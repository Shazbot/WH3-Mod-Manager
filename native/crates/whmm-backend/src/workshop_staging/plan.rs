use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::manifest::{self, Fingerprint, Manifest, ManifestEntry, ManifestPolicy, OrderedEntries};
use super::progress::{self, StagingPhase, StagingProgress};
use crate::backend::CommandContext;

pub const DESTINATION_NAME: &str = "whmm_copied_mods";

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StageMod {
    pub name: String,
    pub path: String,
    pub is_enabled: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StageArgs {
    pub game_folder: String,
    #[allow(dead_code)]
    pub data_folder: String,
    pub mode: String,
    pub mods: Vec<StageMod>,
    #[serde(default)]
    pub real_data_pack_names: Vec<String>,
    #[serde(default)]
    pub compress_mods: bool,
    #[serde(default)]
    pub include_rigid_model_v2: bool,
    #[serde(default)]
    pub can_create_symbolic_links: Option<bool>,
    #[serde(default)]
    pub recreate_destination: bool,
    #[serde(default)]
    pub optimizer_handle: Option<String>,
    #[serde(default)]
    pub csv_path: Option<String>,
    #[serde(default)]
    pub skip_optimization: bool,
    #[serde(default)]
    pub skip_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerPlan {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
    #[serde(skip)]
    #[specta(skip)]
    pub(crate) plan_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub name: String,
    pub source_path: String,
    pub destination_path: String,
    #[specta(type = f64)]
    pub source_size: u64,
    #[serde(serialize_with = "manifest::serialize_js_number")]
    #[specta(type = f64)]
    pub source_mtime_ms: f64,
    pub source_fingerprint: Fingerprint,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimizer_plan: Option<OptimizerPlan>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagingPlan {
    pub destination_path: String,
    pub manifest_path: String,
    pub entries: Vec<PlanEntry>,
    pub staged_mod_names: Vec<String>,
    #[specta(type = f64)]
    pub required_bytes: u64,
    #[specta(type = f64)]
    pub available_bytes: u64,
    #[specta(type = f64)]
    pub reclaimable_bytes: u64,
    pub stale_output_paths: Vec<String>,
    pub recreate_destination: bool,
    pub mode: String,
    pub compress_mods: bool,
    pub include_rigid_model_v2: bool,
    pub compression_warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimizer_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressionResult {
    pub name: String,
    pub status: String,
    pub success: bool,
    #[specta(type = f64)]
    pub compressed_file_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub original_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub compressed_size: Option<u64>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerResult {
    pub name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<crate::workshop_optimizer::optimizer::OptimizerSummary>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StageResult {
    #[serde(flatten)]
    pub plan: StagingPlan,
    pub changed_entries: Vec<PlanEntry>,
    pub compression_results: Vec<CompressionResult>,
    pub optimizer_results: Vec<OptimizerResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StageError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub required_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(untagged)]
pub enum StageReply {
    Result(StageResult),
    Error(StageError),
}

pub fn fingerprint(metadata: &fs::Metadata) -> Fingerprint {
    let modified = metadata.modified().unwrap_or(std::time::UNIX_EPOCH);
    let mtime_ms = whmm_core::js::node_mtime_ms(modified).unwrap_or_else(|| {
        let duration = std::time::UNIX_EPOCH
            .duration_since(modified)
            .unwrap_or_default();
        -(duration.as_secs() as f64 * 1000.0 + f64::from(duration.subsec_nanos()) / 1_000_000.0)
    });
    Fingerprint {
        size: metadata.len(),
        mtime_ms,
    }
}

fn same_fingerprint(a: &Fingerprint, b: &Fingerprint) -> bool {
    a.size == b.size && (a.mtime_ms - b.mtime_ms).abs() < 1.0
}

fn resolved(path: &str) -> String {
    crate::file_identity::node_resolve(path)
}

fn comparable_path(path: &str) -> String {
    let value = resolved(path);
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

fn lower(value: &str) -> String {
    value.to_lowercase()
}

pub(super) fn read_manifest(path: &Path) -> manifest::ManifestRead {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return manifest::ManifestRead::default();
        }
        Err(error) => {
            return manifest::ManifestRead {
                manifest: None,
                present: true,
                warning: Some(format!(
                    "Unable to read Workshop staging manifest {}: {error}",
                    path.display()
                )),
            };
        }
    };
    match serde_json::from_str::<Manifest>(&contents) {
        Ok(value)
            if value.version == manifest::MANIFEST_VERSION
                && (value.policy.mode == "copy" || value.policy.mode == "symlink") =>
        {
            manifest::ManifestRead {
                manifest: Some(value),
                present: true,
                warning: None,
            }
        }
        Ok(_) => manifest::ManifestRead {
            manifest: None,
            present: true,
            warning: Some(format!(
                "Ignoring invalid Workshop staging manifest {}; staged packs will be refreshed.",
                path.display()
            )),
        },
        Err(error) => manifest::ManifestRead {
            manifest: None,
            present: true,
            warning: Some(format!(
                "Ignoring unreadable Workshop staging manifest {}: {error}",
                path.display()
            )),
        },
    }
}

fn is_managed_pack(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("pack"))
}

pub async fn build(
    ctx: &CommandContext,
    optimizer_ctx: Option<&CommandContext>,
    args: &StageArgs,
) -> Result<StagingPlan, StageError> {
    let destination = PathBuf::from(&args.game_folder).join(DESTINATION_NAME);
    let destination_path = destination.to_string_lossy().into_owned();
    let manifest_path = destination
        .join(manifest::MANIFEST_NAME)
        .to_string_lossy()
        .into_owned();
    let err = |code: &str, message: String| StageError {
        code: code.into(),
        message,
        required_bytes: None,
        available_bytes: None,
        destination_path: Some(destination_path.clone()),
    };
    if args.mode != "copy" && args.mode != "symlink" {
        return Err(err(
            "STAGING_FAILED",
            format!("Invalid Workshop staging mode: {}", args.mode),
        ));
    }
    if args.mode == "symlink" && cfg!(windows) && args.can_create_symbolic_links == Some(false) {
        return Err(err("SYMLINK_UNAVAILABLE", "Symbolic-link staging is unavailable. Run the manager as administrator or enable Windows Developer Mode.".into()));
    }
    if ctx.is_cancelled() {
        return Err(err("CANCELED", "Workshop mod staging was canceled.".into()));
    }
    if let Ok(metadata) = fs::symlink_metadata(&destination) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(err(
                "INVALID_DESTINATION",
                format!(
                    "Workshop staging destination is not a normal directory: {}",
                    destination.display()
                ),
            ));
        }
    } else if let Err(error) = fs::symlink_metadata(&destination) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(err(
                "INVALID_DESTINATION",
                format!(
                    "Unable to inspect workshop staging destination {}: {error}",
                    destination.display()
                ),
            ));
        }
    }
    let compression_enabled = args.mode == "copy" && args.compress_mods;
    let rigid = compression_enabled && args.include_rigid_model_v2;
    let optimizer_profile = (compression_enabled && args.optimizer_handle.is_some())
        .then(|| crate::workshop_optimizer::host_lines::WORKSHOP_OPTIMIZER_PROFILE_ID.to_owned());
    let manifest_read = if args.mode == "copy" {
        read_manifest(Path::new(&manifest_path))
    } else {
        manifest::ManifestRead::default()
    };
    let mut warnings = Vec::new();
    if let Some(warning) = manifest_read.warning {
        warnings.push(warning);
    }
    if args.compress_mods && args.mode != "copy" {
        warnings.push(
            "Workshop mod compression is only available with \"copy mod files\" staging.".into(),
        );
    }
    let mut data_names: HashSet<String> = args
        .real_data_pack_names
        .iter()
        .map(|name| lower(name))
        .collect();
    for data_root in [
        PathBuf::from(&args.data_folder),
        PathBuf::from(&args.data_folder).join("modding"),
    ] {
        if let Ok(entries) = fs::read_dir(data_root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_managed_pack(&name) {
                    data_names.insert(lower(&name));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let selected: Vec<&StageMod> = args
        .mods
        .iter()
        .filter(|m| {
            m.is_enabled && !data_names.contains(&lower(&m.name)) && seen.insert(lower(&m.name))
        })
        .collect();
    progress::emit(
        ctx,
        StagingProgress {
            phase: StagingPhase::Planning,
            current: 0,
            total: selected.len() as u64,
            message: Some(format!("Planning {} Workshop mod(s)", selected.len())),
            file_index: None,
            file_count: None,
            bytes_copied: None,
            total_bytes: None,
            mod_name: None,
            fraction: None,
            mods_done: None,
            mods_total: None,
            from_cache: None,
        },
    );
    let mut stale_output_paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&destination) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type().ok();
            if is_managed_pack(&name)
                && kind.is_some_and(|k| k.is_file() || k.is_symlink())
                && (args.recreate_destination
                    || !selected.iter().any(|m| lower(&m.name) == lower(&name)))
            {
                stale_output_paths.push(path.to_string_lossy().into_owned());
            }
        }
    }
    let reclaimable_bytes = stale_output_paths
        .iter()
        .map(|p| super::fs::reclaimable_size(Path::new(p)).unwrap_or(0))
        .sum();
    let selected_total = selected.len();
    let optimizer_enabled = compression_enabled
        && args.optimizer_handle.is_some()
        && !args.skip_optimization
        && !optimizer_ctx.is_some_and(CommandContext::is_cancelled);
    if optimizer_enabled {
        if ctx.is_cancelled() {
            return Err(err("CANCELED", "Workshop mod staging was canceled.".into()));
        }
        progress::emit(
            ctx,
            StagingProgress {
                phase: StagingPhase::Planning,
                current: 0,
                total: selected_total as u64,
                message: Some("Checking the mods for optimization".into()),
                file_index: None,
                file_count: None,
                bytes_copied: None,
                total_bytes: None,
                mod_name: None,
                fraction: None,
                mods_done: None,
                mods_total: None,
                from_cache: None,
            },
        );
        let mods = selected
            .iter()
            .filter_map(|m| {
                let metadata = fs::metadata(&m.path).ok()?;
                metadata
                    .is_file()
                    .then(|| crate::workshop_optimizer::optimizer::OptimizerMod {
                        name: m.name.clone(),
                        path_units: m.path.encode_utf16().collect(),
                        size: metadata.len() as f64,
                        mtime_ms: fingerprint(&metadata).mtime_ms,
                    })
            })
            .collect::<Vec<_>>();
        let result = crate::workshop_optimizer::optimizer::workshop_optimizer_prepare(
            ctx.clone(),
            crate::workshop_optimizer::optimizer::WorkshopOptimizerPrepareArgs {
                handle_id: args.optimizer_handle.clone().unwrap(),
                mods,
            },
        )
        .await
        .map_err(|error| {
            if error.code == crate::error::CANCELLED {
                err("CANCELED", "Workshop mod staging was canceled.".into())
            } else {
                err("STAGING_FAILED", error.message)
            }
        })?;
        warnings.extend(result.warnings);
        if ctx.is_cancelled() {
            return Err(err("CANCELED", "Workshop mod staging was canceled.".into()));
        }
    }
    let mut entries = Vec::new();
    for m in selected {
        if ctx.is_cancelled() {
            return Err(err("CANCELED", "Workshop mod staging was canceled.".into()));
        }
        if Path::new(&m.name).file_name().is_none_or(|name| {
            name != std::ffi::OsStr::new(&m.name) || m.name == "." || m.name == ".."
        }) {
            return Err(err(
                "STAGING_FAILED",
                format!("Invalid Workshop pack name: {}", m.name),
            ));
        }
        let source = PathBuf::from(&m.path);
        let source_metadata = fs::metadata(&source).map_err(|_| {
            err(
                "STAGING_FAILED",
                format!("Workshop mod is not a file: {}", m.path),
            )
        })?;
        if !source_metadata.is_file() {
            return Err(err(
                "STAGING_FAILED",
                format!("Workshop mod is not a file: {}", m.path),
            ));
        }
        let source_fp = fingerprint(&source_metadata);
        let optimizer_plan = if optimizer_enabled
            && args.mode == "copy"
            && !optimizer_ctx.is_some_and(CommandContext::is_cancelled)
        {
            progress::emit(
                ctx,
                StagingProgress {
                    phase: StagingPhase::Planning,
                    current: entries.len() as u64,
                    total: selected_total as u64,
                    message: Some(format!("Checking {} for optimization", m.name)),
                    file_index: None,
                    file_count: None,
                    bytes_copied: None,
                    total_bytes: None,
                    mod_name: Some(m.name.clone()),
                    fraction: None,
                    mods_done: None,
                    mods_total: None,
                    from_cache: None,
                },
            );
            let result = crate::workshop_optimizer::optimizer::workshop_optimizer_plan(
                ctx.clone(),
                crate::workshop_optimizer::optimizer::WorkshopOptimizerPlanArgs {
                    handle_id: args.optimizer_handle.clone().unwrap(),
                    mod_info: crate::workshop_optimizer::optimizer::OptimizerMod {
                        name: m.name.clone(),
                        path_units: m.path.encode_utf16().collect(),
                        size: source_metadata.len() as f64,
                        mtime_ms: source_fp.mtime_ms,
                    },
                },
            )
            .await
            .map_err(|error| {
                if error.code == crate::error::CANCELLED {
                    err("CANCELED", "Workshop mod staging was canceled.".into())
                } else {
                    err("STAGING_FAILED", error.message)
                }
            })?;
            warnings.extend(result.warnings);
            result.plan.map(|plan| OptimizerPlan {
                key: plan.key,
                cached: Some(plan.cached),
                plan_id: plan.plan_id,
            })
        } else {
            None
        };
        let dest = destination.join(&m.name);
        let dest_meta = if args.recreate_destination {
            None
        } else {
            fs::symlink_metadata(&dest).ok()
        };
        let mut action = "copy";
        if args.mode == "symlink" {
            if let Some(metadata) = &dest_meta {
                if metadata.file_type().is_symlink() {
                    if let Ok(target) = fs::read_link(&dest) {
                        let absolute = if target.is_absolute() {
                            target
                        } else {
                            dest.parent().unwrap_or(&destination).join(target)
                        };
                        if comparable_path(&absolute.to_string_lossy()) == comparable_path(&m.path)
                        {
                            action = "unchanged";
                        }
                    }
                }
            }
            if action != "unchanged" {
                action = "symlink";
            }
        } else if let Some(metadata) = &dest_meta {
            if metadata.is_file() && !metadata.file_type().is_symlink() {
                let dest_fp = fingerprint(metadata);
                let reusable = manifest_read
                    .manifest
                    .as_ref()
                    .and_then(|manifest| {
                        let p = &manifest.policy;
                        if p.id != manifest::POLICY_ID
                            || p.mode != args.mode
                            || p.compress_mods != compression_enabled
                            || p.include_rigid_model_v2 != rigid
                            || p.optimizer_profile != optimizer_profile
                        {
                            return None;
                        }
                        let entry = manifest::entry(manifest, &lower(&m.name))?;
                        Some(
                            entry.name.to_lowercase() == lower(&m.name)
                                && comparable_path(&entry.source_path) == comparable_path(&m.path)
                                && same_fingerprint(&entry.source_fingerprint, &source_fp)
                                && same_fingerprint(&entry.destination_fingerprint, &dest_fp)
                                && entry.optimizer_key.as_deref()
                                    == optimizer_plan.as_ref().map(|plan| plan.key.as_str())
                                && if compression_enabled {
                                    entry.compressed
                                        || entry.compression_status == "noEligibleFiles"
                                } else {
                                    !entry.compressed && entry.compression_status == "notRequested"
                                },
                        )
                    })
                    .unwrap_or(false);
                let legacy_reusable = !manifest_read.present
                    && !compression_enabled
                    && same_fingerprint(&source_fp, &dest_fp);
                if reusable || legacy_reusable {
                    action = "unchanged";
                }
            }
        }
        let destination_path = dest.to_string_lossy().into_owned();
        entries.push(PlanEntry {
            name: m.name.clone(),
            source_path: m.path.clone(),
            destination_path,
            source_size: source_metadata.len(),
            source_mtime_ms: source_fp.mtime_ms,
            source_fingerprint: source_fp,
            action: action.into(),
            optimizer_plan,
        });
    }
    let required_bytes = entries
        .iter()
        .filter(|e| e.action == "copy")
        .map(|e| e.source_size)
        .sum::<u64>();
    let free =
        crate::mod_file_actions::free_bytes(Path::new(&args.game_folder)).map_err(|error| {
            err(
                "STAGING_FAILED",
                format!("Unable to determine free space for Workshop staging: {error}"),
            )
        })?;
    let available_bytes = free.saturating_add(reclaimable_bytes);
    if required_bytes > available_bytes {
        return Err(StageError {
            code: "INSUFFICIENT_SPACE".into(),
            message: format!(
                "Not enough free space for Workshop mod staging: {required_bytes} bytes required, {available_bytes} bytes available."
            ),
            required_bytes: Some(required_bytes),
            available_bytes: Some(available_bytes),
            destination_path: Some(destination_path),
        });
    }
    Ok(StagingPlan {
        destination_path,
        manifest_path,
        staged_mod_names: entries.iter().map(|e| e.name.clone()).collect(),
        entries,
        required_bytes,
        available_bytes,
        reclaimable_bytes,
        stale_output_paths,
        recreate_destination: args.recreate_destination,
        mode: args.mode.clone(),
        compress_mods: compression_enabled,
        include_rigid_model_v2: rigid,
        compression_warnings: warnings,
        optimizer_profile,
    })
}

pub fn manifest_for(plan: &StagingPlan, entries: Vec<(String, ManifestEntry)>) -> Manifest {
    Manifest {
        version: manifest::MANIFEST_VERSION,
        policy: ManifestPolicy {
            id: manifest::POLICY_ID.into(),
            mode: plan.mode.clone(),
            compress_mods: plan.compress_mods,
            include_rigid_model_v2: plan.include_rigid_model_v2,
            optimizer_profile: plan.optimizer_profile.clone(),
        },
        entries: OrderedEntries(entries),
    }
}
