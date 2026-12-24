//! Dialogs, clipboard text and shell helpers of the webview (T2a). The results match the Electron handlers of
//! `src/ipcMainListeners.ts`; what both shells share (diagnostic paths, the byte comparison, the report write) lives in
//! `whmm_backend::app`. Every dialog is parented on the window that asked and gives it focus back afterwards, and the
//! open dialogs remember the last directory like `src/openDialog.ts` did (default: Documents).
//!
//! Test seam (`WHMM_TEST_DIALOG_ANSWERS`, JSON array of `null` | path | [paths], one per dialog in order; each request is
//! appended as a JSON line to `WHMM_TEST_DIALOG_LOG` when set): lets a probe drive the commands without a person at the OS
//! dialog. Unset in normal use.
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use whmm_backend::Backend;

use crate::commands::{member_answer, open_shell_target, MemberAnswer};

/// The folder dialogs start in when no default is given: the last directory picked, else Documents.
#[derive(Default)]
pub struct LastDialogDirectory(Mutex<Option<PathBuf>>);

impl LastDialogDirectory {
    fn get(&self) -> Option<PathBuf> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, path: PathBuf) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    /// Where an open dialog starts: `default` (when given), else the last directory, else Documents.
    fn start(&self, default: Option<PathBuf>, documents: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        default.or_else(|| self.get()).or_else(documents)
    }

    /// A cancelled or failed dialog answers no paths and leaves the directory as it was.
    fn remember(&self, kind: Kind, paths: &[PathBuf]) {
        if let Some(directory) = paths.first().and_then(|first| remembered_directory(kind, first)) {
            self.set(directory);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Folder,
    Folders,
    File,
    Files,
    Save,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Folders => "folders",
            Self::File => "file",
            Self::Files => "files",
            Self::Save => "save",
        }
    }
}

pub(crate) struct Request {
    kind: Kind,
    directory: Option<PathBuf>,
    file_name: Option<String>,
    filter: Option<(&'static str, &'static [&'static str])>,
    title: Option<&'static str>,
}

impl Request {
    fn open(kind: Kind, filter: Option<(&'static str, &'static [&'static str])>) -> Self {
        Self { kind, directory: None, file_name: None, filter, title: None }
    }
}

/// `path.join(directory, name)` split the way a dialog takes it: the folder it opens in and the file name it offers.
fn split_default_path(directory: &Path, name: &str) -> (PathBuf, String) {
    let full = directory.join(name);
    match (full.parent(), full.file_name()) {
        (Some(parent), Some(file)) => (parent.to_path_buf(), file.to_string_lossy().into_owned()),
        _ => (directory.to_path_buf(), name.to_owned()),
    }
}

/// `src/openDialog.ts`: directory picks remember the folder, file picks the parent of the first file.
fn remembered_directory(kind: Kind, first: &Path) -> Option<PathBuf> {
    match kind {
        Kind::Folder | Kind::Folders => Some(first.to_path_buf()),
        Kind::File | Kind::Files => first.parent().map(Path::to_path_buf),
        Kind::Save => None,
    }
}

fn seam_answers() -> Option<&'static Mutex<VecDeque<serde_json::Value>>> {
    static ANSWERS: OnceLock<Option<Mutex<VecDeque<serde_json::Value>>>> = OnceLock::new();
    ANSWERS
        .get_or_init(|| {
            let text = std::env::var("WHMM_TEST_DIALOG_ANSWERS").ok()?;
            let list: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
            Some(Mutex::new(list.into()))
        })
        .as_ref()
}

fn seam_answer(request: &Request) -> Option<Vec<PathBuf>> {
    let answers = seam_answers()?;
    if let Some(log) = std::env::var_os("WHMM_TEST_DIALOG_LOG") {
        let line = serde_json::json!({
            "kind": request.kind.name(),
            "directory": request.directory.as_ref().map(|d| d.to_string_lossy().into_owned()),
            "fileName": request.file_name,
            "filter": request.filter.map(|(name, extensions)| serde_json::json!({ "name": name, "extensions": extensions })),
        });
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(file, "{line}");
        }
    }
    let answer = answers.lock().unwrap_or_else(|e| e.into_inner()).pop_front().unwrap_or(serde_json::Value::Null);
    Some(match answer {
        serde_json::Value::String(path) => vec![PathBuf::from(path)],
        serde_json::Value::Array(paths) => paths.iter().filter_map(|p| p.as_str().map(PathBuf::from)).collect(),
        _ => Vec::new(),
    })
}

/// Shows one dialog parented on `window`; empty means cancelled. Gives `window` focus back (a modal dialog on Windows can
/// hand focus to another window of the app).
async fn show<R: tauri::Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>, request: Request) -> Vec<PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let paths = if let Some(answer) = seam_answer(&request) {
        answer
    } else {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut dialog = app.dialog().file().set_parent(window);
        if let Some(directory) = &request.directory {
            dialog = dialog.set_directory(directory);
        }
        if let Some(title) = request.title {
            dialog = dialog.set_title(title);
        }
        if let Some(name) = &request.file_name {
            dialog = dialog.set_file_name(name);
        }
        if let Some((name, extensions)) = request.filter {
            dialog = dialog.add_filter(name, extensions);
        }
        let to_paths = |picked: Option<Vec<tauri_plugin_dialog::FilePath>>| -> Vec<PathBuf> {
            picked.unwrap_or_default().into_iter().filter_map(|path| path.into_path().ok()).collect()
        };
        match request.kind {
            Kind::Folder => dialog.pick_folder(move |p| {
                let _ = sender.send(to_paths(p.map(|p| vec![p])));
            }),
            Kind::Folders => dialog.pick_folders(move |p| {
                let _ = sender.send(to_paths(p));
            }),
            Kind::File => dialog.pick_file(move |p| {
                let _ = sender.send(to_paths(p.map(|p| vec![p])));
            }),
            Kind::Files => dialog.pick_files(move |p| {
                let _ = sender.send(to_paths(p));
            }),
            Kind::Save => dialog.save_file(move |p| {
                let _ = sender.send(to_paths(p.map(|p| vec![p])));
            }),
        }
        receiver.await.unwrap_or_default()
    };
    let _ = window.set_focus();
    paths
}

/// An open dialog: `default` (when given), else the last directory, else Documents.
pub(crate) async fn open_dialog(
    app: &AppHandle,
    window: &WebviewWindow,
    last: &LastDialogDirectory,
    kind: Kind,
    default: Option<PathBuf>,
    filter: Option<(&'static str, &'static [&'static str])>,
) -> Vec<PathBuf> {
    let mut request = Request::open(kind, filter);
    request.directory = last.start(default, || app.path().document_dir().ok());
    let paths = show(app, window, request).await;
    last.remember(kind, &paths);
    paths
}

/// The first folder picked (what `selectContentFolder` and `selectWarhammer3Folder` use).
pub(crate) async fn pick_folder(app: &AppHandle, window: &WebviewWindow, last: &LastDialogDirectory) -> Option<PathBuf> {
    open_dialog(app, window, last, Kind::Folder, None, None).await.into_iter().next()
}

async fn save_dialog(
    app: &AppHandle,
    window: &WebviewWindow,
    directory: PathBuf,
    name: &str,
    filter: (&'static str, &'static [&'static str]),
) -> Option<PathBuf> {
    let (directory, file_name) = split_default_path(&directory, name);
    let request = Request { directory: Some(directory), file_name: Some(file_name), ..Request::open(Kind::Save, Some(filter)) };
    show(app, window, request).await.into_iter().next()
}

const PAINTER_FILTER: (&str, &[&str]) = ("Total War pack", &["pack"]);

/// The pack `openUnitPainterProject` asks for when the page gave no path (`None`: cancelled).
pub(crate) async fn painter_open_dialog(app: &AppHandle, window: &WebviewWindow, last: &LastDialogDirectory) -> Option<PathBuf> {
    let mut request = Request::open(Kind::File, Some(PAINTER_FILTER));
    request.title = Some("Open painted WH3 mod");
    request.directory = last.get().or_else(|| app.path().document_dir().ok());
    let picked = show(app, window, request).await.into_iter().next();
    if let Some(directory) = picked.as_deref().and_then(|first| remembered_directory(Kind::File, first)) {
        last.set(directory);
    }
    picked
}

/// Where the painter export saves, parented on the main window (`None`: cancelled, or the window is gone).
pub(crate) async fn painter_save_dialog<R: tauri::Runtime>(app: &AppHandle<R>, default_path: &str) -> Option<PathBuf> {
    let window = app.get_webview_window(crate::MAIN_WINDOW)?;
    let mut request = Request::open(Kind::Save, Some(PAINTER_FILTER));
    request.title = Some("Save painted WH3 mod");
    let path = Path::new(default_path);
    request.directory = path.parent().filter(|parent| !parent.as_os_str().is_empty()).map(Path::to_path_buf);
    request.file_name = path.file_name().map(|name| name.to_string_lossy().into_owned());
    show(app, &window, request).await.into_iter().next()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `selectDirectory`.
#[tauri::command]
#[specta::specta]
pub async fn app_select_directory(
    app: AppHandle,
    window: WebviewWindow,
    last: State<'_, LastDialogDirectory>,
    default_path: Option<String>,
) -> Result<Option<String>, String> {
    let default = default_path.filter(|path| !path.is_empty()).map(PathBuf::from);
    Ok(open_dialog(&app, &window, &last, Kind::Folder, default, None).await.first().map(|p| text(p)))
}

/// `selectImportFiles`: any files, several allowed.
#[tauri::command]
#[specta::specta]
pub async fn app_select_import_files(
    app: AppHandle,
    window: WebviewWindow,
    last: State<'_, LastDialogDirectory>,
) -> Result<Vec<String>, String> {
    Ok(open_dialog(&app, &window, &last, Kind::Files, None, None).await.iter().map(|p| text(p)).collect())
}

/// `selectImportFolders`: several folders allowed.
#[tauri::command]
#[specta::specta]
pub async fn app_select_import_folders(
    app: AppHandle,
    window: WebviewWindow,
    last: State<'_, LastDialogDirectory>,
) -> Result<Vec<String>, String> {
    Ok(open_dialog(&app, &window, &last, Kind::Folders, None, None).await.iter().map(|p| text(p)).collect())
}

const PACK_FILTER: (&str, &[&str]) = ("Pack files", &["pack"]);

/// `selectFlowPackFile`.
#[tauri::command]
#[specta::specta]
pub async fn app_select_flow_pack_file(
    app: AppHandle,
    window: WebviewWindow,
    last: State<'_, LastDialogDirectory>,
) -> Result<Option<String>, String> {
    Ok(open_dialog(&app, &window, &last, Kind::File, None, Some(PACK_FILTER)).await.first().map(|p| text(p)))
}

/// `.pack` is appended when the chosen name lacks it (case-insensitive).
fn with_pack_extension(path: &str) -> String {
    if path.to_lowercase().ends_with(".pack") {
        path.to_owned()
    } else {
        format!("{path}.pack")
    }
}

/// `selectFlowPackSavePath`: starts in the current game's data folder (else Documents).
#[tauri::command]
#[specta::specta]
pub async fn app_select_flow_pack_save_path(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    suggested_name: Option<String>,
) -> Result<Option<String>, String> {
    let directory = backend
        .app()
        .data_folder()
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| app.path().document_dir().ok())
        .unwrap_or_default();
    let name = suggested_name.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or("flows.pack").to_owned();
    Ok(save_dialog(&app, &window, directory, &name, PACK_FILTER).await.map(|path| with_pack_extension(&text(&path))))
}

/// `exportCompatReport`'s answer (`{ success, savedPath? | canceled? | error? }`).
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompatReportExport {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub saved_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub canceled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

/// The save dialog's filter: HTML for `.html`, text for `.txt`, JSON for anything else.
fn report_filter(suggested_name: &str) -> (&'static str, &'static [&'static str]) {
    let extension = Path::new(suggested_name).extension().map(|e| e.to_string_lossy().to_lowercase());
    if extension.as_deref() == Some("html") {
        ("HTML", &["html"])
    } else if extension.as_deref() == Some("txt") {
        ("Text", &["txt"])
    } else {
        ("JSON", &["json"])
    }
}

/// `exportCompatReport`: the text is written unchanged (UTF-8) to the path the user picks, starting in Documents.
#[tauri::command]
#[specta::specta]
pub async fn app_export_compat_report(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    report_text: String,
    suggested_name: String,
) -> Result<CompatReportExport, String> {
    let directory = app.path().document_dir().unwrap_or_default();
    let Some(path) = save_dialog(&app, &window, directory, &suggested_name, report_filter(&suggested_name)).await else {
        return Ok(CompatReportExport { success: false, canceled: Some(true), ..Default::default() });
    };
    Ok(match backend.app().write_text_file(&text(&path), report_text).await {
        Ok(()) => CompatReportExport { success: true, saved_path: Some(text(&path)), ..Default::default() },
        Err(error) => {
            backend.app().log_write_now("error", &format!("Error exporting compat report: {error}"));
            CompatReportExport { success: false, error: Some(error), ..Default::default() }
        }
    })
}

const MAP_JSON_FILTER: (&str, &[&str]) = ("JSON", &["json"]);
const MAP_FILE_FILTER: (&str, &[&str]) = ("Map files", &["json", "save", "esf"]);
const CAMPAIGN_SAVE_FILTER: (&str, &[&str]) = ("Warhammer save", &["save"]);
const MAP_DIALOG_CANCELED: &str = r#"{"success":false,"canceled":true}"#;

fn map_dialog_directory(app: &AppHandle, backend: &Backend) -> PathBuf {
    backend
        .app()
        .map_dialog_game_path()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| app.path().document_dir().ok())
        .unwrap_or_default()
}

/// Pick the destination for a region ownership JSON file, then write it through the shared backend.
#[tauri::command]
#[specta::specta]
pub async fn app_export_region_ownership(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    json: String,
    suggested_name: String,
) -> MemberAnswer {
    let directory = map_dialog_directory(&app, &backend);
    let name = if suggested_name.is_empty() { "map.json" } else { &suggested_name };
    let Some(path) = save_dialog(&app, &window, directory, name, MAP_JSON_FILTER).await else {
        return Ok(member_answer(MAP_DIALOG_CANCELED.to_owned()));
    };
    Ok(member_answer(backend.app().write_region_ownership_text(&text(&path), json).await))
}

/// Import a named save directly, or let the user pick JSON, a save or an ESF file.
#[tauri::command]
#[specta::specta]
pub async fn app_import_region_ownership(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    last: State<'_, LastDialogDirectory>,
    save_name: Option<String>,
) -> MemberAnswer {
    if let Some(name) = save_name {
        return Ok(member_answer(backend.app().read_region_ownership_save_text(&name).await));
    }
    let directory = map_dialog_directory(&app, &backend);
    let paths = open_dialog(&app, &window, &last, Kind::File, Some(directory), Some(MAP_FILE_FILTER)).await;
    let Some(path) = paths.first() else {
        return Ok(member_answer(MAP_DIALOG_CANCELED.to_owned()));
    };
    Ok(member_answer(backend.app().read_region_ownership_file_text(&text(path)).await))
}

/// Pick where to export a copy of the active save with the map edits applied.
#[tauri::command]
#[specta::specta]
pub async fn app_export_campaign_save(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    source_path: String,
    edits_json: String,
) -> MemberAnswer {
    let default = match backend.app().prepare_campaign_save_export(&source_path).await {
        Ok(path) => PathBuf::from(path),
        Err(error) => return Ok(member_answer(serde_json::json!({ "success": false, "error": error }).to_string())),
    };
    let directory = default.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = default.file_name().unwrap_or_default().to_string_lossy();
    let Some(path) = save_dialog(&app, &window, directory, &name, CAMPAIGN_SAVE_FILTER).await else {
        return Ok(member_answer(MAP_DIALOG_CANCELED.to_owned()));
    };
    Ok(member_answer(backend.app().write_campaign_save_text(&source_path, &text(&path), edits_json).await))
}

/// `openDiagnosticPath`'s answer (`DiagnosticPathResult`).
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticPathOutcome {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

/// `openDiagnosticPath`: the shared path lookup, then the clipboard or the shell (`copy_path`).
#[tauri::command]
#[specta::specta]
pub async fn app_open_diagnostic_path(
    app: AppHandle,
    backend: State<'_, Backend>,
    target: String,
    copy_path: bool,
) -> Result<DiagnosticPathOutcome, String> {
    let path = match backend.app().diagnostic_path(&target).await {
        Ok(path) => path,
        Err(error) => return Ok(DiagnosticPathOutcome { error: Some(error), ..Default::default() }),
    };
    let done = if copy_path {
        copy_text(&app, path.clone())
    } else {
        open_shell_target(&backend, "path", &path).await
    };
    Ok(diagnostic_outcome(path, copy_path, done))
}

/// What copying or opening the looked-up path answers: a failed copy names no path, a failed open does.
fn diagnostic_outcome(path: String, copy_path: bool, done: Result<(), String>) -> DiagnosticPathOutcome {
    match done {
        Ok(()) => DiagnosticPathOutcome { success: true, path: Some(path), error: None },
        Err(error) => DiagnosticPathOutcome { success: false, path: (!copy_path).then_some(path), error: Some(error) },
    }
}

pub(crate) fn copy_text(app: &AppHandle, text: String) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text).map_err(|error| error.to_string())
}

/// Clipboard text (`putPathInClipboard`, `exportModsToClipboard`, `exportModNamesToClipboard`).
#[tauri::command]
#[specta::specta]
pub fn app_copy_text(app: AppHandle, text: String) -> Result<(), String> {
    copy_text(&app, text)
}

/// `openInSteam`: `steam://openurl/<url>` through the shared shell open. A failure is logged and shown in the main window.
#[tauri::command]
#[specta::specta]
pub async fn app_open_in_steam(backend: State<'_, Backend>, url: String) -> Result<(), String> {
    if let Err(error) = open_shell_target(&backend, "url", &format!("steam://openurl/{url}")).await {
        backend.app().log_write_now("error", &format!("Failed to open Steam URL: {error}"));
        backend.app().send_handle_log(&format!("Failed to open Steam URL: {url}"));
    }
    Ok(())
}

/// `compareModsByteForByte`: the shared comparison (`{ success, identical? | error? }`).
#[tauri::command]
#[specta::specta]
pub async fn app_compare_files(
    backend: State<'_, Backend>,
    first: String,
    second: String,
) -> Result<whmm_backend::app::FilesComparison, String> {
    Ok(backend.app().compare_files(&first, &second).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_default_is_split_like_path_join() {
        let (dir, name) = split_default_path(Path::new("C:/games/data"), "flows.pack");
        assert_eq!((dir, name), (PathBuf::from("C:/games/data"), "flows.pack".to_owned()));
        let (dir, name) = split_default_path(Path::new("C:/games/data"), "sub/x.pack");
        assert_eq!((dir, name), (Path::new("C:/games/data").join("sub"), "x.pack".to_owned()));
    }

    #[test]
    fn open_dialogs_remember_the_folder_or_the_parent_of_the_file() {
        assert_eq!(remembered_directory(Kind::Folder, Path::new("C:/a/b")), Some(PathBuf::from("C:/a/b")));
        assert_eq!(remembered_directory(Kind::Folders, Path::new("C:/a/b")), Some(PathBuf::from("C:/a/b")));
        assert_eq!(remembered_directory(Kind::File, Path::new("C:/a/b.pack")), Some(PathBuf::from("C:/a")));
        assert_eq!(remembered_directory(Kind::Files, Path::new("C:/a/b.pack")), Some(PathBuf::from("C:/a")));
        assert_eq!(remembered_directory(Kind::Save, Path::new("C:/a/b.pack")), None);
    }

    #[test]
    fn a_dialog_starts_at_the_default_then_the_last_folder_and_a_cancel_keeps_it() {
        let last = LastDialogDirectory::default();
        let documents = || Some(PathBuf::from("C:/docs"));
        assert_eq!(last.start(None, documents), documents());
        last.remember(Kind::File, &[PathBuf::from("C:/a/b.pack")]);
        assert_eq!(last.start(None, documents), Some(PathBuf::from("C:/a")));
        assert_eq!(last.start(Some(PathBuf::from("C:/given")), documents), Some(PathBuf::from("C:/given")));
        last.remember(Kind::Folder, &[]);
        assert_eq!(last.start(None, documents), Some(PathBuf::from("C:/a")));
    }

    #[test]
    fn a_diagnostic_path_answer_names_the_path_unless_copying_it_failed() {
        let answer = |copy, done| {
            let outcome = diagnostic_outcome("p".into(), copy, done);
            (outcome.success, outcome.path, outcome.error)
        };
        assert_eq!(answer(true, Ok(())), (true, Some("p".into()), None));
        assert_eq!(answer(true, Err("clipboard".into())), (false, None, Some("clipboard".into())));
        assert_eq!(answer(false, Err("shell".into())), (false, Some("p".into()), Some("shell".into())));
    }

    #[test]
    fn pack_paths_get_the_extension_only_when_missing() {
        assert_eq!(with_pack_extension("C:/x/flows"), "C:/x/flows.pack");
        assert_eq!(with_pack_extension("C:/x/flows.PACK"), "C:/x/flows.PACK");
        assert_eq!(with_pack_extension("C:/x/flows.pack.bak"), "C:/x/flows.pack.bak.pack");
    }

    #[test]
    fn the_report_filter_follows_the_extension() {
        assert_eq!(report_filter("compat-report.html").0, "HTML");
        assert_eq!(report_filter("compat-report.HTML").0, "HTML");
        assert_eq!(report_filter("compat-report.json").0, "JSON");
        assert_eq!(report_filter("report").0, "JSON");
    }

    #[test]
    fn results_serialize_without_absent_fields() {
        let canceled = serde_json::to_string(&CompatReportExport { success: false, canceled: Some(true), ..Default::default() }).unwrap();
        assert_eq!(canceled, r#"{"success":false,"canceled":true}"#);
        let saved = serde_json::to_string(&CompatReportExport { success: true, saved_path: Some("C:/r.json".into()), ..Default::default() }).unwrap();
        assert_eq!(saved, r#"{"success":true,"savedPath":"C:/r.json"}"#);
        let diagnostic = serde_json::to_string(&DiagnosticPathOutcome { error: Some("x".into()), ..Default::default() }).unwrap();
        assert_eq!(diagnostic, r#"{"success":false,"error":"x"}"#);
    }
}
