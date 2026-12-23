//! Recursive delete for Linux that cannot leave the folder it was asked to remove.
//!
//! - The tree is checked completely before anything is deleted: no other file system, no mount point (bind mounts
//!   included, by mount id), no protected folder inside it (by device and inode), no folder without write permission.
//! - Every entry is classified and then used through one descriptor (`openat` with `O_PATH | O_NOFOLLOW`), and removals
//!   are `unlinkat` relative to the parent's descriptor, so a folder swapped for a link is never walked into.
//! - A link is removed as a link. Nothing is opened for reading or writing, and no permission is ever changed.
//!
//! What remains possible: a folder another process moves out of the tree while it is being emptied is still emptied, and
//! what another process moves or writes into the tree while the delete runs is deleted with it.

use std::ffi::{CString, OsStr};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Deeper trees are refused: each level holds a descriptor.
const MAX_DEPTH: usize = 128;

#[derive(Debug)]
pub enum RemoveError {
    /// Nothing was deleted.
    Refused(String),
    /// The delete stopped part of the way.
    Failed(io::Error),
}

impl RemoveError {
    pub fn into_io(self) -> io::Error {
        match self {
            Self::Refused(reason) => io::Error::other(reason),
            Self::Failed(error) => error,
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// `$HOME` and the home folder of the password database.
pub fn home_folders() -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = std::env::var_os("HOME").map(PathBuf::from).into_iter().collect();
    // SAFETY: `getpwuid_r` fills `pwd` and `buffer`, which outlive the read of `pw_dir`.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buffer = vec![0u8; 16384];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let status = libc::getpwuid_r(libc::geteuid(), &mut pwd, buffer.as_mut_ptr().cast(), buffer.len(), &mut result);
        if status == 0 && !result.is_null() && !pwd.pw_dir.is_null() {
            let dir = std::ffi::CStr::from_ptr(pwd.pw_dir).to_bytes().to_vec();
            homes.push(PathBuf::from(std::ffi::OsString::from_vec(dir)));
        }
    }
    #[cfg(test)]
    homes.extend(TEST_HOME.with(|home| home.borrow().clone()));
    homes.retain(|home| home.is_absolute());
    homes
}

type Identity = (u64, u64);

fn identity(metadata: &fs::Metadata) -> Identity {
    (metadata.dev(), metadata.ino())
}

/// The entry itself and, when it is a link, what it leads to.
fn identities(path: &Path) -> impl Iterator<Item = Identity> {
    [fs::symlink_metadata(path), fs::metadata(path)].into_iter().flatten().map(|metadata| identity(&metadata))
}

/// `/`, a protected folder, or a folder that holds one (by name, or by device and inode, which also sees case-insensitive
/// folders, bind mounts and linked roots). `path` is absolute with no `.` or `..`; its final entry is not followed.
pub fn check_not_protected(path: &Path, protected: &[PathBuf]) -> Result<(), RemoveError> {
    let refuse = || Err(RemoveError::Refused("that path is a protected folder".to_owned()));
    if path.parent().is_none() || protected.iter().any(|root| root.starts_with(path)) {
        return refuse();
    }
    let Ok(metadata) = fs::symlink_metadata(path) else { return Ok(()) };
    let own = identity(&metadata);
    if protected.iter().flat_map(|root| root.ancestors()).any(|folder| identities(folder).any(|other| other == own)) {
        return refuse();
    }
    Ok(())
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name contains a NUL byte"))
}

/// A descriptor of the entry itself (`O_PATH`: a link is not followed and a pipe or device is not opened).
fn open_entry(dir: &File, name: &OsStr) -> io::Result<File> {
    let name = c_name(name)?;
    // SAFETY: `name` is NUL terminated and `dir` is an open descriptor.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// The folder a path is in; links on the way are followed, as configured roots may contain them.
fn open_parent(path: &Path) -> io::Result<File> {
    let name = c_name(path.as_os_str())?;
    // SAFETY: `name` is NUL terminated.
    let fd = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn unlink_at(dir: &File, name: &OsStr, folder: bool) -> io::Result<()> {
    let name = c_name(name)?;
    // SAFETY: `name` is NUL terminated and `dir` is an open descriptor.
    let status = unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), if folder { libc::AT_REMOVEDIR } else { 0 }) };
    if status == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn writable(dir: &File) -> io::Result<()> {
    // SAFETY: a constant NUL terminated name relative to an open descriptor.
    let status = unsafe { libc::faccessat(dir.as_raw_fd(), c".".as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) };
    if status == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The names in the folder behind the descriptor (not behind its path, which may have changed).
fn names(dir: &File) -> io::Result<Vec<std::ffi::OsString>> {
    fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?.map(|entry| entry.map(|entry| entry.file_name())).collect()
}

fn mount_id(file: &File) -> io::Result<u64> {
    let text = fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
    text.lines()
        .find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| io::Error::other("the mount of an entry cannot be read"))
}

struct Walk {
    device: u64,
    mount: u64,
    protected: Vec<Identity>,
    removed: usize,
    #[cfg(test)]
    after_check: Option<Box<dyn FnOnce()>>,
}

impl Walk {
    /// Opens one entry and proves it belongs to the tree.
    fn entry(&self, dir: &File, name: &OsStr, shown: &Path) -> io::Result<(File, fs::Metadata)> {
        let file = open_entry(dir, name)?;
        let metadata = file.metadata()?;
        let what = if metadata.dev() != self.device || mount_id(&file)? != self.mount {
            "is another file system or a mount point"
        } else if self.protected.contains(&identity(&metadata)) {
            "is a protected folder"
        } else {
            return Ok((file, metadata));
        };
        Err(io::Error::other(format!("{} {what}", shown.display())))
    }

    /// Reads the whole tree and changes nothing.
    fn check(&self, dir: &File, shown: &Path, depth: usize) -> io::Result<()> {
        let context = |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", shown.display()));
        if depth > MAX_DEPTH {
            return Err(context(io::Error::other("the folders are nested too deeply")));
        }
        let names = names(dir).map_err(context)?;
        if !names.is_empty() {
            writable(dir).map_err(context)?;
        }
        for name in names {
            let shown = shown.join(&name);
            let (file, metadata) = self.entry(dir, &name, &shown)?;
            if metadata.is_dir() {
                self.check(&file, &shown, depth + 1)?;
            }
        }
        Ok(())
    }

    fn empty(&mut self, dir: &File, shown: &Path, depth: usize) -> io::Result<()> {
        let context = |shown: &Path, error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", shown.display()));
        if depth > MAX_DEPTH {
            return Err(context(shown, io::Error::other("the folders are nested too deeply")));
        }
        for name in names(dir).map_err(|error| context(shown, error))? {
            let shown = shown.join(&name);
            let (file, metadata) = match self.entry(dir, &name, &shown) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                other => other?,
            };
            if metadata.is_dir() {
                self.empty(&file, &shown, depth + 1)?;
            }
            // `unlinkat` never follows: a folder swapped for a link by now is refused (with `AT_REMOVEDIR`).
            unlink_at(dir, &name, metadata.is_dir()).map_err(|error| context(&shown, error))?;
            self.removed += 1;
        }
        Ok(())
    }
}

fn remove_tree_with(
    path: &Path,
    protected: &[PathBuf],
    #[cfg(test)] after_check: Option<Box<dyn FnOnce()>>,
) -> Result<(), RemoveError> {
    let refuse = |reason: String| RemoveError::Refused(format!("{reason}; nothing was deleted"));
    if !path.is_absolute() || path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir)) {
        return Err(refuse("the folder path is not a plain absolute path".to_owned()));
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(refuse("that path is a protected folder".to_owned()));
    };
    let mut protected_paths = protected.to_vec();
    protected_paths.extend(home_folders());
    check_not_protected(path, &protected_paths)?;

    let failed = |error: io::Error| refuse(format!("{}: {error}", path.display()));
    let parent = match open_parent(parent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(failed)?,
    };
    let top = match open_entry(&parent, name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(failed)?,
    };
    let metadata = top.metadata().map_err(failed)?;
    if !metadata.is_dir() {
        return Err(refuse(format!("{} is not a folder", path.display())));
    }
    let mut walk = Walk {
        device: parent.metadata().map_err(failed)?.dev(),
        mount: mount_id(&parent).map_err(failed)?,
        protected: protected_paths.iter().flat_map(|root| identities(root)).collect(),
        removed: 0,
        #[cfg(test)]
        after_check,
    };
    let (top, _) = walk.entry(&parent, name, path).map_err(|error| refuse(error.to_string()))?;
    writable(&parent).map_err(failed)?;
    walk.check(&top, path, 0).map_err(|error| refuse(error.to_string()))?;
    #[cfg(test)]
    if let Some(hook) = walk.after_check.take() {
        hook();
    }
    walk.empty(&top, path, 0)
        .and_then(|()| unlink_at(&parent, name, true).map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))))
        .map_err(|error| {
            RemoveError::Failed(io::Error::new(
                error.kind(),
                format!("only part of the folder was deleted ({} entries removed, the rest is still there): {error}", walk.removed),
            ))
        })
}

/// Removes the folder `path` with everything in it; a missing folder is fine. `protected` are folders that must survive
/// (the home folders are always among them). A link or file of that name is refused.
pub fn remove_tree(path: &Path, protected: &[PathBuf]) -> Result<(), RemoveError> {
    remove_tree_with(
        path,
        protected,
        #[cfg(test)]
        None,
    )
}

#[cfg(test)]
mod tests;
