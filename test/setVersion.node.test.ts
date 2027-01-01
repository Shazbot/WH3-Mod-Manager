import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

const require = createRequire(import.meta.url);
const { nextVersion, setVersion } = require("../scripts/set-version.cjs") as {
  nextVersion: (current: string, requested?: string) => string;
  setVersion: (requested: string, root?: string) => { version: string; changed: string[] };
};

const files = (version: string): Record<string, string> => ({
  "package.json": `{\n  "name": "wh3mm",\n  "version": "${version}",\n  "dependencies": { "object-hash": "^3.0.0" }\n}\n`,
  "native/Cargo.toml": `[workspace]\nresolver = "2"\n\n[workspace.package]\nversion = "${version}"\n\n[workspace.dependencies]\nfull_moon = { version = "=3.0.0" }\n`,
  "native/Cargo.lock": `version = 4\n\n[[package]]\nname = "full_moon"\nversion = "3.0.0"\nsource = "registry"\n\n[[package]]\nname = "whmm-cli"\nversion = "${version}"\ndependencies = [\n "whmm-core",\n]\n\n[[package]]\nname = "whmm-core"\nversion = "${version}"\n`,
  "test/fixtures/headlessParity/golden/mcp.json": `{"serverInfo":{"name":"wh3mm-pack-tools","version":"${version}"},"appVersion":"3.0.0"}\n`,
});

describe("set-version", () => {
  let root: string;
  const write = async (contents: Record<string, string>) => {
    for (const [file, text] of Object.entries(contents)) {
      await fs.mkdir(path.dirname(path.join(root, file)), { recursive: true });
      await fs.writeFile(path.join(root, file), text);
    }
  };
  const expectFiles = async (contents: Record<string, string>) => {
    for (const [file, text] of Object.entries(contents)) {
      expect(await fs.readFile(path.join(root, file), "utf8")).toBe(text);
    }
  };

  beforeEach(async () => {
    root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-set-version-"));
  });
  afterEach(() => fs.rm(root, { recursive: true, force: true }));

  it("changes only the app version", async () => {
    await write(files("3.0.0"));
    expect(setVersion("3.1.0", root)).toEqual({ version: "3.1.0", changed: Object.keys(files("3.0.0")) });
    await expectFiles(files("3.1.0"));
    expect(setVersion("3.1.0", root).changed).toEqual([]);
  });

  it("writes nothing when a file has no version to replace", async () => {
    const broken = { ...files("3.0.0"), "native/Cargo.lock": "version = 4\n" };
    await write(broken);
    expect(() => setVersion("minor", root)).toThrow("native/Cargo.lock");
    await expectFiles(broken);
  });

  it("raises a part of the version and refuses anything else", () => {
    expect(nextVersion("3.1.4", "patch")).toBe("3.1.5");
    expect(nextVersion("3.1.4", "minor")).toBe("3.2.0");
    expect(nextVersion("3.1.4", "major")).toBe("4.0.0");
    for (const bad of [undefined, "3.2", "v3.2.0", "3.2.0-beta", "03.2.0"]) {
      expect(() => nextVersion("3.1.4", bad)).toThrow("usage");
    }
  });
});
