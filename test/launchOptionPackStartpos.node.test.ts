// S22-0 goldens of the launch option pack (`!!!!out.pack`) with a Mixer startpos entry, an empty one and none, frozen
// when `writeStartGamePack` still handed the startpos over as base64. Since S22-2 it passes the cache file's path
// (`mixerStartposPath`); the bytes must stay identical, so the same goldens apply.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { getNativeBinding } from "../src/native/loader";
import { optionPackNative, writeStartGamePack } from "../src/packFileSerializer";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

const GOLDEN_PATH = path.join(__dirname, "fixtures", "s22LaunchOptionPackStartposGolden.json");
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

/** Deterministic synthetic startpos bytes (not a valid ESF: the option pack stores them verbatim). */
const startposBytes = (length: number) => Buffer.from(Array.from({ length }, (_, i) => (i * 31 + 7) & 255));

type StartposSpec = { kind: "none" } | { kind: "bytes"; length: number };
interface CaseInput {
  id: string;
  options: Record<string, boolean>;
  startpos: StartposSpec;
}
const MIXER = { isRemoveUnusedMixerFactionsEnabled: true };
export const CASES: CaseInput[] = [
  { id: "startpos-only", options: MIXER, startpos: { kind: "bytes", length: 4096 } },
  { id: "startpos-tiny", options: MIXER, startpos: { kind: "bytes", length: 1 } },
  { id: "startpos-large", options: MIXER, startpos: { kind: "bytes", length: 300_000 } },
  { id: "empty-startpos-only", options: MIXER, startpos: { kind: "bytes", length: 0 } },
  { id: "none-only", options: MIXER, startpos: { kind: "none" } },
  { id: "startpos-with-intro-and-logging", options: { ...MIXER, isSkipIntroMoviesEnabled: true, isScriptLoggingEnabled: true }, startpos: { kind: "bytes", length: 4096 } },
  { id: "empty-startpos-with-intro", options: { ...MIXER, isSkipIntroMoviesEnabled: true }, startpos: { kind: "bytes", length: 0 } },
  { id: "none-with-intro", options: { ...MIXER, isSkipIntroMoviesEnabled: true }, startpos: { kind: "none" } },
  { id: "startpos-with-auto-new-campaign", options: { ...MIXER, isAutoStartNewCampaignEnabled: true }, startpos: { kind: "bytes", length: 100 } },
];

interface Record_ {
  written: boolean;
  size: number | null;
  sha256: string | null;
}
type Golden = Record<string, Record_>;

const render = async (input: CaseInput): Promise<Record_> => {
  writableAppData().currentGame = "wh3";
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-s22-0-optionpack-"));
  try {
    const outPath = path.join(directory, "!!!!out.pack");
    let startposPath: string | undefined;
    if (input.startpos.kind === "bytes") {
      startposPath = path.join(directory, "startpos.esf");
      await writeFile(startposPath, startposBytes(input.startpos.length));
    }
    const written = await writeStartGamePack([], outPath, [], input.options as never, startposPath, undefined);
    if (!written) {
      expect(fs.existsSync(outPath)).toBe(false);
      return { written, size: null, sha256: null };
    }
    const bytes = await readFile(outPath);
    return { written, size: bytes.length, sha256: sha(bytes) };
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
};

const nativeExpected = () => process.env.WHMM_NATIVE?.trim().toLowerCase() !== "off";
const originalGame = appData.currentGame;
let nativeCalls = 0;
const realNativeCommands = optionPackNative.commands;
beforeEach(() => {
  optionPackNative.commands = () => {
    const commands = realNativeCommands();
    if (commands) nativeCalls += 1;
    return commands;
  };
});
afterEach(() => {
  optionPackNative.commands = realNativeCommands;
  writableAppData().currentGame = originalGame;
});

describe("launch option pack with a Mixer startpos entry", () => {
  const golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Golden;

  it("runs with the addon on or off as the environment says", () => {
    expect(getNativeBinding() !== undefined).toBe(nativeExpected());
  });

  it("lists every case", () => {
    expect(Object.keys(golden)).toEqual(CASES.map((c) => c.id));
  });

  it("only the startpos entry makes the pack for a lone Mixer option, and an empty buffer is a real entry", () => {
    expect(golden["none-only"].written).toBe(false);
    expect(golden["empty-startpos-only"].written).toBe(true);
    expect(golden["startpos-only"].size! - golden["startpos-tiny"].size!).toBe(4095);
    expect(golden["startpos-tiny"].size! - golden["empty-startpos-only"].size!).toBe(1);
    expect(golden["startpos-with-intro-and-logging"].sha256).not.toBe(golden["none-with-intro"].sha256);
  });

  for (const input of CASES) {
    it(`startpos file path: ${input.id} byte for byte`, async () => {
      const before = nativeCalls;
      const actual = await render(input);
      // The pack went through Rust (addon on) or the Node fallback (WHMM_NATIVE=off), never a silent mix.
      expect(nativeCalls - before).toBe(nativeExpected() ? 1 : 0);
      expect(actual).toEqual(golden[input.id]);
    });
  }

  // D-MISSING-STARTPOS-SKIP: a startpos file that is gone at write time is left out of the pack and reported.
  it.skipIf(!nativeExpected())("a missing startpos file is skipped with a notice, and the rest of the pack equals the pack without it", async () => {
    writableAppData().currentGame = "wh3";
    const directory = await mkdtemp(path.join(tmpdir(), "whmm-s22-1-optionpack-"));
    try {
      const notices: string[] = [];
      for (const [id, expectedBase] of [
        ["startpos-with-intro-and-logging", "none-with-intro"],
        ["none-only", "none-only"],
      ] as const) {
        const input = CASES.find((c) => c.id === id)!;
        const outPath = path.join(directory, `${id}.pack`);
        await writeStartGamePack([], outPath, [], input.options as never, path.join(directory, "gone.esf"), undefined, (message) =>
          notices.push(message),
        );
        if (expectedBase === "none-only") expect(fs.existsSync(outPath)).toBe(false);
        else if (id === "startpos-with-intro-and-logging") {
          // intro movies and script logging stay; the pack equals the one built without any startpos
          const withLogging = { ...input.options };
          const reference = path.join(directory, "reference.pack");
          await writeStartGamePack([], reference, [], withLogging as never, undefined, undefined);
          expect(sha(await readFile(outPath))).toBe(sha(await readFile(reference)));
        }
      }
      expect(notices).toEqual(Array(2).fill("Couldn't trim Mixer startpos; launching with Mixer's original"));
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
});
