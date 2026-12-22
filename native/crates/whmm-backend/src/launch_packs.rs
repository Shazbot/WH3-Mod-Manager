//! Launch option pack writer (C6a part 2): the `!!!!out.pack` the game loads first (units as generals, skipped intro
//! movies, script logging, auto-start scripts, LuaSocket loader, Mixer startpos). TypeScript keeps the launch order,
//! the lock check and retries (`src/launchOptionPack.ts`), reading the options, the Mixer worker and building the
//! units-as-generals entry bytes from the in-memory pack data; this module owns the container (header, index, data),
//! the entry order and the fixed entries. Bytes are pinned by `test/optionPackGoldens.node.test.ts`.
//!
//! C6b part 2 adds `launch_write_copy_pack`, the container of `writeCopyPack` (`src/packFileSerializer.ts`): the data
//! overwrite packs and the fake-update copy. Rust reads the source's header and index itself, copies untouched entries
//! from it and writes the replaced and added entries TypeScript sends, publishing through `whmm_core::fs_safe` (temp
//! beside the target, sync, rename) so a failure never leaves a partial target. Bytes are pinned by
//! `test/overwritePackGoldens.node.test.ts`.
//!
//! The index size is name + NUL + 4 bytes per entry, plus the one-byte compression flag only for games that have it
//! (`PackGame::supports_compression`); PFH3/PFH4 packs have no flag, so counting it made them unreadable.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::buildings::base64_decode;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;
use whmm_core::fs_safe::{self, SafeFs};
use whmm_core::pack::{read_pack_index_from, resolve_path, PackGame, PackIndex, ReadAt, DEFAULT_MAX_INDEX_BYTES, PFH_FILENAME_HASH_MASK};
use whmm_core::pack_write::compare_packed_file_names;

/// What the game never plays: a minimal valid CAMV/VP8 movie (`emptyMovie` in `src/helperPackData.ts`).
const EMPTY_MOVIE: &[u8] = include_bytes!("launch_packs/empty_movie.bin");

const UNITS_AS_GENERALS_ENTRY: &str = "db\\units_custom_battle_permissions_tables\\!!!!whmm_out";
const SCRIPT_LOGGING_ENTRY: &str = "script\\enable_console_logging";
const LUASOCKET_ENTRY: &str = "script\\_lib\\mod\\whmm_luasocket_late_loader.lua";
const MIXER_STARTPOS_ENTRY: &str = "campaigns\\wh3_main_combi\\startpos.esf";
const AUTO_CUSTOM_BATTLE_ENTRY: &str = "script\\frontend\\mod\\pj_auto_custom_battles.lua";
const AUTO_NEW_CAMPAIGN_ENTRY: &str = "script\\frontend\\mod\\pj_auto_new_campaign.lua";
const AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY: &str = "script\\campaign\\mod\\pj_auto_new_campaign_continue.lua";

/// `gameToIntroMovies` (`src/supportedGames.ts`); every other game has none.
fn intro_movies(game: PackGame) -> &'static [&'static str] {
    match game {
        PackGame::Wh3 => &[
            "movies\\epilepsy_warning\\epilepsy_warning_en.ca_vp8",
            "movies\\gam_int.ca_vp8",
            "movies\\startup_movie_01.ca_vp8",
            "movies\\startup_movie_02.ca_vp8",
            "movies\\startup_movie_03.ca_vp8",
            "movies\\startup_movie_04.ca_vp8",
        ],
        PackGame::ThreeKingdoms => &["movies\\startup_movie_01.ca_vp8", "movies\\startup_movie_02.ca_vp8"],
        _ => &[],
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptionPackFlags {
    pub skip_intro_movies: bool,
    pub script_logging: bool,
    pub auto_start_custom_battle: bool,
    pub auto_start_new_campaign: bool,
}

/// The auto-start Lua texts (they stay in `src/helperPackData.ts`); TypeScript sends all three when either auto-start
/// option is on and Rust picks by the option rules.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AutoStartScripts {
    pub custom_battle: String,
    pub new_campaign: String,
    pub new_campaign_continue: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteOptionPackArgs {
    pub path_units: Vec<u16>,
    /// A `packGames` id.
    pub game: String,
    pub flags: OptionPackFlags,
    pub auto_start_scripts: Option<AutoStartScripts>,
    /// The trimmed Mixer startpos file (the cache file `mixer_startpos_trim` answers), read when the pack is written.
    /// An empty file is still an entry; a file that is gone by then is skipped and reported in `notice`.
    #[serde(default)]
    #[specta(optional)]
    pub mixer_startpos_path: Option<String>,
    /// LuaSocket loader script text; empty means none.
    pub lua_socket_loader: Option<String>,
    /// The already serialised units-as-generals entry (guid and version blocks plus fields), base64.
    pub units_as_generals_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteOptionPackResult {
    pub written: bool,
    /// Set when the Mixer startpos file was missing at write time and its entry was left out (the caller shows it as a
    /// warning toast; the pack is still written without the entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub notice: Option<String>,
}

/// The toast text of a vanished startpos cache file (same wording as any other trim failure).
pub(crate) const MISSING_STARTPOS_NOTICE: &str = "Couldn't trim Mixer startpos; launching with Mixer's original";

fn invalid(message: impl Into<String>) -> CommandError {
    CommandError::invalid_args(message)
}

fn decode(label: &str, text: &str) -> Result<Vec<u8>, CommandError> {
    base64_decode(text).ok_or_else(|| invalid(format!("{label} is not valid base64")))
}

type OptionPackEntries = Vec<(&'static str, Vec<u8>)>;

/// The entries in the order `writeStartGamePack` always used, and the notice of a skipped startpos entry.
fn build_entries(
    game: PackGame,
    args: &WriteOptionPackArgs,
) -> Result<(OptionPackEntries, Option<String>), CommandError> {
    let mut notice = None;
    let mut entries: Vec<(&'static str, Vec<u8>)> = Vec::new();
    if let Some(script) = args.lua_socket_loader.as_deref().filter(|s| !s.is_empty()) {
        entries.push((LUASOCKET_ENTRY, script.as_bytes().to_vec()));
    }
    if let Some(bytes) = &args.units_as_generals_base64 {
        entries.push((UNITS_AS_GENERALS_ENTRY, decode("unitsAsGeneralsBase64", bytes)?));
    }
    if args.flags.skip_intro_movies {
        for name in intro_movies(game) {
            entries.push((name, EMPTY_MOVIE.to_vec()));
        }
    }
    if args.flags.script_logging {
        entries.push((SCRIPT_LOGGING_ENTRY, vec![0]));
    }
    // Both scripts drive the main menu; custom battle wins if an old config has both on.
    if args.flags.auto_start_custom_battle || args.flags.auto_start_new_campaign {
        let scripts = args
            .auto_start_scripts
            .as_ref()
            .ok_or_else(|| invalid("autoStartScripts is required when an auto-start option is on"))?;
        if args.flags.auto_start_custom_battle {
            entries.push((AUTO_CUSTOM_BATTLE_ENTRY, scripts.custom_battle.as_bytes().to_vec()));
        } else {
            entries.push((AUTO_NEW_CAMPAIGN_ENTRY, scripts.new_campaign.as_bytes().to_vec()));
            entries.push((AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY, scripts.new_campaign_continue.as_bytes().to_vec()));
        }
    }
    if let Some(path) = &args.mixer_startpos_path {
        match std::fs::read(path) {
            Ok(bytes) => entries.push((MIXER_STARTPOS_ENTRY, bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                log::warn!("launch: the Mixer startpos file {path} is gone; writing the option pack without it");
                notice = Some(MISSING_STARTPOS_NOTICE.to_string());
            }
            Err(error) => {
                return Err(CommandError::new(
                    error_code(&error).unwrap_or_else(|| "IO".to_owned()),
                    format!("Failed to read {path}: {error}"),
                ))
            }
        }
    }
    Ok((entries, notice))
}

/// The whole pack, or `None` when there are no entries.
fn build_pack(game: PackGame, entries: &[(&'static str, Vec<u8>)]) -> Result<Option<Vec<u8>>, CommandError> {
    if entries.is_empty() {
        return Ok(None);
    }
    let too_big = || invalid("The option pack is too large");
    let entry_overhead = 1 + 4 + usize::from(game.supports_compression());
    let index_size: usize = entries.iter().map(|(name, _)| name.len() + entry_overhead).sum();
    let mut out = Vec::with_capacity(28 + index_size + entries.iter().map(|(_, data)| data.len()).sum::<usize>());
    out.extend_from_slice(game.signature().as_bytes());
    out.extend_from_slice(&3i32.to_le_bytes()); // byte mask
    out.extend_from_slice(&0i32.to_le_bytes()); // reference file count
    out.extend_from_slice(&0i32.to_le_bytes()); // dependency index size
    out.extend_from_slice(&i32::try_from(entries.len()).map_err(|_| too_big())?.to_le_bytes());
    out.extend_from_slice(&i32::try_from(index_size).map_err(|_| too_big())?.to_le_bytes());
    out.extend_from_slice(&0x7fff_ffffi32.to_le_bytes()); // header buffer
    for (name, data) in entries {
        out.extend_from_slice(&i32::try_from(data.len()).map_err(|_| too_big())?.to_le_bytes());
        if game.supports_compression() {
            out.push(0);
        }
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    for (_, data) in entries {
        out.extend_from_slice(data);
    }
    Ok(Some(out))
}

pub(crate) fn write_pack(path: &std::path::Path, game: PackGame, args: &WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
    let (entries, notice) = build_entries(game, args)?;
    let Some(bytes) = build_pack(game, &entries)? else {
        return Ok(WriteOptionPackResult { written: false, notice });
    };
    // Same as the Node writer: create or truncate the target and write it in place (atomic output is C6b).
    let io_error = |error: std::io::Error| CommandError::new(error_code(&error).unwrap_or_else(|| "IO".to_owned()), error.to_string());
    let mut file = std::fs::File::create(path).map_err(io_error)?;
    file.write_all(&bytes).map_err(io_error)?;
    Ok(WriteOptionPackResult { written: true, notice })
}

/// Writes the launch option pack, or returns `{ written: false }` without touching the file when no option adds an
/// entry. A write failure is a `CommandError` whose code is the Node errno name (`EBUSY`, `EPERM`/`EACCES`, `ENOENT`...).
#[specta::specta]
pub async fn launch_write_option_pack(ctx: CommandContext, args: WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let game = PackGame::from_id(&args.game).ok_or_else(|| invalid(format!("Unknown game: {}", args.game)))?;
            let path = path_from_units(&args.path_units).ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))?;
            write_pack(&path, game, &args)
        })
        .await?
}

/// One entry TypeScript sends to `launch_write_copy_pack`: a replacement of a source entry with the same name, or an
/// appended one. `bytes_base64` is the whole stored entry (for a rebuilt table: preamble, row count, rows).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyPackEntry {
    pub name: String,
    pub bytes_base64: String,
    /// Filename hash; needed for an added entry when the source index carries hashes (0x40 byte mask bit).
    pub file_name_hash: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteCopyPackArgs {
    pub source_path_units: Vec<u16>,
    pub target_path_units: Vec<u16>,
    pub entries: Vec<CopyPackEntry>,
    /// Write the source's entries sorted by name (`comparePackedFileNames`, what `readPack` hands `writeCopyPack`)
    /// instead of in index order.
    pub sorted: bool,
    /// `true` syncs the temp file to disk before the rename. `false` (launch overwrite packs, rebuilt every launch)
    /// skips the sync; the write is still atomic.
    pub durable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteCopyPackResult {
    pub file_count: u32,
}

struct Replacement {
    name: String,
    bytes: Vec<u8>,
    hash: Option<u32>,
}

enum Segment {
    /// A byte range of the source file.
    Source { start: u64, len: u64 },
    /// The bytes of `replacements[i]`.
    Entry(usize),
}

/// Header, dependency bytes and index (all in memory), then the data pieces in order.
struct CopyPlan {
    head: Vec<u8>,
    segments: Vec<Segment>,
    file_count: u32,
}

const INVALID_PACK: &str = "INVALID_PACK";
/// Largest piece read from the source at once.
const COPY_CHUNK: u64 = 8 * 1024 * 1024;

/// A failure of `syscall` on `path` the way Node words it: the code first (`ENOENT: no such file or directory, open
/// '<path>'`, `EBUSY: <OS text>`), so callers matching the message text keep working.
pub(crate) fn io_error(error: io::Error, syscall: &str, path: &Path) -> CommandError {
    let code = error_code(&error).unwrap_or_else(|| "IO".to_owned());
    let message = match code.as_str() {
        "ENOENT" => format!("ENOENT: no such file or directory, {syscall} '{}'", path.display()),
        "IO" => error.to_string(),
        c if c.starts_with("OS_") => error.to_string(),
        c => format!("{c}: {error}"),
    };
    CommandError::new(code, message)
}

/// The layout `writeCopyPack` produces: header fields from the source (byte mask, reference count, dependency size and
/// bytes), the entry count, the index size, `0x7fffffff`, then one index entry per source entry (in index or sorted
/// order) followed by the added ones. Replaced and added entries get compression flag 0 (PFH5 only); untouched ones
/// keep theirs. Hashes: a replacement's own, else the source's; an added entry of a hashed pack must bring one.
/// Source trailing bytes are not copied, as before.
fn plan_copy(index: &PackIndex, label: &str, replacements: &[Replacement], sorted: bool) -> Result<CopyPlan, CommandError> {
    if index.entries.is_empty() {
        return Err(CommandError::new(INVALID_PACK, format!("Cannot copy {label}: it has no files")));
    }
    let mut by_name: HashMap<&str, usize> = HashMap::with_capacity(replacements.len());
    for (i, replacement) in replacements.iter().enumerate() {
        if by_name.insert(replacement.name.as_str(), i).is_some() {
            return Err(invalid(format!("Two entries to write are named {}", replacement.name)));
        }
    }
    let mut order: Vec<usize> = (0..index.entries.len()).collect();
    if sorted {
        order.sort_by(|a, b| compare_packed_file_names(&index.entries[*a].name, &index.entries[*b].name));
    }
    let source_names: HashSet<&str> = index.entries.iter().map(|e| e.name.as_str()).collect();
    let added: Vec<usize> = (0..replacements.len()).filter(|i| !source_names.contains(replacements[*i].name.as_str())).collect();

    let has_hash = index.header.byte_mask & PFH_FILENAME_HASH_MASK != 0;
    let has_compression = index.game.supports_compression();
    let too_big = || invalid("The pack is too large to write");
    let total = index.entries.len() + added.len();
    let mut entry_index: Vec<u8> = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();
    let mut add_index_entry = |name: &str, size: usize, hash: Option<u32>, compressed: bool| -> Result<(), CommandError> {
        entry_index.extend_from_slice(&i32::try_from(size).map_err(|_| too_big())?.to_le_bytes());
        if has_hash {
            let hash = hash.ok_or_else(|| invalid(format!("Packed file {name} has no filename hash and none can be generated")))?;
            entry_index.extend_from_slice(&hash.to_le_bytes());
        }
        if has_compression {
            entry_index.push(u8::from(compressed));
        }
        entry_index.extend_from_slice(name.as_bytes());
        entry_index.push(0);
        Ok(())
    };
    for &i in &order {
        let entry = &index.entries[i];
        match by_name.get(entry.name.as_str()) {
            Some(&r) => {
                let replacement = &replacements[r];
                add_index_entry(&entry.name, replacement.bytes.len(), replacement.hash.or(entry.file_name_hash), false)?;
                if !replacement.bytes.is_empty() {
                    segments.push(Segment::Entry(r));
                }
            }
            None => {
                add_index_entry(&entry.name, entry.file_size as usize, entry.file_name_hash, entry.is_compressed)?;
                let (start, len) = (entry.start_pos, u64::from(entry.file_size));
                match segments.last_mut() {
                    // neighbours in the source are copied as one range
                    Some(Segment::Source { start: last_start, len: last_len }) if *last_start + *last_len == start => *last_len += len,
                    _ if len == 0 => {}
                    _ => segments.push(Segment::Source { start, len }),
                }
            }
        }
    }
    for &r in &added {
        let replacement = &replacements[r];
        add_index_entry(&replacement.name, replacement.bytes.len(), replacement.hash, false)?;
        if !replacement.bytes.is_empty() {
            segments.push(Segment::Entry(r));
        }
    }

    let mut head = Vec::with_capacity(28 + index.dependency_bytes.len() + entry_index.len());
    head.extend_from_slice(&index.header.raw_header[0..4]);
    head.extend_from_slice(&index.header.byte_mask.to_le_bytes());
    head.extend_from_slice(&index.header.ref_file_count.to_le_bytes());
    head.extend_from_slice(&index.header.dependency_index_size.to_le_bytes());
    head.extend_from_slice(&i32::try_from(total).map_err(|_| too_big())?.to_le_bytes());
    head.extend_from_slice(&i32::try_from(entry_index.len()).map_err(|_| too_big())?.to_le_bytes());
    head.extend_from_slice(&0x7fff_ffffi32.to_le_bytes()); // header buffer
    head.extend_from_slice(&index.dependency_bytes);
    head.extend_from_slice(&entry_index);
    Ok(CopyPlan { head, segments, file_count: u32::try_from(total).map_err(|_| too_big())? })
}

fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match file.read_at(&mut buf[done..], offset + done as u64) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The source pack ended early (it changed while it was copied)")),
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The game whose index layout a header signature has (`PFH5` has the compression flag, `PFH4` and `PFH3` do not). An
/// unknown signature falls through to the reader's own "header does not match" error.
fn game_of_signature(signature: &[u8]) -> PackGame {
    match signature.iter().map(|b| (b & 0x7f) as char).collect::<String>().as_str() {
        "PFH4" => PackGame::Attila,
        "PFH3" => PackGame::Shogun2,
        _ => PackGame::Wh3,
    }
}

fn copy_pack(fs: &mut impl SafeFs, source: &Path, target: &Path, replacements: Vec<Replacement>, sorted: bool, durable: bool) -> Result<WriteCopyPackResult, CommandError> {
    let label = source.to_string_lossy().into_owned();
    let file = File::open(source).map_err(|e| io_error(e, "open", source))?;
    let meta = file.metadata().map_err(|e| io_error(e, "stat", source))?;
    let size = meta.len();
    if !meta.is_file() {
        return Err(CommandError::new(INVALID_PACK, format!("Invalid pack {label}: path is not a regular file")));
    }
    let mut signature = [0u8; 4];
    let _ = file.read_at(&mut signature, 0);
    let index = read_pack_index_from(&file, size, &label, resolve_path(&label), game_of_signature(&signature), DEFAULT_MAX_INDEX_BYTES)
        .map_err(|error| CommandError::new(INVALID_PACK, error.to_string()))?;
    let plan = plan_copy(&index, &label, &replacements, sorted)?;
    drop(index);
    fs_safe::write_file_streaming_opt_with(fs, target, durable, move |sink| {
        sink(&plan.head)?;
        let mut buffer: Vec<u8> = Vec::new();
        for segment in &plan.segments {
            match segment {
                Segment::Entry(i) => sink(&replacements[*i].bytes)?,
                Segment::Source { start, len } => {
                    let (mut position, mut left) = (*start, *len);
                    while left > 0 {
                        let n = left.min(COPY_CHUNK);
                        buffer.resize(n as usize, 0);
                        read_exact_at(&file, &mut buffer, position)?;
                        sink(&buffer)?;
                        position += n;
                        left -= n;
                    }
                }
            }
        }
        Ok(())
    })
    .map_err(|e| io_error(e, "open", target))?;
    Ok(WriteCopyPackResult { file_count: plan.file_count })
}

/// The blocking half of `launch_write_copy_pack` for the launch's overwrite packs: `source` with the entries of
/// `replacements` (`name`, whole stored entry, filename hash) replaced, published atomically without a sync.
pub(crate) fn write_overwrite_copy_pack(
    source: &Path,
    target: &Path,
    replacements: Vec<(String, Vec<u8>, Option<u32>)>,
    sorted: bool,
) -> Result<(), CommandError> {
    let replacements = replacements
        .into_iter()
        .map(|(name, bytes, hash)| Replacement { name, bytes, hash })
        .collect();
    copy_pack(&mut fs_safe::RealFs, source, target, replacements, sorted, false).map(|_| ())
}

/// The index of an open pack, the game taken from its signature.
pub(crate) fn read_index(file: &File, size: u64, path: &Path, signature: &[u8]) -> Result<PackIndex, String> {
    let label = path.to_string_lossy().into_owned();
    read_pack_index_from(file, size, &label, resolve_path(&label), game_of_signature(signature), DEFAULT_MAX_INDEX_BYTES)
        .map_err(|error| error.to_string())
}

/// `writeCopyPack` of the fake update: the source's entries sorted by name plus `replacements`, synced and published
/// atomically.
pub(crate) fn write_durable_copy_pack(
    source: &Path,
    target: &Path,
    replacements: Vec<(String, Vec<u8>, Option<u32>)>,
) -> Result<(), CommandError> {
    let replacements = replacements.into_iter().map(|(name, bytes, hash)| Replacement { name, bytes, hash }).collect();
    copy_pack(&mut fs_safe::RealFs, source, target, replacements, true, true).map(|_| ())
}

/// Writes the copy of a pack with some entries replaced and some appended (`writeCopyPack`). The target is published
/// atomically: on any failure the previous target is untouched and no temp file is left. A failure is a `CommandError`
/// whose code is the Node errno name (`EBUSY`, `EACCES`/`EPERM`, `ENOENT`...), `INVALID_PACK` for an unreadable source,
/// or `INVALID_ARGS` (an added entry without a hash in a hashed pack, duplicate names).
#[specta::specta]
pub async fn launch_write_copy_pack(ctx: CommandContext, args: WriteCopyPackArgs) -> Result<WriteCopyPackResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let source = path_from_units(&args.source_path_units).ok_or_else(|| CommandError::new("INVALID_PATH", "The source path is not valid on this platform"))?;
            let target = path_from_units(&args.target_path_units).ok_or_else(|| CommandError::new("INVALID_PATH", "The target path is not valid on this platform"))?;
            let replacements = args
                .entries
                .into_iter()
                .map(|entry| Ok(Replacement { bytes: decode(&format!("entry {}", entry.name), &entry.bytes_base64)?, name: entry.name, hash: entry.file_name_hash }))
                .collect::<Result<Vec<_>, CommandError>>()?;
            copy_pack(&mut fs_safe::RealFs, &source, &target, replacements, args.sorted, args.durable)
        })
        .await?
}

/// A cell as produced by the launch overwrite viewer.
#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(untagged)]
pub enum OverwriteCell {
    Text(String),
    Bool(bool),
}

impl OverwriteCell {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(left), Self::Text(right)) => left == right,
            (Self::Bool(left), Self::Bool(right)) => left == right,
            (Self::Text(text), Self::Bool(flag)) | (Self::Bool(flag), Self::Text(text)) => {
                whmm_flows::js_coerce::string_to_number(text) == f64::from(u8::from(*flag))
            }
        }
    }

    fn into_json(self) -> whmm_core::json::Json {
        match self {
            Self::Text(text) => whmm_core::json::Json::Str(text),
            Self::Bool(flag) => whmm_core::json::Json::Bool(flag),
        }
    }
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverwriteRowRule {
    pub operation: String,
    pub column_indices: Vec<i32>,
    pub column_values: Vec<OverwriteCell>,
    pub overwrite_index: Option<i32>,
    pub overwrite_data: Option<OverwriteCell>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EncodeOverwriteRowsArgs {
    pub field_types: Vec<String>,
    pub rows: Vec<Vec<OverwriteCell>>,
    pub rules: Vec<OverwriteRowRule>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EncodeOverwriteRowsResult {
    pub row_count: u32,
    pub bytes_base64: String,
}

pub(crate) fn encode_overwrite_rows(mut args: EncodeOverwriteRowsArgs) -> Result<EncodeOverwriteRowsResult, CommandError> {
    for rule in args.rules {
        if rule.operation != "EDIT" && rule.operation != "REMOVE" {
            continue;
        }
        args.rows.retain_mut(|row| {
            let matches = rule.column_indices.iter().enumerate().all(|(index, column)| {
                let cell = usize::try_from(*column).ok().and_then(|column| row.get(column));
                match (rule.column_values.get(index), cell) {
                    (Some(expected), Some(cell)) => expected.matches(cell),
                    (None, None) => true,
                    _ => false,
                }
            });
            if !matches {
                return true;
            }
            if rule.operation == "REMOVE" {
                return false;
            }
            // EDIT index zero has historically been a no-op.
            if let (Some(index), Some(value)) = (rule.overwrite_index, &rule.overwrite_data) {
                if index > 0 {
                    if let Some(cell) = row.get_mut(index as usize) {
                        *cell = value.clone();
                    }
                }
            }
            true
        });
    }

    let row_count = u32::try_from(args.rows.len()).map_err(|_| CommandError::invalid_args("Too many overwrite rows"))?;
    let mut bytes = Vec::new();
    for row in args.rows {
        if row.len() != args.field_types.len() {
            return Err(CommandError::invalid_args("Overwrite row does not match the table schema"));
        }
        for (field_type, cell) in args.field_types.iter().zip(row) {
            bytes.extend(whmm_flows::type_to_buffer::type_to_buffer(field_type, &cell.into_json()).map_err(CommandError::invalid_args)?);
        }
    }
    Ok(EncodeOverwriteRowsResult { row_count, bytes_base64: crate::packs::base64(&bytes) })
}

/// Applies launch table edits and encodes the replacement row bytes on the backend pool.
#[specta::specta]
pub async fn launch_encode_overwrite_rows(
    ctx: CommandContext,
    args: EncodeOverwriteRowsArgs,
) -> Result<EncodeOverwriteRowsResult, CommandError> {
    ctx.backend().spawn_cpu(move || encode_overwrite_rows(args)).await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverwritePreflightVersion {
    pub version: i32,
    pub schema_json: Option<String>,
    pub unsupported_type: Option<String>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverwritePreflightTarget {
    pub name: String,
    pub versions: Vec<OverwritePreflightVersion>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverwritePreflightArgs {
    pub path: String,
    pub name: String,
    pub game: String,
    pub targets: Vec<OverwritePreflightTarget>,
}

fn check_overwrite_target(
    reader: &whmm_core::pack::PackReader,
    index: usize,
    versions: &[OverwritePreflightVersion],
    location: &str,
) -> Result<Option<String>, CommandError> {
    use whmm_core::db::{parse_db_table_gui_partial, read_preamble, DbVersion};
    let partial = |reason: &str| format!(
        "Data overwrites cannot be applied to {location}: it was only partly read ({reason}), so rebuilding it would drop the rows that could not be read."
    );
    let unreadable = |reason: &str| format!(
        "Data overwrites cannot be applied to {location}: it could not be read ({reason}), so rebuilding it would drop all its rows."
    );
    let bytes = match reader.read_payload(index, whmm_core::pack::DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => return Ok(Some(partial(&error.0))),
    };
    let preamble = match read_preamble(&bytes) {
        Ok(preamble) => preamble,
        Err(error) => return Ok(Some(partial(&error.0))),
    };
    let selected = versions
        .iter()
        .find(|version| Some(version.version) == preamble.version)
        .or_else(|| versions.iter().find(|version| version.version == 0))
        .filter(|version| preamble.version.is_none_or(|file_version| version.version >= file_version));
    let Some(version) = selected else {
        let reason = match preamble.version {
            Some(version) => format!("no schema version matches its file version {version}"),
            None => "it has no version marker and no schema version 0 exists".to_owned(),
        };
        return Ok(Some(unreadable(&reason)));
    };
    if let Some(field_type) = &version.unsupported_type {
        return Ok(Some(unreadable(&format!(
            "its schema version {} has the unsupported field type {field_type}", version.version
        ))));
    }
    let schema = DbVersion::from_json(version.schema_json.as_deref().ok_or_else(|| {
        CommandError::invalid_args("Missing overwrite preflight schema")
    })?).map_err(|error| CommandError::invalid_args(error.0))?;
    let error = match parse_db_table_gui_partial(&bytes, &schema) {
        Ok(table) => table.error,
        Err(error) => Some(error),
    };
    Ok(error.map(|error| partial(&error.0)))
}

pub(crate) fn overwrite_preflight(args: OverwritePreflightArgs) -> Result<Option<String>, CommandError> {
    let game = PackGame::from_id(&args.game).ok_or_else(|| CommandError::invalid_args("Unknown pack game"))?;
    let reader = match whmm_core::pack::PackReader::open(&args.path, game, DEFAULT_MAX_INDEX_BYTES) {
        Ok(reader) => reader,
        Err(error) if error.0.starts_with("ENOENT:") => return Ok(None),
        Err(error) => return Err(CommandError::new(INVALID_PACK, error.0)),
    };
    let targets: HashMap<_, _> = args.targets.iter().map(|target| (&target.name, &target.versions)).collect();
    let mut entries: Vec<_> = reader.index().entries.iter().enumerate()
        .filter(|(_, entry)| targets.contains_key(&entry.name)).collect();
    entries.sort_by(|(_, a), (_, b)| compare_packed_file_names(&a.name, &b.name));
    for (index, entry) in entries {
        let location = format!("table '{}' in {} ({})", entry.name, args.name, args.path);
        if let Some(refusal) = check_overwrite_target(&reader, index, targets[&entry.name], &location)? {
            return Ok(Some(refusal));
        }
    }
    Ok(None)
}

/// Checks only exact overwrite targets and keeps parsed cells inside Rust.
#[specta::specta]
pub async fn launch_overwrite_preflight(
    ctx: CommandContext,
    args: OverwritePreflightArgs,
) -> Result<Option<String>, CommandError> {
    ctx.backend().spawn_cpu(move || overwrite_preflight(args)).await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OverwriteOutputArgs {
    EnsureDirectory { path_units: Vec<u16> },
    RemoveStaleFile { path_units: Vec<u16> },
    RollbackFiles { paths_units: Vec<Vec<u16>> },
}

/// Overwrite output directory setup and file-only cleanup.
#[specta::specta]
pub async fn launch_overwrite_output(
    ctx: CommandContext,
    args: OverwriteOutputArgs,
) -> Result<(), CommandError> {
    ctx.backend().spawn_cpu(move || {
        let path = |units: &[u16]| path_from_units(units)
            .ok_or_else(|| CommandError::invalid_args("Invalid overwrite output path"));
        match args {
            OverwriteOutputArgs::EnsureDirectory { path_units } => {
                let root = path(&path_units)?;
                if !root.exists() {
                    std::fs::create_dir_all(&root).map_err(|error| io_error(error, "mkdir", &root))?;
                }
            }
            OverwriteOutputArgs::RemoveStaleFile { path_units } => {
                let file = path(&path_units)?;
                match std::fs::metadata(&file) {
                    Ok(metadata) if metadata.is_file() => {
                        std::fs::remove_file(&file).map_err(|error| io_error(error, "unlink", &file))?;
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error(error, "stat", &file)),
                }
            }
            OverwriteOutputArgs::RollbackFiles { paths_units } => {
                for units in paths_units {
                    if let Ok(file) = path(&units) {
                        let _ = std::fs::remove_file(file);
                    }
                }
            }
        }
        Ok(())
    }).await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![launch_write_option_pack, launch_write_copy_pack, launch_encode_overwrite_rows, launch_overwrite_preflight, launch_overwrite_output]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn overwrite_rows_keep_js_matching_and_rule_order() {
        let args = serde_json::from_str(r#"{
            "fieldTypes":["Boolean","I64"],
            "rows":[[true,"1"], [true,"2"], [false,"3"]],
            "rules":[
              {"operation":"EDIT","columnIndices":[0,1],"columnValues":["0x1","1"],
               "overwriteIndex":1,"overwriteData":"9007199254740993"},
              {"operation":"EDIT","columnIndices":[],"columnValues":[],"overwriteIndex":0,"overwriteData":false},
              {"operation":"REMOVE","columnIndices":[1],"columnValues":["2"]},
              {"operation":"APPEND","columnIndices":[],"columnValues":[]}
            ]
        }"#).unwrap();
        let encoded = encode_overwrite_rows(args).unwrap();
        let mut bytes = vec![1];
        bytes.extend_from_slice(&9007199254740993_i64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&3_i64.to_le_bytes());
        assert_eq!(encoded.row_count, 2);
        assert_eq!(encoded.bytes_base64, crate::packs::base64(&bytes));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-launch-packs-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(game: &str) -> WriteOptionPackArgs {
        WriteOptionPackArgs {
            path_units: Vec::new(),
            game: game.to_owned(),
            flags: OptionPackFlags::default(),
            auto_start_scripts: None,
            mixer_startpos_path: None,
            lua_socket_loader: None,
            units_as_generals_base64: None,
        }
    }

    fn scripts() -> AutoStartScripts {
        AutoStartScripts { custom_battle: "CB".into(), new_campaign: "NC".into(), new_campaign_continue: "NCC".into() }
    }

    fn names(args: &WriteOptionPackArgs, game: &str) -> Vec<&'static str> {
        build_entries(PackGame::from_id(game).unwrap(), args).unwrap().0.into_iter().map(|(name, _)| name).collect()
    }

    fn write(path: &Path, game: &str, mut args: WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
        args.game = game.to_owned();
        write_pack(path, PackGame::from_id(game).unwrap(), &args)
    }

    #[test]
    fn nothing_to_write_leaves_the_old_file_alone_and_creates_none() {
        let dir = temp_dir("nothing");
        let existing = dir.join("!!!!out.pack");
        fs::write(&existing, b"PFH5 old pack").unwrap();
        // every way of having nothing: no options, an empty LuaSocket text, a script option on a game without intro movies
        let mut empty_lua = args("wh3");
        empty_lua.lua_socket_loader = Some(String::new());
        let mut no_movies = args("attila");
        no_movies.flags.skip_intro_movies = true;
        for case in [args("wh3"), empty_lua, no_movies] {
            let game = case.game.clone();
            assert_eq!(write(&existing, &game, case.clone()).unwrap(), WriteOptionPackResult { written: false, notice: None });
            assert_eq!(fs::read(&existing).unwrap(), b"PFH5 old pack");
            let absent = dir.join("absent.pack");
            assert_eq!(write(&absent, &game, case).unwrap(), WriteOptionPackResult { written: false, notice: None });
            assert!(!absent.exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entry_order_follows_the_option_pack_rules() {
        let mut all = args("wh3");
        all.flags = OptionPackFlags { skip_intro_movies: true, script_logging: true, auto_start_custom_battle: false, auto_start_new_campaign: true };
        all.auto_start_scripts = Some(scripts());
        all.lua_socket_loader = Some("lua".into());
        all.units_as_generals_base64 = Some("AAEC".into());
        let startpos_dir = temp_dir("order");
        let startpos_file = startpos_dir.join("startpos.esf");
        fs::write(&startpos_file, []).unwrap();
        all.mixer_startpos_path = Some(startpos_file.to_string_lossy().into_owned());
        let order = names(&all, "wh3");
        assert_eq!(order.first(), Some(&LUASOCKET_ENTRY));
        assert_eq!(order[1], UNITS_AS_GENERALS_ENTRY);
        assert_eq!(&order[2..8], intro_movies(PackGame::Wh3));
        assert_eq!(
            &order[8..],
            [SCRIPT_LOGGING_ENTRY, AUTO_NEW_CAMPAIGN_ENTRY, AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY, MIXER_STARTPOS_ENTRY]
        );
        // custom battle wins over new campaign and adds only its own script
        all.flags.auto_start_custom_battle = true;
        let order = names(&all, "wh3");
        assert!(order.contains(&AUTO_CUSTOM_BATTLE_ENTRY));
        assert!(!order.contains(&AUTO_NEW_CAMPAIGN_ENTRY) && !order.contains(&AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY));
        // an empty startpos is still an entry (a Node Buffer is always truthy); the units entry content is kept as given
        let entries = build_entries(PackGame::Wh3, &all).unwrap().0;
        assert_eq!(entries.iter().find(|(n, _)| *n == MIXER_STARTPOS_ENTRY).unwrap().1, Vec::<u8>::new());
        assert_eq!(entries.iter().find(|(n, _)| *n == UNITS_AS_GENERALS_ENTRY).unwrap().1, vec![0, 1, 2]);
        fs::remove_dir_all(startpos_dir).unwrap();
    }

    #[test]
    fn an_auto_start_option_without_scripts_is_invalid() {
        let mut bad = args("wh3");
        bad.flags.auto_start_new_campaign = true;
        assert_eq!(build_entries(PackGame::Wh3, &bad).unwrap_err().code, crate::error::INVALID_ARGS);
        let mut bad = args("wh3");
        bad.units_as_generals_base64 = Some("***".into());
        assert_eq!(build_entries(PackGame::Wh3, &bad).unwrap_err().code, crate::error::INVALID_ARGS);
    }

    #[test]
    fn header_and_compression_flag_per_game() {
        // (game, signature, compression flag in the index)
        let table = [
            ("wh3", "PFH5", true),
            ("wh2", "PFH5", true),
            ("threeKingdoms", "PFH5", true),
            ("attila", "PFH4", false),
            ("troy", "PFH5", true),
            ("pharaoh", "PFH5", true),
            ("dynasties", "PFH5", true),
            ("rome2", "PFH4", false),
            ("shogun2", "PFH3", false),
            ("thrones", "PFH4", false),
        ];
        for (game, signature, compression) in table {
            let mut one = args(game);
            one.flags.script_logging = true;
            let entries = build_entries(PackGame::from_id(game).unwrap(), &one).unwrap().0;
            let bytes = build_pack(PackGame::from_id(game).unwrap(), &entries).unwrap().unwrap();
            assert_eq!(&bytes[0..4], signature.as_bytes(), "{game}");
            assert_eq!(&bytes[4..8], 3i32.to_le_bytes());
            assert_eq!(&bytes[8..16], [0u8; 8]);
            assert_eq!(&bytes[16..20], 1i32.to_le_bytes());
            // index size is name + NUL + 4, plus the flag byte only for formats that have it
            let name = SCRIPT_LOGGING_ENTRY.len();
            assert_eq!(&bytes[20..24], ((name + 5 + usize::from(compression)) as i32).to_le_bytes(), "{game}");
            assert_eq!(&bytes[24..28], 0x7fff_ffffi32.to_le_bytes());
            let entry_len = 4 + usize::from(compression) + name + 1;
            assert_eq!(bytes.len(), 28 + entry_len + 1, "{game}");
            assert_eq!(&bytes[28..32], 1i32.to_le_bytes());
            if compression {
                assert_eq!(bytes[32], 0, "{game}");
            }
            assert_eq!(*bytes.last().unwrap(), 0);
        }
    }

    #[test]
    fn intro_movie_games() {
        for game in ["wh3", "threeKingdoms"] {
            let mut one = args(game);
            one.flags.skip_intro_movies = true;
            let entries = build_entries(PackGame::from_id(game).unwrap(), &one).unwrap().0;
            assert!(!entries.is_empty() && entries.iter().all(|(_, data)| data == EMPTY_MOVIE), "{game}");
        }
        assert_eq!(EMPTY_MOVIE.len(), 595);
        assert_eq!(&EMPTY_MOVIE[..4], b"CAMV");
    }

    #[test]
    fn entry_names_are_ascii_so_the_index_size_is_byte_exact() {
        // Every name is a constant today; a non-ASCII one would still be sized by its UTF-8 length (`name.len()`).
        let mut all = args("wh3");
        all.flags = OptionPackFlags { skip_intro_movies: true, script_logging: true, auto_start_custom_battle: false, auto_start_new_campaign: true };
        all.auto_start_scripts = Some(scripts());
        all.lua_socket_loader = Some("x".into());
        all.units_as_generals_base64 = Some(String::new());
        let startpos_dir = temp_dir("ascii");
        let startpos_file = startpos_dir.join("startpos.esf");
        fs::write(&startpos_file, []).unwrap();
        all.mixer_startpos_path = Some(startpos_file.to_string_lossy().into_owned());
        for (name, _) in build_entries(PackGame::Wh3, &all).unwrap().0 {
            assert!(name.is_ascii(), "{name}");
        }
        fs::remove_dir_all(startpos_dir).unwrap();
    }

    #[test]
    fn a_startpos_file_is_an_entry_and_a_missing_one_is_skipped_with_a_notice() {
        let dir = temp_dir("startpos");
        let startpos: Vec<u8> = (0..300_000u32).map(|i| ((i * 31 + 7) & 255) as u8).collect();
        for bytes in [startpos.as_slice(), &[]] {
            let file = dir.join("startpos.esf");
            fs::write(&file, bytes).unwrap();
            let by_path = dir.join("by-path.pack");
            let mut with_path = args("wh3");
            with_path.flags.script_logging = true;
            with_path.mixer_startpos_path = Some(file.to_string_lossy().into_owned());
            assert_eq!(write(&by_path, "wh3", with_path.clone()).unwrap(), WriteOptionPackResult { written: true, notice: None });
            let mut expected = Vec::new();
            let mut plain = args("wh3");
            plain.flags.script_logging = true;
            let (plain_entries, _) = build_entries(PackGame::Wh3, &plain).unwrap();
            for (name, data) in plain_entries {
                expected.push((name, data));
            }
            expected.push((MIXER_STARTPOS_ENTRY, bytes.to_vec()));
            assert_eq!(fs::read(&by_path).unwrap(), build_pack(PackGame::Wh3, &expected).unwrap().unwrap());
            assert!(names(&with_path, "wh3").contains(&MIXER_STARTPOS_ENTRY));
        }
        // the file is gone at write time: the entry is left out, the rest is written, and the notice says so
        let gone = dir.join("gone.esf");
        let mut lone = args("wh3");
        lone.mixer_startpos_path = Some(gone.to_string_lossy().into_owned());
        let target = dir.join("lone.pack");
        assert_eq!(
            write(&target, "wh3", lone.clone()).unwrap(),
            WriteOptionPackResult { written: false, notice: Some(MISSING_STARTPOS_NOTICE.to_string()) }
        );
        assert!(!target.exists());
        lone.flags.script_logging = true;
        let result = write(&target, "wh3", lone).unwrap();
        assert_eq!(result, WriteOptionPackResult { written: true, notice: Some(MISSING_STARTPOS_NOTICE.to_string()) });
        assert!(!names(&args_with_logging_only(), "wh3").contains(&MIXER_STARTPOS_ENTRY));
        assert_eq!(fs::read(&target).unwrap().len(), 28 + 4 + 1 + SCRIPT_LOGGING_ENTRY.len() + 1 + 1);
        fs::remove_dir_all(dir).unwrap();
    }

    fn args_with_logging_only() -> WriteOptionPackArgs {
        let mut one = args("wh3");
        one.flags.script_logging = true;
        one
    }

    #[test]
    fn a_failed_open_carries_the_node_code() {
        let dir = temp_dir("err");
        let mut one = args("wh3");
        one.flags.script_logging = true;
        // missing folder
        let error = write(&dir.join("gone").join("!!!!out.pack"), "wh3", one.clone()).unwrap_err();
        assert_eq!(error.code, "ENOENT");
        // the target is a folder
        let folder = dir.join("!!!!out.pack");
        fs::create_dir(&folder).unwrap();
        let error = write(&folder, "wh3", one).unwrap_err();
        assert!(!error.code.is_empty() && error.code != "IO", "{error:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_the_whole_pack_to_the_target_and_truncates_a_longer_old_one() {
        let dir = temp_dir("write");
        let target = dir.join("!!!!out.pack");
        fs::write(&target, vec![7u8; 5000]).unwrap();
        let mut one = args("wh3");
        one.flags.script_logging = true;
        assert_eq!(write(&target, "wh3", one).unwrap(), WriteOptionPackResult { written: true, notice: None });
        let bytes = fs::read(&target).unwrap();
        assert_eq!(bytes.len(), 28 + 4 + 1 + SCRIPT_LOGGING_ENTRY.len() + 1 + 1);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    // ---- launch_write_copy_pack ----

    use std::cell::Cell;
    use std::path::PathBuf as Pb;
    use whmm_core::fs_safe::RealFs;
    use whmm_core::pack::{PackReader, PFH_HEADER_SIZE};
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

    struct Src {
        name: &'static str,
        bytes: Vec<u8>,
        compressed: bool,
        hash: Option<u32>,
    }

    fn src(name: &'static str, bytes: &[u8], compressed: bool, hash: Option<u32>) -> Src {
        Src { name, bytes: bytes.to_vec(), compressed, hash }
    }

    fn make_source(path: &Path, game: &str, byte_mask: i32, deps: &[&str], entries: &[Src]) {
        let game = PackGame::from_id(game).unwrap();
        let list: Vec<PackWriteEntry> = entries
            .iter()
            .map(|e| {
                let mut entry = PackWriteEntry::buffer(e.name, e.bytes.clone(), e.compressed);
                entry.file_name_hash = e.hash;
                entry
            })
            .collect();
        let metadata = PackWriteMetadata {
            game,
            byte_mask,
            ref_file_count: 7,
            header_buffer: [1, 2, 3, 4],
            dependencies: deps.iter().map(|d| (*d).to_owned()).collect(),
            dependency_bytes: None,
            trailing_bytes: Some(b"TRAILING".to_vec()),
            pack_type: None,
        };
        write_raw_pack(path.to_str().unwrap(), &list, &metadata).unwrap();
        // the raw writer sets the reference count to the dependency count; make it a value the copy must carry over
        let mut bytes = fs::read(path).unwrap();
        bytes[8..12].copy_from_slice(&7i32.to_le_bytes());
        fs::write(path, bytes).unwrap();
    }

    fn repl(name: &str, bytes: &[u8], hash: Option<u32>) -> Replacement {
        Replacement { name: name.to_owned(), bytes: bytes.to_vec(), hash }
    }

    fn run(source: &Path, target: &Path, replacements: Vec<Replacement>, sorted: bool) -> Result<WriteCopyPackResult, CommandError> {
        copy_pack(&mut RealFs, source, target, replacements, sorted, true)
    }

    type BackEntry = (String, Vec<u8>, bool, Option<u32>);

    /// (name, stored bytes, compressed, hash) in index order.
    fn read_back(path: &Path, game: &str) -> (PackReader, Vec<BackEntry>) {
        let reader = PackReader::open(path.to_str().unwrap(), PackGame::from_id(game).unwrap(), DEFAULT_MAX_INDEX_BYTES).unwrap();
        let entries = reader
            .index()
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.name.clone(), reader.read_raw(i).unwrap(), e.is_compressed, e.file_name_hash))
            .collect();
        (reader, entries)
    }

    fn dir_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn standard() -> Vec<Src> {
        vec![
            src("db\\a_tables\\t", b"table-bytes", false, Some(0xa0b0c0d0)),
            src("text\\blob.bin", &[0, 255, 1, 254], true, Some(0xa1b1c1d1)),
            src("script\\after.lua", b"print('after')", true, Some(0xa2b2c2d2)),
            src("aaa\\first.txt", b"first", false, Some(0xa3b3c3d3)),
        ]
    }

    #[test]
    fn every_format_variant_matches_the_node_layout() {
        // (game, signature, byte mask, compression flag)
        let variants = [("wh3", "PFH5", 3, true), ("wh3", "PFH5", 0x43, true), ("attila", "PFH4", 3, false), ("attila", "PFH4", 0x43, false), ("shogun2", "PFH3", 3, false), ("shogun2", "PFH3", 0x43, false)];
        for (game, signature, mask, compression) in variants {
            for sorted in [false, true] {
                let dir = temp_dir("variant");
                let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
                let hashed = mask & 0x40 != 0;
                let mut entries = standard();
                for e in &mut entries {
                    e.compressed &= compression;
                    if !hashed {
                        e.hash = None;
                    }
                }
                make_source(&source, game, mask, &["data.pack", "local_en.pack"], &entries);
                let replacements = vec![
                    repl("script\\after.lua", b"replaced!", hashed.then_some(0x55667788)),
                    repl("script\\added.lua", b"added", hashed.then_some(0x11223344)),
                    repl("db\\a_tables\\t", b"", None),
                ];
                let result = run(&source, &target, replacements, sorted).unwrap();
                assert_eq!(result.file_count, 5);
                let (reader, back) = read_back(&target, game);
                let header = &reader.index().header;
                assert_eq!(&header.raw_header[0..4], signature.as_bytes());
                assert_eq!(header.byte_mask, mask);
                assert_eq!(header.ref_file_count, 7, "reference count is copied from the source");
                assert_eq!(header.header_buffer, 0x7fff_ffffi32.to_le_bytes());
                assert_eq!(reader.index().dependencies, ["data.pack", "local_en.pack"]);
                assert_eq!(header.dependency_index_size, reader.index().dependency_bytes.len() as i32);
                // the index is exactly consumed: size is name + NUL + 4 (+4 hash) (+1 flag) per entry
                let expected_index: usize = back.iter().map(|(n, ..)| n.len() + 1 + 4 + if hashed { 4 } else { 0 } + usize::from(compression)).sum();
                assert_eq!(header.file_index_size as usize, expected_index);
                // no trailing bytes of the source, no gap
                assert!(reader.index().trailing_bytes.is_empty());
                let total: usize = back.iter().map(|(_, b, ..)| b.len()).sum();
                assert_eq!(reader.index().file_size as usize, PFH_HEADER_SIZE + reader.index().dependency_bytes.len() + expected_index + total);
                let mut expected: Vec<&str> = entries.iter().map(|e| e.name).collect();
                if sorted {
                    expected.sort_by(|a, b| compare_packed_file_names(a, b));
                }
                expected.push("script\\added.lua");
                assert_eq!(back.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), expected, "{game} {mask} {sorted}");
                for (name, bytes, compressed, hash) in &back {
                    let original = entries.iter().find(|e| e.name == name);
                    match name.as_str() {
                        "script\\after.lua" => {
                            assert_eq!((bytes.as_slice(), *compressed, *hash), (&b"replaced!"[..], false, hashed.then_some(0x55667788)));
                        }
                        "script\\added.lua" => assert_eq!((bytes.as_slice(), *compressed, *hash), (&b"added"[..], false, hashed.then_some(0x11223344))),
                        "db\\a_tables\\t" => assert_eq!((bytes.len(), *compressed, *hash), (0, false, original.unwrap().hash)),
                        _ => {
                            let o = original.unwrap();
                            assert_eq!((bytes, *compressed, *hash), (&o.bytes, o.compressed, o.hash), "{name}");
                        }
                    }
                }
                assert_eq!(dir_names(&dir), ["s.pack", "t.pack"]);
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn added_entries_follow_the_source_entries_in_the_order_given() {
        let dir = temp_dir("added-order");
        let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
        make_source(&source, "wh3", 3, &[], &standard());
        let adds = vec![repl("zzz", b"1", None), repl("script\\after.lua", b"R", None), repl("bbb", b"22", None), repl("mmm", b"333", None)];
        assert_eq!(run(&source, &target, adds, true).unwrap().file_count, 7);
        let (_, back) = read_back(&target, "wh3");
        let names: Vec<&str> = back.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(names, ["aaa\\first.txt", "db\\a_tables\\t", "script\\after.lua", "text\\blob.bin", "zzz", "bbb", "mmm"]);
        assert_eq!(back[4..].iter().map(|e| e.1.clone()).collect::<Vec<_>>(), [b"1".to_vec(), b"22".to_vec(), b"333".to_vec()]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_replacement_keeps_the_source_hash_unless_it_brings_one() {
        let dir = temp_dir("hash");
        let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
        make_source(&source, "wh3", 0x43, &[], &standard());
        run(&source, &target, vec![repl("script\\after.lua", b"x", None), repl("aaa\\first.txt", b"y", Some(9))], false).unwrap();
        let (_, back) = read_back(&target, "wh3");
        assert_eq!(back[2].3, Some(0xa2b2c2d2));
        assert_eq!(back[3].3, Some(9));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refusals_leave_an_existing_target_and_no_temp() {
        let dir = temp_dir("refuse");
        let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
        make_source(&source, "wh3", 0x43, &[], &standard());
        fs::write(&target, b"OLD").unwrap();
        // an added entry without a hash in a hashed pack
        let error = run(&source, &target, vec![repl("added", b"x", None)], false).unwrap_err();
        assert_eq!((error.code.as_str(), error.message.as_str()), (crate::error::INVALID_ARGS, "Packed file added has no filename hash and none can be generated"));
        // two entries with one name
        let error = run(&source, &target, vec![repl("a", b"x", Some(1)), repl("a", b"y", Some(2))], false).unwrap_err();
        assert_eq!(error.code, crate::error::INVALID_ARGS);
        // a pack with no files
        let empty = dir.join("empty.pack");
        let mut header = b"PFH5".to_vec();
        header.extend_from_slice(&3i32.to_le_bytes());
        header.extend_from_slice(&[0u8; 20]);
        fs::write(&empty, &header).unwrap();
        let error = run(&empty, &target, vec![], false).unwrap_err();
        assert_eq!((error.code.as_str(), error.message.starts_with("Cannot copy ")), (INVALID_PACK, true));
        // not a pack, and no source
        let junk = dir.join("junk.pack");
        fs::write(&junk, vec![9u8; 100]).unwrap();
        assert_eq!(run(&junk, &target, vec![], false).unwrap_err().code, INVALID_PACK);
        assert_eq!(run(&dir.join("gone.pack"), &target, vec![], false).unwrap_err().code, "ENOENT");
        assert_eq!(fs::read(&target).unwrap(), b"OLD");
        assert_eq!(dir_names(&dir), ["empty.pack", "junk.pack", "s.pack", "t.pack"]);
        // an unhashed pack ignores hashes and needs none
        let plain = dir.join("plain.pack");
        make_source(&plain, "wh3", 3, &[], &standard());
        run(&plain, &dir.join("p2.pack"), vec![repl("added", b"x", None)], false).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Step {
        CreateTemp,
        Write,
        Sync,
        Rename,
    }

    struct Faulty {
        fail: Option<Step>,
        writes: Cell<u32>,
    }

    impl SafeFs for Faulty {
        fn create_temp(&mut self, target: &Path) -> io::Result<(Pb, File)> {
            if self.fail == Some(Step::CreateTemp) {
                return Err(io::Error::other("simulated CreateTemp"));
            }
            RealFs.create_temp(target)
        }
        fn write_all(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
            self.writes.set(self.writes.get() + 1);
            // fail on the second chunk, so the temp already holds the header
            if self.fail == Some(Step::Write) && self.writes.get() == 2 {
                file.write_all(&bytes[..bytes.len() / 2])?;
                return Err(io::Error::other("simulated Write"));
            }
            RealFs.write_all(file, bytes)
        }
        fn sync(&mut self, file: &File) -> io::Result<()> {
            if self.fail == Some(Step::Sync) {
                return Err(io::Error::other("simulated Sync"));
            }
            RealFs.sync(file)
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            if self.fail == Some(Step::Rename) {
                return Err(io::Error::other("simulated Rename"));
            }
            RealFs.rename(from, to)
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn create_new(&mut self, destination: &Path) -> io::Result<File> {
            RealFs.create_new(destination)
        }
        fn open_read(&mut self, source: &Path) -> io::Result<File> {
            RealFs.open_read(source)
        }
        fn copy(&mut self, from: &mut File, to: &mut File) -> io::Result<()> {
            RealFs.copy(from, to)
        }
    }

    #[test]
    fn a_failure_at_every_write_step_keeps_the_old_target_and_leaves_no_temp() {
        for step in [Step::CreateTemp, Step::Write, Step::Sync, Step::Rename] {
            let dir = temp_dir("inject");
            let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
            make_source(&source, "wh3", 3, &["data.pack"], &standard());
            let source_bytes = fs::read(&source).unwrap();
            fs::write(&target, b"OLD TARGET").unwrap();
            let mut faulty = Faulty { fail: Some(step), writes: Cell::new(0) };
            let error = copy_pack(&mut faulty, &source, &target, vec![repl("script\\after.lua", b"new", None)], false, true).unwrap_err();
            assert!(error.message.contains("simulated"), "{step:?}: {error:?}");
            assert_eq!(fs::read(&target).unwrap(), b"OLD TARGET", "{step:?}");
            assert_eq!(fs::read(&source).unwrap(), source_bytes, "{step:?}");
            assert_eq!(dir_names(&dir), ["s.pack", "t.pack"], "{step:?}");
            // and with no previous target no partial one appears
            fs::remove_file(&target).unwrap();
            let mut faulty = Faulty { fail: Some(step), writes: Cell::new(0) };
            copy_pack(&mut faulty, &source, &target, vec![repl("script\\after.lua", b"new", None)], false, true).unwrap_err();
            assert_eq!(dir_names(&dir), ["s.pack"], "{step:?}");
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn the_unsynced_write_still_publishes_atomically_and_cleans_its_temp() {
        let dir = temp_dir("nosync");
        let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
        make_source(&source, "wh3", 3, &[], &standard());
        let adds = || vec![repl("script\\after.lua", b"new", None)];
        // success: no sync call, the target is complete, no temp left
        let mut fs = Faulty { fail: Some(Step::Sync), writes: Cell::new(0) };
        copy_pack(&mut fs, &source, &target, adds(), false, false).unwrap();
        let (_, back) = read_back(&target, "wh3");
        assert_eq!(back[2].1, b"new");
        assert_eq!(dir_names(&dir), ["s.pack", "t.pack"]);
        // the same bytes as the durable write
        let durable = dir.join("d.pack");
        copy_pack(&mut RealFs, &source, &durable, adds(), false, true).unwrap();
        assert_eq!(fs::read(&durable).unwrap(), fs::read(&target).unwrap());
        fs::remove_file(&durable).unwrap();
        // failures still keep the old target and remove the temp
        for step in [Step::CreateTemp, Step::Write, Step::Rename] {
            fs::write(&target, b"OLD TARGET").unwrap();
            let mut faulty = Faulty { fail: Some(step), writes: Cell::new(0) };
            let error = copy_pack(&mut faulty, &source, &target, adds(), false, false).unwrap_err();
            assert!(error.message.contains("simulated"), "{step:?}");
            assert_eq!(fs::read(&target).unwrap(), b"OLD TARGET", "{step:?}");
            assert_eq!(dir_names(&dir), ["s.pack", "t.pack"], "{step:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_target_folder_and_a_folder_target_carry_node_codes() {
        let dir = temp_dir("targets");
        let source = dir.join("s.pack");
        make_source(&source, "wh3", 3, &[], &standard());
        assert_eq!(run(&source, &dir.join("gone").join("t.pack"), vec![], false).unwrap_err().code, "ENOENT");
        let folder = dir.join("t.pack");
        fs::create_dir(&folder).unwrap();
        let error = run(&source, &folder, vec![], false).unwrap_err();
        assert!(!error.code.is_empty() && error.code != "IO", "{error:?}");
        assert_eq!(dir_names(&dir), ["s.pack", "t.pack"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_source_copied_onto_itself_is_replaced_whole() {
        let dir = temp_dir("self");
        let source = dir.join("s.pack");
        make_source(&source, "wh3", 3, &[], &standard());
        run(&source, &source, vec![repl("script\\after.lua", b"new", None)], false).unwrap();
        let (_, back) = read_back(&source, "wh3");
        assert_eq!(back[2].1, b"new");
        assert_eq!(dir_names(&dir), ["s.pack"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entries_larger_than_one_copy_chunk_and_adjacent_runs_copy_exactly() {
        let dir = temp_dir("chunk");
        let (source, target) = (dir.join("s.pack"), dir.join("t.pack"));
        let big: Vec<u8> = (0..(COPY_CHUNK as usize * 2 + 12345)).map(|i| (i % 251) as u8).collect();
        let entries = vec![src("a", b"aa", false, None), src("b", &big, true, None), src("c", b"", false, None), src("d", b"dd", false, None)];
        make_source(&source, "wh3", 3, &[], &entries);
        run(&source, &target, vec![repl("a", b"AAA", None)], false).unwrap();
        let (_, back) = read_back(&target, "wh3");
        assert_eq!(back.iter().map(|e| e.1.len()).collect::<Vec<_>>(), [3, big.len(), 0, 2]);
        assert_eq!(back[1].1, big);
        assert!(back[1].2 && !back[0].2);
        fs::remove_dir_all(dir).unwrap();
    }
}
