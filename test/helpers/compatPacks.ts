// The pack set of the opt-in compat fidelity tests (the 14 profiling mods plus the vanilla packs). Read-only against
// the game and workshop folders. Paths only: the Rust `compat_check` command reads the packs itself.
import * as fs from "node:fs";
import * as path from "node:path";

const env = process.env;
export const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const WORKSHOP = "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
export const DEFAULT_MODS = [
  `${GAME_DIR}\\data\\!b_mixer.pack`,
  `${GAME_DIR}\\data\\pj_console.pack`,
  `${GAME_DIR}\\data\\pj_loadfile.pack`,
  `${WORKSHOP}\\2825728189\\ab_unwashed_masses.pack`,
  `${WORKSHOP}\\2873961274\\ovn_albion.pack`,
  `${WORKSHOP}\\2878423760\\!ak_kraka3.pack`,
  `${WORKSHOP}\\2899955636\\ovn_fimir.pack`,
  `${WORKSHOP}\\2927296206\\!ak_teb3.pack`,
  `${WORKSHOP}\\2927955021\\groovy_mct.pack`,
  `${WORKSHOP}\\3016830682\\ovn_dread_king.pack`,
  `${WORKSHOP}\\3030996759\\!scm_marienburg.pack`,
  `${WORKSHOP}\\3134922105\\ovn_araby.pack`,
  `${WORKSHOP}\\3149445431\\!audio_mixer.pack`,
  `${WORKSHOP}\\3236566964\\!scm_totn.pack`,
];

export interface CompatPackPaths {
  modPaths: string[];
  vanillaPackPaths: string[];
  /** The names `manifest.txt` lists (what `appData.allVanillaPackNames` holds in the app). */
  allVanillaPackNames: string[];
}

/** Resolves the profiling mods that exist and the vanilla packs the compat check reads (sorted, audio left out). */
export function resolveCompatPackPaths(say: (line: string) => void = () => undefined): CompatPackPaths {
  const dataFolder = path.join(GAME_DIR, "data");
  const manifest = fs.readFileSync(path.join(dataFolder, "manifest.txt"), "utf8");
  const allVanillaPackNames = [
    ...new Set(
      manifest
        .split("\n")
        .map((line) => line.match(/([^\s]+)/)?.[1])
        .filter((name): name is string => !!name && name.endsWith(".pack")),
    ),
  ];
  const vanillaPackPaths = allVanillaPackNames
    .filter((n) => n.startsWith("local_en") || (!n.startsWith("audio_") && !n.startsWith("local_")))
    .map((n) => path.join(dataFolder, n))
    .toSorted((a, b) => a.localeCompare(b))
    .filter((p) => fs.existsSync(p));
  const modPaths = (env.WHMM_PROFILE_MODS ? env.WHMM_PROFILE_MODS.split(";") : DEFAULT_MODS).filter((p) => {
    const ok = fs.existsSync(p);
    if (!ok) say(`MISSING MOD (skipped): ${p}`);
    return ok;
  });
  return { modPaths, vanillaPackPaths, allVanillaPackNames };
}
