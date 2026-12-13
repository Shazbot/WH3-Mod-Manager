// S22-1: drives the Rust ESF commands (`mixer_startpos_trim`, `campaign_save_read`, `campaign_save_write`) through a real
// `NativeBackend`, and does in the test what the S22-2 adapters will do with their results: print the `logs`, show the
// toasts and compose the error texts, so the goldens of S22-0 can compare event for event.
import * as fs from "node:fs";
import * as path from "node:path";
import { toBackendCommandError } from "../../src/backend/client";
import { isMixerPackName } from "../../src/mixerStartpos/mixerPack";
import { getNativeBinding, type NativeBackendHandle } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore";
import { DBNameToDBVersions, getSchemaFilePath, initializeAllSchemaForGame } from "../../src/schema";
import { metadata, table } from "./visualsUnitsWorld";

interface Captured {
  name: string;
  payload: Record<string, unknown>;
}

let backend: NativeBackendHandle | undefined;
const captured: Captured[] = [];
const listeners = new Set<(name: string, payloadJson: string) => void>();
let counter = 0;

/** What `subscribeBackendEvents` is in the Mixer adapter tests: every event of this helper's backend. */
export const subscribeRustEvents = (listener: (name: string, payloadJson: string) => void): (() => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export const rustBackend = (): NativeBackendHandle => {
  if (backend) return backend;
  const binding = getNativeBinding();
  if (!binding) throw new Error("The native addon is not available");
  backend = new binding.NativeBackend(
    (name, payloadJson) => {
      captured.push({ name, payload: JSON.parse(payloadJson) as Record<string, unknown> });
      for (const listener of [...listeners]) listener(name, payloadJson);
    },
    () => undefined,
  );
  return backend;
};

export const nextRequestId = (prefix: string) => `${prefix}-${counter++}`;

/** Runs a command; a rejection becomes a `BackendCommandError` (`code`, `message`). */
export const runCommand = async <T>(name: string, args: unknown, requestId?: string): Promise<T> => {
  try {
    return JSON.parse(await rustBackend().command(name, JSON.stringify(args), requestId ?? null)) as T;
  } catch (error) {
    throw toBackendCommandError(error);
  }
};

/** The events of one request, once the event queue has drained (they are delivered on the main thread). */
export const takeEvents = async (requestId: string, name: string): Promise<Array<Record<string, unknown>>> => {
  await new Promise((resolve) => setImmediate(resolve));
  const mine = captured.filter((e) => e.name === name && e.payload.requestId === requestId);
  for (const e of mine) captured.splice(captured.indexOf(e), 1);
  return mine.map((e) => e.payload);
};

export interface MixerWorldLike {
  sortedMods: Array<{ name: string; path: string; hasStartpos?: boolean; lastChangedLocal?: number | null }>;
  vanillaMods: Array<{ path: string }>;
  userData: string;
}

export interface MixerTrimResult {
  status: "none" | "overridden" | "cached" | "built";
  reason?: string;
  modName?: string;
  toast?: string;
  path?: string;
  keyCount?: number;
  mixerKeyCount?: number;
  removedCount?: number;
  keptRegionOwners?: string[];
  logs: string[];
}

/** What `getTrimmedMixerStartpos` will be after S22-2, with the toasts and logs written as events. */
export const rustMixerTrim = async (
  world: MixerWorldLike,
  push: (event: string) => void,
): Promise<Buffer | undefined> => {
  const requestId = nextRequestId("s22-mixer");
  const mixer = world.sortedMods.find((mod) => isMixerPackName(mod.name));
  const args = {
    game: "wh3",
    schemaPath: getSchemaFilePath("wh3"),
    ...(mixer ? { mixerPath: mixer.path } : {}),
    sortedMods: world.sortedMods.map((mod) => ({
      name: mod.name,
      path: mod.path,
      hasStartpos: mod.hasStartpos,
      lastChangedLocal: mod.lastChangedLocal,
    })),
    vanillaPackPaths: world.vanillaMods.map((mod) => mod.path),
    cacheDir: path.join(world.userData, "mixer-startpos"),
    campaign: "wh3_main_combi",
  };
  let outcome: { result: MixerTrimResult } | { error: Error };
  try {
    outcome = { result: await runCommand<MixerTrimResult>("mixer_startpos_trim", args, requestId) };
  } catch (error) {
    outcome = { error: error as Error };
  }
  // The progress event came first: its log line, then the toast.
  for (const progress of await takeEvents(requestId, "mixer_startpos_progress")) {
    push(`log:${String(progress.log)}`);
    push(`toast:info:${String(progress.message)}`);
  }
  if ("error" in outcome) {
    push(`error:Failed to trim Mixer startpos: ${outcome.error.message}`);
    push("toast:warning:Couldn't trim Mixer startpos; launching with Mixer's original");
    return undefined;
  }
  const { result } = outcome;
  if (result.toast) push(`toast:info:${result.toast}`);
  for (const line of result.logs) push(`log:${line}`);
  return result.path ? fs.readFileSync(result.path) : undefined;
};

/**
 * A Buildings model whose `slot_templates_tables` holds `resources` (lower case key -> resource), so
 * `campaign_save_read` can resolve them by signature like `readSaveForMap` does. Returns the model signature.
 */
export const buildSlotTemplateModel = async (
  directory: string,
  resources: Record<string, string>,
): Promise<string> => {
  await initializeAllSchemaForGame("wh3");
  const schemaFor = (name: string) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  };
  fs.mkdirSync(directory, { recursive: true });
  const dbPack = path.join(directory, "db.pack");
  await writeRawPack(
    dbPack,
    [table(schemaFor, "slot_templates_tables", Object.entries(resources).map(([key, resource]) => ({ key, resource })), "data__")],
    metadata,
  );
  const built = await runCommand<{ signature: string }>("buildings_build", {
    game: "wh3",
    language: "en",
    schemaPath: getSchemaFilePath("wh3"),
    dbPackPath: dbPack,
    vanillaTablePackPaths: [dbPack],
    vanillaPackIndex: null,
    vanillaPackPaths: [dbPack],
    mods: [],
    startposSlotTemplateRows: [],
    modelCachePath: path.join(directory, "model.bin"),
    cachePath: path.join(directory, "core.bin"),
    appVersion: "s22-test",
  });
  return built.signature;
};
