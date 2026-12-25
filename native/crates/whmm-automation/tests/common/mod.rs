#![allow(dead_code, reason = "each test binary uses a part of these helpers")]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::{CancelToken, Context};

/// A folder of its own, removed with the value.
pub struct Workspace(pub PathBuf);

impl Workspace {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("whmm-automation-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // Canonical, so that expected paths match what the policy returns.
        let real = root.canonicalize().unwrap().to_string_lossy().into_owned();
        Workspace(real.strip_prefix("\\\\?\\").unwrap_or(&real).into())
    }

    pub fn path(&self, relative: &str) -> String {
        relative
            .split('/')
            .fold(self.0.clone(), |path, part| path.join(part))
            .to_string_lossy()
            .into_owned()
    }

    pub fn write(&self, relative: &str, content: &[u8]) -> String {
        let path = self.path(relative);
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn mkdir(&self, relative: &str) -> String {
        let path = self.path(relative);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// A WH3 mod pack with these entries, each holding `-- <name>`.
    pub fn pack(&self, relative: &str, names: &[&str]) -> String {
        let mut index = Vec::new();
        let mut payloads = Vec::new();
        for name in names {
            let payload = format!("-- {name}");
            index.extend((payload.len() as i32).to_le_bytes());
            index.push(0);
            index.extend(name.as_bytes());
            index.push(0);
            payloads.extend(payload.bytes());
        }
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, names.len() as i32, index.len() as i32, 0x7fff_ffff] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(index);
        bytes.extend(payloads);
        self.write(relative, &bytes)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A context limited to these roots, with an empty environment.
pub fn context(read: Option<&[&str]>, write: Option<&[&str]>) -> Context {
    let owned = |roots: &[&str]| roots.iter().map(|r| r.to_string()).collect();
    let mut context = Context::new(FilesystemPolicy::new(
        read.map(owned),
        write.map(owned),
        CancelToken::default(),
    ));
    context.environment.clear();
    context
}

/// A link to a folder: a symlink, or a junction on Windows, which needs no privilege.
pub fn link_dir(target: &str, link: &str) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J", link, target])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
}
