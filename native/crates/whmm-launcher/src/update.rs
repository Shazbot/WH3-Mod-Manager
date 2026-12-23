//! The helper of the in-app updater on Linux (docs/NATIVE.md, "App updater on Linux"): `wh3mm --apply-update <plan>`
//! replaces the installed files once the app has closed, `--repair-update` undoes an interrupted replacement.
//!
//! Every replaced file keeps a second hard link in a backup folder and the new file is renamed over it, so no file of
//! the installation is ever missing, the launcher included. The journal lists everything before anything changes.
use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const APPLY_FLAG: &str = "--apply-update";
pub const REPAIR_FLAG: &str = "--repair-update";
const BACKUP_PREFIX: &str = ".wh3mm-update-backup-";
/// The files of the package (`scripts/package-tauri-linux.cjs`): what an update may remove is only what it lists.
const FILE_LIST: &str = "package-files.txt";
const JOURNAL: &str = "journal.txt";
const LAUNCHER: &str = "wh3mm";
const APP: &str = "wh3mm-app";

const LOCK_SHARED: i32 = 1;
const LOCK_EXCLUSIVE: i32 = 2;
const LOCK_NONBLOCKING: i32 = 4;

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
    fn setsid() -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
}

/// Called before every step that changes something; an error there is a failure of that step (tests).
pub type Hook<'a> = &'a mut dyn FnMut(&str) -> io::Result<()>;

/// A lock that lasts as long as the returned file is open. `None`: somebody else holds it.
pub fn lock(path: &Path, exclusive: bool) -> Option<fs::File> {
    let file = fs::File::open(path).ok()?;
    let kind = if exclusive {
        LOCK_EXCLUSIVE
    } else {
        LOCK_SHARED
    };
    // SAFETY: a descriptor this function owns.
    let locked = unsafe { flock(file.as_raw_fd(), kind | LOCK_NONBLOCKING) } == 0;
    // A file system without locks does not keep anybody out.
    (locked || io::Error::last_os_error().kind() != io::ErrorKind::WouldBlock).then_some(file)
}

// ---- Journal and swap ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Folder,
    Replace,
    New,
    Remove,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Folder => "dir",
            Kind::Replace => "replace",
            Kind::New => "new",
            Kind::Remove => "remove",
        }
    }
}

#[derive(Debug)]
struct Entry {
    kind: Kind,
    relative: String,
}

#[derive(Debug)]
pub enum Outcome {
    Installed,
    /// Nothing changed, or every change was undone.
    Unchanged(String),
    /// The previous version could not be restored; the originals are in the backup folder.
    Broken {
        backup: PathBuf,
        reason: String,
    },
}

fn context(what: &str, path: &Path) -> impl FnOnce(io::Error) -> io::Error {
    let text = format!("{what} {}", path.display());
    move |error| io::Error::new(error.kind(), format!("{text}: {error}"))
}

/// A few errors pass by themselves.
fn retry<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const EINTR: i32 = 4;
    const EAGAIN: i32 = 11;
    const EBUSY: i32 = 16;
    const ETXTBSY: i32 = 26;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match operation() {
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(EINTR | EAGAIN | EBUSY | ETXTBSY)
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(context("cannot read", path)(error)),
    }
}

/// A relative path of plain names: nothing that could lead out of the folder.
fn is_plain(relative: &str) -> bool {
    !relative.is_empty()
        && Path::new(relative)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Folders (parents first) and files of the unpacked update.
fn walk(source: &Path) -> io::Result<(Vec<String>, Vec<String>)> {
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    let mut pending = vec![PathBuf::new()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(source.join(&folder))? {
            let entry = entry?;
            let relative = folder.join(entry.file_name());
            let name = relative
                .to_str()
                .filter(|name| !name.contains('\n'))
                .ok_or_else(|| io::Error::other("the update has an unusual file name"))?
                .to_owned();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(name);
                pending.push(relative);
            } else if kind.is_file() {
                files.push(name);
            } else {
                return Err(io::Error::other(format!("{name} is not a regular file")));
            }
        }
    }
    folders.sort();
    // The app, then the launcher, go last.
    files.sort_by_key(|name| (name == LAUNCHER, name == APP, name.clone()));
    Ok((folders, files))
}

/// Files of the installed package under `lib/` that the update does not have: an old library or GTK module left there
/// could be loaded by the new version. Everything else that the update lacks stays, the user's files among it.
fn outdated(app_dir: &Path, new_files: &[String]) -> io::Result<Vec<String>> {
    let list = fs::read_to_string(app_dir.join(FILE_LIST))
        .map_err(context("cannot read", &app_dir.join(FILE_LIST)))?;
    let new: HashSet<&str> = new_files.iter().map(String::as_str).collect();
    let mut outdated = Vec::new();
    for name in list.lines() {
        if name.starts_with("lib/")
            && is_plain(name)
            && !new.contains(name)
            // A link, or anything behind one, is left alone.
            && is_real(app_dir, name)?
        {
            outdated.push(name.to_owned());
        }
    }
    Ok(outdated)
}

fn is_real(app_dir: &Path, relative: &str) -> io::Result<bool> {
    let mut path = app_dir.to_path_buf();
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let last = parts.peek().is_none();
        match metadata(&path)? {
            Some(found) if last => return Ok(found.is_file()),
            Some(found) if found.is_dir() => {}
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// Everything that could be written through or over is refused before anything changes.
fn plan_entries(app_dir: &Path, folders: &[String], files: &[String]) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for relative in folders {
        let target = app_dir.join(relative);
        match metadata(&target)? {
            None => entries.push(Entry {
                kind: Kind::Folder,
                relative: relative.clone(),
            }),
            Some(found) if found.is_dir() => {}
            Some(found) => {
                let what = if found.is_symlink() { "link" } else { "file" };
                return Err(io::Error::other(format!(
                    "{} is a {what}, but the update has a folder there",
                    target.display()
                )));
            }
        }
    }
    for relative in files {
        let target = app_dir.join(relative);
        let kind = match metadata(&target)? {
            None => Kind::New,
            Some(found) if found.is_file() => Kind::Replace,
            Some(found) => {
                let what = if found.is_symlink() { "link" } else { "folder" };
                return Err(io::Error::other(format!(
                    "{} is a {what}, but the update has a file there",
                    target.display()
                )));
            }
        };
        entries.push(Entry {
            kind,
            relative: relative.clone(),
        });
    }
    for relative in outdated(app_dir, files)? {
        entries.push(Entry {
            kind: Kind::Remove,
            relative,
        });
    }
    Ok(entries)
}

fn temporary(target: &Path, token: &str) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(format!(".wh3mm-new-{token}"));
    PathBuf::from(name)
}

fn sync(path: &Path) -> io::Result<()> {
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(context("cannot flush", path))
}

/// The folders of `entries`' files below `root`, `root` included.
fn parents<'a>(root: &Path, entries: impl Iterator<Item = &'a Entry>) -> BTreeSet<PathBuf> {
    let mut folders = BTreeSet::from([root.to_path_buf()]);
    for entry in entries {
        let mut relative = Path::new(&entry.relative).parent();
        while let Some(folder) = relative {
            folders.insert(root.join(folder));
            relative = folder.parent();
        }
    }
    folders
}

/// A second name for the original; on a file system without hard links, an exact copy that appears complete or not at all.
fn keep(target: &Path, backup: &Path) -> io::Result<()> {
    if fs::hard_link(target, backup).is_ok() {
        return Ok(());
    }
    let partial = temporary(backup, "part");
    fs::copy(target, &partial)?;
    let original = fs::metadata(target)?;
    let file = fs::File::options().read(true).open(&partial)?;
    // Times are kept where the file system lets them be set.
    if let Ok(modified) = original.modified() {
        let _ = file.set_times(fs::FileTimes::new().set_modified(modified));
    }
    file.sync_all()?;
    fs::rename(partial, backup)
}

fn swap(
    source: &Path,
    app_dir: &Path,
    backup: &Path,
    token: &str,
    entries: &[Entry],
    hook: Hook,
) -> io::Result<()> {
    let files = backup.join("files");
    hook("create the backup folder")?;
    fs::create_dir(backup).map_err(context("cannot create", backup))?;
    fs::create_dir(&files).map_err(context("cannot create", &files))?;
    let mut journal_text = format!("wh3mm-update 1 {token}\n");
    for entry in entries {
        journal_text.push_str(&format!("{} {}\n", entry.kind.name(), entry.relative));
    }
    journal_text.push_str("end\n");
    let journal_path = backup.join(JOURNAL);
    hook("write the journal")?;
    let mut journal =
        fs::File::create(&journal_path).map_err(context("cannot create", &journal_path))?;
    journal
        .write_all(journal_text.as_bytes())
        .and_then(|()| journal.sync_all())
        .map_err(context("cannot write", &journal_path))?;
    sync(backup)?;
    sync(app_dir)?;

    for entry in entries.iter().filter(|entry| entry.kind == Kind::Folder) {
        let target = app_dir.join(&entry.relative);
        hook("create a folder")?;
        fs::create_dir(&target)
            .and_then(|()| fs::set_permissions(&target, fs::Permissions::from_mode(0o755)))
            .map_err(context("cannot create", &target))?;
    }

    // All originals are kept, and all new files are beside their targets, before the first target changes.
    let kept = |entry: &&Entry| matches!(entry.kind, Kind::Replace | Kind::Remove);
    for entry in entries.iter().filter(kept) {
        let target = app_dir.join(&entry.relative);
        let saved = files.join(&entry.relative);
        hook("back up a file")?;
        if let Some(parent) = saved.parent() {
            fs::create_dir_all(parent).map_err(context("cannot create", parent))?;
        }
        retry(|| keep(&target, &saved)).map_err(context("cannot back up", &target))?;
    }
    for folder in parents(&files, entries.iter().filter(kept)) {
        sync(&folder)?;
    }
    let written = |entry: &&Entry| matches!(entry.kind, Kind::Replace | Kind::New);
    for entry in entries.iter().filter(written) {
        let target = app_dir.join(&entry.relative);
        let new = temporary(&target, token);
        hook("copy a file")?;
        // `copy` takes the permissions along.
        fs::copy(source.join(&entry.relative), &new).map_err(context("cannot write", &new))?;
        sync(&new)?;
    }

    let removals = entries.iter().filter(|entry| entry.kind == Kind::Remove);
    let is_launcher = |entry: &&Entry| entry.relative == LAUNCHER;
    let ordered = entries
        .iter()
        .filter(written)
        .filter(|entry| !is_launcher(entry))
        .chain(removals)
        .chain(entries.iter().filter(written).filter(is_launcher));
    for entry in ordered {
        let target = app_dir.join(&entry.relative);
        if entry.kind == Kind::Remove {
            hook("remove an old file")?;
            retry(|| fs::remove_file(&target)).map_err(context("cannot remove", &target))?;
        } else {
            hook("replace a file")?;
            retry(|| fs::rename(temporary(&target, token), &target))
                .map_err(context("cannot replace", &target))?;
        }
    }
    for folder in parents(app_dir, entries.iter()) {
        sync(&folder)?;
    }
    hook("finish the journal")?;
    journal
        .write_all(b"done\n")
        .and_then(|()| journal.sync_all())
        .map_err(context("cannot write", &journal_path))
}

struct Journal {
    token: String,
    entries: Vec<Entry>,
    /// The whole list was written: only then was anything else changed.
    complete: bool,
    finished: bool,
}

fn read_journal(backup: &Path) -> io::Result<Journal> {
    let text = fs::read_to_string(backup.join(JOURNAL))?;
    let mut lines = text.split_inclusive('\n');
    let token = lines
        .next()
        .and_then(|line| line.strip_prefix("wh3mm-update 1 "))
        .map(|token| token.trim_end().to_owned())
        .unwrap_or_default();
    let mut journal = Journal {
        token,
        entries: Vec::new(),
        complete: false,
        finished: false,
    };
    // A line cut off by a power failure has no newline and does not count.
    for line in lines.filter_map(|line| line.strip_suffix('\n')) {
        match line {
            "end" => journal.complete = true,
            "done" | "undone" => journal.finished = true,
            _ => {
                let parsed = line.split_once(' ').and_then(|(kind, relative)| {
                    let kind = [Kind::Folder, Kind::Replace, Kind::New, Kind::Remove]
                        .into_iter()
                        .find(|known| known.name() == kind)?;
                    is_plain(relative).then(|| Entry {
                        kind,
                        relative: relative.to_owned(),
                    })
                });
                match parsed {
                    Some(entry) => journal.entries.push(entry),
                    None => return Err(io::Error::other("the journal is damaged")),
                }
            }
        }
    }
    Ok(journal)
}

/// Puts back what the journal of `backup` lists. Safe to run again after being cut off.
pub fn undo(app_dir: &Path, backup: &Path, log: &Log, hook: Hook) -> io::Result<()> {
    let journal = read_journal(backup)?;
    if !journal.complete {
        return Ok(());
    }
    let mut failures = 0;
    for entry in journal.entries.iter().rev() {
        let target = app_dir.join(&entry.relative);
        let result = (|| -> io::Result<()> {
            if entry.kind == Kind::Folder {
                // Not empty: somebody else put something there; it stays.
                let _ = fs::remove_dir(&target);
                return Ok(());
            }
            if entry.kind != Kind::Remove {
                match fs::remove_file(temporary(&target, &journal.token)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            hook("restore a file")?;
            match entry.kind {
                Kind::New => match retry(|| fs::remove_file(&target)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                },
                _ => {
                    let saved = backup.join("files").join(&entry.relative);
                    // No backup: the file was never touched. A backup that is still the same file: a no-op.
                    match metadata(&saved)? {
                        Some(_) => retry(|| fs::rename(&saved, &target)),
                        None => Ok(()),
                    }
                }
            }
        })();
        if let Err(error) = result {
            failures += 1;
            log.line(&format!("Could not restore {}: {error}", target.display()));
        }
    }
    for folder in parents(app_dir, journal.entries.iter()) {
        if folder.is_dir() {
            if let Err(error) = sync(&folder) {
                log.line(&error.to_string());
            }
        }
    }
    if failures > 0 {
        return Err(io::Error::other(format!(
            "{failures} files could not be restored"
        )));
    }
    let mut file = fs::File::options()
        .append(true)
        .open(backup.join(JOURNAL))?;
    file.write_all(b"undone\n")?;
    file.sync_all()
}

fn remove_backup(backup: &Path, log: &Log) {
    if let Err(error) = fs::remove_dir_all(backup) {
        if error.kind() != io::ErrorKind::NotFound {
            log.line(&format!(
                "Could not remove the backup folder {}: {error}",
                backup.display()
            ));
        }
    }
}

/// Replaces the files of `app_dir` with those of `source`, or leaves them as they were.
pub fn install(source: &Path, app_dir: &Path, log: &Log, hook: Hook) -> Outcome {
    let entries =
        match walk(source).and_then(|(folders, files)| plan_entries(app_dir, &folders, &files)) {
            Ok(entries) => entries,
            Err(error) => return Outcome::Unchanged(error.to_string()),
        };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.subsec_nanos())
        .unwrap_or_default();
    let token = format!("{:x}{nanos:x}", std::process::id());
    let backup = app_dir.join(format!("{BACKUP_PREFIX}{token}"));
    if let Err(error) = swap(source, app_dir, &backup, &token, &entries, hook) {
        let reason = error.to_string();
        log.line(&format!("Installing the update failed: {reason}"));
        if backup.is_dir() {
            if let Err(error) = undo(app_dir, &backup, log, hook) {
                // A journal that was never written means nothing was changed.
                if backup.join(JOURNAL).exists() {
                    return Outcome::Broken {
                        backup,
                        reason: error.to_string(),
                    };
                }
            }
            remove_backup(&backup, log);
        }
        return Outcome::Unchanged(reason);
    }
    log.line(&format!("Update installed ({} entries).", entries.len()));
    remove_backup(&backup, log);
    Outcome::Installed
}

/// The backup folder of a replacement that was cut off (power failure, killed helper) or could not be undone.
pub fn interrupted(app_dir: &Path) -> Option<PathBuf> {
    fs::read_dir(app_dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let is_backup = name.to_str()?.starts_with(BACKUP_PREFIX) && entry.file_type().ok()?.is_dir();
        if !is_backup {
            return None;
        }
        let path = entry.path();
        match read_journal(&path) {
            Ok(journal) => (journal.complete && !journal.finished).then_some(path),
            // No journal: nothing was changed.
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(path),
        }
    })
}

/// `--repair-update`, with the installation locked by the caller.
pub fn repair(app_dir: &Path, backup: &Path, log: &Log) -> io::Result<()> {
    undo(app_dir, backup, log, &mut |_| Ok(()))?;
    remove_backup(backup, log);
    Ok(())
}

// ---- The helper ----------------------------------------------------------------------------------------------------

/// `update.log` in the user data folder, without the user's home folder in it.
pub struct Log {
    pub path: PathBuf,
    pub home: Option<OsString>,
}

impl Log {
    pub fn line(&self, message: &str) {
        let mut message = message.to_owned();
        if let Some(home) = self.home.as_deref().and_then(OsStr::to_str) {
            if home.len() > 1 {
                message = message.replace(home.trim_end_matches('/'), "~");
            }
        }
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or_default();
        if let Ok(mut log) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(log, "[{time}] {message}");
        }
    }
}

/// What the app wrote for the helper: `key NUL value NUL`, so that any path can be named.
#[derive(Debug, Default)]
pub struct Plan {
    pub app_pid: u32,
    pub app_start: u64,
    pub launcher_pid: u32,
    pub launcher_start: u64,
    pub source: PathBuf,
    pub app_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub log: PathBuf,
    pub wait_seconds: u64,
    pub show_window: bool,
}

impl Plan {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut plan = Plan::default();
        let mut fields = bytes.split(|byte| *byte == 0);
        while let Some(key) = fields.next().filter(|key| !key.is_empty()) {
            let value = fields.next()?;
            let number = || std::str::from_utf8(value).ok()?.parse::<u64>().ok();
            let path = || PathBuf::from(OsString::from_vec(value.to_vec()));
            match key {
                b"app_pid" => plan.app_pid = number()?.try_into().ok()?,
                b"app_start" => plan.app_start = number()?,
                b"launcher_pid" => plan.launcher_pid = number()?.try_into().ok()?,
                b"launcher_start" => plan.launcher_start = number()?,
                b"source" => plan.source = path(),
                b"app_dir" => plan.app_dir = path(),
                b"temp_dir" => plan.temp_dir = path(),
                b"log" => plan.log = path(),
                b"wait_seconds" => plan.wait_seconds = number()?,
                b"show_window" => plan.show_window = number()? != 0,
                _ => {}
            }
        }
        let paths = [&plan.source, &plan.app_dir, &plan.temp_dir, &plan.log];
        paths.iter().all(|path| path.is_absolute()).then_some(plan)
    }
}

/// When the process started, in clock ticks since boot; `None` when it has ended.
pub fn start_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

/// The processes whose program is inside `folder`, but for this one. Another user's process cannot be read and is not
/// counted.
pub fn folder_processes(folder: &Path) -> Vec<(u32, String)> {
    let own = std::process::id();
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(exe) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        let mut bytes = exe.into_os_string().into_vec();
        if bytes.ends_with(b" (deleted)") {
            bytes.truncate(bytes.len() - b" (deleted)".len());
        }
        let exe = PathBuf::from(OsString::from_vec(bytes));
        if pid != own && exe.starts_with(folder) {
            let name = exe.file_name().unwrap_or_default().to_string_lossy();
            found.push((pid, name.into_owned()));
        }
    }
    found
}

/// A progress window where one of the two programs exists; nothing otherwise.
fn progress() -> Option<Child> {
    let text = "Installing the update of WH3 Mod Manager...";
    let zenity = Command::new("zenity")
        .args(["--progress", "--pulsate", "--no-cancel", "--auto-close"])
        .args(["--title=WH3 Mod Manager", &format!("--text={text}")])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    zenity
        .or_else(|_| {
            Command::new("kdialog")
                .args(["--title", "WH3 Mod Manager", "--passivepopup", text, "30"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .ok()
}

/// The app again, on its own, with the environment the helper got: the user's.
fn start_app(app_dir: &Path, log: &Log) {
    let mut command = Command::new(app_dir.join(LAUNCHER));
    command
        .current_dir(app_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent.
    unsafe {
        command.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    match command.spawn() {
        Ok(child) => log.line(&format!(
            "Application restart requested (process {}).",
            child.id()
        )),
        Err(error) => log.line(&format!("Application restart failed: {error}")),
    }
}

/// `--apply-update`. `show` puts a message before the user and may block until it is read.
pub fn run_helper(plan_path: &Path, show: impl Fn(&str)) -> i32 {
    // Its own session, and deaf to a closing terminal or session: a half replaced installation is worse than a delay.
    // SAFETY: no pointers; 1 is SIG_IGN.
    unsafe {
        setsid();
        for signum in [1, 2, 15] {
            signal(signum, 1);
        }
    }
    let Some(plan) = fs::read(plan_path)
        .ok()
        .and_then(|bytes| Plan::parse(&bytes))
    else {
        eprintln!("wh3mm: the update plan cannot be read");
        return 1;
    };
    let log = Log {
        path: plan.log.clone(),
        home: std::env::var_os("HOME"),
    };
    log.line(&format!(
        "Updater started; waiting for process {}.",
        plan.app_pid
    ));
    // Held so that the app does not take the folder for an abandoned one.
    let lock_path = plan.temp_dir.join("helper.lock");
    let _ = fs::write(&lock_path, "");
    let temp_lock = lock(&lock_path, true);
    let mut install_lock = None;
    // A starting launcher holds the lock for a moment.
    for _ in 0..40 {
        install_lock = lock(&plan.app_dir, true);
        if install_lock.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if install_lock.is_none() {
        log.line("Another update of this installation is being installed.");
        return 1;
    }
    if let Err(error) = fs::write(plan.temp_dir.join("update-ready"), "ready") {
        log.line(&format!(
            "Could not create the updater readiness marker: {error}"
        ));
        return 1;
    }
    log.line("Updater ready; waiting for the application to close.");
    let mut window = plan.show_window.then(progress).flatten();
    let close = |window: &mut Option<Child>| {
        if let Some(mut child) = window.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    };

    let alive = |pid: u32, start: u64| pid != 0 && start_time(pid) == Some(start);
    while alive(plan.app_pid, plan.app_start) || alive(plan.launcher_pid, plan.launcher_start) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if plan.temp_dir.join("update-cancelled").exists() {
        log.line("The application cancelled the update; leaving the installation untouched.");
        close(&mut window);
        return 1;
    }
    let deadline = Instant::now() + Duration::from_secs(plan.wait_seconds);
    let mut remaining = folder_processes(&plan.app_dir);
    while !remaining.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        remaining = folder_processes(&plan.app_dir);
    }
    let outcome = if remaining.is_empty() {
        install(&plan.source, &plan.app_dir, &log, &mut |_| Ok(()))
    } else {
        let names: Vec<String> = remaining
            .iter()
            .map(|(pid, name)| format!("{name} (process {pid})"))
            .collect();
        let reason = format!(
            "Still running from the installation folder: {}",
            names.join(", ")
        );
        log.line(&format!("Nothing was changed. {reason}."));
        Outcome::Unchanged(reason)
    };
    close(&mut window);

    let code = match &outcome {
        Outcome::Installed => {
            // The archive and its unpacked copy have served their purpose.
            if let Err(error) = fs::remove_dir_all(&plan.temp_dir) {
                log.line(&format!("Could not remove the update folder: {error}"));
            }
            0
        }
        Outcome::Unchanged(_) => 1,
        Outcome::Broken { .. } => 2,
    };
    drop(install_lock);
    drop(temp_lock);
    let message = match outcome {
        Outcome::Installed => {
            start_app(&plan.app_dir, &log);
            return code;
        }
        Outcome::Unchanged(reason) => {
            start_app(&plan.app_dir, &log);
            format!(
                "The update failed; the previous version was started again.\n\n{reason}\n\nDetails: {}",
                plan.log.display()
            )
        }
        Outcome::Broken { backup, reason } => {
            let message = broken_message(&plan.app_dir, &backup);
            log.line(&format!("{reason}. {message}"));
            message
        }
    };
    if plan.show_window {
        show(&message);
    }
    code
}

/// What to tell when the installation folder may hold a mix of two versions.
pub fn broken_message(app_dir: &Path, backup: &Path) -> String {
    let command = app_dir
        .join(LAUNCHER)
        .to_string_lossy()
        .replace('\'', "'\\''");
    format!(
        "An update of WH3 Mod Manager was interrupted or could not be undone, so the program folder may be incomplete.\n\n\
         To restore the previous version, run:\n'{command}' {REPAIR_FLAG}\n\n\
         Or unpack the download again into a new folder.\n\nThe previous files are in: {}",
        backup.join("files").display()
    )
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
