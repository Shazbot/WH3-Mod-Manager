//! Node-compatible file identity for the vanilla caches: `path.resolve` + `fs.realpathSync.native` (on-disk casing, no
//! `\\?\`) and `fs.statSync(p, {bigint: true})` (`dev`, `ino`, `ctimeNs`, `mtimeNs`, `size`), the inputs of
//! `getCanonicalFileIdentity` (`src/vanillaCacheIdentity.ts`). std exposes no stable ctime, volume serial or file index
//! on Windows, so the Windows build asks kernel32 for them as `workshop_staging.rs` does: `GetFileInformationByHandle`
//! for the volume serial number and the 64-bit file index, `GetFileInformationByHandleEx(FileBasicInfo)` for the
//! ChangeTime and LastWriteTime. Times are Unix-epoch nanoseconds (`(FILETIME - 116444736000000000) * 100`), as libuv
//! converts them.
use std::io;
use std::path::Path;

/// What `fs.statSync(path, {bigint: true})` reports for a path (symbolic links and junctions followed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RawStat {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub is_file: bool,
}

#[cfg(windows)]
pub(crate) fn stat(path: &Path) -> io::Result<RawStat> {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    struct ByHandleInfo {
        attributes: u32,
        creation: FileTime,
        access: FileTime,
        write: FileTime,
        volume: u32,
        size_high: u32,
        size_low: u32,
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[repr(C)]
    struct BasicInfo {
        creation: i64,
        access: i64,
        write: i64,
        change: i64,
        attributes: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut c_void, info: *mut ByHandleInfo) -> i32;
        fn GetFileInformationByHandleEx(handle: *mut c_void, class: i32, info: *mut c_void, size: u32) -> i32;
    }
    const FILE_BASIC_INFO: i32 = 0;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const UNIX_EPOCH_AS_FILETIME: i128 = 116_444_736_000_000_000;
    // FILE_READ_ATTRIBUTES; share everything; BACKUP_SEMANTICS so a directory can be opened too.
    let file = std::fs::OpenOptions::new().access_mode(0x80).share_mode(0x7).custom_flags(0x0200_0000).open(path)?;
    let mut by_handle = std::mem::MaybeUninit::<ByHandleInfo>::uninit();
    let mut basic = std::mem::MaybeUninit::<BasicInfo>::uninit();
    // SAFETY: `file` owns a valid handle; both out pointers address writable storage of the documented ABI size
    // (BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO) and are only read after the call reports success.
    let (by_handle, basic) = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), by_handle.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_BASIC_INFO,
            basic.as_mut_ptr().cast(),
            std::mem::size_of::<BasicInfo>() as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        (by_handle.assume_init(), basic.assume_init())
    };
    let to_ns = |ticks: i64| (i128::from(ticks) - UNIX_EPOCH_AS_FILETIME) * 100;
    Ok(RawStat {
        dev: u64::from(by_handle.volume),
        ino: (u64::from(by_handle.index_high) << 32) | u64::from(by_handle.index_low),
        size: (u64::from(by_handle.size_high) << 32) | u64::from(by_handle.size_low),
        mtime_ns: to_ns(basic.write),
        ctime_ns: to_ns(basic.change),
        is_file: by_handle.attributes & FILE_ATTRIBUTE_DIRECTORY == 0,
    })
}

#[cfg(not(windows))]
pub(crate) fn stat(path: &Path) -> io::Result<RawStat> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path)?;
        Ok(RawStat {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.size(),
            mtime_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
            ctime_ns: i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
            is_file: meta.is_file(),
        })
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::metadata(path)?;
        let ns = |time: io::Result<std::time::SystemTime>| {
            time.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128)
        };
        Ok(RawStat { dev: 0, ino: 0, size: meta.len(), mtime_ns: ns(meta.modified()), ctime_ns: ns(meta.modified()), is_file: meta.is_file() })
    }
}

/// `path.resolve(p)` for one argument: absolute, separators normalised, `.` and `..` folded, no trailing separator.
pub(crate) fn node_resolve(path: &str) -> String {
    let cwd = || std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    if cfg!(windows) {
        let text = path.replace('/', "\\");
        let (root, rest) = split_windows_root(&text);
        let (root, rest) = match root {
            Some(root) => (root, rest.to_string()),
            None => {
                // Relative (or rooted without a drive): resolve against the current directory.
                let base = cwd().replace('/', "\\");
                let (base_root, base_rest) = split_windows_root(&base);
                let base_root = base_root.unwrap_or_default();
                if let Some(stripped) = text.strip_prefix('\\') {
                    (base_root, stripped.to_string())
                } else {
                    (base_root, format!("{base_rest}\\{text}"))
                }
            }
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in rest.split('\\') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        format!("{root}{}", parts.join("\\"))
    } else {
        let absolute = if path.starts_with('/') { path.to_string() } else { format!("{}/{path}", cwd()) };
        let mut parts: Vec<&str> = Vec::new();
        for part in absolute.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        format!("/{}", parts.join("/"))
    }
}

/// `(root, rest)` of a backslash-separated Windows path: `C:\`, `\\server\share\` or none.
fn split_windows_root(text: &str) -> (Option<String>, &str) {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let rest = text[2..].trim_start_matches('\\');
        return (Some(format!("{}\\", &text[..2])), rest);
    }
    if let Some(unc) = text.strip_prefix("\\\\") {
        let mut parts = unc.splitn(3, '\\');
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            if !server.is_empty() && !share.is_empty() {
                return (Some(format!("\\\\{server}\\{share}\\")), parts.next().unwrap_or(""));
            }
        }
    }
    (None, text)
}

/// `fs.realpathSync.native(resolved)`: links followed, on-disk casing, the `\\?\` prefix libuv strips removed.
fn real_path(resolved: &str) -> Option<String> {
    let real = std::fs::canonicalize(resolved).ok()?.to_string_lossy().into_owned();
    if !cfg!(windows) {
        return Some(real);
    }
    if let Some(unc) = real.strip_prefix("\\\\?\\UNC\\") {
        return Some(format!("\\\\{unc}"));
    }
    if let Some(local) = real.strip_prefix("\\\\?\\") {
        let bytes = local.as_bytes();
        // Only `X:\...` is stripped, as libuv does; a volume GUID path is an error there, so the caller falls back.
        return (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
            .then(|| local.to_string());
    }
    Some(real)
}

/// `canonicalizeExistingPath`: `path.resolve`, then the native real path, falling back to the resolved path.
pub(crate) fn canonical_path(path: &str) -> String {
    let resolved = node_resolve(path);
    real_path(&resolved).unwrap_or(resolved)
}

/// `getCanonicalFileIdentity`: the canonical path and the stat of a regular file there.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileIdentity {
    pub path: String,
    pub stat: RawStat,
}

impl FileIdentity {
    /// `Number(mtimeNs) / 1_000_000` (recipe B; never `stats.mtimeMs`).
    pub fn mtime_ms(&self) -> f64 {
        self.stat.mtime_ns as f64 / 1_000_000.0
    }
}

pub(crate) fn canonical_file_identity(path: &str) -> Option<FileIdentity> {
    let canonical = canonical_path(path);
    let stat = stat(Path::new(&canonical)).ok()?;
    stat.is_file.then_some(FileIdentity { path: canonical, stat })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::process::Command;

    const NODE_SCRIPT: &str = "const fs=require('fs'),path=require('path');const p=path.resolve(process.argv[1]);let real;try{real=fs.realpathSync.native(p)}catch{real=p}let s;try{s=fs.statSync(real,{bigint:true})}catch{}console.log(JSON.stringify({resolved:p,real,stat:s&&{size:s.size.toString(),dev:s.dev.toString(),ino:s.ino.toString(),mtimeNs:s.mtimeNs.toString(),ctimeNs:s.ctimeNs.toString(),isFile:s.isFile()}}))";

    /// Node's answer for `path`, or `None` when Node cannot be run here.
    fn node(path: &str) -> Option<Value> {
        let output = Command::new("node").arg("-e").arg(NODE_SCRIPT).arg(path).output().ok()?;
        output.status.success().then(|| serde_json::from_slice(&output.stdout).expect("Node prints JSON"))
    }

    fn assert_equals_node(path: &str) {
        let Some(expected) = node(path) else {
            eprintln!("skipped: node is not available");
            return;
        };
        let canonical = canonical_path(path);
        assert_eq!(canonical, expected["real"].as_str().unwrap(), "canonical path of {path}");
        assert_eq!(node_resolve(path), expected["resolved"].as_str().unwrap(), "resolve of {path}");
        let identity = canonical_file_identity(path).expect("a regular file");
        let stat = &expected["stat"];
        assert_eq!(identity.path, expected["real"].as_str().unwrap());
        assert_eq!(identity.stat.size.to_string(), stat["size"].as_str().unwrap(), "size");
        assert_eq!(identity.stat.dev.to_string(), stat["dev"].as_str().unwrap(), "dev");
        assert_eq!(identity.stat.ino.to_string(), stat["ino"].as_str().unwrap(), "ino");
        assert_eq!(identity.stat.mtime_ns.to_string(), stat["mtimeNs"].as_str().unwrap(), "mtimeNs");
        assert_eq!(identity.stat.ctime_ns.to_string(), stat["ctimeNs"].as_str().unwrap(), "ctimeNs");
        let node_mtime_ns: f64 = stat["mtimeNs"].as_str().unwrap().parse().unwrap();
        assert_eq!(identity.mtime_ms(), node_mtime_ns / 1_000_000.0, "recipe B mtimeMs");
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-fileid-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stat_of_a_temp_file_equals_node() {
        let dir = temp_dir("stat");
        let file = dir.join("Sample.bin");
        std::fs::write(&file, vec![7u8; 12345]).unwrap();
        assert_equals_node(&file.to_string_lossy());
        // A relative-looking spelling with `.` and `..` folds the same way.
        let dotted = format!("{}{}.{}x{}..{}Sample.bin", dir.display(), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
        assert_equals_node(&dotted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directories_and_missing_paths_are_not_files() {
        let dir = temp_dir("kinds");
        assert!(canonical_file_identity(&dir.to_string_lossy()).is_none());
        let missing = dir.join("nope.bin");
        assert!(canonical_file_identity(&missing.to_string_lossy()).is_none());
        // A missing path keeps the resolved spelling (the TypeScript fallback).
        assert_eq!(canonical_path(&missing.to_string_lossy()), node_resolve(&missing.to_string_lossy()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A junction (Windows) or symlink to a folder, then a wrong-case input path through it.
    #[test]
    fn junction_and_wrong_case_input_equal_node() {
        let dir = temp_dir("junction");
        let real = dir.join("RealFolder");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("Data.pack"), b"pack").unwrap();
        let link = dir.join("Link");
        let made = if cfg!(windows) {
            Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&real).output().map(|o| o.status.success()).unwrap_or(false)
        } else {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&real, &link).is_ok()
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        if made {
            let through_link = link.join("Data.pack").to_string_lossy().into_owned();
            assert_equals_node(&through_link);
            assert!(canonical_path(&through_link).ends_with("RealFolder\\Data.pack") || canonical_path(&through_link).ends_with("RealFolder/Data.pack"));
            if cfg!(windows) {
                let wrong_case = through_link.to_lowercase();
                assert_equals_node(&wrong_case);
                assert!(canonical_path(&wrong_case).ends_with("RealFolder\\Data.pack"), "{}", canonical_path(&wrong_case));
                assert!(!canonical_path(&wrong_case).starts_with("\\\\?\\"));
            }
            if cfg!(windows) {
                // `rmdir` removes the junction itself, never its target.
                let _ = Command::new("cmd").args(["/C", "rmdir"]).arg(&link).output();
            } else {
                let _ = std::fs::remove_file(&link);
            }
        } else {
            eprintln!("skipped: cannot create a junction or symlink here");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Read only: the installed WH3 `db.pack`, when this machine has one.
    #[test]
    fn installed_db_pack_equals_node() {
        let path = std::env::var("WHMM_WH3_DB_PACK")
            .unwrap_or_else(|_| "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\db.pack".to_string());
        if !Path::new(&path).is_file() {
            eprintln!("skipped: {path} is not installed");
            return;
        }
        assert_equals_node(&path);
        assert_equals_node(&path.to_uppercase());
        if let Some(identity) = canonical_file_identity(&path) {
            eprintln!("installed db.pack: {identity:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn resolve_handles_drive_unc_and_slashes() {
        assert_eq!(node_resolve("C:/a/./b/../c/"), "C:\\a\\c");
        assert_eq!(node_resolve("C:\\"), "C:\\");
        assert_eq!(node_resolve("c:\\x\\..\\..\\y"), "c:\\y");
        assert_eq!(node_resolve("\\\\server\\share\\a\\..\\b"), "\\\\server\\share\\b");
    }
}
