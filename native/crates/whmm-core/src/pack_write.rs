//! PFH pack writer. Port of `writeRawPack`, `rewritePackFromIndex`, `packWriteMetadata`
//! (src/packCore/packFile.ts) and the GUI save semantics of `writePack` / `writePackAppendFast` /
//! `writePackSorted` (src/packFileSerializer.ts). Validation order and messages mirror the TypeScript.
//!
//! Streaming and positional: raw entries are copied from a source pack range in 1 MiB chunks without
//! decoding or recompressing, in-memory entries are written as given. Pure std.
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::pack::{PackGame, PackIndex, PackReader, ReadAt, PFH_FILENAME_HASH_MASK, PFH_HEADER_SIZE};
use crate::pack::PackError;

const COPY_CHUNK: usize = 1024 * 1024;
const I32_MAX: u64 = 0x7fff_ffff;

/// Where an entry's stored bytes come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteData {
    /// Bytes held in memory, written as they are (the caller compresses if `is_compressed`).
    Buffer(Vec<u8>),
    /// Stored bytes of another pack, copied verbatim.
    Source { path: String, start_pos: u64, file_size: u64 },
}

/// `RawPackWriteEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackWriteEntry {
    pub name: String,
    name_sort_key: Option<Vec<u16>>,
    pub is_compressed: bool,
    pub file_name_hash: Option<u32>,
    pub data: WriteData,
}

impl PackWriteEntry {
    pub fn buffer(name: impl Into<String>, bytes: Vec<u8>, is_compressed: bool) -> Self {
        Self { name: name.into(), name_sort_key: None, is_compressed, file_name_hash: None, data: WriteData::Buffer(bytes) }
    }

    /// JavaScript orders names by their original UTF-16 units, before replacing lone surrogates for UTF-8 output.
    pub fn generated_buffer(name: Vec<u16>, bytes: Vec<u8>) -> Self {
        let mut entry = Self::buffer(String::from_utf16_lossy(&name), bytes, false);
        entry.name_sort_key = Some(name);
        entry
    }

    /// `packEntryAsSource`.
    pub fn from_index_entry(index: &PackIndex, i: usize) -> Self {
        let e = &index.entries[i];
        Self {
            name: e.name.clone(),
            name_sort_key: None,
            is_compressed: e.is_compressed,
            file_name_hash: e.file_name_hash,
            data: WriteData::Source { path: index.path.clone(), start_pos: e.start_pos, file_size: u64::from(e.file_size) },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackType {
    Mod,
    Movie,
}

impl PackType {
    fn byte_mask(self) -> i32 {
        match self {
            PackType::Mod => 3,
            PackType::Movie => 4,
        }
    }
}

/// `RawPackWriteMetadata`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackWriteMetadata {
    pub game: PackGame,
    pub byte_mask: i32,
    pub ref_file_count: i64,
    pub header_buffer: [u8; 4],
    pub dependencies: Vec<String>,
    /// Passed through verbatim when the dependencies are unchanged.
    pub dependency_bytes: Option<Vec<u8>>,
    pub trailing_bytes: Option<Vec<u8>>,
    pub pack_type: Option<PackType>,
}

impl PackWriteMetadata {
    /// `packWriteMetadata`.
    pub fn from_index(index: &PackIndex) -> Self {
        Self {
            game: index.game,
            byte_mask: index.header.byte_mask,
            ref_file_count: i64::from(index.header.ref_file_count),
            header_buffer: index.header.header_buffer,
            dependencies: index.dependencies.clone(),
            dependency_bytes: Some(index.dependency_bytes.clone()),
            trailing_bytes: Some(index.trailing_bytes.clone()),
            pack_type: None,
        }
    }
}

fn fail<T>(message: impl Into<String>) -> Result<T, PackError> {
    Err(PackError(message.into()))
}

fn io_err(e: io::Error) -> PackError {
    PackError(e.to_string())
}

/// `JSON.stringify` of a string (what the TS message embeds).
fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

fn create_dependency_bytes(dependencies: &[String]) -> Result<Vec<u8>, PackError> {
    if dependencies.iter().any(|d| d.contains('\0')) {
        return fail("Dependency pack names cannot contain null bytes");
    }
    let mut out = Vec::new();
    for d in dependencies {
        out.extend_from_slice(d.as_bytes());
        out.push(0);
    }
    Ok(out)
}

fn count_dependency_names(bytes: &[u8], output_path: &str) -> Result<i32, PackError> {
    if bytes.is_empty() {
        return Ok(0);
    }
    if bytes[bytes.len() - 1] != 0 {
        return fail(format!("Invalid pack {output_path}: dependency index is not null terminated"));
    }
    Ok(bytes.iter().filter(|b| **b == 0).count() as i32)
}

fn validate_entry(entry: &PackWriteEntry, use_filename_hash: bool) -> Result<u64, PackError> {
    if entry.name.is_empty() || entry.name.contains('\0') {
        return fail(format!("Invalid packed filename: {}", json_string(&entry.name)));
    }
    let size = match &entry.data {
        WriteData::Buffer(b) => b.len() as u64,
        WriteData::Source { file_size, .. } => *file_size,
    };
    if size > I32_MAX {
        return fail(format!("Packed file {} has unsupported size {size}", entry.name));
    }
    if use_filename_hash && entry.file_name_hash.is_none() {
        return fail(format!("Packed file {} is missing its filename hash", entry.name));
    }
    Ok(size)
}

/// Validates everything and builds header + dependency block + file index (the bytes before the payloads).
/// `output_path` is only used in messages.
fn build_prefix(
    output_path: &str,
    entries: &[PackWriteEntry],
    metadata: &PackWriteMetadata,
) -> Result<Vec<u8>, PackError> {
    let byte_mask = match metadata.pack_type {
        Some(t) => t.byte_mask(),
        None => metadata.byte_mask,
    };
    let has_compression_flag = metadata.game.supports_compression();
    let has_file_name_hash = (byte_mask & PFH_FILENAME_HASH_MASK) != 0;
    if (byte_mask & !0x47) != 0 {
        return fail(format!("Unsupported PFH byteMask metadata 0x{byte_mask:x}"));
    }
    if metadata.ref_file_count < 0 || metadata.ref_file_count > I32_MAX as i64 {
        return fail(format!("Invalid reference count {}", metadata.ref_file_count));
    }
    if entries.len() as u64 > I32_MAX {
        return fail("Too many packed files");
    }

    let sizes = entries.iter().map(|e| validate_entry(e, has_file_name_hash)).collect::<Result<Vec<_>, _>>()?;
    if !has_compression_flag && entries.iter().any(|e| e.is_compressed) {
        return fail(format!("Game {} does not support compressed index entries", metadata.game.id()));
    }
    let mut index = Vec::new();
    for (entry, size) in entries.iter().zip(&sizes) {
        index.extend_from_slice(&(*size as i32).to_le_bytes());
        if has_file_name_hash {
            index.extend_from_slice(&entry.file_name_hash.unwrap_or(0).to_le_bytes());
        }
        if has_compression_flag {
            index.push(u8::from(entry.is_compressed));
        }
        index.extend_from_slice(entry.name.as_bytes());
        index.push(0);
    }
    if index.len() as u64 > I32_MAX {
        return fail("Packed-file index is too large");
    }

    let dependency_bytes = match &metadata.dependency_bytes {
        Some(b) => b.clone(),
        None => create_dependency_bytes(&metadata.dependencies)?,
    };
    if dependency_bytes.len() as u64 > I32_MAX {
        return fail("Dependency index is too large");
    }
    let dependency_count = count_dependency_names(&dependency_bytes, output_path)?;
    let mut header = [0u8; PFH_HEADER_SIZE];
    header[0..4].copy_from_slice(metadata.game.signature().as_bytes());
    header[4..8].copy_from_slice(&byte_mask.to_le_bytes());
    header[8..12].copy_from_slice(&dependency_count.to_le_bytes());
    header[12..16].copy_from_slice(&(dependency_bytes.len() as i32).to_le_bytes());
    header[16..20].copy_from_slice(&(entries.len() as i32).to_le_bytes());
    header[20..24].copy_from_slice(&(index.len() as i32).to_le_bytes());
    header[24..28].copy_from_slice(&metadata.header_buffer);

    let mut prefix = Vec::with_capacity(header.len() + dependency_bytes.len() + index.len());
    prefix.extend_from_slice(&header);
    prefix.extend_from_slice(&dependency_bytes);
    prefix.extend_from_slice(&index);
    Ok(prefix)
}

/// Writes prefix, payloads and trailing bytes; returns the number of bytes written.
fn write_pack_to<W: Write>(
    w: &mut W,
    prefix: &[u8],
    entries: &[PackWriteEntry],
    metadata: &PackWriteMetadata,
) -> Result<u64, PackError> {
    w.write_all(prefix).map_err(io_err)?;
    let mut position = prefix.len() as u64;
    let mut sources: HashMap<String, File> = HashMap::new();
    for entry in entries {
        match &entry.data {
            WriteData::Buffer(b) => {
                w.write_all(b).map_err(io_err)?;
                position += b.len() as u64;
            }
            WriteData::Source { path, start_pos, file_size } => {
                if !sources.contains_key(path) {
                    sources.insert(path.clone(), File::open(path).map_err(|e| open_error(path, &e))?);
                }
                let file = &sources[path];
                let mut chunk = vec![0u8; (*file_size).min(COPY_CHUNK as u64) as usize];
                let mut copied = 0u64;
                while copied < *file_size {
                    let wanted = (*file_size - copied).min(chunk.len() as u64) as usize;
                    let mut got = 0usize;
                    while got < wanted {
                        match file.read_at(&mut chunk[got..wanted], start_pos + copied + got as u64) {
                            Ok(0) => break,
                            Ok(n) => got += n,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                            Err(e) => return Err(io_err(e)),
                        }
                    }
                    if got != wanted {
                        return fail(format!("Short read copying {} from {path} at {}", entry.name, start_pos + copied));
                    }
                    w.write_all(&chunk[..wanted]).map_err(io_err)?;
                    position += wanted as u64;
                    copied += wanted as u64;
                }
            }
        }
    }
    if let Some(t) = &metadata.trailing_bytes {
        w.write_all(t).map_err(io_err)?;
        position += t.len() as u64;
    }
    Ok(position)
}

/// Mirrors what Node reports for a missing file; other errors use the OS message.
fn open_error(path: &str, e: &io::Error) -> PackError {
    if e.kind() == io::ErrorKind::NotFound {
        PackError(format!("ENOENT: no such file or directory, open '{path}'"))
    } else {
        PackError(e.to_string())
    }
}

/// `writeRawPack`: writes straight to `output_path` (created or truncated), then truncates to the written
/// length and fsyncs. Validation failures happen before the file is touched.
pub fn write_raw_pack(output_path: &str, entries: &[PackWriteEntry], metadata: &PackWriteMetadata) -> Result<(), PackError> {
    // All validation happens before the file is touched (an existing output survives a validation error).
    let prefix = build_prefix(output_path, entries, metadata)?;
    let file = File::create(output_path).map_err(|e| open_error(output_path, &e))?;
    let mut w = BufWriter::with_capacity(COPY_CHUNK, file);
    let position = write_pack_to(&mut w, &prefix, entries, metadata)?;
    w.flush().map_err(io_err)?;
    let file = w.into_inner().map_err(|e| io_err(e.into_error()))?;
    file.set_len(position).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

/// Options of `rewritePackFromIndex`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewriteOptions {
    pub replace_duplicates: bool,
    pub removed_file_names: Vec<String>,
    pub dependency_packs: Vec<String>,
    pub pack_type: Option<PackType>,
}

fn is_js_whitespace(c: char) -> bool {
    // ECMAScript WhiteSpace and LineTerminator: Unicode White_Space, minus U+0085, plus U+FEFF.
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `normalizePackFilePathKey` (src/utility/packFilePathUtils.ts).
pub fn normalize_pack_file_path_key(value: &str) -> String {
    let mut collapsed = String::with_capacity(value.len());
    let mut last_sep = false;
    for c in value.chars() {
        let c = if c == '/' { '\\' } else { c };
        if c == '\\' {
            if !last_sep {
                collapsed.push(c);
            }
            last_sep = true;
        } else {
            collapsed.push(c);
            last_sep = false;
        }
    }
    collapsed.trim_start_matches('\\').trim_matches(is_js_whitespace).to_lowercase()
}

/// `rewritePackFromIndex`: retained entries are copied from `index.path`, `additions` follow in the order given.
pub fn rewrite_pack_from_index(
    output_path: &str,
    index: &PackIndex,
    additions: Vec<PackWriteEntry>,
    options: &RewriteOptions,
) -> Result<(), PackError> {
    let new_keys: HashSet<String> = additions.iter().map(|e| normalize_pack_file_path_key(&e.name)).collect();
    let removed_keys: HashSet<String> = options.removed_file_names.iter().map(|n| normalize_pack_file_path_key(n)).collect();
    let should_remove = options.replace_duplicates || !removed_keys.is_empty();
    let mut entries: Vec<PackWriteEntry> = (0..index.entries.len())
        .filter(|i| {
            if !should_remove {
                return true;
            }
            let key = normalize_pack_file_path_key(&index.entries[*i].name);
            !new_keys.contains(&key) && !removed_keys.contains(&key)
        })
        .map(|i| PackWriteEntry::from_index_entry(index, i))
        .collect();
    entries.extend(additions);

    let mut metadata = PackWriteMetadata::from_index(index);
    metadata.pack_type = options.pack_type;
    if !options.dependency_packs.is_empty() {
        metadata.dependencies = options.dependency_packs.clone();
        metadata.dependency_bytes = None;
    }
    write_raw_pack(output_path, &entries, &metadata)
}

/// `comparePackedFileNames`: UTF-16 code unit order.
pub fn compare_packed_file_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Reserves a unique sibling so concurrent writes can each build a complete output before publishing.
fn unique_temp(path: &str) -> Result<String, PackError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    for _ in 0..1024 {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = format!("{path}.whmm-tmp-{}-{n}", std::process::id());
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(_) => return Ok(tmp),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_err(e)),
        }
    }
    Err(PackError(format!("Cannot create temporary file for {path}: too many collisions")))
}

/// A failed publication leaves the caller's pending edits available for a retry.
#[derive(Debug)]
pub enum PackSaveError {
    TargetExists,
    TargetLocked(PackError),
    SourceChanged,
    Write(PackError),
}

fn publish_without_replace(tmp: &str, path: &str) -> io::Result<()> {
    fs::hard_link(tmp, path)?;
    // The target is already committed. A failure to remove the temporary link must not turn a
    // complete save into an apparent failure.
    let _ = fs::remove_file(tmp);
    Ok(())
}

fn publish_temp(tmp: &str, path: &str, overwrite: bool) -> Result<(), PackSaveError> {
    if overwrite {
        fs::rename(tmp, path).map_err(|e| {
            // Windows can report access denied, sharing violation or lock violation when a
            // destination is open without delete sharing. Linux reports EPERM for a denied rename.
            let blocked = (cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)))
                || (cfg!(unix) && e.raw_os_error() == Some(1));
            if blocked && Path::new(path).is_file() {
                PackSaveError::TargetLocked(io_err(e))
            } else {
                PackSaveError::Write(io_err(e))
            }
        })
    } else {
        publish_without_replace(tmp, path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                PackSaveError::TargetExists
            } else {
                PackSaveError::Write(io_err(e))
            }
        })
    }
}

fn write_and_publish(
    path: &str,
    overwrite: bool,
    write: impl FnOnce(&str) -> Result<(), PackError>,
    before_publish: impl FnOnce() -> Result<(), PackSaveError>,
) -> Result<(), PackSaveError> {
    let tmp = unique_temp(path).map_err(PackSaveError::Write)?;
    let result = write(&tmp).map_err(PackSaveError::Write)
        .and_then(|()| before_publish())
        .and_then(|()| publish_temp(&tmp, path, overwrite));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_via_temp(path: &str, write: impl FnOnce(&str) -> Result<(), PackError>) -> Result<(), PackError> {
    write_and_publish(path, true, write, || Ok(())).map_err(|error| match error {
        PackSaveError::TargetLocked(error) | PackSaveError::Write(error) => error,
        PackSaveError::TargetExists => PackError(format!("Pack file already exists at: {path}")),
        PackSaveError::SourceChanged => PackError("Pack source changed while saving".to_string()),
    })
}

/// Atomically publishes an edited or new pack after the caller revalidates the source.
pub fn write_pack_gui_as(
    path: &str,
    game: PackGame,
    additions: Vec<PackWriteEntry>,
    existing: Option<&PackReader>,
    options: &RewriteOptions,
    overwrite: bool,
    before_publish: impl FnOnce() -> Result<(), PackSaveError>,
) -> Result<(), PackSaveError> {
    write_and_publish(path, overwrite, |tmp| match existing {
        Some(reader) => rewrite_pack_from_index(tmp, reader.index(), additions, options),
        None => write_new_pack(tmp, game, additions, &options.dependency_packs, options.pack_type.unwrap_or(PackType::Mod)),
    }, before_publish)
}

/// Atomically copies a source pack to a new Save As target, with the same no-clobber guarantee.
pub fn copy_pack_atomic(
    source: &str,
    path: &str,
    overwrite: bool,
    before_publish: impl FnOnce() -> Result<(), PackSaveError>,
) -> Result<(), PackSaveError> {
    write_and_publish(path, overwrite, |tmp| {
        let mut input = File::open(source).map_err(io_err)?;
        let mut output = File::create(tmp).map_err(io_err)?;
        io::copy(&mut input, &mut output).map_err(io_err)?;
        output.sync_all().map_err(io_err)
    }, before_publish)
}

/// `writePackSorted`: a new pack, entries sorted by name (stable), uncompressed, mask 3 (mod) or 4 (movie),
/// header buffer `FF FF FF 7F`. Unlike TS, which writes straight to `path`, this goes through a temp file and
/// a rename (user decision, S4a).
pub fn write_pack_sorted(
    path: &str,
    game: PackGame,
    files: Vec<PackWriteEntry>,
    dependency_packs: &[String],
    pack_type: PackType,
) -> Result<(), PackError> {
    write_via_temp(path, |tmp| write_new_pack(tmp, game, files, dependency_packs, pack_type))
}

fn write_new_pack(
    path: &str,
    game: PackGame,
    mut files: Vec<PackWriteEntry>,
    dependency_packs: &[String],
    pack_type: PackType,
) -> Result<(), PackError> {
    files.sort_by(|a, b| {
        match (&a.name_sort_key, &b.name_sort_key) {
            (None, None) => compare_packed_file_names(&a.name, &b.name),
            (Some(a), Some(b)) => a.cmp(b),
            (Some(key), None) => key.iter().copied().cmp(b.name.encode_utf16()),
            (None, Some(key)) => a.name.encode_utf16().cmp(key.iter().copied()),
        }
    });
    let metadata = PackWriteMetadata {
        game,
        byte_mask: pack_type.byte_mask(),
        ref_file_count: 0,
        header_buffer: [0xff, 0xff, 0xff, 0x7f],
        dependencies: dependency_packs.to_vec(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    write_raw_pack(path, &files, &metadata)
}

/// `writePackAppendFast`: rewrites `existing` into a temp file next to `path` (additions uncompressed,
/// appended after the retained entries, no re-sort), then moves it over `path`. TS names the temp file
/// `<path>_ddMMyy_HHmmss`; the name is not observable, so this uses a unique sibling.
pub fn write_pack_append_fast(
    path: &str,
    existing: &PackIndex,
    additions: Vec<PackWriteEntry>,
    options: &RewriteOptions,
) -> Result<(), PackError> {
    write_via_temp(path, |tmp| rewrite_pack_from_index(tmp, existing, additions, options))
}

/// `writePack`: GUI save entry point. `existing` is the pack being edited (None for a new pack). An empty
/// edit (no additions and nothing removed) does nothing, like TS.
pub fn write_pack_gui(
    path: &str,
    game: PackGame,
    additions: Vec<PackWriteEntry>,
    existing: Option<&PackReader>,
    options: &RewriteOptions,
) -> Result<(), PackError> {
    if additions.is_empty() && options.removed_file_names.is_empty() {
        return Ok(());
    }
    match existing {
        None => write_pack_sorted(path, game, additions, &options.dependency_packs, options.pack_type.unwrap_or(PackType::Mod)),
        Some(reader) => write_pack_append_fast(path, reader.index(), additions, options),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{read_pack_index_from, DEFAULT_MAX_INDEX_BYTES};

    struct Dir(std::path::PathBuf);

    #[test]
    fn staged_publication_keeps_existing_targets_and_cleans_up_on_failed_validation() {
        let dir = Dir::new("checked-save");
        let source = dir.file("source.pack");
        let target = dir.file("target.pack");
        fs::write(&source, b"source bytes").unwrap();
        fs::write(&target, b"keep this").unwrap();

        assert!(matches!(copy_pack_atomic(&source, &target, false, || Ok(())), Err(PackSaveError::TargetExists)));
        assert!(matches!(
            copy_pack_atomic(&source, &target, true, || Err(PackSaveError::SourceChanged)),
            Err(PackSaveError::SourceChanged)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"keep this");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);

        copy_pack_atomic(&source, &target, true, || Ok(())).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"source bytes");
    }

    #[cfg(windows)]
    #[test]
    fn staged_publication_reports_a_locked_destination() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = Dir::new("locked-save");
        let source = dir.file("source.pack");
        let target = dir.file("target.pack");
        fs::write(&source, b"source bytes").unwrap();
        fs::write(&target, b"keep this").unwrap();
        let lock = OpenOptions::new().read(true).share_mode(1).open(&target).unwrap();
        assert!(matches!(copy_pack_atomic(&source, &target, true, || Ok(())), Err(PackSaveError::TargetLocked(_))));
        assert_eq!(fs::read(&target).unwrap(), b"keep this");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        drop(lock);

        copy_pack_atomic(&source, &target, true, || Ok(())).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"source bytes");
    }

    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("whmm-pack-write-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        fn file(&self, n: &str) -> String {
            self.0.join(n).to_string_lossy().into_owned()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn meta(game: PackGame) -> PackWriteMetadata {
        PackWriteMetadata {
            game,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0xff, 0xff, 0xff, 0x7f],
            dependencies: vec![],
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        }
    }

    fn parse(bytes: &[u8], game: PackGame) -> PackIndex {
        parse_at(bytes, game, "p")
    }

    fn parse_at(bytes: &[u8], game: PackGame, path: &str) -> PackIndex {
        read_pack_index_from(bytes, bytes.len() as u64, path, path.into(), game, DEFAULT_MAX_INDEX_BYTES).unwrap()
    }

    fn msg<T: std::fmt::Debug>(r: Result<T, PackError>) -> String {
        r.expect_err("expected an error").0
    }

    #[test]
    fn layout_and_round_trip() {
        let d = Dir::new("layout");
        let out = d.file("a.pack");
        let mut m = meta(PackGame::Wh3);
        m.dependencies = vec!["x.pack".into(), "y.pack".into()];
        m.trailing_bytes = Some(vec![9, 9]);
        let entries = vec![
            PackWriteEntry::buffer("a\\one.txt", b"hello".to_vec(), false),
            PackWriteEntry::buffer("b\u{e9}\\two.bin", vec![1, 2, 3], true),
        ];
        write_raw_pack(&out, &entries, &m).unwrap();
        let bytes = fs::read(&out).unwrap();
        assert_eq!(&bytes[0..4], b"PFH5");
        assert_eq!(i32::from_le_bytes(bytes[4..8].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(bytes[8..12].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(bytes[12..16].try_into().unwrap()), 14);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 2);
        // (4 + 1 + len + 1) per entry
        assert_eq!(i32::from_le_bytes(bytes[20..24].try_into().unwrap()), (4 + 1 + 9 + 1) + (4 + 1 + 11 + 1));
        assert_eq!(&bytes[24..28], &[0xff, 0xff, 0xff, 0x7f]);
        let idx = parse(&bytes, PackGame::Wh3);
        assert_eq!(idx.dependencies, ["x.pack", "y.pack"]);
        assert_eq!(idx.entries.len(), 2);
        assert!(!idx.entries[0].is_compressed && idx.entries[1].is_compressed);
        assert_eq!(idx.entries[1].name, "b\u{e9}\\two.bin");
        let s = idx.entries[0].start_pos as usize;
        assert_eq!(&bytes[s..s + 5], b"hello");
        assert_eq!(idx.trailing_bytes, [9, 9]);
        assert_eq!(&bytes[bytes.len() - 2..], &[9, 9]);
    }

    #[test]
    fn filename_hash_and_compression_flags() {
        let d = Dir::new("flags");
        let out = d.file("a.pack");
        let mut m = meta(PackGame::Wh3);
        m.byte_mask = 0x43;
        let mut e = PackWriteEntry::buffer("f", vec![7], false);
        assert_eq!(msg(write_raw_pack(&out, &[e.clone()], &m)), "Packed file f is missing its filename hash");
        assert!(!std::path::Path::new(&out).exists());
        e.file_name_hash = Some(0xdead_beef);
        write_raw_pack(&out, &[e.clone()], &m).unwrap();
        let bytes = fs::read(&out).unwrap();
        let idx = parse(&bytes, PackGame::Wh3);
        assert_eq!(idx.entries[0].file_name_hash, Some(0xdead_beef));
        assert_eq!(&bytes[28..32], &1i32.to_le_bytes());
        assert_eq!(&bytes[32..36], &0xdead_beefu32.to_le_bytes());
        // PFH4 games have no compression flag.
        let mut m4 = meta(PackGame::Attila);
        e.file_name_hash = None;
        write_raw_pack(&out, &[e.clone()], &m4).unwrap();
        let b4 = fs::read(&out).unwrap();
        assert_eq!(&b4[0..4], b"PFH4");
        assert_eq!(i32::from_le_bytes(b4[20..24].try_into().unwrap()), 4 + 1 + 1);
        assert_eq!(parse(&b4, PackGame::Attila).entries[0].name, "f");
        e.is_compressed = true;
        assert_eq!(msg(write_raw_pack(&out, &[e], &m4)), "Game attila does not support compressed index entries");
        m4.byte_mask = 0x80;
        assert_eq!(msg(write_raw_pack(&out, &[], &m4)), "Unsupported PFH byteMask metadata 0x80");
    }

    #[test]
    fn pack_type_overrides_mask_and_truncates_existing_file() {
        let d = Dir::new("trunc");
        let out = d.file("a.pack");
        fs::write(&out, vec![0xaa; 4096]).unwrap();
        let mut m = meta(PackGame::Wh3);
        m.pack_type = Some(PackType::Movie);
        write_raw_pack(&out, &[PackWriteEntry::buffer("m", vec![1], false)], &m).unwrap();
        let bytes = fs::read(&out).unwrap();
        assert_eq!(i32::from_le_bytes(bytes[4..8].try_into().unwrap()), 4);
        assert_eq!(bytes.len(), 28 + 7 + 1);
    }

    #[test]
    fn validation_errors() {
        let d = Dir::new("errors");
        let out = d.file("a.pack");
        let m = meta(PackGame::Wh3);
        assert_eq!(msg(write_raw_pack(&out, &[PackWriteEntry::buffer("", vec![], false)], &m)), "Invalid packed filename: \"\"");
        assert_eq!(msg(write_raw_pack(&out, &[PackWriteEntry::buffer("a\0b", vec![], false)], &m)), "Invalid packed filename: \"a\\u0000b\"");
        let mut bad = m.clone();
        bad.ref_file_count = -1;
        assert_eq!(msg(write_raw_pack(&out, &[], &bad)), "Invalid reference count -1");
        let mut dep = m.clone();
        dep.dependencies = vec!["a\0".into()];
        assert_eq!(msg(write_raw_pack(&out, &[], &dep)), "Dependency pack names cannot contain null bytes");
        let mut raw = m.clone();
        raw.dependency_bytes = Some(b"abc".to_vec());
        assert_eq!(msg(write_raw_pack(&out, &[], &raw)), format!("Invalid pack {out}: dependency index is not null terminated"));
        let src = PackWriteEntry {
            name: "s".into(),
            name_sort_key: None,
            is_compressed: false,
            file_name_hash: None,
            data: WriteData::Source { path: d.file("missing.pack"), start_pos: 0, file_size: 3 },
        };
        assert!(msg(write_raw_pack(&out, &[src.clone()], &m)).starts_with("ENOENT: no such file or directory, open"));
        let big = PackWriteEntry { data: WriteData::Source { path: out.clone(), start_pos: 0, file_size: 0x8000_0000 }, ..src.clone() };
        assert_eq!(msg(write_raw_pack(&out, &[big], &m)), "Packed file s has unsupported size 2147483648");
        // A short source read.
        let tiny = d.file("tiny.bin");
        fs::write(&tiny, [1, 2]).unwrap();
        let short = PackWriteEntry { data: WriteData::Source { path: tiny.clone(), start_pos: 1, file_size: 5 }, ..src };
        assert_eq!(msg(write_raw_pack(&out, &[short], &m)), format!("Short read copying s from {tiny} at 1"));
    }

    #[test]
    fn rewrite_from_index_replace_remove_dependencies() {
        let d = Dir::new("rewrite");
        let src = d.file("src.pack");
        let mut m = meta(PackGame::Wh3);
        m.dependencies = vec!["dep.pack".into()];
        m.trailing_bytes = Some(vec![5]);
        let entries = vec![
            PackWriteEntry::buffer("db\\a_tables\\x", vec![1; 10], true),
            PackWriteEntry::buffer("text\\b.loc", vec![2; 3], false),
            PackWriteEntry::buffer("text\\c.txt", vec![3; 4], false),
        ];
        write_raw_pack(&src, &entries, &m).unwrap();
        let src_bytes = fs::read(&src).unwrap();
        let idx = parse_at(&src_bytes, PackGame::Wh3, &src);

        // No change: byte identical (dependency bytes and trailing bytes preserved).
        let same = d.file("same.pack");
        rewrite_pack_from_index(&same, &idx, vec![], &RewriteOptions::default()).unwrap();
        assert_eq!(fs::read(&same).unwrap(), src_bytes);

        // Replace (slash/case-insensitive key), remove, add; dependency list changed.
        let out = d.file("out.pack");
        let opts = RewriteOptions {
            replace_duplicates: true,
            removed_file_names: vec!["/TEXT//c.txt ".into()],
            dependency_packs: vec!["n1.pack".into(), "n2.pack".into()],
            pack_type: None,
        };
        let adds = vec![PackWriteEntry::buffer("Text\\B.loc", vec![9; 2], false), PackWriteEntry::buffer("new", vec![8], true)];
        rewrite_pack_from_index(&out, &idx, adds, &opts).unwrap();
        let b = fs::read(&out).unwrap();
        let o = parse(&b, PackGame::Wh3);
        assert_eq!(o.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["db\\a_tables\\x", "Text\\B.loc", "new"]);
        assert_eq!(o.dependencies, ["n1.pack", "n2.pack"]);
        assert_eq!(o.trailing_bytes, [5]);
        let first = &o.entries[0];
        assert!(first.is_compressed);
        assert_eq!(&b[first.start_pos as usize..][..10], &[1; 10]);
        assert!(o.entries[2].is_compressed);

        // Without replaceDuplicates and removals nothing is dropped, duplicates are kept.
        let dup = d.file("dup.pack");
        rewrite_pack_from_index(&dup, &idx, vec![PackWriteEntry::buffer("text\\b.loc", vec![0], false)], &RewriteOptions::default()).unwrap();
        assert_eq!(parse(&fs::read(&dup).unwrap(), PackGame::Wh3).entries.len(), 4);

        // packType rewrites the mask.
        let movie = d.file("movie.pack");
        rewrite_pack_from_index(&movie, &idx, vec![], &RewriteOptions { pack_type: Some(PackType::Movie), ..Default::default() }).unwrap();
        assert_eq!(parse(&fs::read(&movie).unwrap(), PackGame::Wh3).header.byte_mask, 4);
    }

    #[test]
    fn sorted_new_pack_uses_utf16_order_and_gui_save_is_atomic() {
        let d = Dir::new("gui");
        let out = d.file("new.pack");
        let adds = vec![
            PackWriteEntry::buffer("\u{ffff}", vec![1], false),
            PackWriteEntry::buffer("\u{10000}", vec![2], false),
            PackWriteEntry::buffer("b", vec![3], false),
            PackWriteEntry::buffer("a", vec![4], false),
        ];
        write_pack_gui(&out, PackGame::Wh3, adds, None, &RewriteOptions { dependency_packs: vec!["d.pack".into()], ..Default::default() }).unwrap();
        let bytes = fs::read(&out).unwrap();
        let idx = parse(&bytes, PackGame::Wh3);
        assert_eq!(idx.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a", "b", "\u{10000}", "\u{ffff}"]);
        assert_eq!(idx.header.byte_mask, 3);
        assert_eq!(idx.dependencies, ["d.pack"]);
        // Append: additions land after the retained entries, the temp file is gone, no-op edits write nothing.
        let reader = PackReader::open(&out, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        write_pack_gui(&out, PackGame::Wh3, vec![], Some(&reader), &RewriteOptions::default()).unwrap();
        assert_eq!(fs::read(&out).unwrap(), bytes);
        write_pack_gui(&out, PackGame::Wh3, vec![PackWriteEntry::buffer("0", vec![5], false)], Some(&reader), &RewriteOptions::default()).unwrap();
        drop(reader);
        let after = parse(&fs::read(&out).unwrap(), PackGame::Wh3);
        assert_eq!(after.entries.last().unwrap().name, "0");
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    }
}
