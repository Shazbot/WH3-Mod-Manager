//! The supported games (`supportedGames.ts`: `packGames` order, `gameToGameFolder`, `gameToSteamId`,
//! `gameToProcessName`) and the vanilla pack names. `test/appGamesTable.node.test.ts` checks this file against the
//! TypeScript tables.

pub struct GameInfo {
    pub id: &'static str,
    /// Folder below `steamapps/common`.
    pub folder: &'static str,
    pub steam_id: &'static str,
    pub process: &'static str,
}

pub const GAMES: &[GameInfo] = &[
    GameInfo { id: "wh3", folder: "Total War WARHAMMER III", steam_id: "1142710", process: "Warhammer3.exe" },
    GameInfo { id: "wh2", folder: "Total War WARHAMMER II", steam_id: "594570", process: "Warhammer2.exe" },
    GameInfo { id: "threeKingdoms", folder: "Total War Three Kingdoms", steam_id: "779340", process: "Three_Kingdoms.exe" },
    GameInfo { id: "attila", folder: "Total War Attila", steam_id: "325610", process: "Attila.exe" },
    GameInfo { id: "troy", folder: "Total War Troy", steam_id: "1099410", process: "Troy.exe" },
    GameInfo { id: "pharaoh", folder: "Total War Pharaoh", steam_id: "1937780", process: "Pharaoh.exe" },
    GameInfo { id: "dynasties", folder: "Total War PHARAOH DYNASTIES", steam_id: "2951630", process: "Pharaoh.exe" },
    GameInfo { id: "rome2", folder: "Total War Rome II", steam_id: "214950", process: "Rome2.exe" },
    GameInfo { id: "shogun2", folder: "Total War SHOGUN 2", steam_id: "34330", process: "shogun2.exe" },
    GameInfo { id: "thrones", folder: "Total War Saga Thrones of Britannia", steam_id: "712100", process: "Thrones.exe" },
];

/// `vanillaPackNames`: every game's vanilla pack file names, first spelling of each.
pub const VANILLA_PACK_NAMES: &[&str] = &[
    "data.pack",
    "db.pack",
    "data_script.pack",
    "database.pack",
    "data_db.pack",
    "data_rome2.pack",
    "data_fots.pack",
];

/// `gameToVanillaPacksData`: the vanilla pack files of each game's data folder, in the TypeScript order.
/// `test/appVanillaPacksTable.node.test.ts` compares these lines with `supportedGames.ts`.
pub const GAME_VANILLA_PACKS: &[(&str, &[&str])] = &[
    ("wh2", &["data.pack"]),
    ("wh3", &["data.pack", "db.pack", "data_script.pack"]),
    ("threeKingdoms", &["data.pack", "database.pack"]),
    ("attila", &["data.pack"]),
    ("troy", &["data.pack"]),
    ("pharaoh", &["data.pack"]),
    ("dynasties", &["data_db.pack"]),
    ("rome2", &["data_rome2.pack"]),
    ("shogun2", &["data.pack", "data_fots.pack"]),
    ("thrones", &["data.pack"]),
];

/// The vanilla pack file names of `id`'s data folder.
pub fn vanilla_packs(id: &str) -> &'static [&'static str] {
    GAME_VANILLA_PACKS.iter().find(|(game, _)| *game == id).map_or(&[], |(_, packs)| packs)
}

/// `gameToGameName`.
pub fn display_name(id: &str) -> &'static str {
    match id {
        "wh2" => "Warhammer 2",
        "wh3" => "Warhammer 3",
        "threeKingdoms" => "Three Kingdoms",
        "attila" => "Attila",
        "troy" => "Troy",
        "pharaoh" => "Pharaoh",
        "dynasties" => "Pharaoh Dynasties",
        "rome2" => "Rome 2",
        "shogun2" => "Shogun 2",
        "thrones" => "Thrones of Britannia",
        _ => "",
    }
}

pub fn game(id: &str) -> Option<&'static GameInfo> {
    GAMES.iter().find(|game| game.id == id)
}

pub fn is_supported(id: &str) -> bool {
    game(id).is_some()
}

pub fn process_name(id: &str) -> Option<&'static str> {
    game(id).map(|game| game.process)
}

/// `gameToPackWithDBTablesName`: the pack that holds a game's DB tables (`db.pack` for WH3, `data.exe` for Shogun 2).
pub fn db_pack_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "wh2" => "data.pack",
        "wh3" => "db.pack",
        "threeKingdoms" => "database.pack",
        "attila" | "troy" | "pharaoh" | "thrones" => "data.pack",
        "dynasties" => "data_db.pack",
        "rome2" => "data_rome2.pack",
        "shogun2" => "data.exe",
        _ => return None,
    })
}

/// `getSchemaFileName`: the bundled schema file of a game (a `.json.zst` in the schema folder).
pub fn schema_file_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "wh3" => "schema_wh3.json.zst",
        "wh2" => "schema_wh2.json.zst",
        "threeKingdoms" => "schema_3k.json.zst",
        "attila" => "schema_att.json.zst",
        "troy" => "schema_troy.json.zst",
        "pharaoh" => "schema_ph.json.zst",
        "dynasties" => "schema_ph_dyn.json.zst",
        "rome2" => "schema_rom2.json.zst",
        "shogun2" => "schema_sho2.json.zst",
        "thrones" => "schema_tob.json.zst",
        _ => return None,
    })
}

/// `supportedGameOptionToStartGameOption`: the option each supported-option name switches, in `supportedGameOptions` order.
pub const SUPPORTED_GAME_OPTIONS: &[(&str, &str)] = &[
    ("MakeUnitsGenerals", "isMakeUnitsGeneralsEnabled"),
    ("SkipIntroMovies", "isSkipIntroMoviesEnabled"),
    ("ScriptLogging", "isScriptLoggingEnabled"),
    ("AutoStartCustomBattle", "isAutoStartCustomBattleEnabled"),
    ("AutoStartNewCampaign", "isAutoStartNewCampaignEnabled"),
    ("RemoveUnusedMixerFactions", "isRemoveUnusedMixerFactionsEnabled"),
    ("GameOptimizations", "isGameOptimizationsEnabled"),
    ("NativeLogging", "isNativeLoggingEnabled"),
    ("LowDetailAssets", "isLowDetailAssetsEnabled"),
];

/// `gameToSupportedGameOptions`: the supported-option names of a game (`src/supportedGames.ts`).
pub fn supported_game_options(id: &str) -> &'static [&'static str] {
    match id {
        "wh2" | "attila" | "pharaoh" | "dynasties" | "thrones" => &["ScriptLogging"],
        "troy" => &["SkipIntroMovies", "ScriptLogging", "AutoStartCustomBattle", "AutoStartNewCampaign", "LowDetailAssets"],
        "wh3" => &[
            "MakeUnitsGenerals",
            "SkipIntroMovies",
            "ScriptLogging",
            "AutoStartCustomBattle",
            "AutoStartNewCampaign",
            "RemoveUnusedMixerFactions",
            "GameOptimizations",
            "NativeLogging",
            "LowDetailAssets",
        ],
        "threeKingdoms" => &["SkipIntroMovies", "ScriptLogging"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_pack_names_match_the_game_table() {
        assert_eq!(db_pack_name("wh3"), Some("db.pack"));
        assert_eq!(db_pack_name("shogun2"), Some("data.exe"));
        assert_eq!(db_pack_name("nope"), None);
    }

    /// `schemaFileMapping`: a game mapping to a file that is not bundled silently loads an empty schema (Rome II did).
    #[test]
    fn every_game_maps_to_a_bundled_schema_file() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema");
        for game in GAMES {
            let file = schema_file_name(game.id).unwrap_or_else(|| panic!("{} has no schema file", game.id));
            assert!(folder.join(file).is_file(), "{file} is not bundled");
        }
    }
}
