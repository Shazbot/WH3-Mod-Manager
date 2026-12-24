// S18-1: the Rust Unit Viewer asset commands (`unit_viewer_asset`, `unit_viewer_assets_resolve`) called directly through
// the release addon over the S18-0 synthetic world, compared with the TypeScript golden
// (test/fixtures/unitViewerAssetsSyntheticGolden.json) after its `expectedRust.overrides`. The helper session is opened
// the way `getUnitViewerCatalog` does (the pack list: the vanilla packs without the audio, movies, terrain and tile
// prefixes, then the mods sorted and reversed). The URL parsing stays in Electron; here it is reproduced for the shapes
// the app builds, and the two malformed `%` escapes are skipped. Read counts (rustOnly D-PREWARM-COALESCE) cannot be seen
// through the addon: the Rust unit tests count them. Gated on the addon: with WHMM_NATIVE=off the test is skipped.
import { toSortedModArgs } from "../../src/featureModArgs";
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { unitAssetUrl } from "../../src/assetUrls";
import { createNativeBackend } from "../../src/backend/native";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { getNativeBinding } from "../../src/native/loader";
import type { NativeBackendHandle } from "../../src/native/loader";
import { ASSET_MOD_FILES, buildAssetsWorld, G, type AssetsWorld } from "../helpers/unitViewerAssetsWorld";
import { decodePngRgba, sha256 } from "../helpers/visualsSessionDriver";

const binding = getNativeBinding();
const ROOT = path.join(os.tmpdir(), "s18-1", `commands-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/unitViewerAssetsSyntheticGolden.json");
const EXPIRED = "Unit Viewer session expired";
const enc = encodeURIComponent;

type Json = any; // eslint-disable-line @typescript-eslint/no-explicit-any
interface Case {
  id: string;
  path?: string;
  url?: (sessionId: string) => string;
}
const hit = (id: string, assetPath: string): Case => ({ id, path: assetPath });
const rawUrl = (id: string, tail: (sid: string) => string): Case => ({ id, url: (sid) => `whmm://unit-asset/${tail(sid)}` });

// The cases of unitViewerAssetsTsGolden.node.test.ts (the two malformed-escape ones are skipped below).
const PROTOCOL_CASES: Case[] = [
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
  hit("noext_resolves_png", `${G}cand_png`),
  hit("noext_resolves_webp", `${G}cand_webp`),
  hit("noext_resolves_jpg", `${G}cand_jpg`),
  hit("noext_png_before_webp", `${G}cand_both`),
  hit("asked_webp_stored_png", `${G}ask_webp.webp`),
  hit("asked_jpg_stored_png", `${G}cand_png.jpg`),
  hit("asked_jpeg_stored_jpg", `${G}jpeg_ask.jpeg`),
  hit("mod_webp_beats_vanilla_png", `${G}prio.png`),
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
  hit("zero_byte_png", `${G}zero.png`),
  hit("zero_byte_dds", `${G}dds\\zero.dds`),
  hit("missing", `${G}missing.png`),
  hit("excluded_by_prefix_audio", `${G}audio_only.png`),
  hit("literal_mask_path", "mask_path"),
  hit("dotdot", "..\\..\\x.png"),
  hit("dds_bc1", `${G}dds\\bc1.dds`),
  hit("dds_bc2_non_square", `${G}dds\\bc2.dds`),
  hit("dds_bc3_non_square", `${G}dds\\bc3.dds`),
  hit("dds_bc7_non_power_of_two", `${G}dds\\bc7.dds`),
  hit("dds_dxt5_fourcc", `${G}dds\\dxt5.dds`),
  hit("dds_first_mod_wins", `${G}dds\\mod_over.dds`),
  hit("dds_bc4_unsupported", `${G}dds\\bc4_unsupported.dds`),
  hit("dds_truncated", `${G}dds\\bc1_truncated.dds`),
  { id: "unknown_session", url: () => `whmm://unit-asset/no-such-session/${enc(`${G}icon_all.png`)}` },
  rawUrl("no_segments", (sid) => enc(sid)),
  rawUrl("no_asset_segment", (sid) => `${enc(sid)}/`),
  rawUrl("empty_session_segment", () => `/${enc(`${G}icon_all.png`)}`),
  rawUrl("blank_path", (sid) => `${enc(sid)}/%20`),
  rawUrl("extra_segment_ignored", (sid) => `${enc(sid)}/${enc(`${G}icon_all.png`)}/extra`),
];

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

const sortedSet = (items: string[]) => [...items].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

/** `registerAssetProtocol`'s unit-asset parsing: the pieces after the host, decoded; a third piece is ignored. */
const parseUrl = (url: string): { sessionId?: string; assetPath?: string } => {
  const segments = new URL(url).pathname.split("/").map((piece) => decodeURIComponent(piece));
  if (segments[0] === "") segments.shift();
  return { sessionId: segments[0], assetPath: segments[1] };
};

interface Served {
  status: number;
  contentType?: string;
  body?: Buffer;
}

describe.skipIf(!binding)("Rust Unit Viewer asset commands against the S18-0 golden", () => {
  let backend: NativeBackendHandle;
  let world: AssetsWorld;
  let golden: Json;

  const call = async (name: string, args: unknown): Promise<Json> => JSON.parse(await backend.command(name, JSON.stringify(args)));
  const resolveCall = (sessionId: string, paths: string[], warm: boolean) =>
    call("unit_viewer_assets_resolve", { sessionId, paths, warm });

  /** What the adapter does with `unit_viewer_asset`: found gives 200, not found 404, an error 500. */
  const serve = async (sessionId: string, assetPath: string): Promise<Served> => {
    try {
      const reply = await backend.commandWithBuffers("unit_viewer_asset", JSON.stringify({ sessionId, path: assetPath }), []);
      const answer = JSON.parse(reply.json) as { found: boolean; mimeType?: string };
      if (!answer.found) return { status: 404 };
      return { status: 200, contentType: answer.mimeType, body: Buffer.from(reply.buffers[0]) };
    } catch {
      return { status: 500 };
    }
  };

  const serveUrl = async (url: string): Promise<Served> => {
    const { sessionId, assetPath } = parseUrl(url);
    if (!sessionId || !assetPath) return { status: 404 };
    return serve(sessionId, assetPath);
  };

  /** The golden record after the Rust overrides. */
  const expected = (section: string, session: string, id: string, frozen: Json): Json =>
    golden.expectedRust.overrides[`${section}/${session}/${id}`]?.value ?? frozen;

  const expectRecord = (served: Served, record: Json, label: string) => {
    expect(served.status, label).toBe(record.status);
    if (record.status !== 200) return;
    expect(served.contentType, label).toBe(record.contentType);
    if (record.rgbaSha256) {
      const png = decodePngRgba(served.body!);
      expect([png.rgbaSha256, png.width, png.height], label).toEqual([record.rgbaSha256, record.width, record.height]);
    } else {
      expect(served.body!.length, label).toBe(record.bytes);
      expect(sha256(served.body!), label).toBe(record.sha256);
    }
  };

  const packList = (mods: string[]) => {
    const vanilla = world.vanillaPackNames
      .filter((name) => !["audio_", "movies", "terrain", "tile"].some((prefix) => name.startsWith(prefix)))
      .map((name) => path.join(world.dataFolder, name));
    // sortByNameAndLoadOrder, reversed: the first sorted mod last
    return [...vanilla, ...[...mods].sort().reverse().map((name) => world.assetMods[name])];
  };

  const open = async (sessionId: string, mods: string[]) => {
    const answer = await call("unit_viewer_helper_session_open", {
      sessionId,
      game: "wh3",
      assetPackPaths: packList(mods),
      vanillaPackNames: world.vanillaPackNames,
      dataFolder: world.dataFolder,
      vanillaPackIndex: null,
    });
    expect(answer.success).toBe(true);
  };

  const CLEAN = [ASSET_MOD_FILES.a2, ASSET_MOD_FILES.a1, ASSET_MOD_FILES.b];
  const assetMod = (name: string) => ({
    path: world.assetMods[name],
    name,
    humanName: name.replace(/\.pack$/i, ""),
    loadOrder: undefined,
    lastChangedLocal: 0,
  });

  beforeAll(async () => {
    if (!binding) return;
    fs.rmSync(ROOT, { recursive: true, force: true });
    fs.mkdirSync(ROOT, { recursive: true });
    await initializeAllSchemaForGame("wh3");
    world = await buildAssetsWorld(path.join(ROOT, "world"), (name) => {
      const versions = DBNameToDBVersions.wh3[name];
      if (!versions?.length) throw new Error(`no schema for ${name}`);
      return versions[0];
    });
    golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8"));
    const worldRoot = path.join(ROOT, "world");
    freezeRustWorld("unitViewerAssets", worldRoot, ["game", "mods", "mods-assets"], {
      scenarios: {
        clean: toSortedModArgs(CLEAN.map((name) => assetMod(name))),
        damaged: toSortedModArgs([...CLEAN, ASSET_MOD_FILES.damaged].map((name) => assetMod(name))),
      },
      vanillaPackNames: world.vanillaPackNames,
      protocol: PROTOCOL_CASES.map((c) => ({ id: c.id, url: c.url ? c.url("SID") : unitAssetUrl("SID", c.path ?? "") })),
      prewarm: PREWARM_LIST,
    });
    backend = createNativeBackend(
      () => undefined,
      () => undefined,
    );
  });
  afterAll(() => {
    backend?.releaseMemory?.();
    fs.rmSync(ROOT, { recursive: true, force: true });
  });

  it("answers every protocol case of the clean and the damaged session as the golden does after the overrides", async () => {
    await open("clean", CLEAN);
    await open("damaged", [...CLEAN, ASSET_MOD_FILES.damaged]);
    for (const session of ["clean", "damaged"]) {
      for (const item of PROTOCOL_CASES) {
        const url = item.url ? item.url(session) : unitAssetUrl(session, item.path ?? "");
        const record = expected("protocol", session, item.id, golden.ts.protocol[session][item.id]);
        expectRecord(await serveUrl(url), record, `${session}/${item.id}`);
      }
    }
    // a second pass is served from the cache with the same answers
    for (const item of PROTOCOL_CASES) {
      const url = item.url ? item.url("clean") : unitAssetUrl("clean", item.path ?? "");
      expectRecord(await serveUrl(url), golden.ts.protocol.clean[item.id], `warm/${item.id}`);
    }
  });

  it("resolves the details icons without reading and the prewarm lists as sets", async () => {
    await open("clean", CLEAN);
    await open("damaged", [...CLEAN, ASSET_MOD_FILES.damaged]);
    for (const session of ["clean", "damaged"]) {
      for (const unit of ["u_inf", "u_lord", "u_dummy"]) {
        const frozen = expected("details", session, unit, golden.ts.details[session][unit]);
        if (!frozen.success) continue;
        const icons = Object.keys(frozen.icons ?? {});
        const answer = await resolveCall(session, [...icons, `ui\\battle ui\\ability_icons\\nope.png`], false);
        expect(answer.expired).toBe(false);
        expect(sortedSet(answer.resolved), `${session}/${unit}`).toEqual(sortedSet(icons));
        for (const [iconPath, icon] of Object.entries(frozen.icons ?? {}) as Array<[string, Json]>) {
          expectRecord(await serveUrl(icon.url.replace("S:" + session, enc(session))), icon.response, `${session}/${unit}/${iconPath}`);
        }
      }
    }
    const lists: Record<string, string[] | undefined> = {
      full: PREWARM_LIST,
      again: PREWARM_LIST,
      duplicate_spellings: [`${G}across.png`, `UI\\Golden\\Across.PNG`, `ui/golden/across.png`],
      empty_list: [],
      undefined_list: [],
      answered_by_mods: [`${G}icon_all.png`, `${G}icon_only_a1.png`],
      vanilla_only: [`${G}icon_vanilla_only.png`],
      missing_only: [`${G}missing.png`],
    };
    for (const session of ["clean", "damaged"]) {
      for (const [id, paths] of Object.entries(lists)) {
        const frozen = golden.ts.prewarm[session]?.[id];
        if (!frozen) continue;
        const record = expected("prewarm", session, id, frozen);
        const answer = await resolveCall(session, paths ?? [], true);
        expect(answer.expired).toBe(false);
        expect(record.success, `${session}/${id}`).toBe(true);
        expect(sortedSet(answer.resolved), `${session}/${id}`).toEqual(record.resolvedSorted);
      }
    }
    // the protocol after a prewarm serves the same bytes
    expectRecord(await serveUrl(unitAssetUrl("clean", `${G}dds\\bc1.dds`)), golden.ts.prewarm.clean.protocolAfterPrewarm.responses[2], "after prewarm");
  });

  it("answers an unknown session as expired (details, prewarm) or not found (protocol)", async () => {
    const answer = await resolveCall("no-such-session", [`${G}icon_all.png`], true);
    expect(answer).toEqual({ resolved: [], expired: true });
    expect(golden.ts.prewarm.clean.unknown_session.error).toBe(EXPIRED);
    expect((await resolveCall("no-such-session", [], false)).expired).toBe(true);
    expect((await serve("no-such-session", `${G}icon_all.png`)).status).toBe(404);
  });

  it("evicts the oldest created session when a third opens, even after the first was used", async () => {
    await open("c1", CLEAN);
    await open("c2", CLEAN);
    expect((await serve("c1", `${G}icon_all.png`)).status).toBe(200);
    await open("c3", CLEAN);
    expect((await serve("c1", `${G}icon_all.png`)).status).toBe(404);
    expect((await resolveCall("c1", [`${G}icon_all.png`], false)).expired).toBe(true);
    expect((await serve("c2", `${G}icon_all.png`)).status).toBe(200);
    expect((await serve("c3", `${G}icon_all.png`)).status).toBe(200);
  });

  it("serves a burst and a concurrent prewarm of one file with identical bytes", async () => {
    await open("burst", CLEAN);
    const target = `${G}mime\\m.gif`;
    const [warm, ...served] = await Promise.all([
      resolveCall("burst", [target], true),
      ...Array.from({ length: 8 }, () => serve("burst", target)),
    ]);
    expect(warm.resolved).toEqual([target]);
    expect(new Set(served.map((s) => `${s.status}|${s.contentType}|${sha256(s.body!)}`)).size).toBe(1);
    expect(served[0].contentType).toBe("image/gif");
  });

  it("clears the sessions on visuals_reset", async () => {
    await open("reset", CLEAN);
    expect((await serve("reset", `${G}icon_all.png`)).status).toBe(200);
    await call("visuals_reset", {});
    expect((await serve("reset", `${G}icon_all.png`)).status).toBe(404);
  });
});

describe.runIf(!binding)("Rust Unit Viewer asset commands (skipped)", () => {
  it.skip("needs the native addon: run with WHMM_NATIVE=on after yarn build:native", () => undefined);
});
