"use strict";

/**
 * WH3AssetHost.exe is not tracked. Its builds are release assets of the AssetEditor fork, and the tracked
 * `tools/WH3AssetHost/host-build.txt` names the one WHMM uses by commit and SHA-256.
 *
 *   node scripts/wh3-asset-host-release.cjs fetch [--force]   downloads the build if the exe is missing
 *   node scripts/wh3-asset-host-release.cjs publish           uploads the local exe (needs a logged-in `gh`)
 *   node scripts/wh3-asset-host-release.cjs notices <checkout>  records the build in THIRD-PARTY-NOTICES.txt
 *
 * The asset name carries the hash, so another build of the same commit never replaces one an older WHMM commit needs.
 */
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const REPOSITORY = "Shazbot/TheAssetEditor";
const HOST_FOLDER = path.resolve(__dirname, "..", "tools", "WH3AssetHost");
const DOWNLOAD_TIMEOUT_MS = 5 * 60_000;

const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");

/** The build that `host-build.txt` describes, and where its exe is published. */
function describeBuild(text) {
  const field = (name, pattern) => {
    const value = new RegExp(`^\\uFEFF?${name}: (${pattern})\\r?$`, "m").exec(text)?.[1];
    if (!value) throw new Error(`host-build.txt has no valid "${name}" line`);
    return value;
  };
  const commit = field("commit", "[0-9a-f]{40}");
  const hash = field("sha256", "[0-9a-f]{64}");
  const version = field("version", "[^\\r\\n]+");
  const tag = `wh3-asset-host-${commit.slice(0, 12)}`;
  const asset = `WH3AssetHost-${hash.slice(0, 12)}.exe`;
  const url = `https://github.com/${REPOSITORY}/releases/download/${tag}/${asset}`;
  return { commit, hash, version, tag, asset, url };
}

const readBuild = (folder = HOST_FOLDER) => describeBuild(fs.readFileSync(path.join(folder, "host-build.txt"), "utf8"));

/** "missing", "match" or "different", against `host-build.txt`. */
function localState(folder = HOST_FOLDER) {
  const file = path.join(folder, "WH3AssetHost.exe");
  if (!fs.statSync(file, { throwIfNoEntry: false })?.size) return "missing";
  return sha256(fs.readFileSync(file)) === readBuild(folder).hash ? "match" : "different";
}

/** Leaves a matching exe alone. A different one may be a local build, so only `force` replaces it. */
async function fetchHost({ folder = HOST_FOLDER, force = false, download = fetch } = {}) {
  const build = readBuild(folder);
  const state = localState(folder);
  if (state === "match") return "present";
  if (state === "different" && !force) {
    throw new Error(
      "tools/WH3AssetHost/WH3AssetHost.exe is not the build host-build.txt names. " +
        "Replace it with `yarn fetch:asset-host --force`, or record a new build with scripts/update-wh3-asset-host.ps1.",
    );
  }
  const response = await download(build.url, { signal: AbortSignal.timeout(DOWNLOAD_TIMEOUT_MS) });
  if (!response.ok) {
    throw new Error(
      `downloading ${build.url} failed: HTTP ${response.status}. Was it published (yarn publish:asset-host)?`,
    );
  }
  const bytes = Buffer.from(await response.arrayBuffer());
  const hash = sha256(bytes);
  if (hash !== build.hash) throw new Error(`${build.url} has SHA-256 ${hash}, host-build.txt names ${build.hash}`);
  const file = path.join(folder, "WH3AssetHost.exe");
  const partial = `${file}.partial`;
  fs.writeFileSync(partial, bytes);
  fs.renameSync(partial, file);
  return "downloaded";
}

/** Everything third-party in the host the checkout last built, as "name version". */
function builtComponents(checkout) {
  const read = (...parts) => fs.readFileSync(path.join(checkout, ...parts), "utf8").replace(/^\uFEFF/, "");
  const native = (name, pattern, text) => {
    const version = pattern.exec(text)?.[1];
    if (!version) throw new Error(`no ${name} version found in ${checkout}`);
    return `${name} ${version}`;
  };
  const manifest = "Tools/WH3AssetHost/bin/Release/net10.0-windows/win-x64/WH3AssetHost.deps.json";
  const components = [
    native("DirectXTex", /^tag=(\S+)/m, read("Native/DirectXTexShim/directxtex.pin")),
    native(
      "meshoptimizer",
      /meshoptimizer - version (\S+)/,
      read("GameWorld/MeshOptimizer/Native/x64/meshoptimizer.h"),
    ),
  ];
  for (const [id, { type }] of Object.entries(JSON.parse(read(manifest)).libraries)) {
    const [name, version] = id.split("/");
    if (type === "package") components.push(`${name} ${version}`);
    if (type === "runtimepack") {
      const runtime = name.startsWith("runtimepack.Microsoft.NETCore.App.Runtime.");
      components.push(`${runtime ? ".NET Runtime" : name} ${version}`);
    }
  }
  return components;
}

/** The versioned components that the notices list, as "name version". Those without a version are ported code. */
function listedComponents(notices) {
  const list = notices.split(/^={5,} \[1\]/m)[0];
  const lines = [
    ...list.matchAll(/^(.+) (\S+)\n {2}licence: /gm),
    ...list.matchAll(/Includes the package (\S+) (\d\S*\d)/g),
  ];
  return lines
    .filter(([, , version]) => /\d/.test(version))
    .flatMap(([, names, version]) => names.split(", ").map((name) => `${name} ${version}`));
}

/**
 * Records the build of `host-build.txt` as checked, but only if the notices list exactly what is in it. A new
 * package or version can bring another licence text, which a person has to look at.
 */
function updateNotices({ folder = HOST_FOLDER, checkout }) {
  const file = path.join(folder, "THIRD-PARTY-NOTICES.txt");
  const build = readBuild(folder);
  const text = fs.readFileSync(file, "utf8");
  const listed = listedComponents(text.replaceAll("\r\n", "\n"));
  const built = builtComponents(checkout);
  const differences = [
    ...built.filter((name) => !listed.includes(name)).map((name) => `  in the exe, not listed: ${name}`),
    ...listed.filter((name) => !built.includes(name)).map((name) => `  listed, not in the exe: ${name}`),
  ];
  if (differences.length > 0) {
    throw new Error(
      [
        "THIRD-PARTY-NOTICES.txt was not updated, because its components differ from the new exe:",
        ...differences,
        "Correct the entries and their licence texts, then run:",
        `  node scripts/wh3-asset-host-release.cjs notices "${checkout}"`,
      ].join("\n"),
    );
  }
  let updated = text;
  for (const [name, value] of [
    ["version", build.version],
    ["sha256", build.hash],
  ]) {
    const line = new RegExp(`^(Checked for host ${name}: )[^\\r\\n]*`, "m");
    if (!line.test(updated)) throw new Error(`THIRD-PARTY-NOTICES.txt has no "Checked for host ${name}" line`);
    updated = updated.replace(line, (_, label) => label + value);
  }
  if (updated !== text) fs.writeFileSync(file, updated);
}

function gh(args, { quiet = false } = {}) {
  const result = spawnSync("gh", args, { encoding: "utf8", stdio: ["ignore", "pipe", quiet ? "pipe" : "inherit"] });
  if (result.error) throw new Error(`gh could not be started: ${result.error.message}`);
  return { ok: result.status === 0, output: result.stdout.trim(), error: result.stderr ?? "" };
}

function publishHost() {
  const build = readBuild();
  if (localState() !== "match") throw new Error("the local WH3AssetHost.exe is not the build host-build.txt names");
  if (!gh(["api", `repos/${REPOSITORY}/commits/${build.commit}`, "--jq", ".sha"], { quiet: true }).ok) {
    throw new Error(
      `commit ${build.commit} was not found in ${REPOSITORY}: push the host branch first (or check \`gh auth status\`)`,
    );
  }

  const view = gh(["release", "view", build.tag, "-R", REPOSITORY, "--json", "assets", "--jq", ".assets[].name"], {
    quiet: true,
  });
  if (!view.ok && !/release not found/i.test(view.error)) throw new Error(`gh release view failed: ${view.error}`);
  if (view.ok && view.output.split("\n").includes(build.asset)) return console.log(`Already published: ${build.url}`);

  // gh uploads a file under its own name.
  const work = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "whmm-asset-host-"));
  try {
    const file = path.join(work, build.asset);
    fs.copyFileSync(path.join(HOST_FOLDER, "WH3AssetHost.exe"), file);
    const notes = `Helper program bundled with WH3 Mod Manager, not a release of the Asset Editor.\n\n${build.version}\nSHA-256 ${build.hash}`;
    const done = view.ok
      ? gh(["release", "upload", build.tag, file, "-R", REPOSITORY])
      : gh([
          ...["release", "create", build.tag, file, "-R", REPOSITORY, "--target", build.commit],
          ...[
            "--prerelease",
            "--latest=false",
            "--title",
            `WH3AssetHost ${build.version.split(" ")[0]}`,
            "--notes",
            notes,
          ],
        ]);
    if (!done.ok) throw new Error("gh could not publish the exe");
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
  console.log(`Published ${build.url}`);
}

async function main([command, ...options]) {
  if (command === "fetch" && options.every((option) => option === "--force")) {
    console.log(`WH3AssetHost.exe: ${await fetchHost({ force: options.length > 0 })}`);
  } else if (command === "publish" && options.length === 0) {
    publishHost();
  } else if (command === "notices" && options.length === 1) {
    updateNotices({ checkout: options[0] });
    console.log("THIRD-PARTY-NOTICES.txt matches the components of the exe and names its build.");
  } else {
    throw new Error("usage: wh3-asset-host-release.cjs fetch [--force] | publish | notices <checkout>");
  }
}

module.exports = { describeBuild, localState, fetchHost, updateNotices };

if (require.main === module) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
