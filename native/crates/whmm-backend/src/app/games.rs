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

pub fn game(id: &str) -> Option<&'static GameInfo> {
    GAMES.iter().find(|game| game.id == id)
}

pub fn is_supported(id: &str) -> bool {
    game(id).is_some()
}

pub fn process_name(id: &str) -> Option<&'static str> {
    game(id).map(|game| game.process)
}
