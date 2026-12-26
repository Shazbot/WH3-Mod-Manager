//! `filesystem.ts`: read and write roots, canonical paths, source aliases and atomic publication. Every check and its
//! order is the TypeScript one.
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use whmm_platform::file_identity::{self, RawStat};

use crate::context::CancelToken;
use crate::error::{fs_error, fs_error2, AutomationError, Code, Result};
use crate::object;

/// `path.resolve(p)`.
pub fn resolve(path: &str) -> String {
    file_identity::node_resolve(path)
}

/// `fs.realpath`: links followed, without the `\\?\` prefix Windows adds.
fn real_path(path: &str) -> std::io::Result<String> {
    let real = fs::canonicalize(path)?.to_string_lossy().into_owned();
    if !cfg!(windows) {
        return Ok(real);
    }
    if let Some(unc) = real.strip_prefix("\\\\?\\UNC\\") {
        return Ok(format!("\\\\{unc}"));
    }
    Ok(real
        .strip_prefix("\\\\?\\")
        .map(str::to_string)
        .unwrap_or(real))
}

fn parent_of(path: &str) -> Option<String> {
    Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.is_empty())
}

fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn join(base: &str, name: &str) -> String {
    Path::new(base).join(name).to_string_lossy().into_owned()
}

fn realpath_with_existing_parent(requested: &str) -> Result<String> {
    let absolute = resolve(requested);
    let mut cursor = absolute;
    let mut suffix: Vec<String> = Vec::new();
    loop {
        match real_path(&cursor) {
            Ok(existing) => {
                return Ok(suffix
                    .iter()
                    .rev()
                    .fold(existing, |path, name| join(&path, name)))
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(fs_error(&e, "realpath", &cursor));
                }
                let Some(parent) = parent_of(&cursor) else {
                    return Err(fs_error(&e, "realpath", &cursor));
                };
                suffix.push(base_name(&cursor));
                cursor = parent;
            }
        }
    }
}

/// `containsPath`: `path.relative(root, candidate)` stays inside `root`. Windows compares without case.
pub fn contains_path(root: &str, candidate: &str) -> bool {
    let fold = |text: &str| {
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text.to_string()
        }
    };
    let root = fold(root);
    let candidate = fold(candidate);
    let root_parts: Vec<_> = Path::new(&root).components().collect();
    let parts: Vec<_> = Path::new(&candidate).components().collect();
    parts.len() >= root_parts.len() && parts[..root_parts.len()] == root_parts[..]
}

fn ensure_within(candidate: &str, roots: Option<&[String]>, description: &str) -> Result<()> {
    match roots {
        Some(roots) if !roots.iter().any(|root| contains_path(root, candidate)) => {
            Err(AutomationError::with(
                Code::IoAccess,
                format!("{description} is outside the allowed filesystem roots"),
                object!("path" => candidate),
            ))
        }
        _ => Ok(()),
    }
}

/// `fs.stat`, or `None` when the path does not exist.
fn stat_optional(path: &str) -> Result<Option<RawStat>> {
    match file_identity::stat(Path::new(path)) {
        Ok(stat) => Ok(Some(stat)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(fs_error(&e, "stat", path)),
    }
}

fn same_file(a: &RawStat, b: &RawStat) -> bool {
    a.dev == b.dev && a.ino == b.ino
}

fn random_uuid() -> String {
    let word = |seed: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seed);
        hasher.finish()
    };
    let (a, b) = (word(1), word(2));
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        0x8000 | ((b >> 48) & 0x3fff),
        b & 0xffff_ffff_ffff
    )
}

/// The temporary file of one publication, removed unless it was published.
struct Temporary(Option<PathBuf>);

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub struct AtomicOutput<'a> {
    pub output_path: &'a str,
    pub overwrite: bool,
    pub source_paths: &'a [String],
}

pub type Step<'a> = Box<dyn FnOnce(&Path) -> Result<()> + 'a>;

#[derive(Default)]
pub struct FilesystemPolicy {
    /// `None` means local CLI access to any readable path.
    configured_read_roots: Option<Vec<String>>,
    configured_write_roots: Option<Vec<String>>,
    cancel: CancelToken,
    read_roots: OnceLock<Vec<String>>,
    write_roots: OnceLock<Vec<String>>,
}

impl FilesystemPolicy {
    pub fn new(
        read_roots: Option<Vec<String>>,
        write_roots: Option<Vec<String>>,
        cancel: CancelToken,
    ) -> Self {
        Self {
            configured_read_roots: read_roots,
            configured_write_roots: write_roots,
            cancel,
            ..Self::default()
        }
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    fn roots(&self, write: bool) -> Result<Option<&[String]>> {
        let (configured, cell) = if write {
            (&self.configured_write_roots, &self.write_roots)
        } else {
            (&self.configured_read_roots, &self.read_roots)
        };
        let Some(configured) = configured else {
            return Ok(None);
        };
        if cell.get().is_none() {
            let resolved = configured
                .iter()
                .map(|root| {
                    let root = resolve(root);
                    real_path(&root).map_err(|e| fs_error(&e, "realpath", &root))
                })
                .collect::<Result<Vec<_>>>()?;
            let _ = cell.set(resolved);
        }
        Ok(cell.get().map(Vec::as_slice))
    }

    fn require_path(&self, requested: &str, what: &str) -> Result<()> {
        self.cancel.check()?;
        if requested.is_empty() || requested.contains('\0') {
            return Err(AutomationError::invalid(format!(
                "A non-empty {what} path is required"
            )));
        }
        Ok(())
    }

    pub fn assert_read_path(&self, requested: &str) -> Result<String> {
        self.require_path(requested, "filesystem")?;
        let absolute = resolve(requested);
        let canonical = real_path(&absolute).map_err(|e| fs_error(&e, "realpath", &absolute))?;
        ensure_within(&canonical, self.roots(false)?, "Read path")?;
        Ok(canonical)
    }

    /// Checks a path that may not exist yet, without granting access to it.
    pub fn assert_read_target_path(&self, requested: &str) -> Result<String> {
        self.require_path(requested, "filesystem")?;
        let canonical = realpath_with_existing_parent(requested)?;
        ensure_within(&canonical, self.roots(false)?, "Read path")?;
        Ok(canonical)
    }

    pub fn read_file(&self, requested: &str) -> Result<(String, Vec<u8>)> {
        self.cancel.check()?;
        let canonical = self.assert_read_path(requested)?;
        let meta = fs::metadata(&canonical).map_err(|e| fs_error(&e, "stat", &canonical))?;
        if !meta.is_file() {
            return Err(AutomationError::new(
                Code::IoAccess,
                format!("Path is not a regular file: {requested}"),
            ));
        }
        let bytes = fs::read(&canonical).map_err(|e| fs_error(&e, "open", &canonical))?;
        Ok((canonical, bytes))
    }

    pub fn assert_write_path(&self, requested: &str) -> Result<String> {
        self.require_path(requested, "output")?;
        let absolute = resolve(requested);
        match fs::symlink_metadata(&absolute) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(AutomationError::with(
                    Code::IoAccess,
                    "Writing through a symbolic-link output path is not allowed",
                    object!("path" => absolute),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(fs_error(&e, "lstat", &absolute)),
        }
        let canonical = realpath_with_existing_parent(&absolute)?;
        ensure_within(&canonical, self.roots(true)?, "Write path")?;
        Ok(canonical)
    }

    pub fn assert_output_distinct_from_sources(
        &self,
        output: &str,
        sources: &[String],
    ) -> Result<String> {
        self.cancel.check()?;
        let canonical_output = self.assert_write_path(output)?;
        let output_stat = stat_optional(&canonical_output)?;
        for source in sources {
            let canonical_source = self.assert_read_path(source)?;
            let details = || object!("outputPath" => output, "sourcePath" => source);
            if canonical_source == canonical_output {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Output path aliases a source file",
                    details(),
                ));
            }
            if let Some(output_stat) = &output_stat {
                let source_stat = file_identity::stat(Path::new(&canonical_source))
                    .map_err(|e| fs_error(&e, "stat", &canonical_source))?;
                if same_file(output_stat, &source_stat) {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Output path is a hard-link alias of a source file",
                        details(),
                    ));
                }
            }
        }
        Ok(canonical_output)
    }

    pub fn assert_outputs_distinct(&self, outputs: &[String]) -> Result<()> {
        self.cancel.check()?;
        let canonical = outputs
            .iter()
            .map(|path| self.assert_write_path(path))
            .collect::<Result<Vec<_>>>()?;
        for first in 0..canonical.len() {
            for second in first + 1..canonical.len() {
                let (a, b) = (&canonical[first], &canonical[second]);
                let paths = || object!("paths" => vec![(&outputs[first]).into(), (&outputs[second]).into()]);
                let same_path = if cfg!(windows) {
                    a.to_lowercase() == b.to_lowercase()
                } else {
                    a == b
                };
                if same_path {
                    return Err(AutomationError::with(
                        Code::Conflict,
                        "Output paths must be distinct",
                        paths(),
                    ));
                }
                if let (Some(a), Some(b)) = (stat_optional(a)?, stat_optional(b)?) {
                    if same_file(&a, &b) {
                        return Err(AutomationError::with(
                            Code::Conflict,
                            "Output paths are hard-link aliases",
                            paths(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// `withAtomicOutput`: `produce` writes a temporary file next to the output, `validate` checks it, and it is then
    /// published by rename (overwrite) or hard link (which fails if the destination appeared). Returns the path.
    pub fn with_atomic_output(
        &self,
        options: AtomicOutput<'_>,
        produce: Step<'_>,
        validate: Option<Step<'_>>,
    ) -> Result<String> {
        self.cancel.check()?;
        let sources = options.source_paths;
        let output = self.assert_output_distinct_from_sources(options.output_path, sources)?;
        let parent = parent_of(&output).unwrap_or_else(|| output.clone());
        fs::create_dir_all(&parent).map_err(|e| {
            let code = if Path::new(&parent).exists() {
                std::io::ErrorKind::AlreadyExists
            } else {
                e.kind()
            };
            fs_error(&std::io::Error::from(code), "mkdir", &parent)
        })?;
        self.assert_write_path(&output)?;
        let existing = stat_optional(&output)?;
        if existing.is_some() && !options.overwrite {
            return Err(AutomationError::with(
                Code::Conflict,
                format!("Output already exists: {}", options.output_path),
                object!("path" => options.output_path),
            ));
        }
        if existing.is_some_and(|stat| !stat.is_file) {
            return Err(AutomationError::new(
                Code::IoAccess,
                format!("Output is not a regular file: {}", options.output_path),
            ));
        }

        let temporary_path = join(
            &parent,
            &format!(
                ".{}.{}.{}.tmp",
                base_name(&output),
                std::process::id(),
                random_uuid()
            ),
        );
        let mut create = fs::OpenOptions::new();
        create.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
        create
            .open(&temporary_path)
            .map_err(|e| fs_error(&e, "open", &temporary_path))?;
        let mut temporary = Temporary(Some(PathBuf::from(&temporary_path)));

        produce(Path::new(&temporary_path))?;
        self.cancel.check()?;
        if let Some(validate) = validate {
            validate(Path::new(&temporary_path))?;
        }
        self.cancel.check()?;

        self.assert_output_distinct_from_sources(&output, sources)?;
        self.cancel.check()?;
        if options.overwrite {
            fs::rename(&temporary_path, &output)
                .map_err(|e| fs_error2(&e, "rename", &temporary_path, &output))?;
        } else {
            // Hard-link publication is atomic and fails if another process created the destination.
            fs::hard_link(&temporary_path, &output)
                .map_err(|e| fs_error2(&e, "link", &temporary_path, &output))?;
            fs::remove_file(&temporary_path)
                .map_err(|e| fs_error(&e, "unlink", &temporary_path))?;
        }
        temporary.0 = None;
        Ok(output)
    }
}

/// `normalizeInternalPackPath`: validates and canonicalizes a packed-file path, independent of the host separator.
pub fn normalize_internal_pack_path(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if value.is_empty()
        || value.contains('\0')
        || value.starts_with('/')
        || value.starts_with('\\')
        || drive
    {
        return Err(AutomationError::invalid(format!(
            "Invalid packed-file path: {}",
            crate::value::Value::from(value).to_json()
        )));
    }
    let normalized = normalize_pack_file_path(value);
    if normalized.split('\\').any(|segment| segment == "..") {
        return Err(AutomationError::invalid(format!(
            "Packed-file path cannot contain parent segments: {value}"
        )));
    }
    let safe: Vec<&str> = normalized
        .split('\\')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if safe.is_empty() {
        return Err(AutomationError::invalid("Packed-file path cannot be empty"));
    }
    Ok(safe.join("\\"))
}

/// `normalizePackFilePath`: backslashes, no repeated or leading separator, trimmed.
pub fn normalize_pack_file_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let c = if c == '/' { '\\' } else { c };
        if c == '\\' && (out.ends_with('\\') || out.is_empty()) {
            continue;
        }
        out.push(c);
    }
    whmm_core::js::js_trim(&out).to_string()
}

pub fn pack_file_path_key(value: &str) -> String {
    whmm_core::js::lower(&normalize_pack_file_path(value))
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn a_pack_path_is_trimmed_like_javascript() {
        assert_eq!(normalize_pack_file_path("/db/a\u{85}"), "db\\a\u{85}");
        assert_eq!(normalize_pack_file_path("db/a\u{feff} "), "db\\a");
    }
}
