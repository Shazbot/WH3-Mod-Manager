//! The asset resolver and the icon registry (T3b): what each host answers (statuses, mime types and `Cache-Control`
//! strings are the TypeScript resolver's), the registry's generation rules, the map image checks and the URL entries of
//! both shells. The Unit Viewer and Visuals hosts are tested beside their sessions (`visuals_session/*tests.rs`).
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use super::assets::{map_cache_file, query_param, AssetReply, ESF_MAP_IMAGE_DIR};
use crate::app::asset_url::{serve_path, serve_url};
use crate::app::state::test_support::{facts, temp_dir};
use crate::{Backend, NullSink};

const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

async fn backend_in(dir: &Path) -> Backend {
    let backend = Backend::new("t", Arc::new(NullSink));
    backend.app().state_init(facts(dir)).unwrap();
    backend
}

fn segments(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn icons(entries: &[(&str, &[u8], &str)]) -> Vec<(String, Vec<u8>, String)> {
    entries.iter().map(|(path, bytes, mime)| ((*path).to_owned(), bytes.to_vec(), (*mime).to_owned())).collect()
}

#[track_caller]
fn expect_bytes(reply: AssetReply) -> (Vec<u8>, String, &'static str) {
    match reply {
        AssetReply::Bytes { body, mime, cache_control } => (body.into_vec(), mime, cache_control),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_icon_host_serves_the_registry_by_path_and_ignores_the_generation() {
    let dir = temp_dir("assets-icon");
    let b = backend_in(&dir).await;
    let api = b.app();
    assert_eq!(api.register_icons(icons(&[("UI/Campaign UI/Skills/A.PNG", b"one", "image/png"), ("ui\\x.jpg", b"jpg", "image/jpeg")])), 1);
    // the URL carries the generation as a cache buster only: any generation, any spelling of the path
    for generation in ["1", "0", "99"] {
        let reply = api.serve_asset("icon", &segments(&[generation, "ui\\campaign ui\\skills\\a.png"]), None).await;
        assert_eq!(expect_bytes(reply), (b"one".to_vec(), "image/png".to_owned(), IMMUTABLE));
    }
    assert_eq!(expect_bytes(api.serve_asset("icon", &segments(&["1", "UI/X.JPG"]), None).await).1, "image/jpeg");
    // misses are 404, a missing path segment too
    assert!(matches!(api.serve_asset("icon", &segments(&["1", "ui\\none.png"]), None).await, AssetReply::NotFound));
    assert!(matches!(api.serve_asset("icon", &segments(&["1"]), None).await, AssetReply::NotFound));
    assert!(matches!(api.serve_asset("icon", &segments(&[]), None).await, AssetReply::NotFound));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_registry_generation_rules() {
    let dir = temp_dir("assets-generation");
    let b = backend_in(&dir).await;
    let api = b.app();
    assert_eq!(api.icon_generation(), 0);
    assert_eq!(api.register_icons(icons(&[("a.png", b"first", "image/png")])), 1);
    // last write wins, and an empty registration still moves the generation (as `registerIconAssets({})` did)
    assert_eq!(api.register_icons(icons(&[("A.PNG", b"second", "image/gif"), ("b.png", b"b", "image/png")])), 2);
    assert_eq!(api.register_icons(Vec::new()), 3);
    let (bytes, mime) = api.icon_asset("a.png").unwrap();
    assert_eq!((&bytes[..], mime.as_str()), (&b"second"[..], "image/gif"));
    // clear drops everything and bumps; what was registered before is a 404 afterwards
    assert_eq!(api.clear_icons(), 4);
    assert!(api.icon_asset("a.png").is_none() && api.icon_asset("b.png").is_none());
    assert_eq!(api.icon_generation(), 4);
    assert_eq!(api.register_icons(icons(&[("a.png", b"third", "image/png")])), 5);
    assert_eq!(&api.icon_asset("a.png").unwrap().0[..], b"third");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_map_image_file_needs_a_lower_case_sha256_and_one_of_two_names() {
    let file = map_cache_file("C:\\ud", HASH, "background").unwrap();
    assert_eq!(file, PathBuf::from("C:\\ud").join(ESF_MAP_IMAGE_DIR).join(format!("{HASH}.png")));
    assert_eq!(map_cache_file("C:\\ud", HASH, "background-text").unwrap(), file);
    for (hash, name) in [
        (HASH, "other"),
        (HASH, "Background"),
        (HASH, ""),
        (&HASH.to_uppercase(), "background"),
        (&HASH[1..], "background"),
        ("../../secret", "background"),
        (&format!("{}g", &HASH[1..]), "background"),
        (&format!("{HASH}0"), "background"),
    ] {
        assert!(map_cache_file("C:\\ud", hash, name).is_none(), "{hash} {name}");
    }
}

#[tokio::test]
async fn the_map_cache_host_names_the_file_without_reading_it_and_404s_the_rest() {
    let dir = temp_dir("assets-map");
    let b = backend_in(&dir).await;
    let images = dir.join(ESF_MAP_IMAGE_DIR);
    std::fs::create_dir_all(&images).unwrap();
    // a ~100 MB image (a sparse file where the file system allows it): the reply names the file, nothing is read
    let big = std::fs::File::create(images.join(format!("{HASH}.png"))).unwrap();
    big.set_len(100 * 1024 * 1024).unwrap();
    drop(big);
    let api = b.app();
    let mut served = 0;
    for name in ["background.png", "background-text.png", "background.PNG", "background"] {
        match api.serve_asset("map-cache", &segments(&[HASH, name]), None).await {
            AssetReply::File { path, mime, cache_control } => {
                assert_eq!((mime, cache_control), ("image/png", IMMUTABLE));
                assert_eq!(path, images.join(format!("{HASH}.png")));
                assert_eq!(std::fs::metadata(&path).unwrap().len(), 100 * 1024 * 1024);
                served += 1;
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(served, 4);
    // a hash with no file, a bad hash or name, an upper case hash, a path trick, a missing piece
    let other_hash = "b".repeat(64);
    for parts in [
        vec![other_hash.as_str(), "background.png"],
        vec![HASH, "other.png"],
        vec![HASH, ".png"],
        vec![HASH, "BACKGROUND.png"],
        vec!["../../secret", "background.png"],
        vec![HASH],
        vec![],
    ] {
        assert!(matches!(api.serve_asset("map-cache", &segments(&parts), None).await, AssetReply::NotFound), "{parts:?}");
    }
    assert!(matches!(api.serve_asset("map-cache", &segments(&[&HASH.to_uppercase(), "background.png"]), None).await, AssetReply::NotFound));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_mod_thumbnail_host_serves_only_what_a_mod_was_built_with_and_only_images() {
    let dir = temp_dir("assets-thumb");
    let b = backend_in(&dir).await;
    let (png, jpg, txt, gone) = (dir.join("t.png"), dir.join("t.JPG"), dir.join("t.txt"), dir.join("gone.png"));
    std::fs::write(&png, b"png").unwrap();
    std::fs::write(&jpg, b"jpg").unwrap();
    std::fs::write(&txt, b"txt").unwrap();
    let unregistered = dir.join("other.png");
    std::fs::write(&unregistered, b"x").unwrap();
    b.shared.app.txn(|tx| {
        for path in [&png, &jpg, &txt, &gone] {
            tx.inner.mod_thumbnails.insert(path.to_string_lossy().into_owned());
        }
    });
    let serve = |path: &Path| {
        let segments = segments(&[&path.to_string_lossy()]);
        let api = b.app();
        async move { api.serve_asset("mod-thumbnail", &segments, None).await }
    };
    assert_eq!(expect_bytes(serve(&png).await), (b"png".to_vec(), "image/png".to_owned(), "public, max-age=60"));
    assert_eq!(expect_bytes(serve(&jpg).await), (b"jpg".to_vec(), "image/jpeg".to_owned(), "public, max-age=60"));
    // not an image, registered but gone, never registered, blank: 404
    for path in [txt.as_path(), gone.as_path(), unregistered.as_path(), Path::new("")] {
        assert!(matches!(serve(path).await, AssetReply::NotFound), "{path:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn other_hosts_and_the_preview_host_are_404() {
    let dir = temp_dir("assets-other");
    let b = backend_in(&dir).await;
    let api = b.app();
    for host in ["model-preview", "icons", "", "ICON", "whmm"] {
        assert!(matches!(api.serve_asset(host, &segments(&["a", "b"]), None).await, AssetReply::NotFound), "{host:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn both_shells_reach_the_resolver_and_a_bad_escape_is_a_404() {
    let dir = temp_dir("assets-urls");
    let b = backend_in(&dir).await;
    let api = b.app();
    api.register_icons(icons(&[("ui\\campaign ui\\a b.png", b"icon", "image/png")]));
    // Electron: `whmm://<host>/<generation>/<encoded path>`; the host is lower cased as a standard scheme does
    let electron = expect_bytes(serve_url(&api, "whmm://ICON/3/ui%5Ccampaign%20ui%5Ca%20b.png").await);
    assert_eq!(electron, (b"icon".to_vec(), "image/png".to_owned(), IMMUTABLE));
    // Tauri: `http://whmm.localhost/<host>/...`, the request path and its query
    let tauri = expect_bytes(serve_path(&api, "/icon/3/ui%5Ccampaign%20ui%5Ca%20b.png", None).await);
    assert_eq!(tauri, electron);
    // accepted difference (design 10 Q6): a malformed escape was a 500 in Electron, it is a 404 now
    assert!(matches!(serve_url(&api, "whmm://icon/3/%E0%A4%A").await, AssetReply::NotFound));
    assert!(matches!(serve_path(&api, "/icon/3/%FF", None).await, AssetReply::NotFound));
    assert!(matches!(serve_url(&api, "https://icon/3/a").await, AssetReply::NotFound));
    assert!(matches!(serve_path(&api, "/", None).await, AssetReply::NotFound));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn query_strings_are_read_like_url_search_params() {
    assert_eq!(query_param("pack=C%3A%5Cmods%5Cx+y.pack", "pack").as_deref(), Some("C:\\mods\\x y.pack"));
    assert_eq!(query_param("a=1&pack=%E2%82%AC&pack=second", "pack").as_deref(), Some("€"), "the first value");
    assert_eq!(query_param("pack", "pack").as_deref(), Some(""));
    assert_eq!(query_param("pack=", "pack").as_deref(), Some(""));
    assert_eq!(query_param("x=1", "pack"), None);
    assert_eq!(query_param("", "pack"), None);
    // malformed escapes stay as written (URLSearchParams does not throw), invalid UTF-8 becomes U+FFFD
    assert_eq!(query_param("pack=100%&x", "pack").as_deref(), Some("100%"));
    assert_eq!(query_param("pack=%FFa", "pack").as_deref(), Some("\u{FFFD}a"));
    assert_eq!(query_param("p%61ck=v", "pack").as_deref(), Some("v"));
}

async fn serve_command(b: &Backend, url: &str) -> (Value, Vec<Vec<u8>>) {
    let (json, buffers) = b.call_with_buffers("app_asset_serve", &json!({ "url": url }).to_string(), Vec::new(), None).await.unwrap();
    (serde_json::from_str(&json).unwrap(), buffers)
}

#[tokio::test]
async fn the_serve_command_answers_status_headers_and_the_body_or_a_file() {
    let dir = temp_dir("assets-command");
    let b = backend_in(&dir).await;
    let images = dir.join(ESF_MAP_IMAGE_DIR);
    std::fs::create_dir_all(&images).unwrap();
    std::fs::write(images.join(format!("{HASH}.png")), b"map").unwrap();
    b.app().register_icons(icons(&[("ui\\a.png", b"icon", "image/png")]));

    let (answer, buffers) = serve_command(&b, "whmm://icon/1/ui%5Ca.png").await;
    assert_eq!(answer, json!({"status": 200, "mime": "image/png", "cacheControl": IMMUTABLE}));
    assert_eq!(buffers, vec![b"icon".to_vec()]);
    let (answer, buffers) = serve_command(&b, &format!("whmm://map-cache/{HASH}/background.png")).await;
    assert_eq!(
        answer,
        json!({"status": 200, "mime": "image/png", "cacheControl": IMMUTABLE, "filePath": images.join(format!("{HASH}.png")).to_string_lossy()})
    );
    assert!(buffers.is_empty(), "a file is streamed by the shell, not copied");
    for url in ["whmm://icon/1/ui%5Cmissing.png", "whmm://icon/1/%FF", "whmm://model-preview/x/model.glb", "nonsense"] {
        let (answer, buffers) = serve_command(&b, url).await;
        assert_eq!((answer, buffers.len()), (json!({"status": 404}), 0), "{url}");
    }
    // a plain call of a buffer command is refused
    assert!(b.call("app_asset_serve", &json!({"url": "whmm://icon/1/a"}).to_string(), None).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_register_and_clear_commands_move_the_generation() {
    let dir = temp_dir("assets-register");
    let b = backend_in(&dir).await;
    let args = json!({"icons": [{"path": "UI/A.png", "mimeType": "image/png"}, {"path": "ui\\b.jpg", "mimeType": "image/jpeg"}]}).to_string();
    let (answer, returned) = b.call_with_buffers("app_icons_register", &args, vec![b"aa".to_vec(), b"bb".to_vec()], None).await.unwrap();
    assert_eq!((answer.as_str(), returned.len()), (r#"{"generation":1}"#, 0));
    assert_eq!(&b.app().icon_asset("ui\\a.png").unwrap().0[..], b"aa");
    assert_eq!(b.app().icon_asset("ui\\b.jpg").unwrap().1, "image/jpeg");
    // one attachment per entry
    let error = b.call_with_buffers("app_icons_register", &args, vec![b"aa".to_vec()], None).await.unwrap_err();
    assert!(error.message.contains("2 icons but 1 attachments"), "{}", error.message);
    assert_eq!(b.app().icon_generation(), 1, "a refused registration changes nothing");
    assert_eq!(b.call("app_icons_clear", "{}", None).await.unwrap(), r#"{"generation":2}"#);
    assert!(b.app().icon_asset("ui\\a.png").is_none());
    let _ = std::fs::remove_dir_all(dir);
}
