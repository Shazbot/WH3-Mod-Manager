// Inputs of the native-vs-golden tests (M9 faction removal, M10 campaign save). The expected outputs live in
// test/fixtures/*Golden.json; they were frozen from the TypeScript implementations before those were removed.
import { createHash } from "node:crypto";
import {
  buildMiniCampaignSave,
  MINI_CAMPAIGN_INVALID_EDITS,
  MINI_CAMPAIGN_RESOURCES,
  MINI_CAMPAIGN_SCENARIOS,
} from "./campaignSaveFixture";
import { buildMiniCampaignState } from "./campaignStateFixture";
import { buildMiniStartpos, wrapCompressed } from "./esfFixture";

export const sha256 = (bytes: Buffer): string => createHash("sha256").update(bytes).digest("hex");

// ---- M10 ----

export interface CampaignReadCase {
  id: string;
  bytes: Buffer;
  resources: Record<string, string> | undefined;
}
export interface CampaignEditCase {
  id: string;
  bytes: Buffer;
  edits: unknown;
}

export const campaignInputs = async () => {
  const plain = buildMiniCampaignSave();
  return { plain, compressed: await wrapCompressed(plain) };
};

/** Malformed saves, shared by the read and the edit cases. */
export const malformedSaves = (plain: Buffer): [string, Buffer | undefined][] => [
  ["missing", undefined],
  ["empty", Buffer.alloc(0)],
  ["short", Buffer.alloc(10)],
  ["unknown codec", Buffer.concat([Buffer.from([0x34, 0x12, 0, 0]), Buffer.alloc(40)])],
  ["truncated tail", plain.subarray(0, plain.length - 6)],
  ["bad marker", Buffer.concat([plain.subarray(0, 16), Buffer.from([0x01]), plain.subarray(17)])],
  ["garbage", Buffer.from("this is not an esf file at all, really")],
];

export const campaignReadCases = async (): Promise<CampaignReadCase[]> => {
  const { plain, compressed } = await campaignInputs();
  const cases: CampaignReadCase[] = [];
  for (const [label, bytes] of [
    ["plain", plain],
    ["compressed", compressed],
  ] as const) {
    cases.push({ id: `${label}:resources`, bytes, resources: MINI_CAMPAIGN_RESOURCES });
    cases.push({ id: `${label}:none`, bytes, resources: undefined });
  }
  for (const root of ["CAMPAIGN_SAVE_GAME", "CAMPAIGN_STARTPOS"] as const) {
    cases.push({ id: `state:${root}`, bytes: buildMiniCampaignState(root), resources: undefined });
  }
  for (const [label, bytes] of malformedSaves(plain)) {
    if (bytes) cases.push({ id: `bad:${label}`, bytes, resources: undefined });
  }
  return cases;
};

export const campaignEditCases = async (): Promise<CampaignEditCase[]> => {
  const { plain, compressed } = await campaignInputs();
  const cases: CampaignEditCase[] = [];
  for (const scenario of MINI_CAMPAIGN_SCENARIOS) {
    cases.push({ id: `${scenario.name}:plain`, bytes: plain, edits: scenario.edits });
    cases.push({ id: `${scenario.name}:compressed`, bytes: compressed, edits: scenario.edits });
  }
  for (const { name, edits } of MINI_CAMPAIGN_INVALID_EDITS) cases.push({ id: `invalid:${name}`, bytes: plain, edits });
  const bad: Buffer[] = [
    Buffer.alloc(0),
    Buffer.alloc(10),
    Buffer.concat([Buffer.from([0x34, 0x12, 0, 0]), Buffer.alloc(40)]),
    plain.subarray(0, plain.length - 6),
    Buffer.from("this is not an esf file at all, really"),
  ];
  bad.forEach((bytes, i) => cases.push({ id: `malformed:${i}`, bytes, edits: { actions: [] } }));
  return cases;
};

/** The edits of the "applying the same transfer twice" test. */
export const REAPPLY_EDITS = { ownership: { test_region_altdorf: "emp_talabecland" }, actions: [] };

// ---- M9 ----

export interface RemovalOptions {
  keepRegionOwners: boolean;
  transfers?: Record<string, string>;
}
export interface RemovalCase {
  id: string;
  bytes: Buffer;
  keys: string[];
  options: RemovalOptions;
}

export const removalCases = async (): Promise<RemovalCase[]> => {
  const mini = buildMiniStartpos();
  const keep = { keepRegionOwners: true };
  const noKeep = { keepRegionOwners: false };
  const f = mini.freeKeys;
  const r = mini.regionOwners;
  const outer = await wrapCompressed(mini.inner);
  const c = (id: string, bytes: Buffer, keys: string[], options: RemovalOptions): RemovalCase => ({
    id,
    bytes,
    keys,
    options,
  });
  const cases: RemovalCase[] = [
    c("one", mini.inner, [f[2]], keep),
    c("several", mini.inner, [f[0], f[3], f[5], f[7]], keep),
    c("keep-owners", mini.inner, [r[0], f[4], r[2]], keep),
    c("transfer", mini.inner, [r[0], f[6]], { keepRegionOwners: false, transfers: { [r[0]]: r[1] } }),
    c("transfer-two", mini.inner, r.slice(0, 2), {
      keepRegionOwners: false,
      transfers: Object.fromEntries(r.slice(0, 2).map((k) => [k, r[3]])),
    }),
    c("duplicates", mini.inner, [f[1], "no_such_faction", f[1]], keep),
    c("max-free", mini.inner, f, keep),
    c("compressed", outer, [f[1], f[6]], keep),
    c("worker", mini.inner, [r[0], f[3], f[5]], keep),
    c("err:no-removable", mini.inner, [r[0]], keep),
    c("err:none-present", mini.inner, ["unknown_key"], keep),
    c("err:owner-no-transfer", mini.inner, [r[1]], noKeep),
    c("err:transfer-removed", mini.inner, [r[1], f[0]], { keepRegionOwners: false, transfers: { [r[1]]: f[0] } }),
    c("err:invalid-transfer", mini.inner, [f[0]], { keepRegionOwners: true, transfers: { [f[0]]: "nobody" } }),
    c("err:dangling", buildMiniStartpos({ danglingReference: "faction_08" }).inner, ["faction_08"], keep),
  ];
  for (const name of [
    "FACTION_ARRAY",
    "CAI_WORLD_FACTIONS",
    "CAI_WORLD_UNITS",
    "CAI_INTERFACE_MANAGERS",
    "DIPLOMACY_MANAGER",
    "CAI_INFLUENCE_MAP_MANAGER",
    "FACTION_TARGETS",
  ]) {
    cases.push(c(`err:missing-${name}`, buildMiniStartpos({ omit: [name] }).inner, [f[2]], keep));
  }
  const keys = [f[2]];
  cases.push(
    c("err:size-larger", await wrapCompressed(mini.inner, { declaredSize: mini.inner.length + 10 }), keys, keep),
    c("err:size-smaller", await wrapCompressed(mini.inner, { declaredSize: mini.inner.length - 10 }), keys, keep),
    c(
      "err:truncated-stream",
      await wrapCompressed(mini.inner, { stream: Buffer.from([1, 2, 3, 4, 5, 6]) }),
      keys,
      keep,
    ),
    c("err:lz4", await wrapCompressed(mini.inner, { props: Buffer.from([0x04, 0x22, 0x4d, 0x18, 0]) }), keys, keep),
    c("err:zstd", await wrapCompressed(mini.inner, { props: Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 0]) }), keys, keep),
    c("err:unrecognised", await wrapCompressed(mini.inner, { props: Buffer.from([1, 2, 3, 4, 5]) }), keys, keep),
    c("err:short-props", await wrapCompressed(mini.inner, { props: Buffer.from([0x5d, 0, 0, 4]) }), keys, keep),
    c("err:header", Buffer.from([1, 2, 3]), ["a"], keep),
  );
  const broken = Buffer.from(mini.inner);
  broken.writeUInt32LE(broken.length + 100, 12);
  cases.push(c("err:string-table", broken, ["a"], keep));
  cases.push(c("err:truncated-file", mini.inner.subarray(0, mini.inner.length - 9), ["a"], keep));
  const marker = Buffer.from(mini.inner);
  marker[16 + 8] = 0x30;
  cases.push(c("err:marker", marker, ["a"], keep));
  for (let at = 16; at < 120; at += 3) {
    const flipped = Buffer.from(mini.inner);
    flipped[at] ^= 0x55;
    cases.push(c(`flip:${at}`, flipped, [f[2]], keep));
  }
  return cases;
};
