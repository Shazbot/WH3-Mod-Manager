use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use whmm_core::json::Json;

use super::*;
use crate::app::state::test_support::{facts, temp_dir, Recorder};
use crate::events::EventSink;

fn js(value: serde_json::Value) -> JsValue {
    JsValue::from_json(value)
}

fn captured(data_folder: &str, user_data: &str) -> Captured {
    Captured {
        game: "wh3".into(),
        data_folder: data_folder.into(),
        vanilla_pack_names: vec!["data.pack".into(), "missing.pack".into()],
        user_data_dir: user_data.into(),
        schema_dir: "schema".into(),
    }
}

#[test]
fn enabled_mods_are_sanitized_like_the_typescript() {
    let mods = js(json!([
        { "name": "a.pack", "path": "C:\\a.pack", "isEnabled": true },
        { "name": "b.pack", "path": "C:\\b.pack", "loadOrder": 2 },
        { "name": "c.pack", "path": "C:\\c.pack", "loadOrder": null },
        { "name": "d.pack", "path": "C:\\d.pack", "loadOrder": -1 },
        { "name": "e.pack", "path": "C:\\e.pack", "loadOrder": 1.5 },
        { "name": "f.pack", "path": "C:\\f.pack", "loadOrder": "1" },
        { "name": "g.pack" },
        { "path": "C:\\h.pack" },
        null,
        "text"
    ]));
    let kept = sanitize_enabled_mods(&mods);
    let names: Vec<&str> = kept.iter().filter_map(|mod_| mod_.get("name").and_then(Json::as_str)).collect();
    assert_eq!(names, ["a.pack", "b.pack", "c.pack"]);
    assert!(sanitize_enabled_mods(&js(json!({ "name": "a", "path": "b" }))).is_empty());
}

#[test]
fn the_snapshot_lists_existing_vanilla_packs_below_the_mods() {
    let dir = temp_dir("asset-host");
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("data.pack"), b"x").unwrap();
    let data = data.to_string_lossy().into_owned();
    let user = dir.to_string_lossy().into_owned();
    let vanilla = node_join(&[&data, "data.pack"]);
    let mods = sanitize_enabled_mods(&js(json!([{ "name": "m.pack", "path": "C:\\mods\\m.pack" }])));

    let snapshot = build_snapshot(&captured(&data, &user), &mods);
    assert_eq!(snapshot.pack_paths, Some(vec![vanilla, "C:\\mods\\m.pack".to_string()]));
    assert!(snapshot.pack_paths_error.is_none());
    assert_eq!(snapshot.output_root, node_join(&[&user, "model-previews"]));
    assert_eq!(snapshot.vanilla_pack_files_cache_path, Some(node_join(&[&user, "vanilla-pack-files-cache.bin"])));

    let empty = build_snapshot(&captured("", &user), &mods);
    assert!(empty.pack_paths.is_none());
    let error = empty.pack_paths_error.unwrap();
    assert_eq!((error.code.as_str(), error.message.as_str()), ("MissingVanillaPacks", NO_VANILLA_PACKS));
}

#[test]
fn the_executable_is_resolved_like_the_typescript() {
    let dir = temp_dir("asset-host");
    let root = dir.join("app");
    let resources = dir.join("resources");
    let configured = dir.join("configured.exe");
    fs::write(&configured, b"x").unwrap();
    let configured = configured.to_string_lossy().into_owned();
    let mut shell = facts(&dir);
    shell.resources_dir = resources.to_string_lossy().into_owned();

    // Development: the override first, then the staged resources, the repository and asset editor copies; the error
    // lists them.
    let found = resolve_executable(&shell, Some(format!("  {configured}  ")), &root).unwrap();
    assert_eq!(found, PathBuf::from(&configured));
    let error = resolve_executable(&shell, None, &root).unwrap_err();
    assert!(error.starts_with("WH3AssetHost.exe was not found. Provide tools/WH3AssetHost/WH3AssetHost.exe or set WH3_ASSET_HOST_PATH. Checked: "), "{error}");
    let listed: Vec<&str> = error.split("Checked: ").nth(1).unwrap().split(" | ").collect();
    let repository = root.to_string_lossy().into_owned();
    assert_eq!(listed.len(), 6, "{error}");
    assert_eq!(listed[0], node_join(&[&shell.resources_dir, "WH3AssetHost", "WH3AssetHost.exe"]));
    assert_eq!(listed[1], node_join(&[&repository, "tools", "WH3AssetHost", "WH3AssetHost.exe"]));
    assert_eq!(
        listed[2],
        node_join(&[&repository, "..", "assedFork", "Tools", "WH3AssetHost", "bin", "Debug", "net10.0-windows", "WH3AssetHost.exe"])
    );
    assert!(listed[5].ends_with("publish\\WH3AssetHost.exe") || listed[5].ends_with("publish/WH3AssetHost.exe"), "{error}");

    // Packaged: only the bundled host, whatever the override says.
    shell.is_packaged = true;
    let bundled = node_join(&[&shell.resources_dir, "WH3AssetHost", "WH3AssetHost.exe"]);
    let error = resolve_executable(&shell, Some(configured), Path::new("unused")).unwrap_err();
    assert_eq!(error, format!("Bundled WH3AssetHost.exe was not found at '{bundled}'."));
    fs::create_dir_all(Path::new(&bundled).parent().unwrap()).unwrap();
    fs::write(&bundled, b"x").unwrap();
    assert_eq!(resolve_executable(&shell, None, Path::new("unused")).unwrap(), PathBuf::from(&bundled));

    // Development looks at the staged resources too.
    shell.is_packaged = false;
    assert_eq!(resolve_executable(&shell, None, &root).unwrap(), PathBuf::from(&bundled));
}

#[test]
fn only_packs_in_data_or_modding_are_added_to_the_list() {
    let data = if cfg!(windows) { "C:\\Game\\data" } else { "/game/data" };
    let join = |parts: &[&str]| node_join(parts);
    assert!(is_managed_pack(&join(&[data, "a.pack"]), data));
    assert!(is_managed_pack(&join(&[&data.to_uppercase(), "modding", "a.pack"]), data));
    assert!(!is_managed_pack(&join(&[data, "modding", "deeper", "a.pack"]), data));
    assert!(!is_managed_pack(&join(&[data, "..", "a.pack"]), data));
}

fn state(recorder: &Arc<Recorder>, dir: &Path) -> Arc<AppState> {
    let sink: Arc<dyn EventSink> = recorder.clone();
    let state = Arc::new(AppState::new(sink));
    state.init(facts(dir)).unwrap();
    state
}

#[test]
fn notices_go_to_the_main_window_and_an_unheard_decision_is_cancelled() {
    let recorder = Arc::new(Recorder::default());
    let dir = temp_dir("asset-host");
    let state = state(&recorder, &dir);
    let request = r#"{"requestId":"d1","decision":{"skeletonName":"s"}}"#;

    // No renderer yet: nothing is sent (and without a runtime or manager there is nothing to cancel).
    route_event(&state, None, "asset_host_decision_request", request);
    assert!(recorder.0.lock().unwrap().iter().all(|event| !event.1.starts_with("wh3AssetHost")));

    state.send_api_exists().unwrap();
    recorder.0.lock().unwrap().clear();
    route_event(&state, None, "asset_host_decision_request", request);
    route_event(&state, None, "asset_host_decision_cancelled", r#"{"requestId":"d1"}"#);
    route_event(&state, None, "asset_host_reset", "{}");
    route_event(&state, None, "asset_host_pid", r#"{"pid":1}"#);
    let sent: Vec<(String, String)> = recorder.0.lock().unwrap().iter().map(|event| (event.1.clone(), event.2.clone())).collect();
    assert_eq!(
        sent,
        [
            ("wh3AssetHostDecisionRequest".to_string(), r#"{"skeletonName":"s"}"#.to_string()),
            ("wh3AssetHostDecisionCancelled".to_string(), r#"{"requestId":"d1"}"#.to_string()),
            ("wh3AssetHostReset".to_string(), "null".to_string()),
        ]
    );
}
