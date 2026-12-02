import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { createMainCommands } from "../../src/backend/main";
import { getNativeBinding } from "../../src/native/loader";

vi.mock("electron", () => ({
  app: {},
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: { handle: () => undefined },
}));

const bytes = (...values: number[]) => Buffer.from(values);
const samples: [string, Buffer][] = [
  ["empty", Buffer.alloc(0)],
  ["ascii json", Buffer.from('{"a":1}')],
  ["valid multibyte", Buffer.from('{"name":"Ünïcödé ✓ 😀"}')],
  ["bom", Buffer.concat([bytes(0xef, 0xbb, 0xbf), Buffer.from("{}")])],
  ["bom only", bytes(0xef, 0xbb, 0xbf)],
  ["truncated 2-byte", bytes(0x41, 0xc3)],
  ["truncated 3-byte", bytes(0x41, 0xe2, 0x82)],
  ["truncated 4-byte", bytes(0x41, 0xf0, 0x9f, 0x98)],
  ["truncated then ascii", bytes(0xe2, 0x82, 0x41, 0xf0, 0x9f, 0x42)],
  ["lone continuation", bytes(0x41, 0x80, 0x42, 0xbf, 0x43)],
  ["many continuations", bytes(0x80, 0x80, 0x80, 0x80, 0x80)],
  ["overlong 2-byte", bytes(0xc0, 0x80, 0xc1, 0xbf)],
  ["overlong 3-byte", bytes(0xe0, 0x80, 0x80)],
  ["overlong 4-byte", bytes(0xf0, 0x80, 0x80, 0x80)],
  ["surrogate encoding low", bytes(0xed, 0xa0, 0x80)],
  ["surrogate encoding high", bytes(0xed, 0xbf, 0xbf)],
  ["surrogate pair as cesu", bytes(0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80)],
  ["above U+10FFFF", bytes(0xf4, 0x90, 0x80, 0x80)],
  ["f5 lead", bytes(0xf5, 0x80, 0x80, 0x80)],
  ["0xff 0xfe", bytes(0x7b, 0xff, 0xfe, 0x00, 0x22)],
  ["all invalid leads", bytes(0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff)],
  ["utf16 bom", bytes(0xff, 0xfe, 0x7b, 0x00, 0x7d, 0x00)],
  ["nul bytes", bytes(0x7b, 0x00, 0x7d)],
  ["valid after invalid", Buffer.concat([bytes(0xff), Buffer.from("é"), bytes(0xc3), Buffer.from("x")])],
];
// every single byte, alone and between two valid characters
for (let value = 0x80; value <= 0xff; value++) samples.push([`byte 0x${value.toString(16)}`, bytes(0x61, value, 0x62)]);

const toUnits = (value: string) => Array.from({ length: value.length }, (_, i) => value.charCodeAt(i));

describe.skipIf(!getNativeBinding())("native config read decoding equals Node's utf8 readFile", () => {
  let dir = "";
  beforeAll(async () => {
    dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-config-decode-"));
    await fs.writeFile(path.join(dir, ".whmm-test-marker"), "");
  });
  afterAll(async () => {
    if (dir) await fs.rm(dir, { recursive: true, force: true });
  });

  it.each(samples)("%s", async (_name, sample) => {
    const file = path.join(dir, "sample.json");
    await fs.writeFile(file, sample);
    const result = await createMainCommands().configReadFile({ pathUnits: toUnits(file) });
    expect(result.status).toBe("ok");
    const text = result.status === "ok" ? result.text : "";
    expect(text).toBe(sample.toString("utf8"));
    expect(text).toBe(await fs.readFile(file, "utf8"));
  });

  it("matches Node on a deterministic pseudo-random byte soup", async () => {
    let seed = 12345;
    const next = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) >> 8;
    const file = path.join(dir, "soup.json");
    for (let round = 0; round < 60; round++) {
      const sample = Buffer.from(Array.from({ length: 1 + (next() % 200) }, () => next() & 0xff));
      await fs.writeFile(file, sample);
      const result = await createMainCommands().configReadFile({ pathUnits: toUnits(file) });
      expect(result).toEqual({ status: "ok", text: sample.toString("utf8") });
    }
  });

  it("reports a missing file and a directory the way the TS classification expects", async () => {
    const commands = createMainCommands();
    expect(await commands.configReadFile({ pathUnits: toUnits(path.join(dir, "nope.json")) })).toEqual({
      status: "missing",
    });
    await fs.mkdir(path.join(dir, "config.json"));
    const result = await commands.configReadFile({ pathUnits: toUnits(path.join(dir, "config.json")) });
    expect(result.status).toBe("unreadable");
    // a file used as a folder: Node says ENOTDIR (unix) or ENOENT (Windows), both missing
    await fs.writeFile(path.join(dir, "afile"), "x");
    const nodeSays = await fs.readFile(path.join(dir, "afile", "config.json"), "utf8").catch((e) => e.code);
    const rustSays = await commands.configReadFile({ pathUnits: toUnits(path.join(dir, "afile", "config.json")) });
    expect(["ENOENT", "ENOTDIR"]).toContain(nodeSays);
    expect(rustSays).toEqual({ status: "missing" });
  });
});
