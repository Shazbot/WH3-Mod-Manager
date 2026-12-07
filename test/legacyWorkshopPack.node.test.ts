import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import {
  ensureLegacyWorkshopPack,
  isLegacyWorkshopBin,
  legacyWorkshopNative,
  resolveLegacyPackName,
} from "../src/utility/legacyWorkshopPack";

const respond =
  (filename: unknown): typeof fetch =>
  async () =>
    new Response(JSON.stringify({ response: { publishedfiledetails: [{ filename }] } }), { status: 200 });

describe("resolveLegacyPackName", () => {
  it("parses the pack name", async () => {
    expect(await resolveLegacyPackName("100460420", respond("mods/darthmod_shogun_sw.pack"))).toBe(
      "darthmod_shogun_sw.pack",
    );
    expect(await resolveLegacyPackName("1", respond("mods\\a.pack"))).toBe("a.pack");
  });
  it("falls back on bad names and errors", async () => {
    expect(await resolveLegacyPackName("100460420", respond("mods/readme.txt"))).toBe("100460420.pack");
    expect(await resolveLegacyPackName("100460420", respond(""))).toBe("100460420.pack");
    expect(await resolveLegacyPackName("100460420", respond(undefined))).toBe("100460420.pack");
    expect(
      await resolveLegacyPackName("100460420", async () => {
        throw new Error("offline");
      }),
    ).toBe("100460420.pack");
  });
  it("detects legacy bins", () => {
    expect(isLegacyWorkshopBin("123_legacy.bin")).toBe(true);
    expect(isLegacyWorkshopBin("a.pack")).toBe(false);
  });
});

describe("ensureLegacyWorkshopPack", () => {
  let dir: string;
  beforeEach(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), "legacy-"));
  });
  afterEach(() => fs.rmSync(dir, { recursive: true, force: true }));

  afterEach(() => vi.restoreAllMocks());

  it("creates a pack with the same bytes, once for concurrent calls", async () => {
    fs.writeFileSync(path.join(dir, "99_legacy.bin"), "PFH2data");
    const logs: string[] = [];
    const f = respond("mods/x.pack");
    const results = await Promise.all([
      ensureLegacyWorkshopPack(dir, "100", (m) => logs.push(m), f),
      ensureLegacyWorkshopPack(dir, "100", (m) => logs.push(m), f),
    ]);
    expect(results).toEqual(["x.pack", "x.pack"]);
    expect(fs.readFileSync(path.join(dir, "x.pack"), "utf8")).toBe("PFH2data");
    expect(logs).toHaveLength(1);
  });
  it("does nothing when a pack exists or no bin exists", async () => {
    fs.writeFileSync(path.join(dir, "99_legacy.bin"), "a");
    fs.writeFileSync(path.join(dir, "real.pack"), "b");
    expect(await ensureLegacyWorkshopPack(dir, "100", () => {}, respond("mods/x.pack"))).toBeUndefined();
    expect(fs.existsSync(path.join(dir, "x.pack"))).toBe(false);
    const empty = fs.mkdtempSync(path.join(os.tmpdir(), "legacy-"));
    expect(await ensureLegacyWorkshopPack(empty, "100", () => {})).toBeUndefined();
    fs.rmSync(empty, { recursive: true, force: true });
  });

  it("keeps a regular pack that appears after the folder scan", async () => {
    fs.writeFileSync(path.join(dir, "99_legacy.bin"), "source");
    const destination = path.join(dir, "x.pack");
    const materialize = vi.fn(async () => {
      const stat = fs.lstatSync(destination);
      return {
        outcome: stat.isFile() ? "already_exists" : "error",
        errorCode: null,
        errorMessage: null,
      } as const;
    });
    vi.spyOn(legacyWorkshopNative, "commands").mockReturnValue({ legacyWorkshopMaterialize: materialize });
    const result = await ensureLegacyWorkshopPack(
      dir,
      "100",
      () => {},
      async () => {
        fs.writeFileSync(destination, "created concurrently");
        return new Response(JSON.stringify({ response: { publishedfiledetails: [{ filename: "x.pack" }] } }), {
          status: 200,
        });
      },
    );
    expect(result).toBe("x.pack");
    expect(fs.readFileSync(destination, "utf8")).toBe("created concurrently");
  });

  it.skipIf(process.platform === "win32")(
    "does not report success for a destination link created after the folder scan",
    async () => {
      fs.writeFileSync(path.join(dir, "99_legacy.bin"), "source");
      const destination = path.join(dir, "x.pack");
      const target = path.join(dir, "target.pack");
      fs.writeFileSync(target, "preserve me");
      const materialize = vi.fn(async () => ({
        outcome: "error",
        errorCode: "ELOOP",
        errorMessage: "destination is a symbolic link or reparse point",
      }));
      vi.spyOn(legacyWorkshopNative, "commands").mockReturnValue({ legacyWorkshopMaterialize: materialize });
      const logs: string[] = [];
      const result = await ensureLegacyWorkshopPack(
        dir,
        "100",
        (message) => logs.push(message),
        async () => {
          fs.symlinkSync(target, destination);
          return new Response(JSON.stringify({ response: { publishedfiledetails: [{ filename: "x.pack" }] } }), {
            status: 200,
          });
        },
      );
      expect(result).toBeUndefined();
      expect(fs.readFileSync(target, "utf8")).toBe("preserve me");
      expect(logs.join("\n")).toContain("could not create x.pack from 99_legacy.bin");
    },
  );
});
