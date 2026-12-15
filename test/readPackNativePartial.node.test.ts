import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { getNativeBinding } from "../src/native/loader";
import { writeRawPack } from "../src/packCore";
import { DBNameToDBVersions } from "../src/schema";
import { readFromExistingPack, readPack } from "../src/packFileSerializer";
import type { DBVersion } from "../src/packFileTypes";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: () => tmpdir(),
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
    ipcMain: stub(),
    BrowserWindow: stub(),
    dialog: stub(),
    shell: stub(),
    default: stub(),
  };
});

const binding = getNativeBinding();
const originalGame = appData.currentGame;
let dir: string | undefined;
afterEach(async () => {
  writableAppData().currentGame = originalGame;
  delete DBNameToDBVersions.wh3.probe_tables;
  vi.restoreAllMocks();
  if (dir) await rm(dir, { recursive: true, force: true });
  dir = undefined;
});

describe("readPack native GUI partial codecs", () => {
  it.skipIf(!binding)("dispatches through Rust and preserves raw JS cells and partial rows", async () => {
    writableAppData().currentGame = "wh3";
    const field = (name: string, field_type: DBVersion["fields"][number]["field_type"], is_key = false) => ({
      name,
      field_type,
      is_key,
      default_value: "",
      is_filename: false,
      is_reference: [],
      description: "",
      ca_order: 0,
      is_bitwise: 0,
      enum_values: {},
    });
    const schema: DBVersion = {
      version: 0,
      fields: [
        field("value", "I64", true),
        field("nan", "F64"),
        field("positive_infinity", "F64"),
        field("negative_infinity", "F64"),
        field("negative_zero", "F64"),
        field("surrogate", "StringU16"),
        field("tail", "I32"),
      ],
    };
    DBNameToDBVersions.wh3.probe_tables = [schema];
    dir = await mkdtemp(path.join(tmpdir(), "whmm-read-pack-native-partial-"));
    const payload = Buffer.alloc(4 + 4 + 1 + 4 + 52 + 11);
    Buffer.from([0xfc, 0xfd, 0xfe, 0xff]).copy(payload, 0);
    payload.writeInt32LE(0, 4);
    payload[8] = 1;
    payload.writeInt32LE(2, 9);
    payload.writeBigInt64LE(9007199254740993n, 13);
    payload.writeBigUInt64LE(0x7ff8000000000000n, 21);
    payload.writeDoubleLE(Number.POSITIVE_INFINITY, 29);
    payload.writeDoubleLE(Number.NEGATIVE_INFINITY, 37);
    payload.writeDoubleLE(-0, 45);
    payload.writeUInt16LE(1, 53);
    payload.writeUInt16LE(0xd800, 55);
    payload.writeInt32LE(7, 57);
    payload.writeBigInt64LE(9007199254740993n, 61);
    payload.writeUInt8(0xaa, 69);
    payload.writeUInt8(0xbb, 70);
    payload.writeUInt8(0xcc, 71); // truncated second-row F64
    const packPath = path.join(dir, "partial.pack");
    await writeRawPack(packPath, [{ name: "db\\probe_tables\\entry", buffer: payload }], {
      game: "wh3",
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    });
    const parser = vi.spyOn(binding!, "parseDbTableGuiPartialJson");

    const pack = await readPack(packPath, { game: "wh3", skipVanillaIndexCache: true });
    const table = pack.packedFiles.find((file) => file.name === "db\\probe_tables\\entry");

    expect(parser).toHaveBeenCalledOnce();
    expect(table).toMatchObject({ readOnly: true, version: 0 });
    expect(table?.parseError).toContain("Truncated F64");
    expect(table?.schemaFields).toHaveLength(8);
    expect(table?.schemaFields?.[0]?.fields[0]?.val).toBe("9007199254740993");
    expect(Number.isNaN(table?.schemaFields?.[1]?.fields[0]?.val)).toBe(true);
    expect(table?.schemaFields?.[2]?.fields[0]?.val).toBe(Number.POSITIVE_INFINITY);
    expect(table?.schemaFields?.[3]?.fields[0]?.val).toBe(Number.NEGATIVE_INFINITY);
    expect(Object.is(table?.schemaFields?.[4]?.fields[0]?.val, -0)).toBe(true);
    const surrogate = table?.schemaFields?.[5]?.fields[0]?.val;
    expect(typeof surrogate).toBe("string");
    expect((surrogate as string).length).toBe(1);
    expect((surrogate as string).charCodeAt(0)).toBe(0xd800);
    expect(table?.schemaFields?.[7]?.fields[0]?.val).toBe("9007199254740993");

    const indexedPack = await readPack(packPath, { game: "wh3", skipParsingTables: true, skipVanillaIndexCache: true });
    indexedPack.packedFiles[0]!.text = "preserve existing file text";
    const hydrated = await readFromExistingPack(indexedPack, { skipParsingTables: false });
    expect(parser).toHaveBeenCalledTimes(2);
    expect(hydrated.packedFiles[0]?.text).toBe("preserve existing file text");
    expect(hydrated.packedFiles[0]?.schemaFields?.[7]?.fields[0]?.val).toBe("9007199254740993");
  });
});
