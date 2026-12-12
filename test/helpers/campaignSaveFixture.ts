// Builds a small synthetic CAAB campaign save (two factions, one region, a province, AI components) that exercises every
// edit kind of `applyCampaignEdits`. Originally copied from the removed tools/esf/src/edit/applyCampaignEdits.test.ts.
import { encodeAscii, encodeU32 } from "../../tools/esf/src/edit/addFaction";
import { CaabStringTables } from "../../tools/esf/src/esf/codecs/caabBinary";
import { CaabItem, CaabRecordNode } from "../../tools/esf/src/esf/codecs/caabTree";
import { writeCaabBuffer } from "../../tools/esf/src/esf/codecs/caabWriter";

const NAMES = [
  "CAMPAIGN_SAVE_GAME",
  "CAMPAIGN_ENV",
  "CAMPAIGN_SETUP",
  "CAMPAIGN_MODEL",
  "WORLD",
  "FACTION_ARRAY",
  "FACTION",
  "CHARACTER_ARRAY",
  "CHARACTER",
  "LOCOMOTABLE",
  "ARMY_ARRAY",
  "MILITARY_FORCE",
  "UNIT_CONTAINER",
  "UNITS_ARRAY",
  "UNIT",
  "UNIT_RECORD_KEY",
  "LINE_OF_SIGHT",
  "FAMILY_TREE",
  "FAMILY_MEMBER",
  "CHARACTER_DETAILS",
  "REGION_MANAGER",
  "REGIONS_ARRAY",
  "REGION",
  "REGION_SLOT_MANAGER",
  "REGION_SLOT_ARRAY",
  "REGION_SLOT",
  "REGION_BUILDING_MANAGER",
  "BUILDING_BASE",
  "CAMPAIGN_COMMAND_QUEUE_INDEX_TABLES",
  "OLD_DIPLOMACY_MANAGER",
  "OLD_DIPLOMACY_RELATIONSHIP",
  "PROVINCE_MANAGER",
  "PROVINCE_ARRAY",
  "PROVINCE",
  "FACTION_PROVINCE_MANAGER_ARRAY",
  "FACTION_PROVINCE_MANAGER",
  "SETTLEMENT",
  "GARRISON_RESIDENCE",
  "UNIT_HISTORY",
  "COMMANDER_DETAILS",
  "CAI_INTERFACE",
  "CAI_WORLD",
  "CAI_WORLD_FACTIONS",
  "CAI_FACTION",
  "OWNED_DIRECT",
  "CAI_WORLD_SETTLEMENTS",
  "CAI_SETTLEMENT",
  "CAI_WORLD_RESOURCE_MOBILES",
  "CAI_RESOURCE_MOBILE",
  "CAI_BDI_COMPONENT",
  "CAI_WORLD_CHARACTERS",
  "CAI_CHARACTER",
  "OWNED_INDIRECT",
];

export interface MiniCampaignSaveOptions {
  /** [current, max] soldiers of unit 568 (default 80, 80); the read reports `current / max * 100` as its health. */
  swordsmenSoldiers?: [number, number];
}

export function buildMiniCampaignSave(options: MiniCampaignSaveOptions = {}): Buffer {
  const strings: string[] = [];
  const A = (text: string) => {
    let id = strings.indexOf(text);
    if (id < 0) id = strings.push(text) - 1;
    return encodeAscii(id);
  };
  const u32 = (value: number) => encodeU32(value);
  const u16 = (value: number) => {
    const b = Buffer.alloc(3);
    b[0] = 0x07;
    b.writeUInt16LE(value, 1);
    return b;
  };
  const u8 = (value: number) => Buffer.from([0x06, value]);
  const f32 = (value: number) => {
    const b = Buffer.alloc(5);
    b[0] = 0x0a;
    b.writeFloatLE(value, 1);
    return b;
  };
  const bool = (value: boolean) => Buffer.from([value ? 0x12 : 0x13]);
  const coord = (x: number, y: number) => {
    const b = Buffer.alloc(9);
    b[0] = 0x0c;
    b.writeFloatLE(x, 1);
    b.writeFloatLE(y, 5);
    return b;
  };
  const bytes = (...buffers: Buffer[]): CaabItem => ({ kind: "bytes", data: Buffer.concat(buffers) });
  const rec = (name: string, group: CaabItem[]): CaabRecordNode => ({
    kind: "record",
    name,
    nameIndex: NAMES.indexOf(name),
    version: 0,
    flags: 0xe0,
    isRoot: name === "CAMPAIGN_SAVE_GAME",
    hasNestedBlocks: true,
    groups: [group],
    blockSizeWidth: 1,
    groupCountWidth: 1,
    groupSizeWidths: [1],
  });
  const many = (name: string, groups: CaabItem[][]): CaabRecordNode => ({
    ...rec(name, []),
    groups,
    groupSizeWidths: groups.map(() => 1),
  });
  const unit = (id: number, key: string, cur: number, max: number, commander: number, xp: number, rank: number) =>
    rec("UNIT", [
      bytes(u32(id)),
      rec("UNIT_RECORD_KEY", [bytes(A(key))]),
      bytes(u32(cur), u32(max), u32(commander), u32(xp), u8(rank)),
    ]);
  // World coordinates follow x = 0.5 * lx + 1, y = 0.25 * ly + 2.
  const character = (id: number, familyId: number, forceId: number, lx: number, ly: number, type = "general") =>
    rec("CHARACTER", [
      rec("LOCOMOTABLE", [bytes(coord(0.5 * lx + 1, 0.25 * ly + 2), u16(lx), u16(ly))]),
      bytes(u32(id), A(type), u32(familyId), u32(forceId), u16(65535), u16(65535), u32(0)),
      rec("LINE_OF_SIGHT", [
        bytes(bool(true), coord(0.5 * lx - 24, 0.25 * ly - 23), coord(0.5 * lx + 26, 0.25 * ly + 27)),
      ]),
    ]);
  const i32 = (value: number) => {
    const b = Buffer.alloc(5);
    b[0] = 0x04;
    b.writeInt32LE(value, 1);
    return b;
  };
  const arr = (marker: number, payload: Buffer) => Buffer.concat([Buffer.from([marker, payload.length]), payload]);
  const codes = (values: number[]) =>
    arr(
      0x4f,
      Buffer.concat(
        values.map((v) => {
          const b = Buffer.alloc(4);
          b.writeUInt32LE(v);
          return b;
        }),
      ),
    );
  // 15 direct values: [0] other id, [2] stance, [6]/[7] vassal/master turn, [12] access, [14] codes.
  const relation = (other: number, stance: string, access: number, list: number[]) =>
    rec("OLD_DIPLOMACY_RELATIONSHIP", [
      bytes(
        u32(other),
        i32(0),
        A(stance),
        i32(0),
        i32(0),
        i32(0),
        i32(0),
        i32(0),
        u32(0),
        u32(0),
        arr(0x56, Buffer.alloc(4)),
        u32(0),
        i32(access),
        A("neutral"),
        codes(list),
      ),
    ]);
  const second = rec("FACTION", [
    bytes(u32(327), A("emp_talabecland")),
    many("CHARACTER_ARRAY", [[character(200, 201, 70, 50, 50)], [character(310, 311, 910, 60, 90, "colonel")]]),
    many("ARMY_ARRAY", [
      [rec("MILITARY_FORCE", [bytes(u32(70), u32(200))])],
      [rec("MILITARY_FORCE", [bytes(u32(910), u32(310))])],
    ]),
    rec("OLD_DIPLOMACY_MANAGER", [relation(62, "neutral", 0, [1657, 1658])]),
  ]);
  const faction = rec("FACTION", [
    bytes(u32(62), A("emp_empire")),
    rec("OLD_DIPLOMACY_MANAGER", [relation(327, "neutral", 0, [1657, 1658])]),
    many("CHARACTER_ARRAY", [
      [character(122, 124, 66, 100, 200)],
      [character(130, 131, 67, 300, 40)],
      [character(140, 141, 68, 20, 360)],
      [character(300, 301, 900, 40, 80, "colonel")],
    ]),
    many("ARMY_ARRAY", [
      [
        rec("MILITARY_FORCE", [
          bytes(u32(66), u32(122)),
          rec("UNIT_CONTAINER", [
            rec("UNITS_ARRAY", [
              unit(569, "emp_cha_karl", 3216, 3216, 122, 0, 0),
              unit(567, "emp_halberdiers", 90, 90, 0, 700, 1),
              unit(568, "emp_swordsmen", ...(options.swordsmenSoldiers ?? [80, 80]), 0, 1234, 2),
            ]),
          ]),
        ]),
      ],
      [rec("MILITARY_FORCE", [bytes(u32(67), u32(130))])],
      [rec("MILITARY_FORCE", [bytes(u32(68), u32(140))])],
      [
        rec("MILITARY_FORCE", [
          bytes(u32(900), u32(300)),
          rec("UNIT_CONTAINER", [
            rec("UNITS_ARRAY", [
              rec("UNIT", [
                bytes(u32(9001)),
                rec("UNIT_HISTORY", [bytes(u32(62))]),
                rec("COMMANDER_DETAILS", [bytes(A("emp_empire"))]),
                rec("UNIT_RECORD_KEY", [bytes(A("emp_garrison"))]),
                bytes(u32(10), u32(10), u32(300), u32(0), u8(0)),
              ]),
            ]),
          ]),
        ]),
      ],
    ]),
  ]);
  const member = (familyId: number, charId: number, subtype: string, type = "general") =>
    rec("FAMILY_MEMBER", [
      bytes(u32(familyId)),
      rec("CHARACTER_DETAILS", [bytes(A("emp_empire"), u32(charId), A(""), A(type), A(subtype), A("art_set"))]),
    ]);
  const slot = (instance: string, template: string, type: string, building: string | null) =>
    rec("REGION_SLOT", [
      bytes(A(instance), A(template), A(type)),
      rec(
        "REGION_BUILDING_MANAGER",
        building === null
          ? []
          : [
              rec("BUILDING_BASE", [
                bytes(
                  u32(679),
                  A(building),
                  f32(5 + Number(/(\d+)$/.exec(building)![1]) - 1),
                  f32(5 + Number(/(\d+)$/.exec(building)![1]) - 1),
                  A("emp_empire"),
                  bool(false),
                  A("sub"),
                ),
              ]),
            ],
      ),
    ]);
  const region = rec("REGION", [
    bytes(
      u32(1),
      A("test_region_altdorf"),
      u32(0),
      u32(200),
      u32(62),
      A("emp_empire"),
      A("sub"),
      bool(false),
      bool(false),
      A(""),
      A("emp_empire"),
      A(""),
    ),
    rec("SETTLEMENT", [
      rec("GARRISON_RESIDENCE", [
        bytes(u32(1), u32(66), u32(0), arr(0x56, Buffer.alloc(0)), u32(0), u32(0), u32(900), u32(0)),
      ]),
    ]),
    rec("REGION_SLOT_MANAGER", [
      rec("REGION_SLOT_ARRAY", [
        slot("r:0", "tpl_main", "secondary", "emp_settlement_1"),
        slot("r:1", "tpl_sec", "secondary", null),
        slot("r:2", "tpl_primary", "primary", "emp_capital_1"),
      ]),
    ]),
  ]);
  const root = rec("CAMPAIGN_SAVE_GAME", [
    rec("CAMPAIGN_ENV", [
      rec("CAMPAIGN_SETUP", [bytes(A("wh3_main_combi"))]),
      rec("CAMPAIGN_MODEL", [
        rec("CAMPAIGN_COMMAND_QUEUE_INDEX_TABLES", [bytes(u32(1), u32(2), u32(3), u32(4), u32(5), u32(1363), u32(7))]),
        rec("WORLD", [
          many("FACTION_ARRAY", [[faction], [second]]),
          many("FAMILY_TREE", [
            [member(124, 122, "emp_karl_franz")],
            [member(201, 200, "emp_t")],
            [member(131, 130, "emp_a")],
            [member(141, 140, "emp_b")],
            [member(301, 300, "emp_col", "colonel")],
            [member(311, 310, "emp_col2", "colonel")],
          ]),
          rec("REGION_MANAGER", [many("REGIONS_ARRAY", [[region]])]),
          rec("PROVINCE_MANAGER", [
            rec("PROVINCE_ARRAY", [
              rec("PROVINCE", [
                bytes(u32(37)),
                many("FACTION_PROVINCE_MANAGER_ARRAY", [
                  [
                    rec("FACTION_PROVINCE_MANAGER", [bytes(u32(57), u32(62), arr(0x57, Buffer.from([1, 0, 2, 0])))]),
                    rec("FACTION_PROVINCE_MANAGER", [bytes(u32(58), u32(327), arr(0x56, Buffer.from([9])))]),
                  ],
                ]),
              ]),
            ]),
          ]),
        ]),
        rec("CAI_INTERFACE", [
          rec("CAI_WORLD", [
            rec("CAI_WORLD_FACTIONS", [
              rec("OWNED_DIRECT", [bytes(u32(7639))]),
              rec("OWNED_DIRECT", [bytes(u32(20664))]),
              rec("CAI_FACTION", [
                bytes(
                  arr(0x57, Buffer.from([0x93, 0, 0x6f, 4])),
                  u32(0),
                  u32(0),
                  arr(0x58, Buffer.from([0, 0xd8, 0x3e, 3, 0xd8, 0x1c])),
                  arr(0x58, Buffer.from([0, 0xd8, 0x3d, 3, 0xd8, 0x1b])),
                ),
              ]),
              rec("CAI_FACTION", [
                bytes(
                  arr(0x57, Buffer.from([0x0d, 5])),
                  u32(0),
                  u32(0),
                  arr(0x57, Buffer.from([0xb5, 0xf1])),
                  arr(0x57, Buffer.from([0xb4, 0xf1])),
                ),
              ]),
            ]),
            rec("CAI_WORLD_SETTLEMENTS", [
              rec("CAI_SETTLEMENT", [bytes(u32(0), u32(0), u32(1))]),
              rec("OWNED_DIRECT", [bytes(u32(7639))]),
            ]),
            rec("CAI_WORLD_RESOURCE_MOBILES", [
              rec("CAI_RESOURCE_MOBILE", [
                bytes(
                  u32(251931),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(0),
                  u32(900),
                ),
              ]),
              rec("OWNED_DIRECT", [bytes(u32(7639))]),
              rec("CAI_BDI_COMPONENT", [bytes(u32(251932))]),
            ]),
            rec("CAI_WORLD_CHARACTERS", [
              rec("CAI_CHARACTER", [bytes(u32(0), u32(0), u32(0), u32(300))]),
              rec("OWNED_INDIRECT", [bytes(u32(7639))]),
            ]),
          ]),
        ]),
      ]),
    ]),
  ]);
  const tables: CaabStringTables = {
    recordNames: NAMES,
    utf8ById: new Map(strings.map((text, id) => [id, text])),
    utf16ById: new Map(),
    entries: [
      ...NAMES.map((text, id) => ({ table: "record_name" as const, text, id, offset: 0, length: text.length })),
      ...strings.map((text, id) => ({ table: "utf8" as const, text, id, offset: 0, length: text.length })),
    ],
  };
  return writeCaabBuffer({
    header: { codecId: 0xabca, unknown1: 0, creationDate: 0, recordNamesOffset: 0 },
    tables,
    root,
    source: Buffer.alloc(0),
  });
}

/** `slot_templates_tables` key (lower case) -> resource, for the extract tests. */
export const MINI_CAMPAIGN_RESOURCES: Record<string, string> = { tpl_main: "res_main", tpl_sec: "res_sec" };

const slotBefore = { building: "emp_settlement_1", type: "secondary", template: "tpl_main" };
const talabecland = "emp_talabecland";
const diplomacy = (after: string[], before: string[] = [], extra: Record<string, unknown> = {}) => ({
  ...extra,
  actions: [{ type: "set_diplomacy", faction: "emp_empire", targetFaction: talabecland, before, after }],
});

/** Every edit kind of `CampaignEdits`, alone, plus the combined set; names double as fixture labels. */
export const MINI_CAMPAIGN_SCENARIOS: { name: string; edits: unknown }[] = [
  { name: "noop", edits: { actions: [] } },
  {
    name: "move",
    edits: {
      actions: [
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { x: { before: 100, after: 140 }, y: { before: 200, after: 120 } },
        },
      ],
    },
  },
  {
    name: "move_one_axis_twice",
    edits: {
      actions: [
        {
          type: "update_character",
          faction: "EMP_EMPIRE",
          characterId: 130,
          changes: { x: { before: 300, after: 310 } },
        },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 130,
          changes: { y: { before: 40, after: 55 } },
        },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 130,
          changes: { x: { before: 310, after: 77 } },
        },
      ],
    },
  },
  {
    name: "unit_health_xp",
    edits: {
      actions: [
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 567,
          changes: { health: { before: 100, after: 40 }, xp: { before: 1, after: 3 } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 569,
          changes: { health: { before: 100, after: 33.3 } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 568,
          changes: { xp: { before: 2, after: "4" } },
        },
      ],
    },
  },
  {
    name: "building",
    edits: {
      actions: [
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 0,
          before: slotBefore,
          after: { ...slotBefore, building: "emp_settlement_2" },
        },
      ],
    },
  },
  { name: "diplo_war", edits: diplomacy(["war"]) },
  { name: "diplo_treaties", edits: diplomacy(["trade", "non_aggression", "mil_access"]) },
  { name: "diplo_ally", edits: diplomacy(["mil_ally", "mil_access"]) },
  { name: "diplo_defensive", edits: diplomacy(["def_ally"]) },
  { name: "diplo_vassal_turn", edits: diplomacy(["vassals"], [], { turn: 106 }) },
  { name: "diplo_vassal_no_turn", edits: diplomacy(["vassals"]) },
  { name: "diplo_unchanged", edits: diplomacy([], []) },
  {
    name: "make_peace",
    edits: { actions: [{ type: "make_peace", faction: "emp_empire", targetFaction: talabecland }] },
  },
  {
    name: "transfer",
    edits: { ownership: { test_region_altdorf: talabecland }, actions: [] },
  },
  {
    name: "combined",
    edits: {
      ownership: { TEST_REGION_ALTDORF: talabecland },
      turn: 40,
      actions: [
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { x: { before: 100, after: 140 }, y: { before: 200, after: 120 } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 567,
          changes: { health: { before: 100, after: 40 }, xp: { before: 1, after: 3 } },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 0,
          before: slotBefore,
          after: { ...slotBefore, building: "emp_settlement_2" },
        },
        {
          type: "set_diplomacy",
          faction: "emp_empire",
          targetFaction: talabecland,
          before: [],
          after: ["vassals", "mil_access"],
        },
      ],
    },
  },
  // Edits the writer skips, each with its reason.
  {
    name: "skips",
    edits: {
      ownership: { test_region_altdorf: null, nowhere: "emp_empire", test_region_altdorf_2: "nobody" },
      actions: [
        { type: "set_diplomacy", faction: "emp_empire", targetFaction: "x" },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { rank: { before: 1, after: 5 }, subtype: { before: "a", after: "b" } },
        },
        { type: "update_character", faction: "emp_empire", characterId: 300, changes: { x: { before: 1, after: 2 } } },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { x: { before: 1, after: 70000 } },
        },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { x: { before: 1, after: 2.5 } },
        },
        { type: "update_character", faction: "nobody", characterId: 122, changes: { x: { before: 1, after: 2 } } },
        {
          type: "update_character",
          faction: "emp_empire",
          characterId: 122,
          changes: { x: { before: 1, after: "abc" } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 568,
          changes: { xp: { before: 2, after: 4 } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 567,
          changes: { xp: { before: 1, after: 12 }, unit_key: { before: "a", after: "b" } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 999,
          changes: { health: { before: 1, after: 2 } },
        },
        {
          type: "update_unit",
          faction: "emp_empire",
          characterId: 122,
          unitId: 567,
          changes: { health: { before: 1, after: "x" } },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 1,
          before: { building: "", type: "secondary", template: "tpl_sec" },
          after: { building: "x", type: "secondary", template: "tpl_sec" },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 0,
          before: { ...slotBefore, building: "emp_other_1" },
          after: { ...slotBefore, building: "emp_settlement_2" },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 0,
          before: slotBefore,
          after: { ...slotBefore, building: "emp_settlement_2", type: "primary" },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 2,
          before: { building: "emp_capital_1", type: "primary", template: "tpl_primary" },
          after: { building: "emp_capital_2", type: "primary", template: "tpl_primary" },
        },
        {
          type: "set_building",
          region: "test_region_altdorf",
          slotIndex: 0,
          before: slotBefore,
          after: { ...slotBefore, building: "emp_unknown_chain_3" },
        },
        { type: "set_building", region: "nowhere", slotIndex: 0, before: slotBefore, after: slotBefore },
        { type: "set_building", region: "test_region_altdorf", slotIndex: 9, before: slotBefore, after: slotBefore },
        {
          type: "set_diplomacy",
          faction: "emp_empire",
          targetFaction: talabecland,
          before: [],
          after: ["war", "mil_ally"],
        },
        { type: "set_diplomacy", faction: "emp_empire", targetFaction: talabecland, before: "war", after: [] },
        { type: "set_diplomacy", faction: "emp_empire", targetFaction: talabecland, before: ["bogus"], after: [] },
        { type: "set_diplomacy", faction: "emp_empire", targetFaction: "emp_empire", before: [], after: ["war"] },
        { type: "make_peace", faction: "emp_empire" },
        { type: "add_character", faction: "emp_empire" },
        { type: "remove_unit", faction: "emp_empire", targetFaction: "x" },
        { type: "confederate" },
        { type: "something_else" },
        { type: 5 },
        {},
      ],
    },
  },
  { name: "ownership_already_owned", edits: { ownership: { test_region_altdorf: "emp_empire" }, actions: [] } },
];

/** Invalid edits and the text TypeScript throws for them. */
export const MINI_CAMPAIGN_INVALID_EDITS: { name: string; edits: unknown }[] = [
  { name: "no actions", edits: {} },
  { name: "null actions", edits: { actions: null } },
  { name: "null action", edits: { actions: [null] } },
  { name: "numeric faction", edits: { actions: [{ type: "update_character", faction: 5, characterId: 122 }] } },
  { name: "numeric target", edits: { ownership: { test_region_altdorf: 7 }, actions: [] } },
  { name: "numeric region", edits: { actions: [{ type: "set_building", region: 3, slotIndex: 0 }] } },
  {
    name: "numeric diplomacy faction",
    edits: { actions: [{ type: "set_diplomacy", faction: 3, targetFaction: "a" }] },
  },
];
