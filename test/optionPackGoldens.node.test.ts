import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { writeStartGamePack } from "../src/packFileSerializer";
import { DBNameToDBVersions } from "../src/schema";
import type { DBVersion, Pack, PackedFile, SchemaField } from "../src/packFileTypes";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * Byte goldens of the TypeScript `writeStartGamePack` (the launch option pack, `!!!!out.pack`). The Rust port must
 * produce these bytes. Inputs are synthetic. Regenerate only on purpose: WHMM_WRITE_OPTION_PACK_GOLDENS=1.
 */
const FIXTURE_DIR = path.join(__dirname, "fixtures", "optionPack");
const MANIFEST_PATH = path.join(FIXTURE_DIR, "manifest.json");
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

type CaseInput = {
  id: string;
  game: "wh3" | "attila";
  options: Record<string, boolean>;
  mixerStartposHex?: string;
  luaSocketLoader?: string;
  /** [faction, unit, isGeneral] rows of a mod's units_custom_battle_permissions_tables. */
  battlePermissionRows?: Array<[string, string, boolean]>;
};

const MIXER_HEX = "0102030405060708090a0b0c0d0e0f10";
const LUA = 'package.cpath = package.cpath .. ";C:/synthetic/?.dll"\nrequire("synthetic")\n';
const ROWS: CaseInput["battlePermissionRows"] = [
  ["wh_main_emp_empire", "wh_main_emp_inf_swordsmen", false],
  ["wh_main_emp_empire", "wh_main_emp_cha_general", true],
  ["wh_main_brt_bretonnia", "wh_main_brt_cav_knights", true],
];

export const CASES: CaseInput[] = [
  { id: "wh3-skip-intro", game: "wh3", options: { isSkipIntroMoviesEnabled: true } },
  { id: "wh3-script-logging", game: "wh3", options: { isScriptLoggingEnabled: true } },
  { id: "wh3-auto-custom-battle", game: "wh3", options: { isAutoStartCustomBattleEnabled: true } },
  { id: "wh3-auto-new-campaign", game: "wh3", options: { isAutoStartNewCampaignEnabled: true } },
  { id: "wh3-luasocket", game: "wh3", options: { isLuaSocketEnabled: true }, luaSocketLoader: LUA },
  {
    id: "wh3-mixer-startpos",
    game: "wh3",
    options: { isRemoveUnusedMixerFactionsEnabled: true },
    mixerStartposHex: MIXER_HEX,
  },
  {
    id: "wh3-units-as-generals",
    game: "wh3",
    options: { isMakeUnitsGeneralsEnabled: true },
    battlePermissionRows: ROWS,
  },
  {
    id: "wh3-combo-all",
    game: "wh3",
    options: {
      isMakeUnitsGeneralsEnabled: true,
      isSkipIntroMoviesEnabled: true,
      isScriptLoggingEnabled: true,
      isAutoStartNewCampaignEnabled: true,
      isRemoveUnusedMixerFactionsEnabled: true,
      isLuaSocketEnabled: true,
    },
    mixerStartposHex: MIXER_HEX,
    luaSocketLoader: LUA,
    battlePermissionRows: ROWS,
  },
  {
    id: "wh3-custom-battle-wins-over-campaign",
    game: "wh3",
    options: {
      isAutoStartCustomBattleEnabled: true,
      isAutoStartNewCampaignEnabled: true,
      isScriptLoggingEnabled: true,
    },
  },
  { id: "attila-script-logging", game: "attila", options: { isScriptLoggingEnabled: true } },
  {
    id: "attila-combo",
    game: "attila",
    options: { isScriptLoggingEnabled: true, isSkipIntroMoviesEnabled: true, isLuaSocketEnabled: true },
    luaSocketLoader: LUA,
  },
];

const PERMISSIONS_TABLE = "units_custom_battle_permissions_tables";
const permissionsSchema = (): DBVersion => {
  const f = (name: string, type: string) => ({
    name,
    field_type: type,
    is_key: false,
    default_value: "",
    is_filename: false,
    is_reference: [],
    description: "",
    ca_order: 0,
    is_bitwise: 0,
    enum_values: {},
  });
  return {
    version: 10,
    fields: [
      f("faction", "StringU8"),
      f("general_unit", "Boolean"),
      f("unit", "StringU8"),
      f("siege_unit_attacker", "Boolean"),
      f("siege_unit_defender", "Boolean"),
      f("general_portrait", "OptionalStringU8"),
      f("general_uniform", "OptionalStringU8"),
      f("set_piece_character", "OptionalStringU8"),
      f("campaign_exclusive", "Boolean"),
      f("armory_item_set", "OptionalStringU8"),
    ] as DBVersion["fields"],
  };
};
const str = (value: string): SchemaField => ({
  type: "StringU8",
  fields: [
    { type: "Int16", val: value.length },
    { type: "String", val: value },
  ],
});
const bool = (value: boolean): SchemaField => ({ type: "Boolean", fields: [{ type: "UInt8", val: value ? 1 : 0 }] });
const optionalEmpty = (): SchemaField => ({ type: "OptionalStringU8", fields: [{ type: "UInt8", val: 0 }] });
const permissionRow = ([faction, unit, general]: [string, string, boolean]): SchemaField[] => [
  str(faction),
  bool(general),
  str(unit),
  bool(false),
  bool(false),
  optionalEmpty(),
  optionalEmpty(),
  optionalEmpty(),
  bool(false),
  optionalEmpty(),
];
const makePack = (name: string, packedFiles: PackedFile[]): Pack => ({
  name,
  path: `C:\\synthetic\\${name}`,
  packedFiles,
  packHeader: {} as Pack["packHeader"],
  lastChangedLocal: 0,
  size: 0,
  readTables: "all",
});
const permissionsFile = (name: string, rows: Array<[string, string, boolean]>): PackedFile => ({
  name: `db\\${PERMISSIONS_TABLE}\\${name}`,
  file_size: 0,
  start_pos: 0,
  version: 10,
  schemaFields: rows.flatMap(permissionRow),
});
/** A synthetic vanilla db.pack plus one mod pack, the shape createBattlePermissionsData reads. */
export const buildPermissionPacks = (rows: Array<[string, string, boolean]>) => {
  const dbPack = makePack("db.pack", [permissionsFile("data__", [["wh_main_emp_empire", "vanilla_unit", false]])]);
  const modPack = makePack("synthetic_mod.pack", [permissionsFile("mod_rows", rows)]);
  return { packsData: [dbPack, modPack], enabledMods: [{ name: modPack.name, path: modPack.path }] };
};

const originalGame = appData.currentGame;
const originalSchema = DBNameToDBVersions.wh3[PERMISSIONS_TABLE];
afterEach(() => {
  appData.currentGame = originalGame;
  if (originalSchema) DBNameToDBVersions.wh3[PERMISSIONS_TABLE] = originalSchema;
  else delete DBNameToDBVersions.wh3[PERMISSIONS_TABLE];
});

const render = async (input: CaseInput): Promise<Buffer> => {
  appData.currentGame = input.game;
  DBNameToDBVersions.wh3[PERMISSIONS_TABLE] = [permissionsSchema()];
  const { packsData, enabledMods } = buildPermissionPacks(input.battlePermissionRows ?? [["f", "u", false]]);
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-option-pack-golden-"));
  try {
    const outPath = path.join(directory, "!!!!out.pack");
    const wrote = await writeStartGamePack(
      packsData,
      outPath,
      enabledMods as never,
      input.options as unknown as StartGameOptions,
      input.mixerStartposHex ? Buffer.from(input.mixerStartposHex, "hex") : undefined,
      input.luaSocketLoader,
    );
    return await readFile(outPath);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
};

describe("launch option pack byte goldens", () => {
  if (process.env.WHMM_WRITE_OPTION_PACK_GOLDENS === "1") {
    it("writes the goldens", async () => {
      const manifest: unknown[] = [];
      for (const input of CASES) {
        const bytes = await render(input);
        await writeFile(path.join(FIXTURE_DIR, `${input.id}.pack`), bytes);
        manifest.push({ ...input, file: `${input.id}.pack`, sha256: sha(bytes), size: bytes.length });
      }
      await writeFile(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n");
    });
    return;
  }

  it("lists every case in the manifest, with unchanged inputs", async () => {
    const manifest = JSON.parse(await readFile(MANIFEST_PATH, "utf8")) as Array<CaseInput & { file: string }>;
    expect(manifest.map(({ file: _file, sha256: _sha, size: _size, ...input }: any) => input)).toEqual(CASES);
  });

  for (const input of CASES) {
    it(`writes ${input.id} byte for byte`, async () => {
      const manifest = JSON.parse(await readFile(MANIFEST_PATH, "utf8")) as Array<{ id: string; sha256: string }>;
      const golden = await readFile(path.join(FIXTURE_DIR, `${input.id}.pack`));
      expect(manifest.find((entry) => entry.id === input.id)?.sha256).toBe(sha(golden));
      const bytes = await render(input);
      expect(sha(bytes)).toBe(sha(golden));
      expect(bytes.equals(golden)).toBe(true);
    });
  }
});
