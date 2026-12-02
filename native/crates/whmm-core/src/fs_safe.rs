//! Safe file publication shared by the pack writer and the config file commands: a unique temp file beside the
//! target (`create_new`), written, `sync_all`ed and renamed over the target. The target is never deleted first, so a
//! failure at any step leaves the old file intact, and only this call's own temp file is removed on failure.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The filesystem steps of a safe write. Production uses [`RealFs`]; tests inject failures at each step.
pub trait SafeFs {
    fn create_temp(&mut self, target: &Path) -> io::Result<(PathBuf, File)>;
    fn write_all(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<()>;
    fn sync(&mut self, file: &File) -> io::Result<()>;
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove(&mut self, path: &Path) -> io::Result<()>;
    /// Creates `destination` with `create_new` (fails with `AlreadyExists`).
    fn create_new(&mut self, destination: &Path) -> io::Result<File>;
    fn open_read(&mut self, source: &Path) -> io::Result<File>;
    fn copy(&mut self, from: &mut File, to: &mut File) -> io::Result<()>;
}

pub struct RealFs;

impl SafeFs for RealFs {
    fn create_temp(&mut self, target: &Path) -> io::Result<(PathBuf, File)> {
        create_unique_temp(target.as_os_str())
    }
    fn write_all(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }
    fn sync(&mut self, file: &File) -> io::Result<()> {
        file.sync_all()
    }
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn remove(&mut self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
    fn create_new(&mut self, destination: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).open(destination)
    }
    fn open_read(&mut self, source: &Path) -> io::Result<File> {
        File::open(source)
    }
    fn copy(&mut self, from: &mut File, to: &mut File) -> io::Result<()> {
        io::copy(from, to).map(|_| ())
    }
}

/// Creates (`create_new`) a unique sibling of `path` and returns it with the open handle, so concurrent writes can
/// each build a complete output before publishing. The name is `<path>.whmm-tmp-<pid>-<n>`.
pub fn create_unique_temp(path: &std::ffi::OsStr) -> io::Result<(PathBuf, File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    for _ in 0..1024 {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut tmp = path.to_owned();
        tmp.push(format!(".whmm-tmp-{}-{n}", std::process::id()));
        let tmp = PathBuf::from(tmp);
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!(
        "Cannot create temporary file for {}: too many collisions",
        Path::new(path).display()
    )))
}

/// Writes `bytes` to a unique temp file beside `target`, syncs it and renames it over the target.
pub fn write_file_safely(target: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_safely_with(&mut RealFs, target, bytes)
}

pub fn write_file_safely_with(fs: &mut impl SafeFs, target: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_streaming_with(fs, target, |sink| sink(bytes))
}

/// Like [`write_file_safely`] for output too big to hold in memory: `produce` calls the sink with consecutive chunks.
/// Same steps and guarantees (unique temp beside the target, sync, rename; the old target is never deleted first and
/// only this call's own temp is removed on failure).
pub fn write_file_streaming(
    target: &Path,
    produce: impl FnOnce(&mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()>,
) -> io::Result<()> {
    write_file_streaming_with(&mut RealFs, target, produce)
}

pub fn write_file_streaming_with(
    fs: &mut impl SafeFs,
    target: &Path,
    produce: impl FnOnce(&mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()>,
) -> io::Result<()> {
    write_file_streaming_opt_with(fs, target, true, produce)
}

/// [`write_file_streaming_with`] with the sync made optional: `durable = false` skips the `sync_all` before the rename
/// (still atomic: unique temp, rename over, target never deleted first, own temp removed on failure), for output that
/// is rebuilt on every launch and so needs no durability.
pub fn write_file_streaming_opt_with(
    fs: &mut impl SafeFs,
    target: &Path,
    durable: bool,
    produce: impl FnOnce(&mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()>,
) -> io::Result<()> {
    let (temp, mut file) = fs.create_temp(target)?;
    let result = (|| {
        produce(&mut |chunk: &[u8]| fs.write_all(&mut file, chunk))?;
        if durable {
            fs.sync(&file)?;
        }
        drop(file);
        fs.rename(&temp, target)
    })();
    if result.is_err() {
        let _ = fs.remove(&temp);
    }
    result
}

/// Copies `source` to `destination` unless the destination exists (`Ok(false)`). Never overwrites; a failed copy
/// removes the destination this call created.
pub fn copy_if_absent(source: &Path, destination: &Path) -> io::Result<bool> {
    copy_if_absent_with(&mut RealFs, source, destination)
}

pub fn copy_if_absent_with(fs: &mut impl SafeFs, source: &Path, destination: &Path) -> io::Result<bool> {
    let mut from = fs.open_read(source)?;
    let mut to = match fs.create_new(destination) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    let result = fs.copy(&mut from, &mut to).and_then(|()| fs.sync(&to));
    drop(to);
    if let Err(e) = result {
        let _ = fs.remove(destination);
        return Err(e);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-fs-safe-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Step {
        CreateTemp,
        Write,
        Sync,
        Rename,
        OpenRead,
        CreateNew,
        Copy,
    }

    /// Real filesystem with one injected failure.
    struct Faulty {
        fail: Option<Step>,
        sync_calls: Cell<u32>,
    }
    impl Faulty {
        fn new(fail: Option<Step>) -> Self {
            Self { fail, sync_calls: Cell::new(0) }
        }
        fn check(&self, step: Step) -> io::Result<()> {
            if self.fail == Some(step) {
                Err(io::Error::other(format!("simulated {step:?}")))
            } else {
                Ok(())
            }
        }
    }
    impl SafeFs for Faulty {
        fn create_temp(&mut self, target: &Path) -> io::Result<(PathBuf, File)> {
            self.check(Step::CreateTemp)?;
            RealFs.create_temp(target)
        }
        fn write_all(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
            if self.fail == Some(Step::Write) {
                // a partial write first, so the temp file really has content to clean up
                file.write_all(&bytes[..bytes.len() / 2])?;
            }
            self.check(Step::Write)?;
            RealFs.write_all(file, bytes)
        }
        fn sync(&mut self, file: &File) -> io::Result<()> {
            self.sync_calls.set(self.sync_calls.get() + 1);
            self.check(Step::Sync)?;
            RealFs.sync(file)
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            self.check(Step::Rename)?;
            RealFs.rename(from, to)
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn create_new(&mut self, destination: &Path) -> io::Result<File> {
            self.check(Step::CreateNew)?;
            RealFs.create_new(destination)
        }
        fn open_read(&mut self, source: &Path) -> io::Result<File> {
            self.check(Step::OpenRead)?;
            RealFs.open_read(source)
        }
        fn copy(&mut self, from: &mut File, to: &mut File) -> io::Result<()> {
            if self.fail == Some(Step::Copy) {
                to.write_all(b"partial")?;
            }
            self.check(Step::Copy)?;
            RealFs.copy(from, to)
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        out.sort();
        out
    }

    #[test]
    fn writes_new_and_replaces_existing_without_leftovers() {
        let dir = temp_dir("write");
        let target = dir.join("config.json");
        write_file_safely(&target, b"one").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"one");
        write_file_safely(&target, b"two").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        assert_eq!(names(&dir), ["config.json"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_failing_write_step_keeps_the_old_file_and_removes_its_temp() {
        for step in [Step::CreateTemp, Step::Write, Step::Sync, Step::Rename] {
            let dir = temp_dir("fail");
            let target = dir.join("config.json");
            fs::write(&target, b"OLD").unwrap();
            let neighbour = dir.join("config.json.other.tmp");
            fs::write(&neighbour, b"NEIGHBOUR").unwrap();
            let mut faulty = Faulty::new(Some(step));
            let error = write_file_safely_with(&mut faulty, &target, b"new content").unwrap_err();
            assert!(error.to_string().contains("simulated"), "{step:?}");
            assert_eq!(fs::read(&target).unwrap(), b"OLD", "{step:?}");
            assert_eq!(names(&dir), ["config.json", "config.json.other.tmp"], "{step:?}");
            assert_eq!(fs::read(&neighbour).unwrap(), b"NEIGHBOUR", "{step:?}");
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_successful_write_syncs_before_the_rename() {
        let dir = temp_dir("sync");
        let mut faulty = Faulty::new(None);
        write_file_safely_with(&mut faulty, &dir.join("config.json"), b"x").unwrap();
        assert_eq!(faulty.sync_calls.get(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_sync_never_publishes() {
        let dir = temp_dir("syncorder");
        let target = dir.join("config.json");
        let mut faulty = Faulty::new(Some(Step::Sync));
        assert!(write_file_safely_with(&mut faulty, &target, b"x").is_err());
        assert!(!target.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_writes_use_unique_temps() {
        let dir = temp_dir("unique");
        let a = create_unique_temp(dir.join("config.json").as_os_str()).unwrap();
        let b = create_unique_temp(dir.join("config.json").as_os_str()).unwrap();
        assert_ne!(a.0, b.0);
        drop((a, b));
        let target = dir.join("config.json");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let target = target.clone();
                std::thread::spawn(move || write_file_safely(&target, format!("v{i}").as_bytes()).unwrap())
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(fs::read_to_string(&target).unwrap().starts_with('v'));
        assert_eq!(names(&dir).iter().filter(|n| n.contains(".whmm-tmp-")).count(), 2); // the two reserved above
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_write_to_a_missing_folder_leaves_nothing() {
        let dir = temp_dir("nofolder");
        let target = dir.join("missing").join("config.json");
        assert!(write_file_safely(&target, b"x").is_err());
        assert!(names(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_if_absent_copies_once_and_never_overwrites() {
        let dir = temp_dir("copy");
        let source = dir.join("config.json");
        let destination = dir.join("config_backup_pre_rust.json");
        fs::write(&source, b"first").unwrap();
        assert!(copy_if_absent(&source, &destination).unwrap());
        fs::write(&source, b"second").unwrap();
        assert!(!copy_if_absent(&source, &destination).unwrap());
        assert_eq!(fs::read(&destination).unwrap(), b"first");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_is_byte_for_byte() {
        let dir = temp_dir("bytes");
        let source = dir.join("bad.json");
        let bytes = [0x7b, 0xff, 0xfe, 0x00, 0x22];
        fs::write(&source, bytes).unwrap();
        let destination = dir.join("copy.json");
        assert!(copy_if_absent(&source, &destination).unwrap());
        assert_eq!(fs::read(&destination).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_failing_copy_step_leaves_no_destination_and_never_touches_an_existing_one() {
        for step in [Step::OpenRead, Step::CreateNew, Step::Copy, Step::Sync] {
            let dir = temp_dir("copyfail");
            let source = dir.join("config.json");
            fs::write(&source, b"SOURCE").unwrap();
            let destination = dir.join("backup.json");
            let mut faulty = Faulty::new(Some(step));
            let error = copy_if_absent_with(&mut faulty, &source, &destination).unwrap_err();
            assert!(error.to_string().contains("simulated"), "{step:?}");
            assert_eq!(names(&dir), ["config.json"], "{step:?}");
            assert_eq!(fs::read(&source).unwrap(), b"SOURCE");

            // an existing destination is reported as present, whatever fails later
            fs::write(&destination, b"EXISTING").unwrap();
            let mut faulty = Faulty::new(Some(Step::Copy));
            assert!(!copy_if_absent_with(&mut faulty, &source, &destination).unwrap());
            assert_eq!(fs::read(&destination).unwrap(), b"EXISTING");
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn copying_a_missing_source_fails_without_creating_the_destination() {
        let dir = temp_dir("nosource");
        let destination = dir.join("backup.json");
        assert!(copy_if_absent(&dir.join("nope.json"), &destination).is_err());
        assert!(!destination.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
