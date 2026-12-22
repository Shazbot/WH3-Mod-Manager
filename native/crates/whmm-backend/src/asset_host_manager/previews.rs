//! The preview registry (`previews` of `wh3AssetHostIpc.ts` plus the model-preview roots and serve timings of
//! `assetProtocol.ts`), preview reads, release and the timing report line.
//!
//! The registry is `previewId -> {directory, timing}` in registration order. Registering resets the serve timings, a
//! release or revoke deletes both. `preview_read` is `serveModelPreview` without the `Response` (the adapter's protocol
//! handler wraps the bytes, status and headers) and without URL decoding, which stays in the adapter: it splits
//! `url.pathname` on `/`, runs `decodeURIComponent` on every segment (a malformed escape is the adapter's own 500 and
//! log line) and passes `[previewId, ...segments]`.
use std::path::{Path, PathBuf};

use whmm_features::asset_url::{asset_url_with, base, MODEL_PREVIEW_HOST};

#[cfg(test)]
pub(crate) const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

use super::js::{finite_number, js_round, number_to_js_string, to_fixed_1, JsValue};
use super::{win32, AssetHostManager, Inner};

/// `MODEL_PREVIEW_MIME_TYPES`; anything else is `application/octet-stream`.
const MIME_TYPES: [(&str, &str); 9] = [
    (".glb", "model/gltf-binary"),
    (".gltf", "model/gltf+json"),
    (".bin", "application/octet-stream"),
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".webp", "image/webp"),
    (".ktx2", "image/ktx2"),
    (".dds", "image/vnd-ms.dds"),
];

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ServeTiming {
    pub(crate) request_count: u64,
    pub(crate) bytes_read: u64,
    pub(crate) file_read_ms: f64,
    pub(crate) first_request_start_ms: Option<f64>,
    pub(crate) last_response_ready_ms: Option<f64>,
}

pub(crate) struct PreviewEntry {
    pub(crate) id: String,
    /// The directory of the primary file, as the host reported it.
    pub(crate) directory: String,
    pub(crate) timing: ServeTiming,
}

/// `nodePath.extname(path).toLowerCase()` of the last path segment.
fn extension(path: &str) -> String {
    let separators: &[char] = if cfg!(windows) { &['\\', '/'] } else { &['/'] };
    let name = path.rsplit(separators).next().unwrap_or(path);
    match name.rfind('.') {
        None | Some(0) => String::new(),
        _ if name == ".." => String::new(),
        Some(index) => name[index..].to_lowercase(),
    }
}

pub(crate) fn mime_type_for(path: &str) -> &'static str {
    let extension = extension(path);
    MIME_TYPES
        .iter()
        .find(|(known, _)| *known == extension)
        .map_or("application/octet-stream", |(_, mime)| mime)
}

/// `resolvePreviewFile` with the semantics of the current platform: `path.win32` on Windows, `path.posix` elsewhere.
pub(crate) fn resolve_preview_file(root: &str, segments: &[String]) -> Option<String> {
    if cfg!(windows) {
        let cwd = std::env::current_dir().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        win32::resolve_preview_file(root, segments, &cwd)
    } else {
        resolve_preview_file_posix(root, segments)
    }
}

/// `resolvePreviewFile` with `path.posix` semantics. `root` is an absolute directory.
pub(crate) fn resolve_preview_file_posix(root: &str, segments: &[String]) -> Option<String> {
    if segments.is_empty() || segments.iter().any(|segment| segment.is_empty() || segment == "." || segment == "..") {
        return None;
    }
    // `path.resolve(root, ...segments)`: an absolute segment starts over, then `.` and `..` collapse.
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    let all: Vec<&str> = std::iter::once(root).chain(segments.iter().map(String::as_str)).collect();
    for (index, part) in all.iter().enumerate() {
        if part.starts_with('/') {
            start = index;
        }
    }
    for part in &all[start..] {
        for piece in part.split('/') {
            match piece {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
    }
    let candidate = format!("/{}", parts.join("/"));
    let root_parts: Vec<&str> = root.split('/').filter(|piece| !piece.is_empty() && *piece != ".").collect();
    let root_normalized = format!("/{}", root_parts.join("/"));
    let relative = if candidate == root_normalized {
        String::new()
    } else if let Some(rest) = candidate.strip_prefix(&format!("{}/", root_normalized.trim_end_matches('/'))) {
        rest.to_string()
    } else {
        "../".to_string()
    };
    if relative.is_empty() || relative.starts_with("..") || relative.starts_with('/') {
        return None;
    }
    Some(candidate)
}

/// The primary file's directory (`nodePath.dirname`): both separators on Windows.
pub(crate) fn dirname(path: &str) -> String {
    let separators: &[char] = if cfg!(windows) { &['\\', '/'] } else { &['/'] };
    match path.rfind(separators) {
        None => ".".to_string(),
        Some(0) => path[..1].to_string(),
        Some(index) => {
            let directory = &path[..index];
            if cfg!(windows) && directory.ends_with(':') {
                path[..=index].to_string()
            } else {
                directory.trim_end_matches(separators).to_string()
            }
        }
    }
}

/// `nodePath.basename`.
pub(crate) fn basename(path: &str) -> String {
    let separators: &[char] = if cfg!(windows) { &['\\', '/'] } else { &['/'] };
    path.trim_end_matches(separators)
        .rsplit(separators)
        .next()
        .unwrap_or("")
        .to_string()
}

/// `encodeURIComponent`.
pub(crate) fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `modelPreviewAssetUrl(previewId, fileName)`, in the shell's base (`whmm://` in Electron).
pub(crate) fn model_preview_url(preview_id: &str, file_name: &str) -> String {
    model_preview_url_with(base(), preview_id, file_name)
}

fn model_preview_url_with(base: &str, preview_id: &str, file_name: &str) -> String {
    let path = format!("{}/{}", encode_uri_component(preview_id), encode_uri_component(file_name));
    asset_url_with(base, MODEL_PREVIEW_HOST, &path)
}

impl Inner {
    /// `registerModelPreviewFile` + `previews.set`: the primary file's directory becomes the preview root and the serve
    /// timings start from zero.
    pub(crate) fn register_preview(&self, id: &str, primary_file: &str) {
        self.trace(|| format!("register:{id}"));
        let entry = PreviewEntry { id: id.to_string(), directory: dirname(primary_file), timing: ServeTiming::default() };
        let mut previews = self.previews.lock().unwrap_or_else(|p| p.into_inner());
        match previews.iter_mut().find(|existing| existing.id == id) {
            Some(existing) => *existing = entry,
            None => previews.push(entry),
        }
    }

    /// `previews.delete` + `revokeModelPreviewFile`: the directory of the record, if there was one. The revoke event is
    /// traced either way, as the TypeScript revoke runs for unknown ids too.
    pub(crate) fn revoke_preview(&self, id: &str) -> Option<String> {
        self.trace(|| format!("revoke:{id}"));
        let mut previews = self.previews.lock().unwrap_or_else(|p| p.into_inner());
        let position = previews.iter().position(|entry| entry.id == id)?;
        Some(previews.remove(position).directory)
    }

    /// `stopHostForAppExit`'s loop: revoke every preview in registration order, then clear.
    pub(crate) fn revoke_all_previews(&self) {
        let ids: Vec<String> = self
            .previews
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        for id in ids {
            self.revoke_preview(&id);
        }
    }

    pub(crate) fn serve_timing(&self, id: &str) -> Option<ServeTiming> {
        self.previews
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.timing.clone())
    }
}

pub(crate) struct PreviewRead {
    pub(crate) status: u16,
    pub(crate) mime_type: Option<&'static str>,
    pub(crate) bytes: Vec<u8>,
}

impl PreviewRead {
    fn not_found() -> Self {
        Self { status: 404, mime_type: None, bytes: Vec::new() }
    }
}

impl AssetHostManager {
    /// `serveModelPreview`: unknown id, a rejected path and any read error are 404 (no log, no timing update).
    pub(crate) async fn preview_read(&self, preview_id: &str, segments: &[String]) -> PreviewRead {
        let inner = &self.inner;
        let directory = {
            let previews = inner.previews.lock().unwrap_or_else(|p| p.into_inner());
            previews.iter().find(|entry| entry.id == preview_id).map(|entry| entry.directory.clone())
        };
        let Some(directory) = directory else {
            return PreviewRead::not_found();
        };
        let Some(file) = resolve_preview_file(&directory, segments) else {
            return PreviewRead::not_found();
        };
        let mime_type = mime_type_for(&file);
        let started = inner.now_ms();
        let path = PathBuf::from(&file);
        let read = tokio::task::spawn_blocking(move || read_file(&path)).await;
        let Ok(Ok(bytes)) = read else {
            return PreviewRead::not_found();
        };
        let finished = inner.now_ms();
        {
            let mut previews = inner.previews.lock().unwrap_or_else(|p| p.into_inner());
            // Only while the entry still exists: a release during the read skips the update.
            if let Some(entry) = previews.iter_mut().find(|entry| entry.id == preview_id) {
                let timing = &mut entry.timing;
                timing.request_count += 1;
                timing.bytes_read += bytes.len() as u64;
                timing.file_read_ms += finished - started;
                timing.first_request_start_ms.get_or_insert(started);
                timing.last_response_ready_ms = Some(finished);
            }
        }
        PreviewRead { status: 200, mime_type: Some(mime_type), bytes }
    }

    /// `reportVisualsModelPreviewTiming`: the log line, or `None` for a value that is not an object.
    pub(crate) fn preview_timing_line(&self, report: &JsValue) -> Option<String> {
        if !report.truthy() || !report.is_object_like() {
            return None;
        }
        let preview_id = report.prop("previewId").and_then(JsValue::as_str).unwrap_or("");
        let timing = if preview_id.is_empty() { None } else { self.inner.serve_timing(preview_id) };
        Some(format_timing_line(report, timing.as_ref()))
    }
}

fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(windows)]
    {
        // Keep filesystem access literal after the win32 lexical containment check above. The ordinary Win32 path
        // namespace aliases names such as `con` and `nul.glb` to console devices (and may normalize trailing dots or
        // spaces); a verbatim filesystem path makes those fixture paths resolve as missing files instead of devices.
        let text = path.to_string_lossy();
        let filesystem_path = if text.starts_with(r"\\?\") {
            path.to_path_buf()
        } else if let Some(unc) = text.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{unc}"))
        } else if text.as_bytes().get(1) == Some(&b':') {
            PathBuf::from(format!(r"\\?\{text}"))
        } else {
            path.to_path_buf()
        };
        std::fs::read(filesystem_path)
    }
    #[cfg(not(windows))]
    {
        std::fs::read(path)
    }
}

/// The line `reportVisualsModelPreviewTiming` logs, field by field as in TypeScript: `finiteNumber` + `toFixed(1)`
/// (`formatTiming`), `Math.round(finiteNumber(...))` for the byte counts, the raw `String()` of the counters
/// (`?? 0` only maps `null` and `undefined`), and `toFixed(1)` of the protocol window without `finiteNumber`.
pub(crate) fn format_timing_line(report: &JsValue, timing: Option<&ServeTiming>) -> String {
    let asset_path = report.prop("assetPath").and_then(JsValue::as_str).unwrap_or("<unknown>");
    let main = report.prop("main");
    let ktx2 = report.prop("ktx2");
    let dds = report.prop("dds");
    fn field<'a>(object: Option<&'a JsValue>, name: &str) -> Option<&'a JsValue> {
        object.and_then(|object| object.prop(name))
    }
    let fixed = |value: Option<&JsValue>| to_fixed_1(finite_number(value));
    let integer = |value: Option<&JsValue>| number_to_js_string(js_round(finite_number(value)));
    // `${x ?? 0}`
    let counter = |value: Option<&JsValue>| match value {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => "0".to_string(),
        Some(other) => other.to_js_string(),
    };
    let number = |value: f64| to_fixed_1(finite_number(Some(&JsValue::Number(value))));
    let window = match timing {
        Some(ServeTiming { first_request_start_ms: Some(first), last_response_ready_ms: Some(last), .. }) => {
            to_fixed_1(last - first)
        }
        _ => to_fixed_1(0.0),
    };
    [
        format!("Visuals model preview timing: asset=\"{asset_path}\""),
        format!("total={}ms", fixed(report.prop("totalMs"))),
        format!("exportRoundTrip={}ms", fixed(report.prop("exportRoundTripMs"))),
        format!(
            "main={}ms(queue={},prepareHost={},hostExport={},register={})",
            fixed(field(main, "totalMs")),
            fixed(field(main, "queueWaitMs")),
            fixed(field(main, "prepareHostMs")),
            fixed(field(main, "hostExportMs")),
            fixed(field(main, "registerMs"))
        ),
        format!("glbBytes={}", integer(field(main, "glbBytes"))),
        format!("glbLoad={}ms", fixed(report.prop("gltfLoadMs"))),
        format!("protocolRead={}ms", number(timing.map_or(0.0, |timing| timing.file_read_ms))),
        format!("protocolWindow={window}ms"),
        format!("protocolRequests={}", timing.map_or(0, |timing| timing.request_count)),
        format!("protocolBytes={}", timing.map_or(0, |timing| timing.bytes_read)),
        format!("ddsTextures={}", matches!(field(main, "ddsTextures"), Some(JsValue::Bool(true)))),
        format!("rawDds={}", counter(field(dds, "ddsTextureCount"))),
        format!("rawDdsWall={}ms", fixed(field(dds, "ddsTextureWallMs"))),
        format!("rawDdsBytes={}", integer(field(dds, "ddsBytes"))),
        format!("ddsUploadCpu={}ms", fixed(field(dds, "ddsUploadMs"))),
        format!("ddsCpuDecoded={}", counter(field(dds, "cpuDecodedCount"))),
        format!("rawKtx2={}", counter(field(ktx2, "rawTextureCount"))),
        format!("rawKtx2Wall={}ms", fixed(field(ktx2, "rawTextureWallMs"))),
        format!("zstdDecodeCpu={}ms", fixed(field(ktx2, "zstdDecodeMs"))),
        format!("textureCreateCpu={}ms", fixed(field(ktx2, "textureCreateMs"))),
        format!("textureUploadCpu={}ms", fixed(field(ktx2, "textureUploadMs"))),
        format!("rawCompressedBytes={}", integer(field(ktx2, "compressedBytes"))),
        format!("rawDecodedBytes={}", integer(field(ktx2, "decodedBytes"))),
        format!("sceneSetup={}ms", fixed(report.prop("sceneSetupMs"))),
        format!("firstFrameWait={}ms", fixed(report.prop("firstFrameWaitMs"))),
        format!("firstRender={}ms", fixed(report.prop("firstRenderMs"))),
    ]
    .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js(text: &str) -> JsValue {
        serde_json::from_str(text).unwrap()
    }

    const EMPTY_LINE: &str = "Visuals model preview timing: asset=\"<unknown>\", total=0.0ms, exportRoundTrip=0.0ms, main=0.0ms(queue=0.0,prepareHost=0.0,hostExport=0.0,register=0.0), glbBytes=0, glbLoad=0.0ms, protocolRead=0.0ms, protocolWindow=0.0ms, protocolRequests=0, protocolBytes=0, ddsTextures=false, rawDds=0, rawDdsWall=0.0ms, rawDdsBytes=0, ddsUploadCpu=0.0ms, ddsCpuDecoded=0, rawKtx2=0, rawKtx2Wall=0.0ms, zstdDecodeCpu=0.0ms, textureCreateCpu=0.0ms, textureUploadCpu=0.0ms, rawCompressedBytes=0, rawDecodedBytes=0, sceneSetup=0.0ms, firstFrameWait=0.0ms, firstRender=0.0ms";

    #[test]
    fn an_empty_report_prints_zeros() {
        assert_eq!(format_timing_line(&js("[]"), None), EMPTY_LINE);
        assert_eq!(format_timing_line(&js("{}"), None), EMPTY_LINE);
    }

    #[test]
    fn mime_types_follow_the_table() {
        for (name, mime) in [
            ("model.glb", "model/gltf-binary"),
            ("a.gltf", "model/gltf+json"),
            ("a.bin", "application/octet-stream"),
            ("a.png", "image/png"),
            ("a.jpg", "image/jpeg"),
            ("a.jpeg", "image/jpeg"),
            ("a.webp", "image/webp"),
            ("a.ktx2", "image/ktx2"),
            ("a.dds", "image/vnd-ms.dds"),
            ("A.GLB", "model/gltf-binary"),
            ("UP.PNG", "image/png"),
            ("noext", "application/octet-stream"),
            ("a.unknown", "application/octet-stream"),
            ("..a.bin", "application/octet-stream"),
            (".png", "application/octet-stream"),
            ("a.", "application/octet-stream"),
            ("a..png", "image/png"),
            ("sub/c.png", "image/png"),
        ] {
            assert_eq!(mime_type_for(name), mime, "{name}");
        }
    }

    #[test]
    fn urls_encode_like_encode_uri_component() {
        assert_eq!(
            model_preview_url_with("", "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed", "model.glb"),
            "whmm://model-preview/1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed/model.glb"
        );
        assert_eq!(encode_uri_component("a b/é!~*'()-_."), "a%20b%2F%C3%A9!~*'()-_.");
        assert_eq!(
            model_preview_url_with("http://whmm.localhost", "id", "a b.glb"),
            "http://whmm.localhost/model-preview/id/a%20b.glb"
        );
    }

    #[test]
    fn dirname_and_basename() {
        assert_eq!(dirname("/a/b/model.glb"), "/a/b");
        assert_eq!(basename("/a/b/model.glb"), "model.glb");
        assert_eq!(dirname("model.glb"), ".");
        if cfg!(windows) {
            assert_eq!(dirname("C:\\a\\b\\model.glb"), "C:\\a\\b");
            assert_eq!(basename("C:\\a\\b\\animations.glb"), "animations.glb");
            assert_eq!(dirname("C:\\model.glb"), "C:\\");
        }
    }

    #[test]
    fn posix_guard_keeps_files_inside_the_root() {
        let root = "/u/model-previews/id";
        let segments = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        let inside = |tail: &str| Some(format!("{root}/{tail}"));
        assert_eq!(resolve_preview_file_posix(root, &segments(&["model.glb"])), inside("model.glb"));
        assert_eq!(resolve_preview_file_posix(root, &segments(&["sub", "c.png"])), inside("sub/c.png"));
        // `%2F` decodes to a separator and becomes a sub-path; a backslash is an ordinary character.
        assert_eq!(resolve_preview_file_posix(root, &segments(&["sub/c.png"])), inside("sub/c.png"));
        assert_eq!(resolve_preview_file_posix(root, &segments(&["sub\\c.png"])), inside("sub\\c.png"));
        assert_eq!(resolve_preview_file_posix(root, &segments(&["sub/../model.glb"])), inside("model.glb"));
        for rejected in [
            segments(&[]),
            segments(&[""]),
            segments(&["."]),
            segments(&[".."]),
            segments(&["a", ""]),
            segments(&["..", "x"]),
            segments(&["sub/../../x"]),
            segments(&["/etc/passwd"]),
            segments(&["..a.bin"]),
            segments(&["sub/.."]),
        ] {
            assert_eq!(resolve_preview_file_posix(root, &rejected), None, "{rejected:?}");
        }
    }
}
