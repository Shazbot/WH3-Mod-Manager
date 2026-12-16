// Shared driver of the Visuals session parity tests (S17-0): loads the real `registerIpcMainListeners` under a mocked
// `electron` (the mock itself lives in each test file, because `vi.mock` must be hoisted there) and calls the
// handlers the way the renderer does. Also the canonical-JSON hashing and the PNG decoder the dumps use.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { vi } from "vitest";
import { asWritable } from "./writableAppData";
import { syncRustAppState } from "./rustAppState";

/** What the test file's electron mock records; the driver reads it. */
export interface DriverState {
  userData: string;
  handlers: Map<string, (...args: unknown[]) => unknown>;
  listeners: Map<string, (...args: unknown[]) => unknown>;
  /** The `whmm` scheme handler `registerAssetProtocol` installed (a `Request`-like in, a `Response` out). */
  protocolHandler?: (request: { url: string }) => Promise<Response> | Response;
}

export interface Mod {
  [key: string]: unknown;
  name: string;
  path: string;
  loadOrder?: number;
}

/** A mod record as the renderer holds it; `loadOrder` stays unset so the order is the pure name sort. */
export const makeMod = (modPath: string, loadOrder?: number): Mod => {
  const stat = fs.statSync(modPath);
  const name = path.basename(modPath);
  return {
    humanName: name.replace(/\.pack$/i, ""),
    name,
    path: modPath,
    imgPath: "",
    workshopId: "",
    isEnabled: true,
    modDirectory: path.dirname(modPath),
    isInData: path.dirname(modPath).toLowerCase().endsWith("\\data"),
    lastChanged: stat.mtimeMs,
    lastChangedLocal: stat.mtimeMs,
    loadOrder,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stat.size,
    isSymbolicLink: false,
    tags: [],
  };
};

/** Handlers that answer the backend's JSON text on success; the preload wrapper parses them. */
const PARSED_BY_PRELOAD: ReadonlySet<string> = new Set([
  "getVisualsUnitsData",
  "getVisualsUnitParts",
  "getUnitViewerCatalog",
  "searchVisualsFiles",
  "getVisualsVariantMeshCatalog",
  "getUnitViewerVariantMeshCatalog",
]);

export interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  /** The handler's answer as the main process gives it (the preload has not parsed it). */
  raw: (channel: string, ...args: unknown[]) => Promise<unknown>;
  /** Requests a `whmm://` URL through the protocol handler the app registered. */
  fetchProtocol: (url: string) => Promise<Response>;
  appData: any;
}

export interface LoadOptions {
  userData: string;
  allVanillaPackNames: string[];
  dataFolder: string;
  /** Skips the schema load (the off-path test has no addon to read it with). */
  skipSchema?: boolean;
  /** Receives what the handlers push to the main window (`webContents.send`); defaults to dropping it. */
  webContentsSend?: (channel: string, ...args: unknown[]) => void;
}

/** A fresh module graph with the listeners registered, as at app start but with no feature data built. */
export const loadFresh = async (state: DriverState, options: LoadOptions): Promise<Loaded> => {
  state.userData = options.userData;
  state.handlers.clear();
  state.listeners.clear();
  state.protocolHandler = undefined;
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  if (!options.skipSchema) await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: path.dirname(options.dataFolder),
    dataFolder: options.dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(options.allVanillaPackNames);
  const webContents = { send: options.webContentsSend ?? (() => undefined), isDestroyed: () => false };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  const mainWindow = quiet({ isDestroyed: () => false, webContents: quiet(webContents) });
  await syncRustAppState(options.userData);
  registerIpcMainListeners(mainWindow as never, false);
  const event = { sender: webContents, reply: () => undefined };
  // Kept per load: a later `loadFresh` replaces the shared maps, but this module graph (and its sessions) stays alive.
  const handlers = new Map(state.handlers);
  const protocolHandler = state.protocolHandler as DriverState["protocolHandler"];
  return {
    appData,
    raw: async (channel, ...args) => {
      const handler = handlers.get(channel);
      if (!handler) throw new Error(`no handler for ${channel}`);
      return handler(event, ...args);
    },
    call: async (channel, ...args) => {
      const handler = handlers.get(channel);
      if (!handler) throw new Error(`no handler for ${channel}`);
      const answer = await handler(event, ...args);
      // The preload parses these two handlers' JSON text (S17-2a); `window.api` answers objects.
      return PARSED_BY_PRELOAD.has(channel) ? parseAnswer(answer) : answer;
    },
    fetchProtocol: async (url) => {
      if (!protocolHandler) throw new Error("no protocol handler registered");
      return protocolHandler({ url });
    },
  };
};

/** Parses a handler answer: `getVisualsUnitsData` answers JSON text, the others plain objects. */
export const parseAnswer = (answer: unknown): any => (typeof answer === "string" ? JSON.parse(answer) : answer);

/** JSON with every object's keys sorted (arrays keep their order): the form every dump hashes. */
export const canonicalJson = (value: unknown): string => JSON.stringify(sortKeys(value));
const sortKeys = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, item]) => item !== undefined)
        .sort(([first], [second]) => (first < second ? -1 : first > second ? 1 : 0))
        .map(([key, item]) => [key, sortKeys(item)]),
    );
  }
  return value;
};

export const sha256 = (data: string | Uint8Array): string => createHash("sha256").update(data).digest("hex");
export const canonicalSha = (value: unknown): string => sha256(canonicalJson(value));

export interface DecodedPng {
  width: number;
  height: number;
  /** sha256 of the decoded RGBA bytes: what the Rust path must reproduce. */
  rgbaSha256: string;
  /** sha256 of the PNG file: information only (zlib level and implementation differ). */
  pngSha256: string;
  pngBytes: number;
}

/** Decodes the PNG the hover returns (RGBA8, filter 0 on every row, one or more IDAT chunks). */
export const decodePngRgba = (png: Uint8Array): DecodedPng => {
  const buffer = Buffer.from(png);
  if (buffer.length < 8 || buffer.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") throw new Error("not a PNG");
  let offset = 8;
  let width = 0;
  let height = 0;
  const idat: Buffer[] = [];
  while (offset + 8 <= buffer.length) {
    const length = buffer.readUInt32BE(offset);
    const type = buffer.toString("ascii", offset + 4, offset + 8);
    const data = buffer.subarray(offset + 8, offset + 8 + length);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      if (data[8] !== 8 || data[9] !== 6) throw new Error(`unexpected PNG format ${data[8]}/${data[9]}`);
    } else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    offset += 12 + length;
  }
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * 4;
  if (raw.length !== (stride + 1) * height) throw new Error(`PNG data length ${raw.length} for ${width}x${height}`);
  const rgba = Buffer.alloc(stride * height);
  for (let row = 0; row < height; row++) {
    if (raw[row * (stride + 1)] !== 0) throw new Error(`PNG row ${row} uses filter ${raw[row * (stride + 1)]}`);
    raw.copy(rgba, row * stride, row * (stride + 1) + 1, (row + 1) * (stride + 1));
  }
  return { width, height, rgbaSha256: sha256(rgba), pngSha256: sha256(buffer), pngBytes: buffer.length };
};

/** Every file under `root` as sorted `[relative path (forward slashes), size, sha256]`. */
export const hashTree = (root: string): Array<[string, number, string]> => {
  const out: Array<[string, number, string]> = [];
  const walk = (directory: string) => {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const full = path.join(directory, entry.name);
      if (entry.isDirectory()) walk(full);
      else {
        const data = fs.readFileSync(full);
        out.push([path.relative(root, full).replaceAll("\\", "/"), data.length, sha256(data)]);
      }
    }
  };
  if (fs.existsSync(root)) walk(root);
  return out.sort((first, second) => (first[0] < second[0] ? -1 : first[0] > second[0] ? 1 : 0));
};
