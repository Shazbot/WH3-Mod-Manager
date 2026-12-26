//! `vanilla.ts`: finding the game's data folder from the app's settings or Steam, and manifest pack names. All file
//! reads go through the policy; Windows metadata comes from the registry, or from PowerShell under WSL.
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use whmm_core::game_paths::{parse_app_manifest, parse_library_folders};
use whmm_core::json::Json;

use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::policy::{join, resolve};
use crate::value::Value;

const APP_ID: &str = "1142710";

#[derive(Debug, Clone, PartialEq)]
pub struct GameFolders {
    pub data_path: String,
    /// The workshop content folder saved in the app's settings, when known.
    pub content_folder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Darwin,
    Win32,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Win32
        } else if cfg!(target_os = "macos") {
            Platform::Darwin
        } else {
            Platform::Linux
        }
    }
}

/// The Windows values WSL does not inherit.
#[derive(Debug, Clone, Default)]
pub struct WindowsMetadata {
    pub app_data: Option<String>,
    pub steam_path: Option<String>,
    pub program_files: Option<String>,
    pub program_files_x86: Option<String>,
}

/// What discovery asks of the machine; tests replace it.
pub trait Host {
    fn platform(&self) -> Platform;
    fn home(&self) -> String;
    /// `wslpath -u`.
    fn wsl_path(&self, value: &str) -> Option<String>;
    fn windows_metadata(&self) -> WindowsMetadata;
}

/// The JSON the PowerShell probe prints.
#[cfg(any(test, not(windows)))]
fn parse_windows_metadata(out: &str) -> WindowsMetadata {
    let Ok(json) = Json::parse(whmm_core::js::js_trim(out)) else {
        return WindowsMetadata::default();
    };
    let text = |key: &str| json.get(key).and_then(Json::as_str).map(str::to_string);
    WindowsMetadata {
        app_data: text("appData"),
        steam_path: text("steamPath"),
        program_files: text("programFiles"),
        program_files_x86: text("programFilesX86"),
    }
}

pub struct SystemHost<'a>(pub &'a Context);

/// Runs a fixed command and returns its output, giving up after five seconds or on cancellation.
fn run(context: &Context, command: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout
            .by_ref()
            .take(65536)
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break Some(status);
        }
        if started.elapsed() > Duration::from_secs(5) || context.cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !status?.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&reader.join().ok()?.ok()?).into_owned())
}

#[cfg(not(windows))]
const POWERSHELL_METADATA: &str = "$ErrorActionPreference='SilentlyContinue'; \
$steam=(Get-ItemProperty -LiteralPath 'HKCU:\\Software\\Valve\\Steam').SteamPath; \
if (!$steam) { $steam=(Get-ItemProperty -LiteralPath 'HKLM:\\SOFTWARE\\WOW6432Node\\Valve\\Steam').InstallPath }; \
if (!$steam) { $steam=(Get-ItemProperty -LiteralPath 'HKLM:\\SOFTWARE\\Valve\\Steam').InstallPath }; \
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
@{appData=[Environment]::GetFolderPath('ApplicationData'); steamPath=$steam; \
programFiles=$env:ProgramFiles; programFilesX86=${env:ProgramFiles(x86)}} | ConvertTo-Json -Compress";

impl Host for SystemHost<'_> {
    fn platform(&self) -> Platform {
        Platform::current()
    }

    fn home(&self) -> String {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        match self.0.env(name) {
            Some(home) => home.to_string(),
            None => std::env::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    fn wsl_path(&self, value: &str) -> Option<String> {
        run(self.0, "wslpath", &["-u", "--", value]).map(|out| out.trim().to_string())
    }

    fn windows_metadata(&self) -> WindowsMetadata {
        // On Windows itself the registry and the environment answer without starting PowerShell.
        #[cfg(windows)]
        {
            WindowsMetadata {
                app_data: self.0.env("APPDATA").map(str::to_string),
                steam_path: whmm_platform::steam::steam_path_from_registry(),
                ..Default::default()
            }
        }
        #[cfg(not(windows))]
        {
            let args = [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                POWERSHELL_METADATA,
            ];
            let Some(out) = run(self.0, "powershell.exe", &args) else {
                return WindowsMetadata::default();
            };
            parse_windows_metadata(&out)
        }
    }
}

/// `deriveWorkshopContentFolder`: `<library>/steamapps/common/<game>/data` -> `<library>/steamapps/workshop/content/<id>`.
pub fn derive_workshop_content_folder(data_path: &str) -> Option<String> {
    let common = std::path::Path::new(data_path).parent()?.parent()?;
    if !common.file_name()?.to_str()?.eq_ignore_ascii_case("common") {
        return None;
    }
    let steam_apps = common.parent()?.to_string_lossy().into_owned();
    Some(
        ["workshop", "content", APP_ID]
            .iter()
            .fold(steam_apps, |path, part| join(&path, part)),
    )
}

/// `path.join` of an existing base and plain names.
fn child(base: &str, parts: &[&str]) -> String {
    let joined = parts
        .iter()
        .fold(base.to_string(), |path, part| join(&path, part));
    if std::path::Path::new(&joined).is_absolute() {
        resolve(&joined)
    } else {
        joined
    }
}

struct Discovery<'a> {
    context: &'a Context,
    host: &'a dyn Host,
    is_wsl: bool,
    searched: Vec<String>,
}

impl Discovery<'_> {
    fn local_path(&self, value: &str) -> Result<String> {
        self.context.cancel.check()?;
        let bytes = value.as_bytes();
        let windows = value.starts_with("\\\\")
            || (bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/'));
        if !self.is_wsl || !windows {
            return Ok(value.to_string());
        }
        match self.host.wsl_path(value) {
            Some(converted) if converted.starts_with('/') && !converted.contains('\0') => {
                Ok(converted)
            }
            _ => Err(AutomationError::new(
                Code::Internal,
                "Windows path could not be converted to a WSL path",
            )),
        }
    }

    fn available_data(&mut self, value: &str) -> Option<String> {
        let directory = self.local_path(value).ok()?;
        self.searched.push(directory.clone());
        let canonical = self.context.policy.assert_read_path(&directory).ok()?;
        self.context
            .policy
            .assert_read_path(&child(&canonical, &["manifest.txt"]))
            .ok()?;
        Some(canonical)
    }

    fn read_text(&self, path: &str) -> Option<String> {
        let (_, bytes) = self.context.policy.read_file(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn read_config(&mut self, root: Option<&str>) -> Option<GameFolders> {
        let root = root.filter(|root| !root.is_empty())?;
        let config_path = child(&self.local_path(root).ok()?, &["wh3mm", "config.json"]);
        self.searched.push(config_path.clone());
        let text = self.read_text(&config_path)?;
        // The stored config is read and migrated by the app's own code.
        let folders = whmm_platform::config::game_folders_from_config(&text, "wh3")?;
        let data = folders
            .get("dataFolder")
            .and_then(Json::as_str)
            .filter(|value| !value.is_empty())?;
        let data_path = self.available_data(data)?;
        let content_folder = folders
            .get("contentFolder")
            .and_then(Json::as_str)
            .filter(|value| !value.is_empty())
            .and_then(|value| self.local_path(value).ok());
        Some(GameFolders {
            data_path,
            content_folder,
        })
    }

    fn discover(&mut self) -> Result<Option<GameFolders>> {
        let platform = self.host.platform();
        let home = self.host.home();
        let env = |name: &str| self.context.env(name).map(str::to_string);
        let (app_data_env, xdg, override_path) = (
            env("APPDATA"),
            env("XDG_CONFIG_HOME"),
            env("WHMM_GAME_DATA_PATH"),
        );
        let (program_files_x86, program_files) = (env("ProgramFiles(x86)"), env("ProgramFiles"));
        // Explicit environment overrides are authoritative, including when unavailable.
        if let Some(path) = override_path.filter(|p| !p.is_empty()) {
            return Ok(Some(GameFolders {
                data_path: self.local_path(&path)?,
                content_folder: None,
            }));
        }
        let config_root = match platform {
            Platform::Win32 => app_data_env.clone(),
            Platform::Darwin => Some(child(&home, &["Library", "Application Support"])),
            Platform::Linux => Some(xdg.unwrap_or_else(|| child(&home, &[".config"]))),
        };
        if let Some(found) = self.read_config(config_root.as_deref()) {
            return Ok(Some(found));
        }

        let windows = if self.is_wsl || platform == Platform::Win32 {
            self.context.cancel.check()?;
            self.host.windows_metadata()
        } else {
            WindowsMetadata::default()
        };
        self.context.cancel.check()?;
        if self.is_wsl {
            let root = app_data_env
                .filter(|v| !v.is_empty())
                .or_else(|| windows.app_data.clone());
            if let Some(found) = self.read_config(root.as_deref()) {
                return Ok(Some(found));
            }
        }

        let platform_name = match platform {
            Platform::Linux => "linux",
            Platform::Darwin => "darwin",
            Platform::Win32 => "win32",
        };
        let mut steam_roots: Vec<String> =
            whmm_platform::steam::steam_install_candidates(platform_name, std::path::Path::new(&home))
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
        let mut windows_paths = vec![windows.steam_path.clone()];
        for folder in [
            program_files_x86,
            windows.program_files_x86.clone(),
            program_files,
            windows.program_files,
        ] {
            if let Some(folder) = folder.filter(|f| !f.is_empty()) {
                windows_paths.push(Some(format!(
                    "{}\\Steam",
                    folder.trim_end_matches(['\\', '/']).replace('/', "\\")
                )));
            }
        }
        for candidate in windows_paths
            .into_iter()
            .flatten()
            .filter(|c| !c.is_empty())
        {
            if let Ok(path) = self.local_path(&candidate) {
                steam_roots.push(path);
            }
        }
        for steam_root in unique(steam_roots) {
            self.context.cancel.check()?;
            let mut libraries = vec![steam_root.clone()];
            let library_path = child(&steam_root, &["steamapps", "libraryfolders.vdf"]);
            self.searched.push(library_path.clone());
            if let Some(found) = self
                .read_text(&library_path)
                .and_then(|text| parse_library_folders(&text).ok())
            {
                libraries.extend(found);
            }
            for library in unique(libraries) {
                if let Some(data_path) = self.library_data(&library) {
                    return Ok(Some(GameFolders {
                        data_path,
                        content_folder: None,
                    }));
                }
                self.context.cancel.check()?;
            }
        }
        Ok(None)
    }

    fn library_data(&mut self, library: &str) -> Option<String> {
        let local = self.local_path(library).ok()?;
        let manifest = child(&local, &["steamapps", &format!("appmanifest_{APP_ID}.acf")]);
        self.searched.push(manifest.clone());
        let (app_id, install) = parse_app_manifest(&self.read_text(&manifest)?).ok()?;
        let install = install?;
        if app_id.as_deref() != Some(APP_ID)
            || matches!(install.as_str(), "" | "." | "..")
            || install.contains(['\\', '/', '\0'])
        {
            return None;
        }
        self.available_data(&child(&local, &["steamapps", "common", &install, "data"]))
    }
}

fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

/// `discoverGameFolders`.
pub fn discover_game_folders_with(context: &Context, host: &dyn Host) -> Result<GameFolders> {
    context.cancel.check()?;
    let is_wsl = host.platform() == Platform::Linux
        && ["WSL_DISTRO_NAME", "WSL_INTEROP"]
            .iter()
            .any(|name| context.env(name).is_some_and(|v| !v.is_empty()));
    let mut discovery = Discovery {
        context,
        host,
        is_wsl,
        searched: Vec::new(),
    };
    match discovery.discover()? {
        Some(found) => Ok(found),
        None => {
            context.cancel.check()?;
            Err(AutomationError::with(
                Code::InvalidArgument,
                "Could not discover readable WH3 game data from WHMM settings or Steam libraries. Supply --game-data <directory> (gameDataPath in MCP/JSON), set WHMM_GAME_DATA_PATH, or allow the config/Steam metadata and game files in MCP read roots.",
                object!("searchedPaths" => Value::strings(unique(discovery.searched))),
            ))
        }
    }
}

pub fn discover_game_folders(context: &Context) -> Result<GameFolders> {
    discover_game_folders_with(context, &SystemHost(context))
}

/// `parseManifestPackNames`: the first word of each line, when it names a pack.
pub fn parse_manifest_pack_names(text: &str) -> Vec<String> {
    text.split('\n')
        .filter_map(|line| line.split(whmm_core::js::is_js_whitespace_char).find(|word| !word.is_empty()))
        .filter(|name| name.to_lowercase().ends_with(".pack"))
        .map(str::to_string)
        .collect()
}

/// `validateManifestPackName`.
pub fn validate_manifest_pack_name(name: &str) -> Result<&str> {
    let bytes = name.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let quoted = || Value::from(name).to_json();
    if name.is_empty()
        || name.contains('\0')
        || name.starts_with('/')
        || name.starts_with('\\')
        || drive
    {
        return Err(AutomationError::new(
            Code::Validation,
            format!("Invalid pack name in manifest: {}", quoted()),
        ));
    }
    if name
        .split(['/', '\\'])
        .any(|segment| segment == ".." || segment.is_empty())
    {
        return Err(AutomationError::new(
            Code::Validation,
            format!(
                "Manifest pack name escapes the game data folder: {}",
                quoted()
            ),
        ));
    }
    Ok(name)
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn whitespace_is_the_javascript_set() {
        assert_eq!(parse_manifest_pack_names("a.pack\u{85}1\nb.pack\u{feff}2\n"), ["b.pack"]);
        let answer = "\u{feff}{\"steamPath\":\"S\"}\u{a0}";
        assert_eq!(parse_windows_metadata(answer).steam_path.as_deref(), Some("S"));
        assert!(parse_windows_metadata("{}\u{85}").steam_path.is_none());
    }
}
