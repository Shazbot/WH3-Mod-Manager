import * as nodePath from "path";
import { runEsfRequest } from "../backend/esfRequests";
import { subscribeBackendEvents } from "../backend/main";
import type { MixerStartposProgress } from "../backend/bindings";
import { getSchemaFilePath } from "../schema";
import { isMixerPackName } from "./mixerPack";

const CAMPAIGN = "wh3_main_combi";
const CACHE_DIR_NAME = "mixer-startpos";
const WORKER_TIMEOUT_MS = 3 * 60 * 1000;

interface TrimOptions {
  /** Enabled mods in load order, Mixer included; later entries win file conflicts. */
  sortedMods: Mod[];
  /** Vanilla packs (db.pack) as passed to the start-game pack writer. */
  vanillaMods: Mod[];
  userDataPath: string;
  notify: (message: string, type?: ToastType) => void;
}

/**
 * The cached, trimmed Mixer Immortal Empires startpos file (every unused Mixer faction removed), or undefined when
 * there is nothing to do or it failed (a failure never blocks the launch). The backend (`mixer_startpos_trim`) decides,
 * builds and caches; this only turns its progress event and result into toasts and console lines.
 */
export const getTrimmedMixerStartpos = async (options: TrimOptions): Promise<string | undefined> => {
  try {
    const mixerMod = options.sortedMods.find((mod) => isMixerPackName(mod.name));
    return await runEsfRequest("mixer-startpos", WORKER_TIMEOUT_MS, "Timed out building the Mixer startpos", async (commands, requestId) => {
      const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
        if (name !== "mixer_startpos_progress") return;
        const progress = JSON.parse(payloadJson) as MixerStartposProgress;
        if (progress.requestId !== requestId) return;
        // The log line precedes the toast, as before.
        console.log(progress.log);
        options.notify(progress.message);
      });
      try {
        const result = await commands.mixerStartposTrim(
          {
            game: "wh3",
            schemaPath: getSchemaFilePath("wh3"),
            ...(mixerMod ? { mixerPath: mixerMod.path } : {}),
            sortedMods: options.sortedMods.map((mod) => ({
              name: mod.name,
              path: mod.path,
              hasStartpos: mod.hasStartpos,
              lastChangedLocal: mod.lastChangedLocal,
            })),
            vanillaPackPaths: options.vanillaMods.map((mod) => mod.path),
            cacheDir: nodePath.join(options.userDataPath, CACHE_DIR_NAME),
            campaign: CAMPAIGN,
          },
          requestId,
        );
        // Events are delivered on the main thread; let a progress event that raced the answer through first.
        await new Promise((resolve) => setImmediate(resolve));
        if (result.toast) options.notify(result.toast);
        for (const line of result.logs) console.log(line);
        return result.path ?? undefined;
      } finally {
        unsubscribe();
      }
    });
  } catch (error) {
    console.error("Failed to trim Mixer startpos:", error instanceof Error ? error.message : error);
    options.notify("Couldn't trim Mixer startpos; launching with Mixer's original", "warning");
    return undefined;
  }
};
