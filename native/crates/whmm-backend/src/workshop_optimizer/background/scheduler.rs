use crate::backend::CancelToken;
use crate::backend::CommandContext;
use crate::events::BackendEvent;
use crate::workshop_optimizer::optimizer::WorkshopOptimizerOpenArgs;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::{collect_commands, registry::Command};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundStatus {
    pub state: String,
    pub total: u32,
    pub done: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up_to_date: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_mod: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
}
impl BackendEvent for BackgroundStatus {
    const NAME: &'static str = "workshop_optimizer_background_status";
}
const LAUNCH_HOLD: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Default)]
pub struct Scheduler {
    inner: Mutex<State>,
}
#[derive(Default)]
struct State {
    pub status: Option<BackgroundStatus>,
    pub context: Option<WorkshopOptimizerOpenArgs>,
    pub update: Option<Vec<super::selection::SelectionMod>>,
    pub data_pack_names: Vec<String>,
    pub running: bool,
    pub game_running: bool,
    pub launch_active: bool,
    pub staging_active: bool,
    /// Linux: no pass starts before this, so none holds the game's prefix while the game is starting.
    pub launch_hold: Option<std::time::Instant>,
    pub cancel: Option<CancelToken>,
    pub done: Option<watch::Sender<bool>>,
    pub housekeeping_running: bool,
    pub startup_timer_started: bool,
    pub identity_timer_started: bool,
    pub game_identity: Option<String>,
}
impl Scheduler {
    pub fn context(&self) -> Option<WorkshopOptimizerOpenArgs> {
        self.inner.lock().ok()?.context.clone()
    }
    pub(super) fn pass_inputs(
        &self,
    ) -> Option<(
        WorkshopOptimizerOpenArgs,
        Vec<super::selection::SelectionMod>,
        Vec<String>,
    )> {
        let state = self.inner.lock().ok()?;
        Some((
            state.context.clone()?,
            state.update.clone()?,
            state.data_pack_names.clone(),
        ))
    }
    pub fn set_context(&self, v: Option<WorkshopOptimizerOpenArgs>, data_pack_names: Vec<String>) {
        if let Ok(mut s) = self.inner.lock() {
            s.context = v;
            s.data_pack_names = data_pack_names;
        }
    }
    pub(super) fn game_running(&self) -> bool {
        self.inner.lock().is_ok_and(|state| state.game_running)
    }

    pub(super) fn launch_active(&self) -> bool {
        self.inner.lock().is_ok_and(|state| state.launch_active)
    }

    #[cfg(test)]
    fn pass_running(&self) -> bool {
        self.inner.lock().is_ok_and(|state| state.running)
    }

    /// Holds back new passes until the game is seen running, at most for [`LAUNCH_HOLD`].
    pub(crate) fn hold_for_launch(&self) {
        if let Ok(mut s) = self.inner.lock() {
            s.launch_hold = Some(std::time::Instant::now() + LAUNCH_HOLD);
        }
    }

    pub fn try_startup_timer(&self) -> bool {
        if let Ok(mut s) = self.inner.lock() {
            if s.startup_timer_started {
                return false;
            }
            s.startup_timer_started = true;
            return true;
        }
        false
    }
    pub fn try_identity_timer(&self) -> bool {
        if let Ok(mut s) = self.inner.lock() {
            if s.identity_timer_started {
                return false;
            }
            s.identity_timer_started = true;
            return true;
        }
        false
    }
    pub fn observe_identity(&self, value: String) -> Option<BackgroundStatus> {
        let mut s = self.inner.lock().ok()?;
        let changed = s
            .game_identity
            .as_ref()
            .is_some_and(|previous| previous != &value);
        s.game_identity = Some(value);
        if !changed {
            return None;
        }
        if let Some(token) = &s.cancel {
            token.cancel();
        }
        let status = BackgroundStatus {
            state: "idle".into(),
            total: 0,
            done: 0,
            up_to_date: Some(false),
            current_mod: None,
            stage: None,
            fraction: None,
        };
        s.status = Some(status.clone());
        Some(status)
    }
    pub fn try_housekeeping(&self, after_job: bool) -> bool {
        if let Ok(mut s) = self.inner.lock() {
            let published_running = s
                .status
                .as_ref()
                .is_some_and(|status| status.state == "running");
            if s.housekeeping_running
                || s.launch_active
                || (!after_job && (published_running || s.game_running || s.staging_active))
            {
                return false;
            }
            s.housekeeping_running = true;
            return true;
        }
        false
    }
    pub fn end_housekeeping(&self) {
        if let Ok(mut s) = self.inner.lock() {
            s.housekeeping_running = false;
        }
    }
    pub fn set_flag(&self, which: &str, value: bool) {
        if let Ok(mut s) = self.inner.lock() {
            match which {
                "game" => s.game_running = value,
                "launch" => s.launch_active = value,
                "staging" => s.staging_active = value,
                _ => {}
            }
            if which == "game" && value {
                s.launch_hold = None;
                if let Some(token) = &s.cancel {
                    token.cancel();
                }
            }
            if which == "launch"
                && value
                && s.status
                    .as_ref()
                    .is_none_or(|status| status.state != "running")
            {
                if let Some(token) = &s.cancel {
                    token.cancel();
                }
            }
        }
    }
    pub fn update(&self, v: Option<Vec<super::selection::SelectionMod>>) {
        if let Ok(mut s) = self.inner.lock() {
            s.update = v;
            if let Some(token) = &s.cancel {
                token.cancel();
            }
        }
    }
    pub fn status(&self) -> BackgroundStatus {
        self.inner
            .lock()
            .ok()
            .and_then(|s| s.status.clone())
            .unwrap_or(BackgroundStatus {
                state: "idle".into(),
                total: 0,
                done: 0,
                up_to_date: None,
                current_mod: None,
                stage: None,
                fraction: None,
            })
    }
    pub fn publish(&self, status: BackgroundStatus) {
        if let Ok(mut s) = self.inner.lock() {
            s.status = Some(status);
        }
    }
    pub fn begin_with_token(&self, token: CancelToken) -> bool {
        if let Ok(mut s) = self.inner.lock() {
            if s.running
                || s.game_running
                || s.launch_active
                || s.launch_hold.is_some_and(|until| std::time::Instant::now() < until)
                || s.update.is_none()
                || s.context.is_none()
            {
                return false;
            }
            s.running = true;
            s.cancel = Some(token);
            s.done = Some(watch::channel(false).0);
            return true;
        }
        false
    }
    pub fn cancel(&self) -> Option<watch::Receiver<bool>> {
        let state = self.inner.lock().ok()?;
        if let Some(token) = &state.cancel {
            token.cancel();
        }
        state.done.as_ref().map(watch::Sender::subscribe)
    }
    async fn wait_for_completion(done: Option<watch::Receiver<bool>>) {
        if let Some(mut done) = done {
            let _ = done.wait_for(|finished| *finished).await;
        }
    }
    pub fn end_and_notify(&self) {
        let done = if let Ok(mut s) = self.inner.lock() {
            s.running = false;
            s.cancel = None;
            s.done.take()
        } else {
            None
        };
        if let Some(done) = done {
            done.send_replace(true);
        }
    }
    pub fn mark_stale(&self) -> Option<BackgroundStatus> {
        let mut s = self.inner.lock().ok()?;
        if s.status.as_ref().and_then(|x| x.up_to_date) == Some(true) {
            let mut v = s.status.clone()?;
            v.up_to_date = Some(false);
            s.status = Some(v.clone());
            Some(v)
        } else {
            None
        }
    }
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ContextArgs {
    pub open_args: WorkshopOptimizerOpenArgs,
    #[serde(default)]
    pub data_pack_names: Vec<String>,
}
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateArgs {
    pub mods: Option<Vec<super::selection::SelectionMod>>,
}
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlagArgs {
    pub active: bool,
}
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagingCompletedArgs {
    pub success: bool,
}
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RunArgs {
    #[serde(default)]
    pub foreground: bool,
}
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub result: String,
}
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StatusResult {
    pub status: BackgroundStatus,
}

fn publish(ctx: &CommandContext, status: BackgroundStatus) {
    ctx.backend()
        .shared
        .workshop_optimizer_background
        .publish(status.clone());
    ctx.emit(&status);
}
/// The enabled mods as JSON text in the order the game loads them, which is the order Electron hands the optimizer.
fn in_load_order(ctx: &CommandContext, mods: &whmm_core::json::Json) -> String {
    let mods = mods.as_arr().cloned().unwrap_or_default();
    whmm_core::json::Json::Arr(ctx.backend().shared.app.sort_by_name_and_load_order(mods)).to_json_string()
}
pub async fn workshop_optimizer_background_context(
    ctx: CommandContext,
    args: ContextArgs,
) -> Result<(), CommandError> {
    let app = &ctx.backend().shared.app;
    let fields = app.fields_snapshot();
    let game = app.current_game();
    let facts = app.facts();
    let user_data = facts.as_ref().map(|facts| facts.user_data_dir.as_str()).unwrap_or_default();
    let exe_dir = facts.as_ref().map(|facts| facts.exe_dir.as_str()).unwrap_or_default();
    let folders = fields
        .get("gamesToGameFolderPaths")
        .and_then(|all| all.get(&game));
    let game_folder = folders
        .and_then(|folders| folders.get("gamePath"))
        .and_then(whmm_core::json::Json::as_str)
        .unwrap_or_default();
    let data_folder = folders
        .and_then(|folders| folders.get("dataFolder"))
        .and_then(whmm_core::json::Json::as_str)
        .unwrap_or_default();
    let vanilla_names = fields
        .get("allVanillaPackNames")
        .and_then(whmm_core::json::Json::as_arr)
        .into_iter()
        .flatten()
        .filter_map(whmm_core::json::Json::as_str)
        .map(str::to_owned)
        .collect();
    let data_pack_names = fields
        .get("allMods")
        .and_then(whmm_core::json::Json::as_arr)
        .into_iter()
        .flatten()
        .filter(|mod_| matches!(mod_.get("isInData"), Some(whmm_core::json::Json::Bool(true))))
        .filter_map(|mod_| mod_.get("name").and_then(whmm_core::json::Json::as_str))
        .map(|name| name.to_lowercase())
        .collect();
    let enabled_mods = fields
        .get("enabledMods")
        .map(|mods| in_load_order(&ctx, mods))
        .and_then(|json| serde_json::from_str::<Vec<super::selection::SelectionMod>>(&json).ok())
        .unwrap_or_default();

    let mut open_args = args.open_args;
    open_args.game_folder_units = game_folder.encode_utf16().collect();
    open_args.data_folder_units = data_folder.encode_utf16().collect();
    open_args.user_data_units = user_data.encode_utf16().collect();
    open_args.game = game.clone();
    open_args.vanilla_pack_names = vanilla_names;
    open_args.parent_pid = Some(std::process::id());
    open_args.low_priority = true;
    open_args.wvfc_generation = super::session_input::SessionInput::from_backend(ctx.backend())?.wvfc_generation;
    open_args.load_order = enabled_mods
        .into_iter()
        .map(|mod_| crate::workshop_optimizer::optimizer::OptimizerLoadOrderItem {
            name: mod_.name,
            path_units: mod_.path.encode_utf16().collect(),
            workshop_id: mod_.workshop_id,
            req_mod_id_to_name: mod_.req_mod_id_to_name,
            dependency_packs: mod_.dependency_packs,
        })
        .collect();
    if let Some(host) = crate::app::launch_resources::asset_host(None, exe_dir, facts.as_ref().is_some_and(|facts| facts.is_packaged)) {
        open_args.host_exe_units = host.to_string_lossy().encode_utf16().collect();
    }
    if let Some(schema_dir) = facts.as_ref().map(|facts| &facts.schema_dir) {
        if let Some(schema_file) = crate::app::games::schema_file_name(&game) {
            let schema_path = std::path::Path::new(schema_dir).join(schema_file);
            open_args.schema_path_units = Some(schema_path.to_string_lossy().encode_utf16().collect());
        }
    }
    ctx.backend()
        .shared
        .workshop_optimizer_background
        .set_context(Some(open_args), data_pack_names);
    if ctx
        .backend()
        .shared
        .workshop_optimizer_background
        .try_startup_timer()
    {
        super::housekeeping::schedule_startup(&ctx);
    }
    if ctx
        .backend()
        .shared
        .workshop_optimizer_background
        .try_identity_timer()
    {
        super::housekeeping::schedule_identity(&ctx);
    }
    Ok(())
}
pub async fn workshop_optimizer_background_update(
    ctx: CommandContext,
    _args: UpdateArgs,
) -> Result<(), CommandError> {
    let s = &ctx.backend().shared.workshop_optimizer_background;
    let state_mods = ctx
        .backend()
        .shared
        .app
        .fields_snapshot()
        .get("enabledMods")
        .map(|mods| in_load_order(&ctx, mods))
        .and_then(|json| serde_json::from_str::<Vec<super::selection::SelectionMod>>(&json).ok());
    s.update(state_mods);
    publish(
        &ctx,
        BackgroundStatus {
            state: "idle".into(),
            total: 0,
            done: 0,
            up_to_date: Some(false),
            current_mod: None,
            stage: None,
            fraction: None,
        },
    );
    Ok(())
}
pub async fn workshop_optimizer_background_game_running(
    ctx: CommandContext,
    args: FlagArgs,
) -> Result<(), CommandError> {
    let s = &ctx.backend().shared.workshop_optimizer_background;
    let previous = s.game_running();
    if previous == args.active {
        return Ok(());
    }
    let was_running = matches!(s.status().state.as_str(), "running" | "paused");
    let has_snapshot = s.inner.lock().is_ok_and(|state| state.update.is_some());
    s.set_flag("game", args.active);
    if !args.active && !has_snapshot {
        return Ok(());
    }
    let mut v = s.status();
    v.up_to_date = Some(v.up_to_date.unwrap_or(false));
    v.state = if args.active && was_running && has_snapshot {
        "paused"
    } else {
        "idle"
    }
    .into();
    v.total = 0;
    v.done = 0;
    v.current_mod = None;
    v.stage = None;
    v.fraction = None;
    publish(&ctx, v);
    Ok(())
}
pub async fn workshop_optimizer_background_launch_active(
    ctx: CommandContext,
    args: FlagArgs,
) -> Result<(), CommandError> {
    let scheduler = &ctx.backend().shared.workshop_optimizer_background;
    let had_job = scheduler.status().state == "running";
    scheduler.set_flag("launch", args.active);
    if args.active && !had_job {
        let current = scheduler.status();
        publish(
            &ctx,
            BackgroundStatus {
                state: "idle".into(),
                total: 0,
                done: 0,
                up_to_date: Some(current.up_to_date.unwrap_or(false)),
                current_mod: None,
                stage: None,
                fraction: None,
            },
        );
    }
    Ok(())
}
pub async fn workshop_optimizer_background_staging_active(
    ctx: CommandContext,
    args: FlagArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .shared
        .workshop_optimizer_background
        .set_flag("staging", args.active);
    Ok(())
}
pub async fn workshop_optimizer_background_staging_completed(
    ctx: CommandContext,
    args: StagingCompletedArgs,
) -> Result<(), CommandError> {
    if args.success {
        super::housekeeping::schedule_after_launch(&ctx);
    }
    Ok(())
}
pub async fn workshop_optimizer_background_run_now(
    ctx: CommandContext,
    args: RunArgs,
) -> Result<RunResult, CommandError> {
    let s = &ctx.backend().shared.workshop_optimizer_background;
    let result = if s.begin_with_token(ctx.cancel_token()) {
        let pass = crate::workshop_optimizer::background::pass::run(&ctx, args.foreground).await;
        s.end_and_notify();
        match pass {
            Ok(true) => "nothingToDo",
            Ok(false) => "ran",
            Err(error) if ctx.is_cancelled() || error.code == crate::error::CANCELLED => "ran",
            Err(error) => {
                let log = super::log_format::OptimizerLog::info(format!(
                    "Optimizer (background): the pass failed ({}).",
                    error.message
                ));
                ctx.emit(&log);
                "ran"
            }
        }
    } else {
        "notStarted"
    };
    Ok(RunResult {
        result: result.into(),
    })
}
pub async fn workshop_optimizer_background_cancel(
    ctx: CommandContext,
    _args: (),
) -> Result<(), CommandError> {
    let s = &ctx.backend().shared.workshop_optimizer_background;
    let _ = s.cancel();
    let v = s.status();
    publish(
        &ctx,
        BackgroundStatus {
            state: "idle".into(),
            total: 0,
            done: 0,
            up_to_date: Some(v.up_to_date.unwrap_or(false)),
            current_mod: None,
            stage: None,
            fraction: None,
        },
    );
    Ok(())
}
pub async fn workshop_optimizer_background_stop(
    ctx: CommandContext,
    _args: (),
) -> Result<(), CommandError> {
    let s = &ctx.backend().shared.workshop_optimizer_background;
    let done = s.cancel();
    let current = s.status();
    publish(
        &ctx,
        BackgroundStatus {
            state: "idle".into(),
            total: 0,
            done: 0,
            up_to_date: Some(current.up_to_date.unwrap_or(false)),
            current_mod: None,
            stage: None,
            fraction: None,
        },
    );
    Scheduler::wait_for_completion(done).await;
    Ok(())
}

pub async fn workshop_optimizer_background_disable(
    ctx: CommandContext,
    _args: (),
) -> Result<(), CommandError> {
    let scheduler = &ctx.backend().shared.workshop_optimizer_background;
    let done = scheduler.cancel();
    scheduler.set_context(None, Vec::new());
    scheduler.update(None);
    Scheduler::wait_for_completion(done).await;
    publish(
        &ctx,
        BackgroundStatus {
            state: "idle".into(),
            total: 0,
            done: 0,
            up_to_date: Some(false),
            current_mod: None,
            stage: None,
            fraction: None,
        },
    );
    Ok(())
}
pub async fn workshop_optimizer_background_mark_stale(
    ctx: CommandContext,
    _args: (),
) -> Result<(), CommandError> {
    if let Some(v) = ctx
        .backend()
        .shared
        .workshop_optimizer_background
        .mark_stale()
    {
        publish(&ctx, v);
    }
    Ok(())
}
pub async fn workshop_optimizer_background_status(
    ctx: CommandContext,
    _args: (),
) -> Result<StatusResult, CommandError> {
    Ok(StatusResult {
        status: ctx.backend().shared.workshop_optimizer_background.status(),
    })
}
#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        workshop_optimizer_background_update,
        workshop_optimizer_background_game_running,
        workshop_optimizer_background_launch_active,
        workshop_optimizer_background_staging_active,
        workshop_optimizer_background_staging_completed,
        workshop_optimizer_background_cancel,
        workshop_optimizer_background_stop,
        workshop_optimizer_background_mark_stale,
        workshop_optimizer_background_status
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn idle_command_statuses_match_the_frozen_typescript_sequences() {
        use crate::events::EventSink;
        use serde_json::{json, Value};

        #[derive(Default)]
        struct Sink(Mutex<Vec<Value>>);
        impl EventSink for Sink {
            fn emit(&self, name: &str, json: String) {
                if name == BackgroundStatus::NAME {
                    self.0
                        .lock()
                        .unwrap()
                        .push(serde_json::from_str(&json).unwrap());
                }
            }
        }

        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../test/fixtures/s23OptimizerStatusGolden.json"
        )))
        .unwrap();
        let update = ("update", json!({"mods":[]}));
        let game_on = ("game_running", json!({"active":true}));
        let game_off = ("game_running", json!({"active":false}));
        for (scenario, commands) in [
            (
                "notifyChange.idleSnapshot",
                vec![
                    update.clone(),
                    update.clone(),
                    ("update", json!({"mods":null})),
                ],
            ),
            (
                "markStale.notUpToDate",
                vec![update.clone(), ("mark_stale", Value::Null)],
            ),
            ("cancel.idle", vec![update.clone(), ("cancel", Value::Null)]),
            ("stop.idle", vec![update.clone(), ("stop", Value::Null)]),
            (
                "game.idleStartStop",
                vec![
                    update.clone(),
                    game_on.clone(),
                    game_on.clone(),
                    game_off.clone(),
                ],
            ),
            ("game.noSnapshot", vec![game_on.clone(), game_off.clone()]),
            (
                "launch.noJob.idle",
                vec![
                    update.clone(),
                    ("launch_active", json!({"active":true})),
                    ("launch_active", json!({"active":false})),
                ],
            ),
        ] {
            let sink = Arc::new(Sink::default());
            let backend = crate::Backend::new("test", sink.clone());
            for (name, args) in commands {
                backend
                    .call(
                        &format!("workshop_optimizer_background_{name}"),
                        &args.to_string(),
                        None,
                    )
                    .await
                    .unwrap();
            }
            let expected: Vec<Value> = fixture[scenario]["timeline"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|line| line.as_str().unwrap().strip_prefix("S "))
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(*sink.0.lock().unwrap(), expected, "{scenario}");
        }
    }

    #[test]
    fn the_enabled_mods_reach_the_optimizer_in_load_order() {
        let mods = whmm_core::json::Json::parse(r#"[{"name":"c.pack"},{"name":"a.pack"},{"name":"b.pack","loadOrder":0}]"#).unwrap();
        let sorted = in_load_order(&CommandContext::for_test(), &mods);
        let names: Vec<_> = serde_json::from_str::<Vec<serde_json::Value>>(&sorted)
            .unwrap()
            .into_iter()
            .map(|mod_| mod_["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["b.pack", "a.pack", "c.pack"]);
    }

    /// `test/workshopOptimizerBackground.node.test.ts`: what may start a pass, and what stops one.
    #[tokio::test]
    async fn a_pass_needs_a_snapshot_and_no_game_launch_or_other_pass() {
        let ctx = CommandContext::for_test();
        let bare = Scheduler::default();
        assert!(!bare.begin_with_token(ctx.cancel_token()), "no context and no mod list");

        let (scheduler, ctx) = ready_scheduler();
        for flag in ["game", "launch"] {
            scheduler.set_flag(flag, true);
            assert!(!scheduler.begin_with_token(ctx.cancel_token()), "{flag}");
            scheduler.set_flag(flag, false);
        }
        assert!(scheduler.begin_with_token(ctx.cancel_token()));
        assert!(!scheduler.begin_with_token(ctx.cancel_token()), "a pass is running");

        // Launch preparation lets a running job finish; the game starting does not.
        let running = BackgroundStatus { state: "running".into(), total: 2, done: 0, up_to_date: Some(false), current_mod: None, stage: None, fraction: None };
        scheduler.publish(running.clone());
        scheduler.set_flag("launch", true);
        assert!(!ctx.is_cancelled());
        scheduler.set_flag("game", true);
        assert!(ctx.is_cancelled());
        scheduler.end_and_notify();
        scheduler.set_flag("launch", false);
        scheduler.set_flag("game", false);

        // A cancelled pass does not block the next one.
        let next = CommandContext::for_test();
        assert!(scheduler.begin_with_token(next.cancel_token()));
        scheduler.end_and_notify();

        // Clearing the cache takes "up to date" away, once.
        assert!(scheduler.mark_stale().is_none());
        scheduler.publish(BackgroundStatus { state: "idle".into(), up_to_date: Some(true), ..running });
        assert_eq!(scheduler.mark_stale().and_then(|status| status.up_to_date), Some(false));
        assert!(scheduler.mark_stale().is_none());
    }

    fn ready_scheduler() -> (Arc<Scheduler>, CommandContext) {
        let context = CommandContext::for_test();
        let scheduler = Arc::new(Scheduler::default());
        scheduler.set_context(
            Some(WorkshopOptimizerOpenArgs {
                handle_id: String::new(),
                game_folder_units: Vec::new(),
                cache_root_units: None,
                data_folder_units: Vec::new(),
                host_exe_units: Vec::new(),
                schema_path_units: None,
                user_data_units: Vec::new(),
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
        scheduler.update(Some(Vec::new()));
        (scheduler, context)
    }

    #[tokio::test]
    async fn cancel_signals_the_installed_pass_token_without_clearing_running_state() {
        let (scheduler, ctx) = ready_scheduler();
        assert!(scheduler.begin_with_token(ctx.cancel_token()));
        let _ = scheduler.cancel();
        assert!(ctx.is_cancelled());
        assert!(scheduler.pass_running());
        scheduler.end_and_notify();
        assert!(!scheduler.pass_running());
    }

    #[tokio::test]
    async fn stop_waits_for_the_pass_it_captured_not_a_later_pass() {
        let (scheduler, ctx) = ready_scheduler();
        assert!(scheduler.begin_with_token(ctx.cancel_token()));
        let done = scheduler.cancel();
        let second = scheduler.cancel();
        let stop = tokio::spawn(Scheduler::wait_for_completion(done));
        let second_stop = tokio::spawn(Scheduler::wait_for_completion(second));
        scheduler.end_and_notify();
        let next = CommandContext::for_test();
        assert!(scheduler.begin_with_token(next.cancel_token()));
        stop.await.unwrap();
        second_stop.await.unwrap();
        assert!(scheduler.pass_running());
        scheduler.end_and_notify();
    }

    #[tokio::test]
    async fn launch_preempts_the_registered_pass_job_and_drains_it_before_replacement() {
        let backend = crate::Backend::new("test", std::sync::Arc::new(crate::events::NullSink));
        let (pass_ctx, _guard) = backend.begin(Some("background-pass")).unwrap();
        let scheduler = &backend.shared.workshop_optimizer_background;
        scheduler.set_context(
            Some(WorkshopOptimizerOpenArgs {
                handle_id: String::new(),
                game_folder_units: vec![],
                cache_root_units: None,
                data_folder_units: vec![],
                host_exe_units: vec![],
                schema_path_units: None,
                user_data_units: vec![],
                game: "wh3".into(),
                vanilla_pack_names: vec![],
                wvfc_generation: 0,
                options: Default::default(),
                compress_rigid_models: false,
                low_priority: true,
                parent_pid: None,
                load_order: vec![],
            }),
            Vec::new(),
        );
        scheduler.update(Some(Vec::new()));
        assert!(scheduler.begin_with_token(pass_ctx.cancel_token()));
        let run = backend
            .shared
            .workshop_background
            .register("pass-key".into(), "background-pass".into())
            .unwrap();
        let launch_ctx = CommandContext::for_test_on_backend(backend.clone(), "launch-takeover");
        let join_backend = backend.clone();
        let join = tokio::spawn(async move {
            join_backend
                .shared
                .workshop_background
                .join_or_preempt(&launch_ctx, "launch-key")
                .await
        });
        while !pass_ctx.is_cancelled() {
            tokio::task::yield_now().await;
        }
        assert!(scheduler.pass_running());
        run.finish();
        backend.shared.workshop_background.clear(&run);
        assert!(matches!(
            join.await.unwrap(),
            Ok(crate::workshop_staging::background::JoinDecision::Start)
        ));
        scheduler.end_and_notify();
        assert!(!scheduler.pass_running());
    }

    #[test]
    fn game_running_and_launch_guard_reject_new_runs() {
        let (scheduler, ctx) = ready_scheduler();
        scheduler.set_flag("game", true);
        assert!(!scheduler.begin_with_token(ctx.cancel_token()));
        scheduler.set_flag("game", false);
        scheduler.set_flag("launch", true);
        assert!(!scheduler.begin_with_token(ctx.cancel_token()));
    }

    #[test]
    fn identity_change_cancels_the_pass_and_publishes_stale_idle_status() {
        let (scheduler, ctx) = ready_scheduler();
        assert!(scheduler.begin_with_token(ctx.cancel_token()));
        assert!(scheduler.observe_identity("base".into()).is_none());
        assert!(scheduler.observe_identity("base".into()).is_none());
        let status = scheduler.observe_identity("patched".into()).unwrap();
        assert_eq!(status.state, "idle");
        assert_eq!(status.up_to_date, Some(false));
        assert!(ctx.is_cancelled());
        scheduler.end_and_notify();
    }
}
