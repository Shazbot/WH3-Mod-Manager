use std::collections::HashMap;
use std::path::Path;

use super::fs;
use super::manifest::{self, ManifestEntry};
use super::plan::{CompressionResult, OptimizerResult, StageError, StageResult, StagingPlan};
use super::progress::{self, Model, StagingPhase, StagingProgress};
use crate::backend::CommandContext;

async fn write_manifest(
    ctx: &CommandContext,
    plan: &StagingPlan,
    completed: &HashMap<String, ()>,
    compression: &HashMap<String, CompressionResult>,
    optimizer_keys: &HashMap<String, String>,
) -> Vec<String> {
    if plan.mode != "copy" {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    let mut rows = Vec::new();
    let previous = super::plan::read_manifest(Path::new(&plan.manifest_path)).manifest;
    for entry in &plan.entries {
        if entry.action != "unchanged" && !completed.contains_key(&entry.name.to_lowercase()) {
            continue;
        }
        let destination = Path::new(&entry.destination_path);
        let metadata = match std::fs::symlink_metadata(destination) {
            Ok(meta) if meta.is_file() && !crate::mod_files::metadata_is_link(&meta) => meta,
            Ok(_) => {
                warnings.push(format!("Unable to record Workshop staging cache for {}: destination is not a regular file.", entry.name));
                continue;
            }
            Err(error) => {
                warnings.push(format!(
                    "Unable to record Workshop staging cache for {}: {error}",
                    entry.name
                ));
                continue;
            }
        };
        let destination_fingerprint = super::plan::fingerprint(&metadata);
        let result = compression.get(&entry.name.to_lowercase());
        let prior = previous
            .as_ref()
            .and_then(|manifest| manifest::entry(manifest, &entry.name.to_lowercase()));
        let status = if plan.compress_mods {
            match result.map(|r| r.status.as_str()) {
                Some("compressed") => "compressed",
                Some("noEligibleFiles") => "noEligibleFiles",
                Some("failed") => continue,
                _ if entry.action == "unchanged" => prior
                    .map(|e| e.compression_status.as_str())
                    .unwrap_or("notRequested"),
                _ => continue,
            }
        } else {
            if entry.action == "unchanged" {
                prior
                    .map(|e| e.compression_status.as_str())
                    .unwrap_or("notRequested")
            } else {
                "notRequested"
            }
        };
        let compressed = if result.is_none() && entry.action == "unchanged" {
            prior.is_some_and(|e| e.compressed)
        } else {
            status == "compressed"
        };
        let optimizer_key = optimizer_keys
            .get(&entry.name.to_lowercase())
            .cloned()
            .or_else(|| {
                prior
                    .filter(|_| result.is_none() && entry.action == "unchanged")
                    .and_then(|e| e.optimizer_key.clone())
            });
        rows.push((
            entry.name.to_lowercase(),
            ManifestEntry {
                name: entry.name.clone(),
                source_path: entry.source_path.clone(),
                source_fingerprint: entry.source_fingerprint.clone(),
                destination_fingerprint,
                compressed,
                compression_status: status.into(),
                optimizer_key,
            },
        ));
    }
    let manifest = super::plan::manifest_for(plan, rows);
    let text = match manifest::serialize(&manifest) {
        Ok(text) => text,
        Err(error) => {
            warnings.push(format!(
                "Unable to persist Workshop staging manifest {}: {error}",
                plan.manifest_path
            ));
            return warnings;
        }
    };
    if let Some(parent) = Path::new(&plan.destination_path).parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            warnings.push(format!(
                "Unable to persist Workshop staging manifest {}: {error}",
                plan.manifest_path
            ));
            return warnings;
        }
    }
    let args = fs::WriteTextArgs {
        path_units: fs::path_to_units(Path::new(&plan.manifest_path)),
        contents: text,
    };
    if let Err(error) = fs::workshop_staging_write_text(ctx.clone(), args).await {
        warnings.push(format!(
            "Unable to persist Workshop staging manifest {}: {}",
            plan.manifest_path, error.message
        ));
    }
    warnings
}

fn simple_error(code: &str, message: impl Into<String>, destination: &str) -> StageError {
    StageError {
        code: code.into(),
        message: message.into(),
        required_bytes: None,
        available_bytes: None,
        destination_path: Some(destination.into()),
    }
}

fn canceled(ctx: &CommandContext, completed: usize, total: usize, destination: &str) -> StageError {
    progress::emit(
        ctx,
        StagingProgress {
            phase: StagingPhase::Canceled,
            current: completed as u64,
            total: total as u64,
            file_index: None,
            file_count: None,
            bytes_copied: None,
            total_bytes: None,
            mod_name: None,
            message: Some("Workshop mod staging canceled".into()),
            fraction: None,
            mods_done: None,
            mods_total: None,
            from_cache: None,
        },
    );
    simple_error(
        "CANCELED",
        "Workshop mod staging was canceled.",
        destination,
    )
}

async fn copy_entry(
    ctx: &CommandContext,
    model: &std::sync::Arc<std::sync::Mutex<Model>>,
    entry: &super::plan::PlanEntry,
    index: usize,
    total: usize,
    completed: usize,
    destination: &str,
) -> Result<(), StageError> {
    let copy_args = fs::CopyArgs {
        source_path_units: fs::path_to_units(Path::new(&entry.source_path)),
        destination_path_units: fs::path_to_units(Path::new(&entry.destination_path)),
        source_size: entry.source_size as f64,
        source_mtime_ms: entry.source_mtime_ms,
    };
    let context = ctx.clone();
    let name = entry.name.clone();
    let active_model = model.clone();
    ctx.backend()
        .spawn_cpu(move || {
            fs::copy_atomic_with_progress(&context, copy_args, |bytes, total_bytes| {
                let mut progress = StagingProgress::new(StagingPhase::Copying, index, total);
                progress.mod_name = Some(name.clone());
                progress.bytes_copied = Some(bytes);
                progress.total_bytes = Some(total_bytes);
                if let Ok(mut model) = active_model.lock() {
                    progress.fraction = Some(if total_bytes == 0 {
                        1.0
                    } else {
                        model.update(&name, "copying", bytes as f64 / total_bytes as f64)
                    });
                    let (done, work) = model.counts();
                    progress.mods_done = Some(done);
                    progress.mods_total = Some(work);
                    super::progress::emit(&context, progress);
                }
            })
        })
        .await
        .map_err(|error| {
            if error.code == crate::error::CANCELLED {
                canceled(ctx, completed, total, destination)
            } else {
                simple_error("STAGING_FAILED", error.message, destination)
            }
        })?
        .map_err(|error| {
            if error.code == crate::error::CANCELLED {
                canceled(ctx, completed, total, destination)
            } else {
                simple_error("STAGING_FAILED", error.message, destination)
            }
        })
        .map(|_| ())
}

pub async fn execute(
    ctx: &CommandContext,
    optimizer_ctx: Option<&CommandContext>,
    plan: &StagingPlan,
    args: &super::plan::StageArgs,
) -> Result<StageResult, StageError> {
    let total = plan.entries.len();
    let mut compression_results = Vec::new();
    let mut compression_by_name = HashMap::new();
    let mut optimizer_keys = plan
        .entries
        .iter()
        .filter(|entry| entry.action == "unchanged")
        .filter_map(|entry| {
            entry
                .optimizer_plan
                .as_ref()
                .map(|optimizer| (entry.name.to_lowercase(), optimizer.key.clone()))
        })
        .collect::<HashMap<_, _>>();
    let mut completed = HashMap::new();
    let mut optimizer_results: Vec<OptimizerResult> = Vec::new();
    let mut warnings = plan.compression_warnings.clone();
    let model = std::sync::Arc::new(std::sync::Mutex::new(Model::new(
        &plan.entries,
        plan.compress_mods,
    )));

    if !plan.stale_output_paths.is_empty() {
        if let Err(error) = std::fs::create_dir_all(&plan.destination_path) {
            return Err(simple_error(
                "STAGING_FAILED",
                format!("Failed to create Workshop staging directory: {error}"),
                &plan.destination_path,
            ));
        }
        for (index, path) in plan.stale_output_paths.iter().enumerate() {
            if ctx.is_cancelled() {
                return Err(canceled(
                    ctx,
                    completed.len(),
                    total,
                    &plan.destination_path,
                ));
            }
            let name = Path::new(path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            progress::emit(
                ctx,
                StagingProgress {
                    phase: StagingPhase::Pruning,
                    current: index as u64,
                    total: plan.stale_output_paths.len() as u64,
                    file_index: None,
                    file_count: None,
                    bytes_copied: None,
                    total_bytes: None,
                    mod_name: Some(name.clone()),
                    message: Some(format!("Removing stale Workshop output {name}")),
                    fraction: None,
                    mods_done: None,
                    mods_total: None,
                    from_cache: None,
                },
            );
            crate::mod_files::remove_entry(Path::new(path)).map_err(|error| {
                simple_error("STAGING_FAILED", error.to_string(), &plan.destination_path)
            })?;
            progress::emit(
                ctx,
                StagingProgress {
                    phase: StagingPhase::Pruning,
                    current: (index + 1) as u64,
                    total: plan.stale_output_paths.len() as u64,
                    file_index: None,
                    file_count: None,
                    bytes_copied: None,
                    total_bytes: None,
                    mod_name: Some(name),
                    message: None,
                    fraction: None,
                    mods_done: None,
                    mods_total: None,
                    from_cache: None,
                },
            );
        }
    }
    if total > 0 {
        std::fs::create_dir_all(&plan.destination_path).map_err(|error| {
            simple_error(
                "STAGING_FAILED",
                format!("Failed to create Workshop staging directory: {error}"),
                &plan.destination_path,
            )
        })?;
    }
    for (index, entry) in plan.entries.iter().enumerate() {
        if ctx.is_cancelled() {
            return Err(canceled(
                ctx,
                completed.len(),
                total,
                &plan.destination_path,
            ));
        }
        let mut start = StagingProgress::new(StagingPhase::Copying, completed.len(), total);
        start.mod_name = Some(entry.name.clone());
        start.message = Some(if entry.action == "unchanged" {
            format!("Using cached {}", entry.name)
        } else {
            format!("Copying {}", entry.name)
        });
        if let Ok(mut model) = model.lock() {
            start.fraction = Some(model.overall());
            let (done, work) = model.counts();
            start.mods_done = Some(done);
            start.mods_total = Some(work);
        }
        progress::emit(ctx, start);

        if entry.action == "copy" {
            let mut optimized = false;
            if let (Some(handle_id), Some(optimizer_plan)) =
                (&args.optimizer_handle, &entry.optimizer_plan)
            {
                let optimizer_operation_ctx = optimizer_ctx.unwrap_or(ctx);
                if optimizer_operation_ctx.is_cancelled() {
                    if let Ok(mut model) = model.lock() {
                        model.change_kind(
                            &entry.name,
                            if plan.compress_mods {
                                "copyCompress"
                            } else {
                                "copy"
                            },
                        );
                    }
                } else {
                    let progress_context = ctx.clone();
                    let progress_model = model.clone();
                    let progress_name = entry.name.clone();
                    let progress_current = completed.len();
                    let _optimizer_progress = ctx.request_id().map(|request_id| {
                        ctx.backend().shared.workshop_staging_progress.subscribe(
                            request_id.to_string(),
                            std::sync::Arc::new(move |event| {
                                if let Ok(mut model) = progress_model.lock() {
                                    let within = event.fraction.unwrap_or(0.0);
                                    let fraction =
                                        model.update(&progress_name, "optimizing", within);
                                    let (done, work) = model.counts();
                                    progress::emit(
                                        &progress_context,
                                        StagingProgress {
                                            phase: StagingPhase::Optimizing,
                                            current: progress_current as u64,
                                            total: total as u64,
                                            file_index: None,
                                            file_count: None,
                                            bytes_copied: None,
                                            total_bytes: None,
                                            mod_name: Some(progress_name.clone()),
                                            message: Some(if event.from_cache.unwrap_or(false) {
                                                format!("Using optimized {}", progress_name)
                                            } else {
                                                event.stage.clone()
                                            }),
                                            fraction: Some(fraction),
                                            mods_done: Some(done),
                                            mods_total: Some(work),
                                            from_cache: event.from_cache,
                                        },
                                    );
                                }
                            }),
                        )
                    });
                    let mod_info = crate::workshop_optimizer::optimizer::OptimizerMod {
                        name: entry.name.clone(),
                        path_units: entry.source_path.encode_utf16().collect(),
                        size: entry.source_size as f64,
                        mtime_ms: entry.source_mtime_ms,
                    };
                    let restored =
                        crate::workshop_optimizer::optimizer::workshop_optimizer_restore(
                            ctx.clone(),
                            crate::workshop_optimizer::optimizer::WorkshopOptimizerPlanIdArgs {
                                handle_id: handle_id.clone(),
                                mod_info: mod_info.clone(),
                                plan_id: optimizer_plan.plan_id.clone(),
                            },
                        )
                        .await
                        .map_err(|error| {
                            if error.code == crate::error::CANCELLED && ctx.is_cancelled() {
                                canceled(ctx, completed.len(), total, &plan.destination_path)
                            } else {
                                simple_error(
                                    "STAGING_FAILED",
                                    error.message,
                                    &plan.destination_path,
                                )
                            }
                        })?;
                    let produced = if let Some(result) = restored.result {
                        let fraction = model
                            .lock()
                            .map(|mut model| model.update(&entry.name, "optimizing", 1.0))
                            .unwrap_or(0.0);
                        let (done, work) =
                            model.lock().map(|model| model.counts()).unwrap_or_default();
                        progress::emit(
                            ctx,
                            StagingProgress {
                                phase: StagingPhase::Optimizing,
                                current: completed.len() as u64,
                                total: total as u64,
                                file_index: None,
                                file_count: None,
                                bytes_copied: None,
                                total_bytes: None,
                                mod_name: Some(entry.name.clone()),
                                message: Some(format!("Using optimized {}", entry.name)),
                                fraction: Some(fraction),
                                mods_done: Some(done),
                                mods_total: Some(work),
                                from_cache: Some(true),
                            },
                        );
                        Ok(Some(crate::workshop_optimizer::optimizer::WorkshopOptimizerProduceEnvelope {
                        result,
                        record: restored.record,
                        log_lines: restored.log_lines,
                        warnings: restored.warnings,
                    }))
                    } else {
                        if optimizer_operation_ctx.is_cancelled() {
                            if let Ok(mut model) = model.lock() {
                                model.change_kind(
                                    &entry.name,
                                    if plan.compress_mods {
                                        "copyCompress"
                                    } else {
                                        "copy"
                                    },
                                );
                            }
                            Ok(None)
                        } else {
                            crate::workshop_optimizer::optimizer::workshop_optimizer_produce(
                            optimizer_operation_ctx.clone(),
                            crate::workshop_optimizer::optimizer::WorkshopOptimizerProduceArgs {
                                handle_id: handle_id.clone(),
                                mod_info,
                                plan_id: optimizer_plan.plan_id.clone(),
                                after_join: false,
                                background: false,
                            },
                        )
                        .await
                        .map(Some)
                        }
                    };
                    let envelope = match produced {
                        Ok(envelope) => envelope,
                        Err(error)
                            if error.code == crate::error::CANCELLED && !ctx.is_cancelled() =>
                        {
                            optimizer_results.push(OptimizerResult {
                                name: entry.name.clone(),
                                status: "skipped".into(),
                                message: None,
                                report_path: None,
                                placement: None,
                                placement_reason: None,
                                summary: None,
                            });
                            None
                        }
                        Err(error) if error.code == crate::error::CANCELLED => {
                            return Err(canceled(
                                ctx,
                                completed.len(),
                                total,
                                &plan.destination_path,
                            ));
                        }
                        Err(error) => {
                            return Err(simple_error(
                                "STAGING_FAILED",
                                error.message,
                                &plan.destination_path,
                            ));
                        }
                    };
                    if let Some(envelope) = envelope {
                        warnings.extend(envelope.warnings);
                        for line in envelope.log_lines {
                            log::info!("Workshop optimizer: {line}");
                        }
                        match envelope.result {
                    crate::workshop_optimizer::optimizer::WorkshopOptimizerProduceResult::Ready {
                        pack_path_units,
                        from_cache,
                        report_path_units,
                        warnings: optimizer_warnings,
                        summary,
                    } => {
                        warnings.extend(
                            optimizer_warnings
                                .into_iter()
                                .map(|warning| format!("{}: {}", entry.name, warning)),
                        );
                        let optimized_path = String::from_utf16_lossy(&pack_path_units);
                        let metadata = std::fs::metadata(&optimized_path).map_err(|error| {
                            simple_error("STAGING_FAILED", error.to_string(), &plan.destination_path)
                        })?;
                        let linking_fraction = model.lock().map(|mut model| model.update(&entry.name, "copying", 1.0)).unwrap_or(0.0);
                        progress::emit(ctx, StagingProgress {
                            phase: StagingPhase::Copying, current: completed.len() as u64, total: total as u64,
                            file_index: None, file_count: None, bytes_copied: None, total_bytes: None,
                            mod_name: Some(entry.name.clone()), message: Some(format!("Linking optimized {}", entry.name)),
                            fraction: Some(linking_fraction), mods_done: None, mods_total: None, from_cache: Some(from_cache),
                        });
                        let event_model = model.clone();
                        let event_context = ctx.clone();
                        let event_name = entry.name.clone();
                        let event_current = completed.len();
                        let event_total = total;
                        let placement = fs::workshop_staging_place_cached_with_progress(
                            ctx.clone(),
                            fs::PairArgs {
                                source_path_units: optimized_path.encode_utf16().collect(),
                                destination_path_units: entry.destination_path.encode_utf16().collect(),
                                source_size: metadata.len() as f64,
                                source_mtime_ms: super::plan::fingerprint(&metadata).mtime_ms,
                            },
                            move |copied, total_bytes| {
                                if let Ok(mut model) = event_model.lock() {
                                    let fraction = model.update(&event_name, "copying", if total_bytes == 0 { 1.0 } else { copied as f64 / total_bytes as f64 });
                                    let (done, work) = model.counts();
                                    progress::emit(&event_context, StagingProgress {
                                        phase: StagingPhase::Copying, current: event_current as u64, total: event_total as u64,
                                        file_index: None, file_count: None, bytes_copied: Some(copied), total_bytes: Some(total_bytes),
                                        mod_name: Some(event_name.clone()), message: None, fraction: Some(fraction),
                                        mods_done: Some(done), mods_total: Some(work), from_cache: None,
                                    });
                                }
                            },
                        )
                        .await
                        .map_err(|error| {
                            if error.code == crate::error::CANCELLED {
                                canceled(ctx, completed.len(), total, &plan.destination_path)
                            } else {
                                simple_error("STAGING_FAILED", error.message, &plan.destination_path)
                            }
                        })?;
                        optimizer_results.push(OptimizerResult {
                            name: entry.name.clone(),
                            status: if from_cache { "restored" } else { "optimized" }.into(),
                            message: None,
                            report_path: report_path_units
                                .map(|units| String::from_utf16_lossy(&units)),
                            placement: Some(placement.method),
                            placement_reason: placement.reason,
                            summary,
                        });
                        optimizer_keys.insert(entry.name.to_lowercase(), optimizer_plan.key.clone());
                        let synthetic = CompressionResult {
                            name: entry.name.clone(),
                            status: "compressed".into(),
                            success: true,
                            compressed_file_count: 0,
                            original_size: None,
                            compressed_size: None,
                            warnings: Vec::new(),
                        };
                        compression_results.push(synthetic.clone());
                        compression_by_name.insert(entry.name.to_lowercase(), synthetic);
                        optimized = true;
                    }
                    crate::workshop_optimizer::optimizer::WorkshopOptimizerProduceResult::Failed {
                        message,
                        warnings: optimizer_warnings,
                    } => {
                        optimizer_results.push(OptimizerResult {
                            name: entry.name.clone(),
                            status: "failed".into(),
                            message: Some(message),
                            report_path: None,
                            placement: None,
                            placement_reason: None,
                            summary: None,
                        });
                        warnings.extend(optimizer_warnings.into_iter().map(|warning| format!("{}: {}", entry.name, warning)));
                    }
                    crate::workshop_optimizer::optimizer::WorkshopOptimizerProduceResult::Skipped => {
                        optimizer_results.push(OptimizerResult {
                            name: entry.name.clone(),
                            status: "skipped".into(),
                            message: None,
                            report_path: None,
                            placement: None,
                            placement_reason: None,
                            summary: None,
                        });
                    }
                    }
                    }
                }
            }
            if !optimized {
                if entry.optimizer_plan.is_some() {
                    if let Ok(mut model) = model.lock() {
                        model.change_kind(
                            &entry.name,
                            if plan.compress_mods {
                                "copyCompress"
                            } else {
                                "copy"
                            },
                        );
                    }
                }
                copy_entry(
                    ctx,
                    &model,
                    entry,
                    index,
                    total,
                    completed.len(),
                    &plan.destination_path,
                )
                .await?;
            }
            if plan.compress_mods && !optimized {
                let compress_args = crate::pack_compression::policy::CompressArgs {
                    pack_path: entry.destination_path.clone(),
                    include_rigid_model_v2: plan.include_rigid_model_v2,
                    allow_no_eligible: true,
                    backup: None,
                    output_path: None,
                    csv_path: args.csv_path.clone().unwrap_or_default(),
                };
                let mut compressing = StagingProgress::new(StagingPhase::Compressing, completed.len(), total);
                compressing.mod_name = Some(entry.name.clone());
                compressing.message = Some(format!("Compressing {}", entry.name));
                compressing.fraction = Some(
                    model
                        .lock()
                        .map(|mut model| model.update(&entry.name, "compressing", 0.0))
                        .unwrap_or(0.0),
                );
                progress::emit(ctx, compressing);
                let progress_model = model.clone();
                let current = completed.len();
                let progress_ctx = ctx.clone();
                let progress_name = entry.name.clone();
                let progress = std::sync::Arc::new(
                    move |analysis: crate::pack_compression::policy::AnalysisProgress| {
                        if let Ok(mut model) = progress_model.lock() {
                            model.update(&progress_name, "copying", 1.0);
                            let fraction = if analysis.file_count.unwrap_or(0) > 0 {
                                model.update(
                                    &progress_name,
                                    "compressing",
                                    analysis.file_index.unwrap_or(0) as f64
                                        / analysis.file_count.unwrap_or(1) as f64,
                                )
                            } else {
                                model.overall()
                            };
                            let (done, work) = model.counts();
                            progress::emit(
                                &progress_ctx,
                                StagingProgress {
                                    phase: StagingPhase::Compressing,
                                    current: current as u64,
                                    total: total as u64,
                                    file_index: analysis.file_index,
                                    file_count: analysis.file_count,
                                    bytes_copied: None,
                                    total_bytes: None,
                                    mod_name: Some(progress_name.clone()),
                                    message: analysis
                                        .message
                                        .clone()
                                        .or(analysis.file_name.clone()),
                                    fraction: Some(fraction),
                                    mods_done: Some(done),
                                    mods_total: Some(work),
                                    from_cache: None,
                                },
                            );
                        }
                    },
                );
                let compressed =
                    crate::pack_compression::compress_for_staging_with_progress_internal(
                        ctx,
                        compress_args,
                        Some(progress),
                    )
                    .await
                    .map_err(|error| {
                        if error.code == crate::error::CANCELLED {
                            canceled(ctx, completed.len(), total, &plan.destination_path)
                        } else {
                            simple_error("STAGING_FAILED", error.message, &plan.destination_path)
                        }
                    })?;
                let success = compressed.success;
                if !success && ctx.is_cancelled() {
                    return Err(canceled(
                        ctx,
                        completed.len(),
                        total,
                        &plan.destination_path,
                    ));
                }
                let count = compressed.compressed_file_count.unwrap_or(0);
                let status = if success && count == 0 {
                    "noEligibleFiles"
                } else if success {
                    "compressed"
                } else {
                    "failed"
                };
                let result = CompressionResult {
                    name: entry.name.clone(),
                    status: status.into(),
                    success,
                    compressed_file_count: count,
                    original_size: compressed.original_size,
                    compressed_size: compressed.compressed_size,
                    warnings: compressed.error.into_iter().collect(),
                };
                warnings.extend(
                    result
                        .warnings
                        .iter()
                        .map(|warning| format!("{}: {}", entry.name, warning)),
                );
                compression_by_name.insert(entry.name.to_lowercase(), result.clone());
                compression_results.push(result);
                if !success {
                    let regular = std::fs::symlink_metadata(&entry.destination_path)
                        .ok()
                        .is_some_and(|meta| {
                            meta.is_file() && !crate::mod_files::metadata_is_link(&meta)
                        });
                    if !regular {
                        let context = ctx.clone();
                        let copy_args = fs::CopyArgs {
                            source_path_units: fs::path_to_units(Path::new(&entry.source_path)),
                            destination_path_units: fs::path_to_units(Path::new(
                                &entry.destination_path,
                            )),
                            source_size: entry.source_size as f64,
                            source_mtime_ms: entry.source_mtime_ms,
                        };
                        ctx.backend()
                            .spawn_cpu(move || {
                                fs::copy_atomic_with_progress(&context, copy_args, |_, _| {})
                            })
                            .await
                            .map_err(|error| {
                                simple_error(
                                    "STAGING_FAILED",
                                    error.message,
                                    &plan.destination_path,
                                )
                            })?
                            .map_err(|error| {
                                if error.code == crate::error::CANCELLED {
                                    canceled(ctx, completed.len(), total, &plan.destination_path)
                                } else {
                                    simple_error(
                                        "STAGING_FAILED",
                                        error.message,
                                        &plan.destination_path,
                                    )
                                }
                            })?;
                    }
                }
                let _ = result;
            }
        } else if entry.action == "symlink" {
            let symlink_args = fs::SymlinkArgs {
                source_path_units: fs::path_to_units(Path::new(&entry.source_path)),
                destination_path_units: fs::path_to_units(Path::new(&entry.destination_path)),
            };
            fs::workshop_staging_create_symlink(ctx.clone(), symlink_args)
                .await
                .map_err(|error| {
                    if error.code == crate::error::CANCELLED {
                        canceled(ctx, completed.len(), total, &plan.destination_path)
                    } else {
                        simple_error("SYMLINK_UNAVAILABLE", error.message, &plan.destination_path)
                    }
                })?;
        }

        if let Ok(mut model) = model.lock() {
            model.complete(&entry.name);
        }
        completed.insert(entry.name.to_lowercase(), ());
        let mut checkpoint = StagingProgress::new(StagingPhase::Checkpointing, completed.len(), total);
        checkpoint.message = Some("Saving Workshop staging checkpoint".into());
        let (fraction, done, work) = model
            .lock()
            .map(|mut model| {
                let (done, work) = model.counts();
                (model.overall(), done, work)
            })
            .unwrap_or((0.0, 0, 0));
        checkpoint.fraction = Some(fraction);
        checkpoint.mods_done = Some(done);
        checkpoint.mods_total = Some(work);
        progress::emit(ctx, checkpoint);
        warnings.extend(
            write_manifest(ctx, plan, &completed, &compression_by_name, &optimizer_keys).await,
        );
        let mut final_copy = StagingProgress::new(StagingPhase::Copying, completed.len(), total);
        final_copy.mod_name = Some(entry.name.clone());
        let (fraction, done, work) = model
            .lock()
            .map(|mut model| {
                let (done, work) = model.counts();
                (model.overall(), done, work)
            })
            .unwrap_or((0.0, 0, 0));
        final_copy.fraction = Some(fraction);
        final_copy.mods_done = Some(done);
        final_copy.mods_total = Some(work);
        progress::emit(ctx, final_copy);
        if ctx.is_cancelled() {
            return Err(canceled(
                ctx,
                completed.len(),
                total,
                &plan.destination_path,
            ));
        }
    }
    if total > 0 {
        warnings.extend(
            write_manifest(ctx, plan, &completed, &compression_by_name, &optimizer_keys).await,
        );
        let mut complete = StagingProgress::new(StagingPhase::Completed, completed.len(), total);
        complete.message = Some("Workshop mod staging complete".into());
        progress::emit(ctx, complete);
    }
    let changed_entries = plan
        .entries
        .iter()
        .filter(|entry| entry.action != "unchanged")
        .cloned()
        .collect();
    let mut result_plan = plan.clone();
    let mut seen_warnings = std::collections::HashSet::new();
    warnings.retain(|warning| seen_warnings.insert(warning.clone()));
    result_plan.compression_warnings = warnings;
    Ok(StageResult {
        plan: result_plan,
        changed_entries,
        compression_results,
        optimizer_results: std::mem::take(&mut optimizer_results),
    })
}
