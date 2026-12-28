//! The renderer's launch data as the launch reads it: its loose JSON is read here, once, by JavaScript's rules
//! (truthiness, `String(value)`, absent against `null`). Nothing is refused: a wrong type reads as that rule says.

use whmm_core::json::Json;

use super::super::games;
use super::super::AppState;

/// `String(value[key])`, "" when absent.
fn text(value: &Json, key: &str) -> String {
    value.get(key).map(Json::to_js_string).unwrap_or_default()
}

fn truthy(value: &Json, key: &str) -> bool {
    value.get(key).is_some_and(Json::is_truthy)
}

/// One `Mod` of the request, or one the launch makes (generated modding packs, vanilla packs).
#[derive(Debug, Clone)]
pub(super) struct LaunchMod {
    /// The whole object, for what takes it whole: the load order sort and the generated modding packs.
    pub raw: Json,
    pub name: String,
    pub path: String,
    pub mod_directory: String,
    /// `humanName` as text; see [`LaunchMod::truthy_value`] for the optimizer's reading of it.
    pub human_name: String,
    /// `getModSourceKind`.
    pub source_kind: String,
    pub is_workshop: bool,
    pub is_enabled: bool,
    pub is_in_modding: bool,
    pub is_in_data: bool,
    pub has_startpos: Option<bool>,
    pub last_changed_local: Option<f64>,
    pub load_order: Option<f64>,
}

impl LaunchMod {
    pub(super) fn from_json(value: &Json) -> Self {
        let number = |key: &str| match value.get(key) {
            Some(Json::Num(number)) => Some(*number),
            _ => None,
        };
        let is_in_data = truthy(value, "isInData");
        let source_kind = match value.get("sourceKind") {
            Some(kind) if kind.is_truthy() => kind.to_js_string(),
            _ => if is_in_data { "data" } else { "workshop" }.to_owned(),
        };
        Self {
            raw: value.clone(),
            name: text(value, "name"),
            path: text(value, "path"),
            mod_directory: text(value, "modDirectory"),
            human_name: text(value, "humanName"),
            is_workshop: source_kind == "workshop",
            source_kind,
            is_enabled: truthy(value, "isEnabled"),
            is_in_modding: truthy(value, "isInModding"),
            is_in_data,
            has_startpos: value.get("hasStartpos").map(Json::is_truthy),
            last_changed_local: number("lastChangedLocal"),
            load_order: number("loadOrder"),
        }
    }

    /// `name` only when it is a string: the flow runs leave other mods out.
    pub(super) fn name_str(&self) -> Option<&str> {
        self.raw.get("name").and_then(Json::as_str)
    }

    /// `path` only when it is a string.
    pub(super) fn path_str(&self) -> Option<&str> {
        self.raw.get("path").and_then(Json::as_str)
    }

    /// A pack the launch generated from the modding folder (`isInData` and `isInModding` are both off for it).
    pub(super) fn is_from_modding_folder(&self) -> bool {
        truthy(&self.raw, "isFromModdingFolder")
    }

    /// A value passed on whole when it is truthy.
    pub(super) fn truthy_value(&self, key: &str) -> Option<&Json> {
        self.raw.get(key).filter(|value| value.is_truthy())
    }

    /// A value passed on whole unless it is absent or `null`.
    pub(super) fn non_null(&self, key: &str) -> Option<&Json> {
        self.raw
            .get(key)
            .filter(|value| !matches!(value, Json::Null))
    }

    /// The app's name and load order sort, with its load order rules.
    pub(super) fn sorted(state: &AppState, mods: Vec<Self>) -> Vec<Self> {
        state
            .sort_by_name_and_load_order(mods.into_iter().map(|m| m.raw).collect())
            .iter()
            .map(Self::from_json)
            .collect()
    }
}

/// `StartGameOptions`, the keys the launch reads.
#[derive(Debug, Clone)]
pub(super) struct LaunchOptions {
    /// `options` is an object; anything else leaves every option at its default.
    is_object: bool,
    /// `workshopModStagingMode`: `copy`, `symlink`, or `disabled`.
    pub staging_mode: &'static str,
    /// `optimizeWorkshopModsOnStart` and `compressWorkshopModsOnStart`: only `true` turns them on.
    pub optimize_on_start: bool,
    pub compress_on_start: bool,
    /// `isRigidModelV2CompressionEnabled`; `None` (absent or `null`): the app's setting.
    pub rigid_compression: Option<bool>,
    pub clean_up_staging_after_exit: bool,
    /// `workshopOptimizerOptions`, normalised when the optimizer opens.
    pub optimizer: Option<Json>,
    pub closed_on_play: bool,
    pub lua_socket: bool,
    pub units_as_generals: bool,
    pub skip_intro_movies: bool,
    pub script_logging: bool,
    pub auto_start_custom_battle: bool,
    pub auto_start_new_campaign: bool,
    pub game_optimizations: bool,
    /// `disabledGameOptimizations`: the ids of the optimizations left out.
    pub disabled_game_optimizations: Vec<String>,
    /// `enabledGameOptimizations` has "mimalloc", the only optimization that is off by default.
    pub mimalloc: bool,
    pub native_logging: bool,
    pub low_detail_assets: bool,
    /// Sub-options of `low_detail_assets`, both on unless `false`: shrink the mods' assets too; leave what data mods
    /// hold or use as it is.
    pub low_detail_mod_assets: bool,
    pub low_detail_skip_data_mods: bool,
    /// `lowDetailExcludedMods`: pack names of mods to treat like data mods that are left as they are.
    pub low_detail_excluded_mods: Vec<String>,
    pub remove_unused_mixer_factions: bool,
    /// Passed to the flow run whole.
    pub pack_data_overwrites: Option<Json>,
    pub user_flow_options: Option<Json>,
}

impl LaunchOptions {
    pub(super) fn from_json(value: &Json) -> Self {
        let on = |key: &str| truthy(value, key);
        let not_false = |key: &str| !matches!(value.get(key), Some(Json::Bool(false)));
        let strings = |key: &str| -> Vec<String> {
            let items = value.get(key).and_then(Json::as_arr).into_iter().flatten();
            items.filter_map(|item| item.as_str().map(str::to_owned)).collect()
        };
        let exactly_true = |key: &str| matches!(value.get(key), Some(Json::Bool(true)));
        Self {
            is_object: value.as_obj().is_some(),
            staging_mode: match value.get("workshopModStagingMode").and_then(Json::as_str) {
                Some("copy") => "copy",
                Some("symlink") => "symlink",
                _ => "disabled",
            },
            optimize_on_start: exactly_true("optimizeWorkshopModsOnStart"),
            compress_on_start: exactly_true("compressWorkshopModsOnStart"),
            rigid_compression: match value.get("isRigidModelV2CompressionEnabled") {
                Some(Json::Null) | None => None,
                Some(value) => Some(value.is_truthy()),
            },
            clean_up_staging_after_exit: on("cleanUpWorkshopModStagingAfterGameExit"),
            optimizer: value.get("workshopOptimizerOptions").cloned(),
            closed_on_play: on("isClosedOnPlay"),
            lua_socket: on("isLuaSocketEnabled"),
            units_as_generals: on("isMakeUnitsGeneralsEnabled"),
            skip_intro_movies: on("isSkipIntroMoviesEnabled"),
            script_logging: on("isScriptLoggingEnabled"),
            auto_start_custom_battle: on("isAutoStartCustomBattleEnabled"),
            auto_start_new_campaign: on("isAutoStartNewCampaignEnabled"),
            game_optimizations: on("isGameOptimizationsEnabled"),
            disabled_game_optimizations: strings("disabledGameOptimizations"),
            mimalloc: strings("enabledGameOptimizations").iter().any(|id| id == "mimalloc"),
            native_logging: on("isNativeLoggingEnabled"),
            low_detail_assets: on("isLowDetailAssetsEnabled"),
            low_detail_mod_assets: not_false("isLowDetailModAssetsEnabled"),
            low_detail_skip_data_mods: not_false("isLowDetailSkipDataModsEnabled"),
            low_detail_excluded_mods: strings("lowDetailExcludedMods"),
            remove_unused_mixer_factions: on("isRemoveUnusedMixerFactionsEnabled"),
            pack_data_overwrites: value.get("packDataOverwrites").cloned(),
            user_flow_options: value.get("userFlowOptions").cloned(),
        }
    }

    /// The switch of a [`games::SUPPORTED_GAME_OPTIONS`] key.
    pub(super) fn supported_switch(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "isMakeUnitsGeneralsEnabled" => &mut self.units_as_generals,
            "isSkipIntroMoviesEnabled" => &mut self.skip_intro_movies,
            "isScriptLoggingEnabled" => &mut self.script_logging,
            "isAutoStartCustomBattleEnabled" => &mut self.auto_start_custom_battle,
            "isAutoStartNewCampaignEnabled" => &mut self.auto_start_new_campaign,
            "isGameOptimizationsEnabled" => &mut self.game_optimizations,
            "isNativeLoggingEnabled" => &mut self.native_logging,
            "isLowDetailAssetsEnabled" => &mut self.low_detail_assets,
            "isRemoveUnusedMixerFactionsEnabled" => &mut self.remove_unused_mixer_factions,
            _ => return None,
        })
    }

    /// The first lines of the TypeScript `try`: every supported option the game lacks is switched off.
    pub(super) fn strip_unsupported(&mut self, game: &str) {
        if !self.is_object {
            return;
        }
        let supported = games::supported_game_options(game);
        for (name, key) in games::SUPPORTED_GAME_OPTIONS {
            if !supported.contains(name) {
                log::info!("setting startGameOption {key} to false");
                if let Some(switch) = self.supported_switch(key) {
                    *switch = false;
                }
            }
        }
    }
}
