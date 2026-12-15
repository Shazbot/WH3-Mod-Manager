//! The asset URLs of the renderer (`src/assetUrls.ts`) as the Rust side sees them. Electron serves
//! `whmm://<host>/<path>`; the Tauri shell registers the `whmm` protocol, which WebView2 reaches as
//! `http://whmm.localhost/<host>/<path>`, so the host is the first path segment. Both shells serve a request through
//! [`serve`]: the file asset hosts are the ones whose group is ported (the mod thumbnails in 1c).
use super::AppApi;

/// `decodeURIComponent` for one path segment; `None` when the escapes do not make UTF-8.
pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Splits `/<host>/<segment>/...` (the path of a Tauri request) into the host and its decoded segments.
pub fn parse_tauri_path(path: &str) -> Option<(String, Vec<String>)> {
    let mut parts = path.strip_prefix('/')?.split('/');
    let host = parts.next().filter(|host| !host.is_empty())?.to_owned();
    let segments = parts.map(percent_decode).collect::<Option<Vec<_>>>()?;
    Some((host, segments))
}

/// Splits `whmm://<host>/<segment>/...` (an Electron URL) the same way.
pub fn parse_electron_url(url: &str) -> Option<(String, Vec<String>)> {
    let rest = url.strip_prefix("whmm://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let segments = path.split('/').map(percent_decode).collect::<Option<Vec<_>>>()?;
    Some((host.to_owned(), segments))
}

/// What a request resolves to: the bytes, their mime type and the `Cache-Control` to answer with.
pub struct AssetResponse {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub cache_control: &'static str,
}

/// A thumbnail URL is a path, and the file behind it is replaced when a mod updates, so a minute is all it may be cached.
const MOD_THUMBNAIL_CACHE_CONTROL: &str = "public, max-age=60";

/// Serves a Tauri request path. `None` is a 404 (other hosts belong to groups that are not ported yet).
pub fn serve(app: &AppApi<'_>, request_path: &str) -> Option<AssetResponse> {
    let (host, segments) = parse_tauri_path(request_path)?;
    match host.as_str() {
        "mod-thumbnail" => {
            let (bytes, mime) = app.read_mod_thumbnail(segments.first().map(String::as_str).unwrap_or(""))?;
            Some(AssetResponse { bytes, mime, cache_control: MOD_THUMBNAIL_CACHE_CONTROL })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Vector {
        host: String,
        segments: Vec<String>,
        electron: String,
        tauri: String,
    }

    #[derive(serde::Deserialize)]
    struct Vectors {
        vectors: Vec<Vector>,
    }

    /// The URLs `assetUrls.ts` builds (`test/assetUrls.node.test.ts` checks them) parse to the same host and segments.
    #[test]
    fn both_url_forms_parse_to_the_shared_vectors() {
        let text = include_str!("../../../../../test/fixtures/assetUrlVectors.json");
        let vectors: Vectors = serde_json::from_str(text).unwrap();
        assert!(!vectors.vectors.is_empty());
        for vector in vectors.vectors {
            let electron = parse_electron_url(&vector.electron).unwrap();
            assert_eq!(electron, (vector.host.clone(), vector.segments.clone()), "{}", vector.electron);
            let path = vector.tauri.strip_prefix("http://whmm.localhost").unwrap();
            let tauri = parse_tauri_path(path).unwrap();
            assert_eq!(tauri, (vector.host, vector.segments), "{}", vector.tauri);
        }
    }

    #[test]
    fn malformed_requests_do_not_parse() {
        assert!(parse_tauri_path("mod-thumbnail/x").is_none());
        assert!(parse_tauri_path("/").is_none());
        assert!(parse_tauri_path("/mod-thumbnail/%FF").is_none());
        assert!(parse_electron_url("http://x/y").is_none());
    }
}
