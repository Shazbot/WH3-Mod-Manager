//! The latest GitHub release: the update check, and the download of its Windows zip.
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use reqwest::{Client, Method, StatusCode, Url, redirect::Policy};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use specta::Type;

use crate::error::CommandError;
use crate::http_lookup::{Cancel, request_body};

const RELEASE_URL: &str = "https://api.github.com/repos/Shazbot/WH3-Mod-Manager/releases/latest";
const DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 5;
/// The one place the release URL comes from in a test build of the app (T10e).
#[cfg(feature = "update-test-endpoint")]
const TEST_ENDPOINT_VARIABLE: &str = "WHMM_UPDATE_TEST_RELEASE_URL";

/// Where the release is read from and which download addresses are accepted.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    pub(crate) release_url: String,
    /// Also allow plain http on 127.0.0.1 (the fake release server).
    #[cfg(any(test, feature = "update-test-endpoint"))]
    pub(crate) loopback: bool,
}

impl Default for Endpoint {
    fn default() -> Self {
        #[cfg(feature = "update-test-endpoint")]
        if let Ok(release_url) = std::env::var(TEST_ENDPOINT_VARIABLE) {
            return Endpoint {
                release_url,
                loopback: true,
            };
        }
        Endpoint {
            release_url: RELEASE_URL.to_owned(),
            #[cfg(any(test, feature = "update-test-endpoint"))]
            loopback: false,
        }
    }
}

impl Endpoint {
    /// Whether a download (or a redirect of one) may go to `url`.
    pub(crate) fn allows(&self, url: &Url) -> bool {
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        #[cfg(any(test, feature = "update-test-endpoint"))]
        if self.loopback && url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
            return true;
        }
        url.scheme() == "https"
            && url.port().is_none()
            && url.host_str().is_some_and(|host| DOWNLOAD_HOSTS.contains(&host))
    }
}

/// What the renderer gets from `getUpdateData`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateData {
    pub update_exists: bool,
    #[serde(rename = "downloadURL", skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(rename = "releaseNotesURL", skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
}

/// The zip of a newer release, with what the release JSON says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asset {
    pub(crate) url: String,
    pub(crate) size: Option<u64>,
    pub(crate) sha256: Option<String>,
}

fn parse_version(raw: &str) -> Option<Version> {
    Version::parse(raw.trim().strip_prefix('v').unwrap_or(raw.trim())).ok()
}

fn invalid_response(message: &str) -> CommandError {
    CommandError::new("HTTP_RESPONSE_INVALID", message)
}

/// Reads the release JSON. Only a zip named for `platform` counts.
pub(crate) fn select_update(
    bytes: &[u8],
    current_version: &str,
    platform: &str,
) -> Result<(AppUpdateData, Option<Asset>), CommandError> {
    let current = parse_version(current_version)
        .ok_or_else(|| CommandError::invalid_args("Current application version is invalid"))?;
    let release: Value =
        serde_json::from_slice(bytes).map_err(|e| CommandError::new("HTTP_JSON_INVALID", e.to_string()))?;
    let none = (AppUpdateData::default(), None);
    let Some(tag_value) = release.get("tag_name").filter(|tag| !tag.is_null()) else {
        return Ok(none);
    };
    let tag = tag_value
        .as_str()
        .ok_or_else(|| invalid_response("GitHub release tag is invalid"))?;
    if tag.trim().is_empty() {
        return Ok(none);
    }
    let version = parse_version(tag).ok_or_else(|| invalid_response("GitHub release tag is not a valid version"))?;
    if version.cmp_precedence(&current).is_le() {
        return Ok(none);
    }
    let assets = match release.get("assets") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(assets)) => assets.as_slice(),
        _ => return Err(invalid_response("GitHub release assets are invalid")),
    };
    let names: &[&str] = match platform {
        "win32" => &["windows", "window", "win32", "win64"],
        "darwin" => &["darwin", "mac", "osx"],
        _ => &["linux"],
    };
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let asset = assets
        .iter()
        .rev()
        .find(|asset| {
            let name = text(asset, "name").unwrap_or_default().to_ascii_lowercase();
            let is_zip = name.ends_with(".zip")
                || matches!(
                    text(asset, "content_type").as_deref(),
                    Some("application/x-zip-compressed" | "application/zip")
                );
            is_zip && name.split(['-', '_', '.']).any(|part| names.contains(&part))
        })
        .and_then(|asset| {
            Some(Asset {
                url: text(asset, "browser_download_url")?,
                size: asset.get("size").and_then(Value::as_u64),
                sha256: text(asset, "digest")
                    .and_then(|digest| digest.strip_prefix("sha256:").map(str::to_ascii_lowercase)),
            })
        });
    Ok((
        AppUpdateData {
            update_exists: asset.is_some(),
            download_url: asset.as_ref().map(|asset| asset.url.clone()),
            release_notes_url: text(&release, "html_url"),
        },
        asset,
    ))
}

pub(crate) async fn fetch_update(
    ctx: &impl Cancel,
    endpoint: &Endpoint,
    current_version: &str,
    platform: &str,
) -> Result<(AppUpdateData, Option<Asset>), CommandError> {
    let url = Url::parse(&endpoint.release_url).map_err(|e| CommandError::new("HTTP_URL_INVALID", e.to_string()))?;
    let (status, bytes) = request_body(ctx, Method::GET, url, None, 4 * 1024 * 1024, Duration::from_secs(15)).await?;
    if status == StatusCode::NOT_FOUND {
        return Ok((AppUpdateData::default(), None));
    }
    if !status.is_success() {
        return Err(CommandError::new(
            "HTTP_STATUS",
            format!("GitHub returned HTTP {status}"),
        ));
    }
    select_update(&bytes, current_version, platform)
}

/// The error and its causes: reqwest's own text leaves out what a redirect policy said.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

/// Streams `asset` into `target`. There is no total timeout: `stall` limits each wait for the next piece.
/// Status, size and digest are checked.
pub(crate) async fn download(
    ctx: &impl Cancel,
    endpoint: &Endpoint,
    asset: &Asset,
    target: &Path,
    max_bytes: u64,
    stall: Duration,
) -> Result<(), String> {
    let url = Url::parse(&asset.url).map_err(|e| e.to_string())?;
    if !endpoint.allows(&url) {
        return Err(format!("The download address is not allowed: {url}"));
    }
    let size = asset.size.ok_or("The release does not say how large the download is")?;
    if size > max_bytes {
        return Err(format!("The download is too large ({size} bytes)"));
    }
    let redirects = endpoint.clone();
    let client = Client::builder()
        .user_agent(concat!("WH3-Mod-Manager/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .redirect(Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if !redirects.allows(attempt.url()) {
                let message = format!("redirect to a forbidden address: {}", attempt.url());
                attempt.error(message)
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| chain(&e))?;
    let stalled = || "The download stalled".to_owned();
    let request = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send();
    let mut response = tokio::select! {
        _ = ctx.cancelled() => return Err("The update was cancelled".to_owned()),
        response = tokio::time::timeout(stall, request) => response.map_err(|_| stalled())?.map_err(|e| chain(&e))?,
    };
    if response.status() != StatusCode::OK {
        return Err(format!("The download failed with HTTP {}", response.status()));
    }
    let content_length = response.content_length();
    let mut file = std::fs::File::create(target).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut received = 0u64;
    loop {
        let chunk = tokio::select! {
            _ = ctx.cancelled() => return Err("The update was cancelled".to_owned()),
            chunk = tokio::time::timeout(stall, response.chunk()) => chunk.map_err(|_| stalled())?.map_err(|e| chain(&e))?,
        };
        let Some(chunk) = chunk else { break };
        received += chunk.len() as u64;
        if received > size {
            return Err(format!("The download is larger than the release says ({size} bytes)"));
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(|e| e.to_string())?;
    }
    file.flush().map_err(|e| e.to_string())?;
    if received != size || content_length.is_some_and(|length| length != received) {
        return Err(format!("The download is incomplete: {received} of {size} bytes"));
    }
    if let Some(expected) = &asset.sha256 {
        let actual: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if actual != *expected {
            return Err("The download does not match the checksum of the release".to_owned());
        }
    }
    Ok(())
}
