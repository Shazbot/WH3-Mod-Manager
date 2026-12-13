// S22-0 goldens of the launch option pack (`!!!!out.pack`) with a Mixer startpos entry, an empty one and none, from the
// current `launch_write_option_pack` (via `writeStartGamePack`, which passes the startpos as base64). S22-1 adds the
// argument `mixerStartposPath`; the bytes must stay identical, so the `path` variant below reuses these goldens. Regenerate only on purpose: WHMM_WRITE_S22_GOLDENS=1.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { getNativeBinding } from "../src/native/loader";
import { optionPackNative, writeStartGamePack } from "../src/packFileSerializer";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

const GOLDEN_PATH = path.join(__dirname, "fixtures", "s22LaunchOptionPackStartposGolden.json");
const WRITE = process.env.WHMM_WRITE_S22_GOLDENS === "1";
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

/** One way of handing the startpos to the writer. `path` is the S22-1 seam (`mixerStartposPath`). */
interface Variant {
  name: string;
  run: (input: CaseInput, outPath: string, directory: string) => Promise<boolean>;
}
const render = async (variant: Variant, input: CaseInput): Promise<Record_> => {
  appData.currentGame = "wh3";
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-s22-0-optionpack-"));
  try {
    const outPath = path.join(directory, "!!!!out.pack");
    const written = await variant.run(input, outPath, directory);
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

const bufferVariant: Variant = {
  name: "base64 buffer (writeStartGamePack today)",
  run: (input, outPath) =>
    writeStartGamePack(
      [],
      outPath,
      [],
      input.options as never,
      input.startpos.kind === "bytes" ? startposBytes(input.startpos.length) : undefined,
      undefined,
    ),
};
// The same call with the startpos handed over as a file (`mixerStartposPath`): `writeStartGamePack` still builds every
// other argument, and the command wrapper swaps the base64 for a temp file holding the same bytes (S22-1; S22-2 makes
// `writeStartGamePack` pass the path itself).
const withStartposFile = async <T>(directory: string, missing: boolean, run: () => Promise<T>): Promise<T> => {
  const real = optionPackNative.commands;
  optionPackNative.commands = () => {
    const commands = real();
    if (!commands) return commands;
    return {
      ...commands,
      launchWriteOptionPack: async (args) => {
        if (args.mixerStartposBase64 == null) return commands.launchWriteOptionPack(args);
        const file = path.join(directory, missing ? "gone.esf" : "startpos.esf");
        if (!missing) await writeFile(file, Buffer.from(args.mixerStartposBase64, "base64"));
        return commands.launchWriteOptionPack({ ...args, mixerStartposBase64: null, mixerStartposPath: file });
      },
    };
  };
  try {
    return await run();
  } finally {
    optionPackNative.commands = real;
  }
};
const pathVariant: Variant = {
  name: "startpos file path (mixerStartposPath)",
  run: (input, outPath, directory) =>
    withStartposFile(directory, false, () => bufferVariant.run(input, outPath, directory)),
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
  appData.currentGame = originalGame;
});

describe("launch option pack with a Mixer startpos entry", () => {
  if (WRITE) {
    it("writes the goldens", async () => {
      const golden: Golden = {};
      for (const input of CASES) golden[input.id] = await render(bufferVariant, input);
      await writeFile(GOLDEN_PATH, JSON.stringify(golden, null, 2) + "\n");
    });
    return;
  }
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

  for (const variant of [bufferVariant, pathVariant]) {
    for (const input of CASES) {
      it(`${variant.name}: ${input.id} byte for byte`, async () => {
        const before = nativeCalls;
        const actual = await render(variant, input);
        // The pack went through Rust (addon on) or the Node fallback (WHMM_NATIVE=off), never a silent mix.
        expect(nativeCalls - before).toBe(nativeExpected() ? 1 : 0);
        expect(actual).toEqual(golden[input.id]);
      });
    }
  }

  // D-MISSING-STARTPOS-SKIP: a startpos file that is gone at write time is left out of the pack and reported.
  it.skipIf(!nativeExpected())("a missing startpos file is skipped with a notice, and the rest of the pack equals the pack without it", async () => {
    appData.currentGame = "wh3";
    const directory = await mkdtemp(path.join(tmpdir(), "whmm-s22-1-optionpack-"));
    try {
      const notices: Array<string | null | undefined> = [];
      const real = optionPackNative.commands;
      for (const [id, expectedBase] of [
        ["startpos-with-intro-and-logging", "none-with-intro"],
        ["none-only", "none-only"],
      ] as const) {
        const input = CASES.find((c) => c.id === id)!;
        const outPath = path.join(directory, `${id}.pack`);
        const wrapped = (commands: ReturnType<typeof real>) =>
          commands && {
            ...commands,
            launchWriteOptionPack: async (args: Parameters<typeof commands.launchWriteOptionPack>[0]) => {
              const result = await commands.launchWriteOptionPack({
                ...args,
                mixerStartposBase64: null,
                mixerStartposPath: path.join(directory, "gone.esf"),
              });
              notices.push(result.notice);
              return result;
            },
          };
        optionPackNative.commands = () => wrapped(real()) as never;
        try {
          await writeStartGamePack([], outPath, [], input.options as never, startposBytes(10), undefined);
        } finally {
          optionPackNative.commands = real;
        }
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
