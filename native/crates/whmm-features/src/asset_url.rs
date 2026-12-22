//! The asset URLs Rust builds (`src/assetUrls.ts` is the renderer's twin; `test/fixtures/assetUrlVectors.json` pins both).
//!
//! Electron serves `whmm://<host>/<path>`; the Tauri shell sets the base once at start to [`SHELL_BASE`] (the system web
//! view's form of the `whmm` protocol), and the URL becomes `<base>/<host>/<path>`. The base is process-wide (set once by the shell
//! from `PlatformFacts.asset_url_base`); every builder has a `_with` variant that takes the base explicitly, which is what the
//! tests use, so no test depends on the global.
use std::sync::OnceLock;

pub const ASSET_SCHEME: &str = "whmm";
pub const ICON_HOST: &str = "icon";
pub const UNIT_ASSET_HOST: &str = "unit-asset";
pub const VISUALS_DDS_HOST: &str = "visuals-dds";
pub const MAP_CACHE_HOST: &str = "map-cache";
pub const MOD_THUMBNAIL_HOST: &str = "mod-thumbnail";
/// Files of an asset host export (`[previewId, ...file]`); the URLs are built by the asset host manager.
pub const MODEL_PREVIEW_HOST: &str = "model-preview";

/// Where the Tauri shell's `whmm` protocol is reached: WebView2 maps a custom scheme to `http://<scheme>.localhost`,
/// WebKitGTK keeps the scheme. The one definition of the address: the shell also hands it to its pages.
pub const SHELL_BASE: &str = if cfg!(windows) { "http://whmm.localhost" } else { "whmm://localhost" };

static BASE: OnceLock<String> = OnceLock::new();

/// Sets the process-wide base ([`SHELL_BASE`] in Tauri). The first non-empty call wins; an empty base keeps the
/// `whmm://` form. Returns whether this call set it.
pub fn set_base(base: &str) -> bool {
    let base = base.trim_end_matches('/');
    !base.is_empty() && BASE.set(base.to_owned()).is_ok()
}

/// The process-wide base; empty means `whmm://<host>/<path>`.
pub fn base() -> &'static str {
    BASE.get().map(String::as_str).unwrap_or("")
}

/// `encodeURIComponent`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `normalizeAssetPath`: the lower cased `\`-separated form pack files are compared in.
pub fn normalize_asset_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// `assetUrl(host, path)` for a base.
pub fn asset_url_with(base: &str, host: &str, path: &str) -> String {
    if base.is_empty() {
        format!("{ASSET_SCHEME}://{host}/{path}")
    } else {
        format!("{base}/{host}/{path}")
    }
}

/// `iconAssetUrl(generation, iconPath)`.
pub fn icon_asset_url_with(base: &str, generation: u32, icon_path: &str) -> String {
    asset_url_with(base, ICON_HOST, &format!("{generation}/{}", encode_uri_component(&normalize_asset_path(icon_path))))
}

pub fn icon_asset_url(generation: u32, icon_path: &str) -> String {
    icon_asset_url_with(base(), generation, icon_path)
}

/// `unitAssetUrl(sessionId, assetPath)`.
pub fn unit_asset_url_with(base: &str, session_id: &str, asset_path: &str) -> String {
    asset_url_with(
        base,
        UNIT_ASSET_HOST,
        &format!("{}/{}", encode_uri_component(session_id), encode_uri_component(&normalize_asset_path(asset_path))),
    )
}

pub fn unit_asset_url(session_id: &str, asset_path: &str) -> String {
    unit_asset_url_with(base(), session_id, asset_path)
}

/// `visualsDdsPreviewUrl(sessionId, assetPath, preferredPackPath?)`.
pub fn visuals_dds_url_with(base: &str, session_id: &str, asset_path: &str, preferred_pack_path: Option<&str>) -> String {
    let query = match preferred_pack_path {
        Some(pack) if !pack.is_empty() => format!("?pack={}", encode_uri_component(pack)),
        _ => String::new(),
    };
    asset_url_with(
        base,
        VISUALS_DDS_HOST,
        &format!("{}/{}{query}", encode_uri_component(session_id), encode_uri_component(&normalize_asset_path(asset_path))),
    )
}

pub fn visuals_dds_url(session_id: &str, asset_path: &str, preferred_pack_path: Option<&str>) -> String {
    visuals_dds_url_with(base(), session_id, asset_path, preferred_pack_path)
}

/// `mapCacheImageUrl(contentHash, imageName)`.
pub fn map_cache_url_with(base: &str, content_hash: &str, image_name: &str) -> String {
    asset_url_with(base, MAP_CACHE_HOST, &format!("{}/{}.png", encode_uri_component(content_hash), encode_uri_component(image_name)))
}

pub fn map_cache_url(content_hash: &str, image_name: &str) -> String {
    map_cache_url_with(base(), content_hash, image_name)
}

/// `modThumbnailUrl(imgPath)`.
pub fn mod_thumbnail_url_with(base: &str, img_path: &str) -> String {
    asset_url_with(base, MOD_THUMBNAIL_HOST, &encode_uri_component(img_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAURI: &str = "http://whmm.localhost";

    #[test]
    fn urls_follow_the_base_and_encode_like_encode_uri_component() {
        assert_eq!(icon_asset_url_with("", 3, "UI\\Campaign UI\\skills\\a b.png"), "whmm://icon/3/ui%5Ccampaign%20ui%5Cskills%5Ca%20b.png");
        assert_eq!(icon_asset_url_with("", 0, "ui/é(1)!.png"), "whmm://icon/0/ui%5C%C3%A9(1)!.png");
        assert_eq!(icon_asset_url_with(TAURI, 3, "ui/a.png"), "http://whmm.localhost/icon/3/ui%5Ca.png");
        assert_eq!(unit_asset_url_with("", "uv 1", "UI/A.png"), "whmm://unit-asset/uv%201/ui%5Ca.png");
        assert_eq!(unit_asset_url_with(TAURI, "uv 1", "UI/A.png"), "http://whmm.localhost/unit-asset/uv%201/ui%5Ca.png");
        assert_eq!(map_cache_url_with("", &"a".repeat(64), "background-text"), format!("whmm://map-cache/{}/background-text.png", "a".repeat(64)));
        assert_eq!(map_cache_url_with(TAURI, "h", "background"), "http://whmm.localhost/map-cache/h/background.png");
        assert_eq!(mod_thumbnail_url_with(TAURI, "K:\\a b\\t.png"), "http://whmm.localhost/mod-thumbnail/K%3A%5Ca%20b%5Ct.png");
    }

    #[test]
    fn a_visuals_dds_url_carries_the_pack_only_when_there_is_one() {
        assert_eq!(visuals_dds_url_with("", "s1", "Variants/A B.dds", None), "whmm://visuals-dds/s1/variants%5Ca%20b.dds");
        assert_eq!(visuals_dds_url_with("", "s1", "a.dds", Some("")), "whmm://visuals-dds/s1/a.dds");
        assert_eq!(
            visuals_dds_url_with(TAURI, "visuals_a b", "a.dds", Some("C:\\mods\\m.pack")),
            "http://whmm.localhost/visuals-dds/visuals_a%20b/a.dds?pack=C%3A%5Cmods%5Cm.pack"
        );
    }

    #[test]
    fn the_default_base_is_the_whmm_scheme() {
        // No test of this crate sets the process-wide base (`tests/asset_url_base.rs` does, in its own process).
        assert_eq!(base(), "");
        assert_eq!(icon_asset_url(1, "ui\\a.png"), "whmm://icon/1/ui%5Ca.png");
    }
}
