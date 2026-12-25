//! The Skills handle and everything that reads the model (T8b): what `ipcMainListeners.ts` did around `skills_build` and
//! the query commands, for both shells. The model engine is `crate::skills`; the saves are `app/skills_save.rs`.
//!
//! - One handle (`HandleHost`), keyed by the game, the mods and the language.
//! - `jobs`: one data request (`requestSkillsData`) at a time, a request with the key of the last queued one joins it.
//! - `model_turn`: one model call at a time (a query and the icon read after it belong together; a build swaps the model
//!   and the handle while it holds it).
//! - The tree of the last request is queued for the windows and sent as `setSkillsData`: to the main window (always for the
//!   first tree of a model, in tab mode for a picked one) and to the skills window once it said it is ready.
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};
use tokio::sync::{oneshot, OnceCell};

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv, RealEnv};
use super::handles::{needs_degraded_rebuild, DegradedState, FeatureHandle, Stored};
use super::inputs::{Fut, PreparedInputs};
use crate::app::state::AppState;
use crate::error::CommandError;
use crate::events::WindowTarget;
use crate::registry::json_text;
use crate::skills::{
    self as model, AncillaryAbilityTooltipsArgs, SkillsBuildArgs, SkillsBuildResult, SkillsEditorDataArgs, SkillsModArg,
    SkillsQueryArgs, SkillsQueryResult, SkillsStageSetArgs, SkillsStageSetResult, SkillsTreeArgs,
};

/// The model commands the Skills members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait SkillsCommands: AppEnv {
    fn skills_build(&self, args: SkillsBuildArgs) -> Fut<'_, Result<SkillsBuildResult, CommandError>>;
    fn skills_query(&self, args: SkillsQueryArgs) -> Fut<'_, Result<SkillsQueryResult, CommandError>>;
    fn skills_tree(&self, args: SkillsTreeArgs) -> Fut<'_, Result<String, CommandError>>;
    fn skills_editor_data(&self, args: SkillsEditorDataArgs) -> Fut<'_, Result<String, CommandError>>;
    fn ancillary_ability_tooltips(&self, args: AncillaryAbilityTooltipsArgs) -> Fut<'_, Result<String, CommandError>>;
    fn skills_stage_set(&self, args: SkillsStageSetArgs) -> Fut<'_, Result<SkillsStageSetResult, CommandError>>;
}

impl SkillsCommands for RealEnv {
    fn skills_build(&self, args: SkillsBuildArgs) -> Fut<'_, Result<SkillsBuildResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::skills_build(ctx, args)))
    }

    fn skills_query(&self, args: SkillsQueryArgs) -> Fut<'_, Result<SkillsQueryResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::skills_query(ctx, args)))
    }

    fn skills_tree(&self, args: SkillsTreeArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::skills_tree(ctx, args).await?) }))
    }

    fn skills_editor_data(&self, args: SkillsEditorDataArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::skills_editor_data(ctx, args).await?) }))
    }

    fn ancillary_ability_tooltips(&self, args: AncillaryAbilityTooltipsArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::ancillary_ability_tooltips(ctx, args).await?) }))
    }

    fn skills_stage_set(&self, args: SkillsStageSetArgs) -> Fut<'_, Result<SkillsStageSetResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::skills_stage_set(ctx, args)))
    }
}

/// The arguments of a build from the prepared inputs and the mods.
fn build_args(inputs: PreparedInputs, mods: &[ModArg]) -> SkillsBuildArgs {
    let PreparedInputs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        cache_path,
        app_version,
    } = inputs;
    SkillsBuildArgs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        mods: mods
            .iter()
            .map(|m| SkillsModArg { path: m.path.clone(), load_order: m.load_order, last_changed_local: m.last_changed_local })
            .collect(),
        cache_path,
        app_version,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SkillsHandle {
    pub key: String,
    pub game: String,
    pub signature: String,
    pub icon_generation: Arc<AtomicU32>,
    pub default_subtype: Option<String>,
    pub default_index: u32,
    pub degraded: DegradedState,
}

impl FeatureHandle for SkillsHandle {
    fn key(&self) -> &str {
        &self.key
    }
    fn degraded_state(&self) -> &DegradedState {
        &self.degraded
    }
    fn degraded_state_mut(&mut self) -> &mut DegradedState {
        &mut self.degraded
    }
}

/// What the renderer picked and what waits for the windows.
#[derive(Default)]
struct Ui {
    /// `lastSkillsSelection`: subtype and set index.
    selection: Option<(String, u32)>,
    /// `queuedSkillsData`: the last tree's JSON text, until the skills window took it.
    queued: Option<String>,
    /// Set once the skills window listens; cleared when it closes.
    window_ready: bool,
}

type Job = Arc<OnceCell<Result<(), CommandError>>>;

#[derive(Default)]
struct Prefetch {
    running: bool,
    /// The one waiting request: `true` starts it, `false` (or a dropped sender) answers it with nothing.
    queued: Option<oneshot::Sender<bool>>,
}

/// The Skills state beside the handle (`FeatureHost::skills_state`). Its std locks are never held across an await.
#[derive(Default)]
pub(crate) struct SkillsState {
    ui: Mutex<Ui>,
    pending_job: Mutex<Option<(String, Job)>>,
    jobs_turn: tokio::sync::Mutex<()>,
    model_turn: Arc<tokio::sync::Mutex<()>>,
    prefetch: Mutex<Prefetch>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The mods of the app state, sorted as `sortByNameAndLoadOrder` does (the shells without their own list).
pub(crate) fn enabled_mods(state: &AppState) -> Vec<ModArg> {
    let mods = state.read(|inner| match inner.fields.get("enabledMods") {
        Some(whmm_core::json::Json::Arr(mods)) => mods.clone(),
        _ => Vec::new(),
    });
    state
        .sort_by_name_and_load_order(mods)
        .iter()
        .filter_map(|one| serde_json::from_str(&one.to_json_string()).ok())
        .collect()
}

/// `buildSkillsHandleKey`: the game, the sorted mods with their order and change time, and the language.
pub(crate) fn skills_key(state: &AppState, mods: &[ModArg]) -> String {
    let (game, language) = state.read(|inner| {
        (
            super::capture::game_of(inner),
            inner.fields.get("currentLanguage").and_then(whmm_core::json::Json::as_str).unwrap_or("en").to_owned(),
        )
    });
    let mods: Vec<Value> =
        mods.iter().map(|one| json!([one.path, one.load_order, one.last_changed_local])).collect();
    json!([game, mods, language]).to_string()
}

/// `isSkillsModelGone`.
fn model_gone(error: &CommandError) -> bool {
    error.code == "SKILLS_MODEL_MISSING" || error.code == "SKILLS_MODEL_STALE"
}

pub(crate) struct Skills<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn SkillsCommands,
}

impl Skills<'_> {
    fn current(&self) -> Option<Stored<SkillsHandle>> {
        self.state.feature.skills.current()
    }

    fn ui(&self) -> MutexGuard<'_, Ui> {
        lock(&self.state.feature.skills_state.ui)
    }

    /// The handle of `key` if it can be used as it is (`hasUsableSkillsHandle`).
    fn usable(&self, key: &str, confirmed: impl FnOnce() -> Option<u64>) -> bool {
        self.current().is_some_and(|stored| {
            stored.handle.key == key && !needs_degraded_rebuild(&stored.handle.degraded, monotonic_ms(), confirmed)
        })
    }

    // ---- model calls ----------------------------------------------------------------------------------------------

    /// `runSkillsModelCall`, the turn already held: `None` without a handle, when the backend lost the model (the handle
    /// is dropped) or when it rejects the arguments.
    async fn call_handle<T, Fut>(&self, call: impl FnOnce(SkillsHandle) -> Fut) -> Result<Option<T>, CommandError>
    where
        Fut: Future<Output = Result<T, CommandError>>,
    {
        let Some(stored) = self.current() else { return Ok(None) };
        match call(stored.handle.clone()).await {
            Ok(value) => Ok(Some(value)),
            Err(error) if model_gone(&error) => {
                self.state.feature.skills.drop_if(stored.serial);
                Ok(None)
            }
            Err(error) if error.code == crate::INVALID_ARGS => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn model_call<T, Fut>(&self, call: impl FnOnce(SkillsHandle) -> Fut) -> Result<Option<T>, CommandError>
    where
        Fut: Future<Output = Result<T, CommandError>>,
    {
        let _turn = self.state.feature.skills_state.model_turn.lock().await;
        self.call_handle(call).await
    }

    /// Icons a query found for the first time are read before its result reaches a window.
    async fn absorb_pending_icons(&self, handle: &SkillsHandle) -> Result<(), CommandError> {
        let args = SkillsQueryArgs {
            signature: handle.signature.clone(),
            kind: "pendingIcons".to_owned(),
            subtype: None,
            subtype_index: None,
        };
        let pending = self.env.skills_query(args).await?.pending_icons.unwrap_or_default();
        match super::icon_reads::read_icon_loads(self.state, pending, &handle.game).await {
            Ok(Some(generation)) => handle.icon_generation.store(generation, Ordering::SeqCst),
            Ok(None) => {}
            Err(error) => log::warn!("Could not load pending skills icons: {error}"),
        }
        Ok(())
    }

    /// One tree as the JSON text the renderer parses.
    async fn tree_json(
        &self,
        subtype: &str,
        subtype_index: u32,
        request_id: Option<&str>,
    ) -> Result<Option<String>, CommandError> {
        self.model_call(|handle| async move {
            let args = SkillsTreeArgs {
                signature: handle.signature.clone(),
                subtype: subtype.to_owned(),
                subtype_index,
                icon_generation: handle.icon_generation.load(Ordering::SeqCst),
                request_id: request_id.filter(|id| !id.is_empty()).map(str::to_owned),
            };
            let text = self.env.skills_tree(args).await?;
            self.absorb_pending_icons(&handle).await?;
            Ok(text)
        })
        .await
    }

    async fn has_set(&self, subtype: &str, subtype_index: u32) -> Result<Option<bool>, CommandError> {
        self.model_call(|handle| async move {
            let args = SkillsQueryArgs {
                signature: handle.signature,
                kind: "setInfo".to_owned(),
                subtype: Some(subtype.to_owned()),
                subtype_index: Some(subtype_index),
            };
            // a failed question only means the selection is not usable
            let found = self.env.skills_query(args).await.ok().and_then(|answer| answer.set_key);
            Ok(found.is_some_and(|key| !key.is_empty()))
        })
        .await
    }

    /// `getCachedSkillsSelection`: the last selection while the model has it, else the default tree.
    async fn cached_selection(&self) -> Result<Option<(String, u32)>, CommandError> {
        let Some(stored) = self.current() else { return Ok(None) };
        let selection = self.ui().selection.clone();
        if let Some((subtype, index)) = selection.filter(|(subtype, _)| !subtype.is_empty()) {
            match self.has_set(&subtype, index).await? {
                Some(true) => return Ok(Some((subtype, index))),
                Some(false) => {}
                None => return Ok(None),
            }
        }
        Ok(stored.handle.default_subtype.clone().filter(|subtype| !subtype.is_empty()).map(|subtype| (subtype, 0)))
    }

    /// What a handle that is used as it is gets: the user's selection again, else the default tree. `build`: the mods to
    /// build a model for if the handle is gone by then; `None` inside a request, which would wait for itself.
    async fn continue_with_cached_selection(&self, build: Option<&[ModArg]>) -> Result<(), CommandError> {
        if let Some((subtype, index)) = self.cached_selection().await? {
            self.show(&subtype, index, None, build).await?;
        }
        Ok(())
    }

    // ---- builds -----------------------------------------------------------------------------------------------------

    fn capture(&self, mods: &[ModArg]) -> Result<Option<FeatureCapture>, CommandError> {
        self.state
            .capture_feature(&FeatureCaptureArgs { feature: Feature::Skills, mods: mods.to_vec() })
            .map_err(CommandError::internal)
    }

    /// One build of the model for the capture: the model, its icons and the handle (not stored yet).
    async fn build(&self, key: String, capture: FeatureCapture) -> Result<SkillsHandle, CommandError> {
        let prepared = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
        let answer = self.env.skills_build(build_args(prepared.inputs, &capture.sorted_mods)).await?;
        let generation = match super::icon_reads::read_icon_loads(self.state, answer.icon_load_plan, &capture.game).await {
            Ok(generation) => generation.unwrap_or(0),
            Err(error) => {
                log::warn!("Could not load skills build icons: {error}");
                0
            }
        };
        Ok(SkillsHandle {
            key,
            game: capture.game.clone(),
            signature: answer.signature,
            icon_generation: Arc::new(AtomicU32::new(generation)),
            default_subtype: answer.default_subtype,
            default_index: answer.default_index,
            degraded: DegradedState::of(answer.degraded, prepared.confirmation, monotonic_ms()),
        })
    }

    /// `getSkillsData`: the model for `mods` and what the windows get with it, one request at a time.
    pub(crate) async fn request_data(&self, mods: &[ModArg]) -> Result<(), CommandError> {
        // The key and the capture are made before the request is queued.
        let key = skills_key(self.state, mods);
        let capture = self.capture(mods)?;
        let skills = &self.state.feature.skills_state;
        let job = {
            let mut pending = lock(&skills.pending_job);
            match pending.as_ref() {
                Some((queued, job)) if *queued == key => job.clone(),
                _ => {
                    let job = Job::default();
                    *pending = Some((key.clone(), job.clone()));
                    job
                }
            }
        };
        let result = job
            .get_or_init(|| async {
                let _turn = skills.jobs_turn.lock().await;
                self.run_request(&key, capture).await
            })
            .await
            .clone();
        let mut pending = lock(&skills.pending_job);
        if pending.as_ref().is_some_and(|(_, queued)| Arc::ptr_eq(queued, &job)) {
            *pending = None;
        }
        result
    }

    async fn run_request(
        &self,
        key: &str,
        capture: Option<FeatureCapture>,
    ) -> Result<(), CommandError> {
        let Some(capture) = capture else {
            if self.usable(key, || self.state.confirmed_index_number_now()) {
                self.continue_with_cached_selection(None).await?;
            }
            return Ok(());
        };
        let had_handle = self.current().is_some_and(|stored| stored.handle.key == key);
        // Held from the start of a build until its handle is stored, so no model call pairs the new model or icons with the
        // old handle.
        let turn = Mutex::new(None);
        let model_turn = self.state.feature.skills_state.model_turn.clone();
        let stored = super::shared::ensure_keyed(
            self.state,
            &self.state.feature.skills,
            key.to_owned(),
            capture,
            |key, capture| async {
                let guard = model_turn.clone().lock_owned().await;
                *lock(&turn) = Some(guard);
                self.build(key, capture).await
            },
        )
        .await;
        drop(lock(&turn).take());
        let stored = stored?;
        if had_handle {
            return self.continue_with_cached_selection(None).await;
        }
        let Some(subtype) = stored.handle.default_subtype.filter(|subtype| !subtype.is_empty()) else { return Ok(()) };
        let Some(tree) = self.tree_json(&subtype, stored.handle.default_index, None).await? else { return Ok(()) };
        self.ui().queued = Some(tree);
        self.send_to_main_window();
        self.send_to_skills_window();
        Ok(())
    }

    // ---- what the renderer asks for ---------------------------------------------------------------------------------

    /// `getSkillsForSubtype`. `build`: the mods a model is built for when there is none; `None` shows nothing then.
    fn show<'b>(
        &'b self,
        subtype: &'b str,
        subtype_index: u32,
        request_id: Option<&'b str>,
        build: Option<&'b [ModArg]>,
    ) -> Pin<Box<dyn Future<Output = Result<(), CommandError>> + Send + 'b>> {
        Box::pin(async move {
            self.set_selection(subtype, subtype_index);
            if self.current().is_none() {
                let Some(mods) = build else { return Ok(()) };
                self.request_data(mods).await?;
                if self.current().is_none() {
                    return Ok(());
                }
                self.set_selection(subtype, subtype_index);
            }
            let Some(tree) = self.tree_json(subtype, subtype_index, request_id).await? else { return Ok(()) };
            self.ui().queued = Some(tree);
            let mode = self.state.read(|inner| {
                inner.fields.get("skillTreesDisplayMode").and_then(whmm_core::json::Json::as_str).map(str::to_owned)
            });
            if mode.as_deref() == Some("tab") {
                self.send_to_main_window();
            }
            self.send_to_skills_window();
            Ok(())
        })
    }

    /// A clicked subtype: waiting hover prefetches are stale and dropped.
    pub(crate) async fn select(
        &self,
        subtype: &str,
        subtype_index: u32,
        request_id: Option<&str>,
        mods: &[ModArg],
    ) -> Result<(), CommandError> {
        self.drop_queued_prefetch();
        self.show(subtype, subtype_index, request_id, Some(mods)).await
    }

    pub(crate) fn set_selection(&self, subtype: &str, subtype_index: u32) {
        self.ui().selection = Some((subtype.to_owned(), subtype_index));
    }

    /// A hover prefetch: one at a time, only the newest one waits; `None` when it was replaced, dropped or failed.
    pub(crate) async fn prefetch(&self, subtype: &str, subtype_index: u32) -> Option<String> {
        let waiting = {
            let mut queue = lock(&self.state.feature.skills_state.prefetch);
            if queue.running {
                let (start, wait) = oneshot::channel();
                if let Some(replaced) = queue.queued.replace(start) {
                    let _ = replaced.send(false);
                }
                Some(wait)
            } else {
                queue.running = true;
                None
            }
        };
        if let Some(wait) = waiting {
            if !wait.await.unwrap_or(false) {
                return None;
            }
        }
        let result = self.tree_json(subtype, subtype_index, None).await.ok().flatten();
        let mut queue = lock(&self.state.feature.skills_state.prefetch);
        match queue.queued.take() {
            Some(next) => {
                if next.send(true).is_err() {
                    queue.running = false;
                }
            }
            None => queue.running = false,
        }
        result
    }

    /// `dropQueued`: cancels the waiting prefetch, not the one running.
    pub(crate) fn drop_queued_prefetch(&self) {
        if let Some(queued) = lock(&self.state.feature.skills_state.prefetch).queued.take() {
            let _ = queued.send(false);
        }
    }

    /// `createNewSkillTree`.
    pub(crate) async fn create_tree(&self, subtype: &str, mods: &[ModArg]) -> Result<(), CommandError> {
        let staged = self
            .model_call(|handle| async move {
                let args = SkillsStageSetArgs { signature: handle.signature, subtype: subtype.to_owned(), set_key: None };
                Ok(self.env.skills_stage_set(args).await?.subtype_index)
            })
            .await?;
        match staged {
            Some(index) => self.show(subtype, index, None, Some(mods)).await,
            None => Ok(()),
        }
    }

    /// `getSkillsEditorData`, as the JSON text the renderer parses.
    pub(crate) async fn editor_data(&self) -> Result<Option<String>, CommandError> {
        self.model_call(|handle| async move {
            let args = SkillsEditorDataArgs {
                signature: handle.signature.clone(),
                icon_generation: handle.icon_generation.load(Ordering::SeqCst),
            };
            let text = self.env.skills_editor_data(args).await?;
            self.absorb_pending_icons(&handle).await?;
            Ok(text)
        })
        .await
    }

    /// The ability cards of the effects of one ancillary, as JSON text. The model is built when there is none for `mods`.
    pub(crate) async fn ancillary_tooltips(
        &self,
        mods: &[ModArg],
        effect_keys: &[String],
    ) -> Result<Option<String>, CommandError> {
        if effect_keys.is_empty() {
            return Ok(None);
        }
        let key = skills_key(self.state, mods);
        if !self.usable(&key, || self.state.confirmed_index_number_now()) {
            self.request_data(mods).await?;
        }
        if !self.current().is_some_and(|stored| stored.handle.key == key) {
            return Ok(None);
        }
        self.model_call(|handle| async move {
            let args = AncillaryAbilityTooltipsArgs {
                signature: handle.signature.clone(),
                effect_keys: effect_keys.to_vec(),
                icon_generation: handle.icon_generation.load(Ordering::SeqCst),
            };
            let text = self.env.ancillary_ability_tooltips(args).await?;
            self.absorb_pending_icons(&handle).await?;
            Ok(text)
        })
        .await
    }

    /// Runs a save against the handle's model (`None` without one) with the model turn held, so no build replaces it
    /// meanwhile. `save` answers its result and whether the backend had lost the model.
    pub(crate) async fn save<T, Fut>(&self, save: impl FnOnce(Option<String>) -> Fut) -> T
    where
        Fut: Future<Output = (T, bool)>,
    {
        let _turn = self.state.feature.skills_state.model_turn.lock().await;
        let stored = self.current();
        let (result, lost) = save(stored.as_ref().map(|stored| stored.handle.signature.clone())).await;
        if let Some(stored) = stored.filter(|_| lost) {
            self.state.feature.skills.drop_if(stored.serial);
        }
        result
    }

    // ---- the windows ------------------------------------------------------------------------------------------------

    /// `requestOpenSkillsWindow` with a usable model: the selection is queued before the window is made. `false`: there
    /// is none, the caller requests the data.
    pub(crate) async fn show_cached(&self, mods: &[ModArg]) -> Result<bool, CommandError> {
        if !self.usable(&skills_key(self.state, mods), || self.state.confirmed_index_number_now()) {
            return Ok(false);
        }
        self.continue_with_cached_selection(Some(mods)).await?;
        Ok(true)
    }

    /// The skills window said it is ready, or was closed.
    pub(crate) fn window_ready(&self) {
        self.ui().window_ready = true;
        self.send_to_skills_window();
    }

    pub(crate) fn window_closed(&self) {
        self.ui().window_ready = false;
    }

    /// After a game launch nothing is left to show.
    pub(crate) fn discard_queued(&self) {
        self.ui().queued = None;
    }

    fn send_to_main_window(&self) {
        let Some(tree) = self.ui().queued.clone() else { return };
        self.state.txn(|tx| tx.send_window(WindowTarget::Main, "setSkillsData", &tree));
    }

    /// `sendQueuedDataToSkills`: the queued tree, once the window is ready (it asks again by saying so).
    fn send_to_skills_window(&self) {
        let tree = {
            let mut ui = self.ui();
            if !ui.window_ready {
                return;
            }
            ui.queued.take()
        };
        let Some(tree) = tree else { return };
        self.state.txn(|tx| {
            let modders = tx.get_bool("isFeaturesForModdersEnabled");
            tx.send_window(WindowTarget::Skills, "setSkillsData", &tree);
            tx.send_window(WindowTarget::Skills, "setIsFeaturesForModdersEnabled", &modders);
        });
    }
}
