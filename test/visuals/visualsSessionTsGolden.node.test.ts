// S17-0 / S17-2a: the Visuals session golden, frozen from the TypeScript (1736003b) before any Rust existed. Runs the
// REAL handlers of `registerIpcMainListeners` (under a mocked `electron`, the pattern of
// test/profiling/featureBuilders.node.test.ts) over the synthetic world of test/helpers/visualsFilesWorld.ts, which
// since S17-2a answer through the Rust session, and compares the result with test/fixtures/visualsSessionSyntheticGolden.json.
// Not gated; needs the addon (a session needs `visuals_units`).
//
// The golden has two blocks. `ts` is what the TypeScript did, frozen and never edited. `expectedRust` lists, per path
// (`<scenario>/<section>/<case>`), the answers the Rust path gives where a user decision of 2026-12-09 changes them,
// each naming its decision (`rules` holds the decisions that are comparison rules instead of values). The test expects
// `ts` with those overrides and rules applied:
//   D-PRIORITY      the FIRST sorted mod wins a Visuals resolve (`!!a` over `!a` over `b`), then vanilla in today's order.
//   D-UNREADABLE    a damaged mod pack is skipped instead of failing every resolve.
//   D-HOVER-MISS    a hover miss is not cached (a hover retried after the file appears answers 200).
//   D-HOVER-HEADERS no `immutable` in the cache-control header.
//   D-PNG           PNG bytes are not compared, the decoded RGBA is.
//   collation       the file-list order of non-ASCII names is not compared (set plus ASCII order), see `expectScenario`.
// The TypeScript is gone, so the golden can no longer be regenerated. With WHMM_NATIVE=off the test checks that every
// handler answers the native-addon error.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it, vi } from "vitest";

import {
  buildFilesWorld,
  DDS_FILES,
  MODELS,
  OTHER_DDS,
  PARTS,
  TEX,
  VMD,
  SKEL,
  type FilesWorld,
} from "../helpers/visualsFilesWorld";
import {
  canonicalJson,
  decodePngRgba,
  hashTree,
  loadFresh,
  makeMod,
  parseAnswer,
  sha256,
  type DriverState,
  type Loaded,
  type Mod,
} from "../helpers/visualsSessionDriver";
import { syncRustAppState } from "../helpers/rustAppState";
import { getNativeBinding } from "../../src/native/loader";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";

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
    // The `whmm` scheme handler is kept so the hover (`whmm://visuals-dds/...`) runs through the real protocol code.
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
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/visualsSessionSyntheticGolden.json");
const ROOT = path.join(os.tmpdir(), "s17-0", `golden-${process.pid}`);
const driverState = state as DriverState;

type Section = Record<string, unknown>;
type Battery = Record<string, Section>;

// ---- normalisation: the temp root and session ids differ per run -----------------------------------------------------
const makeNorm = (ids: Record<string, string>) => (value: unknown, scenario?: string) => {
  let json = JSON.stringify(value ?? null);
  if (scenario) json = json.split(JSON.stringify(path.join(ROOT, "ex", scenario)).slice(1, -1)).join("<ex>");
  json = json.split(JSON.stringify(ROOT).slice(1, -1)).join("<root>");
  for (const [id, label] of Object.entries(ids)) json = json.split(id).join(label);
  return JSON.parse(json);
};

const wmVmd = (name: string) => `${VMD}${name}.variantmeshdefinition`;

// ---- the cases ------------------------------------------------------------------------------------------------------
const RESOLVE_CASES: Array<[string, string]> = [
  ["all_exact", wmVmd("wm_all")],
  ["all_noext", "wm_all"],
  ["all_folder_noext", "variantmeshes\\wm_all"],
  ["all_upper", "VARIANTMESHES\\VARIANTMESHDEFINITIONS\\WM_ALL.VARIANTMESHDEFINITION"],
  ["all_forward_slashes", "variantmeshes/variantmeshdefinitions/wm_all.variantmeshdefinition"],
  ["all_leading_slash", `\\${wmVmd("wm_all")}`],
  ["all_double_slashes", "variantmeshes\\\\variantmeshdefinitions\\\\wm_all"],
  ["all_padded", "  wm_all  "],
  ["only_in_first_mod", "wm_only_a"],
  ["vanilla_overridden_by_b", "wm_vanilla_vmd"],
  ["vanilla_relative_order", "wm_multi"],
  ["two_mods", "wm_two_mods"],
  ["case_lower_spelling", wmVmd("wm_case")],
  ["case_mod_spelling", wmVmd("WM_Case")],
  ["case_mixed", "WM_CASE"],
  ["spell_lower", "wm_spell"],
  ["spell_upper", "WM_SPELL"],
  ["spell_mixed", "WM_Spell"],
  ["utf16_vmd", "wm_utf16"],
  ["utf8_bom_vmd", "wm_bom"],
  ["zero_byte", "wm_zero"],
  ["empty_root", "wm_empty"],
  ["cycle_a", "wm_cycle_a"],
  ["missing_reference", "wm_missing_ref"],
  ["zstd_payload", "wm_zstd"],
  ["lz4_payload_in_mod", "wm_lz4_mod"],
  ["dotted_name_is_an_extension", "wm.dotted"],
  ["dotted_full", "wm.dotted.variantmeshdefinition"],
  ["wsmodel", `${MODELS}wm_unit.wsmodel`],
  ["wsmodel_without_extension", `${MODELS}wm_unit`],
  ["material", `${MODELS}wm_unit.xml.material`],
  ["lz4_wsmodel", `${MODELS}wm_lz4.wsmodel`],
  ["dup_exact_upper", `${MODELS}Wm_Dup.wsmodel`],
  ["dup_exact_lower", `${MODELS}wm_dup.wsmodel`],
  ["dup_other_case", `${MODELS}WM_DUP.wsmodel`],
  ["unicode_exact", "variantmeshes\\wm_unicode\\été_ünit.wsmodel"],
  ["unicode_other_case", "VARIANTMESHES\\WM_UNICODE\\ÉTÉ_ÜNIT.WSMODEL"],
  ["unicode_vmd", "wm_été"],
  ["unicode_vmd_upper", "WM_ÉTÉ"],
  ["cjk", "variantmeshes\\wm_unicode\\变体.wsmodel"],
  ["dds_read_as_text", `${TEX}wm_vanilla_tex.dds`],
  ["dotdot_name", "variantmeshes\\..\\wm_escape.dds"],
  ["missing", "wm_does_not_exist_zz"],
  ["missing_with_extension", wmVmd("zz")],
  ["empty", ""],
  ["blank", "   "],
  ["only_a_slash", "\\"],
];

const CATALOG_ROOTS: Array<[string, string]> = [
  ["all", wmVmd("wm_all")],
  ["all_upper", wmVmd("WM_ALL")],
  ["tree_with_cycle", wmVmd("wm_tree")],
  ["cycle_a", wmVmd("wm_cycle_a")],
  ["missing_reference", wmVmd("wm_missing_ref")],
  ["empty_root", wmVmd("wm_empty")],
  ["zero_byte", wmVmd("wm_zero")],
  ["utf16", wmVmd("wm_utf16")],
  ["utf8_bom", wmVmd("wm_bom")],
  ["cdata", wmVmd("wm_cdata")],
  ["comments", wmVmd("wm_comment")],
  ["doctype_entity", wmVmd("wm_doctype")],
  ["unclosed_tag", wmVmd("wm_unclosed")],
  ["duplicate_attribute", wmVmd("wm_dupattr")],
  ["two_roots", wmVmd("wm_two_roots")],
  ["text_fragments", wmVmd("wm_text_frag")],
  ["zstd", wmVmd("wm_zstd")],
  ["unicode", wmVmd("wm_été")],
  ["no_extension_fallback", "wm_all"],
  ["missing", wmVmd("zz_missing")],
  ["empty_path", ""],
];

interface ExtractCase {
  label: string;
  files: string[];
  preserveFolders?: boolean;
  preferred?: string | ((world: FilesWorld) => string);
  exclude?: boolean;
  recursive?: boolean;
}
const packOf = (name: string) => (world: FilesWorld) => world.packs[name];
const MIXED_FILES = [
  wmVmd("wm_all"),
  `${MODELS}wm_unit.wsmodel`,
  `${MODELS}wm_lz4.wsmodel`,
  wmVmd("wm_zstd"),
  "variantmeshes\\wm_unicode\\été_ünit.wsmodel",
  `${TEX}wm_unit_base_colour.dds`,
  `${TEX}commontextures\\wm_dither.dds`,
];
const EXTRACT_CASES: ExtractCase[] = [
  { label: "folder_layout", files: MIXED_FILES },
  { label: "flat_layout", files: MIXED_FILES, preserveFolders: false },
  { label: "exclude_common_folder", files: MIXED_FILES, exclude: true },
  { label: "exclude_common_flat", files: MIXED_FILES, exclude: true, preserveFolders: false },
  {
    label: "flat_collision",
    files: ["variantmeshes\\wm_a\\wm_collide.dds", "variantmeshes\\wm_b\\WM_Collide.dds"],
    preserveFolders: false,
  },
  {
    label: "folder_no_collision",
    files: ["variantmeshes\\wm_a\\wm_collide.dds", "variantmeshes\\wm_b\\WM_Collide.dds"],
  },
  {
    label: "dotdot",
    files: ["variantmeshes\\..\\wm_escape.dds", "variantmeshes\\wm_dots\\a..b.dds", `${TEX}wm_unit_mask.dds`],
  },
  {
    label: "dotdot_flat",
    files: ["variantmeshes\\..\\wm_escape.dds", `${TEX}wm_unit_mask.dds`],
    preserveFolders: false,
  },
  {
    label: "missing_and_duplicates",
    files: [
      "nope\\missing.dds",
      `${TEX}wm_unit_mask.dds`,
      `${TEX.toUpperCase()}WM_UNIT_MASK.DDS`,
      "",
      `${TEX}wm_unit_mask.dds`,
    ],
  },
  { label: "contested_file", files: [wmVmd("wm_all"), `${TEX}wm_contested.dds`, wmVmd("wm_two_mods"), "wm_spell"] },
  { label: "preferred_data", files: [wmVmd("wm_all")], preferred: packOf("data.pack") },
  { label: "preferred_variants", files: [wmVmd("wm_all")], preferred: packOf("variants.pack") },
  { label: "preferred_first_mod", files: [wmVmd("wm_all")], preferred: packOf("!!a.pack") },
  { label: "preferred_middle_mod", files: [wmVmd("wm_all")], preferred: packOf("!a.pack") },
  { label: "preferred_last_mod", files: [wmVmd("wm_all")], preferred: packOf("b.pack") },
  { label: "preferred_not_in_session", files: [wmVmd("wm_all")], preferred: () => "C:\\no\\such\\pack.pack" },
  {
    label: "preferred_wrong_case",
    files: [wmVmd("wm_all")],
    preferred: (world) => world.packs["b.pack"].toUpperCase(),
  },
  { label: "preferred_missing_file", files: [wmVmd("wm_only_a")], preferred: packOf("b.pack") },
  { label: "recursive_folder", files: [wmVmd("wm_tree")], recursive: true },
  { label: "recursive_flat", files: [wmVmd("wm_tree")], recursive: true, preserveFolders: false },
  { label: "recursive_exclude_common", files: [wmVmd("wm_tree")], recursive: true, exclude: true },
  { label: "recursive_contested_root", files: [wmVmd("wm_all")], recursive: true },
  { label: "recursive_preferred_mod", files: [wmVmd("wm_all")], recursive: true, preferred: packOf("b.pack") },
  { label: "recursive_without_extension", files: ["wm_tree"], recursive: true },
  { label: "recursive_cdata", files: [wmVmd("wm_cdata")], recursive: true },
  { label: "recursive_comments", files: [wmVmd("wm_comment")], recursive: true },
  { label: "recursive_doctype", files: [wmVmd("wm_doctype")], recursive: true },
  { label: "recursive_text_fragments", files: [wmVmd("wm_text_frag")], recursive: true },
  { label: "recursive_unclosed", files: [wmVmd("wm_unclosed")], recursive: true },
  { label: "recursive_missing_root", files: [wmVmd("wm_nonexistent")], recursive: true },
  { label: "recursive_unsupported_root", files: ["animations\\skeletons\\wm_skel_v8.anim"], recursive: true },
  { label: "recursive_two_roots", files: [wmVmd("wm_tree"), wmVmd("wm_all")], recursive: true },
  { label: "recursive_cycle", files: [wmVmd("wm_cycle_a")], recursive: true },
];

const UV_CATALOGS: Array<[string, string]> = [
  ["all", wmVmd("wm_all")],
  ["only_in_first_mod", wmVmd("wm_only_a")],
  ["two_mods", wmVmd("wm_two_mods")],
  ["vanilla_overridden_by_b", wmVmd("wm_vanilla_vmd")],
  ["vanilla_relative_order", wmVmd("wm_multi")],
  ["tree_with_cycle", wmVmd("wm_tree")],
  ["cycle_a", wmVmd("wm_cycle_a")],
  ["missing_reference", wmVmd("wm_missing_ref")],
  ["empty_root", wmVmd("wm_empty")],
  ["zero_byte", wmVmd("wm_zero")],
  ["utf16", wmVmd("wm_utf16")],
  ["utf8_bom", wmVmd("wm_bom")],
  ["cdata", wmVmd("wm_cdata")],
  ["comments", wmVmd("wm_comment")],
  ["doctype_entity", wmVmd("wm_doctype")],
  ["unclosed_tag", wmVmd("wm_unclosed")],
  ["duplicate_attribute", wmVmd("wm_dupattr")],
  ["two_roots", wmVmd("wm_two_roots")],
  ["text_fragments", wmVmd("wm_text_frag")],
  ["no_extension_is_not_completed", "wm_all"],
  ["missing", wmVmd("zz_missing")],
  ["empty_path", ""],
];

const techFolder = "variantmeshes\\wh_variantmodels\\wm\\";
const UV_SKELETONS: Array<[string, string | undefined]> = [
  ["v8", `${SKEL}wm_skel_v8.anim`],
  ["v6", `${SKEL}wm_skel_v6.anim`],
  ["v7", `${SKEL}wm_skel_v7.anim`],
  ["unsupported_version", `${SKEL}wm_skel_v3.anim`],
  ["truncated", `${SKEL}wm_skel_cut.anim`],
  ["upper_case_path", `${SKEL}WM_SKEL_V8.ANIM`],
  ["forward_slashes", "animations/skeletons/wm_skel_v8.anim"],
  ["not_an_animation", `${SKEL}wm_skel_v8.txt`],
  ["missing", `${SKEL}wm_missing.anim`],
  ["missing_in_tech_folder_found_by_fallback", `${techFolder}tech\\wm_requested.anim`],
  ["tech_direct", `${techFolder}tech\\wm_actual.anim`],
  ["tech_two_candidates", "variantmeshes\\wh_variantmodels\\wm2\\tech\\three.anim"],
  ["tech_fallback_in_mod", "variantmeshes\\wh_variantmodels\\wmmod\\tech\\mod_requested.anim"],
  ["tech_candidates_in_two_packs", "variantmeshes\\wh_variantmodels\\wm4\\tech\\q.anim"],
  ["tech_same_file_in_two_packs", "variantmeshes\\wh_variantmodels\\wm5\\tech\\w.anim"],
  ["tech_folder_without_anims", "variantmeshes\\wh_variantmodels\\wm3\\tech\\none.anim"],
  ["tech_requested_not_in_tech_folder", "variantmeshes\\wh_variantmodels\\wm\\techx\\wm_actual.anim"],
  ["empty", ""],
  ["undefined", undefined],
];

const UV_MASK_ROOTS: Array<[string, string]> = [
  ["tree", wmVmd("wm_tree")],
  ["all", wmVmd("wm_all")],
  ["cycle_a", wmVmd("wm_cycle_a")],
  ["wsmodel_root", `${MODELS}wm_unit.wsmodel`],
  ["material_root", `${MODELS}wm_unit.xml.material`],
  ["half_material_root", `${MODELS}wm_half.xml.material`],
  ["unsupported_root", `${PARTS}unit.rigid_model_v2`],
  ["missing", wmVmd("zz_missing")],
  ["empty", ""],
];

const UV_BIN_EXTRA = [
  ["missing_table", "zz_no_table", "ground"],
  ["missing_table_bad_profile", "zz_no_table", "bogus"],
  ["invalid_name_slash", "a/b", "ground"],
  ["invalid_name_space", "a b", "ground"],
  ["empty_name", "", "ground"],
  ["dots_allowed", "wm_hu_table.bin", "ground"],
  ["null_profile", "wm_hu_table", null],
  ["case_insensitive_table", "WM_HU_TABLE", "ground"],
] as const;
const UV_BIN_TABLES = ["wm_hu_table", "wm_v2_table", "wm_bad_table", "wm_noanim_table"];
const UV_BIN_PROFILES: unknown[] = ["ground", "rider", "flying", "riderFlying", "bogus", undefined];

const HOVER_PATHS: string[] = [...DDS_FILES.map((file) => file.path), ...OTHER_DDS];

/**
 * With WHMM_S17_EXPORT_WORLD=<dir> the world is also copied there with the inputs of every case, so a Rust test can
 * open the same packs and replay the same calls (the golden keys are `<scenario>/<section>/<label>` of these lists).
 */
const exportWorld = (world: FilesWorld, target: string) => {
  fs.rmSync(target, { recursive: true, force: true });
  fs.mkdirSync(path.join(target, "data"), { recursive: true });
  fs.mkdirSync(path.join(target, "mods"), { recursive: true });
  for (const [name, file] of Object.entries(world.packs)) {
    const isMod = path.dirname(file) === world.modFolder;
    fs.copyFileSync(file, path.join(target, isMod ? "mods" : "data", name));
  }
  for (const name of ["db.pack", "local_en.pack"])
    fs.copyFileSync(path.join(world.dataFolder, name), path.join(target, "data", name));
  const files = (names: string[]) => names.map((name) => name);
  fs.writeFileSync(
    path.join(target, "cases.json"),
    JSON.stringify(
      {
        vanillaPackNames: files(world.vanillaPackNames),
        modsInSortedOrder: ["!!a.pack", "!a.pack", "b.pack"],
        damagedMod: "z_trunc.pack",
        lateMod: "late.pack",
        contents: world.contents,
        resolve: RESOLVE_CASES,
        catalog: CATALOG_ROOTS,
        extract: EXTRACT_CASES.map(({ label, files: inputs, preserveFolders, exclude, recursive }) => ({
          label,
          files: inputs,
          preserveFolders: preserveFolders ?? true,
          exclude: exclude ?? false,
          recursive: recursive ?? false,
        })),
        extractPreferred: Object.fromEntries(
          EXTRACT_CASES.filter((item) => item.preferred).map((item) => [
            item.label,
            String(typeof item.preferred === "function" ? item.preferred(world) : item.preferred)
              .split(ROOT)
              .join("<root>")
              .split(ROOT.toUpperCase())
              .join("<ROOT>"),
          ]),
        ),
        hover: HOVER_PATHS,
        uv: {
          catalogs: UV_CATALOGS,
          skeletons: UV_SKELETONS,
          masks: UV_MASK_ROOTS,
          binExtra: UV_BIN_EXTRA,
          binTables: UV_BIN_TABLES,
        },
      },
      null,
      1,
    ),
  );
};

// ---- the battery: every handler against one session -----------------------------------------------------------------
const textSummary = (text: string) => ({ length: text.length, sha256: sha256(text), head: text.slice(0, 60) });

const hoverOf = async (loaded: Loaded, sessionId: string, assetPath: string, pack?: string) => {
  const url = `whmm://visuals-dds/${encodeURIComponent(sessionId)}/${encodeURIComponent(assetPath)}${
    pack === undefined ? "" : `?pack=${encodeURIComponent(pack)}`
  }`;
  const response = await loaded.fetchProtocol(url);
  const body = Buffer.from(await response.arrayBuffer());
  const info: Record<string, unknown> = {
    status: response.status,
    contentType: response.headers.get("content-type"),
    cacheControl: response.headers.get("cache-control"),
    bodyBytes: body.length > 0 ? "present" : "empty",
  };
  let pngSha256: string | undefined;
  if (response.status === 200) {
    const decoded = decodePngRgba(body);
    info.width = decoded.width;
    info.height = decoded.height;
    info.rgbaSha256 = decoded.rgbaSha256;
    pngSha256 = decoded.pngSha256;
  }
  return { info, pngSha256 };
};

interface BatteryResult {
  battery: Battery;
  /** Information only (zlib differs by Node build): never compared. */
  pngSha256: Record<string, string>;
}

const searchSummary = (answer: any) =>
  answer.success
    ? {
        success: true,
        total: answer.total,
        count: answer.results.length,
        results:
          answer.results.length <= 12
            ? answer.results
            : { first: answer.results.slice(0, 3), last: answer.results.slice(-3) },
      }
    : { success: false, error: answer.error };

/** Opens the session for `mods` and runs everything. `full` adds the long sections (searches, extracts, UV, errors). */
const runBattery = async (
  loaded: Loaded,
  world: FilesWorld,
  scenario: string,
  mods: Mod[],
  options: { full: boolean; uv: boolean },
): Promise<BatteryResult & { sessionId: string; uvSessionId?: string }> => {
  const battery: Battery = {
    open: {},
    fileList: {},
    search: {},
    read: {},
    catalog: {},
    extract: {},
    hover: {},
    uv: {},
    errors: {},
  };
  const pngSha256: Record<string, string> = {};
  loaded.appData.enabledMods = mods;
  const open = parseAnswer(await loaded.call("getVisualsUnitsData", mods));
  battery.open.units = open.success ? { success: true, hasSessionId: typeof open.sessionId === "string" } : open;
  const sessionId: string = open.sessionId;
  expect(sessionId, `${scenario}: no session (${open.error})`).toBeTruthy();

  const listAnswer = await loaded.call("searchVisualsFiles", sessionId, "", 0, 1000);
  battery.fileList.cold = listAnswer.success
    ? { success: true, total: listAnswer.total, results: listAnswer.results }
    : { success: false, error: listAnswer.error };

  // search paging (audit 1.4)
  const searches: Array<[string, string, unknown?, unknown?]> = options.full
    ? [
        ["empty", ""],
        ["substring", "wm_all"],
        ["case_insensitive", "WM_ALL"],
        ["folder_substring", "variantmeshdefinitions\\wm_c"],
        ["forward_slashes", "variantmeshdefinitions/wm_c"],
        ["leading_slash", "\\wm_all"],
        ["padded", "  wm_all  "],
        ["extension_only", ".dds"],
        ["non_ascii", "été"],
        ["no_match", "zzzz_no_match"],
        ["limit_zero", "", 0, 0],
        ["limit_negative", "", 0, -3],
        ["limit_fractional", "", 0, 2.7],
        ["limit_nan", "", 0, Number.NaN],
        ["limit_over_cap", "", 0, 5000],
        ["limit_one", "", 0, 1],
        ["offset_fractional", "", 2.7, 5],
        ["offset_fraction_below_one", "", 0.9, 3],
        ["offset_negative", "", -4, 3],
        ["offset_nan", "", Number.NaN, 3],
        ["offset_past_end", "", 999, 10],
        ["offset_last", "", 64, 10],
        ["offset_string", "", "3", "2"],
        ["page_two", "", 10, 10],
        ["undefined_args", "wm_c", undefined, undefined],
      ]
    : [["empty", ""]];
  for (const [label, query, offset, limit] of searches) {
    battery.search[label] = searchSummary(
      label === "undefined_args"
        ? await loaded.call("searchVisualsFiles", sessionId, query)
        : await loaded.call("searchVisualsFiles", sessionId, query, offset, limit),
    );
  }
  battery.search.query_undefined = searchSummary(await loaded.call("searchVisualsFiles", sessionId, undefined, 0, 3));

  // resolve through readVariantMeshDefinition
  const resolveCases = options.full
    ? RESOLVE_CASES
    : RESOLVE_CASES.filter(([label]) =>
        ["all_exact", "only_in_first_mod", "vanilla_overridden_by_b", "vanilla_relative_order", "missing"].includes(
          label,
        ),
      );
  for (const [label, input] of resolveCases) {
    const answer = await loaded.call("readVariantMeshDefinition", sessionId, input);
    battery.read[label] = answer.success
      ? { success: true, resolved: answer.resolved, text: textSummary(answer.text) }
      : { success: false, error: answer.error };
  }
  if (options.full) {
    battery.read.undefined_name = await loaded.call("readVariantMeshDefinition", sessionId, undefined);
  }

  // catalogs
  const catalogRoots = options.full
    ? CATALOG_ROOTS
    : CATALOG_ROOTS.filter(([label]) => ["all", "tree_with_cycle"].includes(label));
  for (const [label, input] of catalogRoots) {
    const answer = await loaded.call("getVisualsVariantMeshCatalog", sessionId, input);
    const again = await loaded.call("getVisualsVariantMeshCatalog", sessionId, input);
    expect(canonicalJson(again), `${scenario}/catalog/${label}: memoised answer differs`).toBe(canonicalJson(answer));
    battery.catalog[label] = answer;
  }

  // extract (written to a temp folder, hashed, deleted)
  const extractCases = options.full
    ? EXTRACT_CASES
    : EXTRACT_CASES.filter(({ label }) => ["folder_layout", "contested_file", "recursive_folder"].includes(label));
  for (const extractCase of extractCases) {
    const outDir = path.join(ROOT, "ex", scenario, extractCase.label);
    fs.rmSync(outDir, { recursive: true, force: true });
    const preferred =
      typeof extractCase.preferred === "function" ? extractCase.preferred(world) : extractCase.preferred;
    const answer = await loaded.call(
      "extractVisualsFilesToDirectory",
      sessionId,
      outDir,
      extractCase.files,
      extractCase.preserveFolders ?? true,
      preferred,
      extractCase.exclude ?? false,
      extractCase.recursive ?? false,
    );
    battery.extract[extractCase.label] = { result: answer, tree: hashTree(outDir) };
    fs.rmSync(outDir, { recursive: true, force: true });
  }
  if (options.full) {
    // a second extract into the same folder overwrites the first one's file
    const outDir = path.join(ROOT, "ex", scenario, "overwrite");
    fs.rmSync(outDir, { recursive: true, force: true });
    const first = await loaded.call(
      "extractVisualsFilesToDirectory",
      sessionId,
      outDir,
      [wmVmd("wm_all")],
      true,
      world.packs["data.pack"],
    );
    const treeFirst = hashTree(outDir);
    const second = await loaded.call(
      "extractVisualsFilesToDirectory",
      sessionId,
      outDir,
      [wmVmd("wm_all")],
      true,
      world.packs["variants.pack"],
    );
    battery.extract.overwrite = {
      first: { result: first, tree: treeFirst },
      second: { result: second, tree: hashTree(outDir) },
    };
    fs.rmSync(outDir, { recursive: true, force: true });
  }

  // hover
  const hoverPaths = options.full
    ? HOVER_PATHS
    : [`${TEX}wm_bc1.dds`, `${TEX}wm_vanilla_tex.dds`, `${TEX}wm_contested.dds`];
  for (const hoverPath of hoverPaths) {
    const { info, pngSha256: png } = await hoverOf(loaded, sessionId, hoverPath);
    battery.hover[hoverPath] = info;
    if (png) pngSha256[`${scenario}/${hoverPath}`] = png;
  }
  if (options.full) {
    const again = await hoverOf(loaded, sessionId, `${TEX}wm_bc1.dds`);
    expect(again.info, `${scenario}: warm hover differs from cold`).toEqual(battery.hover[`${TEX}wm_bc1.dds`]);
    for (const [label, assetPath, pack] of [
      ["pack_param_b", `${TEX}wm_contested.dds`, world.packs["b.pack"]],
      ["pack_param_first_mod", `${TEX}wm_contested.dds`, world.packs["!!a.pack"]],
      ["pack_param_vanilla_holder", `${TEX}wm_vanilla_tex.dds`, world.packs["variants_dds.pack"]],
      ["pack_param_unknown", `${TEX}wm_contested.dds`, "C:\\no\\such.pack"],
    ] as const) {
      const { info, pngSha256: png } = await hoverOf(loaded, sessionId, assetPath, pack);
      battery.hover[label] = info;
      if (png) pngSha256[`${scenario}/${label}`] = png;
    }
    battery.hover.missing_file = (await hoverOf(loaded, sessionId, `${TEX}wm_not_there.dds`)).info;
    battery.hover.upper_case_path = (await hoverOf(loaded, sessionId, `${TEX}WM_BC2.DDS`)).info;
    battery.hover.unknown_session = (await hoverOf(loaded, "visuals_unknown", `${TEX}wm_bc1.dds`)).info;
    const noPath = await loaded.fetchProtocol(`whmm://visuals-dds/${encodeURIComponent(sessionId)}`);
    battery.hover.no_path_segment = { status: noPath.status };
    const noSession = await loaded.fetchProtocol("whmm://visuals-dds/");
    battery.hover.no_session_segment = { status: noSession.status };
  }

  let uvSessionId: string | undefined;
  if (options.uv) {
    const uv = parseAnswer(await loaded.call("getUnitViewerCatalog", mods));
    expect(uv.success, `${scenario}: Unit Viewer session: ${uv.error}`).toBe(true);
    uvSessionId = uv.sessionId as string;
    battery.uv.session = { success: true, hasSessionId: typeof uvSessionId === "string" };
    for (const [label, input] of UV_CATALOGS) {
      const answer = await loaded.call("getUnitViewerVariantMeshCatalog", uvSessionId, input);
      const again = await loaded.call("getUnitViewerVariantMeshCatalog", uvSessionId, input);
      expect(canonicalJson(again), `${scenario}/uv catalog/${label}: memoised answer differs`).toBe(
        canonicalJson(answer),
      );
      battery.uv[`catalog/${label}`] = answer;
    }
    for (const table of UV_BIN_TABLES) {
      for (const profile of UV_BIN_PROFILES) {
        battery.uv[`bin/${table}/${profile === undefined ? "default" : profile}`] = await loaded.call(
          "getUnitViewerAnimationBinClips",
          ...(profile === undefined ? [uvSessionId, table] : [uvSessionId, table, profile]),
        );
      }
    }
    for (const [label, table, profile] of UV_BIN_EXTRA) {
      battery.uv[`bin/${label}`] = await loaded.call("getUnitViewerAnimationBinClips", uvSessionId, table, profile);
    }
    battery.uv["bin/undefined_table"] = await loaded.call(
      "getUnitViewerAnimationBinClips",
      uvSessionId,
      undefined,
      "ground",
    );
    for (const [label, input] of UV_SKELETONS) {
      battery.uv[`skeleton/${label}`] = await loaded.call("getUnitViewerSkeletonAnim", uvSessionId, input);
    }
    for (const [label, input] of UV_MASK_ROOTS) {
      battery.uv[`masks/${label}`] = await loaded.call("getUnitPainterFactionMaskBindings", uvSessionId, input);
    }
  }

  if (options.full) {
    // every error string of audit part 1 that can be reached
    const expired = "visuals_expired";
    const e = battery.errors;
    e.read_expired = await loaded.call("readVariantMeshDefinition", expired, "wm_all");
    e.catalog_expired = await loaded.call("getVisualsVariantMeshCatalog", expired, wmVmd("wm_all"));
    e.search_expired = await loaded.call("searchVisualsFiles", expired, "");
    e.extract_expired = await loaded.call("extractVisualsFilesToDirectory", expired, "x", [wmVmd("wm_all")]);
    const okDir = path.join(ROOT, "ex", scenario, "errors");
    e.extract_no_directory = await loaded.call("extractVisualsFilesToDirectory", sessionId, "", [wmVmd("wm_all")]);
    e.extract_empty_list = await loaded.call("extractVisualsFilesToDirectory", sessionId, okDir, []);
    e.extract_not_an_array = await loaded.call("extractVisualsFilesToDirectory", sessionId, okDir, "wm_all");
    e.extract_recursive_two = await loaded.call(
      "extractVisualsFilesToDirectory",
      sessionId,
      okDir,
      ["a", "b"],
      true,
      undefined,
      false,
      true,
    );
    e.extract_recursive_nothing = await loaded.call(
      "extractVisualsFilesToDirectory",
      sessionId,
      okDir,
      [wmVmd("zz_missing")],
      true,
      undefined,
      false,
      true,
    );
    // an output path that cannot be created: a file sits where a folder is needed
    const blocker = path.join(ROOT, "ex", scenario, "blocker");
    fs.mkdirSync(path.dirname(blocker), { recursive: true });
    fs.writeFileSync(blocker, "x");
    e.extract_output_is_a_file = await loaded.call("extractVisualsFilesToDirectory", sessionId, blocker, [
      wmVmd("wm_all"),
    ]);
    fs.rmSync(blocker, { force: true });
    fs.rmSync(okDir, { recursive: true, force: true });
    e.uv_catalog_expired = await loaded.call("getUnitViewerVariantMeshCatalog", "uv-expired", wmVmd("wm_all"));
    e.uv_bin_expired = await loaded.call("getUnitViewerAnimationBinClips", "uv-expired", "wm_hu_table", "ground");
    e.uv_skeleton_expired = await loaded.call("getUnitViewerSkeletonAnim", "uv-expired", `${SKEL}wm_skel_v8.anim`);
    e.uv_masks_expired = await loaded.call("getUnitPainterFactionMaskBindings", "uv-expired", wmVmd("wm_all"));
    // getVisualsUnitsData
    const dataFolderBefore = loaded.appData.gamesToGameFolderPaths.wh3.dataFolder;
    loaded.appData.gamesToGameFolderPaths.wh3.dataFolder = "";
    await syncRustAppState(state.userData);
    e.open_without_data_folder = parseAnswer(await loaded.call("getVisualsUnitsData", mods));
    loaded.appData.gamesToGameFolderPaths.wh3.dataFolder = dataFolderBefore;
    await syncRustAppState(state.userData);
    const emptyFolder = path.join(ROOT, "empty-data");
    fs.mkdirSync(emptyFolder, { recursive: true });
    fs.copyFileSync(path.join(dataFolderBefore, "db.pack"), path.join(emptyFolder, "db.pack"));
    loaded.appData.gamesToGameFolderPaths.wh3.dataFolder = emptyFolder;
    await syncRustAppState(state.userData);
    const loc = parseAnswer(await loaded.call("getVisualsUnitsData", mods));
    e.open_without_local_pack = loc.success ? { success: true, note: "opened without a local pack" } : loc;
    loaded.appData.gamesToGameFolderPaths.wh3.dataFolder = dataFolderBefore;
    await syncRustAppState(state.userData);
    fs.rmSync(emptyFolder, { recursive: true, force: true });
    // a session that failed to open must not have replaced the working one
    e.session_still_open_after_failed_opens = searchSummary(
      await loaded.call("searchVisualsFiles", sessionId, "wm_only_a"),
    );
  }
  return { battery, pngSha256, sessionId, uvSessionId };
};

const freshUserData = (name: string) => {
  const dir = path.join(ROOT, "userdata", name);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  return dir;
};

const pinned = (mods: Mod[], order: number[]): Mod[] => mods.map((mod, index) => ({ ...mod, loadOrder: order[index] }));

/** One scenario: a cold run (battery), then a warm run from the cache that must give the same file list. */
const runScenario = async (
  world: FilesWorld,
  scenario: string,
  mods: Mod[],
  options: { full: boolean; uv: boolean; warm?: boolean },
) => {
  const userData = freshUserData(scenario);
  const loaded = await loadFresh(driverState, {
    userData,
    allVanillaPackNames: world.vanillaPackNames,
    dataFolder: world.dataFolder,
  });
  const result = await runBattery(loaded, world, scenario, mods, options);
  if (options.warm !== false) {
    const warm = await loadFresh(driverState, {
      userData,
      allVanillaPackNames: world.vanillaPackNames,
      dataFolder: world.dataFolder,
    });
    warm.appData.enabledMods = mods;
    const open = parseAnswer(await warm.call("getVisualsUnitsData", mods));
    const answer = await warm.call("searchVisualsFiles", open.sessionId, "", 0, 1000);
    const warmList = answer.success
      ? { success: true, total: answer.total, results: answer.results }
      : { success: false, error: answer.error };
    expect(canonicalJson(warmList), `${scenario}: the warm file list differs from the cold one`).toBe(
      canonicalJson(result.battery.fileList.cold),
    );
  }
  return result;
};

const buildWorld = async () => {
  fs.rmSync(ROOT, { recursive: true, force: true });
  await initializeAllSchemaForGame("wh3");
  return buildFilesWorld(ROOT, (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
};

/** Section values of `expected` that differ from `ts`, as `<scenario>/<section>/<case>` entries naming the decision. */
const collectOverrides = (
  scenario: string,
  ts: Battery,
  expected: Battery,
  decision: string,
  into: Record<string, { decision: string; value: unknown }>,
) => {
  for (const [section, entries] of Object.entries(ts)) {
    for (const [key, value] of Object.entries(entries)) {
      const wanted = expected[section]?.[key];
      if (canonicalJson(value) !== canonicalJson(wanted)) {
        into[`${scenario}/${section}/${key}`] = { decision, value: wanted };
      }
    }
  }
};

type Expected = { ts: Record<string, any>; expectedRust: { overrides: Record<string, { decision: string; value: unknown }>; rules: Record<string, any> } };

/** What the Rust path must answer for a scenario: the frozen `ts` block with the `expectedRust` overrides and rules applied. */
const expectedBattery = (golden: Expected, scenario: string): Battery => {
  const expected = structuredClone(golden.ts[scenario]) as Battery;
  for (const [key, override] of Object.entries(golden.expectedRust.overrides)) {
    const [overrideScenario, section, ...rest] = key.split("/");
    if (overrideScenario !== scenario) continue;
    expected[section][rest.join("/")] = override.value;
  }
  // D-HOVER-HEADERS: no `immutable`
  const rule = golden.expectedRust.rules.hoverCacheControl;
  for (const info of Object.values(expected.hover ?? {}) as Array<{ status?: number; cacheControl?: string }>) {
    if (info.status === 200) info.cacheControl = String(rule.tsValue).replace(", immutable", "");
  }
  return expected;
};

const pathsOf = (list: unknown): string[] => ((list as { results?: Array<{ path: string }> }).results ?? []).map((f) => f.path);

/**
 * Compares one scenario with its expectation. The file-list order of non-ASCII names is the accepted collation
 * difference (S17-1b, `whmm_core::collation` against ICU): the list is compared as a set plus the order of the ASCII
 * names, and the paged searches by their counts, unless the whole order happens to be equal.
 */
const expectScenario = (scenario: string, got: Battery, expected: Battery, skip: ReadonlySet<string> = new Set()) => {
  const gotList = got.fileList.cold as { total: number; results: Array<{ path: string; ext: string }> };
  const wantList = expected.fileList.cold as typeof gotList;
  expect(gotList.total, `${scenario}/fileList/total`).toBe(wantList.total);
  const ascii = (list: typeof gotList) => list.results.filter((file) => /^[\x00-\x7f]*$/.test(file.path));
  expect(ascii(gotList), `${scenario}/fileList ASCII order`).toEqual(ascii(wantList));
  const asSet = (list: typeof gotList) => list.results.map((f) => `${f.path}|${f.ext}`).sort();
  expect(asSet(gotList), `${scenario}/fileList set`).toEqual(asSet(wantList));
  const strictOrder = pathsOf(gotList).join("\n") === pathsOf(wantList).join("\n");
  for (const section of Object.keys(expected)) {
    if (section === "fileList") continue;
    const wantKeys = Object.keys(expected[section]).filter((key) => !skip.has(`${section}/${key}`));
    for (const key of wantKeys) {
      const gotValue = got[section][key];
      const wantValue = expected[section][key] as any;
      if (section === "search" && !strictOrder) {
        for (const field of ["success", "total", "count"]) {
          expect((gotValue as any)?.[field], `${scenario}/search/${key}/${field}`).toEqual(wantValue?.[field]);
        }
        continue;
      }
      expect(canonicalJson(gotValue), `${scenario}/${section}/${key}`).toBe(canonicalJson(wantValue));
    }
    const extra = Object.keys(got[section] ?? {}).filter((key) => !(key in expected[section]) && !skip.has(`${section}/${key}`));
    expect(extra, `${scenario}/${section}: cases the golden does not know`).toEqual([]);
  }
};

// Differences that are not renderer-visible (the renderer never sends these arguments) or are wording of the OS:
// `readVariantMeshDefinition(sessionId, undefined)` was a TypeError text, and a blocked output folder reports the
// operating system's own error text.
const SKIPPED_CASES: ReadonlySet<string> = new Set([
  "read/undefined_name",
  "errors/extract_output_is_a_file",
  "hover/no_path_segment",
  "hover/no_session_segment",
]);

describe.skipIf(OFF)("Visuals session: the Rust path against the S17-0 golden on a synthetic world", () => {
  it("answers the golden's expectedRust on every scenario", async () => {
    expect(getNativeBinding(), "the Visuals session needs the native addon").toBeTruthy();
    const golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Expected;
    const world = await buildWorld();
    if (env.WHMM_S17_EXPORT_WORLD) exportWorld(world, env.WHMM_S17_EXPORT_WORLD);
    const mod = (name: string, loadOrder?: number) => makeMod(world.packs[name], loadOrder);
    const a2 = mod("!!a.pack");
    const a1 = mod("!a.pack");
    const b = mod("b.pack");
    const trunc = mod("z_trunc.pack");
    const scrambled = [b, a2, a1];

    const ids: Record<string, string> = {};
    const label = (id: string, name: string) => (ids[id] = name);

    const all3 = await runScenario(world, "all3", scrambled, { full: true, uv: true });
    label(all3.sessionId, "<sid:all3>");
    label(all3.uvSessionId!, "<uv>");
    // The session id since T3c: `visuals_` + the SHA-256 of a canonical text of game, language and the mod paths in UTF-16 order
    // (the formula and its order independence are Rust unit tests, `uv_tests.rs`; it was an object-hash before and is never persisted).
    expect(all3.sessionId).toMatch(/^visuals_[0-9a-f]{64}$/);

    // D-PRIORITY: the first sorted mod wins in Visuals now, as it already does for the Unit Viewer helpers.
    const visualsWinner = (all3.battery.read.all_exact as any).resolved?.packPath as string;
    expect(path.basename(visualsWinner), "Visuals must let the first sorted mod win").toBe("!!a.pack");
    const uvSlots = ((all3.battery.uv["catalog/all"] as any).catalog.slots as Array<{ name: string }>).map(
      (slot) => slot.name,
    );
    expect(uvSlots[0], "the Unit Viewer helpers must let the first sorted mod win").toBe("body_mod_aa");

    const vanilla = await runScenario(world, "vanilla", [], { full: false, uv: false });
    label(vanilla.sessionId, "<sid:vanilla>");
    const damaged = await runScenario(world, "damagedPack", [a2, trunc, b], { full: false, uv: false, warm: false });
    label(damaged.sessionId, "<sid:damagedPack>");

    // D-HOVER-MISS: a hover miss is not cached; the same session id reopened after the file appears answers 200.
    const late = mod("late.pack");
    const lateLoaded = await loadFresh(driverState, {
      userData: freshUserData("late"),
      allVanillaPackNames: world.vanillaPackNames,
      dataFolder: world.dataFolder,
    });
    const lateOpen = parseAnswer(await lateLoaded.call("getVisualsUnitsData", [late]));
    const lateId: string = lateOpen.sessionId;
    label(lateId, "<sid:late>");
    const lateHover = `${TEX}wm_late.dds`;
    const lateListBefore = (await lateLoaded.call("searchVisualsFiles", lateId, "wm_late")).results;
    const missBefore = await hoverOf(lateLoaded, lateId, lateHover);
    world.addLateFile();
    const lateReopen = parseAnswer(await lateLoaded.call("getVisualsUnitsData", [makeMod(world.packs["late.pack"])]));
    expect(lateReopen.sessionId).toBe(lateId);
    const missAfter = await hoverOf(lateLoaded, lateId, lateHover);
    const lateListAfter = (await lateLoaded.call("searchVisualsFiles", lateId, "wm_late")).results;

    const norm = makeNorm(ids);
    const strip = (value: Battery, scenario: string): Battery => norm(value, scenario);
    expectScenario("all3", strip(all3.battery, "all3"), expectedBattery(golden, "all3"), SKIPPED_CASES);
    expectScenario("vanilla", strip(vanilla.battery, "vanilla"), expectedBattery(golden, "vanilla"), SKIPPED_CASES);
    expectScenario(
      "damagedPack",
      strip(damaged.battery, "damagedPack"),
      expectedBattery(golden, "damagedPack"),
      SKIPPED_CASES,
    );
    const lateWant = structuredClone(golden.ts.late);
    lateWant.afterFileAppears = golden.expectedRust.overrides["late/hover/afterFileAppears"].value;
    expect(
      norm({
        missBefore: missBefore.info,
        afterFileAppears: missAfter.info,
        fileListBefore: lateListBefore,
        fileListAfter: lateListAfter,
      }),
    ).toEqual({
      ...lateWant,
      missBefore: lateWant.missBefore,
      afterFileAppears: { ...lateWant.afterFileAppears, cacheControl: "public, max-age=31536000" },
    });
    fs.rmSync(ROOT, { recursive: true, force: true });
  }, 600_000);
});

describe.skipIf(!OFF)("Visuals session with WHMM_NATIVE=off", () => {
  it("answers the native-addon error: no session can be opened without the addon", async () => {
    fs.mkdirSync(path.join(ROOT, "off"), { recursive: true });
    const loaded = await loadFresh(driverState, {
      userData: path.join(ROOT, "off"),
      allVanillaPackNames: ["db.pack"],
      dataFolder: path.join(ROOT, "off", "data"),
      skipSchema: true,
    });
    const open = parseAnswer(await loaded.call("getVisualsUnitsData", []));
    expect(open.success).toBe(false);
    expect(open.error).toMatch(/native addon/i);
    // S17-2a: every Visuals session handler needs the backend, so each answers the native-addon error.
    for (const answer of [
      await loaded.call("readVariantMeshDefinition", "visuals_none", "wm_all"),
      await loaded.call("getVisualsVariantMeshCatalog", "visuals_none", "wm_all"),
      await loaded.call("searchVisualsFiles", "visuals_none", ""),
      await loaded.call("extractVisualsFilesToDirectory", "visuals_none", "out", ["wm_all"]),
    ]) {
      expect(answer.success).toBe(false);
      expect(answer.error).toMatch(/native addon/i);
    }
    expect((await loaded.fetchProtocol("whmm://visuals-dds/visuals_none/wm_bc1.dds")).status).toBe(404);
    const uv = parseAnswer(await loaded.call("getUnitViewerCatalog", []));
    expect(uv.success).toBe(false);
    fs.rmSync(path.join(ROOT, "off"), { recursive: true, force: true });
  }, 120_000);
});
