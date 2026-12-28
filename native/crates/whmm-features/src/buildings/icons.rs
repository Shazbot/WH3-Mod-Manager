//! The Buildings icon set (`buildBuildingIconIndex`, `registerBuildingIcons`): which icon files exist (the building
//! icon folders of the vanilla packs and the mods), which of them the data names, and the list of paths to load.
//! The plan itself (which pack wins a path) is [`crate::icons::IconLocator`]; this module only decides the paths.
use super::types::BuiltBuildingsData;
use super::JsRecord;
use crate::icons::normalize_icon_path;
use std::collections::HashMap;
use whmm_core::js::lower;

pub const BUILDING_FRAME_PATH: &str = "ui\\skins\\default\\building_frame.png";
pub const BUILDING_FRAME_PACK_NAME: &str = "ui2.pack";
/// The marker the campaign map's Landmarks view draws at a region.
pub const STRATEGIC_ICON_PATH: &str = "ui\\campaign ui\\effect_bundles\\strategic_location.png";

/// `DIPLOMACY_ICON_PATHS`, in the TypeScript record's order.
pub const DIPLOMACY_ICON_PATHS: [(&str, &str); 9] = [
    ("mil_access", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_soft_access.png"),
    ("def_ally", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_defensive_alliance.png"),
    ("mil_ally", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_military_alliance.png"),
    ("non_aggression", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_nonaggression_pact.png"),
    ("vassals", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_vassal.png"),
    ("trade", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_trade_agreement.png"),
    ("war", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_join_war.png"),
    ("peace", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_peace.png"),
    ("confederate", "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_confederation.png"),
];

/// Folders the game keeps building icons in (`BUILDING_ICON_PREFIXES`).
pub const BUILDING_ICON_PREFIXES: [&str; 2] = ["ui\\campaign ui\\building_icons\\", "ui\\buildings\\"];
const BUILDING_ICON_BROWSE_PREFIX: &str = "ui\\buildings\\icons\\";
const EFFECT_ICON_PREFIX: &str = "ui\\campaign ui\\effect_bundles\\";

/// `IMAGE_EXTENSION` on a lower cased path: the length of the extension, when there is one.
fn image_extension_len(lower: &str) -> Option<usize> {
    [".png", ".jpg", ".jpeg", ".webp", ".tga"].iter().find(|e| lower.ends_with(**e)).map(|e| e.len())
}

/// `buildingIconBaseName`: no folder, no extension, lower case.
pub fn icon_base_name(icon: &str) -> String {
    let normalized = lower(&icon.replace('/', "\\"));
    let tail = &normalized[normalized.rfind('\\').map_or(0, |i| i + 1)..];
    match image_extension_len(tail) {
        Some(n) => tail[..tail.len() - n].to_string(),
        None => tail.to_string(),
    }
}

/// `factionFlagPath`.
pub fn faction_flag_path(flags_path: Option<&str>) -> Option<String> {
    let trimmed = super::js_trim(flags_path.unwrap_or(""));
    let folder = trimmed.replace('/', "\\");
    let folder = folder.trim_end_matches('\\');
    if folder.is_empty() {
        return None;
    }
    Some(if lower(folder).ends_with(".png") { folder.to_string() } else { format!("{folder}\\mon_64.png") })
}

/// The building icon files of the vanilla packs and the mods: `basename -> packed file name` (the last recorded wins)
/// and the icons of the browse folder in first-seen order (the last name of a normalised path wins).
#[derive(Debug, Default, Clone)]
pub struct IconIndex {
    pub by_base_name: JsRecord<String>,
    browse: Vec<String>,
    browse_at: HashMap<String, usize>,
}

impl IconIndex {
    /// `recordBuildingIcons` for one packed file name.
    pub fn record(&mut self, name: &str) {
        let lower_name = lower(name);
        if !BUILDING_ICON_PREFIXES.iter().any(|p| lower_name.starts_with(p)) {
            return;
        }
        let Some(ext) = image_extension_len(&lower_name) else { return };
        let stem = &lower_name[..lower_name.len() - ext];
        let base = &stem[stem.rfind('\\').map_or(0, |i| i + 1)..];
        self.by_base_name.insert(base, name.to_string());
        if lower_name.starts_with(BUILDING_ICON_BROWSE_PREFIX) {
            let key = normalize_icon_path(name);
            match self.browse_at.get(&key) {
                Some(&i) => self.browse[i] = name.to_string(),
                None => {
                    self.browse_at.insert(key, self.browse.len());
                    self.browse.push(name.to_string());
                }
            }
        }
    }

    /// `buildingIconPaths`.
    pub fn browse_paths(&self) -> &[String] {
        &self.browse
    }
}

/// What `registerBuildingIcons` wants loaded.
#[derive(Debug, Clone, Default)]
pub struct WantedIcons {
    /// Variant `icon` cell as a bare lower case name -> the packed file that holds it.
    pub icon_path_by_base_name: JsRecord<String>,
    /// Every path to load, deduplicated by exact text, in the TypeScript's order.
    pub paths: Vec<String>,
    /// The faction flag paths (a subset of `paths`).
    pub faction_flag_paths: Vec<String>,
}

/// The building frame (when there is one), the browse folder, the icons the variants name, effect icons, unit cards,
/// faction flags, the Landmarks marker and the diplomacy icons.
pub fn wanted_icons(data: &BuiltBuildingsData, index: &IconIndex, has_frame: bool) -> WantedIcons {
    let mut icon_path_by_base_name: JsRecord<String> = JsRecord::new();
    for variants in data.variants_by_level.values() {
        for variant in variants {
            let Some(icon) = variant.icon.as_deref().filter(|i| !i.is_empty()) else { continue };
            let base = icon_base_name(icon);
            if let Some(path) = index.by_base_name.get(&base) {
                icon_path_by_base_name.insert(&base, path.clone());
            }
        }
    }
    let mut out = WantedIcons { icon_path_by_base_name, ..Default::default() };
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut want = |paths: &mut Vec<String>, path: String| {
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    };
    if has_frame {
        want(&mut out.paths, BUILDING_FRAME_PATH.to_string());
    }
    for path in index.browse_paths() {
        want(&mut out.paths, path.clone());
    }
    for path in out.icon_path_by_base_name.values().cloned().collect::<Vec<_>>() {
        want(&mut out.paths, path);
    }
    for effects in data.effects_by_level.values() {
        for effect in effects {
            if let Some(icon) = effect.icon.as_deref().filter(|i| !i.is_empty()) {
                want(&mut out.paths, format!("{EFFECT_ICON_PREFIX}{icon}"));
            }
        }
    }
    for units in data.garrison_by_level.values().chain(data.recruitable_by_level.values()) {
        for unit in units {
            if let Some(card) = unit.card_path.as_deref().filter(|c| !c.is_empty()) {
                want(&mut out.paths, card.to_string());
            }
        }
    }
    let mut flags: Vec<String> = Vec::new();
    for faction in &data.factions {
        if let Some(flag) = faction_flag_path(faction.flag_path.as_deref()) {
            if !flags.contains(&flag) {
                flags.push(flag.clone());
            }
            want(&mut out.paths, flag);
        }
    }
    out.faction_flag_paths = flags;
    want(&mut out.paths, STRATEGIC_ICON_PATH.to_string());
    for (_, path) in DIPLOMACY_ICON_PATHS {
        want(&mut out.paths, path.to_string());
    }
    out
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn base_names_and_flag_paths() {
        assert_eq!(icon_base_name("UI/Buildings/Icons/Foo.PNG"), "foo");
        assert_eq!(icon_base_name("bar.tga"), "bar");
        assert_eq!(icon_base_name("noext"), "noext");
        assert_eq!(faction_flag_path(Some(" ui/flags/emp/ ")), Some("ui\\flags\\emp\\mon_64.png".to_string()));
        assert_eq!(faction_flag_path(Some("ui\\flags\\x.PNG")), Some("ui\\flags\\x.PNG".to_string()));
        assert_eq!(faction_flag_path(Some("  ")), None);
        assert_eq!(faction_flag_path(None), None);
    }

    #[test]
    fn index_records_icons_by_base_name_and_browse_folder() {
        let mut index = IconIndex::default();
        for name in [
            "ui\\buildings\\icons\\a.png",
            "ui\\campaign ui\\building_icons\\a.png",
            "ui\\buildings\\other\\b.png",
            "ui\\buildings\\icons\\readme.txt",
            "ui\\units\\icons\\c.png",
            "UI\\Buildings\\Icons\\A.png",
        ] {
            index.record(name);
        }
        assert_eq!(index.by_base_name.get("a").map(String::as_str), Some("UI\\Buildings\\Icons\\A.png"));
        assert_eq!(index.by_base_name.get("b").map(String::as_str), Some("ui\\buildings\\other\\b.png"));
        assert!(index.by_base_name.get("c").is_none() && index.by_base_name.get("readme").is_none());
        assert_eq!(index.browse_paths(), ["UI\\Buildings\\Icons\\A.png"]);
    }
}

/// One diplomacy icon that was loaded (`diplomacyIconUrls` is built from these by the caller).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiplomacyIcon {
    pub key: String,
    pub path: String,
}

/// The icon facts a build answers besides the plan and the bytes (kept with the model).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IconFacts {
    /// Variant `icon` cell as a bare lower case name -> the packed file that holds it.
    pub icon_path_by_base_name: JsRecord<String>,
    /// Every icon of the browse folder (`ui\buildings\icons\`), including icons no row uses.
    pub building_icon_paths: Vec<String>,
    /// The diplomacy icons that were loaded.
    pub diplomacy_icons: Vec<DiplomacyIcon>,
    /// The faction flag paths that were loaded (what the map's flag lookup can resolve).
    pub faction_flag_paths: Vec<String>,
}
