//! The asset URLs of the renderer (`src/assetUrls.ts`) as the Rust side sees them. Electron serves
//! `whmm://<host>/<path>`; the Tauri shell registers the `whmm` protocol ([`SHELL_BASE`]), which WebView2 reaches as
//! `http://whmm.localhost/<host>/<path>`, so the host is the first path segment. Both shells serve a request through
//! [`serve_url`] (Electron) or [`serve_path`] (Tauri), which parse it and ask the resolver in `feature::assets`.
/// The asset address of the Tauri shell, for `whmm-tauri`.
pub use whmm_features::asset_url::SHELL_BASE;
use super::feature::assets::AssetReply;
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

/// A request split into its host, decoded path segments and raw query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAssetUrl {
    pub host: String,
    pub segments: Vec<String>,
    pub query: Option<String>,
}

/// Cuts `#fragment` and `?query` off a path.
fn split_query(path_and_query: &str) -> (&str, Option<String>) {
    let without_fragment = path_and_query.split('#').next().unwrap_or("");
    match without_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query.to_owned())),
        None => (without_fragment, None),
    }
}

/// Splits `/<host>/<segment>/...` (the path of a Tauri request) into the host and its decoded segments. A malformed
/// percent escape in a segment makes the request unparseable (a 404).
pub fn parse_tauri_path(path: &str, query: Option<&str>) -> Option<ParsedAssetUrl> {
    let (path, _) = split_query(path);
    let mut parts = path.strip_prefix('/')?.split('/');
    let host = parts.next().filter(|host| !host.is_empty())?.to_owned();
    let segments = parts.map(percent_decode).collect::<Option<Vec<_>>>()?;
    Some(ParsedAssetUrl { host, segments, query: query.map(str::to_owned) })
}

/// Splits `whmm://<host>/<segment>/...?query` (an Electron URL) the same way. The host is lower cased, as a standard
/// scheme does.
pub fn parse_electron_url(url: &str) -> Option<ParsedAssetUrl> {
    let rest = url.strip_prefix("whmm://")?;
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(host_end);
    let (path, query) = split_query(tail);
    let path = path.strip_prefix('/').unwrap_or(path);
    let segments = path.split('/').map(percent_decode).collect::<Option<Vec<_>>>()?;
    Some(ParsedAssetUrl { host: host.to_lowercase(), segments, query })
}

/// Serves an Electron URL. `None` parses as a 404.
pub async fn serve_url(app: &AppApi<'_>, url: &str) -> AssetReply {
    match parse_electron_url(url) {
        Some(parsed) => serve_parsed(app, url, parsed).await,
        None => unparseable(url.starts_with("whmm://model-preview/")),
    }
}

/// A preview URL with a malformed escape was a 500 (`decodeURIComponent` threw); every other host answers 404.
fn unparseable(model_preview: bool) -> AssetReply {
    if model_preview {
        log::error!("Failed to serve asset: URI malformed");
        AssetReply::Failed("URI malformed".into())
    } else {
        AssetReply::NotFound
    }
}

/// Serves a Tauri request (`uri.path()` and `uri.query()`).
pub async fn serve_path(app: &AppApi<'_>, path: &str, query: Option<&str>) -> AssetReply {
    match parse_tauri_path(path, query) {
        Some(parsed) => serve_parsed(app, path, parsed).await,
        None => unparseable(path.starts_with("/model-preview/")),
    }
}

async fn serve_parsed(app: &AppApi<'_>, what: &str, parsed: ParsedAssetUrl) -> AssetReply {
    let reply = app.serve_asset(&parsed.host, &parsed.segments, parsed.query.as_deref()).await;
    if let AssetReply::Failed(message) = &reply {
        log::error!("Failed to serve asset: {what} {message}");
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Vector {
        host: String,
        segments: Vec<String>,
        #[serde(default)]
        query: Option<String>,
        electron: String,
        tauri: String,
        #[serde(rename = "tauriLinux")]
        tauri_linux: String,
    }

    #[derive(serde::Deserialize)]
    struct Vectors {
        vectors: Vec<Vector>,
    }

    fn vectors() -> Vec<Vector> {
        let text = include_str!("../../../../../test/fixtures/assetUrlVectors.json");
        let vectors: Vectors = serde_json::from_str(text).unwrap();
        assert!(!vectors.vectors.is_empty());
        vectors.vectors
    }

    /// The URLs `assetUrls.ts` builds (`test/assetUrls.node.test.ts` checks them) parse to the same host, segments and query.
    #[test]
    fn both_url_forms_parse_to_the_shared_vectors() {
        for vector in vectors() {
            let want = ParsedAssetUrl { host: vector.host.clone(), segments: vector.segments.clone(), query: vector.query.clone() };
            assert_eq!(parse_electron_url(&vector.electron).unwrap(), want, "{}", vector.electron);
            for (base, url) in [("http://whmm.localhost", &vector.tauri), ("whmm://localhost", &vector.tauri_linux)] {
                let path_and_query = url.strip_prefix(base).unwrap();
                let (path, query) = match path_and_query.split_once('?') {
                    Some((path, query)) => (path, Some(query)),
                    None => (path_and_query, None),
                };
                assert_eq!(parse_tauri_path(path, query).unwrap(), want, "{url}");
            }
        }
    }

    /// The Rust builders produce the vectors in both bases (the same file `test/assetUrls.node.test.ts` pins).
    #[test]
    fn the_rust_builders_produce_the_shared_vectors_in_every_base() {
        use whmm_features::asset_url::*;
        for vector in vectors() {
            let bases = [("", &vector.electron), ("http://whmm.localhost", &vector.tauri), ("whmm://localhost", &vector.tauri_linux)];
            for (base, want) in bases {
                let built = match vector.host.as_str() {
                    "icon" => icon_asset_url_with(base, vector.segments[0].parse().unwrap(), &vector.segments[1]),
                    "unit-asset" => unit_asset_url_with(base, &vector.segments[0], &vector.segments[1]),
                    "visuals-dds" => {
                        let pack = vector.query.as_deref().map(|q| crate::app::feature::assets::query_param(q, "pack").unwrap());
                        visuals_dds_url_with(base, &vector.segments[0], &vector.segments[1], pack.as_deref())
                    }
                    "map-cache" => map_cache_url_with(base, &vector.segments[0], vector.segments[1].trim_end_matches(".png")),
                    "mod-thumbnail" => mod_thumbnail_url_with(base, &vector.segments[0]),
                    other => panic!("{other}"),
                };
                assert_eq!(&built, want);
            }
        }
    }

    #[test]
    fn malformed_requests_do_not_parse() {
        assert!(parse_tauri_path("mod-thumbnail/x", None).is_none());
        assert!(parse_tauri_path("/", None).is_none());
        // Accepted difference (design 10 Q6): a malformed percent escape answers 404 (Electron answered 500).
        assert!(parse_tauri_path("/mod-thumbnail/%FF", None).is_none());
        assert!(parse_tauri_path("/mod-thumbnail/%4", None).is_none());
        assert!(parse_electron_url("http://x/y").is_none());
        assert!(parse_electron_url("whmm://icon/3/%E0%A4%A").is_none());
    }

    #[test]
    fn the_electron_host_is_lower_cased_and_the_query_and_fragment_are_cut_off() {
        let parsed = parse_electron_url("whmm://ICON/3/a.png#x").unwrap();
        assert_eq!((parsed.host.as_str(), parsed.segments.as_slice(), parsed.query), ("icon", &["3".to_owned(), "a.png".to_owned()][..], None));
        let parsed = parse_electron_url("whmm://visuals-dds?pack=a").unwrap();
        assert_eq!((parsed.host.as_str(), parsed.query.as_deref()), ("visuals-dds", Some("pack=a")));
        assert_eq!(parse_electron_url("whmm://icon").unwrap().segments, [""]);
    }
}
