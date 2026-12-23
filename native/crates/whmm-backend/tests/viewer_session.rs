use std::sync::Arc;
use whmm_backend::{Backend, NullSink};

#[test]
fn viewer_ready_retains_tabs_until_the_window_closes() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();

    assert!(!app.viewer_open_pack("first.pack").ready);
    assert!(!app.viewer_open_pack("second.pack").ready);
    app.viewer_open_pack("first.pack");

    let ready = app.viewer_ready();
    assert!(ready.ready);
    assert_eq!(ready.open_pack_paths, ["first.pack", "second.pack"]);
    assert_eq!(ready.active_pack_path.as_deref(), Some("first.pack"));
    assert_eq!(app.viewer_ready(), ready);

    let closed = app.viewer_close_pack("first.pack");
    assert_eq!(closed.open_pack_paths, ["second.pack"]);
    assert_eq!(closed.active_pack_path.as_deref(), Some("second.pack"));

    app.viewer_window_closed();
    let reopened = app.viewer_open_pack("third.pack");
    assert!(!reopened.ready);
    assert_eq!(reopened.open_pack_paths, ["third.pack"]);
}

#[test]
fn a_new_page_is_told_the_active_tab_last() {
    let backend = Backend::new("test", Arc::new(NullSink));
    let app = backend.app();
    for path in ["first.pack", "second.pack", "third.pack", "first.pack"] {
        app.viewer_open_pack(path);
    }
    assert!(app.viewer_has_pack("second.pack"));
    assert!(!app.viewer_has_pack("fourth.pack"));
    assert_eq!(app.viewer_ready().replay_order(), ["second.pack", "third.pack", "first.pack"]);
    // Without a data folder a bare name stays as it is; a path is never rewritten.
    assert_eq!(app.viewer_pack_path("db.pack"), "db.pack");
    assert_eq!(app.viewer_pack_path("memory://flow"), "memory://flow");
}
