import * as fs from "node:fs";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { writeRawPack, type RawPackWriteMetadata } from "../../src/packCore";
import { indexExactVanillaLocPackSet } from "../../src/vanillaLocCache/exactSource";
import {
  getVanillaLocCacheFileName,
  getVanillaLocCacheFilePath,
  getVanillaLocCacheIdentity,
  getVanillaLocCachePackSetKey,
} from "../../src/vanillaLocCache/identity";
import { getVanillaLocalisationPackNames } from "../../src/vanillaLocCache/packs";
import { closeVanillaLocCaches, openOrBuildVanillaLocCache } from "../../src/vanillaLocCache/store";
import { buildVanillaLocCacheBytes } from "../helpers/tsVanillaCacheBuilders";

/**
 * TypeScript-produced WLCC store strings that the Rust store (`whmm-backend` `vanilla_loc_store.rs`) must match:
 * the localisation pack set, pack-set key and file name, identity of missing packs, and the `.id` text. Regenerate the
 * golden only with WHMM_WRITE_CACHE_GOLDENS=1.
 *
 * With WHMM_S9_4_WLCC_WORLD=<empty dir> it also writes a real world there (packs, TS-written `.bin` + `.id`, and
 * `ts.json` with the TS identity, file name, fingerprints and entry orders) for the Rust test `ts_written_files_*`.
 */
const goldenPath = path.join(__dirname, "..", "fixtures", "vanillaLocCacheStoreGolden.json");

vi.mock("../../src/vanillaLocCache/nativeBuild", () => ({
  buildVanillaLocCacheExact: async () =>
    buildVanillaLocCacheBytes([
      ["a_key", "a value", "local_en.pack", 0],
      ["b_key", "b value", "local_ge.pack", 1],
    ] as never),
}));

afterEach(() => closeVanillaLocCaches());

const allNames = [
  "data.pack",
  "local_ge.pack",
  "local_en_b.pack",
  "local_en.pack",
  "local_sp.pack",
  "local_kr.pack",
  "local_br.pack",
  "local_ja.pack",
  "local_jp.pack",
  "local_fr.pack",
  "local_ru2.pack",
  "local_ru.pack",
  "Local_pl.pack",
];

const metadata: RawPackWriteMetadata = {
  game: "wh3",
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};

const compute = () => {
  const languages: Array<[string | undefined, boolean]> = [
    [undefined, false],
    ["", false],
    ["en", false],
    ["de", false],
    ["es", false],
    ["ko", false],
    ["pt", false],
    ["ja", false],
    ["fr", false],
    ["ru", false],
    ["pl", false],
    ["zh", false],
    ["de", true],
  ];
  const packNames = languages.map(([language, english]) => ({
    language: language ?? null,
    useEnglish: english,
    names: getVanillaLocalisationPackNames(allNames, language, english),
  }));
  const sets: string[][] = [
    ["C:\\game\\data\\local_en.pack"],
    ["C:\\game\\data\\local_en.pack", "C:\\game\\data\\local_ge.pack"],
    ["C:\\game\\data\\local_ge.pack", "C:\\game\\data\\local_en.pack"],
    ["c:/other/../x/local_de.pack", "D:\\Mods\\..\\Data\\local_en.pack"],
    [],
  ];
  const keys = sets.map((packPaths) => {
    const key = getVanillaLocCachePackSetKey("wh3", packPaths);
    return { packPaths, key, fileName: getVanillaLocCacheFileName("wh3", key) };
  });
  const missingIdentity = getVanillaLocCacheIdentity("wh3", [
    "C:\\whmm-s9-4-does-not-exist\\local_en.pack",
    "C:\\whmm-s9-4-does-not-exist\\..\\other\\local_ge.pack",
  ]);
  const stamp = JSON.stringify({
    identity: "0123456789abcdef0123456789abcdef01234567",
    contentSha256: "ab".repeat(32),
    sourceFormat: "packCore-exact-loc",
    decoderRevision: "packCore-loc-v2",
    orderFingerprint: "cd".repeat(32),
  });
  return { packNames, keys, missingIdentity, stamp };
};

describe("vanilla loc cache store strings", () => {
  it("matches the checked-in TypeScript output", () => {
    const actual = compute();
    if (process.env.WHMM_WRITE_CACHE_GOLDENS === "1") {
      fs.writeFileSync(goldenPath, `${JSON.stringify(actual, null, 2)}\n`);
    }
    expect(actual).toEqual(JSON.parse(fs.readFileSync(goldenPath, "utf8")));
  });

  it.skipIf(!process.env.WHMM_S9_4_WLCC_WORLD)("writes a real world with a TS-written cache for Rust", async () => {
    const root = process.env.WHMM_S9_4_WLCC_WORLD!;
    const data = path.join(root, "data");
    const user = path.join(root, "user");
    fs.mkdirSync(data, { recursive: true });
    fs.mkdirSync(user, { recursive: true });
    const loc = (text: string) => Buffer.from(text);
    await writeRawPack(
      path.join(data, "local_en.pack"),
      [
        { name: "text\\z.loc", buffer: loc("z") },
        { name: "text\\a.loc", buffer: loc("a") },
        { name: "text\\B.loc", buffer: loc("B") },
        { name: "text\\_x.loc", buffer: loc("x") },
        { name: "text\\empty.loc", buffer: loc("e") },
        { name: "db\\t_tables\\data__", buffer: loc("db") },
      ],
      metadata,
    );
    await writeRawPack(
      path.join(data, "local_ge.pack"),
      [
        { name: "text\\ge.loc", buffer: loc("g") },
        { name: "text\\Upper.LOC", buffer: loc("u") },
      ],
      metadata,
    );
    const names = ["local_en.pack", "local_ge.pack"];
    const packPaths = names.map((name) => path.join(data, name));
    const gui = indexExactVanillaLocPackSet(packPaths, "wh3", "gui");
    const packIndex = indexExactVanillaLocPackSet(packPaths, "wh3", "packIndex");
    const reader = await openOrBuildVanillaLocCache({
      userDataPath: user,
      game: "wh3",
      packPaths,
      packSet: gui,
      sourceFormat: "packCore-exact-loc",
      decoderRevision: "packCore-loc-v2",
      orderFingerprint: gui.orderFingerprint,
    });
    expect(reader).toBeDefined();
    const binPath = getVanillaLocCacheFilePath(user, "wh3", packPaths);
    const key = getVanillaLocCachePackSetKey("wh3", packPaths);
    const order = (set: typeof gui) => set.packs.map((pack) => pack.locEntries.map((entry) => entry.name));
    fs.writeFileSync(
      path.join(root, "ts.json"),
      JSON.stringify({
        packNames: names,
        dataFolder: data,
        userDataPath: user,
        binPath,
        fileName: getVanillaLocCacheFileName("wh3", key),
        key,
        identity: getVanillaLocCacheIdentity("wh3", packPaths),
        guiFingerprint: gui.orderFingerprint,
        packIndexFingerprint: packIndex.orderFingerprint,
        guiOrder: order(gui),
        packIndexOrder: order(packIndex),
        stamp: fs.readFileSync(`${binPath}.id`, "utf8"),
      }),
    );
  });
});
