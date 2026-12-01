import { describe, expect, it } from "vitest";

import { parseTypeBufferExact, serializeSchemaFieldToBuffer } from "../src/packCore/dbCodec";
import { typeToBuffer } from "../src/packFileSerializer";
import type { Field, SCHEMA_FIELD_TYPE } from "../src/packFileTypes";
import { parseEditedCellValue } from "../src/utility/dbRowCells";

const u8 = (bytes: Buffer): Buffer => Buffer.concat([Buffer.from([bytes.length & 0xff, bytes.length >> 8]), bytes]);
const optU8 = (bytes: Buffer): Buffer => Buffer.concat([Buffer.from([1]), u8(bytes)]);
const I32_TAIL = Buffer.from([0x78, 0x56, 0x34, 0x12]);

/** Parses a StringU8/OptionalStringU8 cell then an I32 sentinel the way the GUI does. */
const parseGui = (buffer: Buffer, type: SCHEMA_FIELD_TYPE) => {
  const first = parseTypeBufferExact(buffer, 0, type, [], { strict: false, legacyGuiEncoding: true });
  const second = parseTypeBufferExact(buffer, first.nextPosition, "I32", [], {
    strict: false,
    legacyGuiEncoding: true,
  });
  expect(second.fields[0].val).toBe(0x12345678);
  expect(second.nextPosition).toBe(buffer.length);
  return first.fields;
};

const roundTrip = (buffer: Buffer, type: SCHEMA_FIELD_TYPE) =>
  serializeSchemaFieldToBuffer({ type, fields: parseGui(buffer, type) });

const stringOf = (fields: Field[]) => fields.find((field) => field.type === "String")?.val;

describe("StringU8 UTF-8 encoding", () => {
  it("round-trips valid UTF-8 non-ASCII cells byte-identically", () => {
    const bytes = Buffer.from("café ünï 日本", "utf8");
    for (const [type, cell] of [
      ["StringU8", u8(bytes)],
      ["OptionalStringU8", optU8(bytes)],
    ] as const) {
      const buffer = Buffer.concat([cell, I32_TAIL]);
      expect(stringOf(parseGui(buffer, type))).toBe("café ünï 日本");
      expect(Buffer.concat([roundTrip(buffer, type), I32_TAIL]).equals(buffer)).toBe(true);
    }
  });

  it("round-trips ASCII cells byte-identically", () => {
    const buffer = Buffer.concat([u8(Buffer.from("plain_key")), I32_TAIL]);
    expect(Buffer.concat([roundTrip(buffer, "StringU8"), I32_TAIL]).equals(buffer)).toBe(true);
    const optional = Buffer.concat([Buffer.from([0]), I32_TAIL]);
    expect(Buffer.concat([roundTrip(optional, "OptionalStringU8"), I32_TAIL]).equals(optional)).toBe(true);
  });

  it("decodes Latin-1 bytes and re-encodes them as UTF-8", () => {
    const buffer = Buffer.concat([u8(Buffer.from([0xe9])), I32_TAIL]);
    const fields = parseGui(buffer, "StringU8");
    expect(stringOf(fields)).toBe("é");
    const out = serializeSchemaFieldToBuffer({ type: "StringU8", fields });
    expect([...out]).toEqual([2, 0, 0xc3, 0xa9]);
  });

  it("builds aligned cells via dbRowCells and encoder A", () => {
    for (const type of ["StringU8", "OptionalStringU8"] as const) {
      const parsed = parseEditedCellValue(type, "Éé日");
      const cell = Buffer.concat([serializeSchemaFieldToBuffer({ type, fields: parsed!.fields }), I32_TAIL]);
      expect(stringOf(parseGui(cell, type))).toBe("Éé日");
    }
  });

  it("encoder A ignores a stale stored length", () => {
    const out = serializeSchemaFieldToBuffer({
      type: "StringU8",
      fields: [
        { type: "Int16", val: 1 },
        { type: "String", val: "é" },
      ],
    });
    expect([...out]).toEqual([2, 0, 0xc3, 0xa9]);
  });

  it("typeToBuffer writes UTF-8 byte lengths and stays aligned", async () => {
    for (const type of ["StringU8", "OptionalStringU8"] as const) {
      const cell = Buffer.concat([await typeToBuffer(type, "Éé日"), I32_TAIL]);
      expect(stringOf(parseGui(cell, type))).toBe("Éé日");
    }
    expect([...(await typeToBuffer("StringU8", "é"))]).toEqual([2, 0, 0xc3, 0xa9]);
  });

  it("throws for values over 0xffff bytes", async () => {
    const tooLong = "é".repeat(0x8000);
    expect(() =>
      serializeSchemaFieldToBuffer({
        type: "StringU8",
        fields: [
          { type: "Int16", val: 0 },
          { type: "String", val: tooLong },
        ],
      }),
    ).toThrow(/too long/);
    await expect(typeToBuffer("StringU8", tooLong)).rejects.toThrow(/too long/);
    await expect(typeToBuffer("OptionalStringU8", tooLong)).rejects.toThrow(/too long/);
  });
});
