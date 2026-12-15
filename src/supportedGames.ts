import { packGames, packGameSupportsCompression, packGameToHeader } from "./packCore/gameContext";

export const supportedGames = packGames;
export type SupportedGames = (typeof supportedGames)[number];

export const supportedGameOptions = [
  "MakeUnitsGenerals",
  "SkipIntroMovies",
  "ScriptLogging",
  "AutoStartCustomBattle",
  "AutoStartNewCampaign",
  "RemoveUnusedMixerFactions",
] as const;
export type SupportedGameOptions = (typeof supportedGameOptions)[number];

type StartGameSpecificOptionKey =
  | "isMakeUnitsGeneralsEnabled"
  | "isSkipIntroMoviesEnabled"
  | "isScriptLoggingEnabled"
  | "isAutoStartCustomBattleEnabled"
  | "isAutoStartNewCampaignEnabled"
  | "isRemoveUnusedMixerFactionsEnabled";

export const supportedGameOptionToStartGameOption: Record<SupportedGameOptions, StartGameSpecificOptionKey> = {
  MakeUnitsGenerals: "isMakeUnitsGeneralsEnabled",
  SkipIntroMovies: "isSkipIntroMoviesEnabled",
  ScriptLogging: "isScriptLoggingEnabled",
  AutoStartCustomBattle: "isAutoStartCustomBattleEnabled",
  AutoStartNewCampaign: "isAutoStartNewCampaignEnabled",
  RemoveUnusedMixerFactions: "isRemoveUnusedMixerFactionsEnabled",
};

export const gameToGameFolder: Record<SupportedGames, string> = {
  wh2: "Total War WARHAMMER II",
  wh3: "Total War WARHAMMER III",
  threeKingdoms: "Total War Three Kingdoms",
  attila: "Total War Attila",
  troy: "Total War Troy",
  pharaoh: "Total War Pharaoh",
  dynasties: "Total War PHARAOH DYNASTIES",
  rome2: "Total War Rome II",
  shogun2: "Total War SHOGUN 2",
  thrones: "Total War Saga Thrones of Britannia",
};

export const gameToGameName: Record<SupportedGames, string> = {
  wh2: "Warhammer 2",
  wh3: "Warhammer 3",
  threeKingdoms: "Three Kingdoms",
  attila: "Attila",
  troy: "Troy",
  pharaoh: "Pharaoh",
  dynasties: "Pharaoh Dynasties",
  rome2: "Rome 2",
  shogun2: "Shogun 2",
  thrones: "Thrones of Britannia",
};

export const gameToPackHeader: Record<SupportedGames, string> = packGameToHeader;

export const supportsCompression: Record<SupportedGames, boolean> = packGameSupportsCompression;

export const gameToSteamId: Record<SupportedGames, string> = {
  wh2: "594570",
  wh3: "1142710",
  threeKingdoms: "779340",
  attila: "325610",
  troy: "1099410",
  pharaoh: "1937780",
  dynasties: "2951630",
  rome2: "214950",
  shogun2: "34330",
  thrones: "712100",
};

export const gameToProcessName: Record<SupportedGames, string> = {
  wh2: "Warhammer2.exe",
  wh3: "Warhammer3.exe",
  threeKingdoms: "Three_Kingdoms.exe",
  attila: "Attila.exe",
  troy: "Troy.exe",
  pharaoh: "Pharaoh.exe",
  dynasties: "Pharaoh.exe",
  rome2: "Rome2.exe",
  shogun2: "shogun2.exe",
  thrones: "Thrones.exe",
};

export const gameToAppDataFolderName: Record<SupportedGames, string> = {
  wh2: "Warhammer2",
  wh3: "Warhammer3",
  threeKingdoms: "ThreeKingdoms",
  attila: "Attila",
  troy: "Troy",
  pharaoh: "Pharaoh",
  dynasties: "PharaohDynasties",
  rome2: "Rome2",
  shogun2: "Shogun2",
  thrones: "ThronesofBritannia",
};

export const gameToPackWithDBTablesName: Record<SupportedGames, string> = {
  wh2: "data.pack",
  wh3: "db.pack",
  threeKingdoms: "database.pack",
  attila: "data.pack",
  troy: "data.pack",
  pharaoh: "data.pack",
  dynasties: "data_db.pack",
  rome2: "data_rome2.pack",
  shogun2: "data.exe",
  thrones: "data.pack",
};

export const gameToVanillaPacksData: Record<SupportedGames, { name: string }[]> = {
  wh2: [
    {
      name: "data.pack",
    },
  ],
  wh3: [
    {
      name: "data.pack",
    },
    { name: "db.pack" },
    { name: "data_script.pack" },
  ],
  threeKingdoms: [
    {
      name: "data.pack",
    },
    {
      name: "database.pack",
    },
  ],
  attila: [
    {
      name: "data.pack",
    },
  ],
  troy: [
    {
      name: "data.pack",
    },
  ],
  pharaoh: [
    {
      name: "data.pack",
    },
  ],
  dynasties: [
    {
      name: "data_db.pack",
    },
  ],
  rome2: [
    {
      name: "data_rome2.pack",
    },
  ],
  shogun2: [{ name: "data.pack" }, { name: "data_fots.pack" }],
  thrones: [{ name: "data.pack" }],
};

export const vanillaPackNames: string[] = [];
for (const vanillaPacksData of Object.values(gameToVanillaPacksData)) {
  for (const vanillaPackData of vanillaPacksData) {
    if (!vanillaPackNames.includes(vanillaPackData.name)) vanillaPackNames.push(vanillaPackData.name);
  }
}

export const gameToIntroMovies: Record<SupportedGames, string[]> = {
  wh2: [
    // "movies\\startup_movie_01.ca_vp8",
    // "movies\\startup_movie_02.ca_vp8",
    // "movies\\startup_movie_03.ca_vp8",
  ],
  wh3: [
    "movies\\epilepsy_warning\\epilepsy_warning_en.ca_vp8",
    "movies\\gam_int.ca_vp8",
    "movies\\startup_movie_01.ca_vp8",
    "movies\\startup_movie_02.ca_vp8",
    "movies\\startup_movie_03.ca_vp8",
    "movies\\startup_movie_04.ca_vp8",
  ],
  threeKingdoms: ["movies\\startup_movie_01.ca_vp8", "movies\\startup_movie_02.ca_vp8"],
  attila: [],
  troy: [],
  pharaoh: [],
  dynasties: [],
  rome2: [],
  shogun2: [],
  thrones: [],
};

export const gameToSupportedGameOptions: Record<SupportedGames, SupportedGameOptions[]> = {
  wh2: ["ScriptLogging"],
  wh3: [
    "MakeUnitsGenerals",
    "SkipIntroMovies",
    "ScriptLogging",
    "AutoStartCustomBattle",
    "AutoStartNewCampaign",
    "RemoveUnusedMixerFactions",
  ],
  threeKingdoms: ["SkipIntroMovies", "ScriptLogging"],
  attila: ["ScriptLogging"],
  troy: ["ScriptLogging"],
  pharaoh: ["ScriptLogging"],
  dynasties: ["ScriptLogging"],
  rome2: [],
  shogun2: [],
  thrones: ["ScriptLogging"],
};

export const SupportedLanguages = ["en", "fr", "de", "es", "ru", "pl", "pt", "tr", "zh", "ja", "ko"] as const;
type typedSupportedLanguagesList = typeof SupportedLanguages;
export type SupportedLanguage = typedSupportedLanguagesList[number];
