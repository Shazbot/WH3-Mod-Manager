// Builds small synthetic CBAB startpos files that satisfy the removal and its verify pass.
import { encodeAscii, encodeU32 } from "../../tools/esf/src/edit/addFaction";
import { compressEsfBlock } from "../../tools/esf/src/esf/recompress";

const cauleb = (value: number): Buffer => {
  const digits = [value % 128];
  let rest = Math.floor(value / 128);
  while (rest > 0) {
    digits.unshift((rest % 128) | 0x80);
    rest = Math.floor(rest / 128);
  }
  return Buffer.from(digits);
};

export const u32 = (value: number): Buffer => encodeU32(value);
export const u32s = (...values: number[]): Buffer => Buffer.concat(values.map(encodeU32));

export class EsfBuilder {
  readonly names: string[] = [];
  readonly strings: { id: number; text: string }[] = [];
  private nextStringId = 1;

  nameIndex(name: string): number {
    let index = this.names.indexOf(name);
    if (index < 0) {
      index = this.names.length;
      this.names.push(name);
    }
    return index;
  }

  /** An ascii value (marker 0x0f + string id) for `text`; the same text always reuses its id. */
  ascii(text: string): Buffer {
    let entry = this.strings.find((s) => s.text === text);
    if (!entry) {
      entry = { id: this.nextStringId++, text };
      this.strings.push(entry);
    }
    return encodeAscii(entry.id);
  }

  /** A record with the full (non-optimized) header. `groups` is one buffer per group; a non-nested record has one. */
  record(name: string, groups: Buffer[], options: { nested?: boolean; version?: number } = {}): Buffer {
    const nested = options.nested ?? groups.length !== 1;
    const marker = 0x80 | 0x20 | (nested ? 0x40 : 0);
    const nameBytes = Buffer.alloc(3);
    nameBytes.writeUInt16LE(this.nameIndex(name), 0);
    nameBytes[2] = options.version ?? 0;
    const body = nested
      ? Buffer.concat(groups.map((group) => Buffer.concat([cauleb(group.length), group])))
      : (groups[0] ?? Buffer.alloc(0));
    const parts = [Buffer.from([marker]), nameBytes, cauleb(body.length)];
    if (nested) parts.push(cauleb(groups.length));
    parts.push(body);
    return Buffer.concat(parts);
  }

  /** Header + node section + CBAB string tables. */
  file(root: Buffer): Buffer {
    const names = Buffer.concat(
      this.names.map((name) => {
        const bytes = Buffer.from(name, "utf8");
        const prefix = Buffer.alloc(2);
        prefix.writeUInt16LE(bytes.length);
        return Buffer.concat([prefix, bytes]);
      }),
    );
    const count16 = Buffer.alloc(2);
    count16.writeUInt16LE(this.names.length);
    const zero32 = Buffer.alloc(4);
    const utf8Count = Buffer.alloc(4);
    utf8Count.writeUInt32LE(this.strings.length);
    const utf8 = Buffer.concat(
      this.strings.map((entry) => {
        const bytes = Buffer.from(entry.text, "utf8");
        const prefix = Buffer.alloc(4);
        prefix.writeUInt32LE(bytes.length);
        const id = Buffer.alloc(4);
        id.writeUInt32LE(entry.id);
        return Buffer.concat([prefix, bytes, id]);
      }),
    );
    const header = Buffer.alloc(16);
    header.writeUInt32LE(0xabcb, 0);
    header.writeUInt32LE(7, 4);
    header.writeUInt32LE(1234, 8);
    header.writeUInt32LE(16 + root.length, 12);
    return Buffer.concat([header, root, count16, names, zero32, utf8Count, utf8]);
  }
}

export interface MiniStartpos {
  inner: Buffer;
  keys: string[];
  /** Keys that own regions (removal needs `keepRegionOwners` or a transfer). */
  regionOwners: string[];
  /** Keys nothing but their own rows reference. */
  freeKeys: string[];
}

export interface MiniStartposOptions {
  factions?: number;
  /** Add an ascii reference to this faction key inside the first faction's record (verify rejects it once removed). */
  danglingReference?: string;
  omit?: string[];
}

const key = (i: number) => `faction_${String(i).padStart(2, "0")}`;

/**
 * `factions` rows ids 2..N+1 (keep N <= 12: a byte value 0x0f in an id would look like an ascii marker to the
 * faction-key scan), AI owner keys 100+i, regions owned by the first four factions.
 */
export const buildMiniStartpos = (options: MiniStartposOptions = {}): MiniStartpos => {
  const n = options.factions ?? 12;
  const b = new EsfBuilder();
  const omit = new Set(options.omit ?? []);
  const rec = (name: string, groups: Buffer[], o?: { nested?: boolean; version?: number }) =>
    omit.has(name) ? Buffer.alloc(0) : b.record(name, groups, o);
  const ids = Array.from({ length: n }, (_, i) => i + 2);
  const owner = (i: number) => 100 + i;

  const factionRows = ids.map((id, i) => {
    const relationship = b.record(
      "OLD_DIPLOMACY_RELATIONSHIP",
      ids.filter((other) => other !== id).map((other) => u32s(other, 3)),
      { nested: true },
    );
    const extras: Buffer[] = [];
    if (i < 3) extras.push(b.record("CHARACTER", [u32s(1000 + i, 5)]));
    if (i < 3) extras.push(b.record("UNIT", [u32s(2000 + i, 5)]));
    if (i < 3) extras.push(b.record("MILITARY_FORCE", [u32s(3000 + i)]));
    const dangling = i === 5 && options.danglingReference ? b.ascii(options.danglingReference) : Buffer.alloc(0);
    return b.record(
      "FACTION",
      [Buffer.concat([u32s(id), b.ascii(key(i)), u32s(77), dangling, relationship, ...extras, u32s(9)])],
      { version: 2 },
    );
  });

  const indexed = (name: string, rows: number, leadingExtra = false) =>
    rec(
      name,
      Array.from({ length: rows }, (_, i) => {
        const id = leadingExtra ? (i === 0 ? 1 : i + 1) : i + 2;
        return u32s(id, 11);
      }),
      { nested: true },
    );

  const worldFactions = rec(
    "CAI_WORLD_FACTIONS",
    [...ids, 1].map((id, i) =>
      Buffer.concat([
        b.record("OWNED_DIRECT", [u32s(owner(i))]),
        b.record("CAI_FACTION", [u32s(4, id, 8, 0, 9, 0, 0)]),
      ]),
    ),
    { nested: true },
  );

  const pairs: Buffer[] = [];
  for (let a = 1; a <= n + 1; a++) for (let c = a + 1; c <= n + 1; c++) pairs.push(u32s(a, c, 6));
  const diplomacy = rec("DIPLOMACY_MANAGER", [rec("DIPLOMACY_RELATIONSHIP", pairs, { nested: true })]);

  const trade = rec(
    "INTERNATIONAL_TRADE_ROUTES",
    [...ids].reverse().map((id) => u32s(id, 1)),
    { nested: true },
  );

  const characters = rec(
    "CAI_WORLD_CHARACTERS",
    [0, 1, 2, 3].map((i) => b.record("CAI_CHARACTER", [u32s(1, 2, 3, 1000 + i)])),
    { nested: true },
  );
  const units = rec(
    "CAI_WORLD_UNITS",
    [0, 1, 2, 3].map((i) => b.record("CAI_UNIT", [u32s(5, 2000 + i)])),
    { nested: true },
  );
  const mobiles = rec("CAI_WORLD_RESOURCE_MOBILES", [Buffer.alloc(0)]);
  const posts = rec(
    "CAI_CHARACTER_POSTS",
    ids.map((_, i) => b.record("OWNED_DIRECT", [u32s(owner(i), 4)])),
    { nested: true },
  );
  const managers = rec(
    "CAI_INTERFACE_MANAGERS",
    ids.map((_, i) => b.record("CAI_FACTION_MANAGER", [u32s(owner(i), 12)])),
    { nested: true },
  );
  const historical = ids.map((_, i) =>
    Buffer.concat([
      i === 0 ? u32s(n, owner(0)) : u32s(owner(i)),
      b.record("CAI_HISTORICAL_INFLUENCE_MAP", [Buffer.alloc(0)]),
    ]),
  );
  const influence = rec("CAI_INFLUENCE_MAP_MANAGER", [Buffer.concat([u32s(1, 999), ...historical])], {
    nested: true,
  });
  const stance = rec(
    "CAI_FACTION_STRATEGIC_STANCE",
    ids.map((_, i) => u32s(owner(i), 2)),
    { nested: true },
  );
  const beliefs = rec(
    "CAI_BDI_POOL_BELIEFS",
    ids.slice(0, 5).map((_, i) => b.record("CAI_ATTITUDE_ANALYSIS", [u32s(owner(i), owner(i + 1), 4)])),
    { nested: true },
  );

  const regionOwners = [0, 1, 2, 3].map(key);
  const regions = rec("REGIONS_ARRAY", [
    Buffer.concat(
      [0, 1, 2, 3].map((i) =>
        b.record(
          "REGION",
          [
            Buffer.concat([
              u32s(500 + i),
              b.ascii(`region_${i}`),
              u32s(0, 0, i + 2),
              b.ascii(key(i)),
              b.record("BUILDING_BASE", [Buffer.concat([u32s(1), b.ascii(key(i))])]),
            ]),
          ],
          { version: 3 },
        ),
      ),
    ),
  ]);
  const family = rec("FAMILY_TREE", [
    Buffer.concat([
      u32s(3),
      ...[0, 6, 7].map((i) => b.record("FAMILY_MEMBER", [Buffer.concat([u32s(i), b.ascii(key(i))])])),
    ]),
  ]);
  const names = rec("CHARACTER_NAME_MANAGER", [
    rec(
      "FACTIONS",
      [0, 6, 7, 8].map((i) => Buffer.concat([u32s(i), b.ascii(key(i))])),
      { nested: true },
    ),
  ]);

  const root = b.record(
    "CAMPAIGN_STARTPOS",
    [
      Buffer.concat([
        u32s(1),
        rec("FACTION_ARRAY", factionRows, { nested: true }),
        indexed("FACTION_STRATEGIC_THREAT_DATA", n),
        indexed("FACTION_FAVOUR_POINTS", n),
        indexed("FACTION_TARGETS", n),
        indexed("FACTION_PLAGUES_DATA", n + 1, true),
        indexed("FACTION_INFOS", n),
        worldFactions,
        diplomacy,
        trade,
        characters,
        units,
        mobiles,
        posts,
        managers,
        influence,
        stance,
        beliefs,
        regions,
        family,
        names,
      ]),
    ],
    { version: 1 },
  );

  return {
    inner: b.file(root),
    keys: ids.map((_, i) => key(i)),
    regionOwners,
    freeKeys: ids.map((_, i) => key(i)).filter((k) => !regionOwners.includes(k)),
  };
};

/** Wraps `inner` as a `startpos.esf`-style file: COMPRESSED_DATA_INFO (size, props) and COMPRESSED_DATA (stream). */
export const wrapCompressed = async (
  inner: Buffer,
  overrides: { declaredSize?: number; props?: Buffer; stream?: Buffer } = {},
): Promise<Buffer> => {
  const pieces = await compressEsfBlock(inner);
  if (overrides.declaredSize !== undefined) pieces.uncompressedSize = overrides.declaredSize;
  if (overrides.props) pieces.props = overrides.props;
  if (overrides.stream) pieces.stream = overrides.stream;
  const b = new EsfBuilder();
  const array = (payload: Buffer) => Buffer.concat([Buffer.from([0x46]), cauleb(payload.length), payload]);
  const size = Buffer.alloc(5);
  size[0] = 0x08;
  size.writeUInt32LE(pieces.uncompressedSize, 1);
  const root = b.record("COMPRESSED_STARTPOS", [
    Buffer.concat([
      b.record("COMPRESSED_DATA_INFO", [Buffer.concat([size, array(pieces.props)])]),
      b.record("COMPRESSED_DATA", [array(pieces.stream)]),
    ]),
  ]);
  return b.file(root);
};
