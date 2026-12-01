// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the campaign
// map handlers (S3e): the `esf_map` arguments, the cache file names, the slot template resource lookup `readSaveForMap`
// needs and the answer text. Kept free of Electron so they can be unit tested. Same shape as `./buildings`.
import * as nodePath from "path";
import type { EsfMapArgs, EsfMapDiplomacyIcon, VanillaPackIndexArg } from "./bindings";

/** The undecorated payload of the last map, in the user data folder. (The retired `esf-map-data-cache.bin` is not read.) */
export const ESF_MAP_PAYLOAD_CACHE_FILE = "esf-map-payload-cache.bin";
/** The effective startpos slot template rows. (The retired `startpos-region-slot-templates-cache.bin` is not read.) */
export const STARTPOS_SLOT_TEMPLATES_CACHE_FILE = "startpos-slot-templates.bin";
/** The content-addressed PNG files the `whmm://map-cache/` protocol serves. */
export const ESF_MAP_IMAGE_DIR = "esf-map-images";

export const esfMapPayloadCachePath = (userDataPath: string) => nodePath.join(userDataPath, ESF_MAP_PAYLOAD_CACHE_FILE);
export const startposSlotTemplatesCachePath = (userDataPath: string) =>
  nodePath.join(userDataPath, STARTPOS_SLOT_TEMPLATES_CACHE_FILE);
export const esfMapImageDir = (userDataPath: string) => nodePath.join(userDataPath, ESF_MAP_IMAGE_DIR);

export interface EsfMapInputs {
  game: string;
  dataFolder: string;
  /** `getVanillaPackPathsInLoadOrder()`. */
  vanillaPackPaths: string[];
  /** `getVanillaLocalisationPackPaths(.., true)`: the English text layer of the map. */
  englishLocalizationPackPaths: string[];
  /** Required: null only when no index can exist; identity + null path when it is not confirmed. */
  vanillaPackIndex: VanillaPackIndexArg | null;
  /** In `sortByNameAndLoadOrder` order (the last one wins). */
  sortedMods: ReadonlyArray<{ path: string }>;
  campaign?: string;
  buildingsSignature: string;
  iconGeneration: number;
  /** In the order the renderer gets them. */
  diplomacyIconUrls: Record<string, string>;
  appVersion: string;
  userDataPath: string;
}

export const buildEsfMapArgs = (inputs: EsfMapInputs): EsfMapArgs => ({
  build: {
    game: inputs.game,
    dataFolder: inputs.dataFolder,
    vanillaPackPaths: inputs.vanillaPackPaths,
    englishLocalizationPackPaths: inputs.englishLocalizationPackPaths,
    vanillaPackIndex: inputs.vanillaPackIndex,
    mods: inputs.sortedMods.map((mod) => ({ path: mod.path })),
    ...(inputs.campaign ? { campaign: inputs.campaign } : {}),
  },
  buildingsSignature: inputs.buildingsSignature,
  iconGeneration: inputs.iconGeneration,
  diplomacyIconUrls: Object.entries(inputs.diplomacyIconUrls).map(([key, url]): EsfMapDiplomacyIcon => ({ key, url })),
  appVersion: inputs.appVersion,
  cachePath: esfMapPayloadCachePath(inputs.userDataPath),
  imageDir: esfMapImageDir(inputs.userDataPath),
});

/** `readSaveForMap`'s lookup: the lower cased slot template key to its resource (a later row wins). */
export const slotTemplateResourceMap = (
  resources: ReadonlyArray<{ key: string; resource: string }>,
): Record<string, string> =>
  Object.fromEntries(
    resources.filter((row) => row.key && row.resource).map((row) => [row.key.toLowerCase(), row.resource]),
  );

/** The `getEsfMap` answer: the backend's payload text, parsed by the preload. */
export const esfMapResponseText = (payloadJson: string) => `{"success":true,"map":${payloadJson}}`;
