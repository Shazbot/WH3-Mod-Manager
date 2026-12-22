//! The asset protocol's resolver (T3b): what a `whmm://<host>/<path>` request answers, for both shells.
//!
//! Hosts: `icon` (the icon registry), `unit-asset` (a Unit Viewer session's packs), `visuals-dds` (a Visuals session's
//! DDS as a PNG), `map-cache` (a content-addressed map image of the user data folder), `mod-thumbnail` (an image a mod
//! was built with) and `model-preview` (`[previewId, ...file]`: a file of a registered asset host export); every other
//! host is a 404. Statuses, mime types and `Cache-Control` strings are the ones the TypeScript resolver answered.
use std::path::PathBuf;
use std::sync::Arc;

use whmm_features::asset_url::{
    ICON_HOST, MAP_CACHE_HOST, MODEL_PREVIEW_HOST, MOD_THUMBNAIL_HOST, UNIT_ASSET_HOST, VISUALS_DDS_HOST,
};

use crate::app::AppApi;
use crate::visuals_session::unit_viewer_asset_inner;

/// The folder of the content-addressed map images inside the user data folder (the `esf_map` build writes it).
pub const ESF_MAP_IMAGE_DIR: &str = "esf-map-images";

/// The URL identifies the bytes, so what it addresses can never change under it.
const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
/// A Visuals hover is served for the session's packs, which can change under the same URL: not immutable.
const VISUALS_DDS_CACHE_CONTROL: &str = "public, max-age=31536000";
/// A thumbnail URL is a path and the file behind it is replaced when a mod updates: a minute at most.
const MOD_THUMBNAIL_CACHE_CONTROL: &str = "public, max-age=60";

/// The body of an answer: owned bytes, or bytes the icon registry shares.
#[derive(Debug, Clone)]
pub enum Body {
    Owned(Vec<u8>),
    Shared(Arc<[u8]>),
}

impl Body {
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Body::Owned(bytes) => bytes,
            Body::Shared(bytes) => bytes,
        }
    }

    pub fn into_vec(self) -> Vec<u8> {
        match self {
            Body::Owned(bytes) => bytes,
            Body::Shared(bytes) => bytes.to_vec(),
        }
    }
}

/// What a request resolves to.
#[derive(Debug, Clone)]
pub enum AssetReply {
    /// 200 with the bytes.
    Bytes { body: Body, mime: String, cache_control: &'static str },
    /// 200 with a file the shell reads (Electron streams it; Tauri has no streaming and reads it whole).
    File { path: PathBuf, mime: &'static str, cache_control: &'static str },
    /// 404, no body.
    NotFound,
    /// 500, no body; the message is for the log.
    Failed(String),
}

fn bytes(body: Vec<u8>, mime: &str, cache_control: &'static str) -> AssetReply {
    AssetReply::Bytes { body: Body::Owned(body), mime: mime.to_owned(), cache_control }
}

/// `resolveEsfMapCachedImage`: the file of a map image, for a lower case sha256 and one of the two image names.
pub fn map_cache_file(user_data_dir: &str, content_hash: &str, image_name: &str) -> Option<PathBuf> {
    let hash_ok = content_hash.len() == 64 && content_hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !hash_ok || !matches!(image_name, "background" | "background-text") {
        return None;
    }
    Some(PathBuf::from(user_data_dir).join(ESF_MAP_IMAGE_DIR).join(format!("{content_hash}.png")))
}

/// Strips the `.png` suffix of an image name, ignoring case (`replace(/\.png$/i, "")`).
fn strip_png(name: &str) -> &str {
    let cut = name.len().saturating_sub(4);
    if name.len() >= 4 && name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".png") {
        &name[..cut]
    } else {
        name
    }
}

impl AppApi<'_> {
    /// Resolves one asset request: the host, its decoded path segments and the raw query string.
    pub async fn serve_asset(&self, host: &str, segments: &[String], query: Option<&str>) -> AssetReply {
        let segment = |index: usize| segments.get(index).map(String::as_str).unwrap_or("");
        match host {
            MODEL_PREVIEW_HOST => {
                let Some((preview_id, rest)) = segments.split_first().filter(|(id, _)| !id.is_empty()) else {
                    return AssetReply::NotFound;
                };
                let read = self.backend.shared.asset_host_manager.preview_read(preview_id, rest).await;
                match read.mime_type.filter(|_| read.status == 200) {
                    Some(mime) => bytes(read.bytes, mime, IMMUTABLE_CACHE_CONTROL),
                    None => AssetReply::NotFound,
                }
            }
            ICON_HOST => match self.state().feature.icons.get(segment(1)) {
                Some(entry) => AssetReply::Bytes {
                    body: Body::Shared(entry.bytes.clone()),
                    mime: entry.mime.clone(),
                    cache_control: IMMUTABLE_CACHE_CONTROL,
                },
                None => AssetReply::NotFound,
            },
            UNIT_ASSET_HOST => {
                let (session_id, path) = (segment(0), segment(1));
                if session_id.is_empty() || path.is_empty() {
                    return AssetReply::NotFound;
                }
                match unit_viewer_asset_inner(self.backend, session_id, path).await {
                    Ok(Some((body, mime))) => bytes(body, mime, IMMUTABLE_CACHE_CONTROL),
                    Ok(None) => AssetReply::NotFound,
                    Err(error) => AssetReply::Failed(error.message),
                }
            }
            VISUALS_DDS_HOST => {
                let (session_id, path) = (segment(0), segment(1));
                if session_id.is_empty() || path.is_empty() {
                    return AssetReply::NotFound;
                }
                let pack = query.and_then(|query| query_param(query, "pack")).filter(|pack| !pack.is_empty());
                let preview = self.backend.shared.visuals_dds.get(self.backend, session_id, path, pack.as_deref()).await;
                match preview {
                    Some(png) => bytes(png.as_ref().clone(), "image/png", VISUALS_DDS_CACHE_CONTROL),
                    None => AssetReply::NotFound,
                }
            }
            MAP_CACHE_HOST => {
                let (hash, name) = (segment(0), strip_png(segment(1)));
                if hash.is_empty() || name.is_empty() {
                    return AssetReply::NotFound;
                }
                let Some(user_data) = self.state().read(|inner| inner.facts.as_ref().map(|facts| facts.user_data_dir.clone())) else {
                    return AssetReply::NotFound;
                };
                let Some(path) = map_cache_file(&user_data, hash, name) else { return AssetReply::NotFound };
                let probe = path.clone();
                match self.backend.spawn_cpu(move || std::fs::metadata(probe).is_ok_and(|meta| meta.is_file())).await {
                    Ok(true) => AssetReply::File { path, mime: "image/png", cache_control: IMMUTABLE_CACHE_CONTROL },
                    Ok(false) => AssetReply::NotFound,
                    Err(error) => AssetReply::Failed(error.message),
                }
            }
            MOD_THUMBNAIL_HOST => {
                let path = segment(0).to_owned();
                // Rust keeps the list of the thumbnails mods were built with and decides what may be served.
                let Some(mime) = self.mod_thumbnail_mime(&path) else { return AssetReply::NotFound };
                match self.backend.spawn_cpu(move || std::fs::read(path)).await {
                    Ok(Ok(body)) => bytes(body, mime, MOD_THUMBNAIL_CACHE_CONTROL),
                    // Registered when the mod was built, gone by the time it was asked for.
                    Ok(Err(_)) => AssetReply::NotFound,
                    Err(error) => AssetReply::Failed(error.message),
                }
            }
            _ => AssetReply::NotFound,
        }
    }

    /// `registerIconAssets`: adds the icons (path, bytes, mime type) and returns the new generation.
    pub fn register_icons(&self, icons: Vec<(String, Vec<u8>, String)>) -> u32 {
        self.state().feature.icons.register(icons)
    }

    /// `clearIconAssets`: drops every icon and returns the new generation.
    pub fn clear_icons(&self) -> u32 {
        self.state().feature.icons.clear()
    }

    /// The registered icon of a path (any spelling): its bytes and mime type.
    pub fn icon_asset(&self, path: &str) -> Option<(Arc<[u8]>, String)> {
        self.state().feature.icons.get(path).map(|entry| (entry.bytes.clone(), entry.mime.clone()))
    }

    /// The current icon generation (the one the last `register` or `clear` returned).
    pub fn icon_generation(&self) -> u32 {
        self.state().feature.icons.generation()
    }
}

/// `new URLSearchParams(query).get(name)`: the first value, `+` as a space, percent escapes decoded (a malformed one stays
/// as written, invalid UTF-8 becomes U+FFFD).
pub fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (form_decode(key) == name).then(|| form_decode(value))
    })
}

fn form_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' => {
                let escaped = text.get(index + 1..index + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok());
                if let Some(byte) = escaped {
                    out.push(byte);
                    index += 2;
                } else {
                    out.push(b'%');
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
