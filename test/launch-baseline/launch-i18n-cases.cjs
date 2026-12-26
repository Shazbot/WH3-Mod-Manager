// Builds the cases of `launch-i18n-golden.json` with i18next, configured like `src/configs/i18next.config.ts`
// (no escaping, fallback language `en`) but with the locale files loaded in memory. Run `node
// test/launch-baseline/launch-i18n-cases.cjs` to rewrite the golden; `test/launchI18nGolden.node.test.ts` compares.
const fs = require("node:fs");
const path = require("node:path");

const LOCALES = path.resolve(__dirname, "../../locales");
const KEYS = {
  automaticWorkshopStagingCleanupFailed: ["error"],
  automaticWorkshopStagingClearFailed: ["error"],
  automaticWorkshopStagingFailed: ["error"],
  automaticWorkshopStagingFolderSizeFailed: ["error"],
  automaticWorkshopStagingGameRunning: [],
  automaticWorkshopStagingInsufficientSpace: ["required", "available", "destination"],
  automaticWorkshopStagingOptimizeFailed: ["mod", "error"],
  automaticWorkshopStagingOptimizeUnavailable: [],
  automaticWorkshopStagingSymlinkUnavailable: [],
  automaticWorkshopStagingWarning: ["warning"],
  compressModsOnUploadFailed: ["mod", "error"],
  optimizeNowUpToDate: [],
  workshopOptimizerCacheBusy: [],
  workshopOptimizerCacheClearFailed: ["error"],
  workshopOptimizerReportMissing: [],
};
const PLURAL_KEY = "optimizerSummaryLine";
const PLURAL_VARS = ["size", "draws"];
const COUNTS = [
  0, 1, 2, 3, 4, 5, 6, 11, 12, 13, 14, 15, 21, 22, 25, 100, 101, 102, 111, 112, 1000000, 1000001, 2000000,
];
const VALUES = [
  {
    error: "disk full",
    mod: "My Mod.pack",
    warning: "w",
    required: "1.5 GB",
    available: "10 MB",
    destination: "C:\\Games\\whmm_copied_mods",
    size: "12.5 MB",
    draws: "340",
  },
  {
    error: "{{error}} $t(x) {{mod}}",
    mod: "Ünï ✓ 模组 😀",
    warning: "{{",
    required: "",
    available: "0 B",
    destination: "a/b",
    size: "1 KB",
    draws: "0",
  },
  {},
];

const load = async () => {
  const i18next = require("i18next").createInstance();
  const resources = {};
  for (const lng of fs.readdirSync(LOCALES).sort()) {
    const file = path.join(LOCALES, lng, "translation.json");
    if (fs.existsSync(file)) resources[lng] = { translation: JSON.parse(fs.readFileSync(file, "utf8")) };
  }
  await i18next.init({
    resources,
    interpolation: { escapeValue: false },
    fallbackLng: "en",
    lng: "en",
    initImmediate: false,
  });
  return { i18next, languages: Object.keys(resources) };
};

const buildCases = async () => {
  const { i18next, languages } = await load();
  const cases = [];
  for (const lng of languages) {
    const t = i18next.getFixedT(lng);
    for (const [key, names] of Object.entries(KEYS)) {
      for (const values of VALUES) {
        const vars = {};
        for (const name of names) if (name in values) vars[name] = values[name];
        cases.push({ lng, key, vars, expected: t(key, vars) });
      }
    }
    for (const count of COUNTS) {
      for (const values of VALUES) {
        const vars = {};
        for (const name of PLURAL_VARS) if (name in values) vars[name] = values[name];
        cases.push({ lng, key: PLURAL_KEY, count, vars, expected: t(PLURAL_KEY, { count, ...vars }) });
      }
    }
  }
  return { generatedWith: `i18next ${require("i18next/package.json").version}`, cases };
};

module.exports = { buildCases };

if (require.main === module) {
  buildCases().then((golden) => {
    const target = path.join(__dirname, "launch-i18n-golden.json");
    fs.writeFileSync(target, JSON.stringify(golden, null, 1) + "\n");
    console.log(`wrote ${golden.cases.length} cases to ${target}`);
  });
}
