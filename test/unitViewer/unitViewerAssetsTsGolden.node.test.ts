// S18-0 golden, run by S18-2 against the Rust path: the Unit Viewer asset behaviour frozen from the TypeScript (0ae0f26d).
// Runs the REAL handlers of `registerIpcMainListeners` and the REAL `registerAssetProtocol` (under a mocked `electron`) over the
// synthetic world of test/helpers/unitViewerAssetsWorld.ts, and compares the result with
// test/fixtures/unitViewerAssetsSyntheticGolden.json. Not gated; needs the addon (the catalog needs `unit_viewer_build`).
//
// S18-2: the handlers now answer from the Rust backend, so the run is compared with `ts` plus `expectedRust.overrides`,
// under the rules (D-PNG, D-RESOLVED-ORDER, `logged` ignored). Pack read counts are not observable through the addon and
// are not compared (the Rust tests assert them). The golden file is never regenerated.
// The golden has two blocks. `ts` is what the TypeScript did, frozen. `expectedRust` lists, per path
// (`<section>/<session>/<case>`), the answers the Rust path gives where a decision of plan 14 changes them, each naming
// its decision; `rules` are comparison rules, `rustOnly` are expectations the TypeScript cannot show. Decisions:
//   D-PRIORITY          the first sorted mod wins (`!!a`, then `!a`, then `b`), then vanilla last-of-manifest first. TS already
//                       does this: `checks` asserts it from the bodies, the golden shows no change.
//   D-UNREADABLE        a mod pack with a damaged index is skipped: what TS answers with 500 or `{success:false}` resolves from
//                       the next pack or gives 404.
//   D-RESOLVED-ORDER    prewarm `resolved` is compared as a set.
//   D-PNG               the bytes of a PNG made from a DDS are not compared, the decoded RGBA is.
//   D-PREWARM-COALESCE  (rustOnly) prewarm and a concurrent protocol request read each file once.
//   D-RESET-RULE        (rustOnly) same game and data folder keeps every session; another game or data folder expires them.
//   SESSION-EVICTION    (rustOnly) the oldest created session is evicted, as in `ts.sessionCap`.
// With WHMM_NATIVE=off it checks that the catalog answers the native-addon error.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

import { unitAssetUrl } from "../../src/assetUrls";
import {
  ASSET_MOD_FILES,
  ASSET_VANILLA_PACK_NAMES,
  buildAssetsWorld,
  buildBigWorld,
  G,
  tagOf,
  type AssetsWorld,
} from "../helpers/unitViewerAssetsWorld";
import {
  decodePngRgba,
  loadFresh,
  makeMod,
  parseAnswer,
  sha256,
  type DriverState,
  type Loaded,
  type Mod,
} from "../helpers/visualsSessionDriver";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { getNativeBinding } from "../../src/native/loader";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : path.join(state.userData, name)),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    // The `whmm` scheme handler is kept: the unit-asset requests run through the real protocol code.
    protocol: {
      handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response> | Response) => {
        state.protocolHandler = fn;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});

// test/setup/node.ts stubs this module for every test; the handlers need the real one.
vi.unmock("../../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});

const env = process.env;
const OFF = env.WHMM_NATIVE === "off";
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/unitViewerAssetsSyntheticGolden.json");
const ROOT = path.join(os.tmpdir(), "s18-0", `golden-${process.pid}`);
const driverState = state as DriverState;

const enc = encodeURIComponent;

// ---- helpers -------------------------------------------------------------------------------------------------------
const consoleErrors: unknown[][] = [];
let restoreConsole: Array<() => void> = [];
beforeAll(() => {
  const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
  const error = vi.spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    consoleErrors.push(args);
  });
  restoreConsole = [() => log.mockRestore(), () => error.mockRestore()];
});
afterAll(() => {
  for (const restore of restoreConsole) restore();
});

/** The temp root and session ids differ per run: replaced by `<root>` and `S:<label>`. */
const makeNorm = (ids: Record<string, string>) => (value: unknown) => {
  let json = JSON.stringify(value ?? null);
  json = json.split(JSON.stringify(ROOT).slice(1, -1)).join("<root>");
  for (const [id, label] of Object.entries(ids))
    json = json.split(enc(id)).join(`S:${label}`).split(id).join(`S:${label}`);
  return JSON.parse(json);
};

interface Rec {
  status: number;
  contentType: string | null;
  cacheControl: string | null;
  bytes?: number;
  sha256?: string;
  bodyText?: string;
  /** A DDS answered as PNG: the decoded pixels are the comparison, the PNG bytes are information. */
  rgbaSha256?: string;
  width?: number;
  height?: number;
  logged?: string;
  info?: { pngSha256: string; pngBytes: number };
}

/** One protocol request: status, headers, the body's hash, and the decoded pixels for a DDS answered as PNG. */
const fetchRecord = async (loaded: Loaded, url: string, asDds: boolean): Promise<Rec> => {
  consoleErrors.length = 0;
  const response = await loaded.fetchProtocol(url);
  const body = Buffer.from(await response.arrayBuffer());
  const rec: Rec = {
    status: response.status,
    contentType: response.headers.get("content-type"),
    cacheControl: response.headers.get("cache-control"),
  };
  if (response.status === 200 && asDds) {
    const png = decodePngRgba(body);
    rec.rgbaSha256 = png.rgbaSha256;
    rec.width = png.width;
    rec.height = png.height;
    rec.info = { pngSha256: png.pngSha256, pngBytes: png.pngBytes };
  } else {
    rec.bytes = body.length;
    rec.sha256 = sha256(body);
    if (response.status === 200 && body.length <= 120) rec.bodyText = body.toString("utf8");
  }
  if (consoleErrors.length > 0) {
    const [first, , error] = consoleErrors[0] ?? [];
    rec.logged = `${String(first)} ${error instanceof Error ? `${error.name}: ${error.message}` : String(error)}`;
  }
  return rec;
};

/** Runs a block of work. The TypeScript counted its pack reads here; the Rust backend's are not observable, so `reads` is empty. */
const readsDuring = async <T>(work: () => Promise<T>): Promise<{ result: T; reads: Record<string, number> }> => ({
  result: await work(),
  reads: {},
});

const schemaFor = (name: string) => {
  const versions = DBNameToDBVersions.wh3[name];
  if (!versions?.length) throw new Error(`no schema for ${name}`);
  return versions[0];
};

// ---- the cases -----------------------------------------------------------------------------------------------------
interface Case {
  id: string;
  /** A path through `unitAssetUrl` (normalised and encoded as the app does). */
  path?: string;
  /** A hand-made URL for the cases the app never builds. */
  url?: (sessionId: string) => string;
  /** The request names a `.dds`: a 200 answers a PNG. */
  dds?: boolean;
}
const hit = (id: string, assetPath: string): Case => ({ id, path: assetPath, dds: /\.dds$/i.test(assetPath) });
const rawUrl = (id: string, tail: (sid: string) => string): Case => ({
  id,
  url: (sid) => `whmm://unit-asset/${tail(sid)}`,
});

const PROTOCOL_CASES: Case[] = [
  // priority: `!!a` over `!a` over `b` over vanilla; spellings; case variants
  hit("icon_all", `${G}icon_all.png`),
  hit("icon_all_upper_spelling", `UI\\Golden\\ICON_ALL.PNG`),
  hit("icon_all_forward_slashes", `ui/golden/icon_all.png`),
  hit("icon_all_leading_backslash", `\\${G}icon_all.png`),
  hit("icon_all_padded", `  ${G}icon_all.png  `),
  hit("icon_all_double_backslashes", `ui\\\\golden\\\\icon_all.png`),
  rawUrl("icon_all_raw_upper_url", (sid) => `${enc(sid)}/${enc(`UI\\Golden\\ICON_ALL.PNG`)}`),
  hit("icon_only_a1", `${G}icon_only_a1.png`),
  hit("icon_vanilla_only", `${G}icon_vanilla_only.png`),
  hit("across_mod_spellings", `${G}across.png`),
  hit("vanilla_case_variants", `${G}vcase.png`),
  hit("duplicate_spellings_in_one_pack", `${G}dup.png`),
  hit("case_only_in_b", `${G}case_b.png`),
  hit("upper_in_vanilla", `${G}mime\\upper.png`),
  // candidates: no extension, then .png, .webp, .jpg
  hit("noext_resolves_png", `${G}cand_png`),
  hit("noext_resolves_webp", `${G}cand_webp`),
  hit("noext_resolves_jpg", `${G}cand_jpg`),
  hit("noext_png_before_webp", `${G}cand_both`),
  hit("asked_webp_stored_png", `${G}ask_webp.webp`),
  hit("asked_jpg_stored_png", `${G}cand_png.jpg`),
  hit("asked_jpeg_stored_jpg", `${G}jpeg_ask.jpeg`),
  hit("mod_webp_beats_vanilla_png", `${G}prio.png`),
  // MIME types
  hit("mime_png", `${G}mime\\m.png`),
  hit("mime_jpg", `${G}mime\\m.jpg`),
  hit("mime_jpeg", `${G}mime\\m.jpeg`),
  hit("mime_webp", `${G}mime\\m.webp`),
  hit("mime_gif", `${G}mime\\m.gif`),
  hit("mime_bmp", `${G}mime\\m.bmp`),
  hit("mime_svg", `${G}mime\\m.svg`),
  hit("mime_unknown_xyz", `${G}mime\\m.xyz`),
  hit("mime_tga", `${G}mime\\m.tga`),
  hit("mime_no_extension", `${G}mime\\noext`),
  hit("mime_noext_request_resolves_png", `${G}mime\\m`),
  // zero bytes, misses
  hit("zero_byte_png", `${G}zero.png`),
  hit("zero_byte_dds", `${G}dds\\zero.dds`),
  hit("missing", `${G}missing.png`),
  hit("excluded_by_prefix_audio", `${G}audio_only.png`),
  hit("literal_mask_path", "mask_path"),
  hit("dotdot", "..\\..\\x.png"),
  // DDS
  hit("dds_bc1", `${G}dds\\bc1.dds`),
  hit("dds_bc2_non_square", `${G}dds\\bc2.dds`),
  hit("dds_bc3_non_square", `${G}dds\\bc3.dds`),
  hit("dds_bc7_non_power_of_two", `${G}dds\\bc7.dds`),
  hit("dds_dxt5_fourcc", `${G}dds\\dxt5.dds`),
  hit("dds_first_mod_wins", `${G}dds\\mod_over.dds`),
  hit("dds_bc4_unsupported", `${G}dds\\bc4_unsupported.dds`),
  hit("dds_truncated", `${G}dds\\bc1_truncated.dds`),
  // URL shapes
  { id: "unknown_session", url: () => `whmm://unit-asset/no-such-session/${enc(`${G}icon_all.png`)}` },
  rawUrl("no_segments", (sid) => enc(sid)),
  rawUrl("no_asset_segment", (sid) => `${enc(sid)}/`),
  rawUrl("empty_session_segment", () => `/${enc(`${G}icon_all.png`)}`),
  rawUrl("blank_path", (sid) => `${enc(sid)}/%20`),
  rawUrl("extra_segment_ignored", (sid) => `${enc(sid)}/${enc(`${G}icon_all.png`)}/extra`),
  rawUrl("malformed_escape", (sid) => `${enc(sid)}/%E0%A4%A`),
  rawUrl("malformed_escape_in_session", () => `%E0%A4%A/${enc(`${G}icon_all.png`)}`),
];

const runProtocolCases = async (loaded: Loaded, sessionId: string): Promise<Record<string, Rec>> => {
  const out: Record<string, Rec> = {};
  for (const item of PROTOCOL_CASES) {
    const url = item.url ? item.url(sessionId) : unitAssetUrl(sessionId, item.path ?? "");
    out[item.id] = await fetchRecord(loaded, url, !!item.dds);
  }
  return out;
};

// ---- scenarios -----------------------------------------------------------------------------------------------------
let userDataCounter = 0;
const open = async (world: AssetsWorld, vanilla = ASSET_VANILLA_PACK_NAMES): Promise<Loaded> => {
  const userData = path.join(ROOT, `userdata-${userDataCounter++}`);
  fs.mkdirSync(userData, { recursive: true });
  return loadFresh(driverState, { userData, allVanillaPackNames: vanilla, dataFolder: world.dataFolder });
};
const catalog = async (loaded: Loaded, mods: Mod[]) => {
  loaded.appData.enabledMods = mods;
  const answer = parseAnswer(await loaded.call("getUnitViewerCatalog", mods));
  if (!answer.success) throw new Error(`catalog failed: ${answer.error}`);
  return answer as { sessionId: string; groups: Array<{ units: Array<{ key: string; unitCardPath?: string }> }> };
};
const CLEAN = [ASSET_MOD_FILES.a2, ASSET_MOD_FILES.a1, ASSET_MOD_FILES.b];
const modsOf = (world: AssetsWorld, names: string[]) => names.map((name) => makeMod(world.assetMods[name]));

/** Section 1: every protocol case against a session of clean mods and one that includes the damaged mod. */
const protocolScenario = async (world: AssetsWorld) => {
  const loaded = await open(world);
  const clean = await catalog(loaded, modsOf(world, CLEAN));
  const damaged = await catalog(loaded, modsOf(world, [...CLEAN, ASSET_MOD_FILES.damaged]));
  const norm = makeNorm({ [clean.sessionId]: "clean", [damaged.sessionId]: "damaged" });
  const cleanCold = await readsDuring(() => runProtocolCases(loaded, clean.sessionId));
  const cleanWarm = await readsDuring(() => runProtocolCases(loaded, clean.sessionId));
  const damagedCold = await readsDuring(() => runProtocolCases(loaded, damaged.sessionId));
  return norm({
    clean: cleanCold.result,
    damaged: damagedCold.result,
    warmClean: {
      sameAnswers: JSON.stringify(cleanWarm.result) === JSON.stringify(cleanCold.result),
      reads: cleanWarm.reads,
    },
    coldReads: { clean: cleanCold.reads, damaged: damagedCold.reads },
  });
};

const DETAIL_UNITS = ["u_inf", "u_lord", "u_dummy", "no_such_unit"];
const detailsScenario = async (world: AssetsWorld) => {
  const loaded = await open(world);
  const clean = await catalog(loaded, modsOf(world, CLEAN));
  const damaged = await catalog(loaded, modsOf(world, [...CLEAN, ASSET_MOD_FILES.damaged]));
  const norm = makeNorm({ [clean.sessionId]: "clean", [damaged.sessionId]: "damaged" });
  const one = async (sessionId: string, unitKey: string) => {
    const answer = parseAnswer(await loaded.call("getUnitViewerDetails", sessionId, unitKey));
    const icons: Record<string, unknown> = {};
    for (const [iconPath, url] of Object.entries((answer.icons ?? {}) as Record<string, string>))
      icons[iconPath] = { url, response: await fetchRecord(loaded, url, false) };
    return {
      success: answer.success,
      error: answer.error,
      unitKey: answer.unit?.key,
      icons: answer.success ? icons : undefined,
    };
  };
  const out: Record<string, Record<string, unknown>> = { clean: {}, damaged: {} };
  for (const unitKey of DETAIL_UNITS) out.clean[unitKey] = await one(clean.sessionId, unitKey);
  for (const unitKey of DETAIL_UNITS) out.damaged[unitKey] = await one(damaged.sessionId, unitKey);
  out.clean.unknown_session = await one("no-such-session", "u_inf");
  return norm(out);
};

const PREWARM_LIST: string[] = [
  `${G}icon_all.png`,
  `UI/Golden/ICON_ALL.PNG`,
  `${G}icon_all.png`,
  `${G}icon_only_a1.png`,
  `${G}vcase.png`,
  `${G}cand_png`,
  `${G}missing.png`,
  `${G}audio_only.png`,
  "",
  "   ",
  `${G}dds\\bc1.dds`,
  `${G}dds\\bc4_unsupported.dds`,
  `${G}zero.png`,
];
const prewarmScenario = async (world: AssetsWorld) => {
  const loaded = await open(world);
  const clean = await catalog(loaded, modsOf(world, CLEAN));
  const damaged = await catalog(loaded, modsOf(world, [...CLEAN, ASSET_MOD_FILES.damaged]));
  const norm = makeNorm({ [clean.sessionId]: "clean", [damaged.sessionId]: "damaged" });
  const sorted = (items: string[]) => [...items].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const summarize = (answer: { success: boolean; error?: string; resolved?: string[] }) => ({
    success: answer.success,
    error: answer.error,
    resolved: answer.resolved,
    resolvedSorted: answer.resolved ? sorted(answer.resolved) : undefined,
  });
  const out: Record<string, Record<string, unknown>> = { clean: {}, damaged: {} };
  // the whole list in a clean session, then the same bytes through the protocol (no more reads)
  const full = await readsDuring(() => loaded.call("prewarmUnitViewerAssets", clean.sessionId, PREWARM_LIST));
  out.clean.full = { ...summarize(full.result), reads: full.reads };
  const after = await readsDuring(() =>
    Promise.all(
      [`${G}icon_all.png`, `${G}cand_png`, `${G}dds\\bc1.dds`].map((assetPath) =>
        fetchRecord(loaded, unitAssetUrl(clean.sessionId, assetPath), /\.dds$/i.test(assetPath)),
      ),
    ),
  );
  out.clean.protocolAfterPrewarm = { responses: after.result, reads: after.reads };
  out.clean.again = summarize(await loaded.call("prewarmUnitViewerAssets", clean.sessionId, PREWARM_LIST));
  out.clean.duplicate_spellings = summarize(
    await loaded.call("prewarmUnitViewerAssets", clean.sessionId, [
      `${G}across.png`,
      `UI\\Golden\\Across.PNG`,
      `ui/golden/across.png`,
    ]),
  );
  out.clean.empty_list = summarize(await loaded.call("prewarmUnitViewerAssets", clean.sessionId, []));
  out.clean.undefined_list = summarize(await loaded.call("prewarmUnitViewerAssets", clean.sessionId, undefined));
  out.clean.unknown_session = summarize(
    await loaded.call("prewarmUnitViewerAssets", "no-such-session", [`${G}icon_all.png`]),
  );
  // the damaged session: the full list reaches the damaged mod, a list the mods answer does not
  out.damaged.full = summarize(await loaded.call("prewarmUnitViewerAssets", damaged.sessionId, PREWARM_LIST));
  out.damaged.answered_by_mods = summarize(
    await loaded.call("prewarmUnitViewerAssets", damaged.sessionId, [`${G}icon_all.png`, `${G}icon_only_a1.png`]),
  );
  out.damaged.vanilla_only = summarize(
    await loaded.call("prewarmUnitViewerAssets", damaged.sessionId, [`${G}icon_vanilla_only.png`]),
  );
  out.damaged.missing_only = summarize(
    await loaded.call("prewarmUnitViewerAssets", damaged.sessionId, [`${G}missing.png`]),
  );
  // the same lists in a clean session, for the D-UNREADABLE expectations
  out.clean.answered_by_mods = summarize(
    await loaded.call("prewarmUnitViewerAssets", clean.sessionId, [`${G}icon_all.png`, `${G}icon_only_a1.png`]),
  );
  out.clean.vanilla_only = summarize(
    await loaded.call("prewarmUnitViewerAssets", clean.sessionId, [`${G}icon_vanilla_only.png`]),
  );
  out.clean.missing_only = summarize(
    await loaded.call("prewarmUnitViewerAssets", clean.sessionId, [`${G}missing.png`]),
  );
  return norm(out);
};

/** What the TypeScript does when a prewarm and protocol requests overlap (read counts per file). */
const concurrencyScenario = async (world: AssetsWorld) => {
  const loaded = await open(world);
  const mods = modsOf(world, CLEAN);
  const request = (sessionId: string, assetPath: string) =>
    fetchRecord(loaded, unitAssetUrl(sessionId, assetPath), false);
  const m = (name: string) => `${G}mime\\${name}`;
  const out: Record<string, unknown> = {};
  const fresh = async () => (await catalog(loaded, mods)).sessionId;
  {
    const sid = await fresh();
    const run = await readsDuring(() => Promise.all(Array.from({ length: 8 }, () => request(sid, m("m.gif")))));
    out.burst_same_file = { statuses: run.result.map((r) => r.status), reads: run.reads };
  }
  {
    const sid = await fresh();
    const run = await readsDuring(async () => {
      const prewarm = loaded.call("prewarmUnitViewerAssets", sid, [m("m.bmp"), m("m.svg")]);
      const served = request(sid, m("m.bmp"));
      return { prewarm: await prewarm, served: await served };
    });
    out.prewarm_then_request_same_tick = {
      resolved: [...run.result.prewarm.resolved].sort(),
      status: run.result.served.status,
      reads: run.reads,
    };
  }
  {
    const sid = await fresh();
    const run = await readsDuring(async () => {
      const served = request(sid, m("m.tga"));
      const prewarm = loaded.call("prewarmUnitViewerAssets", sid, [m("m.tga"), m("m.xyz")]);
      return { prewarm: await prewarm, served: await served };
    });
    out.request_then_prewarm_same_tick = {
      resolved: [...run.result.prewarm.resolved].sort(),
      status: run.result.served.status,
      reads: run.reads,
    };
  }
  {
    const sid = await fresh();
    const run = await readsDuring(async () => {
      const first = loaded.call("prewarmUnitViewerAssets", sid, [m("m.png"), m("m.jpg")]);
      const second = loaded.call("prewarmUnitViewerAssets", sid, [m("m.jpg"), m("m.webp")]);
      return { first: await first, second: await second };
    });
    out.overlapping_prewarms = {
      first: [...run.result.first.resolved].sort(),
      second: [...run.result.second.resolved].sort(),
      reads: run.reads,
    };
  }
  return out;
};

/** A third catalog expires the first session (the oldest created). */
const capScenario = async (world: AssetsWorld) => {
  const loaded = await open(world);
  const mods = modsOf(world, CLEAN);
  const sessions = [await catalog(loaded, mods), await catalog(loaded, mods)];
  const answers = async (sid: string) => ({
    details: parseAnswer(await loaded.call("getUnitViewerDetails", sid, "u_inf")),
    prewarm: parseAnswer(await loaded.call("prewarmUnitViewerAssets", sid, [`${G}icon_all.png`])),
    protocol: (await fetchRecord(loaded, unitAssetUrl(sid, `${G}icon_all.png`), false)).status,
  });
  const summary = (value: { details: any; prewarm: any; protocol: number }) => ({
    details: { success: value.details.success, error: value.details.error },
    prewarm: { success: value.prewarm.success, error: value.prewarm.error, resolved: value.prewarm.resolved },
    protocol: value.protocol,
  });
  const out: Record<string, unknown> = {
    twoSessions: [summary(await answers(sessions[0].sessionId)), summary(await answers(sessions[1].sessionId))],
  };
  sessions.push(await catalog(loaded, mods));
  const afterThird = [];
  for (const session of sessions) afterThird.push(summary(await answers(session.sessionId)));
  out.afterThird = afterThird;
  sessions.push(await catalog(loaded, mods));
  const afterFourth = [];
  for (const session of sessions) afterFourth.push(summary(await answers(session.sessionId)));
  out.afterFourth = afterFourth;
  return makeNorm(Object.fromEntries(sessions.map((session, index) => [session.sessionId, `s${index + 1}`])))(out);
};

/** The 64 MiB insertion-order LRU, with files generated into the temp folder. */
const evictionScenario = async (world: AssetsWorld) => {
  const big = buildBigWorld(path.join(ROOT, "big"));
  try {
    const loaded = await open(world);
    const session = await catalog(loaded, [makeMod(big.file)]);
    const norm = makeNorm({ [session.sessionId]: "big" });
    const step = async (label: string, assetPath: string) => {
      const run = await readsDuring(() => fetchRecord(loaded, unitAssetUrl(session.sessionId, assetPath), false));
      return {
        label,
        path: assetPath,
        status: run.result.status,
        bytes: run.result.bytes,
        sha256: run.result.sha256,
        reads: run.reads,
      };
    };
    const [b1, b2, b3, b4] = big.names;
    const sequence: Array<[string, string]> = [
      ["big1 cold", b1],
      ["big2 cold", b2],
      ["big3 cold", b3],
      ["big1 warm", b1],
      ["big4 cold: evicts the oldest by use", b4],
      ["big2 after eviction", b2],
      ["big3 after eviction", b3],
      ["big4 warm", b4],
      ["big1 after eviction", b1],
    ];
    const steps = [];
    for (const [label, assetPath] of sequence) steps.push(await step(label, assetPath));
    const huge = [];
    for (const [label, assetPath] of [
      ["huge cold", big.huge],
      ["huge again", big.huge],
      ["small cold", big.small],
      ["huge after small", big.huge],
    ] as Array<[string, string]>)
      huge.push(await step(label, assetPath));
    // a prewarm of the files that do not fit: the details of what stays cached
    const prewarm = await readsDuring(() => loaded.call("prewarmUnitViewerAssets", session.sessionId, [b2, b3, b4]));
    const afterPrewarm = await step("big4 after prewarm", b4);
    return norm({ steps, huge, prewarm: { answer: prewarm.result, reads: prewarm.reads }, afterPrewarm });
  } finally {
    fs.rmSync(path.join(ROOT, "big"), { recursive: true, force: true });
  }
};

// ---- the expectations of the Rust path -------------------------------------------------------------------------------
type Json = Record<string, any>;
interface Override {
  decision: string;
  value: unknown;
}

const swapSession = (value: unknown, from: string, to: string) =>
  JSON.parse(JSON.stringify(value).split(`S:${from}`).join(`S:${to}`));

/** The golden's `expectedRust`: derived from `ts` by the decisions, so the two blocks cannot drift apart. */
export const deriveExpectedRust = (ts: Json) => {
  const overrides: Record<string, Override> = {};
  // D-UNREADABLE: a damaged mod pack is skipped, so every 500 it caused answers as the clean session does.
  for (const [id, rec] of Object.entries(ts.protocol.damaged as Record<string, Rec>)) {
    const clean = ts.protocol.clean[id] as Rec;
    if (rec.status === 500 && rec.logged?.includes(ASSET_MOD_FILES.damaged))
      overrides[`protocol/damaged/${id}`] = { decision: "D-UNREADABLE", value: clean };
  }
  // D-MALFORMED-ESCAPE (T3b, design 10 Q6): a malformed percent escape in a URL was a 500 (`decodeURIComponent` threw in
  // the handler); the Rust resolver cannot parse the URL and answers 404.
  for (const session of ["clean", "damaged"]) {
    for (const [id, rec] of Object.entries(ts.protocol[session] as Record<string, Rec>)) {
      if (rec.status === 500 && rec.logged?.includes("URI malformed")) {
        const { logged: _logged, ...rest } = rec;
        overrides[`protocol/${session}/${id}`] = { decision: "D-MALFORMED-ESCAPE", value: { ...rest, status: 404 } };
      }
    }
  }
  for (const unit of DETAIL_UNITS) {
    const rec = ts.details.damaged[unit];
    const clean = ts.details.clean[unit];
    if (rec.success === false && clean.success === true)
      overrides[`details/damaged/${unit}`] = {
        decision: "D-UNREADABLE",
        value: swapSession(clean, "clean", "damaged"),
      };
  }
  for (const [id, rec] of Object.entries(ts.prewarm.damaged as Record<string, any>)) {
    const clean = ts.prewarm.clean[id === "full" ? "again" : id];
    if (rec.success === false && clean) overrides[`prewarm/damaged/${id}`] = { decision: "D-UNREADABLE", value: clean };
  }
  return {
    overrides,
    rules: {
      "D-PRIORITY":
        "Already today's behaviour: the first sorted mod (`!!a`, then `!a`, then `b`) wins, then vanilla packs last-of-manifest first. No override; proven by `checks` in the test (icon_all, across, details icons).",
      "D-RESOLVED-ORDER": "prewarm `resolved` is compared as a set: `resolvedSorted` is the expected value.",
      "D-MALFORMED-ESCAPE":
        "A malformed percent escape in a protocol URL answers 404 with an empty body (the TypeScript answered 500: `decodeURIComponent` threw in the handler). Accepted in the T3b design (section 10, Q6b).",
      logged:
        "`logged` is the TS console.error text of a 500 (information for the Rust adapter's own log); the Rust tests compare status, headers and body.",
      "D-PNG":
        "a PNG answered for a DDS is compared by `rgbaSha256`, `width` and `height`; `info` (PNG hash and size) is not compared.",
    },
    rustOnly: {
      "D-PREWARM-COALESCE":
        "A prewarm and a concurrent protocol request for the same file read it once, and its bytes are counted once. In `ts.concurrency` the reads of `prewarm_then_request_same_tick`, `request_then_prewarm_same_tick` and `overlapping_prewarms` are today's counts; Rust expects every file read once (count 1 per `<pack>|<file>`).",
      "D-RESET-RULE":
        "A same-game, same-data-folder `setCurrentGame` keeps every session (Unit Viewer and Visuals). A change of data folder or game expires them: old unit-asset URLs answer 404 and details and prewarm answer `Unit Viewer session expired`.",
      "SESSION-EVICTION":
        "The oldest created session is evicted when a third catalog opens (`ts.sessionCap` shows the TS answers: the first session answers `Unit Viewer session expired`, its URLs 404). Both session maps must hold the same ids.",
    },
  };
};

/** The frozen `ts` with the Rust overrides (`<section>/<session>/<case>`) put in place of the TypeScript answers. */
const applyOverrides = (ts: Json, overrides: Record<string, Override>): Json => {
  const out = JSON.parse(JSON.stringify(ts)) as Json;
  for (const [key, override] of Object.entries(overrides)) {
    const [section, session, id] = key.split("/");
    out[section][session][id] = override.value;
  }
  return out;
};

/**
 * What is compared: D-PNG (`info`, the PNG bytes of a DDS, is information), D-RESOLVED-ORDER (`resolved` as a set), and
 * the fields the Rust path cannot show or that are the TypeScript's own text (`logged`, pack read counts).
 */
const forRust = (value: unknown): unknown =>
  JSON.parse(
    JSON.stringify(value, (key, item) => {
      if (key === "info" || key === "logged" || key === "reads" || key === "coldReads") return undefined;
      if (key === "resolved" && Array.isArray(item)) return [...item].sort();
      return item;
    }),
  );

// ---- the test --------------------------------------------------------------------------------------------------------
describe.skipIf(OFF)("Unit Viewer assets: the Rust path against the S18-0 golden on a synthetic world", () => {
  it("answers the protocol, details, prewarm, session cap and 64 MiB eviction as frozen, with the plan's overrides", async () => {
    expect(getNativeBinding(), "the catalog needs the addon").toBeTruthy();
    fs.rmSync(ROOT, { recursive: true, force: true });
    fs.mkdirSync(ROOT, { recursive: true });
    await initializeAllSchemaForGame("wh3");
    const world = await buildAssetsWorld(path.join(ROOT, "world"), schemaFor);
    try {
      const protocol = await protocolScenario(world);
      const details = await detailsScenario(world);
      const prewarm = await prewarmScenario(world);
      const concurrency = await concurrencyScenario(world);
      const sessionCap = await capScenario(world);
      const eviction = await evictionScenario(world);
      const ts: Json = { protocol, details, prewarm, concurrency, sessionCap, eviction };

      // D-PRIORITY, checked from the bodies and not assumed: the first sorted mod (`!!a`) wins.
      const clean = protocol.clean as Record<string, Rec>;
      expect(clean.icon_all.bodyText, "!!a beats !a, b and both vanilla packs").toBe(tagOf("a2", `${G}icon_all.png`));
      expect(clean.across_mod_spellings.bodyText).toBe(tagOf("a2", "UI\\Golden\\Across.PNG"));
      expect(clean.icon_only_a1.bodyText).toBe(tagOf("a1", `${G}icon_only_a1.png`));
      expect(clean.mod_webp_beats_vanilla_png.bodyText).toBe(tagOf("a1", `${G}prio.webp`));
      expect(clean.vanilla_case_variants.bodyText).toBe(tagOf("v2", "UI\\Golden\\Vcase.PNG"));
      expect(clean.icon_vanilla_only.bodyText).toBe(tagOf("v1", `${G}icon_vanilla_only.png`));
      expect(
        Object.values(details.clean.u_inf.icons as Record<string, { response: Rec }>).map(
          (icon) => icon.response.bodyText,
        ),
      ).toContain(tagOf("a2", "ui\\battle ui\\ability_icons\\icon_a.png"));
      expect(clean.dds_first_mod_wins.status).toBe(200);
      expect(clean.dds_bc4_unsupported.status).toBe(500);
      expect(clean.excluded_by_prefix_audio.status).toBe(404);

      const frozen = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Json;
      // The file's own `expectedRust` is still what the decisions derive from its frozen `ts`.
      expect(deriveExpectedRust(frozen.ts)).toEqual(frozen.expectedRust);
      expect(Object.keys(frozen.ts).sort()).toEqual(Object.keys(ts).sort());
      const expected = applyOverrides(frozen.ts, frozen.expectedRust.overrides as Record<string, Override>);
      for (const section of Object.keys(ts)) expect(forRust(ts[section]), section).toEqual(forRust(expected[section]));
      // The key order of the details `icons` is not compared (an object): the TypeScript listed cached hits first, the
      // backend follows the order of `iconPaths` (D-RESOLVED-ORDER).
    } finally {
      fs.rmSync(ROOT, { recursive: true, force: true });
    }
  }, 900_000);
});

describe.skipIf(!OFF)("Unit Viewer assets with WHMM_NATIVE=off", () => {
  it("answers the native-addon error: no session can be opened without the addon", async () => {
    fs.mkdirSync(path.join(ROOT, "off"), { recursive: true });
    const loaded = await loadFresh(driverState, {
      userData: path.join(ROOT, "off"),
      allVanillaPackNames: ["db.pack"],
      dataFolder: path.join(ROOT, "off", "data"),
      skipSchema: true,
    });
    const catalogAnswer = parseAnswer(await loaded.call("getUnitViewerCatalog", []));
    expect(catalogAnswer.success).toBe(false);
    expect(catalogAnswer.error).toMatch(/native addon/i);
    // Since T3c the sessions live in Rust: without the addon the other endpoints answer the native-addon error too, and the
    // protocol still answers 404.
    for (const answer of [
      parseAnswer(await loaded.call("getUnitViewerDetails", "none", "u_inf")),
      parseAnswer(await loaded.call("prewarmUnitViewerAssets", "none", [])),
    ]) {
      expect(answer.success).toBe(false);
      expect(answer.error).toMatch(/native addon/i);
    }
    expect((await loaded.fetchProtocol(unitAssetUrl("none", `${G}icon_all.png`))).status).toBe(404);
    fs.rmSync(ROOT, { recursive: true, force: true });
  }, 120_000);
});
