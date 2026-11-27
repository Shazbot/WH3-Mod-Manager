//! `esfMap/loader.ts`: where the campaign startpos files and the map assets come from, which one wins, and
//! `loadEsfMapData` / `loadStartposRegionSlotTemplates` on top of them.
//!
//! Candidates are file names (loose startpos files, WVPI entries of the vanilla packs, the names inside each enabled
//! mod pack); only the winners are read. The startpos reads and the per-mod name scans run in parallel.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use rayon::prelude::*;
use serde::Serialize;
use whmm_core::collation;
use whmm_core::pack::PackGame;
use whmm_core::vanilla_pack_index::{files_under_prefix, units_to_string, VanillaPackIndex};
use whmm_core::zstd_codec;
use whmm_esf::compressed::open_esf_buffer;
use whmm_esf::map_extract::{self, Doc};

use super::data::{build_esf_map_data, MapBase, MapPaths};
use super::dds::{decode_dds, encode_image};
use crate::ancillaries::cache::write_atomic;
use crate::buildings::js_trim;
use crate::cache::PackIdentity;
use crate::input::SortedPack;

pub const DEFAULT_ESF_CAMPAIGN: &str = "wh3_main_combi";
const IGNORED_CAMPAIGN_TYPES: [&str; 1] = ["wh3_main_prologue"];

/// A file that may feed the map: a loose file, or a name inside a pack. `mod_index` is the position among the enabled
/// mods in `sortByNameAndLoadOrder` order, -1 for vanilla.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub pack_path: Option<String>,
    pub file_path: Option<String>,
    pub file_name: String,
    pub mod_index: i32,
}

/// A startpos candidate with its decoded campaign identity and the file bytes.
#[derive(Debug, Clone)]
pub struct StartposCandidate {
    pub candidate: Candidate,
    pub campaign_name: String,
    pub map_name: String,
    pub buffer: Arc<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Map,
    Startpos,
    Lookup,
    Pathfinding,
    Background,
    BackgroundText,
}

pub fn is_ignored_campaign_type(name: Option<&str>) -> bool {
    name.is_some_and(|n| IGNORED_CAMPAIGN_TYPES.contains(&js_trim(n).to_lowercase().as_str()))
}

pub fn normalize_pack_path(value: &str) -> String {
    value.replace('/', "\\").to_lowercase()
}

fn basename_of(normalized: &str) -> &str {
    &normalized[normalized.rfind('\\').map_or(0, |i| i + 1)..]
}

fn is_packed_file_named(name: &str, basename: &str) -> bool {
    let normalized = normalize_pack_path(name);
    normalized == basename || normalized.strip_suffix(basename).is_some_and(|rest| rest.ends_with('\\'))
}

pub fn is_lookup_file_named(name: &str) -> bool {
    let normalized = normalize_pack_path(name);
    let basename = basename_of(&normalized);
    !basename.contains("small_lookup") && (basename.ends_with("_lookup.tga") || basename.ends_with("_lookup_minimap.tga"))
}

pub fn is_pathfinding_file_named(name: &str) -> bool {
    is_packed_file_named(name, "pathfinding.ppd")
}

pub fn is_campaign_map_background_file_named(name: &str, text_layer: bool) -> bool {
    let normalized = normalize_pack_path(name);
    let basename = basename_of(&normalized);
    if text_layer {
        basename.ends_with("_map_text.dds")
    } else {
        basename.ends_with("_map.dds")
    }
}

pub fn is_map_data_file_named(name: &str) -> bool {
    is_packed_file_named(name, "map_data.esf")
}

pub fn is_campaign_map_asset(name: &str) -> bool {
    asset_kind(name).is_some()
}

/// Which map asset a file name is, if any (the kinds are mutually exclusive: their extensions differ).
fn asset_kind(name: &str) -> Option<AssetKind> {
    // cheap pre-filter: every kind ends in one of four extensions, and most names in a pack do not
    let bytes = name.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let tail = &bytes[bytes.len() - 4..];
    let ext = |e: &[u8; 4]| tail.eq_ignore_ascii_case(e);
    if ext(b".esf") {
        is_map_data_file_named(name).then_some(AssetKind::Map)
    } else if ext(b".tga") {
        is_lookup_file_named(name).then_some(AssetKind::Lookup)
    } else if ext(b".ppd") {
        is_pathfinding_file_named(name).then_some(AssetKind::Pathfinding)
    } else if ext(b".dds") {
        if is_campaign_map_background_file_named(name, false) {
            Some(AssetKind::Background)
        } else if is_campaign_map_background_file_named(name, true) {
            Some(AssetKind::BackgroundText)
        } else {
            None
        }
    } else {
        None
    }
}

/// The `(?:^|\\)campaign_maps\\([^\\]+)(?:\\|$)` folder of a path.
pub fn map_folder_from_path(file_name: &str) -> Option<String> {
    let normalized = normalize_pack_path(file_name);
    let mut from = 0;
    while let Some(found) = normalized[from..].find("campaign_maps\\") {
        let start = from + found;
        let body = start + "campaign_maps\\".len();
        if start == 0 || normalized.as_bytes()[start - 1] == b'\\' {
            let folder: &str = normalized[body..].split('\\').next().unwrap_or("");
            if !folder.is_empty() {
                return Some(folder.to_string());
            }
        }
        from = start + 1;
    }
    None
}

/// `/_map_(\d+)$/` on `text`: where the match starts and its digits.
fn map_suffix(text: &str) -> Option<(usize, &str)> {
    let mut from = 0;
    while let Some(found) = text[from..].find("_map_") {
        let start = from + found;
        let digits = &text[start + 5..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Some((start, digits));
        }
        from = start + 1;
    }
    None
}

fn strip_map_suffix(text: &str) -> &str {
    map_suffix(text).map_or(text, |(start, _)| &text[..start])
}

/// `campaignNameFromStartposPath`: the `campaigns\<name>\startpos.esf` that ends the path.
fn campaign_name_from_startpos_path(file_name: &str) -> Option<String> {
    let normalized = normalize_pack_path(file_name);
    let mut parts = normalized.rsplit('\\');
    let file = parts.next()?;
    let name = parts.next()?;
    let folder = parts.next()?;
    (file == "startpos.esf" && folder == "campaigns" && !name.is_empty()).then(|| name.to_string())
}

pub fn is_ignored_startpos_path(file_name: &str) -> bool {
    is_ignored_campaign_type(campaign_name_from_startpos_path(file_name).as_deref())
}

fn score_candidate(candidate: &Candidate, campaign_hint: &str, kind: AssetKind) -> i64 {
    let path = normalize_pack_path(&candidate.file_name);
    let hint = campaign_hint.to_lowercase();
    let map_hint = strip_map_suffix(&hint);
    let basename = basename_of(&path);
    let map_folder = map_folder_from_path(&path);
    let mut score = 0i64;
    if !hint.is_empty() && path.contains(&hint) {
        score += 1000;
    }
    if !map_hint.is_empty() && map_hint != hint && path.contains(map_hint) {
        score += 500;
    }
    if path.contains("wh3_main_combi") {
        score += 100;
    }
    if matches!(kind, AssetKind::Map | AssetKind::Lookup | AssetKind::Pathfinding) && map_folder.is_some() {
        score += 30;
    }
    if kind == AssetKind::Startpos && path.contains("\\campaigns\\") {
        score += 30;
    }
    if kind == AssetKind::Map {
        if let Some((_, digits)) = map_folder.as_deref().and_then(map_suffix) {
            score += (20.0 - digits.parse::<f64>().unwrap_or(f64::INFINITY)).max(0.0) as i64;
        }
    }
    if let (AssetKind::Lookup, Some(folder)) = (kind, map_folder.as_deref()) {
        let base = strip_map_suffix(folder);
        if basename == format!("{base}_lookup.tga") {
            score += 20;
        } else if basename == format!("{base}_lookup_minimap.tga") {
            score += 10;
        } else if basename.ends_with("_lookup.tga") {
            score += 5;
        }
    }
    if let (AssetKind::Background | AssetKind::BackgroundText, Some(folder)) = (kind, map_folder.as_deref()) {
        let base = strip_map_suffix(folder);
        let suffix = if kind == AssetKind::BackgroundText { "_map_text.dds" } else { "_map.dds" };
        if basename == format!("{base}{suffix}") {
            score += 20;
        }
    }
    score
}

/// Anything the pickers choose among.
pub trait HasCandidate {
    fn candidate(&self) -> &Candidate;
}

impl HasCandidate for Candidate {
    fn candidate(&self) -> &Candidate {
        self
    }
}

impl HasCandidate for StartposCandidate {
    fn candidate(&self) -> &Candidate {
        &self.candidate
    }
}

/// `pickBestCandidate`: highest score, then the name (`localeCompare`); the first of equal ones.
pub fn pick_best_candidate<'a, T: HasCandidate>(candidates: &[&'a T], campaign_hint: &str, kind: AssetKind) -> Option<&'a T> {
    let mut best: Option<(&'a T, i64)> = None;
    for &candidate in candidates {
        let score = score_candidate(candidate.candidate(), campaign_hint, kind);
        let better = match best {
            None => true,
            Some((current, current_score)) => {
                score > current_score
                    || (score == current_score
                        && collation::compare(&candidate.candidate().file_name, &current.candidate().file_name) == std::cmp::Ordering::Less)
            }
        };
        if better {
            best = Some((candidate, score));
        }
    }
    best.map(|(candidate, _)| candidate)
}

/// `pickEffectiveModCandidate`: the best of the candidates of the highest mod index.
pub fn pick_effective_mod_candidate<'a, T: HasCandidate>(candidates: &[&'a T], campaign_hint: &str, kind: AssetKind) -> Option<&'a T> {
    let highest = candidates.iter().map(|c| c.candidate().mod_index).max().unwrap_or(-1);
    if highest < 0 {
        return None;
    }
    let top: Vec<&T> = candidates.iter().copied().filter(|c| c.candidate().mod_index == highest).collect();
    pick_best_candidate(&top, campaign_hint, kind)
}

fn map_folder_matches(candidate: &Candidate, map_folder: &str) -> bool {
    map_folder_from_path(&candidate.file_name).is_some_and(|f| f == map_folder.to_lowercase())
}

/// `pickCandidateForMapFolder`.
pub fn pick_candidate_for_map_folder<'a>(
    mod_candidates: &'a [Candidate],
    vanilla_candidates: &'a [Candidate],
    map_folder: &str,
    kind: AssetKind,
) -> Option<&'a Candidate> {
    let matching_mods: Vec<&Candidate> = mod_candidates.iter().filter(|c| map_folder_matches(c, map_folder)).collect();
    if let Some(found) = pick_effective_mod_candidate(&matching_mods, map_folder, kind) {
        return Some(found);
    }
    let matching_vanilla: Vec<&Candidate> = vanilla_candidates.iter().filter(|c| map_folder_matches(c, map_folder)).collect();
    pick_best_candidate(&matching_vanilla, map_folder, kind)
}

/// `pickStartposCandidateForCampaign`.
pub fn pick_startpos_candidate_for_campaign<'a>(candidates: &'a [StartposCandidate], campaign_name: &str) -> Option<&'a StartposCandidate> {
    let wanted = campaign_name.to_lowercase();
    let matching: Vec<&StartposCandidate> = candidates.iter().filter(|c| c.campaign_name.to_lowercase() == wanted).collect();
    let mods: Vec<&StartposCandidate> = matching.iter().copied().filter(|c| c.candidate.mod_index >= 0).collect();
    if let Some(found) = pick_effective_mod_candidate(&mods, campaign_name, AssetKind::Startpos) {
        return Some(found);
    }
    let vanilla: Vec<&StartposCandidate> = matching.iter().copied().filter(|c| c.candidate.mod_index < 0).collect();
    pick_best_candidate(&vanilla, campaign_name, AssetKind::Startpos)
}

/// `formatCampaignLabel`.
pub fn format_campaign_label(campaign_key: &str) -> String {
    let stripped = campaign_key.strip_prefix("wh3_main_").unwrap_or(campaign_key).replace('_', " ");
    let mut out = String::with_capacity(stripped.len());
    let mut previous_word = false;
    for c in stripped.chars() {
        let word = c.is_ascii_alphanumeric() || c == '_';
        out.push(if word && !previous_word { c.to_ascii_uppercase() } else { c });
        previous_word = word;
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Discovery

/// The first `PackGame` the packs are opened with is only used for the index layout; the map reads WH3 packs.
fn join_path(folder: &str, name: &str) -> String {
    Path::new(folder).join(name).to_string_lossy().into_owned()
}

/// `collectVanillaStartposCandidates`: `data/campaigns/<name>/startpos.esf`, loose.
pub fn collect_vanilla_startpos_candidates(data_folder: &str, incomplete: &AtomicBool) -> Vec<Candidate> {
    let campaigns = Path::new(data_folder).join("campaigns");
    let entries = match std::fs::read_dir(&campaigns) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                incomplete.store(true, Ordering::Relaxed);
            }
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_ignored_campaign_type(Some(&name)) {
            continue;
        }
        let folder = campaigns.join(&name);
        let Ok(files) = std::fs::read_dir(&folder) else {
            incomplete.store(true, Ordering::Relaxed);
            continue;
        };
        let startpos = files.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).find(|f| f.to_lowercase() == "startpos.esf");
        let Some(startpos) = startpos else { continue };
        out.push(Candidate {
            file_path: Some(folder.join(&startpos).to_string_lossy().into_owned()),
            file_name: format!("campaigns\\{name}\\{startpos}"),
            pack_path: None,
            mod_index: -1,
        });
    }
    out
}

fn pack_names(path: &str, game: PackGame) -> Result<Vec<String>, String> {
    Ok(SortedPack::open(path, game)?.file_names().map(str::to_string).collect())
}

/// `collectVanillaCampaignMapCandidates`: the map assets of the vanilla packs (the WVPI winner of each path, else a scan
/// of the vanilla packs), with the text layers taken from the English localisation packs.
pub fn collect_vanilla_campaign_map_candidates(
    index: Option<&VanillaPackIndex>,
    data_folder: &str,
    vanilla_pack_paths: &[String],
    english_loc_pack_paths: &[String],
    game: PackGame,
) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = match index {
        Some(index) => files_under_prefix(index, "campaign_maps\\")
            .into_iter()
            .map(|(path, pack)| (units_to_string(&path), pack))
            .filter(|(name, _)| is_campaign_map_asset(name))
            .map(|(file_name, pack)| Candidate {
                pack_path: Some(join_path(data_folder, pack)),
                file_path: None,
                file_name,
                mod_index: -1,
            })
            .collect(),
        None => {
            // A single unreadable vanilla pack must not stop the other packs from being searched.
            let per_pack: Vec<Vec<Candidate>> = vanilla_pack_paths
                .par_iter()
                .map(|pack_path| match pack_names(pack_path, game) {
                    Ok(names) => names
                        .into_iter()
                        .filter(|n| is_campaign_map_asset(n))
                        .map(|file_name| Candidate { pack_path: Some(pack_path.clone()), file_path: None, file_name, mod_index: -1 })
                        .collect(),
                    Err(_) => Vec::new(),
                })
                .collect();
            per_pack.into_iter().flatten().collect()
        }
    };
    // The index records the last vanilla pack that wins a path, which can be a non-English local_* pack; the text
    // layer is an image, so the English packs are made explicit (a later pack replaces an earlier one's entry).
    let per_pack: Vec<Vec<Candidate>> = english_loc_pack_paths
        .par_iter()
        .map(|pack_path| match pack_names(pack_path, game) {
            Ok(names) => names
                .into_iter()
                .filter(|n| asset_kind(n) == Some(AssetKind::BackgroundText))
                .map(|file_name| Candidate { pack_path: Some(pack_path.clone()), file_path: None, file_name, mod_index: -1 })
                .collect(),
            Err(_) => Vec::new(),
        })
        .collect();
    let mut english: Vec<(String, Candidate)> = Vec::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    for candidate in per_pack.into_iter().flatten() {
        let key = normalize_pack_path(&candidate.file_name);
        match position.get(&key) {
            Some(&at) => english[at].1 = candidate,
            None => {
                position.insert(key.clone(), english.len());
                english.push((key, candidate));
            }
        }
    }
    if !english.is_empty() {
        candidates.retain(|c| asset_kind(&c.file_name) != Some(AssetKind::BackgroundText) || !position.contains_key(&normalize_pack_path(&c.file_name)));
        candidates.extend(english.into_iter().map(|(_, c)| c));
    }
    candidates
}

/// The enabled mods in `sortByNameAndLoadOrder` order with their names scanned once: the map assets and the usable
/// startpos names of each pack, and the open pack for the reads that follow.
pub struct ModScan {
    pub path: String,
    pub pack: Option<SortedPack>,
    pub map_assets: Vec<String>,
    pub startpos: Vec<String>,
}

pub fn scan_mods(mods: &[String], game: PackGame, incomplete: &AtomicBool) -> Vec<ModScan> {
    mods.par_iter()
        .map(|path| match SortedPack::open(path, game) {
            Ok(pack) => {
                let mut map_assets = Vec::new();
                let mut startpos = Vec::new();
                for name in pack.file_names() {
                    if is_campaign_map_asset(name) {
                        map_assets.push(name.to_string());
                    }
                    let bytes = name.as_bytes();
                    if bytes.len() >= 4
                        && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".esf")
                        && is_packed_file_named(name, "startpos.esf")
                        && !is_ignored_startpos_path(name)
                    {
                        startpos.push(name.to_string());
                    }
                }
                ModScan { path: path.clone(), pack: Some(pack), map_assets, startpos }
            }
            Err(_) => {
                // The manager can still display vanilla map data if one enabled mod is unreadable.
                incomplete.store(true, Ordering::Relaxed);
                ModScan { path: path.clone(), pack: None, map_assets: Vec::new(), startpos: Vec::new() }
            }
        })
        .collect()
}

fn mod_candidates(scans: &[ModScan], names: impl Fn(&ModScan) -> &Vec<String>) -> Vec<Candidate> {
    let mut out = Vec::new();
    for (mod_index, scan) in scans.iter().enumerate() {
        for file_name in names(scan) {
            out.push(Candidate { pack_path: Some(scan.path.clone()), file_path: None, file_name: file_name.clone(), mod_index: mod_index as i32 });
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Reading

/// What `readPackedFileBuffers` needs: the packs already open (the mods') and the game to open others with.
pub struct Reader<'a> {
    pub game: PackGame,
    pub scans: &'a [ModScan],
}

type Bytes = Arc<Vec<u8>>;

enum Task<'a> {
    Loose(usize, &'a str),
    Packed(&'a str, Vec<(usize, String)>),
}

impl Reader<'_> {
    /// The bytes of each candidate in order, or the error that stopped it.
    pub fn read(&self, candidates: &[&Candidate]) -> Vec<Result<Bytes, String>> {
        let mut tasks: Vec<Task> = Vec::new();
        let mut by_pack: HashMap<&str, usize> = HashMap::new();
        let mut results: Vec<Option<Result<Bytes, String>>> = vec![None; candidates.len()];
        for (index, candidate) in candidates.iter().enumerate() {
            if let Some(path) = &candidate.file_path {
                tasks.push(Task::Loose(index, path));
            } else if let Some(pack) = &candidate.pack_path {
                let name = normalize_pack_path(&candidate.file_name);
                match by_pack.get(pack.as_str()) {
                    Some(&at) => {
                        if let Task::Packed(_, list) = &mut tasks[at] {
                            list.push((index, name));
                        }
                    }
                    None => {
                        by_pack.insert(pack, tasks.len());
                        tasks.push(Task::Packed(pack, vec![(index, name)]));
                    }
                }
            } else {
                results[index] = Some(Err(format!("No source pack was recorded for {}.", candidate.file_name)));
            }
        }
        let done: Vec<Vec<(usize, Result<Bytes, String>)>> = tasks
            .par_iter()
            .map(|task| match task {
                Task::Loose(index, path) => vec![(*index, std::fs::read(path).map(Arc::new).map_err(|e| e.to_string()))],
                Task::Packed(pack_path, wanted) => {
                    let opened;
                    let pack: Result<&SortedPack, String> = match self.scans.iter().find(|s| s.path == *pack_path).and_then(|s| s.pack.as_ref()) {
                        Some(pack) => Ok(pack),
                        None => match SortedPack::open(pack_path, self.game) {
                            Ok(pack) => {
                                opened = pack;
                                Ok(&opened)
                            }
                            Err(message) => Err(message),
                        },
                    };
                    match pack {
                        Err(message) => wanted.iter().map(|(index, _)| (*index, Err(message.clone()))).collect(),
                        Ok(pack) => {
                            let set: HashSet<&str> = wanted.iter().map(|(_, n)| n.as_str()).collect();
                            let payloads = pack.read_files_normalized(&set);
                            wanted
                                .iter()
                                .map(|(index, name)| {
                                    let result = match payloads.get(name) {
                                        Some(bytes) => Ok(Arc::new(bytes.clone())),
                                        None => Err(format!("Could not read {} from {}.", candidates[*index].file_name, pack_path)),
                                    };
                                    (*index, result)
                                })
                                .collect::<Vec<_>>()
                        }
                    }
                }
            })
            .collect();
        for (index, result) in done.into_iter().flatten() {
            results[index] = Some(result);
        }
        results.into_iter().map(|r| r.unwrap_or_else(|| Err("unread".to_string()))).collect()
    }
}

/// `readCampaignStartposCandidates`: reads the startpos files in parallel and keeps those that name a campaign and map.
pub fn read_campaign_startpos_candidates(reader: &Reader, candidates: &[Candidate], incomplete: &AtomicBool) -> Vec<StartposCandidate> {
    let to_read: Vec<&Candidate> = candidates.iter().filter(|c| !is_ignored_startpos_path(&c.file_name)).collect();
    let buffers = reader.read(&to_read);
    let extracted: Vec<Option<StartposCandidate>> = to_read
        .par_iter()
        .zip(buffers)
        .map(|(candidate, buffer)| {
            let Ok(buffer) = buffer else {
                incomplete.store(true, Ordering::Relaxed);
                return None;
            };
            let identity = Doc::parse(&buffer).and_then(|doc| map_extract::campaign_table_identity(&buffer, &doc));
            match identity {
                Ok(Some((campaign_name, map_name))) => {
                    Some(StartposCandidate { candidate: (*candidate).clone(), campaign_name, map_name, buffer })
                }
                _ => {
                    incomplete.store(true, Ordering::Relaxed);
                    None
                }
            }
        })
        .collect();
    extracted.into_iter().flatten().filter(|c| !is_ignored_campaign_type(Some(&c.campaign_name))).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// loadEsfMapData

#[derive(Debug, Clone, Serialize)]
pub struct CampaignOption {
    pub key: String,
    pub label: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Payload<'a> {
    #[serde(flatten)]
    base: &'a MapBase,
    campaign_key: &'a str,
    available_campaigns: &'a [CampaignOption],
}

pub struct MapPng {
    pub width: usize,
    pub height: usize,
    pub png: Vec<u8>,
}

/// A file the result depended on.
#[derive(Debug, Clone)]
pub struct InputFile {
    pub path: String,
    pub kind: &'static str,
    pub size: Option<u64>,
    pub mtime_ms: Option<f64>,
}

pub struct LoadedMap {
    pub payload_json: String,
    pub campaign_key: String,
    pub available_campaigns: Vec<CampaignOption>,
    pub background: Option<MapPng>,
    pub background_text: Option<MapPng>,
    pub inputs: Vec<InputFile>,
    pub timings_ms: Vec<(&'static str, f64)>,
}

pub struct LoadArgs<'a> {
    pub game_id: &'a str,
    pub game: PackGame,
    pub data_folder: &'a str,
    pub vanilla_pack_paths: &'a [String],
    pub english_loc_pack_paths: &'a [String],
    pub index: Option<&'a VanillaPackIndex>,
    /// Enabled mods in `sortByNameAndLoadOrder` order.
    pub mods: &'a [String],
    pub campaign: &'a str,
}

fn input_file(path: &str, kind: &'static str) -> InputFile {
    let identity = PackIdentity::of(path);
    InputFile { path: path.to_string(), kind, size: identity.as_ref().map(|i| i.size), mtime_ms: identity.as_ref().map(|i| i.mtime_ms) }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn convert_error(candidate: &Candidate, message: String) -> String {
    format!("Could not decode {}: {message}", candidate.file_name)
}

/// What the selection decided, before any map asset is read: the winning files and the files the answer depends on.
pub struct MapPlan {
    scans: Vec<ModScan>,
    startpos: StartposCandidate,
    map_data: Candidate,
    lookup: Option<Candidate>,
    pathfinding: Option<Candidate>,
    background: Option<Candidate>,
    background_text: Option<Candidate>,
    pub available: Vec<CampaignOption>,
    /// The files the answer depends on: every loose startpos, the packs holding a startpos or map asset (in load
    /// order), the vanilla packs the winners were read from.
    pub inputs: Vec<InputFile>,
    pub timings: Vec<(&'static str, f64)>,
}

impl MapPlan {
    /// The campaign the map is of (the startpos's own spelling).
    pub fn campaign_key(&self) -> &str {
        &self.startpos.campaign_name
    }

    /// The winners (file name inside its pack, and the pack or loose file it comes from): part of a cache key, since
    /// a different winner from the same set of files is a different map.
    pub fn winners(&self) -> Vec<String> {
        [Some(&self.startpos.candidate), Some(&self.map_data), self.lookup.as_ref(), self.pathfinding.as_ref(), self.background.as_ref(), self.background_text.as_ref()]
            .into_iter()
            .flatten()
            .map(|c| format!("{}|{}|{}", c.file_name, c.pack_path.as_deref().or(c.file_path.as_deref()).unwrap_or(""), c.mod_index))
            .collect()
    }
}

/// The selection half of `loadEsfMapData`: candidates, the startpos reads, the campaign and the winning files. Cheap
/// (tens of ms); the result keys the caller's cache.
pub fn plan_esf_map(args: &LoadArgs) -> Result<MapPlan, String> {
    plan_esf_map_inner(args)
}

/// `loadEsfMapData` without the images' data URLs (the PNG bytes come back instead) and without the handler's
/// decoration (settlement types, climates, provinces, factions stay the empty values the loader gives).
fn plan_esf_map_inner(args: &LoadArgs) -> Result<MapPlan, String> {
    let mut timings: Vec<(&'static str, f64)> = Vec::new();
    if args.game_id != "wh3" {
        return Err("The campaign map is available only for Warhammer 3.".to_string());
    }
    if args.data_folder.is_empty() {
        return Err("The Warhammer 3 data folder is not configured.".to_string());
    }
    let started = Instant::now();
    let incomplete = AtomicBool::new(false);
    let ((vanilla_assets, vanilla_startpos), scans) = rayon::join(
        || {
            rayon::join(
                || collect_vanilla_campaign_map_candidates(args.index, args.data_folder, args.vanilla_pack_paths, args.english_loc_pack_paths, args.game),
                || collect_vanilla_startpos_candidates(args.data_folder, &incomplete),
            )
        },
        || scan_mods(args.mods, args.game, &incomplete),
    );
    let mod_assets = mod_candidates(&scans, |s| &s.map_assets);
    let mod_startpos = mod_candidates(&scans, |s| &s.startpos);
    timings.push(("candidates", ms(started)));

    let by_kind = |list: &[Candidate], kind: AssetKind| -> Vec<Candidate> {
        list.iter().filter(|c| asset_kind(&c.file_name) == Some(kind)).cloned().collect()
    };
    let vanilla_map = by_kind(&vanilla_assets, AssetKind::Map);
    let vanilla_lookup = by_kind(&vanilla_assets, AssetKind::Lookup);
    let vanilla_pathfinding = by_kind(&vanilla_assets, AssetKind::Pathfinding);
    let vanilla_background = by_kind(&vanilla_assets, AssetKind::Background);
    let vanilla_background_text = by_kind(&vanilla_assets, AssetKind::BackgroundText);
    let mod_map = by_kind(&mod_assets, AssetKind::Map);
    let mod_lookup = by_kind(&mod_assets, AssetKind::Lookup);
    let mod_pathfinding = by_kind(&mod_assets, AssetKind::Pathfinding);
    let mod_background = by_kind(&mod_assets, AssetKind::Background);
    let mod_background_text = by_kind(&mod_assets, AssetKind::BackgroundText);

    let reader = Reader { game: args.game, scans: &scans };
    let started = Instant::now();
    let mut all_startpos: Vec<Candidate> = vanilla_startpos.clone();
    all_startpos.extend(mod_startpos.iter().cloned());
    let startpos_candidates = read_campaign_startpos_candidates(&reader, &all_startpos, &incomplete);
    timings.push(("startposRead", ms(started)));

    let mut campaign_by_key: Vec<(String, String)> = Vec::new();
    for candidate in &startpos_candidates {
        let key = candidate.campaign_name.to_lowercase();
        match campaign_by_key.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = candidate.campaign_name.clone(),
            None => campaign_by_key.push((key, candidate.campaign_name.clone())),
        }
    }
    let mut names: Vec<String> = campaign_by_key.iter().map(|(_, name)| name.clone()).collect();
    names.sort_by(|first, second| {
        if first.to_lowercase() == DEFAULT_ESF_CAMPAIGN {
            return std::cmp::Ordering::Less;
        }
        if second.to_lowercase() == DEFAULT_ESF_CAMPAIGN {
            return std::cmp::Ordering::Greater;
        }
        collation::compare(first, second)
    });
    let available: Vec<CampaignOption> =
        names.iter().map(|key| CampaignOption { key: key.clone(), label: format_campaign_label(key) }).collect();
    let lookup = |key: &str| campaign_by_key.iter().find(|(k, _)| k == key).map(|(_, name)| name.clone());
    let requested_key = lookup(&args.campaign.to_lowercase())
        .or_else(|| lookup(DEFAULT_ESF_CAMPAIGN))
        .or_else(|| available.first().map(|o| o.key.clone()));
    let Some(requested_key) = requested_key else {
        return Err("No campaign startpos.esf was found in the enabled mods or Warhammer 3's data/campaigns folders.".to_string());
    };

    let startpos = pick_startpos_candidate_for_campaign(&startpos_candidates, &requested_key);
    let map_data = startpos.and_then(|s| {
        pick_candidate_for_map_folder(&mod_map, &vanilla_map, &s.map_name, AssetKind::Map)
    });
    let Some(startpos) = startpos else {
        return Err(format!("No startpos.esf was found for campaign {requested_key}."));
    };
    let Some(map_data) = map_data else {
        return Err(format!(
            "No campaign map_data.esf was found for map {} in the enabled mods or Warhammer 3's vanilla packs.",
            startpos.map_name
        ));
    };
    let map_folder = map_folder_from_path(&map_data.file_name).unwrap_or_else(|| startpos.map_name.clone());
    let pick = |mods: &'_ [Candidate], vanilla: &'_ [Candidate], kind: AssetKind| -> Option<Candidate> {
        pick_candidate_for_map_folder(mods, vanilla, &map_folder, kind).cloned()
    };
    let lookup_candidate = pick(&mod_lookup, &vanilla_lookup, AssetKind::Lookup);
    let pathfinding_candidate = pick(&mod_pathfinding, &vanilla_pathfinding, AssetKind::Pathfinding);
    let background_candidate = pick(&mod_background, &vanilla_background, AssetKind::Background);
    let background_text_candidate = pick(&mod_background_text, &vanilla_background_text, AssetKind::BackgroundText);

    // The files the answer depends on: every loose startpos, the packs holding a startpos or map asset (in load
    // order), the vanilla packs the winners were read from.
    let mut inputs: Vec<InputFile> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |path: &str, kind: &'static str, inputs: &mut Vec<InputFile>| {
        if seen.insert(path.to_string()) {
            inputs.push(input_file(path, kind));
        }
    };
    for candidate in &vanilla_startpos {
        if let Some(path) = &candidate.file_path {
            add(path, "startpos", &mut inputs);
        }
    }
    for scan in &scans {
        // A map asset outside a `campaign_maps\\<folder>` path (any `*_map.dds` texture) can never be picked.
        if !scan.startpos.is_empty() || scan.map_assets.iter().any(|name| map_folder_from_path(name).is_some()) {
            add(&scan.path, "mod", &mut inputs);
        }
    }
    for candidate in [Some(map_data), lookup_candidate.as_ref(), pathfinding_candidate.as_ref(), background_candidate.as_ref(), background_text_candidate.as_ref()]
        .into_iter()
        .flatten()
        .chain(std::iter::once(&startpos.candidate))
    {
        if candidate.mod_index < 0 {
            if let Some(path) = candidate.pack_path.as_deref() {
                add(path, "vanilla", &mut inputs);
            }
        }
    }
    Ok(MapPlan {
        scans,
        startpos: startpos.clone(),
        map_data: map_data.clone(),
        lookup: lookup_candidate,
        pathfinding: pathfinding_candidate,
        background: background_candidate,
        background_text: background_text_candidate,
        available,
        inputs,
        timings,
    })
}

/// The build half of `loadEsfMapData`: reads the winners, builds the payload and encodes the images.
pub fn build_planned_esf_map(args: &LoadArgs, plan: MapPlan) -> Result<LoadedMap, String> {
    let MapPlan { scans, startpos, map_data, lookup: lookup_candidate, pathfinding: pathfinding_candidate, background: background_candidate, background_text: background_text_candidate, available, inputs, mut timings } = plan;
    let (startpos, map_data) = (&startpos, &map_data);
    let reader = Reader { game: args.game, scans: &scans };
    let started = Instant::now();
    let wanted: Vec<&Candidate> = [Some(map_data), lookup_candidate.as_ref(), pathfinding_candidate.as_ref(), background_candidate.as_ref(), background_text_candidate.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    let mut read = reader.read(&wanted).into_iter();
    // `readPackedFileBuffers` without `allowMissing`: the first failure is the error
    let mut buffers: Vec<Bytes> = Vec::new();
    for result in &mut read {
        buffers.push(result?);
    }
    let mut buffers = buffers.into_iter();
    let map_buffer = buffers.next().ok_or_else(|| format!("Could not read {}.", map_data.file_name))?;
    let lookup_buffer = lookup_candidate.as_ref().and_then(|_| buffers.next());
    let pathfinding_buffer = pathfinding_candidate.as_ref().and_then(|_| buffers.next());
    let background_buffer = background_candidate.as_ref().and_then(|_| buffers.next());
    let background_text_buffer = background_text_candidate.as_ref().and_then(|_| buffers.next());
    timings.push(("assetsRead", ms(started)));

    let started = Instant::now();
    let paths = MapPaths {
        map_data_path: &map_data.file_name,
        startpos_path: &startpos.candidate.file_name,
        lookup_path: lookup_candidate.as_ref().map(|c| c.file_name.as_str()),
    };
    let (map, decoded) = rayon::join(
        || {
            let t = Instant::now();
            let map = build_esf_map_data(&map_buffer, Some(&startpos.buffer), lookup_buffer.as_deref().map(|b| b.as_slice()), pathfinding_buffer.as_deref().map(|b| b.as_slice()), &paths);
            (map, ms(t))
        },
        || {
            let t = Instant::now();
            let decode = |buffer: &Option<Bytes>| buffer.as_ref().map(|b| decode_dds(b));
            let decoded = rayon::join(|| decode(&background_buffer), || decode(&background_text_buffer));
            (decoded, ms(t))
        },
    );
    let (map, map_ms) = map;
    let ((background_decoded, text_decoded), decode_ms) = decoded;
    timings.push(("mapData", map_ms));
    timings.push(("ddsDecode", decode_ms));
    let map = map?;

    let started_png = Instant::now();
    let encode = |decoded: Option<Result<super::dds::Rgba, String>>, candidate: &Option<Candidate>, preserve: bool| -> Result<Option<MapPng>, String> {
        let (Some(decoded), Some(candidate)) = (decoded, candidate) else { return Ok(None) };
        let image = decoded.map_err(|e| convert_error(candidate, e))?;
        let (w, h) = if preserve { (None, None) } else { (Some(map.width), Some(map.height)) };
        let encoded = encode_image(&image, w, h).map_err(|e| convert_error(candidate, e))?;
        Ok(Some(MapPng { width: encoded.width, height: encoded.height, png: encoded.png }))
    };
    let (background, background_text) = rayon::join(
        || encode(background_decoded, &background_candidate, false),
        || encode(text_decoded, &background_text_candidate, true),
    );
    let (background, background_text) = (background?, background_text?);
    timings.push(("pngEncode", ms(started_png)));
    timings.push(("mapAndImages", ms(started)));

    let started = Instant::now();
    let payload_json = serde_json::to_string(&Payload { base: &map, campaign_key: &startpos.campaign_name, available_campaigns: &available })
        .map_err(|e| e.to_string())?;
    timings.push(("serialise", ms(started)));

    Ok(LoadedMap { payload_json, campaign_key: startpos.campaign_name.clone(), available_campaigns: available, background, background_text, inputs, timings_ms: timings })
}


/// `loadEsfMapData`: [`plan_esf_map`] and [`build_planned_esf_map`].
pub fn load_esf_map_data(args: &LoadArgs) -> Result<LoadedMap, String> {
    build_planned_esf_map(args, plan_esf_map(args)?)
}

// ---------------------------------------------------------------------------------------------------------------
// loadStartposRegionSlotTemplates

pub const SLOT_TEMPLATE_CACHE_MAGIC: &str = "WHMM-STARTPOS-SLOTS";
pub const SLOT_TEMPLATE_CACHE_VERSION: u32 = 1;

/// A `start_pos_region_slot_templates_tables` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SlotTemplateRow {
    pub campaign: String,
    pub region: String,
    pub slot_template: String,
    pub slot_type: String,
}

impl SlotTemplateRow {
    /// The DB shaped row `buildings_build` takes.
    pub fn to_db_row(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("campaign".to_string(), self.campaign.clone()),
            ("region".to_string(), self.region.clone()),
            ("slot_template".to_string(), self.slot_template.clone()),
            ("slot_type".to_string(), self.slot_type.clone()),
        ])
    }
}

pub struct SlotArgs<'a> {
    pub game_id: &'a str,
    pub game: PackGame,
    pub data_folder: &'a str,
    /// Enabled mods in `sortByNameAndLoadOrder` order.
    pub mods: &'a [String],
    /// The disk cache file; none disables it.
    pub cache_path: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SlotSource {
    Memory,
    Disk,
    Built,
    /// Not the game these rows exist for, or no data folder.
    None,
}

pub struct SlotTemplates {
    pub rows: Arc<Vec<SlotTemplateRow>>,
    pub signature: String,
    pub source: SlotSource,
}

#[derive(Serialize, serde::Deserialize)]
struct SlotCacheFile {
    magic: String,
    version: u32,
    signature: String,
    rows: Vec<SlotTemplateRow>,
}

type MemoryEntry = (String, Arc<Vec<SlotTemplateRow>>);

/// The rows of the latest signature per cache slot (the disk cache path, else the data folder).
fn memory_cache() -> &'static Mutex<HashMap<String, MemoryEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, MemoryEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn memory_slot(args: &SlotArgs) -> String {
    args.cache_path.unwrap_or(args.data_folder).to_string()
}

/// Drops the in-process rows of one cache slot (the disk cache path, else the data folder): the next call reads the
/// disk cache or rebuilds.
pub fn clear_slot_template_memory_cache(slot: &str) {
    memory_cache().lock().expect("slot template cache").remove(slot);
}

fn read_identity(path: &str, incomplete: &AtomicBool) -> (i64, f64) {
    match PackIdentity::of(path) {
        Some(id) => (id.size as i64, id.mtime_ms),
        None => {
            incomplete.store(true, Ordering::Relaxed);
            (-1, -1.0)
        }
    }
}

/// `getStartposRegionSlotTemplateSignature`: the loose vanilla startpos files plus only the mods that hold a usable
/// startpos (path, its startpos names, size and mtime, position among those mods). Toggling a mod without one keeps it.
pub fn slot_template_signature(
    game_id: &str,
    data_folder: &str,
    vanilla: &[Candidate],
    scans: &[ModScan],
    incomplete: &AtomicBool,
) -> String {
    let mut vanilla_inputs: Vec<serde_json::Value> = vanilla
        .par_iter()
        .map(|c| {
            let file_path = c.file_path.as_deref().unwrap_or(&c.file_name);
            let (size, mtime) = read_identity(file_path, incomplete);
            serde_json::json!({
                "fileName": c.file_name,
                "filePath": std::path::absolute(file_path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| file_path.to_string()),
                "identity": [size, mtime],
            })
        })
        .collect();
    vanilla_inputs.sort_by(|a, b| collation::compare(a["filePath"].as_str().unwrap_or(""), b["filePath"].as_str().unwrap_or("")));
    let with_startpos: Vec<&ModScan> = scans.iter().filter(|s| !s.startpos.is_empty()).collect();
    let mod_inputs: Vec<serde_json::Value> = with_startpos
        .par_iter()
        .enumerate()
        .map(|(position, scan)| {
            let (size, mtime) = read_identity(&scan.path, incomplete);
            let mut names = scan.startpos.clone();
            names.sort();
            serde_json::json!({
                "position": position,
                "path": std::path::absolute(&scan.path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| scan.path.clone()),
                "fileNames": names,
                "identity": [size, mtime],
            })
        })
        .collect();
    serde_json::json!({
        "version": SLOT_TEMPLATE_CACHE_VERSION,
        "game": game_id,
        "dataFolder": std::path::absolute(data_folder).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| data_folder.to_string()),
        "vanilla": vanilla_inputs,
        "mods": mod_inputs,
    })
    .to_string()
}

fn read_slot_cache(path: &str, signature: &str) -> Option<Vec<SlotTemplateRow>> {
    let bytes = std::fs::read(path).ok()?;
    let json = zstd_codec::decompress(&bytes).ok()?;
    let file: SlotCacheFile = serde_json::from_slice(&json).ok()?;
    (file.magic == SLOT_TEMPLATE_CACHE_MAGIC && file.version == SLOT_TEMPLATE_CACHE_VERSION && file.signature == signature).then_some(file.rows)
}

fn write_slot_cache(path: &str, signature: &str, rows: &[SlotTemplateRow]) {
    let file = SlotCacheFile { magic: SLOT_TEMPLATE_CACHE_MAGIC.to_string(), version: SLOT_TEMPLATE_CACHE_VERSION, signature: signature.to_string(), rows: rows.to_vec() };
    let result = serde_json::to_vec(&file)
        .map_err(|e| e.to_string())
        .and_then(|json| zstd_codec::compress(&json, 3))
        .and_then(|bytes| write_atomic(path, &bytes));
    if let Err(message) = result {
        log::warn!("startpos slot templates: cannot write {path}: {message}");
    }
}

/// `loadStartposRegionSlotTemplates`: the rows of the effective startpos of every campaign.
pub fn load_startpos_region_slot_templates(args: &SlotArgs) -> SlotTemplates {
    if args.game_id != "wh3" || args.data_folder.is_empty() {
        return SlotTemplates { rows: Arc::new(Vec::new()), signature: String::new(), source: SlotSource::None };
    }
    let incomplete = AtomicBool::new(false);
    let (vanilla, scans) = rayon::join(
        || collect_vanilla_startpos_candidates(args.data_folder, &incomplete),
        || scan_mods(args.mods, args.game, &incomplete),
    );
    // Names only: no ESF buffer is read before the cache check.
    let signature = slot_template_signature(args.game_id, args.data_folder, &vanilla, &scans, &incomplete);
    {
        let cached = memory_cache().lock().expect("slot template cache");
        if let Some((key, rows)) = cached.get(&memory_slot(args)) {
            if *key == signature {
                return SlotTemplates { rows: rows.clone(), signature, source: SlotSource::Memory };
            }
        }
    }
    let inputs_complete = !incomplete.load(Ordering::Relaxed);
    if let (Some(path), true) = (args.cache_path, inputs_complete) {
        if let Some(rows) = read_slot_cache(path, &signature) {
            let rows = Arc::new(rows);
            memory_cache().lock().expect("slot template cache").insert(memory_slot(args), (signature.clone(), rows.clone()));
            return SlotTemplates { rows, signature, source: SlotSource::Disk };
        }
    }

    let sources_incomplete = AtomicBool::new(!inputs_complete);
    let reader = Reader { game: args.game, scans: &scans };
    let mut all = vanilla;
    all.extend(mod_candidates(&scans, |s| &s.startpos));
    let candidates = read_campaign_startpos_candidates(&reader, &all, &sources_incomplete);
    let mut names: Vec<String> = Vec::new();
    for candidate in &candidates {
        if !names.contains(&candidate.campaign_name) {
            names.push(candidate.campaign_name.clone());
        }
    }
    names.sort_by(|a, b| collation::compare(a, b));
    let picked: Vec<Option<&StartposCandidate>> = names.iter().map(|name| pick_startpos_candidate_for_campaign(&candidates, name)).collect();
    let per_campaign: Vec<Vec<SlotTemplateRow>> = picked
        .par_iter()
        .map(|candidate| {
            let Some(candidate) = candidate else {
                sources_incomplete.store(true, Ordering::Relaxed);
                return Vec::new();
            };
            let extract = || -> Result<Vec<SlotTemplateRow>, String> {
                let opened = open_esf_buffer(&candidate.buffer).map_err(|e| e.0)?;
                let inner: &[u8] = opened.as_deref().unwrap_or(&candidate.buffer);
                let doc = Doc::parse(inner).map_err(|e| e.0)?;
                Ok(map_extract::startpos_region_slot_templates(inner, &doc, &candidate.campaign_name)
                    .map_err(|e| e.0)?
                    .into_iter()
                    .map(|r| SlotTemplateRow { campaign: r.campaign, region: r.region, slot_template: r.slot_template, slot_type: r.slot_type })
                    .collect())
            };
            match extract() {
                Ok(rows) => rows,
                Err(message) => {
                    sources_incomplete.store(true, Ordering::Relaxed);
                    log::warn!("Could not extract startpos slot templates from {}: {message}", candidate.candidate.file_name);
                    Vec::new()
                }
            }
        })
        .collect();
    let rows: Arc<Vec<SlotTemplateRow>> = Arc::new(per_campaign.into_iter().flatten().collect());
    memory_cache().lock().expect("slot template cache").insert(memory_slot(args), (signature.clone(), rows.clone()));
    if let (Some(path), false) = (args.cache_path, sources_incomplete.load(Ordering::Relaxed)) {
        write_slot_cache(path, &signature, &rows);
    }
    SlotTemplates { rows, signature, source: SlotSource::Built }
}
