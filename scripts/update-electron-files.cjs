"use strict";

/**
 * Maintainer script: rewrites the list of files the published Electron releases for Windows contained, which the Tauri
 * app removes from its install folder (docs/NATIVE.md, "Electron leftovers"). Only the zip directories are read, with
 * HTTP range requests; no login. `node scripts/update-electron-files.cjs`
 */
const fs = require("node:fs");
const path = require("node:path");

const { manifest } = require("./package-tauri.cjs");

const RELEASES = "https://api.github.com/repos/Shazbot/WH3-Mod-Manager/releases?per_page=100";
const OUTPUT = path.resolve(
  __dirname,
  "..",
  "native",
  "crates",
  "whmm-backend",
  "src",
  "app",
  "leftovers",
  "electron_files.txt",
);
/** The Electron releases are all below this version. */
const FIRST_TAURI_MAJOR = 3;
const HEADERS = { "User-Agent": "whmm-build" };

async function request(url, range) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const response = await fetch(url, {
        headers: range ? { ...HEADERS, Range: range } : HEADERS,
      });
      if (response.status !== (range ? 206 : 200)) throw new Error(`HTTP ${response.status}`);
      return response;
    } catch (error) {
      if (attempt === 4) throw new Error(`${url}: ${error.message}`);
      await new Promise((resolve) => setTimeout(resolve, attempt * 2000));
    }
  }
}

async function bytes(url, start, end) {
  const response = await request(url, `bytes=${start}-${end - 1}`);
  const data = Buffer.from(await response.arrayBuffer());
  if (data.length !== end - start) throw new Error(`${url}: short range answer`);
  return data;
}

/** The entries of a zip as `{ name, size, crc }`, from its central directory; the name of a folder ends with `/`. */
async function zipEntries(url, length) {
  const tail = await bytes(url, Math.max(0, length - 65557), length);
  const end = tail.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  if (end < 0) throw new Error(`${url}: no end of central directory`);
  const count = tail.readUInt16LE(end + 10);
  const size = tail.readUInt32LE(end + 12);
  const offset = tail.readUInt32LE(end + 16);
  if (count === 0xffff || offset === 0xffffffff) throw new Error(`${url}: zip64 is not supported`);
  const directory = await bytes(url, offset, offset + size);
  const entries = [];
  let at = 0;
  for (let index = 0; index < count; index += 1) {
    if (directory.readUInt32LE(at) !== 0x02014b50) throw new Error(`${url}: broken central directory`);
    const nameLength = directory.readUInt16LE(at + 28);
    const name = directory.toString("utf8", at + 46, at + 46 + nameLength).replace(/\\/g, "/");
    entries.push({ name, crc: directory.readUInt32LE(at + 16), size: directory.readUInt32LE(at + 24) });
    at += 46 + nameLength + directory.readUInt16LE(at + 30) + directory.readUInt16LE(at + 32);
  }
  return entries;
}

/** As the updater did: a zip with everything in one top folder is installed without it. */
function withoutTopFolder(entries) {
  if (entries.some((entry) => entry.name === "wh3mm.exe")) return entries;
  const top = entries[0]?.name.split("/")[0];
  if (!top || !entries.some((entry) => entry.name === `${top}/wh3mm.exe`)) throw new Error("no wh3mm.exe");
  if (!entries.every((entry) => entry.name.startsWith(`${top}/`))) throw new Error("files beside the top folder");
  return entries.map((entry) => ({
    ...entry,
    name: entry.name.slice(top.length + 1),
  }));
}

async function releases() {
  const all = [];
  let url = RELEASES;
  while (url) {
    const response = await request(url);
    all.push(...(await response.json()));
    url = /<([^>]+)>;\s*rel="next"/.exec(response.headers.get("link") ?? "")?.[1];
  }
  return all;
}

async function main() {
  const shipped = new Set(manifest().map((name) => name.toLowerCase()));
  const versions = [];
  const listed = new Map();
  const assets = (await releases())
    .filter((release) => !release.draft && Number(/^v?(\d+)\./.exec(release.tag_name)?.[1]) < FIRST_TAURI_MAJOR)
    .flatMap((release) =>
      release.assets
        .filter((asset) => /win(32|64|dows).*\.zip$/i.test(asset.name))
        .map((asset) => ({ tag: release.tag_name, asset })),
    );
  let next = 0;
  const worker = async () => {
    while (next < assets.length) {
      const { tag, asset } = assets[next++];
      try {
        const entries = withoutTopFolder(await zipEntries(asset.browser_download_url, asset.size));
        for (const { name, size, crc } of entries) {
          const folder = name.endsWith("/");
          // Only a folder without files needs a line: the others follow from the paths of their files.
          if (folder && (name === "" || entries.some((other) => other.name !== name && other.name.startsWith(name)))) {
            continue;
          }
          const parts = (folder ? name.slice(0, -1) : name).split("/");
          if (parts.some((part) => part === "" || part === "." || part === "..") || /[:\t\r\n]/.test(name)) {
            throw new Error(`unusable name ${name}`);
          }
          if (shipped.has(name.toLowerCase())) continue;
          const line = folder ? `-\t-\t${name}` : `${crc.toString(16).padStart(8, "0")}\t${size}\t${name}`;
          listed.set(line, [name, line]);
        }
        versions.push(tag);
      } catch (error) {
        throw new Error(`${tag}: ${error.message}`);
      }
    }
  };
  await Promise.all(Array.from({ length: 8 }, worker));

  const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  const lines = [...listed.values()].sort(([a, la], [b, lb]) => order(a, b) || order(la, lb)).map(([, line]) => line);
  versions.sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  const header = [
    "# Files of the published Electron releases for Windows: CRC-32, size, path below the install folder.",
    "# A path ending in / is a folder that a release had without files.",
    "# Written by scripts/update-electron-files.cjs. Do not edit.",
    `# ${versions.length} releases: ${versions.join(" ")}`,
  ];
  fs.writeFileSync(OUTPUT, `${[...header, ...lines].join("\n")}\n`);
  const paths = new Set([...listed.values()].map(([name]) => name.toLowerCase()));
  console.log(
    `${versions.length} releases, ${lines.length} entries, ${paths.size} paths, ${fs.statSync(OUTPUT).size} bytes`,
  );
}

main().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
