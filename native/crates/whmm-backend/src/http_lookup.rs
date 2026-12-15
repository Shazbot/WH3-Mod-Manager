//! Bounded HTTPS lookups used only by main-process adapters.
use semver::Version;
use serde_json::Value;
use std::{sync::OnceLock, time::Duration};

use crate::collect_commands;
use crate::registry::Command;
use reqwest::{redirect::Policy, Client, Method, Url};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{backend::CommandContext, error::CommandError};

static CLIENT: OnceLock<Client> = OnceLock::new();

pub(crate) fn redirect_allowed(original: &Url, next: &Url, followed: usize) -> bool {
    followed < 5
        && original.scheme() == "https"
        && next.scheme() == "https"
        && original.origin() == next.origin()
        && next.username().is_empty()
        && next.password().is_none()
}

fn client() -> &'static Client {
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(concat!("WH3-Mod-Manager/", env!("CARGO_PKG_VERSION")))
            .redirect(Policy::custom(|attempt| {
                let Some(first) = attempt.previous().first() else {
                    return attempt.stop();
                };
                let next = attempt.url();
                if !redirect_allowed(first, next, attempt.previous().len().saturating_sub(1)) {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("HTTP client configuration")
    })
}

/// What can stop a request: a command's cancellation, or nothing (the app's own lookups).
pub(crate) trait Cancel {
    fn cancelled(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>;
}

impl Cancel for CommandContext {
    fn cancelled(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(CommandContext::cancelled(self))
    }
}

pub(crate) struct NeverCancel;

impl Cancel for NeverCancel {
    fn cancelled(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::pending())
    }
}

pub(crate) async fn request_body(
    ctx: &impl Cancel,
    method: Method,
    url: Url,
    form: Option<String>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(reqwest::StatusCode, Vec<u8>), CommandError> {
    let mut request = client()
        .request(method, url)
        .timeout(timeout)
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if let Some(form) = form {
        request = request
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form);
    }
    let response = tokio::select! {
        _ = ctx.cancelled() => return Err(CommandError::cancelled()),
        response = request.send() => response.map_err(http_error)?,
    };
    let status = response.status();
    if response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .is_some_and(|encoding| !encoding.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(CommandError::new(
            "HTTP_ENCODING_UNSUPPORTED",
            "HTTP server returned a compressed response despite requesting identity encoding",
        ));
    }
    let mut response = response;
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            _ = ctx.cancelled() => return Err(CommandError::cancelled()),
            chunk = response.chunk() => chunk.map_err(http_error)?,
        };
        let Some(chunk) = chunk else { break };
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(CommandError::new(
                "HTTP_BODY_TOO_LARGE",
                "HTTP response exceeded its size limit",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}

pub(crate) fn fixed_https(value: &str) -> Result<Url, CommandError> {
    let url = Url::parse(value).map_err(http_error)?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(CommandError::new(
            "HTTP_URL_INVALID",
            "Expected a fixed HTTPS endpoint",
        ));
    }
    Ok(url)
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamCollectionLookupArgs {
    pub collection_id: String,
    pub include_items: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamCollectionLookupResult {
    pub title: String,
    pub mod_ids: Vec<String>,
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn parse_collection_html(
    body: &[u8],
    include_items: bool,
) -> Result<SteamCollectionLookupResult, CommandError> {
    let html = Html::parse_document(&String::from_utf8_lossy(body));
    let title_selector = Selector::parse(".collectionHeaderContent .workshopItemTitle")
        .map_err(|error| CommandError::internal(error.to_string()))?;
    let item_selector = Selector::parse(".collectionItem")
        .map_err(|error| CommandError::internal(error.to_string()))?;
    let title = html
        .select(&title_selector)
        .flat_map(|node| node.text())
        .collect::<String>();
    let mut mod_ids = Vec::new();
    if include_items {
        for item in html.select(&item_selector) {
            let id = item.value().attr("id").unwrap_or_default();
            let Some(id) = id.strip_prefix("sharedfile_") else {
                return Err(CommandError::new(
                    "INVALID_COLLECTION_ITEM",
                    "Steam collection contains an invalid item id",
                ));
            };
            if !digits(id) {
                return Err(CommandError::new(
                    "INVALID_COLLECTION_ITEM",
                    "Steam collection contains an invalid item id",
                ));
            }
            mod_ids.push(id.to_owned());
        }
    }
    Ok(SteamCollectionLookupResult { title, mod_ids })
}

#[specta::specta]
pub async fn steam_collection_lookup(
    ctx: CommandContext,
    args: SteamCollectionLookupArgs,
) -> Result<SteamCollectionLookupResult, CommandError> {
    if !digits(&args.collection_id) {
        return Err(CommandError::invalid_args(
            "Steam collection id must contain decimal digits only",
        ));
    }
    let url = fixed_https(&format!(
        "https://steamcommunity.com/sharedfiles/filedetails/?id={}",
        args.collection_id
    ))?;
    let (status, body) = request_body(
        &ctx,
        Method::GET,
        url,
        None,
        8 * 1024 * 1024,
        Duration::from_secs(15),
    )
    .await?;
    if !status.is_success() {
        return Err(CommandError::new(
            "HTTP_STATUS",
            format!("Steam returned HTTP {status}"),
        ));
    }
    parse_collection_html(&body, args.include_items)
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![
        steam_collection_lookup,
        steam_legacy_pack_name,
        github_app_update_check,
        github_wh3_patch_history
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamLegacyPackNameArgs {
    pub workshop_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamLegacyPackNameResult {
    pub pack_name: String,
}

#[specta::specta]
pub async fn steam_legacy_pack_name(
    ctx: CommandContext,
    args: SteamLegacyPackNameArgs,
) -> Result<SteamLegacyPackNameResult, CommandError> {
    legacy_pack_name(&ctx, args).await
}

pub(crate) async fn legacy_pack_name(
    ctx: &impl Cancel,
    args: SteamLegacyPackNameArgs,
) -> Result<SteamLegacyPackNameResult, CommandError> {
    if !digits(&args.workshop_id) {
        return Err(CommandError::invalid_args(
            "Workshop id must contain decimal digits only",
        ));
    }
    let url = fixed_https(
        "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/",
    )?;
    let form = format!("itemcount=1&publishedfileids[0]={}", args.workshop_id);
    let name = match request_body(
        ctx,
        Method::POST,
        url,
        Some(form),
        1024 * 1024,
        Duration::from_secs(5),
    )
    .await
    {
        Ok((status, bytes)) if status.is_success() => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| {
                v.pointer("/response/publishedfiledetails/0/filename")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .and_then(|name| safe_pack_name(&name)),
        Err(error) if error.code == crate::error::CANCELLED => return Err(error),
        _ => None,
    }
    .unwrap_or_else(|| format!("{}.pack", args.workshop_id));
    Ok(SteamLegacyPackNameResult { pack_name: name })
}

fn safe_pack_name(filename: &str) -> Option<String> {
    let normalized = filename.trim_end_matches('/').replace('\\', "/");
    let name = normalized
        .rsplit('/')
        .next()?
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".pack")
        && name.len() > 5
        && !name
            .chars()
            .any(|c| (c as u32) <= 0x1f || "<>:\"/\\|?*".contains(c))
    {
        Some(name.to_owned())
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GithubAppUpdateCheckArgs {
    pub current_version: String,
    pub platform: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GithubAppUpdateCheckResult {
    pub update_exists: bool,
    #[serde(rename = "downloadURL", skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(rename = "releaseNotesURL", skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
}

fn parse_version(raw: &str) -> Option<Version> {
    Version::parse(raw.trim().strip_prefix('v').unwrap_or(raw.trim())).ok()
}

#[specta::specta]
pub async fn github_app_update_check(
    ctx: CommandContext,
    args: GithubAppUpdateCheckArgs,
) -> Result<GithubAppUpdateCheckResult, CommandError> {
    let current = parse_version(&args.current_version)
        .ok_or_else(|| CommandError::invalid_args("Current application version is invalid"))?;
    let url = fixed_https("https://api.github.com/repos/Shazbot/WH3-Mod-Manager/releases/latest")?;
    let (status, bytes) = request_body(
        &ctx,
        Method::GET,
        url,
        None,
        4 * 1024 * 1024,
        Duration::from_secs(15),
    )
    .await?;
    if status.as_u16() == 404 {
        return Ok(GithubAppUpdateCheckResult {
            update_exists: false,
            download_url: None,
            release_notes_url: None,
        });
    }
    if !status.is_success() {
        return Err(CommandError::new(
            "HTTP_STATUS",
            format!("GitHub returned HTTP {status}"),
        ));
    }
    let release: Value = serde_json::from_slice(&bytes)
        .map_err(|e| CommandError::new("HTTP_JSON_INVALID", e.to_string()))?;
    let Some(tag_value) = release.get("tag_name").filter(|tag| !tag.is_null()) else {
        return Ok(GithubAppUpdateCheckResult {
            update_exists: false,
            download_url: None,
            release_notes_url: None,
        });
    };
    let tag = tag_value.as_str().ok_or_else(|| {
        CommandError::new("HTTP_RESPONSE_INVALID", "GitHub release tag is invalid")
    })?;
    if tag.trim().is_empty() {
        return Ok(GithubAppUpdateCheckResult {
            update_exists: false,
            download_url: None,
            release_notes_url: None,
        });
    }
    let version = parse_version(tag).ok_or_else(|| {
        CommandError::new(
            "HTTP_RESPONSE_INVALID",
            "GitHub release tag is not a valid version",
        )
    })?;
    if version.cmp_precedence(&current).is_le() {
        return Ok(GithubAppUpdateCheckResult {
            update_exists: false,
            download_url: None,
            release_notes_url: None,
        });
    }
    let assets = match release.get("assets") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(assets)) => assets.as_slice(),
        _ => {
            return Err(CommandError::new(
                "HTTP_RESPONSE_INVALID",
                "GitHub release assets are invalid",
            ))
        }
    };
    let zips: Vec<&Value> = assets
        .iter()
        .filter(|a| {
            let name = a.get("name").and_then(Value::as_str).unwrap_or("");
            a.get("content_type")
                .and_then(Value::as_str)
                .is_some_and(|t| t == "application/x-zip-compressed" || t == "application/zip")
                || name.to_ascii_lowercase().ends_with(".zip")
        })
        .collect();
    let pattern: &[&str] = match args.platform.as_str() {
        "win32" => &["windows", "window", "win32", "win64"],
        "darwin" => &["darwin", "mac", "osx"],
        _ => &["linux"],
    };
    let asset = zips
        .iter()
        .rev()
        .find(|a| {
            let name = a.get("name").and_then(Value::as_str).unwrap_or("");
            let lower = name.to_ascii_lowercase();
            lower
                .split(['-', '_', '.'])
                .any(|part| pattern.contains(&part))
        })
        .copied()
        .or_else(|| {
            if zips.len() == 1 {
                zips.first().copied()
            } else {
                None
            }
        });
    let update_exists = asset.is_some();
    Ok(GithubAppUpdateCheckResult {
        update_exists,
        download_url: asset.and_then(|a| {
            a.get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }),
        release_notes_url: release
            .get("html_url")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GithubWh3PatchRecord {
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<GithubWh3PatchFile>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GithubWh3PatchFile {
    pub regex: String,
    pub reason: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GithubWh3PatchHistoryArgs {}

#[specta::specta]
pub async fn github_wh3_patch_history(
    ctx: CommandContext,
    _args: GithubWh3PatchHistoryArgs,
) -> Result<Vec<GithubWh3PatchRecord>, CommandError> {
    wh3_patch_history(&ctx).await
}

pub(crate) async fn wh3_patch_history(ctx: &impl Cancel) -> Result<Vec<GithubWh3PatchRecord>, CommandError> {
    let url = fixed_https(
        "https://raw.githubusercontent.com/Shazbot/WH3-Mod-Manager/tw_updates/tw_updates/wh3.json",
    )?;
    let (status, bytes) = request_body(
        ctx,
        Method::GET,
        url,
        None,
        4 * 1024 * 1024,
        Duration::from_secs(15),
    )
    .await?;
    if !status.is_success() {
        return Err(CommandError::new(
            "HTTP_STATUS",
            format!("GitHub returned HTTP {status}"),
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| CommandError::new("HTTP_JSON_INVALID", e.to_string()))
}

fn http_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::new("HTTP_REQUEST_FAILED", error.to_string())
}
