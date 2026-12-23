//! Where the launch finds the files that ship with the application, for both shells: the ONNX Runtime library, the
//! WH3AssetHost executable and the vanilla compression table. One resolver per file: an explicit path first (the
//! shell's or a test's), then the places a packaged Electron app, a packaged Tauri app and a development checkout
//! put it. T6c packages the files; this only looks.
use std::path::{Path, PathBuf};

/// The `onnxruntime-node` library for the current OS and architecture. Candidate roots mirror
/// `src/utility/onnxRuntimePath.ts`, with the direct executable directory also used by Tauri.
pub fn staged_onnx_runtime(exe_dir: &str, is_packaged: bool) -> Option<String> {
    let (platform, arch, library) = runtime_target()?;
    let package_suffix = Path::new("node_modules")
        .join("onnxruntime-node")
        .join("bin")
        .join("napi-v6")
        .join(platform)
        .join(arch)
        .join(library);
    let exe_dir = Path::new(exe_dir);
    let mut candidates = vec![
        exe_dir.join("resources/app/.webpack").join(&package_suffix),
        exe_dir
            .join("../Resources/app/.webpack")
            .join(&package_suffix),
        exe_dir.join(library),
        exe_dir.join(".webpack").join(&package_suffix),
    ];
    if let Some(root) = development_root(is_packaged) {
        candidates.push(root.join(".webpack").join(&package_suffix));
        candidates.push(root.join(&package_suffix));
        candidates.push(root.join("../").join(&package_suffix));
    }
    first_file(candidates.into_iter()).map(|path| path.to_string_lossy().into_owned())
}

fn runtime_target() -> Option<(&'static str, &'static str, &'static str)> {
    let (platform, library) = match std::env::consts::OS {
        "windows" => ("win32", "onnxruntime.dll"),
        "linux" => ("linux", "libonnxruntime.so.1"),
        "macos" => ("darwin", "libonnxruntime.1.dylib"),
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "arm" => "arm",
        _ => return None,
    };
    Some((platform, arch, library))
}

fn first_file(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|path| path.is_file())
}

/// The repository this binary was built from, for development only (the crate lives in `native/crates/whmm-backend`).
/// A packaged app has none: it looks only inside its own folder, never at paths of the build machine.
pub(crate) fn development_root(is_packaged: bool) -> Option<PathBuf> {
    (!is_packaged).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}

/// `resolveWh3AssetHostExecutablePath`: the explicit path, `WH3_ASSET_HOST_PATH`, the bundled
/// `resources/WH3AssetHost/WH3AssetHost.exe`, then the development copies (`tools/WH3AssetHost` of the repository and the
/// asset editor's build output beside it). A packaged app takes only the explicit path and its bundled copy.
pub(crate) fn asset_host(explicit: Option<&Path>, exe_dir: &str, is_packaged: bool) -> Option<PathBuf> {
    const HOST: &str = "WH3AssetHost.exe";
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(explicit.map(Path::to_path_buf));
    if let Some(configured) = std::env::var_os("WH3_ASSET_HOST_PATH").filter(|_| !is_packaged) {
        let configured = PathBuf::from(configured.to_string_lossy().trim().to_owned());
        if !configured.as_os_str().is_empty() {
            candidates.push(configured);
        }
    }
    let exe_dir = Path::new(exe_dir);
    candidates.push(exe_dir.join("resources").join("WH3AssetHost").join(HOST));
    candidates.push(exe_dir.join("WH3AssetHost").join(HOST));
    if let Some(root) = development_root(is_packaged) {
        candidates.push(root.join("tools").join("WH3AssetHost").join(HOST));
        let project = root
            .join("..")
            .join("assedFork")
            .join("Tools")
            .join("WH3AssetHost")
            .join("bin");
        for build in ["Debug", "Release"] {
            candidates.push(project.join(build).join("net10.0-windows").join(HOST));
        }
        candidates.push(
            project
                .join("Release")
                .join("net10.0-windows")
                .join("win-x64")
                .join(HOST),
        );
        candidates.push(
            project
                .join("Release")
                .join("net10.0-windows")
                .join("win-x64")
                .join("publish")
                .join(HOST),
        );
    }
    first_file(candidates)
}

const COMPRESSION_CSV: &str = "vanilla-pack-compression-by-extension.csv";

/// `getVanillaCompressionCsvPath`: the explicit path, then `scripts/out` of the working directory, the packaged
/// resources and the repository. A packaged app takes only the explicit path and its own folder.
pub(super) fn compression_csv(explicit: Option<&Path>, exe_dir: &str, is_packaged: bool) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(explicit.map(Path::to_path_buf));
    if let Some(cwd) = std::env::current_dir().ok().filter(|_| !is_packaged) {
        candidates.push(cwd.join("scripts").join("out").join(COMPRESSION_CSV));
    }
    let exe_dir = Path::new(exe_dir);
    candidates.push(
        exe_dir
            .join("resources")
            .join("scripts")
            .join("out")
            .join(COMPRESSION_CSV),
    );
    candidates.push(exe_dir.join("scripts").join("out").join(COMPRESSION_CSV));
    if let Some(root) = development_root(is_packaged) {
        candidates.push(root.join("scripts").join("out").join(COMPRESSION_CSV));
    }
    first_file(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packaged_app_looks_only_inside_its_own_folder() {
        let empty = crate::app::state::test_support::temp_dir("launch-resources-packaged");
        let exe_dir = empty.to_string_lossy();
        // The repository has this file, so development finds it and a packaged app must not.
        assert!(compression_csv(None, &exe_dir, false).is_some());
        assert_eq!(compression_csv(None, &exe_dir, true), None);
        assert_eq!(asset_host(None, &exe_dir, true), None);
        assert_eq!(staged_onnx_runtime(&exe_dir, true), None);
        assert_eq!(development_root(true), None);
    }

    #[test]
    fn explicit_paths_win_and_staged_onnx_runtime_uses_electron_layout() {
        let dir = crate::app::state::test_support::temp_dir("launch-resources");
        let host = dir.join("WH3AssetHost.exe");
        std::fs::write(&host, b"x").unwrap();
        assert_eq!(asset_host(Some(&host), "/nowhere", true), Some(host.clone()));
        let csv = dir.join("table.csv");
        std::fs::write(&csv, b"x").unwrap();
        assert_eq!(compression_csv(Some(&csv), "/nowhere", true), Some(csv));
        let Some((platform, arch, library)) = runtime_target() else {
            return;
        };
        let path = dir
            .join("resources/app/.webpack/node_modules/onnxruntime-node/bin/napi-v6")
            .join(platform)
            .join(arch)
            .join(library);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        // Compared as paths: the candidates are joined with `/` inside a component, so the separators may differ.
        assert_eq!(
            staged_onnx_runtime(&dir.to_string_lossy(), true).map(PathBuf::from),
            Some(path)
        );
    }
}
