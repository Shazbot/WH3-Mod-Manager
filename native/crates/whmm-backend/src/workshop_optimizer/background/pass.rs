//! Background pass orchestration over the shared Rust optimizer session.
use super::scheduler::{BackgroundStatus, Scheduler};
use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::workshop_optimizer::optimizer as opt;

struct CancellationLink(tokio::task::JoinHandle<()>);
impl Drop for CancellationLink {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn status(
    ctx: &CommandContext,
    s: &Scheduler,
    state: &str,
    total: u32,
    done: u32,
    up_to_date: Option<bool>,
    current: Option<String>,
) {
    let is_job_start = state == "running" && current.is_some();
    let event = BackgroundStatus {
        state: state.into(),
        total,
        done,
        up_to_date: up_to_date.or_else(|| s.status().up_to_date),
        current_mod: current,
        stage: None,
        fraction: if is_job_start { Some(0.0) } else { None },
    };
    s.publish(event.clone());
    ctx.emit(&event);
}

pub async fn run(ctx: &CommandContext, foreground: bool) -> Result<bool, CommandError> {
    let scheduler = &ctx.backend().shared.workshop_optimizer_background;
    let Some((mut open, input, mut data_names)) = scheduler.pass_inputs() else {
        return Ok(false);
    };
    let data_folder = opt::path_from_units(&open.data_folder_units)?;
    for name in &mut data_names {
        *name = name.to_lowercase();
    }
    for folder in [&data_folder, &data_folder.join("modding")] {
        if let Ok(entries) = std::fs::read_dir(folder) {
            for entry in entries.flatten() {
                let is_file_or_link = entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_file() || kind.is_symlink());
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if is_file_or_link && name.ends_with(".pack") {
                    data_names.push(name);
                }
            }
        }
    }
    let selection_input = input.clone();
    // Include enabled entries that are already provided by Data.
    data_names.extend(
        input
            .iter()
            .filter(|mod_info| mod_info.is_in_data || mod_info.source_kind == "data")
            .map(|mod_info| mod_info.name.to_lowercase()),
    );
    let selected = super::selection::select(super::selection::SelectionArgs {
        mods: selection_input,
        data_pack_names: data_names.clone(),
    })?;
    let selected_paths: std::collections::HashSet<&str> = selected
        .mods
        .iter()
        .map(|item| item.path.as_str())
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mods: Vec<opt::OptimizerLoadOrderItem> = input
        .iter()
        .filter(|item| {
            item.source_kind == "workshop" || selected_paths.contains(item.path.as_str())
        })
        .filter(|item| {
            let name = item.name.to_lowercase();
            !data_names.contains(&name) && seen.insert(name)
        })
        .map(|m| opt::OptimizerLoadOrderItem {
            name: m.name.clone(),
            path_units: m.path.encode_utf16().collect(),
            workshop_id: m.workshop_id.clone(),
            req_mod_id_to_name: m.req_mod_id_to_name.clone(),
            dependency_packs: m.dependency_packs.clone(),
        })
        .collect();
    open.handle_id = whmm_native_patches::helper::host::random_uuid();
    open.load_order = input
        .iter()
        .map(|m| opt::OptimizerLoadOrderItem {
            name: m.name.clone(),
            path_units: m.path.encode_utf16().collect(),
            workshop_id: m.workshop_id.clone(),
            req_mod_id_to_name: m.req_mod_id_to_name.clone(),
            dependency_packs: m.dependency_packs.clone(),
        })
        .collect();
    open.low_priority = !foreground;
    open.parent_pid = Some(std::process::id());
    let cache_args = opt::WorkshopOptimizerCacheArgs {
        game_folder_units: open.game_folder_units.clone(),
        cache_root_units: open.cache_root_units.clone(),
    };
    let candidates = stat_candidates(ctx, &mods)?;
    let live = scheduler.session_input.request(ctx).await?;
    open.wvfc_generation = live.wvfc_generation;
    open.game = live.game;
    open.user_data_units = live.user_data_units;
    let handle = open.handle_id.clone();
    opt::workshop_optimizer_open(ctx.clone(), open).await?;
    let result = run_open_session(
        ctx,
        scheduler,
        &handle,
        &candidates,
        &input,
        &data_names,
        &selected.staged_directories,
    )
    .await;
    // Close unconditionally, including cancellation and planning errors. This also unpins entries.
    let launch_active = scheduler.launch_active();
    if !launch_active {
        if let Err(error) =
            opt::workshop_optimizer_cache_unpin_all(ctx.clone(), cache_args.clone()).await
        {
            ctx.emit(&super::log_format::OptimizerLog::warning(
                "Could not unpin workshop optimizer cache entries:",
                error.message,
            ));
        }
        if let Err(error) = opt::workshop_optimizer_cache_evict(ctx.clone(), cache_args).await {
            ctx.emit(&super::log_format::OptimizerLog::warning(
                "Could not evict workshop optimizer cache entries:",
                error.message,
            ));
        }
        let close = opt::workshop_optimizer_close(
            ctx.clone(),
            opt::WorkshopOptimizerHandleArgs { handle_id: handle },
        )
        .await;
        if let Err(error) = close {
            ctx.emit(&super::log_format::OptimizerLog::warning(
                "Could not close workshop optimizer session:",
                error.message,
            ));
        }
    }
    result
}

fn stat_candidates(
    ctx: &CommandContext,
    mods: &[opt::OptimizerLoadOrderItem],
) -> Result<Vec<opt::OptimizerMod>, CommandError> {
    let mut candidates = Vec::new();
    for m in mods {
        if ctx.is_cancelled() {
            return Err(CommandError::cancelled());
        }
        let path = opt::path_from_units(&m.path_units)?;
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(whmm_core::js::node_mtime_ms)
            .unwrap_or_default();
        candidates.push(opt::OptimizerMod {
            name: m.name.clone(),
            path_units: m.path_units.clone(),
            size: meta.len() as f64,
            mtime_ms: mtime,
        });
    }
    Ok(candidates)
}

async fn run_open_session(
    ctx: &CommandContext,
    scheduler: &std::sync::Arc<Scheduler>,
    handle: &str,
    candidates: &[opt::OptimizerMod],
    report_mods: &[super::selection::SelectionMod],
    data_names: &[String],
    staged_directories: &[String],
) -> Result<bool, CommandError> {
    let prepared = opt::workshop_optimizer_prepare(
        ctx.clone(),
        opt::WorkshopOptimizerPrepareArgs {
            handle_id: handle.into(),
            mods: candidates.to_vec(),
        },
    )
    .await?;
    for line in prepared.log_lines {
        ctx.emit(&super::log_format::OptimizerLog::info(format!(
            "Optimizer (background): {line}"
        )));
    }
    let mut records = prepared.records;
    let mut jobs = Vec::new();
    let mut cached_plans = Vec::new();
    let mut considered = 0u32;
    for m in candidates {
        if ctx.is_cancelled() {
            return Err(CommandError::cancelled());
        }
        let planned = opt::workshop_optimizer_plan(
            ctx.clone(),
            opt::WorkshopOptimizerPlanArgs {
                handle_id: handle.into(),
                mod_info: m.clone(),
            },
        )
        .await?;
        for line in planned.log_lines {
            ctx.emit(&super::log_format::OptimizerLog::info(format!(
                "Optimizer (background): {line}"
            )));
        }
        if let Some(plan) = planned.plan {
            considered += 1;
            records.push(planned.record);
            if plan.cached {
                cached_plans.push((m.clone(), plan.plan_id));
            } else {
                jobs.push((m.clone(), plan.plan_id));
            }
        } else {
            records.push(planned.record);
        }
    }
    let total = jobs.len() as u32;
    let mut done = 0;
    let mut outcomes = Vec::new();
    let mut all_ready = true;
    let mut finished = true;
    let up_to_date_before = scheduler.status().up_to_date.unwrap_or(false);
    if total > 0 {
        let names = jobs
            .iter()
            .map(|(item, _)| item.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        ctx.emit(&super::log_format::OptimizerLog::info(format!(
            "Optimizer (background): {total} of {considered} mod(s) to optimize: {names}"
        )));
    }
    for (mod_info, plan_id) in jobs {
        if scheduler.launch_active() {
            break;
        }
        if ctx.is_cancelled() {
            break;
        }
        status(
            ctx,
            scheduler,
            "running",
            total,
            done,
            None,
            Some(mod_info.name.clone()),
        );
        let job_request_id = whmm_native_patches::helper::host::random_uuid();
        let (job_ctx, _job_guard) = ctx.backend().begin(Some(&job_request_id))?;
        let pass_ctx = ctx.clone();
        let linked_job_ctx = job_ctx.clone();
        let _cancel_link = CancellationLink(tokio::spawn(async move {
            tokio::select! {_ = pass_ctx.cancelled()=>linked_job_ctx.cancel(),_ = linked_job_ctx.cancelled()=>{}}
        }));
        let _progress_guard = job_ctx.request_id().map(|request_id| {
            let progress_ctx = job_ctx.clone();
            let progress_scheduler = job_ctx
                .backend()
                .shared
                .workshop_optimizer_background
                .clone();
            let current_name = mod_info.name.clone();
            let total_jobs = total;
            let completed = done;
            job_ctx
                .backend()
                .shared
                .workshop_staging_progress
                .subscribe(
                    request_id.to_owned(),
                    std::sync::Arc::new(move |event| {
                        let progress = BackgroundStatus {
                            state: "running".into(),
                            total: total_jobs,
                            done: completed,
                            up_to_date: progress_scheduler.status().up_to_date,
                            current_mod: Some(current_name.clone()),
                            stage: Some(event.stage.clone()),
                            fraction: Some(event.fraction.unwrap_or(0.0)),
                        };
                        progress_scheduler.publish(progress.clone());
                        progress_ctx.emit(&progress);
                    }),
                )
        });
        let produced = opt::workshop_optimizer_produce(
            job_ctx.clone(),
            opt::WorkshopOptimizerProduceArgs {
                handle_id: handle.into(),
                mod_info: mod_info.clone(),
                plan_id,
                after_join: false,
                background: true,
            },
        )
        .await;
        let mut outcome = super::report::ReportOutcome {
            name: mod_info.name.clone(),
            status: super::report::ReportOutcomeStatus::Skipped,
            message: None,
            summary: None,
            placement: None,
            placement_reason: None,
        };
        let stopped = job_ctx.is_cancelled()
            || matches!(&produced, Err(error) if error.code == crate::error::CANCELLED);
        match produced {
            Ok(envelope) => {
                for line in envelope.log_lines {
                    log_background(ctx, &line);
                }
                records.push(envelope.record);
                if !stopped {
                    outcome = report_outcome(&mod_info.name, &envelope.result);
                    if outcome.status == super::report::ReportOutcomeStatus::Skipped {
                        finished = false;
                    } else {
                        outcomes.push(outcome.clone());
                    }
                }
            }
            Err(error) if !stopped => {
                outcome.status = super::report::ReportOutcomeStatus::Failed;
                outcome.message = Some(error.message);
            }
            Err(_) => {}
        }
        let source = report_mods
            .iter()
            .rev()
            .find(|item| {
                item.path
                    .encode_utf16()
                    .eq(mod_info.path_units.iter().copied())
            })
            .map_or("workshop", |item| {
                super::log_format::source_label(&item.source_kind)
            });
        let path = String::from_utf16_lossy(&mod_info.path_units)
            .replace('/', "\\")
            .to_lowercase();
        let record = records
            .iter()
            .rev()
            .find(|r| r.path.replace('/', "\\").to_lowercase() == path);
        let mut line = super::log_format::format_log_line(super::log_format::LogInput {
            pack: &mod_info.name,
            source,
            outcome: Some(&outcome),
            record,
            skip_reason: None,
            staged_with_folder: false,
        });
        if stopped {
            line.push_str(" (stopped; it restarts when the background pass runs again)");
        }
        log_background(ctx, &line);
        if !scheduler.launch_active() {
            super::housekeeping::run(ctx, true).await;
        }
        if stopped {
            finished = false;
            break;
        }
        all_ready &= matches!(
            outcome.status,
            super::report::ReportOutcomeStatus::Optimized
                | super::report::ReportOutcomeStatus::Restored
        );
        done += 1;
    }
    if finished && !ctx.is_cancelled() && !scheduler.launch_active() {
        for (mod_info, plan_id) in cached_plans {
            let restored = opt::workshop_optimizer_restore(
                ctx.clone(),
                opt::WorkshopOptimizerPlanIdArgs {
                    handle_id: handle.into(),
                    mod_info: mod_info.clone(),
                    plan_id,
                },
            )
            .await?;
            for line in restored.log_lines {
                ctx.emit(&super::log_format::OptimizerLog::info(format!(
                    "Optimizer (background): {line}"
                )));
            }
            records.push(restored.record.clone());
            if let Some(result) = restored.result {
                outcomes.push(report_outcome(&mod_info.name, &result));
            }
        }
        if !outcomes.is_empty() {
            let data_set = data_names
                .iter()
                .map(|name| name.to_lowercase())
                .collect::<std::collections::HashSet<_>>();
            let staged_set = staged_directories
                .iter()
                .map(|dir| crate::file_identity::node_resolve(dir).to_lowercase())
                .collect::<std::collections::HashSet<_>>();
            let open = scheduler
                .context()
                .ok_or_else(|| CommandError::internal("Optimizer context disappeared"))?;
            let input = super::report::ReportInput {
                game: &open.game,
                mods: report_mods,
                data_pack_names: &data_set,
                staged_directories: &staged_set,
                records: &records,
                outcomes: &outcomes,
                user_skipped: false,
            };
            let report_json = super::report::build_report_json(&input, super::report::now_ms());
            ctx.emit(&super::report::RunReportEvent {
                report_json: report_json.clone(),
            });
            let user_data = opt::path_from_units(&open.user_data_units)?;
            let save_ctx = ctx.clone();
            tokio::spawn(async move {
                if let Err(error) = super::store::save(&user_data, &report_json).await {
                    save_ctx.emit(&super::log_format::OptimizerLog::warning(
                        "Could not save the optimizer results report:",
                        error.to_string(),
                    ));
                }
            });
        }
    }
    let is_current = up_to_date_before || (all_ready && done == total && !ctx.is_cancelled());
    if total == 0 && considered > 0 {
        ctx.emit(&super::log_format::OptimizerLog::info(format!(
            "Optimizer (background): all {considered} mod(s) are optimized already."
        )));
    }
    if !ctx.is_cancelled() || scheduler.status().state == "running" {
        status(
            ctx,
            scheduler,
            if scheduler.game_running() {
                "paused"
            } else {
                "idle"
            },
            0,
            0,
            Some(is_current),
            None,
        );
    }
    Ok(jobs_empty(total))
}

fn log_background(ctx: &CommandContext, line: &str) {
    ctx.emit(&super::log_format::OptimizerLog::info(format!(
        "Optimizer (background): {line}"
    )));
}

fn report_outcome(
    name: &str,
    result: &opt::WorkshopOptimizerProduceResult,
) -> super::report::ReportOutcome {
    use super::report::{ReportOutcome, ReportOutcomeStatus};
    match result {
        opt::WorkshopOptimizerProduceResult::Ready {
            from_cache,
            summary,
            ..
        } => ReportOutcome {
            name: name.into(),
            status: if *from_cache {
                ReportOutcomeStatus::Restored
            } else {
                ReportOutcomeStatus::Optimized
            },
            message: None,
            summary: summary.clone(),
            placement: None,
            placement_reason: None,
        },
        opt::WorkshopOptimizerProduceResult::Failed { message, .. } => ReportOutcome {
            name: name.into(),
            status: ReportOutcomeStatus::Failed,
            message: Some(message.clone()),
            summary: None,
            placement: None,
            placement_reason: None,
        },
        opt::WorkshopOptimizerProduceResult::Skipped => ReportOutcome {
            name: name.into(),
            status: ReportOutcomeStatus::Skipped,
            message: None,
            summary: None,
            placement: None,
            placement_reason: None,
        },
    }
}
fn jobs_empty(total: u32) -> bool {
    total == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::Shared,
        events::EventSink,
        workshop_optimizer::{
            background::selection::SelectionMod, optimizer::WorkshopOptimizerOpenArgs,
        },
    };
    struct TempTree(std::path::PathBuf);
    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    use std::sync::{Arc, Mutex};
    struct SessionInputSink(Mutex<Option<std::sync::Weak<Shared>>>);
    impl EventSink for SessionInputSink {
        fn emit(&self, name: &str, payload_json: String) {
            if name != "workshop_optimizer_background_session_input_requested" {
                return;
            }
            let Some(shared) = self
                .0
                .lock()
                .unwrap()
                .as_ref()
                .and_then(std::sync::Weak::upgrade)
            else {
                return;
            };
            let backend = crate::Backend { shared };
            let request: serde_json::Value = serde_json::from_str(&payload_json).unwrap();
            let args = serde_json::json!({"requestId":request["requestId"],"input":{"wvfcGeneration":1,"game":"wh3","userDataUnits":[]}});
            tokio::spawn(async move {
                let _ = backend
                    .call(
                        "workshop_optimizer_background_session_input",
                        &args.to_string(),
                        None,
                    )
                    .await;
            });
        }
    }
    #[tokio::test]
    async fn pass_opens_with_live_inputs_and_finishes_an_empty_temp_plan() {
        let root = TempTree(std::env::temp_dir().join(format!(
            "whmm-s23-pass-{}",
            whmm_native_patches::helper::host::random_uuid()
        )));
        std::fs::create_dir_all(&root.0).unwrap();
        let game = root.0.join("game");
        let data = game.join("data");
        let cache = game.join("whmm_optimized_mods");
        let user = root.0.join("user");
        let workshop = root.0.join("workshop");
        for dir in [&data, &cache, &user, &workshop] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let pack = workshop.join("plain.pack");
        std::fs::write(&pack, b"not an optimizer input").unwrap();
        let sink = Arc::new(SessionInputSink(Mutex::new(None)));
        let ctx = CommandContext::for_test_with_sink(sink.clone());
        *sink.0.lock().unwrap() = Some(std::sync::Arc::downgrade(&ctx.backend().shared));
        let units =
            |path: &std::path::Path| path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
        let scheduler = &ctx.backend().shared.workshop_optimizer_background;
        scheduler.set_context(
            Some(WorkshopOptimizerOpenArgs {
                handle_id: String::new(),
                game_folder_units: units(&game),
                cache_root_units: Some(units(&cache)),
                data_folder_units: units(&data),
                host_exe_units: units(&root.0.join("WH3AssetHost.exe")),
                schema_path_units: None,
                user_data_units: units(&user),
                game: "wh3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 0,
                options: Default::default(),
                compress_rigid_models: false,
                low_priority: true,
                parent_pid: None,
                load_order: Vec::new(),
            }),
            Vec::new(),
        );
        let input = vec![SelectionMod {
            name: "plain.pack".into(),
            human_name: None,
            path: pack.to_string_lossy().into_owned(),
            mod_directory: workshop.to_string_lossy().into_owned(),
            source_kind: "workshop".into(),
            is_in_modding: false,
            is_in_data: false,
            workshop_id: Some("1".into()),
            req_mod_id_to_name: None,
            dependency_packs: None,
        }];
        scheduler.update(Some(input));
        assert!(run(&ctx, true).await.unwrap());
        let status = scheduler.status();
        assert_eq!(status.state, "idle");
        assert_eq!(status.up_to_date, Some(true));
    }
}
