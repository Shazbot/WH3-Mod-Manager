use std::sync::Arc;
use whmm_backend::{Backend, NullSink};

#[tokio::test]
async fn viewer_ready_retains_tabs_until_the_window_closes() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();

    assert!(!app.viewer_open_pack("viewer", "first.pack").ready);
    assert!(!app.viewer_open_pack("viewer", "second.pack").ready);
    app.viewer_open_pack("viewer", "first.pack");

    let ready = app.viewer_ready("viewer");
    assert!(ready.ready);
    assert_eq!(ready.open_pack_paths, ["first.pack", "second.pack"]);
    assert_eq!(ready.active_pack_path.as_deref(), Some("first.pack"));
    assert_eq!(app.viewer_ready("viewer"), ready);

    let closed = app.viewer_close_pack("viewer", "first.pack").await.unwrap();
    assert_eq!(closed.open_pack_paths, ["second.pack"]);
    assert_eq!(closed.active_pack_path.as_deref(), Some("second.pack"));

    app.viewer_window_closed("viewer");
    let reopened = app.viewer_open_pack("viewer", "third.pack");
    assert!(!reopened.ready);
    assert_eq!(reopened.open_pack_paths, ["third.pack"]);
}

#[test]
fn a_new_page_is_told_the_active_tab_last() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();
    for path in ["first.pack", "second.pack", "third.pack", "first.pack"] {
        app.viewer_open_pack("viewer", path);
    }
    assert!(app.viewer_has_pack("viewer", "second.pack"));
    assert!(!app.viewer_has_pack("viewer", "fourth.pack"));
    assert_eq!(app.viewer_ready("viewer").replay_order(), ["second.pack", "third.pack", "first.pack"]);
    // Without a data folder a bare name stays as it is; a path is never rewritten.
    assert_eq!(app.viewer_pack_path("db.pack"), "db.pack");
    assert_eq!(app.viewer_pack_path("memory://flow"), "memory://flow");
}

#[test]
fn each_viewer_window_has_its_own_tabs() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();
    app.viewer_open_pack("viewer", "shared.pack");
    app.viewer_open_pack("viewer-1", "own.pack");
    app.viewer_set_opened_for("viewer-1", "own.pack");
    app.viewer_open_pack("viewer-1", "extra.pack");

    assert_eq!(app.viewer_ready("viewer").open_pack_paths, ["shared.pack"]);
    assert_eq!(app.viewer_ready("viewer-1").open_pack_paths, ["own.pack", "extra.pack"]);
    // Only the pack a window was opened for finds it, not one it merely has as a further tab.
    assert_eq!(app.viewer_window_for("own.pack").as_deref(), Some("viewer-1"));
    assert_eq!(app.viewer_window_for("extra.pack"), None);
    assert_eq!(app.viewer_window_for("shared.pack"), None);

    app.viewer_window_closed("viewer-1");
    assert_eq!(app.viewer_window_for("own.pack"), None);
    assert!(app.viewer_has_pack("viewer", "shared.pack"));
}

#[tokio::test]
async fn staged_edits_stay_until_the_last_window_closes_the_pack() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();
    let folder = std::env::temp_dir().join(format!("whmm-viewer-session-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("mod.pack").to_string_lossy().into_owned();
    let _ = std::fs::remove_file(&path);
    app.viewer_create_empty_pack_text(path.clone(), "wh3".into()).await.unwrap();
    app.viewer_open_pack("viewer", &path);
    app.viewer_open_pack("viewer-1", &path);
    let operations = serde_json::json!([{"kind": "upsertText", "name": "script\\a.lua", "text": "staged"}]);
    app.viewer_stage_text(path.clone(), "wh3".into(), String::new(), operations, false).await.unwrap();

    app.viewer_close_pack("viewer", &path).await.unwrap();
    assert!(app.viewer_staging_text(path.clone()).await.unwrap().contains("a.lua"));
    app.viewer_close_pack("viewer-1", &path).await.unwrap();
    assert!(!app.viewer_staging_text(path.clone()).await.unwrap().contains("a.lua"));
    std::fs::remove_dir_all(folder).unwrap();
}
