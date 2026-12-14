//! The app log file: `<userData>\logs\main.log`, written in electron-log's default file format
//! (`[{y}-{m}-{d} {h}:{i}:{s}.{ms}] [{level}]{scope} {text}`, local time) and rotated the way its file transport does
//! it (before a write, when the file is larger than the maximum: rename to `main.old.log`, or crop to the last
//! `min(max / 4, 256 KiB)` if the rename fails). One writer for both shells: Electron's `console.*`/renderer logs reach it
//! through electron-log's capture layer, the Tauri shell through the `log` bridge and `renderer_log`.
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// electron-log's default `maxSize`: 1 MiB (the Electron app raises it to 500 MiB in dev).
pub const DEFAULT_MAX_SIZE: u64 = 1024 * 1024;
pub const DEV_MAX_SIZE: u64 = 500 * 1024 * 1024;
const CROP_LIMIT: u64 = 256 * 1024;

/// Local calendar time of a log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

/// electron-log level names; anything else is logged as `info`.
fn level_name(level: &str) -> &'static str {
    match level {
        "error" => "error",
        "warn" => "warn",
        "verbose" => "verbose",
        "debug" => "debug",
        "silly" | "trace" => "silly",
        _ => "info",
    }
}

/// One file line without the line break. Reproduces electron-log's header: `{level}]` is padded to six characters, then a
/// separating space, then the text.
pub fn format_line(at: LocalTime, level: &str, text: &str) -> String {
    let level = level_name(level);
    let tag = format!("{level}]");
    let padded = format!("{tag:<6}");
    format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}] [{padded} {text}",
        at.year, at.month, at.day, at.hour, at.minute, at.second, at.millis
    )
}

#[cfg(windows)]
pub fn local_time(unix_ms: i64) -> LocalTime {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // 100 ns ticks since 1601-01-01.
    let ticks = ((unix_ms.max(0) as u64) + 11_644_473_600_000) * 10_000;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: plain out-parameters of correct type.
    let ok = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    if !ok {
        local = utc;
    }
    LocalTime {
        year: local.wYear as u32,
        month: local.wMonth as u32,
        day: local.wDay as u32,
        hour: local.wHour as u32,
        minute: local.wMinute as u32,
        second: local.wSecond as u32,
        millis: (unix_ms.rem_euclid(1000)) as u32,
    }
}

#[cfg(unix)]
pub fn local_time(unix_ms: i64) -> LocalTime {
    let secs = unix_ms.div_euclid(1000) as libc::time_t;
    // SAFETY: `tm` is an out-parameter; localtime_r is thread safe.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    LocalTime {
        year: (tm.tm_year + 1900) as u32,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        millis: unix_ms.rem_euclid(1000) as u32,
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const EOL: &str = if cfg!(windows) { "\r\n" } else { "\n" };

pub struct AppLog {
    path: PathBuf,
    max_size: u64,
    size: Mutex<u64>,
}

impl AppLog {
    /// Opens (creates the folder of) `<user_data>/logs/main.log`. The file itself is opened per write, as electron-log
    /// does, so it can be deleted or read while the app runs.
    pub fn open(user_data: &Path, max_size: u64) -> std::io::Result<Self> {
        let dir = user_data.join("logs");
        fs::create_dir_all(&dir)?;
        let path = dir.join("main.log");
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Ok(Self { path, max_size, size: Mutex::new(size) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes one record stamped with `at_ms` (milliseconds since the epoch, the time of the log call).
    pub fn write(&self, level: &str, at_ms: i64, text: &str) {
        self.write_line(&format_line(local_time(at_ms), level, text));
    }

    pub fn write_now(&self, level: &str, text: &str) {
        self.write(level, now_ms(), text);
    }

    fn write_line(&self, line: &str) {
        let Ok(mut size) = self.size.lock() else { return };
        if self.max_size > 0 && *size > self.max_size {
            self.archive(&mut size);
        }
        let mut data = String::with_capacity(line.len() + 2);
        data.push_str(line);
        data.push_str(EOL);
        let written = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| file.write_all(data.as_bytes()));
        match written {
            Ok(()) => *size += data.len() as u64,
            Err(error) => eprintln!("whmm: could not write the log file {}: {error}", self.path.display()),
        }
    }

    fn archive(&self, size: &mut u64) {
        let old = self.path.with_file_name("main.old.log");
        match fs::rename(&self.path, &old) {
            Ok(()) => *size = 0,
            Err(error) => {
                eprintln!("whmm: could not rotate the log: {error}");
                match self.crop(self.max_size / 4) {
                    Ok(kept) => *size = kept,
                    Err(error) => eprintln!("whmm: could not crop the log: {error}"),
                }
            }
        }
    }

    /// Keeps the last `min(keep, 256 KiB)` bytes behind a `[log cropped]` line (electron-log `File.crop`).
    fn crop(&self, keep: u64) -> std::io::Result<u64> {
        let keep = keep.min(CROP_LIMIT);
        let mut file = OpenOptions::new().read(true).open(&self.path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        drop(file);
        let mut content = format!("[log cropped]{EOL}").into_bytes();
        content.extend_from_slice(&tail);
        fs::write(&self.path, &content)?;
        Ok(content.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-applog-{tag}-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn at() -> LocalTime {
        LocalTime { year: 2026, month: 12, day: 5, hour: 9, minute: 3, second: 7, millis: 42 }
    }

    #[test]
    fn header_matches_electron_log_padding() {
        // electron-log pads `{level}]` to six characters and adds one space before the text.
        assert_eq!(format_line(at(), "info", "hello"), "[2026-12-05 09:03:07.042] [info]  hello");
        assert_eq!(format_line(at(), "warn", "w"), "[2026-12-05 09:03:07.042] [warn]  w");
        assert_eq!(format_line(at(), "error", "e"), "[2026-12-05 09:03:07.042] [error] e");
        assert_eq!(format_line(at(), "debug", "d"), "[2026-12-05 09:03:07.042] [debug] d");
        assert_eq!(format_line(at(), "verbose", "v"), "[2026-12-05 09:03:07.042] [verbose] v");
        assert_eq!(format_line(at(), "silly", "s"), "[2026-12-05 09:03:07.042] [silly] s");
        assert_eq!(format_line(at(), "trace", "t"), "[2026-12-05 09:03:07.042] [silly] t");
        assert_eq!(format_line(at(), "nonsense", "x"), "[2026-12-05 09:03:07.042] [info]  x");
    }

    #[test]
    fn local_time_keeps_the_milliseconds() {
        assert_eq!(local_time(1_700_000_000_123).millis, 123);
        assert_eq!(local_time(1_700_000_000_000).millis, 0);
    }

    #[test]
    fn writes_lines_with_the_platform_line_break() {
        let dir = temp_dir("write");
        let log = AppLog::open(&dir, DEFAULT_MAX_SIZE).unwrap();
        log.write_now("info", "one");
        log.write_now("error", "two");
        let text = fs::read_to_string(log.path()).unwrap();
        let lines: Vec<&str> = text.split(EOL).collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with("[info]  one"));
        assert!(lines[1].ends_with("[error] two"));
        assert_eq!(lines[2], "");
        assert_eq!(log.path(), dir.join("logs").join("main.log"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rotates_to_main_old_log_when_over_the_maximum() {
        let dir = temp_dir("rotate");
        let log = AppLog::open(&dir, 200).unwrap();
        for index in 0..6 {
            log.write_now("info", &format!("line number {index} with some padding to grow the file"));
        }
        let old = dir.join("logs").join("main.old.log");
        assert!(old.exists(), "rotation must create main.old.log");
        let current = fs::read_to_string(log.path()).unwrap();
        let archived = fs::read_to_string(&old).unwrap();
        // Nothing is lost across the two files and the newest line is in the current one.
        let all = format!("{archived}{current}");
        for index in 0..6 {
            assert!(all.contains(&format!("line number {index} ")));
        }
        assert!(current.contains("line number 5 "));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn size_is_picked_up_from_an_existing_file() {
        let dir = temp_dir("existing");
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::write(dir.join("logs").join("main.log"), vec![b'x'; 500]).unwrap();
        let log = AppLog::open(&dir, 100).unwrap();
        log.write_now("info", "after");
        assert!(dir.join("logs").join("main.old.log").exists());
        assert_eq!(fs::read(dir.join("logs").join("main.old.log")).unwrap().len(), 500);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn crop_keeps_the_tail_behind_a_marker() {
        let dir = temp_dir("crop");
        let log = AppLog::open(&dir, 400).unwrap();
        fs::write(log.path(), format!("{}TAIL", "a".repeat(1000))).unwrap();
        let kept = log.crop(100).unwrap();
        let text = fs::read_to_string(log.path()).unwrap();
        assert!(text.starts_with("[log cropped]"));
        assert!(text.ends_with("TAIL"));
        assert_eq!(kept as usize, text.len());
        assert!(text.len() < 200);
        fs::remove_dir_all(dir).unwrap();
    }
}
