//! Skills and Technology orchestration (T8b) against a fake backend. The expected sequences are the ones recorded from
//! the TypeScript handlers before they were replaced.
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use whmm_core::json::Json;

use super::capture::ModArg;
use super::ancillaries::AncillariesCommands;
use super::buildings::TableSchemaCommands;
use super::env::AppEnv;
use super::feature_tests::{set_game, world, Shared, World};
use super::inputs::{Fut, Ops};
use super::skills::{Skills, SkillsCommands};
use super::tech::{Tech, TechCommands};
use crate::WindowTarget;
use crate::visuals_session::UnitViewerHelperSessionOpenArgs;
use crate::error::CommandError;
use crate::ancillaries::{AncillariesBuildArgs, AncillariesBuildResult, AncillariesCatalogArgs, AncillariesDetailArgs};
use crate::app::state::AppState;
use crate::schema_cache::TableSchemasArgs;
use crate::tech::{TechBuildArgs, TechBuildResult, TechCatalogArgs, TechSignatureArgs, TechTreeArgs};
use crate::skills::{
    AncillaryAbilityTooltipsArgs, SkillsBuildArgs, SkillsBuildResult, SkillsEditorDataArgs, SkillsQueryArgs,
    SkillsQueryResult, SkillsStageSetArgs, SkillsStageSetResult, SkillsTreeArgs,
};

/// The models as the backend holds them: builds number their signatures, a tree call can be held, a model can be lost.
#[derive(Default)]
struct Model {
    log: Vec<String>,
    seen_events: usize,
    builds: u32,
    tech_builds: u32,
    degraded: bool,
    fail_build: bool,
    lost: bool,
    /// Drops the Skills handle while `skills_query setInfo` is answered, as a game switch in between would.
    drop_on_set_info: bool,
    /// Subtypes `skills_query setInfo` knows no set for.
    without_set: HashSet<String>,
    fail_tooltips: bool,
}

struct FakeEnv<'a> {
    ops: Shared,
    w: &'a World,
    model: Mutex<Model>,
    hold_tree: Mutex<Option<Arc<tokio::sync::Notify>>>,
    held: AtomicBool,
}

impl<'a> FakeEnv<'a> {
    fn new(w: &'a World) -> Self {
        Self { ops: Shared(w.ops.clone()), w, model: Mutex::default(), hold_tree: Mutex::default(), held: AtomicBool::new(false) }
    }

    /// Appends the `setSkillsData` / modders window events sent since the last look.
    fn drain_events(&self, model: &mut Model) {
        let events = self.w.recorder.0.lock().unwrap();
        for (target, channel, payload) in events.iter().skip(model.seen_events) {
            if let Some(target) = target.strip_prefix("window:") {
                if channel == "setSkillsData" {
                    let text: String = serde_json::from_str(payload).expect("the tree goes as JSON text");
                    model.log.push(format!("{target}<-{text}"));
                } else if channel.starts_with("setIsFeatures") {
                    model.log.push(format!("{target}<-{channel}:{payload}"));
                }
            }
        }
        model.seen_events = events.len();
    }

    /// Everything since the last call.
    fn take(&self) -> Vec<String> {
        let mut model = self.model.lock().unwrap();
        self.drain_events(&mut model);
        std::mem::take(&mut model.log)
    }

    fn set(&self, change: impl FnOnce(&mut Model)) {
        change(&mut self.model.lock().unwrap());
    }

    /// The log for the Technology reads; `Err` when the model was lost.
    fn tech_read(&self, name: &str) -> Result<std::sync::MutexGuard<'_, Model>, CommandError> {
        let mut model = self.skills_model();
        if model.lost {
            model.log.push(format!("{name}!gone"));
            return Err(CommandError::new("TECH_MODEL_STALE", "rebuilt for other mods"));
        }
        Ok(model)
    }
}

fn not_scripted<'a, T: Send + 'a>(name: &'static str) -> Fut<'a, Result<T, CommandError>> {
    Box::pin(async move { Err(CommandError::internal(format!("{name} was not scripted"))) })
}

impl TechCommands for FakeEnv<'_> {
    fn tech_build(&self, _: TechBuildArgs) -> Fut<'_, Result<TechBuildResult, CommandError>> {
        Box::pin(async move {
            let mut model = self.skills_model();
            model.tech_builds += 1;
            let n = model.tech_builds;
            if model.fail_build {
                model.log.push("build!fail".into());
                return Err(CommandError::internal("build failed"));
            }
            model.lost = false;
            model.log.push(format!("tech build{n}"));
            Ok(TechBuildResult {
                signature: format!("t{n}"),
                icon_load_plan: Vec::new(),
                core_from_cache: false,
                degraded: model.degraded,
            })
        })
    }

    fn tech_node_sets(&self, args: TechSignatureArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(async move {
            let mut model = self.tech_read("tech_node_sets")?;
            model.log.push(format!("nodeSets {}", args.signature));
            Ok(format!("[\"{}\"]", args.signature))
        })
    }

    fn tech_tree(&self, _: TechTreeArgs) -> Fut<'_, Result<String, CommandError>> {
        not_scripted("tech_tree")
    }

    fn tech_catalog(&self, _: TechCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        not_scripted("tech_catalog")
    }
}

impl TableSchemaCommands for FakeEnv<'_> {
    fn table_schemas(&self, _: TableSchemasArgs) -> Fut<'_, Result<String, CommandError>> {
        not_scripted("table_schemas")
    }
}

impl AncillariesCommands for FakeEnv<'_> {
    fn ancillaries_build(&self, _: AncillariesBuildArgs) -> Fut<'_, Result<AncillariesBuildResult, CommandError>> {
        Box::pin(async move {
            Ok(AncillariesBuildResult {
                signature: "A1".into(),
                ready: true,
                model_from_cache: false,
                core_from_cache: false,
                icon_load_plan: Vec::new(),
                icon_generation: 2,
                degraded: false,
            })
        })
    }

    fn ancillaries_catalog(&self, _: AncillariesCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        not_scripted("ancillaries_catalog")
    }

    fn ancillaries_detail(&self, _: AncillariesDetailArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(async move { Ok(json!({"detail": {"key": "k", "effects": [{"effectKey": "e1"}]}}).to_string()) })
    }

    fn ability_tooltips<'a>(
        &'a self,
        state: &'a AppState,
        mods: &'a [ModArg],
        effect_keys: &'a [String],
    ) -> Fut<'a, Result<Option<String>, CommandError>> {
        Box::pin(async move { Skills { state, env: self }.ancillary_tooltips(mods, effect_keys).await })
    }
}

impl FakeEnv<'_> {
    /// The log, with the window events sent so far.
    fn skills_model(&self) -> std::sync::MutexGuard<'_, Model> {
        let mut model = self.model.lock().unwrap();
        self.drain_events(&mut model);
        model
    }

    /// The lost model check of the commands that read it.
    fn kept(model: &mut Model, name: &str) -> Result<(), CommandError> {
        if !model.lost {
            return Ok(());
        }
        model.log.push(format!("{name}!gone"));
        Err(CommandError::new("SKILLS_MODEL_STALE", "rebuilt for other mods"))
    }
}

impl SkillsCommands for FakeEnv<'_> {
    fn skills_build(&self, _: SkillsBuildArgs) -> Fut<'_, Result<SkillsBuildResult, CommandError>> {
        Box::pin(async move {
            let mut model = self.skills_model();
            model.builds += 1;
            let n = model.builds;
            if model.fail_build {
                model.log.push("build!fail".into());
                return Err(CommandError::internal("build failed"));
            }
            model.lost = false;
            model.log.push(format!("build{n}"));
            Ok(SkillsBuildResult {
                signature: format!("m{n}"),
                default_subtype: Some("def".into()),
                default_index: 0,
                icon_load_plan: Vec::new(),
                core_from_cache: false,
                degraded: model.degraded,
            })
        })
    }

    fn skills_query(&self, args: SkillsQueryArgs) -> Fut<'_, Result<SkillsQueryResult, CommandError>> {
        Box::pin(async move {
            let mut model = self.skills_model();
            if args.kind == "pendingIcons" {
                model.log.push("pendingIcons".into());
                return Ok(SkillsQueryResult { pending_icons: Some(Vec::new()), ..Default::default() });
            }
            Self::kept(&mut model, "skills_query")?;
            let subtype = args.subtype.unwrap_or_default();
            model.log.push(format!("setInfo {subtype}:{}", args.subtype_index.unwrap_or_default()));
            let key = if model.without_set.contains(&subtype) { "" } else { "set" };
            if std::mem::take(&mut model.drop_on_set_info) {
                self.w.state.feature.skills.clear();
            }
            Ok(SkillsQueryResult { set_key: Some(key.into()), ..Default::default() })
        })
    }

    fn skills_tree(&self, args: SkillsTreeArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(async move {
            let hold = self.hold_tree.lock().unwrap().take();
            if let Some(gate) = hold {
                self.held.store(true, Ordering::SeqCst);
                gate.notified().await;
            }
            let mut model = self.skills_model();
            Self::kept(&mut model, "skills_tree")?;
            let mut tree = format!("{}:{}:{}", args.subtype, args.subtype_index, args.signature);
            if let Some(id) = args.request_id {
                tree = format!("{tree}:{id}");
            }
            model.log.push(format!("tree {tree}"));
            Ok(tree)
        })
    }

    fn skills_editor_data(&self, _: SkillsEditorDataArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(async move { Err(CommandError::internal("skills_editor_data was not scripted")) })
    }

    fn ancillary_ability_tooltips(&self, args: AncillaryAbilityTooltipsArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(async move {
            let mut model = self.skills_model();
            Self::kept(&mut model, "ancillary_ability_tooltips")?;
            if model.fail_tooltips {
                return Err(CommandError::internal("no tooltips"));
            }
            model.log.push(format!("tooltips {} {}", args.signature, json!(args.effect_keys)));
            Ok(r#"{"e1":{"zed":1,"abc":2}}"#.into())
        })
    }

    fn skills_stage_set(&self, args: SkillsStageSetArgs) -> Fut<'_, Result<SkillsStageSetResult, CommandError>> {
        Box::pin(async move {
            let mut model = self.skills_model();
            Self::kept(&mut model, "skills_stage_set")?;
            model.log.push(format!("stage {}", args.subtype));
            Ok(SkillsStageSetResult { set_key: "new".into(), subtype_index: 3 })
        })
    }
}

impl AppEnv for FakeEnv<'_> {
    fn ops(&self) -> &dyn Ops {
        &self.ops
    }

    fn open_uv_session(&self, _: UnitViewerHelperSessionOpenArgs, _: Vec<ModArg>) -> Result<(), CommandError> {
        Ok(())
    }

    fn uv_session_mods(&self, _: &str) -> Option<Vec<ModArg>> {
        None
    }
}

fn mods() -> Vec<ModArg> {
    vec![a_mod("a.pack", 1.0)]
}

fn a_mod(path: &str, changed: f64) -> ModArg {
    ModArg {
        path: path.into(),
        name: Some(path.into()),
        human_name: None,
        load_order: Some(1.0),
        last_changed_local: Some(changed),
    }
}

fn set_field(w: &World, name: &str, value: Json) {
    w.state.txn(|tx| tx.set(name, value));
}

fn lines(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

fn signature_of(w: &World) -> Option<String> {
    w.state.feature.skills.current().map(|stored| stored.handle.signature)
}

async fn until(flag: &AtomicBool) {
    for _ in 0..1000 {
        if flag.load(Ordering::SeqCst) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("nothing was held");
}

#[tokio::test]
async fn the_first_open_in_tab_mode_sends_the_default_tree_and_a_reopen_repeats_the_selection() {
    let w = world("skills-tab");
    set_field(&w, "skillTreesDisplayMode", "tab".into());
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["build1", "tree def:0:m1", "pendingIcons", "main<-def:0:m1"]));
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["tree def:0:m1", "pendingIcons", "main<-def:0:m1"]));
    skills.select("sub", 1, Some("req1"), &mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["tree sub:1:m1:req1", "pendingIcons", "main<-sub:1:m1:req1"]));
    // the last selection is what a reopen shows
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["setInfo sub:1", "tree sub:1:m1", "pendingIcons", "main<-sub:1:m1"]));
    // unless the model has no set for it any more
    env.set(|model| {
        model.without_set.insert("sub".into());
    });
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["setInfo sub:1", "tree def:0:m1", "pendingIcons", "main<-def:0:m1"]));
}

#[tokio::test]
async fn in_window_mode_the_tree_waits_until_the_window_says_it_is_ready() {
    let w = world("skills-window");
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    assert!(!skills.show_cached(&mods()).await.unwrap(), "nothing built yet");
    skills.request_data(&mods()).await.unwrap();
    // the first tree of a model always goes to the main window
    assert_eq!(env.take(), lines(&["build1", "tree def:0:m1", "pendingIcons", "main<-def:0:m1"]));
    skills.window_ready();
    let sent = lines(&["skills<-def:0:m1", "skills<-setIsFeaturesForModdersEnabled:false"]);
    assert_eq!(env.take(), sent);
    skills.window_ready();
    assert!(env.take().is_empty(), "sent once");
    skills.select("sub", 1, Some("req1"), &mods()).await.unwrap();
    assert_eq!(
        env.take(),
        lines(&["tree sub:1:m1:req1", "pendingIcons", "skills<-sub:1:m1:req1", "skills<-setIsFeaturesForModdersEnabled:false"])
    );
    // reopened: the selection is queued before the new window is ready
    skills.window_closed();
    assert!(skills.show_cached(&mods()).await.unwrap());
    assert_eq!(env.take(), lines(&["setInfo sub:1", "tree sub:1:m1", "pendingIcons"]));
    skills.window_ready();
    assert_eq!(env.take(), lines(&["skills<-sub:1:m1", "skills<-setIsFeaturesForModdersEnabled:false"]));
    // a launch leaves nothing queued
    skills.window_closed();
    assert!(skills.show_cached(&mods()).await.unwrap());
    skills.discard_queued();
    env.take();
    skills.window_ready();
    assert!(env.take().is_empty());
}

#[tokio::test]
async fn a_click_drops_the_waiting_prefetch_and_a_newer_prefetch_replaces_it() {
    let w = world("skills-prefetch");
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    skills.request_data(&mods()).await.unwrap();
    env.take();
    let gate = Arc::new(tokio::sync::Notify::new());
    *env.hold_tree.lock().unwrap() = Some(gate.clone());
    let a = skills.prefetch("a", 0);
    let rest = async {
        until(&env.held).await;
        let b = skills.prefetch("b", 0);
        let c = skills.prefetch("c", 0);
        let click = async {
            tokio::task::yield_now().await;
            gate.notify_one();
            skills.select("click", 0, Some("req3"), &mods()).await.unwrap();
        };
        let (b, c, ()) = tokio::join!(b, c, click);
        (b, c)
    };
    let (a, (b, c)) = tokio::join!(a, rest);
    assert_eq!(a.as_deref(), Some("a:0:m1"));
    assert_eq!((b, c), (None, None), "replaced, then dropped by the click");
    assert_eq!(
        env.take(),
        lines(&["tree a:0:m1", "pendingIcons", "tree click:0:m1:req3", "pendingIcons"]),
        "no push outside tab mode"
    );
    assert_eq!(skills.prefetch("a", 0).await.as_deref(), Some("a:0:m1"), "the queue is free again");
}

#[tokio::test]
async fn create_tree_stages_and_shows_the_new_set_and_a_lost_model_is_dropped() {
    let w = world("skills-gone");
    set_field(&w, "skillTreesDisplayMode", "tab".into());
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    skills.request_data(&mods()).await.unwrap();
    env.take();
    skills.create_tree("newsub", &mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["stage newsub", "tree newsub:3:m1", "pendingIcons", "main<-newsub:3:m1"]));
    env.set(|model| model.lost = true);
    skills.select("sub", 2, None, &mods()).await.unwrap();
    assert_eq!(env.take(), lines(&["skills_tree!gone"]));
    assert_eq!(signature_of(&w), None);
    // the next click builds again, shows the default tree and then the clicked one
    skills.set_selection("sub", 2);
    set_field(&w, "enabledMods", Json::Arr(Vec::new()));
    skills.select("sub", 2, Some("req2"), &mods()).await.unwrap();
    assert_eq!(
        env.take(),
        lines(&["build2", "tree def:0:m2", "pendingIcons", "main<-def:0:m2", "tree sub:2:m2:req2", "pendingIcons", "main<-sub:2:m2:req2"])
    );
}

#[tokio::test]
async fn a_degraded_model_is_rebuilt_on_a_request_and_kept_when_the_rebuild_fails() {
    for fail in [false, true] {
        let w = world(if fail { "skills-degraded-fail" } else { "skills-degraded" });
        *w.ops.confirmation.lock().unwrap() = None;
        let env = FakeEnv::new(&w);
        env.set(|model| model.degraded = true);
        let skills = Skills { state: &w.state, env: &env };
        skills.request_data(&mods()).await.unwrap();
        env.take();
        *w.ops.confirmation.lock().unwrap() = Some(1);
        let request = w.state.capture_index_request().unwrap();
        assert!(w.state.resolve_index(&w.ops_shared(), &request, true).await.confirmation.is_some());
        env.set(|model| {
            model.degraded = false;
            model.fail_build = fail;
        });
        skills.request_data(&mods()).await.unwrap();
        if fail {
            assert_eq!(env.take(), lines(&["build!fail", "tree def:0:m1", "pendingIcons"]));
            assert_eq!(signature_of(&w).as_deref(), Some("m1"));
        } else {
            // the rebuilt handle continues with the selection; nothing is pushed outside tab mode
            assert_eq!(env.take(), lines(&["build2", "tree def:0:m2", "pendingIcons"]));
            assert_eq!(signature_of(&w).as_deref(), Some("m2"));
        }
    }
}

#[tokio::test]
async fn equal_requests_that_wait_share_one_run() {
    let w = world("skills-shared");
    set_field(&w, "skillTreesDisplayMode", "tab".into());
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    let mods = mods();
    let gate = Arc::new(tokio::sync::Notify::new());
    *env.hold_tree.lock().unwrap() = Some(gate.clone());
    let release = async {
        until(&env.held).await;
        gate.notify_one();
    };
    let (a, b, ()) = tokio::join!(skills.request_data(&mods), skills.request_data(&mods), release);
    a.unwrap();
    b.unwrap();
    assert_eq!(env.take(), lines(&["build1", "tree def:0:m1", "pendingIcons", "main<-def:0:m1"]));
}

#[tokio::test]
async fn a_handle_dropped_while_a_request_runs_does_not_make_the_request_wait_for_itself() {
    let w = world("skills-dropped");
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    skills.request_data(&mods()).await.unwrap();
    skills.select("sub", 1, None, &mods()).await.unwrap();
    env.take();
    env.set(|model| model.drop_on_set_info = true);
    let again = mods();
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), skills.request_data(&again));
    request.await.expect("the request finishes").unwrap();
    assert_eq!(env.take(), lines(&["setInfo sub:1"]), "nothing is built or shown from inside the request");
    assert_eq!(signature_of(&w), None);
    // the next request builds as usual
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(signature_of(&w).as_deref(), Some("m2"));
}

/// The order of Electron's `skillsAreReady` and `techTreesAreReady` handlers.
#[test]
fn a_tree_window_that_listens_gets_the_start_up_facts_and_the_skills_window_its_view_options() {
    let w = world("skills-startup");
    set_field(&w, "moddersPrefix", "me_".into());
    set_field(&w, "currentLanguage", "fr".into());
    let sent = |target: WindowTarget| {
        let before = w.recorder.0.lock().unwrap().len();
        w.state.send_tree_window_startup(target);
        let events = w.recorder.0.lock().unwrap();
        events[before..]
            .iter()
            .filter(|(name, _, _)| name.starts_with("window:"))
            .map(|(name, channel, payload)| format!("{name} {channel} {payload}"))
            .collect::<Vec<_>>()
    };
    let skills = sent(WindowTarget::Skills);
    assert_eq!(skills.len(), 5, "{skills:?}");
    assert_eq!(
        skills[..4],
        lines(&[
            r#"window:skills setStartArgs ["-nogpu","x"]"#,
            "window:skills setCurrentLanguage \"fr\"",
            "window:skills setIsFeaturesForModdersEnabled false",
            "window:skills setModdersPrefix \"me_\"",
        ])
    );
    assert!(skills[4].starts_with("window:skills setSkillsViewOptions {"), "{}", skills[4]);
    let options: serde_json::Value = serde_json::from_str(skills[4].split_once("Options ").unwrap().1).unwrap();
    assert_eq!(options.as_object().unwrap().len(), 8, "{options}");
    assert!(options.as_object().unwrap().values().all(Value::is_boolean), "{options}");
    let tech = sent(WindowTarget::TechTrees);
    assert_eq!(tech.len(), 4, "{tech:?}");
    assert!(tech.iter().all(|line| line.starts_with("window:tech_trees ")));
}

#[tokio::test]
async fn a_game_switch_and_a_new_language_make_the_next_request_build() {
    let w = world("skills-reset");
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    skills.request_data(&mods()).await.unwrap();
    w.state.feature.close_handles();
    assert_eq!(signature_of(&w), None, "a game switch drops the handle");
    assert!(!skills.show_cached(&mods()).await.unwrap());
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(signature_of(&w).as_deref(), Some("m2"));
    set_field(&w, "currentLanguage", "fr".into());
    assert!(!skills.show_cached(&mods()).await.unwrap(), "another language is another model");
    skills.request_data(&mods()).await.unwrap();
    assert_eq!(signature_of(&w).as_deref(), Some("m3"));
    skills.request_data(&[a_mod("a.pack", 2.0)]).await.unwrap();
    assert_eq!(signature_of(&w).as_deref(), Some("m4"), "a changed mod is another model");
}

#[tokio::test]
async fn technology_is_reset_by_game_language_english_option_and_saves() {
    let w = world("tech-reset");
    let env = FakeEnv::new(&w);
    let tech = Tech { state: &w.state, env: &env };
    let sets = || tech.node_sets(&[]);
    assert_eq!(sets().await.unwrap(), r#"["t1"]"#);
    assert_eq!(sets().await.unwrap(), r#"["t1"]"#);
    w.state.feature.close_handles();
    assert!(w.state.feature.tech.current().is_none(), "a game switch drops the handle");
    assert_eq!(sets().await.unwrap(), r#"["t2"]"#);
    set_field(&w, "currentLanguage", "fr".into());
    assert!(w.state.feature.tech.current().is_none(), "the language drops the handle");
    assert_eq!(sets().await.unwrap(), r#"["t3"]"#);
    set_field(&w, "isUsingEnglishLocalizations", Json::Bool(true));
    assert!(w.state.feature.tech.current().is_none(), "the English option drops the handle");
    assert_eq!(sets().await.unwrap(), r#"["t4"]"#);
    tech.invalidate();
    assert!(w.state.feature.tech.current().is_none(), "a save drops the handle");
    assert_eq!(sets().await.unwrap(), r#"["t5"]"#);
    // a model the backend lost is rebuilt once
    env.take();
    env.set(|model| model.lost = true);
    assert_eq!(sets().await.unwrap(), r#"["t6"]"#);
    assert_eq!(env.take(), lines(&["tech_node_sets!gone", "tech build6", "nodeSets t6"]));
    assert_eq!(tech.model_key(&[]).await.unwrap().as_deref(), Some("t6:0"));
    // without a data folder there is nothing to answer with
    set_game(&w.state, "wh2", "", &[], Some("en"), false);
    assert_eq!(sets().await.unwrap(), "[]");
    assert_eq!(tech.model_key(&[]).await.unwrap(), None);
}

#[tokio::test]
async fn a_technology_save_reads_one_model_and_retries_once() {
    let w = world("tech-save");
    let env = FakeEnv::new(&w);
    let tech = Tech { state: &w.state, env: &env };
    let seen = Mutex::new(Vec::new());
    let gone = AtomicBool::new(true);
    let saved = tech
        .save(&[], |signature| {
            seen.lock().unwrap().push(signature.clone());
            // no build can take the turn while the save reads
            let turn_free = w.state.feature.tech.try_turn();
            let lost = gone.swap(false, Ordering::SeqCst);
            async move {
                assert!(!turn_free, "the build turn is held");
                if lost {
                    return Err(CommandError::new("TECH_MODEL_MISSING", "gone"));
                }
                Ok(signature)
            }
        })
        .await
        .unwrap();
    assert_eq!(saved.as_deref(), Some("t2"));
    assert_eq!(*seen.lock().unwrap(), ["t1", "t2"]);
    gone.store(true, Ordering::SeqCst);
    let failed = tech.save(&[], |_| async { Err::<(), _>(CommandError::new("TECH_MODEL_STALE", "gone")) }).await;
    assert_eq!(failed.unwrap_err().code, "TECH_MODEL_STALE", "only one retry");
}

#[tokio::test]
async fn a_skills_save_reads_the_handle_model_or_none_and_holds_the_model_turn() {
    let w = world("skills-save");
    let env = FakeEnv::new(&w);
    let skills = Skills { state: &w.state, env: &env };
    let signature = skills.save(|signature| async move { (signature, false) }).await;
    assert_eq!(signature, None, "without a model the tree is saved from nothing");
    skills.request_data(&mods()).await.unwrap();
    env.take();
    let finished = AtomicBool::new(false);
    let gate = tokio::sync::Notify::new();
    let save = skills.save(|signature| {
        let (gate, finished) = (&gate, &finished);
        async move {
            gate.notified().await;
            finished.store(true, Ordering::SeqCst);
            (signature, false)
        }
    });
    let meanwhile = async {
        tokio::task::yield_now().await;
        let others = mods_of_another();
        let request = skills.request_data(&others);
        let release = async {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
            assert_eq!(signature_of(&w).as_deref(), Some("m1"), "no build replaces the model during a save");
            gate.notify_one();
        };
        let (request, ()) = tokio::join!(request, release);
        request.unwrap();
    };
    let (signature, ()) = tokio::join!(save, meanwhile);
    assert_eq!(signature.as_deref(), Some("m1"));
    assert_eq!(signature_of(&w).as_deref(), Some("m2"));
    // a save that finds the model gone drops the handle
    skills.save(|_| async { ((), true) }).await;
    assert_eq!(signature_of(&w), None);
}

fn mods_of_another() -> Vec<ModArg> {
    vec![a_mod("b.pack", 1.0)]
}

#[tokio::test]
async fn ancillary_details_carry_ability_tooltips_or_answer_without_them() {
    let w = world("skills-tooltips");
    let env = FakeEnv::new(&w);
    let ancillaries = super::ancillaries::Ancillaries { state: &w.state, env: &env };
    let ancillaries = &ancillaries;
    let detail = ancillaries.detail(mods(), "k", None).await;
    assert!(detail.ends_with(r#""abilityTooltips":{"e1":{"zed":1,"abc":2}}}}"#), "{detail}");
    assert!(env.take().iter().any(|line| line == r#"tooltips m1 ["e1"]"#));
    env.set(|model| model.fail_tooltips = true);
    let without = ancillaries.detail(mods(), "k", None).await;
    assert!(without.contains(r#""success":true"#) && !without.contains("abilityTooltips"), "{without}");
}
