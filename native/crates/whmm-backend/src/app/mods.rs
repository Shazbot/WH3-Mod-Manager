//! Builds the `Mod` objects of the mod list (`getDataMod`, `getContentModInFolder`,
//! `getCustomMod`, `getModsWith`). The folder listing itself is `mod_scan`; this adds the thumbnails, the Workshop
//! subscription times and the fields of a `Mod`. Every function here blocks on the file system: call it from a blocking
//! thread.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use whmm_core::json::{Json, JsonObject};

use super::game_manifests::fallback_vanilla_pack_names;
use super::scan::pack_path_key;
use crate::mod_scan::{scan_mods, ModScanArgs, ModScanCustomFolder, ModScanKind, ModScanRecord};

/// What a scan lists: the game's folders as they were when it started.
#[derive(Debug, Clone)]
pub(crate) struct ScanSource {
    pub game: String,
    pub game_path: String,
    pub data_folder: String,
    pub content_folder: String,
    /// `(id, path)` in configured order, an Epic game's implicit mods folder first.
    pub custom_folders: Vec<(String, String)>,
    /// An Epic game: it has no content folder.
    pub epic: bool,
}

impl ScanSource {
    /// The shared readiness rule (`epic::folders_are_configured`).
    pub fn is_configured(&self) -> bool {
        !self.game_path.is_empty() && !self.data_folder.is_empty() && (self.epic || !self.content_folder.is_empty())
    }
}

#[derive(Default)]
pub(crate) struct BuiltMods {
    pub mods: Vec<JsonObject>,
    /// Every `.pack` name of the game's manifest.
    pub vanilla_pack_names: Vec<String>,
    /// Log lines (`ERROR: ...`) of the stats that failed.
    pub log: Vec<String>,
    /// Entries left out because their names cannot be represented (lossy full paths).
    pub skipped_names: Vec<String>,
}

/// A Workshop folder that has no pack but a `<handle>_legacy.bin` (Shogun 2): the caller makes the pack and asks again.
pub(crate) const LEGACY_BIN_SUFFIX: &str = "_legacy.bin";

fn linux_bit() -> &'static str {
    if cfg!(target_os = "linux") {
        "Z:"
    } else {
        ""
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Node's `path.join` for the paths a mod has: the platform separator, no doubled ones.
fn join(base: &str, name: &str) -> String {
    path_string(&Path::new(base).join(name))
}

struct PackStat {
    last_changed_local: Option<f64>,
    size: f64,
    is_symbolic_link: bool,
}

/// Node's `lstat` of a pack, unless the native scan already read plain values from it.
fn stat_pack(path: &str, record: Option<&ModScanRecord>, log: &mut Vec<String>) -> PackStat {
    if let Some(record) = record.filter(|record| !record.needs_node_stat) {
        return PackStat { last_changed_local: record.modified_ms, size: record.size.unwrap_or(-1.0), is_symbolic_link: false };
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => PackStat {
            last_changed_local: metadata.modified().ok().and_then(whmm_core::js::node_mtime_ms),
            size: metadata.len() as f64,
            is_symbolic_link: metadata.file_type().is_symlink(),
        },
        Err(error) => {
            log.push(format!("ERROR: {}", node_error(&error, "lstat", path)));
            PackStat { last_changed_local: None, size: -1.0, is_symbolic_link: false }
        }
    }
}

/// `Error: ENOENT: no such file or directory, lstat 'path'` as Node words it for the cases that happen.
fn node_error(error: &std::io::Error, call: &str, path: &str) -> String {
    let (code, text) = match error.kind() {
        std::io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("EPERM", "operation not permitted"),
        _ => ("EIO", "i/o error"),
    };
    format!("Error: {code}: {text}, {call} '{path}'")
}

fn num(value: Option<f64>) -> Option<Json> {
    value.map(Json::Num)
}

fn tags() -> Json {
    Json::Arr(vec![Json::from("mod")])
}

fn readable(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn replace_pack_extension(name: &str, extension: &str) -> String {
    match name.strip_suffix(".pack") {
        Some(stem) => format!("{stem}{extension}"),
        None => name.to_owned(),
    }
}

fn push_opt(object: &mut JsonObject, key: &str, value: Option<Json>) {
    if let Some(value) = value {
        object.insert(key, value);
    }
}

/// A data folder pack's own thumbnail (`<stem>.png` or `.jpg` in the data folder), or "".
fn data_thumbnail(data_folder: &str, file_name: &str) -> String {
    let png = join(data_folder, &replace_pack_extension(file_name, ".png"));
    let jpg = join(data_folder, &replace_pack_extension(file_name, ".jpg"));
    [png, jpg].into_iter().find(|candidate| readable(candidate)).unwrap_or_default()
}

/// A custom folder pack's thumbnail: `<stem>.png` or `.jpg` beside it, else any image there, or "".
fn custom_thumbnail(directory: &str, file_name: &str) -> String {
    let stem = match file_name.strip_suffix(".pack").or_else(|| file_name.strip_suffix(".PACK")) {
        Some(stem) => stem.to_owned(),
        None => file_name.to_owned(),
    };
    let base = join(directory, &stem);
    let own = [format!("{base}.png"), format!("{base}.jpg")].into_iter().find(|candidate| readable(candidate));
    if let Some(own) = own {
        return own;
    }
    let Ok(entries) = fs::read_dir(directory) else { return String::new() };
    let fallback = entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).find(|name| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".png") || lower.ends_with(".jpg")
    });
    fallback.map(|fallback| join(directory, &fallback)).unwrap_or_default()
}

/// `getDataMod`. The thumbnail is looked up next to the data folder's packs, also for `data/modding` packs.
pub(crate) fn data_mod(
    file_path: &str,
    data_folder: &str,
    is_modding: Option<bool>,
    record: Option<&ModScanRecord>,
    log: &mut Vec<String>,
) -> JsonObject {
    let path = Path::new(file_path);
    let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let stat = stat_pack(file_path, record, log);
    let thumbnail = data_thumbnail(data_folder, &file_name);
    let directory = path.parent().map(path_string).unwrap_or_default();
    let in_modding = path.parent().and_then(Path::file_name).is_some_and(|name| name == "modding");
    let mut mod_ = JsonObject::new();
    mod_.insert("humanName", "".into());
    mod_.insert("name", file_name.clone().into());
    mod_.insert("path", file_path.into());
    mod_.insert("modDirectory", format!("{}{directory}", linux_bit()).into());
    mod_.insert("imgPath", thumbnail.into());
    mod_.insert("workshopId", file_name.into());
    mod_.insert("isEnabled", false.into());
    mod_.insert("isInData", true.into());
    mod_.insert("isInModding", is_modding.map_or(in_modding, |forced| forced || in_modding).into());
    push_opt(&mut mod_, "lastChangedLocal", num(stat.last_changed_local));
    mod_.insert("author", "".into());
    mod_.insert("isDeleted", false.into());
    mod_.insert("isMovie", false.into());
    mod_.insert("size", Json::Num(stat.size));
    mod_.insert("isSymbolicLink", stat.is_symbolic_link.into());
    mod_.insert("tags", tags());
    mod_.insert("sourceId", "data".into());
    mod_.insert("sourceKind", "data".into());
    mod_
}

pub(crate) enum WorkshopOutcome {
    Mod(JsonObject),
    /// No pack and a `_legacy.bin`: make the pack first.
    NeedsLegacyPack { folder: String, bin: String },
    /// `Content folder <id> doesn't contain a pack!`
    NoPack,
}

/// `getContentModInFolder`.
pub(crate) fn workshop_mod(
    content_folder: &str,
    folder_name: &str,
    subscription_times: &HashMap<String, f64>,
    record: Option<&ModScanRecord>,
    log: &mut Vec<String>,
) -> WorkshopOutcome {
    let subfolder = join(content_folder, folder_name);
    let mut birth_time = record.and_then(|record| record.directory_birthtime_ms);
    if record.is_none_or(|record| record.directory_needs_node_stat) {
        match fs::metadata(&subfolder) {
            Ok(metadata) => birth_time = metadata.created().ok().and_then(whmm_core::js::node_mtime_ms),
            Err(error) => log.push(format!("ERROR: {}", node_error(&error, "stat", &subfolder))),
        }
    }
    let (pack_name, image_name) = match record {
        Some(record) => (Some(record.name.clone()), record.image_name.clone()),
        None => {
            let names: Vec<String> = match fs::read_dir(&subfolder) {
                Ok(entries) => entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect(),
                Err(_) => Vec::new(),
            };
            let pack = names.iter().find(|name| name.ends_with(".pack")).cloned();
            if pack.is_none() {
                if let Some(bin) = names.iter().find(|name| name.to_ascii_lowercase().ends_with(LEGACY_BIN_SUFFIX)) {
                    return WorkshopOutcome::NeedsLegacyPack { folder: subfolder, bin: bin.clone() };
                }
            }
            let image = names.iter().find(|name| name.ends_with(".png")).or_else(|| names.iter().find(|name| name.ends_with(".jpg"))).cloned();
            (pack, image)
        }
    };
    let Some(pack_name) = pack_name else { return WorkshopOutcome::NoPack };
    let pack_path = join(&subfolder, &pack_name);
    let stat = stat_pack(&pack_path, record, log);
    let img_path = image_name.map(|image| join(&subfolder, &image)).unwrap_or_default();
    let subscribed = subscription_times.get(folder_name).copied().or(birth_time).or(stat.last_changed_local);
    let mut mod_ = JsonObject::new();
    mod_.insert("author", "".into());
    mod_.insert("humanName", "".into());
    mod_.insert("name", pack_name.into());
    mod_.insert("path", pack_path.into());
    mod_.insert("modDirectory", subfolder.into());
    mod_.insert("imgPath", img_path.into());
    mod_.insert("workshopId", folder_name.into());
    mod_.insert("isEnabled", false.into());
    mod_.insert("isInData", false.into());
    push_opt(&mut mod_, "lastChangedLocal", num(stat.last_changed_local));
    mod_.insert("isDeleted", false.into());
    mod_.insert("isMovie", false.into());
    push_opt(&mut mod_, "subbedTime", num(subscribed));
    mod_.insert("size", Json::Num(stat.size));
    mod_.insert("isSymbolicLink", stat.is_symbolic_link.into());
    mod_.insert("tags", tags());
    mod_.insert("sourceId", "workshop".into());
    mod_.insert("sourceKind", "workshop".into());
    WorkshopOutcome::Mod(mod_)
}

/// `getCustomMod`.
pub(crate) fn custom_mod(file_path: &str, source_id: &str, record: Option<&ModScanRecord>, log: &mut Vec<String>) -> JsonObject {
    let path = Path::new(file_path);
    let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let directory = path.parent().map(path_string).unwrap_or_default();
    let stat = stat_pack(file_path, record, log);
    let img_path = custom_thumbnail(&directory, &file_name);
    let mut mod_ = JsonObject::new();
    mod_.insert("humanName", "".into());
    mod_.insert("name", file_name.clone().into());
    mod_.insert("path", file_path.into());
    mod_.insert("modDirectory", directory.into());
    mod_.insert("imgPath", img_path.into());
    mod_.insert("workshopId", file_name.into());
    mod_.insert("isEnabled", false.into());
    mod_.insert("isInData", false.into());
    mod_.insert("isInModding", false.into());
    push_opt(&mut mod_, "lastChangedLocal", num(stat.last_changed_local));
    mod_.insert("author", "".into());
    mod_.insert("isDeleted", false.into());
    mod_.insert("isMovie", false.into());
    mod_.insert("size", Json::Num(stat.size));
    mod_.insert("isSymbolicLink", stat.is_symbolic_link.into());
    mod_.insert("tags", tags());
    mod_.insert("sourceId", source_id.into());
    mod_.insert("sourceKind", "custom".into());
    mod_
}

pub(crate) fn scan_args(source: &ScanSource) -> ModScanArgs {
    let additions: &[&str] = match source.game.as_str() {
        "attila" => &["charlemagne.pack"],
        "rome2" => &["gaul.pack", "blood_rome2.pack", "punic.pack"],
        _ => &[],
    };
    ModScanArgs {
        game_path: source.game_path.clone(),
        data_path: source.data_folder.clone(),
        modding_path: join(&source.data_folder, "modding"),
        content_path: source.content_folder.clone(),
        custom_folders: source.custom_folders.iter().map(|(id, path)| ModScanCustomFolder { id: id.clone(), path: path.clone() }).collect(),
        fallback_vanilla_pack_names: fallback_vanilla_pack_names(&source.game).iter().map(|name| (*name).to_owned()).collect(),
        manifest_additions: additions.iter().map(|name| (*name).to_owned()).collect(),
    }
}

/// Workshop folders whose pack has to be made from a `_legacy.bin` before they list.
pub(crate) struct LegacyFolder {
    pub workshop_id: String,
    pub folder: String,
    pub bin: String,
}

/// The folders of the scan's fallback records that hold only a legacy bin.
pub(crate) fn legacy_folders(source: &ScanSource, records: &[ModScanRecord]) -> Vec<LegacyFolder> {
    let mut found = Vec::new();
    for record in records.iter().filter(|record| record.kind == ModScanKind::WorkshopFallback) {
        let Some(id) = record.source_key.as_deref() else { continue };
        let mut sink = Vec::new();
        if let WorkshopOutcome::NeedsLegacyPack { folder, bin } = workshop_mod(&source.content_folder, id, &HashMap::new(), None, &mut sink) {
            found.push(LegacyFolder { workshop_id: id.to_owned(), folder, bin });
        }
    }
    found
}

/// `getModsWith`'s listing, the TypeScript order: modding packs, data packs, Workshop folders, each custom folder.
pub(crate) fn build_all(source: &ScanSource, subscription_times: &HashMap<String, f64>, records: Option<Vec<ModScanRecord>>) -> Result<BuiltMods, String> {
    let args = scan_args(source);
    let (vanilla, records, skipped_names) = match records {
        Some(records) => (Vec::new(), records, Vec::new()),
        None => {
            let result = scan_mods(&args).map_err(|error| error.message)?;
            (result.vanilla_pack_names, result.records, result.skipped_names)
        }
    };
    let mut built = BuiltMods { vanilla_pack_names: vanilla, skipped_names, ..Default::default() };
    let modding = args.modding_path.clone();
    for record in &records {
        match record.kind {
            ModScanKind::Data => {
                let folder = if record.is_modding { &modding } else { &source.data_folder };
                let mod_ = data_mod(&join(folder, &record.name), &source.data_folder, record.is_modding.then_some(true), Some(record), &mut built.log);
                built.mods.push(mod_);
            }
            ModScanKind::Custom => {
                let Some((id, folder)) = record.folder_index.and_then(|index| source.custom_folders.get(index as usize)) else { continue };
                let mut path = PathBuf::from(folder);
                if let Some(parent) = &record.parent_name {
                    path.extend(parent.split('/'));
                }
                path.push(&record.name);
                built.mods.push(custom_mod(&path_string(&path), id, Some(record), &mut built.log));
            }
            ModScanKind::Workshop | ModScanKind::WorkshopFallback => {
                let Some(id) = record.source_key.as_deref() else { continue };
                if let WorkshopOutcome::Mod(mod_) = workshop_mod(&source.content_folder, id, subscription_times, (record.kind == ModScanKind::Workshop).then_some(record), &mut built.log) {
                    built.mods.push(mod_);
                }
            }
        }
    }
    share_thumbnails(&mut built.mods);
    Ok(built)
}

/// "If a mod in data is missing a thumbnail, use the content mod's thumbnail."
fn share_thumbnails(mods: &mut [JsonObject]) {
    let text = |mod_: &JsonObject, key: &str| mod_.get(key).and_then(Json::as_str).unwrap_or_default().to_owned();
    let flag = |mod_: &JsonObject, key: &str| matches!(mod_.get(key), Some(Json::Bool(true)));
    let content: HashMap<String, String> = {
        let mut map = HashMap::new();
        for mod_ in mods.iter().filter(|mod_| !flag(mod_, "isInData")) {
            map.entry(text(mod_, "name")).or_insert_with(|| text(mod_, "imgPath"));
        }
        map
    };
    for mod_ in mods.iter_mut().filter(|mod_| flag(mod_, "isInData") && text(mod_, "imgPath").is_empty()) {
        // `find` takes the first content mod of that name, even one without a thumbnail.
        if let Some(img) = content.get(&text(mod_, "name")).filter(|img| !img.is_empty()) {
            mod_.insert("imgPath", Json::from(img.as_str()));
        }
    }
}

/// A listed mod's thumbnail as it is now.
pub(crate) struct ThumbnailUpdate {
    /// The pack.
    pub path: String,
    pub img_path: String,
    /// The image's modification time in ms; 0 without one.
    pub img_version: f64,
    /// The image is one of the files that changed.
    pub touched: bool,
}

/// The thumbnails, by the scan's rules, of the listed mods that could use one of the `touched` image files: data packs
/// (also in `data/modding`) named like an image in the data folder, custom folder packs beside one, and data packs
/// sharing the name of such a custom mod.
pub(crate) fn thumbnail_updates(data_folder: &str, mut mods: Vec<JsonObject>, touched: &[String]) -> Vec<ThumbnailUpdate> {
    let text = |mod_: &JsonObject, key: &str| mod_.get(key).and_then(Json::as_str).unwrap_or_default().to_owned();
    let flag = |mod_: &JsonObject, key: &str| matches!(mod_.get(key), Some(Json::Bool(true)));
    let parent = |path: &str| Path::new(path).parent().map(|parent| pack_path_key(&parent.to_string_lossy()));
    let stem = |path: &str| Path::new(path).file_stem().map(|stem| stem.to_string_lossy().to_lowercase());

    let data = parent(&join(data_folder, "x"));
    let data_stems: HashSet<_> = touched.iter().filter(|image| parent(image) == data).filter_map(|image| stem(image)).collect();
    let directories: HashSet<_> = touched.iter().filter_map(|image| parent(image)).collect();
    let touched: HashSet<_> = touched.iter().map(|image| pack_path_key(image)).collect();

    let mut affected = vec![false; mods.len()];
    let mut custom_names = HashSet::new();
    for (mod_, affected) in mods.iter_mut().zip(&mut affected) {
        let path = text(mod_, "path");
        if text(mod_, "sourceKind") != "custom" || !parent(&path).is_some_and(|directory| directories.contains(&directory)) {
            continue;
        }
        let directory = Path::new(&path).parent().map(path_string).unwrap_or_default();
        let name = text(mod_, "name");
        mod_.insert("imgPath", custom_thumbnail(&directory, &name).into());
        custom_names.insert(name);
        *affected = true;
    }
    for (mod_, affected) in mods.iter_mut().zip(&mut affected) {
        let name = text(mod_, "name");
        if flag(mod_, "isInData") && (custom_names.contains(&name) || stem(&name).is_some_and(|stem| data_stems.contains(&stem))) {
            mod_.insert("imgPath", data_thumbnail(data_folder, &name).into());
            *affected = true;
        }
    }
    share_thumbnails(&mut mods);

    mods.iter()
        .zip(affected)
        .filter(|(mod_, affected)| *affected && !flag(mod_, "isDeleted"))
        .map(|(mod_, _)| {
            let img_path = text(mod_, "imgPath");
            let modified = (!img_path.is_empty()).then(|| fs::metadata(&img_path).and_then(|metadata| metadata.modified()).ok()).flatten();
            ThumbnailUpdate {
                path: text(mod_, "path"),
                touched: !img_path.is_empty() && touched.contains(&pack_path_key(&img_path)),
                img_version: modified.and_then(whmm_core::js::node_mtime_ms).unwrap_or(0.0),
                img_path,
            }
        })
        .collect()
}

/// The thumbnails the asset protocol may serve: every `imgPath` of the mods listed.
pub(crate) fn thumbnail_paths(mods: &[JsonObject]) -> HashSet<String> {
    mods.iter().filter_map(|mod_| mod_.get("imgPath").and_then(Json::as_str)).filter(|path| !path.is_empty()).map(str::to_owned).collect()
}

/// A path inside a folder (not the folder itself), as the watcher handlers' `isPathInsideFolder`.
pub(crate) fn is_inside(path: &str, folder: &str) -> bool {
    let relative = Path::new(path).strip_prefix(folder);
    relative.is_ok_and(|relative| !relative.as_os_str().is_empty())
}

/// `getMod` of the watcher handlers: which kind of mod a pack path is, by the folder it is in.
pub(crate) fn build_one(source: &ScanSource, path: &str, subscription_times: &HashMap<String, f64>, log: &mut Vec<String>) -> Result<Option<JsonObject>, String> {
    if !source.data_folder.is_empty() && is_inside(path, &source.data_folder) {
        return Ok(Some(data_mod(path, &source.data_folder, None, None, log)));
    }
    if let Some((id, _)) = source.custom_folders.iter().find(|(_, folder)| is_inside(path, folder)) {
        return Ok(Some(custom_mod(path, id, None, log)));
    }
    if !source.content_folder.is_empty() && is_inside(path, &source.content_folder) {
        let folder_name = Path::new(path).parent().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        return match workshop_mod(&source.content_folder, &folder_name, subscription_times, None, log) {
            WorkshopOutcome::Mod(mod_) => Ok(Some(mod_)),
            WorkshopOutcome::NoPack | WorkshopOutcome::NeedsLegacyPack { .. } => Err(format!("Content folder {folder_name} doesn't contain a pack!")),
        };
    }
    Ok(Some(data_mod(path, &source.data_folder, None, None, log)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-mods-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn source(root: &Path) -> ScanSource {
        let data = root.join("game").join("data");
        fs::create_dir_all(data.join("modding")).unwrap();
        fs::create_dir_all(root.join("content")).unwrap();
        ScanSource {
            game: "wh3".into(),
            game_path: path_string(&root.join("game")),
            data_folder: path_string(&data),
            content_folder: path_string(&root.join("content")),
            custom_folders: vec![],
            epic: false,
        }
    }

    fn text(mod_: &JsonObject, key: &str) -> String {
        mod_.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
    }

    #[test]
    fn data_mod_takes_the_content_mods_thumbnail_and_looks_for_its_own_next_to_data() {
        let root = temp("thumb");
        let source = source(&root);
        fs::write(Path::new(&source.data_folder).join("a.pack"), b"x").unwrap();
        fs::write(Path::new(&source.data_folder).join("modding").join("b.pack"), b"x").unwrap();
        // b.pack's own image is looked up in data, not in modding.
        fs::write(Path::new(&source.data_folder).join("b.png"), b"x").unwrap();
        let workshop = Path::new(&source.content_folder).join("123");
        fs::create_dir_all(&workshop).unwrap();
        fs::write(workshop.join("a.pack"), b"x").unwrap();
        fs::write(workshop.join("thumb.png"), b"x").unwrap();
        let built = build_all(&source, &HashMap::from([("123".to_owned(), 5000.0)]), None).unwrap();
        let by_path = |suffix: &str| built.mods.iter().find(|mod_| text(mod_, "path").ends_with(suffix)).unwrap();
        assert!(text(by_path("a.pack"), "imgPath").ends_with("thumb.png"), "{:?}", built.mods);
        assert!(text(by_path("b.pack"), "imgPath").ends_with("b.png"));
        assert_eq!(by_path("b.pack").get("isInModding"), Some(&Json::Bool(true)));
        let workshop_mod = built.mods.iter().find(|mod_| text(mod_, "workshopId") == "123").unwrap();
        assert_eq!(workshop_mod.get("subbedTime"), Some(&Json::Num(5000.0)));
        assert_eq!(text(workshop_mod, "sourceKind"), "workshop");
        assert_eq!(built.mods.len(), 3);
    }

    #[test]
    fn a_workshop_folder_without_a_pack_is_left_out_and_a_legacy_bin_is_reported() {
        let root = temp("legacy");
        let source = source(&root);
        let empty = Path::new(&source.content_folder).join("1");
        let legacy = Path::new(&source.content_folder).join("2");
        fs::create_dir_all(&empty).unwrap();
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("abc_legacy.bin"), b"x").unwrap();
        let built = build_all(&source, &HashMap::new(), None).unwrap();
        assert!(built.mods.is_empty());
        let args = scan_args(&source);
        let records = scan_mods(&args).unwrap().records;
        let folders = legacy_folders(&source, &records);
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].workshop_id, "2");
        assert_eq!(folders[0].bin, "abc_legacy.bin");
    }

    #[test]
    fn custom_mods_use_their_own_image_then_any_image_beside_them() {
        let root = temp("custom");
        let mut source = source(&root);
        let custom = root.join("custom");
        fs::create_dir_all(&custom).unwrap();
        fs::write(custom.join("m.pack"), b"x").unwrap();
        fs::write(custom.join("z.jpg"), b"x").unwrap();
        source.custom_folders = vec![("c1".into(), path_string(&custom))];
        let built = build_all(&source, &HashMap::new(), None).unwrap();
        let custom_mod = built.mods.iter().find(|mod_| text(mod_, "sourceKind") == "custom").unwrap();
        assert_eq!(text(custom_mod, "sourceId"), "c1");
        assert!(text(custom_mod, "imgPath").ends_with("z.jpg"));
        assert_eq!(thumbnail_paths(&built.mods).len(), 1);
    }

    #[test]
    fn a_pack_path_is_built_by_the_folder_it_is_in() {
        let root = temp("one");
        let source = source(&root);
        let workshop = Path::new(&source.content_folder).join("77");
        fs::create_dir_all(&workshop).unwrap();
        fs::write(workshop.join("w.pack"), b"x").unwrap();
        let mut log = Vec::new();
        let mod_ = build_one(&source, &path_string(&workshop.join("w.pack")), &HashMap::new(), &mut log).unwrap().unwrap();
        assert_eq!(text(&mod_, "workshopId"), "77");
        assert!(build_one(&source, &path_string(&workshop.join("none.pack")), &HashMap::new(), &mut log).is_ok());
    }
}
