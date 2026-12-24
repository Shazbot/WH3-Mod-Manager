//! The app config (`config.json`) as a JS-faithful ordered JSON value (`whmm_core::json::Json`): migration to version
//! 3, defaults, the merge of a renderer payload into the stored config and the flat shape the renderer receives. The
//! stored text is `JSON.stringify` of that value, so key order and number formatting are the TypeScript ones; the
//! goldens in `tests/fixtures/config` were produced by the TypeScript implementation this replaces.
use std::collections::HashSet;

use whmm_core::json::{Json, JsonObject};

use super::games::{GAMES, VANILLA_PACK_NAMES};

pub const CONFIG_VERSION: f64 = 3.0;
/// `SortingType.Ordered` (`utility/modRowSorting.tsx`).
const SORTING_TYPE_ORDERED: f64 = 8.0;
pub const MAX_RECENT_PACKS: usize = 20;

fn object(entries: Vec<(&str, Json)>) -> JsonObject {
    entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}

fn strings(values: &[&str]) -> Json {
    Json::Arr(values.iter().map(|value| Json::from(*value)).collect())
}

fn is_nullish(value: Option<&Json>) -> bool {
    matches!(value, None | Some(Json::Null))
}

fn finite(value: Option<&Json>) -> Option<f64> {
    match value {
        Some(Json::Num(number)) if number.is_finite() => Some(*number),
        _ => None,
    }
}

pub fn empty_game_config() -> Json {
    Json::Obj(object(vec![
        ("currentPreset", Json::Obj(object(vec![("name", "".into()), ("mods", Json::Arr(vec![])), ("version", 2.0.into())]))),
        ("presets", Json::Arr(vec![])),
        ("modUserData", Json::Obj(JsonObject::new())),
        ("loadOrderRules", Json::Arr(vec![])),
        ("disabledModLoadOrderRules", Json::Arr(vec![])),
        ("loadOrderRuleDisabledPacks", Json::Arr(vec![])),
    ]))
}

fn default_mod_source_order() -> Json {
    strings(&["data", "workshop"])
}

pub fn empty_game_folder_paths() -> JsonObject {
    object(vec![("customModFolders", Json::Arr(vec![])), ("modSourceOrder", default_mod_source_order())])
}

/// `{ ...emptyGameFolderPaths(), ...existing }` (the three path keys are `undefined` by default, i.e. absent).
fn folder_paths_with_defaults(existing: Option<&Json>) -> Json {
    let existing = existing.and_then(Json::as_obj);
    let get = |key: &str| existing.and_then(|object| object.get(key));
    let mut out = JsonObject::new();
    for key in ["gamePath", "dataFolder", "contentFolder"] {
        if let Some(value) = get(key) {
            out.insert(key, value.clone());
        }
    }
    out.insert("customModFolders", get("customModFolders").cloned().unwrap_or_else(|| Json::Arr(vec![])));
    out.insert("modSourceOrder", get("modSourceOrder").cloned().unwrap_or_else(default_mod_source_order));
    if let Some(existing) = existing {
        for (key, value) in existing.iter() {
            if !out.contains_key(key) {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    Json::Obj(out)
}

/// `{ ...emptyGameConfig(), ...existing }`.
fn game_config_with_defaults(existing: Option<&Json>) -> Json {
    let existing = existing.and_then(Json::as_obj);
    let Json::Obj(defaults) = empty_game_config() else { unreachable!() };
    let mut out = JsonObject::new();
    for (key, default) in defaults.iter() {
        out.insert(key.clone(), existing.and_then(|object| object.get(key)).cloned().unwrap_or_else(|| default.clone()));
    }
    if let Some(existing) = existing {
        for (key, value) in existing.iter() {
            if !out.contains_key(key) {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    Json::Obj(out)
}

fn empty_by_game(make: impl Fn() -> Json) -> JsonObject {
    GAMES.iter().map(|game| (game.id.to_owned(), make())).collect()
}

/// JS `String.prototype.trim` (whitespace plus U+FEFF, without U+0085).
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

fn pack_file_name(pack_path: &str) -> String {
    pack_path.replace('\\', "/").rsplit('/').next().unwrap_or(pack_path).to_owned()
}

fn is_vanilla_pack_path(pack_path: &str, vanilla: &[String]) -> bool {
    let name = pack_file_name(pack_path).to_lowercase();
    vanilla.iter().any(|vanilla_name| vanilla_name.to_lowercase() == name)
}

/// `sanitizeRecentPackPaths`: trims, drops memory packs and vanilla packs, de-duplicates (path spelling and slash
/// direction are case-insensitive) and keeps the first 20.
pub fn sanitize_recent_pack_paths(pack_paths: &[Json], vanilla: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in pack_paths {
        let Json::Str(text) = value else { continue };
        let pack_path = js_trim(text);
        if pack_path.is_empty() || pack_path.to_lowercase().starts_with("memory://") || is_vanilla_pack_path(pack_path, vanilla) {
            continue;
        }
        if !seen.insert(pack_path.replace('/', "\\").to_lowercase()) {
            continue;
        }
        result.push(pack_path.to_owned());
        if result.len() == MAX_RECENT_PACKS {
            break;
        }
    }
    result
}

pub fn vanilla_pack_names() -> Vec<String> {
    VANILLA_PACK_NAMES.iter().map(|name| (*name).to_owned()).collect()
}

fn strings_to_json(values: &[String]) -> Json {
    Json::Arr(values.iter().map(|value| Json::from(value.as_str())).collect())
}

fn json_strings(value: Option<&Json>) -> Vec<Json> {
    value.and_then(Json::as_arr).cloned().unwrap_or_default()
}

/// `normalizeWorkshopOptimizerOptions`.
fn normalize_workshop_optimizer_options(value: Option<&Json>) -> Json {
    const BOOLS: [(&str, bool); 17] = [
        ("mergeCompatibleMeshes", true),
        ("shareAtlasesAcrossVmds", true),
        ("optimizeGeometry", true),
        ("atlasAllVmds", false),
        ("scoreAllGameUnits", false),
        ("lodAwareAtlasPlanning", true),
        ("crossRigidOnly", false),
        ("crossRigidMerges", true),
        ("buildAtlases", false),
        ("downscaleTextures", true),
        ("sharedTextureRepack", true),
        ("compactTextures", true),
        ("dropUnreadAlpha", true),
        ("remakeEditorLods", true),
        ("pruneDeadFiles", true),
        ("switchOpaqueAlphaShaders", true),
        ("reportDiagnostics", false),
    ];
    let source = value.and_then(Json::as_obj);
    let candidate = |key: &str| source.and_then(|object| object.get(key));
    let mut out = JsonObject::new();
    for (index, (key, default)) in BOOLS.iter().enumerate() {
        out.insert(*key, if let Some(Json::Bool(flag)) = candidate(key) { Json::Bool(*flag) } else { Json::Bool(*default) });
        // armyScope / siblingScope sit in the default object after these booleans, in this order.
        if index == 16 {
            let army = match candidate("armyScope") {
                Some(Json::Str(text)) if text == "subculture" || text == "culture" => text.clone(),
                _ => "subculture".to_owned(),
            };
            out.insert("armyScope", army.into());
            let sibling = match candidate("siblingScope") {
                Some(Json::Str(text)) if text == "model" || text == "pack" => text.clone(),
                _ => "model".to_owned(),
            };
            out.insert("siblingScope", sibling.into());
        }
    }
    Json::Obj(out)
}

fn clamp_or(value: Option<&Json>, min: f64, max: f64, default: f64) -> Json {
    match finite(value) {
        Some(number) => Json::Num(number.max(min).min(max)),
        None => Json::Num(default),
    }
}

fn string_in(value: Option<&Json>, allowed: &[&str]) -> Option<String> {
    match value {
        Some(Json::Str(text)) if allowed.contains(&text.as_str()) => Some(text.clone()),
        _ => None,
    }
}

fn truthy(value: Option<&Json>) -> bool {
    value.is_some_and(Json::is_truthy)
}

/// `withDefaults`: fills every missing or invalid setting and stamps the version.
fn with_defaults(mut config: JsonObject) -> JsonObject {
    let mut folder_paths = match config.get("gameFolderPaths") {
        Some(Json::Obj(existing)) => existing.clone(),
        _ => empty_by_game(|| Json::Obj(empty_game_folder_paths())),
    };
    let mut games = match config.get("games") {
        Some(Json::Obj(existing)) => existing.clone(),
        _ => empty_by_game(empty_game_config),
    };
    for game in GAMES {
        let paths = folder_paths_with_defaults(folder_paths.get(game.id));
        folder_paths.insert(game.id, paths);
        let game_config = game_config_with_defaults(games.get(game.id));
        games.insert(game.id, game_config);
    }

    let staging_mode = string_in(config.get("workshopModStagingMode"), &["copy", "symlink"]).unwrap_or_else(|| "disabled".to_owned());
    let recent = sanitize_recent_pack_paths(&json_strings(config.get("recentPackPaths")), &vanilla_pack_names());
    let is_copy = staging_mode == "copy";
    let is_enabled = staging_mode != "disabled";

    let original = config.clone();
    let get = |key: &str| original.get(key);
    let nullish_or = |key: &str, default: Json| -> Json {
        match get(key) {
            Some(value) if !matches!(value, Json::Null) => value.clone(),
            _ => default,
        }
    };
    let unit_viewer_mode = if matches!(get("unitViewerMode"), Some(Json::Str(mode)) if mode == "compare") { "compare" } else { "visualize" };
    let mod_list_width = string_in(get("modListWidth"), &["default", "wide", "full"]).unwrap_or_else(|| "default".into());
    let orientation = string_in(get("visualsSplitOrientation"), &["columns", "rows"]);
    let mut set = |key: &str, value: Json| {
        config.insert(key, value);
    };

    set("configVersion", Json::Num(CONFIG_VERSION));
    set("gameFolderPaths", Json::Obj(folder_paths));
    set("games", Json::Obj(games));
    set("alwaysEnabledModNames", nullish_or("alwaysEnabledModNames", Json::Arr(vec![])));
    set("hiddenModNames", nullish_or("hiddenModNames", Json::Arr(vec![])));
    set("ignoredMissingReqModNames", nullish_or("ignoredMissingReqModNames", Json::Arr(vec![])));
    set("categories", nullish_or("categories", Json::Arr(vec![])));
    set("categoryColors", nullish_or("categoryColors", Json::Obj(JsonObject::new())));
    set("packDataOverwrites", nullish_or("packDataOverwrites", Json::Obj(JsonObject::new())));
    set("userFlowOptions", nullish_or("userFlowOptions", Json::Obj(JsonObject::new())));
    set("nodeEditorFavorites", nullish_or("nodeEditorFavorites", Json::Arr(vec![])));
    set("hiddenMainWindowTabs", nullish_or("hiddenMainWindowTabs", Json::Arr(vec![])));
    set("isVisualsSortByCultureEnabled", nullish_or("isVisualsSortByCultureEnabled", true.into()));
    set("isVisualsHideDuplicatesEnabled", nullish_or("isVisualsHideDuplicatesEnabled", true.into()));
    set("isCompatHidingSameSizeFiles", nullish_or("isCompatHidingSameSizeFiles", true.into()));
    set("isCompatShowingOnlyRemovedListeners", nullish_or("isCompatShowingOnlyRemovedListeners", true.into()));
    // An invalid orientation becomes `undefined`: the property stays out of the JSON (removed after the loop below).
    if let Some(orientation) = &orientation {
        set("visualsSplitOrientation", orientation.as_str().into());
    }
    set("visualsSplitRatio", clamp_or(get("visualsSplitRatio"), 0.15, 0.85, 0.5));
    set("visualsTreeSplitRatio", clamp_or(get("visualsTreeSplitRatio"), 0.15, 0.85, 0.7));
    set("unitViewerMode", unit_viewer_mode.into());
    set("unitViewerShowWireframe", nullish_or("unitViewerShowWireframe", true.into()));
    set("unitViewerUnsyncedAnimations", nullish_or("unitViewerUnsyncedAnimations", true.into()));
    set("unitViewerShowUnitCard", nullish_or("unitViewerShowUnitCard", true.into()));
    set("moddersPrefix", nullish_or("moddersPrefix", "".into()));
    set("canDisableAlwaysEnabledMods", nullish_or("canDisableAlwaysEnabledMods", false.into()));
    set("isRigidModelV2CompressionEnabled", nullish_or("isRigidModelV2CompressionEnabled", true.into()));
    set("compressModsOnUpload", nullish_or("compressModsOnUpload", true.into()));
    set("workshopModStagingMode", staging_mode.as_str().into());
    set("buildingsZoom", clamp_or(get("buildingsZoom"), 0.5, 2.5, 1.0));
    set("modListWidth", mod_list_width.as_str().into());
    set("compressWorkshopModsOnStart", Json::Bool(is_copy && truthy(get("compressWorkshopModsOnStart"))));
    set("optimizeWorkshopModsOnStart", Json::Bool(is_copy && truthy(get("optimizeWorkshopModsOnStart"))));
    set("workshopOptimizerOptions", normalize_workshop_optimizer_options(get("workshopOptimizerOptions")));
    set("cleanUpWorkshopModStagingAfterGameExit", Json::Bool(is_enabled && truthy(get("cleanUpWorkshopModStagingAfterGameExit"))));
    set("modRowsSortingType", nullish_or("modRowsSortingType", SORTING_TYPE_ORDERED.into()));
    set("enabledModsPaneSortingType", nullish_or("enabledModsPaneSortingType", SORTING_TYPE_ORDERED.into()));
    set("currentGame", nullish_or("currentGame", "wh3".into()));
    set("hideRepeatedKeyPrefixes", nullish_or("hideRepeatedKeyPrefixes", true.into()));
    set("isGroupingSkillSetsByCulture", nullish_or("isGroupingSkillSetsByCulture", true.into()));
    set("recentPackPaths", strings_to_json(&recent));
    if orientation.is_none() {
        config.remove("visualsSplitOrientation");
    }
    config
}

// ---- Legacy (before version 3) -------------------------------------------------------------------------------------

fn compare_mod_names(first: &str, second: &str) -> std::cmp::Ordering {
    first.encode_utf16().cmp(second.encode_utf16())
}

pub(crate) fn mod_name(value: &Json) -> String {
    value.get("name").map(Json::to_js_string).unwrap_or_default()
}

fn has_name(value: &Json) -> bool {
    value.as_obj().is_some() && !is_nullish(value.get("name"))
}

fn load_order(value: &Json) -> Option<f64> {
    match value.get("loadOrder") {
        None | Some(Json::Null) => None,
        Some(Json::Num(number)) => Some(*number),
        Some(_) => Some(f64::NAN),
    }
}

/// `sortByNameAndLoadOrder` with no load order rules in force (nothing is loaded when a config is migrated).
pub(crate) fn sort_by_name_and_load_order(mods: Vec<Json>) -> Vec<Json> {
    sort_by_name_and_load_order_with(mods, &|sorted| sorted)
}

/// `sortByNameAndLoadOrder`: the name sort, `refine` (the load order rules, `getModsSortedByNameAndRules`), then the
/// pinned `loadOrder` mods spliced in. Pins are untouched by the rules.
pub(crate) fn sort_by_name_and_load_order_with(mods: Vec<Json>, refine: &dyn Fn(Vec<Json>) -> Vec<Json>) -> Vec<Json> {
    let mut sorted = mods;
    sorted.sort_by(|first, second| compare_mod_names(&mod_name(first), &mod_name(second)));
    let sorted = refine(sorted);
    let mut ordered: Vec<usize> = (0..sorted.len()).filter(|index| load_order(&sorted[*index]).is_some()).collect();
    if ordered.is_empty() {
        return sorted;
    }
    ordered.sort_by(|a, b| load_order(&sorted[*a]).partial_cmp(&load_order(&sorted[*b])).unwrap_or(std::cmp::Ordering::Equal));
    let ordered_set: HashSet<usize> = ordered.iter().copied().collect();
    let unordered: Vec<usize> = (0..sorted.len()).filter(|index| !ordered_set.contains(index)).collect();
    let (mut new_order, mut unordered_index, mut ordered_index) = (Vec::new(), 0usize, 0usize);
    while new_order.len() < sorted.len() {
        while ordered_index < ordered.len() && load_order(&sorted[ordered[ordered_index]]).unwrap_or(f64::NAN) <= new_order.len() as f64 {
            new_order.push(ordered[ordered_index]);
            ordered_index += 1;
        }
        if new_order.len() >= sorted.len() {
            break;
        }
        if unordered_index < unordered.len() {
            new_order.push(unordered[unordered_index]);
            unordered_index += 1;
            continue;
        }
        if ordered_index >= ordered.len() {
            break;
        }
        new_order.push(ordered[ordered_index]);
        ordered_index += 1;
    }
    new_order.into_iter().map(|index| sorted[index].clone()).collect()
}

fn to_preset_entries(mods: &[Json], enabled_only: bool) -> Json {
    let mut entries = Vec::new();
    for item in mods {
        let enabled = truthy(item.get("isEnabled"));
        if enabled_only && !enabled {
            continue;
        }
        let mut entry = JsonObject::new();
        entry.insert("name", item.get("name").cloned().unwrap_or(Json::Null));
        if !enabled_only && !enabled {
            entry.insert("isEnabled", false.into());
        }
        if let Some(order) = item.get("loadOrder") {
            if !matches!(order, Json::Null) {
                entry.insert("loadOrder", order.clone());
            }
        }
        entries.push(Json::Obj(entry));
    }
    Json::Arr(entries)
}

fn legacy_preset_to_saved_preset(preset: &Json, is_snapshot: bool) -> Json {
    let mods: Vec<Json> = json_strings(preset.get("mods")).into_iter().filter(has_name).collect();
    let ordered = if is_nullish(preset.get("version")) { sort_by_name_and_load_order(mods) } else { mods };
    Json::Obj(object(vec![
        ("name", preset.get("name").cloned().unwrap_or(Json::Null)),
        ("mods", to_preset_entries(&ordered, !is_snapshot)),
        ("version", 2.0.into()),
    ]))
}

fn is_snapshot_preset(name: &str) -> bool {
    name == "On App Start" || name == "On Last Game Launch"
}

fn add_mod_user_data(user_data: &mut JsonObject, mods: Option<&Json>) {
    for item in json_strings(mods) {
        if !has_name(&item) {
            continue;
        }
        let name = mod_name(&item);
        if user_data.contains_key(&name) {
            continue;
        }
        let mut data = JsonObject::new();
        if item.get("categories").and_then(Json::as_arr).is_some_and(|list| !list.is_empty()) {
            data.insert("categories", item.get("categories").cloned().unwrap_or(Json::Null));
        }
        if truthy(item.get("humanName")) {
            data.insert("humanName", item.get("humanName").cloned().unwrap_or(Json::Null));
        }
        if truthy(item.get("author")) {
            data.insert("author", item.get("author").cloned().unwrap_or(Json::Null));
        }
        if item.get("reqModIdToName").and_then(Json::as_arr).is_some_and(|list| !list.is_empty()) {
            data.insert("reqModIdToName", item.get("reqModIdToName").cloned().unwrap_or(Json::Null));
        }
        if !data.is_empty() {
            user_data.insert(name, Json::Obj(data));
        }
    }
}

fn migrate_game(legacy: &JsonObject, game: &str) -> Json {
    let current = legacy.get("gameToCurrentPreset").and_then(|map| map.get(game)).filter(|value| !matches!(value, Json::Null));
    let presets: Vec<Json> = legacy.get("gameToPresets").and_then(|map| map.get(game)).and_then(Json::as_arr).cloned().unwrap_or_default();
    let mut user_data = JsonObject::new();
    add_mod_user_data(&mut user_data, current.and_then(|preset| preset.get("mods")));
    for preset in &presets {
        add_mod_user_data(&mut user_data, preset.get("mods"));
    }
    let Json::Obj(empty) = empty_game_config() else { unreachable!() };
    Json::Obj(object(vec![
        (
            "currentPreset",
            current.map(|preset| legacy_preset_to_saved_preset(preset, true)).unwrap_or_else(|| empty.get("currentPreset").cloned().unwrap_or(Json::Null)),
        ),
        (
            "presets",
            Json::Arr(
                presets
                    .iter()
                    .filter(|preset| has_name_field(preset))
                    .map(|preset| legacy_preset_to_saved_preset(preset, is_snapshot_preset(&mod_name(preset))))
                    .collect(),
            ),
        ),
        ("modUserData", Json::Obj(user_data)),
        ("loadOrderRules", Json::Arr(vec![])),
        ("disabledModLoadOrderRules", Json::Arr(vec![])),
        ("loadOrderRuleDisabledPacks", Json::Arr(vec![])),
    ]))
}

fn has_name_field(preset: &Json) -> bool {
    preset.as_obj().is_some() && !is_nullish(preset.get("name"))
}

fn unique_names(mods: Option<&Json>) -> Json {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for item in json_strings(mods) {
        if !has_name(&item) {
            continue;
        }
        let name = item.get("name").cloned().unwrap_or(Json::Null);
        if seen.insert(name.to_json_string()) {
            names.push(name);
        }
    }
    Json::Arr(names)
}

fn fold_deprecated_wh3_fields(legacy: &mut JsonObject) {
    if let Some(current) = legacy.get("currentPreset").filter(|value| value.is_truthy()).cloned() {
        let mut map = legacy.get("gameToCurrentPreset").and_then(Json::as_obj).cloned().unwrap_or_default();
        map.insert("wh3", current);
        legacy.insert("gameToCurrentPreset", Json::Obj(map));
    }
    if let Some(presets) = legacy.get("presets").filter(|value| value.is_truthy()).cloned() {
        let mut map = legacy.get("gameToPresets").and_then(Json::as_obj).cloned().unwrap_or_default();
        map.insert("wh3", presets);
        legacy.insert("gameToPresets", Json::Obj(map));
    }
    if let Some(app_paths) = legacy.get("appFolderPaths").filter(|value| value.is_truthy()).cloned() {
        let mut folder_paths = match legacy.get("gameFolderPaths") {
            Some(Json::Obj(existing)) => existing.clone(),
            _ => empty_by_game(|| Json::Obj(empty_game_folder_paths())),
        };
        // `{ ...empty, ...paths.wh3, gamePath, contentFolder, dataFolder }`: the three are assigned even when undefined.
        let Json::Obj(mut wh3) = folder_paths_with_defaults(folder_paths.get("wh3")) else { unreachable!() };
        for key in ["gamePath", "contentFolder", "dataFolder"] {
            match app_paths.get(key) {
                Some(value) => {
                    wh3.insert(key, value.clone());
                }
                None => {
                    wh3.remove(key);
                }
            }
        }
        folder_paths.insert("wh3", Json::Obj(wh3));
        legacy.insert("gameFolderPaths", Json::Obj(folder_paths));
    }
}

/// `migrateAppConfig`: brings any stored config to version 3 and fills the defaults.
pub fn migrate_app_config(raw: Json) -> Result<Json, String> {
    let Json::Obj(mut legacy) = raw else { return Err("App config is not an object".into()) };
    if matches!(legacy.get("configVersion"), Some(Json::Num(version)) if *version == CONFIG_VERSION) {
        return Ok(Json::Obj(with_defaults(legacy)));
    }
    fold_deprecated_wh3_fields(&mut legacy);
    let games: JsonObject = GAMES.iter().map(|game| (game.id.to_owned(), migrate_game(&legacy, game.id))).collect();
    let always_enabled = unique_names(legacy.get("alwaysEnabledMods"));
    let hidden = unique_names(legacy.get("hiddenMods"));
    let mut rest = JsonObject::new();
    for (key, value) in legacy.iter() {
        if ["gameToCurrentPreset", "gameToPresets", "currentPreset", "presets", "appFolderPaths", "alwaysEnabledMods", "hiddenMods"]
            .contains(&key.as_str())
        {
            continue;
        }
        rest.insert(key.clone(), value.clone());
    }
    rest.insert("games", Json::Obj(games));
    rest.insert("alwaysEnabledModNames", always_enabled);
    rest.insert("hiddenModNames", hidden);
    Ok(Json::Obj(with_defaults(rest)))
}

// ---- Renderer payload ------------------------------------------------------------------------------------------------

/// What the renderer gets as `fromAppConfig`: the config without `games`/`gameFolderPaths`, then the current game's
/// settings and `appFolderPaths`.
pub fn renderer_config(config: &JsonObject) -> Json {
    let current = config.get("currentGame").and_then(Json::as_str).unwrap_or("wh3").to_owned();
    let mut out = JsonObject::new();
    for (key, value) in config.iter() {
        if key != "games" && key != "gameFolderPaths" {
            out.insert(key.clone(), value.clone());
        }
    }
    if let Some(Json::Obj(game)) = config.get("games").and_then(|games| games.get(&current)) {
        for (key, value) in game.iter() {
            out.insert(key.clone(), value.clone());
        }
    }
    out.insert("appFolderPaths", config.get("gameFolderPaths").and_then(|paths| paths.get(&current)).cloned().unwrap_or(Json::Null));
    Json::Obj(out)
}

const GAME_CONFIG_KEYS: [&str; 6] =
    ["currentPreset", "presets", "modUserData", "loadOrderRules", "disabledModLoadOrderRules", "loadOrderRuleDisabledPacks"];

/// The inputs `buildAppConfig` reads from the app state.
pub struct BuildInputs<'a> {
    pub current_game: &'a str,
    pub game_to_config: &'a JsonObject,
    pub game_folder_paths: &'a JsonObject,
    pub recent_pack_paths: &'a [String],
    pub all_vanilla_pack_names: &'a [String],
}

/// `buildAppConfig`: merges the renderer's flat settings into the stored config. Only the current game's slot is written.
pub fn build_app_config(payload_game: &str, payload_config: &JsonObject, inputs: &BuildInputs) -> Json {
    let mut options = JsonObject::new();
    for (key, value) in payload_config.iter() {
        if !GAME_CONFIG_KEYS.contains(&key.as_str()) && key != "recentPackPaths" {
            options.insert(key.clone(), value.clone());
        }
    }
    let mut games = inputs.game_to_config.clone();
    if payload_game == inputs.current_game {
        let mut slot = JsonObject::new();
        for key in GAME_CONFIG_KEYS {
            // `undefined` fields stay out of the JSON.
            if let Some(value) = payload_config.get(key) {
                slot.insert(key, value.clone());
            }
        }
        games.insert(payload_game, Json::Obj(slot));
    }
    let keys: Vec<String> = games.keys().cloned().collect();
    for key in keys {
        if is_nullish(games.get(&key)) {
            games.insert(key, empty_game_config());
        }
    }
    let mut vanilla = vanilla_pack_names();
    vanilla.extend(inputs.all_vanilla_pack_names.iter().cloned());
    let mut recent: Vec<Json> = inputs.recent_pack_paths.iter().map(|path| Json::from(path.as_str())).collect();
    recent.extend(json_strings(payload_config.get("recentPackPaths")));
    options.insert("recentPackPaths", strings_to_json(&sanitize_recent_pack_paths(&recent, &vanilla)));
    options.insert("games", Json::Obj(games));
    options.insert("gameFolderPaths", Json::Obj(inputs.game_folder_paths.clone()));
    Json::Obj(options)
}

/// `getEnabledMods`: the mods that load (enabled, or always enabled unless the user may disable those).
pub fn enabled_mods(mods: &[Json], always_enabled: &[Json], can_disable_always_enabled: bool) -> Vec<Json> {
    let names: HashSet<String> = always_enabled.iter().map(Json::to_json_string).collect();
    mods.iter()
        .filter(|item| {
            truthy(item.get("isEnabled"))
                || (!can_disable_always_enabled && item.get("name").is_some_and(|name| names.contains(&name.to_json_string())))
        })
        .cloned()
        .collect()
}

// ---- Used mods fallback --------------------------------------------------------------------------------------------

/// `parseUsedMods`: the names of the `mod "name";` lines of `used_mods.txt`, first occurrence only.
pub fn parse_used_mods(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let is_space = |c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}';
    let is_line_break = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let mut index = 0;
    while index < chars.len() {
        let at_line_start = index == 0 || is_line_break(chars[index - 1]);
        if !at_line_start {
            index += 1;
            continue;
        }
        let mut cursor = index;
        while cursor < chars.len() && is_space(chars[cursor]) {
            cursor += 1;
        }
        let keyword: String = chars.iter().skip(cursor).take(3).collect();
        if keyword.to_lowercase() != "mod" || keyword.chars().count() != 3 {
            index += 1;
            continue;
        }
        cursor += 3;
        let gap_start = cursor;
        while cursor < chars.len() && is_space(chars[cursor]) {
            cursor += 1;
        }
        if cursor == gap_start || cursor >= chars.len() || chars[cursor] != '"' {
            index += 1;
            continue;
        }
        cursor += 1;
        let name_start = cursor;
        while cursor < chars.len() && chars[cursor] != '"' {
            cursor += 1;
        }
        if cursor == name_start || cursor >= chars.len() {
            index += 1;
            continue;
        }
        let name: String = chars[name_start..cursor].iter().collect();
        cursor += 1;
        while cursor < chars.len() && is_space(chars[cursor]) {
            cursor += 1;
        }
        if cursor >= chars.len() || chars[cursor] != ';' {
            index += 1;
            continue;
        }
        if !names.contains(&name) {
            names.push(name);
        }
        index = cursor + 1;
    }
    names
}

/// The folders a game has in a stored `config.json` text, migrated like the app does (`{ dataFolder?, contentFolder? }`),
/// or `None` when the text is not a valid config or has no folders for the game.
pub fn game_folders_from_config(config_text: &str, game: &str) -> Option<Json> {
    let migrated = migrate_app_config(Json::parse(config_text).ok()?).ok()?;
    let paths = migrated.get("gameFolderPaths")?.get(game)?;
    let mut out = whmm_core::json::JsonObject::new();
    for key in ["dataFolder", "contentFolder"] {
        if let Some(value) = paths.get(key) {
            out.insert(key, value.clone());
        }
    }
    Some(Json::Obj(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrate(text: &str) -> Json {
        migrate_app_config(Json::parse(text).unwrap()).unwrap()
    }

    fn get(config: &Json, key: &str) -> Json {
        config.get(key).cloned().unwrap_or(Json::Null)
    }

    #[test]
    fn staging_options_only_count_in_the_modes_they_belong_to() {
        assert_eq!(get(&migrate("{}"), "workshopModStagingMode"), Json::from("disabled"));
        assert_eq!(get(&migrate(r#"{"optimizeWorkshopModsOnStart":true}"#), "optimizeWorkshopModsOnStart"), Json::Bool(false));
        assert_eq!(get(&migrate(r#"{"workshopModStagingMode":"copy","optimizeWorkshopModsOnStart":true}"#), "optimizeWorkshopModsOnStart"), Json::Bool(true));
        assert_eq!(get(&migrate(r#"{"compressWorkshopModsOnStart":true}"#), "compressWorkshopModsOnStart"), Json::Bool(false));
        assert_eq!(get(&migrate(r#"{"workshopModStagingMode":"copy","compressWorkshopModsOnStart":true}"#), "compressWorkshopModsOnStart"), Json::Bool(true));
        assert_eq!(get(&migrate(r#"{"workshopModStagingMode":"symlink","compressWorkshopModsOnStart":true}"#), "compressWorkshopModsOnStart"), Json::Bool(false));
        assert_eq!(get(&migrate(r#"{"workshopModStagingMode":"unexpected"}"#), "workshopModStagingMode"), Json::from("disabled"));
        assert_eq!(get(&migrate(r#"{"cleanUpWorkshopModStagingAfterGameExit":1}"#), "cleanUpWorkshopModStagingAfterGameExit"), Json::Bool(false));
        assert_eq!(get(&migrate(r#"{"workshopModStagingMode":"symlink","cleanUpWorkshopModStagingAfterGameExit":1}"#), "cleanUpWorkshopModStagingAfterGameExit"), Json::Bool(true));
    }

    #[test]
    fn compression_preferences_default_on_and_keep_a_stored_value() {
        assert_eq!(get(&migrate("{}"), "isRigidModelV2CompressionEnabled"), Json::Bool(true));
        assert_eq!(get(&migrate(r#"{"isRigidModelV2CompressionEnabled":false}"#), "isRigidModelV2CompressionEnabled"), Json::Bool(false));
        assert_eq!(get(&migrate("{}"), "compressModsOnUpload"), Json::Bool(true));
        assert_eq!(get(&migrate(r#"{"compressModsOnUpload":false}"#), "compressModsOnUpload"), Json::Bool(false));
    }

    #[test]
    fn used_mods_are_read_in_file_order_and_working_directories_are_ignored() {
        let text = ["add_working_directory \"C:\\workshop\";", "mod \"zeta.pack\";", "  MOD \"alpha.pack\";\r", "mod \"zeta.pack\";"].join("\n");
        assert_eq!(parse_used_mods(&text), ["zeta.pack", "alpha.pack"]);
    }

    #[test]
    fn a_version_three_config_keeps_its_key_order_and_gains_defaults_after_it() {
        let migrated = migrate(r#"{"zeta":1,"configVersion":3,"alpha":2}"#).to_json_string();
        assert!(migrated.starts_with(r#"{"zeta":1,"configVersion":3,"alpha":2,"gameFolderPaths":"#), "{migrated}");
    }
}
