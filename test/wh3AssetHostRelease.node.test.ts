import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { describeBuild, fetchHost, localState, updateNotices } = createRequire(import.meta.url)(
  "../scripts/wh3-asset-host-release.cjs",
) as {
  describeBuild: (text: string) => { tag: string; asset: string; url: string };
  localState: (folder: string) => string;
  fetchHost: (options: { folder: string; force?: boolean; download: typeof fetch }) => Promise<string>;
  updateNotices: (options: { folder: string; checkout: string }) => void;
};

const published = "published build";
const hash = createHash("sha256").update(published).digest("hex");
const commit = "0123456789abcdef0123456789abcdef01234567";
const record = `\uFEFFcommit: ${commit}\r\nversion: 1.0.0+0123456789ab output=1\r\nsize: 15\r\nsha256: ${hash}\r\n`;

describe("WH3AssetHost release download", () => {
  let folder: string;
  const exe = () => path.join(folder, "WH3AssetHost.exe");
  const serve = (body: string, status = 200) => vi.fn<typeof fetch>(async () => new Response(body, { status }));

  beforeEach(async () => {
    folder = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-asset-host-test-"));
    await fs.writeFile(path.join(folder, "host-build.txt"), record);
  });
  afterEach(() => fs.rm(folder, { recursive: true, force: true }));

  it("reads the tracked record", async () => {
    const text = await fs.readFile(path.resolve("tools/WH3AssetHost/host-build.txt"), "utf8");
    expect(describeBuild(text).url).toMatch(
      /^https:\/\/github\.com\/Shazbot\/TheAssetEditor\/releases\/download\/wh3-asset-host-\w{12}\/WH3AssetHost-\w{12}\.exe$/,
    );
    expect(() => describeBuild("commit: abc")).toThrow("commit");
  });

  it("downloads a missing exe once", async () => {
    const download = serve(published);
    expect(await fetchHost({ folder, download })).toBe("downloaded");
    expect(await fs.readFile(exe(), "utf8")).toBe(published);
    expect(await fetchHost({ folder, download })).toBe("present");
    expect(download).toHaveBeenCalledTimes(1);
  });

  it("keeps a different local exe unless forced", async () => {
    await fs.writeFile(exe(), "local build");
    const download = serve(published);
    await expect(fetchHost({ folder, download })).rejects.toThrow("--force");
    expect(await fs.readFile(exe(), "utf8")).toBe("local build");
    expect(download).not.toHaveBeenCalled();
    expect(await fetchHost({ folder, force: true, download })).toBe("downloaded");
    expect(localState(folder)).toBe("match");
  });

  it("writes nothing for a wrong hash or a failed request", async () => {
    await expect(fetchHost({ folder, download: serve("tampered") })).rejects.toThrow("SHA-256");
    await expect(fetchHost({ folder, download: serve("", 404) })).rejects.toThrow("HTTP 404");
    expect(await fs.readdir(folder)).toEqual(["host-build.txt"]);
  });

  describe("notices", () => {
    const notices = [
      "Checked for host version: old",
      "Checked for host sha256: old",
      "",
      "Ported Code",
      "  licence: MIT",
      "",
      ".NET Runtime 10.0.1",
      "  licence: MIT",
      "  note: Includes the package Some.Events 10.0.2. More text.",
      "",
      "DirectXTex mar2024",
      "  licence: MIT",
      "",
      "meshoptimizer 1.3",
      "  licence: MIT",
      "",
      "One, One.Core 2.0.0",
      "  licence: MIT",
      "",
      "==================== [1] ====================",
      "",
    ].join("\n");
    const file = () => path.join(folder, "THIRD-PARTY-NOTICES.txt");

    const build = async (packages: string[]) => {
      const write = async (name: string, text: string) => {
        await fs.mkdir(path.dirname(path.join(folder, name)), { recursive: true });
        await fs.writeFile(path.join(folder, name), text);
      };
      const libraries = Object.fromEntries([
        ["WH3AssetHost/1.0.0", { type: "project" }],
        ["runtimepack.Microsoft.NETCore.App.Runtime.win-x64/10.0.1", { type: "runtimepack" }],
        ...packages.map((name) => [name, { type: "package" }]),
      ]);
      await write(
        "Tools/WH3AssetHost/bin/Release/net10.0-windows/win-x64/WH3AssetHost.deps.json",
        JSON.stringify({ libraries }),
      );
      await write("Native/DirectXTexShim/directxtex.pin", "# comment\ntag=mar2024\n");
      await write("GameWorld/MeshOptimizer/Native/x64/meshoptimizer.h", "/**\n * meshoptimizer - version 1.3\n */");
      await fs.writeFile(file(), notices);
    };

    it("records the build when the components match", async () => {
      await build(["Some.Events/10.0.2", "One/2.0.0", "One.Core/2.0.0"]);
      updateNotices({ folder, checkout: folder });
      expect(await fs.readFile(file(), "utf8")).toBe(
        notices
          .replace("version: old", "version: 1.0.0+0123456789ab output=1")
          .replace("sha256: old", `sha256: ${hash}`),
      );
    });

    it("changes nothing when a component differs", async () => {
      await build(["Some.Events/10.0.2", "One/2.0.0", "One.Core/2.1.0"]);
      expect(() => updateNotices({ folder, checkout: folder })).toThrow(
        /not listed: One\.Core 2\.1\.0\n.*not in the exe: One\.Core 2\.0\.0/,
      );
      expect(await fs.readFile(file(), "utf8")).toBe(notices);
    });
  });
});
