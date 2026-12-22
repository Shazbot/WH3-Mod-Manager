//! The app orchestration (`app/asset_host.rs`) through a real `Backend`: the state capture, the in-process vanilla cache
//! warmup, the pack list the host receives and the mod list notice, with the scripted fake host.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use whmm_core::json::Json;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_pack_sorted, PackType};

use super::fake::{FakeLauncher, World};
use crate::app::folders::node_join;
use crate::app::state::test_support::{facts, temp_dir, Recorder};
use crate::asset_host_manager::JsValue;
use crate::backend::Backend;
use crate::events::EventSink;

struct App {
    backend: Backend,
    recorder: Arc<Recorder>,
    world: Arc<World>,
    user: String,
    data: String,
}

fn app(tag: &str) -> App {
    let app = app_without_renderer(tag, vec![]);
    app.backend.shared.app.send_api_exists().unwrap();
    app
}

/// The main window has not said hello yet.
fn app_without_renderer(tag: &str, export_replies: Vec<Value>) -> App {
    let dir = temp_dir(tag);
    let recorder = Arc::new(Recorder::default());
    let sink: Arc<dyn EventSink> = recorder.clone();
    let backend = Backend::new("test", sink);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    write_pack_sorted(&data.join("data.pack").to_string_lossy(), PackGame::Wh3, Vec::new(), &[], PackType::Mod).unwrap();
    let resources = dir.join("resources");
    std::fs::create_dir_all(resources.join("WH3AssetHost")).unwrap();
    std::fs::write(resources.join("WH3AssetHost").join("WH3AssetHost.exe"), b"fake").unwrap();
    let mut shell = facts(&dir);
    shell.resources_dir = resources.to_string_lossy().into_owned();
    shell.is_packaged = true;
    backend.shared.app.init(shell).unwrap();
    let data = data.to_string_lossy().into_owned();
    backend.shared.app.txn(|tx| {
        let mut folders = whmm_core::json::JsonObject::new();
        folders.insert("dataFolder", data.as_str().into());
        let mut games = whmm_core::json::JsonObject::new();
        games.insert("wh3", Json::Obj(folders));
        tx.set("gamesToGameFolderPaths", Json::Obj(games));
        tx.set("currentGame", "wh3".into());
        tx.inner.all_vanilla_pack_names = vec!["data.pack".into()];
    });
    let world = World::with_script(HashMap::from([("exportModel".to_string(), export_replies)]), None);
    *backend.shared.asset_host_manager.inner.launcher.lock().unwrap() = Arc::new(FakeLauncher { world: world.clone() });
    App { backend, recorder, world, user: dir.to_string_lossy().into_owned(), data }
}

fn js(value: Value) -> JsValue {
    JsValue::from_json(value)
}

impl App {
    fn host_call(&self, command: &str) -> Value {
        let calls = self.world.host_calls.lock().unwrap();
        calls.iter().find(|call| call["command"] == command).cloned().unwrap_or(Value::Null)
    }

    fn sent(&self, channel: &str) -> Vec<String> {
        self.recorder.0.lock().unwrap().iter().filter(|event| event.1 == channel).map(|event| event.2.clone()).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_warms_the_cache_and_an_export_sends_the_sorted_packs() {
    let app = app("asset-host-app");
    let api = app.backend.app();
    let started = api.asset_host_start(api.asset_host_ordinal()).await.unwrap();
    assert_eq!(started.error, None);
    assert!(started.success);
    assert!(std::path::Path::new(&node_join(&[&app.user, "vanilla-pack-files-cache.bin"])).exists(), "warmed in process");

    let ordinal = api.asset_host_ordinal();
    let catalog = api
        .asset_host_animation_catalog(crate::app::asset_host::AssetHostCatalogRequest {
            ordinal,
            asset_path: js(json!("  unit.variantmeshdefinition ")),
            mods: js(json!([
                { "name": "z.pack", "path": "C:\\mods\\z.pack" },
                { "name": "a.pack", "path": "C:\\mods\\a.pack" },
            ])),
        })
        .await
        .unwrap();
    if cfg!(windows) {
        assert_eq!(catalog.0["success"], true, "{}", catalog.0);
        let initialize = app.host_call("initialize")["args"][0].clone();
        assert_eq!(
            initialize["packPaths"],
            json!([node_join(&[&app.data, "data.pack"]), "C:\\mods\\a.pack", "C:\\mods\\z.pack"])
        );
        assert_eq!(initialize["outputRoot"], node_join(&[&app.user, "model-previews"]));
        assert_eq!(initialize["vanillaPackFilesCachePath"], node_join(&[&app.user, "vanilla-pack-files-cache.bin"]));
        assert_eq!(app.host_call("getAnimationCatalog")["args"][0]["assetPath"], "unit.variantmeshdefinition");
    }

    // A call that fails its own checks answers at once and does not stall the calls behind it.
    let ordinal = api.asset_host_ordinal();
    let refused = api
        .asset_host_animation_catalog(crate::app::asset_host::AssetHostCatalogRequest {
            ordinal,
            asset_path: js(json!("   ")),
            mods: js(json!([])),
        })
        .await
        .unwrap();
    assert_eq!(refused.0["success"], false);
    let stop = app.backend.shared.asset_host_manager.stop(api.asset_host_ordinal());
    assert!(tokio::time::timeout(Duration::from_secs(1), stop).await.expect("the refused call used its ordinal").success);
    assert_eq!(app.sent("wh3AssetHostReset"), ["null"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_painted_pack_in_the_data_folder_is_added_enabled() {
    let app = app("asset-host-add");
    let pack = node_join(&[&app.data, "painted.pack"]);
    write_pack_sorted(&pack, PackGame::Wh3, Vec::new(), &[], PackType::Mod).unwrap();
    app.backend.app().add_painted_mod(node_join(&[&app.user, "elsewhere.pack"]), &app.data);
    app.backend.app().add_painted_mod(pack.clone(), &app.data);
    for _ in 0..200 {
        if !app.sent("addMod").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let added = app.sent("addMod");
    assert_eq!(added.len(), 1, "only the managed pack");
    let added: Value = serde_json::from_str(&added[0]).unwrap();
    assert_eq!((added["name"].as_str(), added["isEnabled"].as_bool()), (Some("painted.pack"), Some(true)));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_painter_export_refuses_a_vanilla_pack_of_the_captured_game() {
    let app = app("asset-host-painter");
    let api = app.backend.app();
    let result = api
        .asset_host_painter_export(
            crate::app::asset_host::AssetHostPainterRequest {
                ordinal: api.asset_host_ordinal(),
                asset_path: js(json!("variantmeshes\\unit.variantmeshdefinition")),
                mods: js(json!([])),
                variant_selections: js(json!([])),
                textures: js(json!([])),
                project_state: js(json!({
                    "activeLayerId": "layer1",
                    "layers": [{ "id": "layer1", "name": "Layer", "visible": true, "opacity": 1, "textures": [] }]
                })),
                target_pack_path: js(json!(node_join(&[&app.data, "DATA.pack"]))),
            },
            Vec::new(),
        )
        .await
        .unwrap();
    if cfg!(windows) {
        assert!(result.error.as_deref().is_some_and(|error| error.contains("is a vanilla game pack")), "{result:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_no_renderer_can_receive_is_cancelled() {
    let app = app_without_renderer("asset-host-decision", vec![json!({ "emitsDecision": { "requestId": "d1" } })]);
    let api = app.backend.app();
    assert!(api.asset_host_start(api.asset_host_ordinal()).await.unwrap().success);
    let export = api.asset_host_export_model(crate::app::asset_host::AssetHostModelRequest {
        ordinal: api.asset_host_ordinal(),
        asset_path: js(json!("unit.variantmeshdefinition")),
        mods: js(json!([])),
        animation_paths: js(json!([])),
        variant_selections: js(json!([])),
        dds_textures: js(json!(false)),
    });
    if cfg!(windows) {
        tokio::time::timeout(Duration::from_secs(10), export).await.expect("cancelled without an answer").unwrap();
        let frames = app.world.decision_frames.lock().unwrap().clone();
        assert_eq!(frames.iter().map(|frame| frame.2.as_str()).collect::<Vec<_>>(), ["cancelExport"]);
        assert!(app.sent("wh3AssetHostDecisionRequest").is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_are_served_by_the_asset_resolver_for_both_shells() {
    use crate::app::asset_url::{serve_path, serve_url};
    use crate::app::feature::assets::AssetReply;

    let app = app("asset-host-preview");
    let api = app.backend.app();
    let root = std::path::PathBuf::from(&app.user).join("preview");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("model.glb"), b"glb").unwrap();
    std::fs::write(root.join("sub").join("t a.png"), b"png").unwrap();
    std::fs::write(std::path::Path::new(&app.user).join("secret.txt"), b"no").unwrap();
    app.backend.shared.asset_host_manager.inner.register_preview("p 1", &root.join("model.glb").to_string_lossy());

    let ok = |reply: AssetReply| match reply {
        AssetReply::Bytes { body, mime, cache_control } => (body.into_vec(), mime, cache_control),
        other => panic!("expected bytes, got {other:?}"),
    };
    const IMMUTABLE: &str = "public, max-age=31536000, immutable";
    assert_eq!(
        ok(serve_url(&api, "whmm://model-preview/p%201/model.glb").await),
        (b"glb".to_vec(), "model/gltf-binary".to_string(), IMMUTABLE)
    );
    assert_eq!(ok(serve_path(&api, "/model-preview/p%201/sub/t%20a.png", None).await).1, "image/png");
    for url in [
        "whmm://model-preview/",
        "whmm://model-preview/p%201",
        "whmm://model-preview/p%201/",
        "whmm://model-preview/unknown/model.glb",
        "whmm://model-preview/p%201/..%2Fsecret.txt",
        "whmm://model-preview/p%201/%2E%2E/secret.txt",
        "whmm://model-preview/p%201/missing.glb",
    ] {
        assert!(matches!(serve_url(&api, url).await, AssetReply::NotFound), "{url}");
    }
    assert!(matches!(serve_url(&api, "whmm://model-preview/p%201/%zz").await, AssetReply::Failed(_)));

    app.backend.shared.asset_host_manager.release_preview(api.asset_host_ordinal(), &js(json!("p 1"))).await;
    assert!(matches!(serve_url(&api, "whmm://model-preview/p%201/model.glb").await, AssetReply::NotFound));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_save_dialog_rejects_while_other_failures_answer() {
    let app = app("asset-host-dialog");
    let api = app.backend.app();
    let request = |target: &str| crate::app::asset_host::AssetHostPainterRequest {
        ordinal: api.asset_host_ordinal(),
        asset_path: js(json!("variantmeshes\\unit.variantmeshdefinition")),
        mods: js(json!([])),
        variant_selections: js(json!([])),
        textures: js(json!([])),
        project_state: js(json!({
            "activeLayerId": "layer1",
            "layers": [{ "id": "layer1", "name": "Layer", "visible": true, "opacity": 1, "textures": [] }]
        })),
        target_pack_path: js(json!(target)),
    };
    if !cfg!(windows) {
        return;
    }
    let manager = app.backend.shared.asset_host_manager.clone();
    let recorder = app.recorder.clone();
    let dialog = tokio::spawn(async move {
        loop {
            let event = recorder.0.lock().unwrap().iter().find(|event| event.1 == "asset_host_painter_save_path_request").map(|event| event.2.clone());
            if let Some(event) = event {
                let event: Value = serde_json::from_str(&event).unwrap();
                let request_id = event["requestId"].as_str().unwrap().to_owned();
                let args = serde_json::from_value(json!({ "requestId": request_id, "error": "dialog unavailable" })).unwrap();
                manager.respond_painter_save_path(args);
                return event["defaultPath"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let error = api.asset_host_painter_export(request(""), Vec::new()).await.unwrap_err();
    assert_eq!((error.code.as_str(), error.message.as_str()), ("DialogError", "dialog unavailable"));
    assert!(dialog.await.unwrap().starts_with(&app.data), "the dialog opens in the captured game's data folder");
}
