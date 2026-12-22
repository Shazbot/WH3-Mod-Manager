// Reads a pack a save wrote back into something a golden can hold: every packed file in pack order with the hash of its
// bytes and its decoded rows (so a failure is readable), and the hash of the whole pack without its timestamp.
import { createHash } from "node:crypto";
import * as fs from "node:fs";

import { DBNameToDBVersions } from "../../src/schema";

const sha = (buffer: Buffer) => createHash("sha256").update(buffer).digest("hex").slice(0, 32);

const decodeRows = (name: string, buffer: Buffer) => {
  let offset = 0;
  const text = (encoding: "utf8" | "utf16le") => {
    const length = buffer.readUInt16LE(offset);
    const bytes = encoding === "utf16le" ? length * 2 : length;
    const value = buffer.toString(encoding, offset + 2, offset + 2 + bytes);
    offset += 2 + bytes;
    return value;
  };
  const byte = () => buffer.readUInt8(offset++);
  const number = (size: number, read: (at: number) => number | bigint) => {
    const value = read(offset);
    offset += size;
    return value;
  };
  const cell = (type: string): string => {
    switch (type) {
      case "Boolean":
        return `${byte()}`;
      case "StringU8":
        return text("utf8");
      case "OptionalStringU8":
        return byte() ? text("utf8") : "~";
      case "StringU16":
        return text("utf16le");
      case "I16":
        return `${number(2, (at) => buffer.readInt16LE(at))}`;
      case "I32":
        return `${number(4, (at) => buffer.readInt32LE(at))}`;
      case "ColourRGB":
        return `${number(4, (at) => buffer.readInt32BE(at))}`;
      case "F32":
        return `${number(4, (at) => buffer.readFloatLE(at))}`;
      case "F64":
        return `${number(8, (at) => buffer.readDoubleLE(at))}`;
      case "I64":
        return `${number(8, (at) => buffer.readBigInt64LE(at))}`;
      default:
        throw new Error(`cannot decode ${type}`);
    }
  };
  let version: number | undefined;
  let fields: string[];
  let types: string[];
  if (name.endsWith(".loc")) {
    version = buffer.readInt32LE(6);
    offset = 10;
    fields = ["key", "text", "tooltip"];
    types = ["StringU16", "StringU16", "Boolean"];
  } else {
    if (buffer.readUInt32LE(0) === 0xfffefdfc) {
      version = buffer.readInt32LE(4);
      offset = 8;
    }
    offset += 1;
    const table = name.split("\\")[1];
    const schema = DBNameToDBVersions.wh3[table].find((candidate) => candidate.version === (version ?? 0));
    if (!schema) throw new Error(`no schema ${version} for ${table}`);
    fields = schema.fields.map((field) => field.name);
    types = schema.fields.map((field) => field.field_type);
  }
  const count = buffer.readInt32LE(offset);
  offset += 4;
  const rows: string[] = [];
  for (let row = 0; row < count; row++) {
    rows.push(types.map((type, index) => `${fields[index]}=${cell(type)}`).join("|"));
  }
  if (offset !== buffer.length) throw new Error(`${name}: ${buffer.length - offset} bytes left`);
  return { version, rows };
};

/** The header fields and packed files of a written pack, in pack order. */
export const readPackFiles = (packPath: string) => {
  const pack = fs.readFileSync(packPath);
  const flags = pack.readInt32LE(4);
  const packIndexSize = pack.readInt32LE(12);
  const fileCount = pack.readInt32LE(16);
  const fileIndexSize = pack.readInt32LE(20);
  const headerSize = 28;
  const withTimestamps = (flags & 0x40) !== 0;
  let index = headerSize + packIndexSize;
  let data = headerSize + packIndexSize + fileIndexSize;
  const files = [];
  for (let i = 0; i < fileCount; i++) {
    const size = pack.readInt32LE(index);
    index += 4 + (withTimestamps ? 4 : 0);
    const compressed = pack.readUInt8(index++);
    if (compressed) throw new Error("compressed entry");
    const end = pack.indexOf(0, index);
    const name = pack.toString("utf8", index, end);
    index = end + 1;
    const buffer = pack.subarray(data, data + size);
    data += size;
    files.push({ name, buffer });
  }
  if (data !== pack.length) throw new Error("pack has trailing bytes");
  return { pack, flags, files };
};

export const readSavedPack = (packPath: string) => {
  const { pack, flags, files } = readPackFiles(packPath);
  const stamped = Buffer.from(pack);
  stamped.writeUInt32LE(0, 24);
  return {
    magic: pack.toString("latin1", 0, 4),
    flags,
    packSha: sha(stamped),
    files: files.map(({ name, buffer }) => ({ name, sha: sha(buffer), ...decodeRows(name, buffer) })),
  };
};
