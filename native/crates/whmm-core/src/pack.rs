//! Read-only PFH pack reader. Port of `readPackIndex` / `readRawPayload` / `readPayload`
//! (src/packCore/packFile.ts) and `readPackedFileIndexEntry` (src/utility/packFileIndex.ts).
//! Validation order and error messages mirror the TypeScript exactly; keep them in sync.
//! Pure std. Reads are positional, so concurrent reads need no shared cursor.
use std::fmt;
use std::fs::File;
use std::io;
use std::sync::Arc;

use crate::compression::{
    decompress_packed_payload, decompress_packed_payload_head, decompress_usual_payload, PayloadHead,
};

pub const PFH_HEADER_SIZE: usize = 28;
pub const PFH_FILENAME_HASH_MASK: i32 = 0x40;
pub const DEFAULT_MAX_INDEX_BYTES: u64 = 128 * 1024 * 1024;
pub const DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;

/// Final, user-visible message (already prefixed with `Invalid pack <path>: ` where TS does).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackError(pub String);

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PackError {}

fn fail<T>(path: &str, message: impl fmt::Display) -> Result<T, PackError> {
    Err(PackError(format!("Invalid pack {path}: {message}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackGame {
    Wh3,
    Wh2,
    ThreeKingdoms,
    Attila,
    Troy,
    Pharaoh,
    Dynasties,
    Rome2,
    Shogun2,
    Thrones,
}

impl PackGame {
    /// Ids as in `packGames` (src/packCore/gameContext.ts).
    pub fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "wh3" => Self::Wh3,
            "wh2" => Self::Wh2,
            "threeKingdoms" => Self::ThreeKingdoms,
            "attila" => Self::Attila,
            "troy" => Self::Troy,
            "pharaoh" => Self::Pharaoh,
            "dynasties" => Self::Dynasties,
            "rome2" => Self::Rome2,
            "shogun2" => Self::Shogun2,
            "thrones" => Self::Thrones,
            _ => return None,
        })
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Wh3 => "wh3",
            Self::Wh2 => "wh2",
            Self::ThreeKingdoms => "threeKingdoms",
            Self::Attila => "attila",
            Self::Troy => "troy",
            Self::Pharaoh => "pharaoh",
            Self::Dynasties => "dynasties",
            Self::Rome2 => "rome2",
            Self::Shogun2 => "shogun2",
            Self::Thrones => "thrones",
        }
    }

    /// `packGameToHeader`.
    pub fn signature(self) -> &'static str {
        match self {
            Self::Attila | Self::Rome2 | Self::Thrones => "PFH4",
            Self::Shogun2 => "PFH3",
            _ => "PFH5",
        }
    }

    /// `packGameSupportsCompression`.
    pub fn supports_compression(self) -> bool {
        matches!(
            self,
            Self::Wh3 | Self::Wh2 | Self::ThreeKingdoms | Self::Troy | Self::Pharaoh | Self::Dynasties
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackHeader {
    pub signature: [u8; 4],
    pub byte_mask: i32,
    pub ref_file_count: i32,
    pub dependency_index_size: i32,
    pub file_count: i32,
    pub file_index_size: i32,
    pub header_buffer: [u8; 4],
    pub raw_header: [u8; PFH_HEADER_SIZE],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackEntry {
    pub name: String,
    pub file_size: u32,
    pub start_pos: u64,
    pub is_compressed: bool,
    pub file_name_hash: Option<u32>,
}

/// Same data as TS `CorePack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackIndex {
    /// Resolved absolute path (what `path.resolve` gives on Windows).
    pub path: String,
    pub game: PackGame,
    pub file_size: u64,
    pub data_start: u64,
    pub header: PackHeader,
    pub dependency_bytes: Vec<u8>,
    pub dependencies: Vec<String>,
    pub entries: Vec<PackEntry>,
    pub trailing_bytes: Vec<u8>,
}

/// Positional read source (a file, or a byte slice in tests).
pub trait ReadAt {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize>;
}

impl ReadAt for File {
    #[cfg(windows)]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(self, buf, offset)
    }
    #[cfg(unix)]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buf, offset)
    }
}

impl ReadAt for [u8] {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(self.len());
        let n = buf.len().min(self.len() - start);
        buf[..n].copy_from_slice(&self[start..start + n]);
        Ok(n)
    }
}

/// Why `read_full` failed.
#[derive(Debug)]
pub enum ReadFailure {
    Io(String),
    /// End of file after `done` bytes.
    Short { done: usize },
}

/// Fills a `length` byte buffer from `position`, looping over partial reads.
pub fn read_full<R: ReadAt + ?Sized>(src: &R, length: usize, position: u64) -> Result<Vec<u8>, ReadFailure> {
    let mut out = vec![0u8; length];
    fill(src, &mut out, position)?;
    Ok(out)
}

fn fill<R: ReadAt + ?Sized>(src: &R, out: &mut [u8], position: u64) -> Result<(), ReadFailure> {
    let mut done = 0usize;
    while done < out.len() {
        let count = loop {
            match src.read_at(&mut out[done..], position + done as u64) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => break other.map_err(|e| ReadFailure::Io(e.to_string()))?,
            }
        };
        if count == 0 {
            return Err(ReadFailure::Short { done });
        }
        done += count;
    }
    Ok(())
}

/// `readExactly`: loops until `length` bytes or a zero-byte read (`short read at offset N`).
fn read_exactly<R: ReadAt + ?Sized>(src: &R, length: u64, position: u64, label: &str) -> Result<Vec<u8>, PackError> {
    let len = usize::try_from(length).map_err(|_| PackError(format!("Invalid pack {label}: payload too large")))?;
    read_full(src, len, position).map_err(|e| exact_error(e, position, label))
}

fn exact_error(error: ReadFailure, position: u64, label: &str) -> PackError {
    match error {
        ReadFailure::Io(message) => PackError(message),
        ReadFailure::Short { done } => PackError(format!(
            "Invalid pack {label}: short read at offset {}",
            position + done as u64
        )),
    }
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_dependencies(bytes: &[u8], label: &str) -> Result<Vec<String>, PackError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes[bytes.len() - 1] != 0 {
        return fail(label, "dependency index is not null terminated");
    }
    Ok(bytes[..bytes.len() - 1]
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(lossy)
        .collect())
}

struct ParsedEntry {
    name: String,
    file_size: i32,
    is_compressed: bool,
    file_name_hash: Option<u32>,
    next: usize,
}

/// `readPackedFileIndexEntry` with `strictCompressionFlag = true`. `Ok(None)` is TS `undefined`;
/// `Err` is the unprefixed error TS throws for a compression flag above 1.
fn read_index_entry(
    index: &[u8],
    position: usize,
    has_compression_flag: bool,
    has_hash: bool,
) -> Result<Option<ParsedEntry>, PackError> {
    let mut next = position;
    if next + 4 > index.len() {
        return Ok(None);
    }
    let file_size = i32_at(index, next);
    next += 4;
    let mut file_name_hash = None;
    if has_hash {
        if next + 4 > index.len() {
            return Ok(None);
        }
        file_name_hash = Some(i32_at(index, next) as u32);
        next += 4;
    }
    let mut is_compressed = false;
    if has_compression_flag {
        if next + 1 > index.len() {
            return Ok(None);
        }
        let flag = index[next];
        if flag > 1 {
            return Err(PackError(format!("Invalid packed-file compression flag {flag} at {next}")));
        }
        is_compressed = flag == 1;
        next += 1;
    }
    let Some(rel) = index[next..].iter().position(|b| *b == 0) else {
        return Ok(None);
    };
    let name_end = next + rel;
    Ok(Some(ParsedEntry {
        name: lossy(&index[next..name_end]),
        file_size,
        is_compressed,
        file_name_hash,
        next: name_end + 1,
    }))
}

/// Strict PFH header + index read from any positional source of `size` bytes. `label` is the path
/// as given by the caller (used in messages); `resolved_path` goes into the result.
pub fn read_pack_index_from<R: ReadAt + ?Sized>(
    src: &R,
    size: u64,
    label: &str,
    resolved_path: String,
    game: PackGame,
    max_index_bytes: u64,
) -> Result<PackIndex, PackError> {
    if size < PFH_HEADER_SIZE as u64 {
        return fail(label, format!("header is truncated ({size} bytes)"));
    }
    let raw = read_exactly(src, PFH_HEADER_SIZE as u64, 0, label)?;
    let mut raw_header = [0u8; PFH_HEADER_SIZE];
    raw_header.copy_from_slice(&raw);
    let signature: [u8; 4] = raw_header[0..4].try_into().unwrap();
    let expected = game.signature();
    // TS decodes with "ascii" (high bit stripped).
    let actual: String = signature.iter().map(|b| (b & 0x7f) as char).collect();
    if actual != expected {
        return fail(label, format!("header {actual} does not match game {} ({expected})", game.id()));
    }

    let byte_mask = i32_at(&raw_header, 4);
    let ref_file_count = i32_at(&raw_header, 8);
    let dependency_index_size = i32_at(&raw_header, 12);
    let file_count = i32_at(&raw_header, 16);
    let file_index_size = i32_at(&raw_header, 20);
    let header_buffer: [u8; 4] = raw_header[24..28].try_into().unwrap();

    for (name, value) in [
        ("reference count", ref_file_count),
        ("dependency index size", dependency_index_size),
        ("file count", file_count),
        ("file index size", file_index_size),
    ] {
        if value < 0 {
            return fail(label, format!("{name} is negative ({value})"));
        }
    }
    let dep_size = dependency_index_size as u64;
    let idx_size = file_index_size as u64;
    if dep_size > max_index_bytes || idx_size > max_index_bytes {
        return fail(label, format!("index section exceeds configured {max_index_bytes} byte limit"));
    }
    if dep_size + idx_size > max_index_bytes {
        return fail(label, format!("combined indexes exceed configured {max_index_bytes} byte limit"));
    }

    let index_start = PFH_HEADER_SIZE as u64 + dep_size;
    let data_start = index_start + idx_size;
    if data_start > size {
        return fail(label, format!("index ends at {data_start}, beyond file size {size}"));
    }

    let has_compression_flag = game.supports_compression();
    let has_hash = byte_mask & PFH_FILENAME_HASH_MASK != 0;
    let min_entry_size = 4 + if has_hash { 4 } else { 0 } + u64::from(has_compression_flag) + 1;
    if file_count as u64 > idx_size / min_entry_size {
        return fail(label, format!("file count {file_count} cannot fit in {idx_size} byte index"));
    }

    let dependency_bytes = read_exactly(src, dep_size, PFH_HEADER_SIZE as u64, label)?;
    let dependencies = parse_dependencies(&dependency_bytes, label)?;
    let packed_index = read_exactly(src, idx_size, index_start, label)?;
    let mut entries = Vec::with_capacity(file_count as usize);
    let mut index_position = 0usize;
    let mut payload_position = data_start;

    for i in 0..file_count {
        let Some(entry) = read_index_entry(&packed_index, index_position, has_compression_flag, has_hash)? else {
            return fail(label, format!("could not parse packed-file index entry {i}"));
        };
        if entry.file_size < 0 {
            return fail(label, format!("entry {i} has a negative payload size"));
        }
        if entry.name.is_empty() {
            return fail(label, format!("entry {i} has an empty filename"));
        }
        let start_pos = payload_position;
        payload_position += entry.file_size as u64;
        if payload_position > size {
            return fail(label, format!("payload for entry {i} ends at {payload_position}, beyond file size {size}"));
        }
        entries.push(PackEntry {
            name: entry.name,
            file_size: entry.file_size as u32,
            start_pos,
            is_compressed: entry.is_compressed,
            file_name_hash: entry.file_name_hash,
        });
        index_position = entry.next;
    }
    if index_position != packed_index.len() {
        return fail(label, format!("file index has {} unclaimed trailing bytes", packed_index.len() - index_position));
    }
    let trailing_size = size - payload_position;
    if trailing_size > max_index_bytes {
        return fail(label, format!("trailing data exceeds configured {max_index_bytes} byte limit"));
    }
    let trailing_bytes = read_exactly(src, trailing_size, payload_position, label)?;

    Ok(PackIndex {
        path: resolved_path,
        game,
        file_size: size,
        data_start,
        header: PackHeader {
            signature,
            byte_mask,
            ref_file_count,
            dependency_index_size,
            file_count,
            file_index_size,
            header_buffer,
            raw_header,
        },
        dependency_bytes,
        dependencies,
        entries,
        trailing_bytes,
    })
}

/// Best-effort `path.resolve` for Windows: absolute, `.`/`..` and separators normalised.
pub fn resolve_path(path: &str) -> String {
    let resolved = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let text = resolved.to_string_lossy().into_owned();
    // Node drops a trailing separator unless the path is a root.
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.len() < text.len() && !trimmed.is_empty() && !trimmed.ends_with(':') {
        trimmed.to_string()
    } else {
        text
    }
}

/// Mirrors what Node reports for a missing file; other errors use the OS message.
fn open_error(path: &str, e: &io::Error) -> PackError {
    if e.kind() == io::ErrorKind::NotFound {
        PackError(format!("ENOENT: no such file or directory, open '{path}'"))
    } else {
        PackError(e.to_string())
    }
}

/// An open pack: index plus a positional-read handle. Reads take `&self` and are thread safe.
/// `File::open` in std uses FILE_SHARE_READ|WRITE|DELETE on Windows (same as libuv), so holding the
/// handle does not block mod updates or deletion of the pack.
#[derive(Debug)]
pub struct PackReader {
    file: File,
    index: Arc<PackIndex>,
}

impl PackReader {
    pub fn open(path: &str, game: PackGame, max_index_bytes: u64) -> Result<Self, PackError> {
        let file = File::open(path).map_err(|e| open_error(path, &e))?;
        let meta = file.metadata().map_err(|e| PackError(e.to_string()))?;
        if !meta.is_file() {
            return fail(path, "path is not a regular file");
        }
        let index = read_pack_index_from(&file, meta.len(), path, resolve_path(path), game, max_index_bytes)?;
        Ok(Self { file, index: Arc::new(index) })
    }

    /// A reader over an already opened file and the index read from it.
    pub fn from_parts(file: File, index: Arc<PackIndex>) -> Self {
        Self { file, index }
    }

    pub fn index(&self) -> &PackIndex {
        &self.index
    }

    /// The file and the index, for a caller that keeps the index and reopens the file as it needs it.
    pub fn into_parts(self) -> (File, Arc<PackIndex>) {
        (self.file, self.index)
    }

    /// Stored bytes exactly as in the pack (still compressed if the entry is).
    pub fn read_raw(&self, i: usize) -> Result<Vec<u8>, PackError> {
        read_raw_from(&self.file, &self.index, i)
    }

    /// Logical payload, decompressed when the index marks it so (TS `readPayload`).
    pub fn read_payload(&self, i: usize, max_logical: u64) -> Result<Vec<u8>, PackError> {
        read_payload_from(&self.file, &self.index, i, max_logical)
    }

    /// [`Self::read_payload`] for a caller that only looks at the bytes. Reading many entries is much faster this way:
    /// the thread's buffers are reused, where a new one for every entry costs more than the decompression.
    pub fn with_payload<T>(&self, i: usize, max_logical: u64, run: impl FnOnce(&[u8]) -> T) -> Result<T, PackError> {
        self.with_stored_payload(i, max_logical, |_| Err(()), |data, ()| run(data))
    }

    /// [`Self::with_payload`] for a caller that looks at the stored bytes first, which are read once: `stored` answers
    /// from them (`Ok`), or has `run` given the payload, with what it passes on (`Err`).
    pub fn with_stored_payload<T, S>(
        &self,
        i: usize,
        max_logical: u64,
        stored: impl FnOnce(&[u8]) -> Result<T, S>,
        run: impl FnOnce(&[u8], S) -> T,
    ) -> Result<T, PackError> {
        let entry = entry_at(&self.index, i)?;
        if u64::from(entry.file_size) > max_logical.min(REUSED_MAX as u64) {
            within_limit(entry, max_logical)?;
            let raw = self.read_raw(i)?;
            return match stored(&raw) {
                Ok(done) => Ok(done),
                Err(passed) if !entry.is_compressed => Ok(run(&raw, passed)),
                Err(passed) => logical_payload(entry, &raw, max_logical).map(|data| run(&data, passed)),
            };
        }
        // Taken, not borrowed: `run` may read another entry.
        let mut buffers = REUSED.take();
        let result = (|| {
            read_raw_into(&self.file, &self.index, i, &mut buffers.stored)?;
            let passed = match stored(&buffers.stored) {
                Ok(done) => return Ok(done),
                Err(passed) => passed,
            };
            if !entry.is_compressed {
                return Ok(run(&buffers.stored, passed));
            }
            let max = usize::try_from(max_logical).unwrap_or(usize::MAX).min(REUSED_MAX);
            match decompress_usual_payload(&mut buffers.zstd, &buffers.stored, &mut buffers.logical, max) {
                Some(size) => Ok(run(&buffers.logical[..size], passed)),
                None => logical_payload(entry, &buffers.stored, max_logical).map(|data| run(&data, passed)),
            }
        })();
        REUSED.set(buffers);
        result
    }
}

/// The largest stored or logical payload [`PackReader::with_payload`] keeps a buffer for. A 4096x4096 BC7 texture with
/// its mips fits.
const REUSED_MAX: usize = 32 << 20;

#[derive(Default)]
struct Reused {
    zstd: Option<zstd::bulk::Decompressor<'static>>,
    stored: Vec<u8>,
    logical: Vec<u8>,
}

thread_local! {
    static REUSED: std::cell::RefCell<Reused> = std::cell::RefCell::new(Reused::default());
}

fn entry_at(index: &PackIndex, i: usize) -> Result<&PackEntry, PackError> {
    index
        .entries
        .get(i)
        .ok_or_else(|| PackError(format!("Invalid entry index {i} (pack has {} entries)", index.entries.len())))
}

/// `PackReader::read_raw` over any handle on the file the index was read from.
pub fn read_raw_from<R: ReadAt + ?Sized>(src: &R, index: &PackIndex, i: usize) -> Result<Vec<u8>, PackError> {
    let entry = stored_entry(index, i)?;
    read_exactly(src, u64::from(entry.file_size), entry.start_pos, &index.path)
}

/// An entry whose stored bytes lie inside the file.
fn stored_entry(index: &PackIndex, i: usize) -> Result<&PackEntry, PackError> {
    let entry = entry_at(index, i)?;
    let end = entry.start_pos + u64::from(entry.file_size);
    if end > index.file_size {
        return Err(PackError(format!(
            "Payload {} ends at {end}, beyond file size {}",
            entry.name, index.file_size
        )));
    }
    Ok(entry)
}

/// [`read_raw_from`] into a buffer of the caller.
fn read_raw_into<R: ReadAt + ?Sized>(
    src: &R,
    index: &PackIndex,
    i: usize,
    out: &mut Vec<u8>,
) -> Result<(), PackError> {
    let entry = stored_entry(index, i)?;
    out.resize(entry.file_size as usize, 0);
    fill(src, out, entry.start_pos).map_err(|e| exact_error(e, entry.start_pos, &index.path))
}

/// The first `max_bytes` stored bytes of an entry (`readRawPayloadPrefix`).
pub fn read_prefix_from<R: ReadAt + ?Sized>(
    src: &R,
    index: &PackIndex,
    i: usize,
    max_bytes: u64,
) -> Result<Vec<u8>, PackError> {
    let entry = entry_at(index, i)?;
    let length = u64::from(entry.file_size).min(max_bytes);
    read_exactly(src, length, entry.start_pos, &index.path)
}

/// The largest buffer [`read_payload_head_from`] keeps for its next call.
const STORED_KEPT: usize = 1 << 20;

thread_local! {
    /// The stored bytes of the last compressed payload whose start was read, reused for the next.
    static STORED: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The first `N` bytes of a compressed entry and its logical length, with the errors of [`read_payload_from`].
pub fn read_payload_head_from<const N: usize, R: ReadAt + ?Sized>(
    src: &R,
    index: &PackIndex,
    i: usize,
    max_logical: u64,
) -> Result<PayloadHead<N>, PackError> {
    let entry = entry_at(index, i)?;
    if u64::from(entry.file_size) > max_logical {
        return Err(PackError(format!(
            "Stored payload {} exceeds configured {max_logical} byte limit",
            entry.name
        )));
    }
    let max = usize::try_from(max_logical).unwrap_or(usize::MAX);
    STORED.with_borrow_mut(|raw| {
        read_raw_into(src, index, i, raw)?;
        let head = decompress_packed_payload_head(raw, max).map_err(|e| {
            PackError(format!("Failed to decompress packed payload ({}): {}", entry.name, e.0))
        });
        // Every thread of a scan has one of these, so a large entry's buffer is not kept.
        if raw.capacity() > STORED_KEPT {
            *raw = Vec::new();
        }
        head
    })
}

/// `PackReader::read_payload` over any handle on the file the index was read from.
pub fn read_payload_from<R: ReadAt + ?Sized>(
    src: &R,
    index: &PackIndex,
    i: usize,
    max_logical: u64,
) -> Result<Vec<u8>, PackError> {
    let entry = entry_at(index, i)?;
    within_limit(entry, max_logical)?;
    let raw = read_raw_from(src, index, i)?;
    if !entry.is_compressed {
        return Ok(raw);
    }
    logical_payload(entry, &raw, max_logical)
}

fn within_limit(entry: &PackEntry, max_logical: u64) -> Result<(), PackError> {
    if u64::from(entry.file_size) > max_logical {
        return Err(PackError(format!(
            "Stored payload {} exceeds configured {max_logical} byte limit",
            entry.name
        )));
    }
    Ok(())
}

/// The logical payload of a compressed entry's stored bytes.
fn logical_payload(entry: &PackEntry, raw: &[u8], max_logical: u64) -> Result<Vec<u8>, PackError> {
    let max = usize::try_from(max_logical).unwrap_or(usize::MAX);
    let logical = decompress_packed_payload(raw, max).map_err(|e| {
        PackError(format!("Failed to decompress packed payload ({}): {}", entry.name, e.0))
    })?;
    if logical.len() as u64 > max_logical {
        return Err(PackError(format!(
            "Logical payload {} exceeds configured {max_logical} byte limit",
            entry.name
        )));
    }
    Ok(logical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    struct TestEntry {
        name: Vec<u8>,
        payload: Vec<u8>,
        compressed: bool,
        hash: u32,
    }

    fn entry(name: &str, payload: &[u8]) -> TestEntry {
        TestEntry { name: name.as_bytes().to_vec(), payload: payload.to_vec(), compressed: false, hash: 0 }
    }

    fn build(game: PackGame, mask: i32, deps: &[&[u8]], entries: &[TestEntry], trailing: &[u8]) -> Vec<u8> {
        let hash = mask & PFH_FILENAME_HASH_MASK != 0;
        let mut dep_bytes = Vec::new();
        for d in deps {
            dep_bytes.extend_from_slice(d);
            dep_bytes.push(0);
        }
        let mut index = Vec::new();
        for e in entries {
            index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
            if hash {
                index.extend_from_slice(&e.hash.to_le_bytes());
            }
            if game.supports_compression() {
                index.push(u8::from(e.compressed));
            }
            index.extend_from_slice(&e.name);
            index.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(game.signature().as_bytes());
        out.extend_from_slice(&mask.to_le_bytes());
        out.extend_from_slice(&(deps.len() as i32).to_le_bytes());
        out.extend_from_slice(&(dep_bytes.len() as i32).to_le_bytes());
        out.extend_from_slice(&(entries.len() as i32).to_le_bytes());
        out.extend_from_slice(&(index.len() as i32).to_le_bytes());
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&dep_bytes);
        out.extend_from_slice(&index);
        for e in entries {
            out.extend_from_slice(&e.payload);
        }
        out.extend_from_slice(trailing);
        out
    }

    fn parse(bytes: &[u8], game: PackGame, max: u64) -> Result<PackIndex, PackError> {
        read_pack_index_from(bytes, bytes.len() as u64, "p.pack", "P".into(), game, max)
    }

    fn err(bytes: &[u8], game: PackGame) -> String {
        parse(bytes, game, 1 << 20).unwrap_err().0
    }

    #[test]
    fn parses_entries_hashes_deps_and_trailing() {
        let mut a = entry("data\\a.bin", &[1, 2, 3]);
        a.hash = 0xf123_4567;
        a.compressed = true;
        let b = entry("b", &[]);
        let bytes = build(PackGame::Wh3, 0x43, &[b"dep1.pack", b"dep2.pack"], &[a, b], &[9, 9]);
        let p = parse(&bytes, PackGame::Wh3, 1 << 20).unwrap();
        assert_eq!(p.dependencies, ["dep1.pack", "dep2.pack"]);
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.entries[0].file_name_hash, Some(0xf123_4567));
        assert!(p.entries[0].is_compressed);
        assert_eq!(p.entries[1].start_pos, p.data_start + 3);
        assert_eq!(p.trailing_bytes, [9, 9]);
        assert_eq!(p.file_size, bytes.len() as u64);
    }

    #[test]
    fn every_game_layout_parses() {
        for id in ["wh3", "wh2", "threeKingdoms", "attila", "troy", "pharaoh", "dynasties", "rome2", "shogun2", "thrones"] {
            let g = PackGame::from_id(id).unwrap();
            assert_eq!(g.id(), id);
            for mask in [3, 0x43] {
                let bytes = build(g, mask, &[], &[entry("x", &[7])], &[]);
                let p = parse(&bytes, g, 1 << 20).unwrap();
                assert_eq!(p.entries[0].name, "x");
                assert_eq!(p.entries[0].file_name_hash.is_some(), mask & 0x40 != 0);
            }
        }
        assert!(PackGame::from_id("nope").is_none());
    }

    #[test]
    fn zero_entries_and_lossy_names() {
        let bytes = build(PackGame::Wh3, 3, &[], &[], &[]);
        assert!(parse(&bytes, PackGame::Wh3, 1 << 20).unwrap().entries.is_empty());
        let mut e = entry("", &[1]);
        e.name = vec![b'a', 0xff, 0xc3, 0xa9, 0xed, 0xa0, 0x80];
        let p = parse(&build(PackGame::Wh3, 3, &[], &[e], &[]), PackGame::Wh3, 1 << 20).unwrap();
        assert_eq!(p.entries[0].name, "a\u{fffd}\u{e9}\u{fffd}\u{fffd}\u{fffd}");
    }

    #[test]
    fn each_validation_fires() {
        let good = build(PackGame::Wh3, 3, &[b"d"], &[entry("x", &[1, 2])], &[]);
        assert_eq!(err(&good[..10], PackGame::Wh3), "Invalid pack p.pack: header is truncated (10 bytes)");
        assert_eq!(
            err(&good, PackGame::Attila),
            "Invalid pack p.pack: header PFH5 does not match game attila (PFH4)"
        );
        let patch = |at: usize, v: i32| {
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            b
        };
        assert_eq!(err(&patch(8, -1), PackGame::Wh3), "Invalid pack p.pack: reference count is negative (-1)");
        assert_eq!(err(&patch(12, -2), PackGame::Wh3), "Invalid pack p.pack: dependency index size is negative (-2)");
        assert_eq!(err(&patch(16, -3), PackGame::Wh3), "Invalid pack p.pack: file count is negative (-3)");
        assert_eq!(err(&patch(20, -4), PackGame::Wh3), "Invalid pack p.pack: file index size is negative (-4)");
        assert!(err(&patch(20, 0x7fff_ffff), PackGame::Wh3).contains("index section exceeds configured"));
        assert!(parse(&good, PackGame::Wh3, 8).unwrap_err().0.contains("combined indexes exceed configured 8"));
        assert!(err(&patch(20, 100_000), PackGame::Wh3).contains("index ends at"));
        assert!(err(&patch(16, 50), PackGame::Wh3).contains("cannot fit in"));
        let mut trunc = good.clone();
        trunc.pop();
        assert!(err(&trunc, PackGame::Wh3).contains("payload for entry 0 ends at"));
        // unterminated dependency
        let mut dep = good.clone();
        dep[29] = b'z';
        assert!(err(&dep, PackGame::Wh3).contains("dependency index is not null terminated"));
        // bad compression flag: unprefixed message, index-relative offset
        let mut flag = good.clone();
        flag[28 + 2 + 4] = 2;
        assert_eq!(err(&flag, PackGame::Wh3), "Invalid packed-file compression flag 2 at 4");
        // missing name terminator
        let mut nt = good.clone();
        nt[28 + 2 + 6] = b'q';
        assert!(err(&nt, PackGame::Wh3).contains("could not parse packed-file index entry 0"));
        // negative size, empty name, unclaimed bytes, trailing limit
        let mut neg = good.clone();
        neg[30..34].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(err(&neg, PackGame::Wh3).contains("entry 0 has a negative payload size"));
        let mut empty = good.clone();
        empty[35] = 0;
        assert!(err(&empty, PackGame::Wh3).contains("entry 0 has an empty filename"));
        let mut extra = good.clone();
        extra[20..24].copy_from_slice(&(7i32 + 3).to_le_bytes());
        extra.splice(37..37, [0u8; 3]);
        assert!(err(&extra, PackGame::Wh3).contains("unclaimed trailing bytes"));
        let trailing = build(PackGame::Wh3, 3, &[], &[], &[0; 10]);
        assert!(parse(&trailing, PackGame::Wh3, 5).unwrap_err().0.contains("trailing data exceeds configured 5"));
    }

    #[test]
    fn short_read_message() {
        let bytes = [0u8; 4];
        assert_eq!(
            read_exactly(&bytes[..], 8, 0, "q").unwrap_err().0,
            "Invalid pack q: short read at offset 4"
        );
    }

    fn temp_file(bytes: &[u8]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("whmm-core-pack-{}-{}.pack", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn reader_reads_raw_and_payloads_and_enforces_limits() {
        let mut z = entry("z", &[]);
        z.payload = {
            let mut enc = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
            std::io::Write::write_all(&mut enc, &b"hello ".repeat(200)).unwrap();
            enc.finish().unwrap()
        };
        z.compressed = true;
        let raw_z = z.payload.clone();
        let bytes = build(PackGame::Wh3, 3, &[], &[entry("a", b"abc"), z], &[]);
        let path = temp_file(&bytes);
        let r = PackReader::open(path.to_str().unwrap(), PackGame::Wh3, 1 << 20).unwrap();
        assert_eq!(r.read_raw(0).unwrap(), b"abc");
        assert_eq!(r.read_raw(1).unwrap(), raw_z);
        assert_eq!(r.read_payload(1, 1 << 20).unwrap(), b"hello ".repeat(200));
        assert_eq!(r.read_payload(0, 2).unwrap_err().0, "Stored payload a exceeds configured 2 byte limit");
        assert!(r.read_payload(1, 100).unwrap_err().0.starts_with("Failed to decompress packed payload (z): "));
        assert!(r.read_raw(9).unwrap_err().0.contains("Invalid entry index 9"));
        // Truncating after open yields a short read, not a panic.
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(bytes.len() as u64 - 3).unwrap();
        assert!(r.read_raw(1).unwrap_err().0.contains("short read at offset"));
        drop(r);
        std::fs::remove_file(&path).unwrap();
        assert!(PackReader::open(path.to_str().unwrap(), PackGame::Wh3, 1).unwrap_err().0.starts_with("ENOENT"));
    }

    #[test]
    fn with_payload_gives_what_read_payload_gives() {
        let packed = |data: &[u8], declared: usize, tail: &[u8]| {
            let mut out = (declared as u32).to_le_bytes().to_vec();
            out.extend(zstd::bulk::compress(data, 3).unwrap());
            out.extend_from_slice(tail);
            out
        };
        let (long, short) = (b"hello ".repeat(5000), b"bye".repeat(40));
        let second_frame = zstd::bulk::compress(&short, 3).unwrap();
        let mut entries = vec![entry("a", b"abc")];
        for (name, payload) in [
            ("b", packed(&long, long.len(), &[])),
            // after a longer one: nothing of that is left in the result
            ("c", packed(&short, short.len(), &[])),
            ("d", packed(&long, long.len() - 1, &[])),
            ("e", packed(&long, long.len() + 1, &[])),
            ("f", packed(&long, u32::MAX as usize, &[])),
            ("g", packed(&long, long.len(), b"trailing")),
            ("h", packed(&long, long.len() + short.len(), &second_frame)),
            ("i", zstd::bulk::compress(&long, 3).unwrap()),
            ("j", b"not compressed at all".to_vec()),
            ("k", packed(&[], 0, &[])),
        ] {
            let mut e = entry(name, &payload);
            e.compressed = true;
            entries.push(e);
        }
        let path = temp_file(&build(PackGame::Wh3, 3, &[], &entries, &[]));
        let r = PackReader::open(path.to_str().unwrap(), PackGame::Wh3, 1 << 20).unwrap();
        for max in [1 << 20, long.len() as u64, 200, 2] {
            for i in 0..=entries.len() {
                assert_eq!(r.with_payload(i, max, <[u8]>::to_vec), r.read_payload(i, max), "entry {i}, limit {max}");
            }
        }
        let nested = r.with_payload(1, 1 << 20, |outer| {
            let inner = r.with_payload(2, 1 << 20, <[u8]>::to_vec).unwrap();
            (outer.to_vec(), inner)
        });
        assert_eq!(nested.unwrap(), (long, short));
        drop(r);
        std::fs::remove_file(&path).unwrap();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn mutated_packs_never_panic(
            hash in any::<bool>(),
            game in 0usize..4,
            cut in 0usize..200,
            flips in proptest::collection::vec((0usize..200, any::<u8>()), 0..6),
            max in prop_oneof![Just(64u64), Just(1u64 << 20)],
        ) {
            let game = [PackGame::Wh3, PackGame::Attila, PackGame::Shogun2, PackGame::Troy][game];
            let mut e = entry("data\\a.bin", &[1, 2, 3]);
            e.compressed = true;
            let mut bytes = build(game, if hash { 0x43 } else { 3 }, &[b"dep.pack"], &[e, entry("b", &[4])], &[5, 6]);
            for (at, v) in flips {
                if at < bytes.len() { bytes[at] = v; }
            }
            bytes.truncate(bytes.len().saturating_sub(cut % 40));
            let _ = parse(&bytes, game, max);
        }

        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..120)) {
            let mut b = bytes;
            if b.len() >= 4 { b[..4].copy_from_slice(b"PFH5"); }
            let _ = parse(&b, PackGame::Wh3, 1 << 20);
        }
    }

    /// `test/packCore/packReader.node.test.ts`.
    #[test]
    fn signature_high_bits_dependency_names_and_concurrent_reads() {
        let mut bytes = build(PackGame::Wh3, 3, &[&[0xff, 0xfe], "bé.pack".as_bytes()], &[entry("x", &[1])], &[]);
        bytes[0] |= 0x80;
        let parsed = parse(&bytes, PackGame::Wh3, 1 << 20).unwrap();
        assert_eq!(parsed.dependencies, ["\u{fffd}\u{fffd}", "bé.pack"]);
        bytes[12..16].copy_from_slice(&0x7fff_ffffi32.to_le_bytes());
        assert!(err(&bytes, PackGame::Wh3).contains("index section exceeds configured"));

        let names: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
        let entries: Vec<TestEntry> = names.iter().enumerate().map(|(i, name)| entry(name, &vec![i as u8; 300 + i])).collect();
        let path = temp_file(&build(PackGame::Wh3, 3, &[], &entries, &[]));
        let reader = PackReader::open(path.to_str().unwrap(), PackGame::Wh3, 1 << 20).unwrap();
        // The open handle does not stop the file from being deleted (a mod update).
        std::fs::remove_file(&path).unwrap();
        std::thread::scope(|scope| {
            for i in 0..20 {
                let reader = &reader;
                scope.spawn(move || assert_eq!(reader.read_payload(i, 1 << 20).unwrap(), vec![i as u8; 300 + i]));
            }
        });
    }
}
