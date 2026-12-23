import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { afterAll, describe, expect, it } from "vitest";

import { packagedAppExecutable } from "../src/automation/appControl";

const require = createRequire(import.meta.url);
const { manifest, checkManifest, appVersion, checkReleaseExe, checkSignature, preflight, verifyZip, WEBVIEW2 } =
  require("../scripts/package-tauri.cjs") as {
    manifest: () => string[];
    checkManifest: (expected: string[], entries: { name: string; size: number }[]) => string[];
    appVersion: (root?: string) => string;
    checkReleaseExe: (bytes: Buffer) => void;
    checkSignature: (file: string, publisher?: string) => string;
    preflight: () => void;
    verifyZip: (zip: string, stage: string, expected: string[]) => Promise<void>;
    WEBVIEW2: { file: string };
  };
const { launcherConfigureArguments } = require("../scripts/package-cli.cjs") as {
  launcherConfigureArguments: (options: object) => string[];
};
const { render, isAllowed, packageFolder, stylePackages } = require("../scripts/third-party-notices.cjs") as {
  render: (components: object[], reviewed: object) => string;
  isAllowed: (expression: string) => boolean;
  packageFolder: (file: string) => string | undefined;
  stylePackages: () => string[];
};
const { SCHEMA_FILES, runtimeFiles } = require("../scripts/tauri-runtime-files.cjs") as {
  SCHEMA_FILES: string[];
  runtimeFiles: (platform: string, arch: string) => { source: string; target: string }[];
};

const linux = require("../scripts/package-tauri-linux.cjs") as {
  fixedManifest: () => string[];
  writeZip: (target: string, stage: string, names: string[]) => void;
  checkModes: (zip: string, executables?: string[]) => Promise<void>;
  checkWindowsInputs: (root?: string) => void;
  relocateWebKit: (bytes: Buffer) => Buffer;
  neededGlibc: (bytes: Buffer) => [number, number];
  aboveFloor: (version: [number, number]) => boolean;
  HOST_LIBRARIES: string[];
  BUNDLED_LIBRARIES: string[];
  EXECUTABLES: string[];
  WEBKIT_FOLDER: string;
  WEBKIT_RELOCATED: string;
  CLI_SCRIPT: string;
};

const temporary: string[] = [];
const temporaryFolder = async () => {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-package-test-"));
  temporary.push(folder);
  return folder;
};
afterAll(async () => {
  for (const folder of temporary) await fs.rm(folder, { recursive: true, force: true });
});

describe("Tauri package manifest", () => {
  const expected = ["a.exe", "resources/sub/b.dll"];
  const good = [
    { name: "a.exe", size: 1 },
    { name: "resources/", size: 0 },
    { name: "resources/sub/b.dll", size: 2 },
  ];

  it("accepts the expected files and their folders", () => {
    expect(checkManifest(expected, good)).toEqual([]);
  });

  it("reports missing, extra, empty, duplicate and backslash entries", () => {
    expect(checkManifest(expected, [{ name: "a.exe", size: 0 }])).toEqual([
      "empty: a.exe",
      "missing: resources/sub/b.dll",
    ]);
    const problems = checkManifest(expected, [
      ...good,
      { name: "a.exe", size: 1 },
      { name: "other/", size: 0 },
      { name: "resources\\sub\\b.dll", size: 2 },
    ]);
    expect(problems).toContain("listed twice: a.exe");
    expect(problems).toContain("not expected: other/");
    expect(problems).toContain("backslash in entry name: resources\\sub\\b.dll");
  });

  it("names the programs, resources and licences", () => {
    for (const file of [
      "wh3mm.exe",
      "onnxruntime.dll",
      "whmm-cli.exe",
      "node.exe",
      "LICENSE",
      "licenses/Node.js-LICENSE.txt",
      "resources/whmm-steam.exe",
      "resources/steam_api64.dll",
      "resources/WH3AssetHost/WH3AssetHost.exe",
      "resources/luaSocket/LUA-LICENSE",
      "resources/WH3NativePatchHelper.exe",
      "resources/scripts/out/vanilla-pack-compression-by-extension.csv",
      "resources/headless/cli/main.js",
      "resources/headless/mcp/server.js",
      "schema/schema_wh3.json.zst",
    ]) {
      expect(manifest()).toContain(file);
    }
    // Every file the development staging copies is part of the release.
    for (const file of runtimeFiles("win32", "x64")) expect(manifest()).toContain(file.target);
  });

  it("ships the WebView2 bootstrapper where the app looks for it", async () => {
    const source = await fs.readFile("native/crates/whmm-tauri/src/webview2.rs", "utf8");
    expect(source).toContain(`pub const BOOTSTRAPPER: &str = "${WEBVIEW2.file}";`);
    expect(manifest()).toContain(WEBVIEW2.file);
  });

  it.runIf(process.platform === "win32")(
    "takes only files signed by the publisher",
    () => {
      const signed = path.join(process.env.SystemRoot ?? "C:\\Windows", "explorer.exe");
      expect(checkSignature(signed, "Microsoft Windows")).toMatch(/\d+\./);
      expect(() => checkSignature(signed)).toThrow("no valid signature of Microsoft Corporation");
      expect(() => checkSignature(path.resolve("package.json"))).toThrow("no valid signature");
    },
    30_000,
  );

  it("ships exactly the schema files the backend reads", async () => {
    const source = await fs.readFile("native/crates/whmm-backend/src/app/games.rs", "utf8");
    const read = [...source.matchAll(/"(schema_\w+\.json\.zst)"/g)].map((match) => match[1]);
    expect([...SCHEMA_FILES].sort()).toEqual([...new Set(read)].sort());
  });

  it("finds its repository inputs", () => {
    expect(() => preflight()).not.toThrow();
  });
});

describe("Electron leftovers list", () => {
  const folder = "native/crates/whmm-backend/src/app/leftovers";
  const paths = async () =>
    (await fs.readFile(`${folder}/electron_files.txt`, "utf8"))
      .split(/\r?\n/)
      .filter((line) => line && !line.startsWith("#"))
      .map((line) => {
        expect(line).toMatch(/^([0-9a-f]{8}\t\d+\t[^\t\\:]+[^/]|-\t-\t[^\t\\:]+\/)$/);
        return line.split("\t")[2];
      });

  // The app removes what is listed, so a file the package ships must never be in the list.
  it("names no file of the package", async () => {
    const shipped = new Set(manifest().map((name) => name.toLowerCase()));
    const listed = await paths();
    expect(listed.filter((name) => shipped.has(name.toLowerCase()))).toEqual([]);
  });

  it("names only files of the Electron app", async () => {
    const listed = await paths();
    expect(listed).toContain("resources/app/package.json");
    const elsewhere = listed.filter(
      // The other lines ending in "/" are empty folders, which only go while they are empty.
      (name) => name.includes("/") && !name.endsWith("/") && !/^(locales|resources\/(app|headless))\//.test(name),
    );
    expect(elsewhere).toEqual([]);
    expect(listed.filter((name) => /\.(pack|log|exe)$|config/i.test(name) && !name.includes("/"))).toEqual([]);
  });

  it("knows every program at the root of the package", async () => {
    const source = await fs.readFile(`${folder}/clean.rs`, "utf8");
    const known = /const SHIPPED_EXES: \[&str; \d+\] = \[([^\]]*)\]/.exec(source)?.[1].match(/[\w.-]+\.exe/g);
    const root = manifest().filter((name) => !name.includes("/") && name.endsWith(".exe"));
    expect(known?.sort()).toEqual(root.sort());
  });
});

describe("Tauri package guards", () => {
  const versions = async (root: string, app: string, addon: string, cargo: string) => {
    await fs.mkdir(path.join(root, "native", "whmm-node-pkg"), { recursive: true });
    await fs.mkdir(path.join(root, "src", "mcp"), { recursive: true });
    await fs.writeFile(path.join(root, "src", "mcp", "server.ts"), `{ name: "wh3mm-pack-tools", version: "${app}" }`);
    await fs.writeFile(path.join(root, "package.json"), JSON.stringify({ version: app }));
    await fs.writeFile(path.join(root, "native", "whmm-node-pkg", "package.json"), JSON.stringify({ version: addon }));
    await fs.writeFile(
      path.join(root, "native", "Cargo.toml"),
      `[workspace]\nmembers = ["a"]\n\n[workspace.package]\nedition = "2024"\nversion = "${cargo}"\n`,
    );
  };

  it("requires one version everywhere", async () => {
    const root = await temporaryFolder();
    await versions(root, "3.0.0", "3.0.0", "3.0.0");
    expect(appVersion(root)).toBe("3.0.0");
    await versions(root, "3.0.0", "3.0.0", "0.1.0");
    expect(() => appVersion(root)).toThrow("native/Cargo.toml=0.1.0");
    expect(() => appVersion()).not.toThrow();
  });

  it("refuses a test updater, debug or devUrl build", () => {
    expect(() => checkReleaseExe(Buffer.from("x whmm-build-kind=release y"))).not.toThrow();
    expect(() => checkReleaseExe(Buffer.from("whmm-build-kind=development"))).toThrow("not a release build");
    expect(() => checkReleaseExe(Buffer.from("no marker"))).toThrow("not a release build");
    expect(() => checkReleaseExe(Buffer.from("whmm-build-kind=release WHMM_UPDATE_TEST_RELEASE_URL"))).toThrow(
      "test updater build",
    );
  });
});

describe("third-party notices", () => {
  const component = (name: string, licence: string, texts: string[]) => ({
    kind: "crate",
    name,
    version: "1.0.0",
    licence,
    texts,
  });

  it("lists every component with its licence text once", () => {
    const text = render([component("a", "MIT", ["same text"]), component("b", "MIT", ["same text"])], {});
    expect(text).toContain("a 1.0.0 (Rust crate)");
    expect(text).toContain("b 1.0.0 (Rust crate)");
    expect(text.split("same text")).toHaveLength(2);
  });

  it("stops for a component with neither a licence text nor a reviewed entry", () => {
    expect(() => render([component("bare", "MIT", [])], {})).toThrow("crate:bare 1.0.0 (MIT)");
    expect(render([component("bare", "MIT", [])], { "crate:bare": { note: "checked" } })).toContain("note: checked");
  });

  it("tells allowed licences from the ones to report", () => {
    for (const licence of ["MIT", "Apache-2.0 OR GPL-3.0", "(MIT OR Apache-2.0) AND Unicode-3.0", "MIT/Apache-2.0"]) {
      expect(isAllowed(licence)).toBe(true);
    }
    for (const licence of ["", "GPL-3.0", "MIT AND BSL-1.0", "SEE LICENSE IN x"]) {
      expect(isAllowed(licence)).toBe(false);
    }
  });

  it("finds the package of a bundled file and the packages of the style sheets", () => {
    expect(packageFolder("node_modules/@scope/name/dist/x.js")).toBe(path.resolve("node_modules/@scope/name"));
    expect(packageFolder("src/index.ts")).toBeUndefined();
    expect(stylePackages()).toEqual(expect.arrayContaining(["tailwindcss", "flowbite", "tailwindcss-animate"]));
  });
});

describe("whmm-cli launcher", () => {
  const options = { version: "3.0.0", buildDirectory: "build", archInfo: { cmake: "x64" } };

  it("is built for node.exe only in the Tauri package", () => {
    expect(launcherConfigureArguments({ ...options, node: true })).toContain("-DWHMM_LAUNCHER_NODE=ON");
    expect(launcherConfigureArguments(options)).toContain("-DWHMM_LAUNCHER_NODE=OFF");
  });

  it("lets the CLI find the app above resources/headless/cli", async () => {
    const app = await temporaryFolder();
    const bundle = path.join(app, "resources", "headless", "cli");
    await fs.mkdir(bundle, { recursive: true });
    await expect(packagedAppExecutable(bundle)).resolves.toBeUndefined();
    // `wh3mm` is the launcher of the Linux package.
    const name = process.platform === "win32" ? "wh3mm.exe" : "wh3mm";
    await fs.writeFile(path.join(app, name), "x");
    await expect(packagedAppExecutable(bundle)).resolves.toBe(path.join(app, name));
    await expect(packagedAppExecutable(path.join(app, "dist", "cli"))).resolves.toBeUndefined();
  });
});

describe("Tauri package for Linux", () => {
  it("names the launcher, the app, the libraries and the runtime files, and no system library", () => {
    const names = linux.fixedManifest();
    for (const name of [
      ...linux.EXECUTABLES,
      "licenses/THIRD-PARTY-NOTICES.txt",
      "libonnxruntime.so.1",
      "package-files.txt",
    ]) {
      expect(names).toContain(name);
    }
    for (const file of runtimeFiles("linux", "x64")) expect(names).toContain(file.target);
    expect(names).toContain("resources/WH3NativePatchHelper.exe");
    expect(names).toContain("resources/luaSocket/WH3LuaSocketLate.dll");
    for (const library of linux.BUNDLED_LIBRARIES) expect(linux.HOST_LIBRARIES).not.toContain(library);
    for (const library of ["libwebkit2gtk-4.1.so.0", "libgtk-3.so.0", "libselinux.so.1"]) {
      expect(linux.BUNDLED_LIBRARIES).toContain(library);
    }
    for (const library of ["libstdc++.so.6", "libGL.so.1", "libwayland-client.so.0", "libc.so.6"]) {
      expect(linux.HOST_LIBRARIES).toContain(library);
    }
  });

  it("writes permissions into the zip, which is read back like the Windows one", async () => {
    const stage = await temporaryFolder();
    await fs.mkdir(path.join(stage, "lib"));
    await fs.writeFile(path.join(stage, "wh3mm"), "program ".repeat(100), { mode: 0o755 });
    await fs.writeFile(path.join(stage, "lib", "ünicode.txt"), "x", { mode: 0o644 });
    const zip = path.join(await temporaryFolder(), "a.zip");
    const names = ["lib/ünicode.txt", "wh3mm"];
    linux.writeZip(zip, stage, names);
    await verifyZip(zip, stage, names);
    // Windows file systems have no execute bit to read.
    if (process.platform !== "win32") {
      await linux.checkModes(zip, ["wh3mm"]);
      await expect(linux.checkModes(zip, ["lib/ünicode.txt"])).rejects.toThrow("not executable");
    }
    await expect(verifyZip(zip, stage, [...names, "other"])).rejects.toThrow("missing: other");
  });

  it.runIf(process.platform !== "win32")("refuses a symbolic link", async () => {
    const stage = await temporaryFolder();
    await fs.symlink("/etc/hostname", path.join(stage, "link"));
    const zip = path.join(await temporaryFolder(), "a.zip");
    expect(() => linux.writeZip(zip, stage, ["link"])).toThrow("only regular files");
  });

  it("relocates the WebKit folder without moving a byte", () => {
    const original = Buffer.from(`a\0${linux.WEBKIT_FOLDER}\0b\0${linux.WEBKIT_FOLDER}/injected-bundle/\0`);
    const moved = linux.relocateWebKit(Buffer.from(original));
    expect(moved.length).toBe(original.length);
    expect(moved.toString()).toContain(`${linux.WEBKIT_RELOCATED}/injected-bundle/`);
    expect(moved.toString()).not.toContain(linux.WEBKIT_FOLDER);
    expect(() => linux.relocateWebKit(Buffer.from(linux.WEBKIT_FOLDER))).toThrow("expected 2");
  });

  it("finds a program that needs a newer glibc than the oldest target has", () => {
    const newest = linux.neededGlibc(Buffer.from("GLIBC_2.2.5\0GLIBC_2.34\0GLIBC_2.4\0"));
    expect(newest).toEqual([2, 34]);
    expect(linux.aboveFloor(newest)).toBe(false);
    expect(linux.aboveFloor(linux.neededGlibc(Buffer.from("GLIBC_2.36")))).toBe(true);
  });

  it("stops with the missing Windows build output named", async () => {
    const empty = await temporaryFolder();
    expect(() => linux.checkWindowsInputs(empty)).toThrow("tools/luaSocket/WH3LuaSocketLate.dll is missing");
  });

  it.runIf(process.platform === "linux")("has a CLI script that works through a symbolic link", async () => {
    const app = path.join(await temporaryFolder(), "app é");
    await fs.mkdir(app, { recursive: true });
    await fs.writeFile(path.join(app, "whmm-cli"), linux.CLI_SCRIPT, { mode: 0o755 });
    await fs.writeFile(path.join(app, "node"), '#!/bin/sh\necho "$@:$NODE_OPTIONS"\n', { mode: 0o755 });
    const link = path.join(await temporaryFolder(), "cli");
    await fs.symlink(path.join(app, "whmm-cli"), link);
    const { execFileSync } = require("node:child_process") as typeof import("node:child_process");
    const output = execFileSync(link, ["a b"], { encoding: "utf8", env: { ...process.env, NODE_OPTIONS: "--x" } });
    expect(output).toBe(`${path.join(app, "resources/headless/cli/main.js")} a b:\n`);
  });
});
