//! The app's own visual check and optimize paths against a real Protontricks, Linux only and `#[ignore]`. It reads the
//! game and Workshop packs (read only); everything written goes into `WHMM_PROTON_WORK`. `protontricks` comes from
//! `PATH`, as in the app.
//!
//! ```text
//! WHMM_PROTON_HOST=<WH3AssetHost.exe> WHMM_PROTON_GAME=<game folder> WHMM_PROTON_SCHEMA=<schema_wh3.json.zst> \
//! WHMM_PROTON_WORK=<empty folder> WHMM_PROTON_SOURCE=<pack> [WHMM_PROTON_CONSUMERS=<pack>:<pack>] \
//! [WHMM_PROTON_EXPECT=<expected check line or pack>] cargo test -p whmm-backend proton_real_optimize -- --ignored --nocapture
//! ```
use std::path::PathBuf;

use whmm_core::json::JsonObject;

use super::optimizer::*;
use super::visual_check::{run_visual_check, WorkshopVisualCheckResult, WorkshopVisualCheckRunArgs};
use crate::backend::CommandContext;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

struct Setup {
    ctx: CommandContext,
    work: PathBuf,
    data: PathBuf,
    names: Vec<String>,
    source: PathBuf,
}

fn setup() -> Setup {
    let work = PathBuf::from(env("WHMM_PROTON_WORK"));
    std::fs::create_dir_all(work.join("userdata")).unwrap();
    let ctx = CommandContext::for_test();
    ctx.backend().shared.app.test_boot(&work.join("userdata").to_string_lossy(), &JsonObject::new()).unwrap();
    let data = PathBuf::from(env("WHMM_PROTON_GAME")).join("data");
    let names = std::fs::read_to_string(data.join("manifest.txt"))
        .unwrap()
        .lines()
        .filter_map(|line| line.split('\t').next())
        .filter(|name| name.ends_with(".pack"))
        .map(str::to_owned)
        .collect();
    Setup { ctx, work, data, names, source: PathBuf::from(env("WHMM_PROTON_SOURCE")) }
}

async fn check(setup: &Setup) -> Result<WorkshopVisualCheckResult, crate::error::CommandError> {
    let dir = |name: &str| units(&setup.work.join(name).to_string_lossy());
    let args = WorkshopVisualCheckRunArgs {
        host_exe_units: units(&env("WHMM_PROTON_HOST")),
        data_folder_units: units(&setup.data.to_string_lossy()),
        schema_path_units: Some(units(&env("WHMM_PROTON_SCHEMA"))),
        user_data_units: dir("userdata"),
        vanilla_file_index_path_units: None,
        reports_dir_units: dir("userdata/visual-asset-checks/reports"),
        temp_dir_units: dir("userdata/visual-asset-checks/tmp"),
        host_cache_dir_units: dir("userdata/visual-asset-checks/host-cache"),
        game: "wh3".into(),
        vanilla_pack_names: setup.names.clone(),
        wvfc_generation: 0,
        mod_name: setup.source.file_name().unwrap().to_string_lossy().into_owned(),
        mod_path_units: units(&setup.source.to_string_lossy()),
        dependency_pack_paths_units: Vec::new(),
        parent_pid: Some(std::process::id()),
    };
    let runner = ProcessHostRunner::of(&setup.ctx);
    run_visual_check(&setup.ctx, &args, &runner, None, || 0.0).await
}

/// `(severity, code, path, message)` of a finding, with the paths of either system made alike.
fn finding(value: &serde_json::Value) -> String {
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    format!("{}|{}|{}|{}", text("severity"), text("code"), text("path"), text("message"))
        .replace(r"K:\", "/mnt/k/")
        .replace(r"Z:\", "/")
        .replace('\\', "/")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Protontricks and the game"]
async fn proton_real_check() {
    let setup = setup();
    let started = std::time::Instant::now();
    let WorkshopVisualCheckResult::Done { report } = check(&setup).await.unwrap() else {
        panic!("the check did not finish: {:?}", serde_json::to_string(&check(&setup).await.unwrap()));
    };
    let report = serde_json::to_value(&report).unwrap();
    let mut found: Vec<String> = report["findings"].as_array().unwrap().iter().map(finding).collect();
    found.sort();
    println!("{} findings after {:?}", found.len(), started.elapsed());
    let expected = std::fs::read_to_string(env("WHMM_PROTON_EXPECT")).unwrap();
    let line = expected.lines().find(|line| line.starts_with(r#"{"type":"check""#)).unwrap();
    let line: serde_json::Value = serde_json::from_str(line).unwrap();
    let mut wanted: Vec<String> = line["findings"].as_array().unwrap().iter().map(finding).collect();
    wanted.sort();
    assert_eq!(found, wanted);
}

async fn optimize(setup: &Setup) -> Result<WorkshopOptimizerProduceResult, crate::error::CommandError> {
    let consumers = std::env::var("WHMM_PROTON_CONSUMERS").unwrap_or_default();
    let mut packs: Vec<PathBuf> = consumers.split(':').filter(|path| !path.is_empty()).map(PathBuf::from).collect();
    packs.insert(0, setup.source.clone());
    let name = |path: &PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
    let load_order = packs
        .iter()
        .map(|path| OptimizerLoadOrderItem {
            name: name(path),
            path_units: units(&path.to_string_lossy()),
            workshop_id: None,
            req_mod_id_to_name: None,
            dependency_packs: None,
        })
        .collect();
    let dir = |name: &str| units(&setup.work.join(name).to_string_lossy());
    workshop_optimizer_open(
        setup.ctx.clone(),
        WorkshopOptimizerOpenArgs {
            handle_id: "real".into(),
            game_folder_units: units(&env("WHMM_PROTON_GAME")),
            cache_root_units: Some(dir("cache")),
            data_folder_units: units(&setup.data.to_string_lossy()),
            host_exe_units: units(&env("WHMM_PROTON_HOST")),
            schema_path_units: Some(units(&env("WHMM_PROTON_SCHEMA"))),
            user_data_units: dir("userdata"),
            game: "wh3".into(),
            vanilla_pack_names: setup.names.clone(),
            wvfc_generation: 0,
            options: Default::default(),
            compress_rigid_models: true,
            low_priority: true,
            parent_pid: Some(std::process::id()),
            load_order,
        },
    )
    .await
    .unwrap();
    let meta = std::fs::metadata(&setup.source).unwrap();
    let mod_info = OptimizerMod {
        name: name(&setup.source),
        path_units: units(&setup.source.to_string_lossy()),
        size: meta.len() as f64,
        mtime_ms: whmm_core::js::node_mtime_ms(meta.modified().unwrap()).unwrap(),
    };
    let prepared = workshop_optimizer_prepare(
        setup.ctx.clone(),
        WorkshopOptimizerPrepareArgs { handle_id: "real".into(), mods: vec![mod_info.clone()] },
    )
    .await
    .unwrap();
    println!("prepare: {:?} {:?} {:?}", prepared.log_lines, prepared.warnings, prepared.records);
    let plan = workshop_optimizer_plan(
        setup.ctx.clone(),
        WorkshopOptimizerPlanArgs { handle_id: "real".into(), mod_info: mod_info.clone() },
    )
    .await
    .unwrap();
    let plan = serde_json::to_value(&plan).unwrap();
    println!("plan: {plan}");
    let plan_id = plan["planId"].as_str().or_else(|| plan["plan"]["planId"].as_str()).expect("a plan id").to_string();
    let produced = workshop_optimizer_produce(
        setup.ctx.clone(),
        WorkshopOptimizerProduceArgs { handle_id: "real".into(), mod_info, plan_id, after_join: false, background: false },
    )
    .await?;
    println!("produce: {:?} {:?}", produced.log_lines, produced.warnings);
    Ok(produced.result)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Protontricks and the game"]
async fn proton_real_optimize() {
    let setup = setup();
    let started = std::time::Instant::now();
    let result = optimize(&setup).await.unwrap();
    println!("after {:?}", started.elapsed());
    let WorkshopOptimizerProduceResult::Ready { pack_path_units, warnings, .. } = result else {
        panic!("not ready: {}", serde_json::to_string(&result).unwrap());
    };
    let pack = String::from_utf16(&pack_path_units).unwrap();
    println!("{pack} {warnings:?}");
    if let Ok(expected) = std::env::var("WHMM_PROTON_EXPECT") {
        assert!(std::fs::read(&pack).unwrap() == std::fs::read(expected).unwrap(), "the packs differ");
    }
}

/// Every process whose command line names `needle`.
fn processes(needle: &str) -> Vec<String> {
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().bytes().all(|byte| byte.is_ascii_digit()))
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .map(|line| String::from_utf8_lossy(&line).replace('\0', " "))
        .filter(|line| line.contains(needle))
        .collect()
}

/// Cancels an optimize `WHMM_PROTON_CANCEL_AFTER` seconds (default 30) after the host process appeared.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Protontricks and the game"]
async fn proton_real_cancel() {
    let setup = setup();
    let tmp = setup.work.join("cache/tmp");
    let watch = {
        let ctx = setup.ctx.clone();
        tokio::spawn(async move {
            // The wine process of the request run; the short `--version` and `--check-dds` runs come first.
            let running = || processes("WH3AssetHost.exe").iter().any(|line| line.contains("--request") && !line.contains("sh -c"));
            while !running() {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            let delay = std::env::var("WHMM_PROTON_CANCEL_AFTER").ok().and_then(|text| text.parse().ok()).unwrap_or(30);
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
            println!("cancelling; running: {:?}", processes("WH3AssetHost"));
            ctx.cancel_for_test();
        })
    };
    let result = optimize(&setup).await;
    watch.await.unwrap();
    match result {
        Ok(result) => panic!("not cancelled: {}", serde_json::to_string(&result).unwrap()),
        Err(error) => assert_eq!(error.code, crate::error::CANCELLED),
    }
    println!("cancelled; still running at once: {:?}", processes("WH3AssetHost"));
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    let left = processes("WH3AssetHost");
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(crate::asset_host_proton::active_runs(), 0);
    let files: Vec<_> = std::fs::read_dir(&tmp).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect();
    assert!(files.is_empty(), "{files:?}");
}
