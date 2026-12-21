// Creates only a disposable fake game and isolated user-data tree under the supplied root.
// Usage: node prepare-fixture.cjs <root-under-.codex-t6-reference> <fake_game.exe>
const fs = require("node:fs");
const path = require("node:path");

const [rootArg, fakeExeArg] = process.argv.slice(2);
if (!rootArg || !fakeExeArg) throw new Error("usage: node prepare-fixture.cjs <root> <fake_game.exe>");
const root = path.resolve(rootArg);
const referenceRoot = fs.realpathSync(path.resolve(__dirname, "..", "..", ".codex-t6-reference"));
const realParent = fs.realpathSync(path.dirname(root));
const relative = path.relative(referenceRoot, realParent);
if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) {
  throw new Error(`fixture root parent must be inside ${referenceRoot}`);
}
if (fs.existsSync(root)) throw new Error(`fixture root already exists; choose a fresh disposable root: ${root}`);
if (!fs.statSync(fakeExeArg).isFile()) throw new Error("fake-game executable not found");

const gameRoot = path.join(root, "game");
const dataFolder = path.join(gameRoot, "data");
const userData = path.join(root, "userdata");
const contentFolder = path.join(root, "workshop", "content");
const workshopModDirectory = path.join(root, "workshop", "900000001");
const workshopModPath = path.join(workshopModDirectory, "t6-fixture.pack");
fs.mkdirSync(dataFolder, { recursive: true });
fs.mkdirSync(userData, { recursive: true });
fs.mkdirSync(contentFolder, { recursive: true });
fs.mkdirSync(workshopModDirectory, { recursive: true });
fs.copyFileSync(fakeExeArg, path.join(gameRoot, "Warhammer3.exe"));
// Validated tiny PFH5 fixture; the fake executable never reads it.
fs.copyFileSync(path.resolve(__dirname, "..", "fixtures", "overwritePack", "pfh5-two-tables.pack"), workshopModPath);

const emptyGame = {
  currentPreset: { name: "T6 fixture", mods: [], version: 2 }, presets: [], modUserData: {},
  loadOrderRules: [], disabledModLoadOrderRules: [], loadOrderRuleDisabledPacks: [],
};
const config = {
  configVersion: 3,
  currentGame: "wh3",
  gameFolderPaths: {
    wh3: { gamePath: gameRoot, dataFolder, contentFolder, customModFolders: [], modSourceOrder: ["data", "workshop"] },
    wh2: { customModFolders: [], modSourceOrder: ["data", "workshop"] },
    troy: { customModFolders: [], modSourceOrder: ["data", "workshop"] },
    threeKingdoms: { customModFolders: [], modSourceOrder: ["data", "workshop"] },
    attila: { customModFolders: [], modSourceOrder: ["data", "workshop"] },
    shogun2: { customModFolders: [], modSourceOrder: ["data", "workshop"] },
  },
  games: { wh3: emptyGame },
  alwaysEnabledModNames: [], hiddenModNames: [], ignoredMissingReqModNames: [],
};
fs.writeFileSync(path.join(userData, "config.json"), `${JSON.stringify(config, null, 2)}\n`);
const mod = {
  humanName: "T6 fixture", name: "t6-fixture.pack", path: workshopModPath, imgPath: "", workshopId: "900000001",
  isEnabled: true, modDirectory: workshopModDirectory, isInData: false, lastChanged: 0, lastChangedLocal: 0,
  loadOrder: 0, size: fs.statSync(workshopModPath).size, author: "", isDeleted: false, reqModIdToName: [],
  tags: [], categories: [], isSymbolicLink: false, isMovie: false, isInModding: false, creatorId: "", subscribed: 0,
};
const stagingOptions = {
  case: "staging-copy", captureMs: 15000, mods: [mod],
  launchOptions: {
    isMakeUnitsGeneralsEnabled: false, isSkipIntroMoviesEnabled: false, isScriptLoggingEnabled: false,
    isAutoStartCustomBattleEnabled: false, isAutoStartNewCampaignEnabled: false,
    isRemoveUnusedMixerFactionsEnabled: false, isClosedOnPlay: false,
    workshopModStagingMode: "copy", compressWorkshopModsOnStart: false,
    optimizeWorkshopModsOnStart: false, cleanUpWorkshopModStagingAfterGameExit: false,
    packDataOverwrites: {}, userFlowOptions: {},
  },
};
fs.writeFileSync(path.join(root, "staging-copy.options.json"), `${JSON.stringify(stagingOptions, null, 2)}\n`);
console.log(JSON.stringify({ root, gameRoot, dataFolder, contentFolder, userData, executable: path.join(gameRoot, "Warhammer3.exe"), modPath: workshopModPath }, null, 2));
