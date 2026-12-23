"use strict";

/**
 * The Linux x64 half of `yarn package:tauri`: a self-contained folder with WebKitGTK and GTK from the build machine
 * (Ubuntu 22.04, the oldest target) in one zip, `out/make/zip/linux/x64/wh3mm-linux-x64-<version>.zip`. See
 * docs/NATIVE.md, "Tauri package for Linux".
 */
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const zlib = require("node:zlib");
const { spawnSync } = require("node:child_process");

const shared = require("./package-tauri.cjs");
const { runtimeFiles, SCHEMA_FILES } = require("./tauri-runtime-files.cjs");
const { thirdPartyNotices } = require("./third-party-notices.cjs");
const { nativeFileName } = require("../native/whmm-node-pkg/platform.cjs");

const root = path.resolve(__dirname, "..");
const MULTIARCH = "/usr/lib/x86_64-linux-gnu";
const GLIBC_FLOOR = [2, 35];
/** The package's own files, for the updater: it removes old libraries only if the installed list names them. */
const FILE_LIST = "package-files.txt";

/** Hash: nodejs.org/dist/v<version>/SHASUMS256.txt. */
const NODE_ARCHIVE = {
  name: `node-v${shared.NODE.version}-linux-x64`,
  sha256: "e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17",
};

/** The compiled-in folder of WebKit's helper processes, and the same-length name the app makes valid (`linux.rs`). */
const WEBKIT_FOLDER = `${MULTIARCH}/webkit2gtk-4.1`;
const WEBKIT_RELOCATED = "/proc/self/fd/200/////////webkit2gtk-4.1";

/**
 * Never bundled: glibc; the GCC runtime, because the system's graphics drivers may need a newer one than ours; graphics
 * drivers and their loaders; Wayland, X and keyboard client libraries; fonts, which must match the system's
 * configuration; and base libraries that system libraries and drivers load themselves.
 */
const HOST_LIBRARIES = [
  "ld-linux-x86-64.so.2",
  "libc.so.6",
  "libm.so.6",
  "libdl.so.2",
  "libpthread.so.0",
  "librt.so.1",
  "libresolv.so.2",
  "libutil.so.1",
  "libstdc++.so.6",
  "libgcc_s.so.1",
  "libGL.so.1",
  "libGLX.so.0",
  "libGLdispatch.so.0",
  "libEGL.so.1",
  "libGLESv2.so.2",
  "libgbm.so.1",
  "libdrm.so.2",
  "libwayland-client.so.0",
  "libwayland-cursor.so.0",
  "libwayland-egl.so.1",
  "libwayland-server.so.0",
  "libX11.so.6",
  "libX11-xcb.so.1",
  "libXau.so.6",
  "libXcomposite.so.1",
  "libXcursor.so.1",
  "libXdamage.so.1",
  "libXdmcp.so.6",
  "libXext.so.6",
  "libXfixes.so.3",
  "libXi.so.6",
  "libXinerama.so.1",
  "libXrandr.so.2",
  "libXrender.so.1",
  "libxcb.so.1",
  "libxcb-randr.so.0",
  "libxcb-render.so.0",
  "libxcb-shm.so.0",
  "libxkbcommon.so.0",
  "libfontconfig.so.1",
  "libfreetype.so.6",
  "libharfbuzz.so.0",
  "libgraphite2.so.3",
  "libpng16.so.16",
  "libbrotlicommon.so.1",
  "libbrotlidec.so.1",
  "libexpat.so.1",
  "libz.so.1",
  "libdbus-1.so.3",
  "libsystemd.so.0",
  "libudev.so.1",
  "libuuid.so.1",
  "libcap.so.2",
  "liblzma.so.5",
  "libzstd.so.1",
  "liblz4.so.1",
  "libgcrypt.so.20",
  "libgpg-error.so.0",
  "libpcre2-8.so.0",
  "libffi.so.8",
  "libelf.so.1",
];

/** `lib/` of the package. The script fails when the build needs another set, so that a new library is looked at. */
const BUNDLED_LIBRARIES = [
  "libatk-1.0.so.0",
  "libatk-bridge-2.0.so.0",
  "libatomic.so.1",
  "libatspi.so.0",
  "libblkid.so.1",
  "libbz2.so.1.0",
  "libcairo-gobject.so.2",
  "libcairo.so.2",
  "libcom_err.so.2",
  "libdatrie.so.1",
  "libdeflate.so.0",
  "libdw.so.1",
  "libenchant-2.so.2",
  "libepoxy.so.0",
  "libevdev.so.2",
  "libfribidi.so.0",
  "libgdk-3.so.0",
  "libgdk_pixbuf-2.0.so.0",
  "libgio-2.0.so.0",
  "libglib-2.0.so.0",
  "libgmodule-2.0.so.0",
  "libgobject-2.0.so.0",
  "libgssapi_krb5.so.2",
  "libgstallocators-1.0.so.0",
  "libgstapp-1.0.so.0",
  "libgstaudio-1.0.so.0",
  "libgstbase-1.0.so.0",
  "libgstfft-1.0.so.0",
  "libgstgl-1.0.so.0",
  "libgstpbutils-1.0.so.0",
  "libgstreamer-1.0.so.0",
  "libgsttag-1.0.so.0",
  "libgstvideo-1.0.so.0",
  "libgtk-3.so.0",
  "libgudev-1.0.so.0",
  "libharfbuzz-icu.so.0",
  "libhyphen.so.0",
  "libicudata.so.70",
  "libicui18n.so.70",
  "libicuuc.so.70",
  "libidn2.so.0",
  "libjavascriptcoregtk-4.1.so.0",
  "libjbig.so.0",
  "libjpeg.so.8",
  "libk5crypto.so.3",
  "libkeyutils.so.1",
  "libkrb5.so.3",
  "libkrb5support.so.0",
  "liblcms2.so.2",
  "libmanette-0.2.so.0",
  "libmount.so.1",
  "libnghttp2.so.14",
  "liborc-0.4.so.0",
  "libpango-1.0.so.0",
  "libpangocairo-1.0.so.0",
  "libpangoft2-1.0.so.0",
  "libpcre.so.3",
  "libpixman-1.so.0",
  "libpsl.so.5",
  "librsvg-2.so.2",
  "libseccomp.so.2",
  "libsecret-1.so.0",
  "libselinux.so.1",
  "libsoup-3.0.so.0",
  "libsqlite3.so.0",
  "libtasn1.so.6",
  "libthai.so.0",
  "libtiff.so.5",
  "libunistring.so.2",
  "libunwind.so.8",
  "libwebkit2gtk-4.1.so.0",
  "libwebp.so.7",
  "libwebpdemux.so.2",
  "libwebpmux.so.3",
  "libwoff2common.so.1.0.2",
  "libwoff2dec.so.1.0.2",
  "libxml2.so.2",
  "libxslt.so.1",
];

const WEBKIT_HELPERS = ["WebKitWebProcess", "WebKitNetworkProcess"];
const INJECTED_BUNDLE = "lib/webkit2gtk-4.1/injected-bundle/libwebkit2gtkinjectedbundle.so";
const PIXBUF_LOADERS = ["ani", "bmp", "gif", "icns", "ico", "pnm", "qtif", "svg", "tga", "tiff", "xbm", "xpm"].map(
  (name) => `libpixbufloader-${name}.so`,
);
const INPUT_METHODS = [
  "am-et",
  "cedilla",
  "cyrillic-translit",
  "inuktitut",
  "ipa",
  "multipress",
  "thai",
  "ti-er",
  "ti-et",
  "viqr",
  "wayland",
  "waylandgtk",
  "xim",
].map((name) => `im-${name}.so`);
const ICON_SIZES = /^\/usr\/share\/icons\/Adwaita\/(16x16|22x22|24x24|32x32|48x48|64x64|scalable|scalable-up-to-32)\//;
/** Packages whose files are copied as data, not found through a library. */
const DATA_PACKAGES = ["adwaita-icon-theme", "hicolor-icon-theme", "libgtk-3-common", "shared-mime-info"];

const CLI_SCRIPT = `#!/bin/sh
# The CLI with the bundled Node.js, from any folder and through a symbolic link.
self=$(readlink -f -- "$0") || exit 1
folder=\${self%/*}
# The user's Node.js settings must not change or inject code into the bundled CLI.
unset NODE_OPTIONS NODE_PATH
exec "$folder/node" "$folder/resources/headless/cli/main.js" "$@"
`;

const EXECUTABLES = [
  "wh3mm",
  "wh3mm-app",
  "whmm-cli",
  "node",
  "resources/whmm-steam",
  ...WEBKIT_HELPERS.map((name) => `lib/webkit2gtk-4.1/${name}`),
];

const fail = (message) => shared.fail(message);

function capture(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, ...options });
  if (result.error) fail(`${command} could not run: ${result.error.message}`);
  if (result.status !== 0) fail(`${command} ${args.join(" ")} failed: ${result.stderr}`);
  return result.stdout;
}

const isElf = (bytes) => bytes.length > 4 && bytes.readUInt32BE(0) === 0x7f454c46;

/** The newest `GLIBC_x.y` a program asks for (the names are in its dynamic string table). */
function neededGlibc(bytes) {
  let newest = [0, 0];
  for (const match of bytes.toString("latin1").matchAll(/GLIBC_(\d+)\.(\d+)/g)) {
    const version = [Number(match[1]), Number(match[2])];
    if (version[0] > newest[0] || (version[0] === newest[0] && version[1] > newest[1])) newest = version;
  }
  return newest;
}

const aboveFloor = ([major, minor]) => major > GLIBC_FLOOR[0] || (major === GLIBC_FLOOR[0] && minor > GLIBC_FLOOR[1]);

/** Replaces the compiled-in helper folder; the two strings have the same length, so nothing moves. */
function relocateWebKit(bytes) {
  const from = Buffer.from(WEBKIT_FOLDER);
  const to = Buffer.from(WEBKIT_RELOCATED);
  if (from.length !== to.length) fail("the relocated WebKit folder must be as long as the original");
  let found = 0;
  for (let at = bytes.indexOf(from); at !== -1; at = bytes.indexOf(from, at + to.length)) {
    to.copy(bytes, at);
    found += 1;
  }
  // PKGLIBEXECDIR and the injected bundle folder.
  if (found !== 2) fail(`libwebkit2gtk has the helper folder ${found} times, expected 2: check the relocation`);
  return bytes;
}

/** A zip with Unix permissions: regular files only, no links, no directory entries. */
function writeZip(target, stage, names) {
  const out = fs.openSync(target, "w");
  const central = [];
  let offset = 0;
  const write = (buffer) => {
    fs.writeSync(out, buffer);
    offset += buffer.length;
  };
  try {
    for (const name of names) {
      const file = path.join(stage, name);
      const stat = fs.lstatSync(file);
      if (!stat.isFile()) fail(`only regular files can be packed: ${name}`);
      const data = fs.readFileSync(file);
      const packed = zlib.deflateRawSync(data, { level: 9 });
      const method = packed.length < data.length ? 8 : 0;
      const body = method === 8 ? packed : data;
      const nameBytes = Buffer.from(name, "utf8");
      const common = Buffer.alloc(26);
      common.writeUInt16LE(20, 0);
      common.writeUInt16LE(0x0800, 2); // UTF-8 names
      common.writeUInt16LE(method, 4);
      common.writeUInt32LE(0x00210000, 6); // 1980-01-01, so that equal inputs make an equal zip
      common.writeUInt32LE(zlib.crc32(data), 10);
      common.writeUInt32LE(body.length, 14);
      common.writeUInt32LE(data.length, 18);
      common.writeUInt16LE(nameBytes.length, 22);
      const record = Buffer.alloc(46);
      record.writeUInt32LE(0x02014b50, 0);
      record.writeUInt16LE((3 << 8) | 20, 4); // made on Unix: the external attributes carry the mode
      common.copy(record, 6, 0, 26);
      const mode = stat.mode & 0o111 ? 0o100755 : 0o100644;
      record.writeUInt32LE((mode << 16) >>> 0, 38);
      record.writeUInt32LE(offset, 42);
      central.push(Buffer.concat([record, nameBytes]));
      const local = Buffer.alloc(4);
      local.writeUInt32LE(0x04034b50, 0);
      write(local);
      write(common);
      write(nameBytes);
      write(body);
    }
    if (central.length >= 0xffff || offset >= 0xffffffff) fail("the zip would need zip64");
    const start = offset;
    for (const record of central) write(record);
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50, 0);
    end.writeUInt16LE(central.length, 8);
    end.writeUInt16LE(central.length, 10);
    end.writeUInt32LE(offset - start, 12);
    end.writeUInt32LE(start, 16);
    write(end);
  } finally {
    fs.closeSync(out);
  }
}

/** The Unix mode of every entry of a zip. */
async function zipModes(zipPath) {
  const yauzl = require("yauzl");
  const zip = await new Promise((resolve, reject) =>
    yauzl.open(zipPath, { lazyEntries: true }, (error, file) => (error ? reject(error) : resolve(file))),
  );
  const modes = new Map();
  await new Promise((resolve, reject) => {
    zip.on("error", reject);
    zip.on("end", resolve);
    zip.on("entry", (entry) => {
      modes.set(entry.fileName, entry.externalFileAttributes >>> 16);
      zip.readEntry();
    });
    zip.readEntry();
  });
  return modes;
}

async function checkModes(zipPath, executables = EXECUTABLES) {
  const modes = await zipModes(zipPath);
  const problems = [];
  for (const name of executables) if (modes.get(name) !== 0o100755) problems.push(`not executable: ${name}`);
  for (const [name, mode] of modes) if ((mode & 0o170000) !== 0o100000) problems.push(`not a regular file: ${name}`);
  if (problems.length > 0) fail(`wrong permissions in the zip:\n  ${problems.join("\n  ")}`);
}

/** soname -> path, as the loader of this machine finds them. */
function systemLibraries() {
  const found = new Map();
  for (const line of capture("/sbin/ldconfig", ["-p"]).split("\n")) {
    const match = /^\s+(\S+) \(libc6,x86-64[^)]*\) => (\S+)$/.exec(line);
    if (match && !found.has(match[1])) found.set(match[1], match[2]);
  }
  return found;
}

const needed = (file) => capture("patchelf", ["--print-needed", file]).split("\n").filter(Boolean);

/** Every library the programs need that is not the system's, by name, plus the system names they ask for. */
function libraryClosure(roots, own = new Set()) {
  const system = systemLibraries();
  const bundled = new Map();
  const host = new Set();
  const queue = [...roots];
  while (queue.length > 0) {
    const file = queue.pop();
    for (const name of needed(file)) {
      if (own.has(name)) continue;
      if (HOST_LIBRARIES.includes(name)) host.add(name);
      else if (!bundled.has(name)) {
        const source = system.get(name) ?? fail(`library ${name}, needed by ${file}, is not on this machine`);
        bundled.set(name, fs.realpathSync(source));
        queue.push(source);
      }
    }
  }
  return { bundled, host };
}

/** The package of a file of the system; `dpkg` may know it under `/lib` or `/usr/lib`. */
function packageOf(file) {
  for (const name of [file, file.replace(/^\/usr/, ""), `/usr${file}`]) {
    const result = spawnSync("dpkg-query", ["-S", name], { encoding: "utf8" });
    if (result.status === 0) return result.stdout.split(":")[0];
  }
  return fail(`no package owns ${file}: its licence is unknown`);
}

function packageFacts(name) {
  const format = "${Version}\t${source:Package}\t${source:Version}";
  const [version, source, sourceVersion] = capture("dpkg-query", ["-W", `-f=${format}`, name]).split("\t");
  return { name, version, source, sourceVersion };
}

const packageFiles = (name) =>
  capture("dpkg", ["-L", name])
    .split("\n")
    .filter((file) => file && fs.statSync(file, { throwIfNoEntry: false })?.isFile());

/**
 * Licence files of the bundled packages: each package's `copyright`, the common licence texts they refer to, and the
 * list with versions and where the sources are. Returns target -> content.
 */
function libraryNotices(libraries, host) {
  const packages = new Map();
  for (const [soname, source] of libraries) {
    const name = packageOf(source);
    if (!packages.has(name)) packages.set(name, { ...packageFacts(name), files: [] });
    packages.get(name).files.push(soname);
  }
  for (const name of DATA_PACKAGES) if (!packages.has(name)) packages.set(name, { ...packageFacts(name), files: [] });
  const files = new Map();
  const common = new Set();
  const lines = [
    "Libraries of the system bundled in this package, unchanged Ubuntu 22.04 builds except where noted.",
    "Source code of every one: the address beside it, or `apt-get source <source package>=<version>`.",
    "libwebkit2gtk-4.1.so.0 is modified: the folder it was compiled with,",
    `${WEBKIT_FOLDER}, is replaced by ${WEBKIT_RELOCATED}`,
    "so that it finds its helper programs inside this folder. Library search paths were set with patchelf.",
    "",
  ];
  for (const facts of [...packages.values()].sort((a, b) => a.name.localeCompare(b.name))) {
    const copyright = fs.readFileSync(`/usr/share/doc/${facts.name}/copyright`);
    files.set(`licenses/linux/${facts.name}.copyright`, copyright);
    for (const match of copyright
      .toString("utf8")
      .matchAll(/\/usr\/share\/common-licenses\/([A-Za-z0-9.+-]*[A-Za-z0-9+])/g)) {
      if (fs.existsSync(`/usr/share/common-licenses/${match[1]}`)) common.add(match[1]);
    }
    lines.push(
      `${facts.name} ${facts.version}${facts.files.length ? ` (${facts.files.sort().join(", ")})` : ""}`,
      `  source: https://launchpad.net/ubuntu/+source/${facts.source}/${facts.sourceVersion}`,
    );
  }
  for (const name of [...common].sort()) {
    files.set(`licenses/linux/common-licenses/${name}`, fs.readFileSync(`/usr/share/common-licenses/${name}`));
  }
  lines.push("", "Needed from the system, with the version this package was built against:", "");
  const system = systemLibraries();
  for (const soname of [...host].sort()) {
    const facts = packageFacts(packageOf(fs.realpathSync(system.get(soname))));
    lines.push(`${soname}: ${facts.name} ${facts.version}`);
  }
  files.set("licenses/LINUX-LIBRARIES.txt", `${lines.join("\n")}\n`);
  return files;
}

/** Data files of GTK: target -> source. */
function iconFiles() {
  const files = new Map();
  for (const source of [...packageFiles("adwaita-icon-theme"), ...packageFiles("hicolor-icon-theme")]) {
    if (ICON_SIZES.test(source) || /^\/usr\/share\/icons\/(Adwaita|hicolor)\/index\.theme$/.test(source)) {
      files.set(source.slice("/usr/".length), source);
    }
  }
  return files;
}

/** Every file of the zip except the icons and licence texts, which are listed from their packages. */
function fixedManifest() {
  return [
    "wh3mm",
    "wh3mm-app",
    "whmm-cli",
    "node",
    "LICENSE",
    FILE_LIST,
    "licenses/Node.js-LICENSE.txt",
    "licenses/THIRD-PARTY-NOTICES.txt",
    "resources/headless/cli/main.js",
    "resources/headless/mcp/server.js",
    "resources/headless/schema/schema_wh3.json.zst",
    `resources/headless/native/${nativeFileName("linux", "x64")}`,
    ...BUNDLED_LIBRARIES.map((name) => `lib/${name}`),
    ...WEBKIT_HELPERS.map((name) => `lib/webkit2gtk-4.1/${name}`),
    INJECTED_BUNDLE,
    ...PIXBUF_LOADERS.map((name) => `lib/gdk-pixbuf/loaders/${name}`),
    "lib/gdk-pixbuf/loaders.cache.in",
    ...INPUT_METHODS.map((name) => `lib/gtk-3.0/3.0.0/immodules/${name}`),
    "lib/gtk-3.0/immodules.cache.in",
    "share/glib-2.0/schemas/gschemas.compiled",
    "share/mime/mime.cache",
    ...runtimeFiles("linux", "x64").map((file) => file.target),
    ...SCHEMA_FILES.map((name) => `schema/${name}`),
  ].sort();
}

/** The Windows programs among the runtime files, which this build cannot make: present, and x64 programs. */
function checkWindowsInputs(base = root) {
  const { assertPeArchitecture } = require("./package-cli.cjs");
  for (const { source } of runtimeFiles("linux", "x64")) {
    if (!/\.(exe|dll)$/i.test(source)) continue;
    const file = path.join(base, source);
    if (!fs.statSync(file, { throwIfNoEntry: false })?.size) {
      fail(`the Windows build output ${source} is missing: build it on Windows and commit or copy it, then package`);
    }
    assertPeArchitecture(file, 0x8664, source);
  }
}

async function nodeArchive() {
  const cache = path.join(process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "whmm-build-cache", "node");
  const archive = path.join(cache, `${NODE_ARCHIVE.name}.tar.xz`);
  if (fs.existsSync(archive) && shared.sha256(archive) === NODE_ARCHIVE.sha256) return archive;
  const url = `https://nodejs.org/dist/v${shared.NODE.version}/${NODE_ARCHIVE.name}.tar.xz`;
  console.log(`[package:tauri] downloading ${url}`);
  const response = await fetch(url);
  if (!response.ok) fail(`download of ${url} failed with HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const hash = crypto.createHash("sha256").update(bytes).digest("hex");
  if (hash !== NODE_ARCHIVE.sha256) fail(`${url} has SHA-256 ${hash}, expected ${NODE_ARCHIVE.sha256}`);
  fs.mkdirSync(cache, { recursive: true });
  fs.writeFileSync(`${archive}.tmp`, bytes);
  fs.renameSync(`${archive}.tmp`, archive);
  return archive;
}

function put(stage, target, content, mode = 0o644) {
  const file = path.join(stage, target);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
  fs.chmodSync(file, mode);
}

const copyInto = (stage, source, target, mode) => put(stage, target, fs.readFileSync(source), mode);

/** A module cache with the package's folder replaced by `@DIR@`, which the launcher fills in. */
function cacheTemplate(command, files, stageLib) {
  const env = { ...process.env, LD_LIBRARY_PATH: stageLib };
  const text = capture(command, files, { env }).replaceAll(stageLib, "@DIR@");
  if (!text.includes('"@DIR@/')) fail(`${command} listed no module`);
  return text
    .split("\n")
    .filter((line) => !line.startsWith("#"))
    .join("\n");
}

/** WebKitGTK, GTK and what they load at run time, into `lib/` and `share/`. Returns the host libraries. */
function stageSystemFiles(stage, work) {
  const helpers = WEBKIT_HELPERS.map((name) => [
    `${WEBKIT_FOLDER}/${name}`,
    `lib/webkit2gtk-4.1/${name}`,
    "$ORIGIN/..",
  ]);
  const modules = [
    [`${WEBKIT_FOLDER}/injected-bundle/${path.basename(INJECTED_BUNDLE)}`, INJECTED_BUNDLE, "$ORIGIN/../.."],
    ...PIXBUF_LOADERS.map((name) => [
      `${MULTIARCH}/gdk-pixbuf-2.0/2.10.0/loaders/${name}`,
      `lib/gdk-pixbuf/loaders/${name}`,
      "$ORIGIN/../..",
    ]),
    ...INPUT_METHODS.map((name) => [
      `${MULTIARCH}/gtk-3.0/3.0.0/immodules/${name}`,
      `lib/gtk-3.0/3.0.0/immodules/${name}`,
      "$ORIGIN/../../..",
    ]),
  ];
  const app = path.join(stage, "wh3mm-app");
  const onnx = path.join(stage, "libonnxruntime.so.1");
  const { bundled, host } = libraryClosure([app, onnx, ...[...helpers, ...modules].map(([source]) => source)]);
  const names = [...bundled.keys()].sort();
  if (names.join() !== BUNDLED_LIBRARIES.join()) {
    const added = names.filter((name) => !BUNDLED_LIBRARIES.includes(name));
    const gone = BUNDLED_LIBRARIES.filter((name) => !names.includes(name));
    fail(`the bundled libraries changed; look at BUNDLED_LIBRARIES. New: ${added}. Gone: ${gone}.\n${names.join(" ")}`);
  }

  for (const [soname, source] of bundled) {
    const bytes = fs.readFileSync(source);
    put(stage, `lib/${soname}`, soname === "libwebkit2gtk-4.1.so.0" ? relocateWebKit(bytes) : bytes, 0o755);
    capture("patchelf", ["--set-rpath", "$ORIGIN", path.join(stage, "lib", soname)]);
  }
  for (const [source, target, rpath] of [...helpers, ...modules]) {
    copyInto(stage, source, target, 0o755);
    capture("patchelf", ["--set-rpath", rpath, path.join(stage, target)]);
  }

  const lib = path.join(stage, "lib");
  put(
    stage,
    "lib/gdk-pixbuf/loaders.cache.in",
    cacheTemplate(
      `${MULTIARCH}/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders`,
      PIXBUF_LOADERS.map((name) => path.join(lib, "gdk-pixbuf", "loaders", name)),
      lib,
    ),
  );
  put(
    stage,
    "lib/gtk-3.0/immodules.cache.in",
    cacheTemplate(
      `${MULTIARCH}/libgtk-3-0/gtk-query-immodules-3.0`,
      INPUT_METHODS.map((name) => path.join(lib, "gtk-3.0", "3.0.0", "immodules", name)),
      lib,
    ),
  );

  // GTK's own settings schemas only, compiled: the file dialog aborts without them.
  const schemas = path.join(work, "schemas");
  for (const source of packageFiles("libgtk-3-common").filter((file) => file.endsWith(".gschema.xml"))) {
    copyInto(schemas, source, path.basename(source));
  }
  const compiled = path.join(stage, "share", "glib-2.0", "schemas");
  fs.mkdirSync(compiled, { recursive: true });
  capture(`${MULTIARCH}/glib-2.0/glib-compile-schemas`, ["--strict", `--targetdir=${compiled}`, schemas]);

  const mime = path.join(work, "mime");
  copyInto(mime, "/usr/share/mime/packages/freedesktop.org.xml", "packages/freedesktop.org.xml");
  capture("update-mime-database", [mime]);
  copyInto(stage, path.join(mime, "mime.cache"), "share/mime/mime.cache");

  for (const [target, source] of iconFiles()) copyInto(stage, source, target);
  return { bundled, host };
}

function checkStage(stage, version, expected) {
  const problems = shared.checkManifest(expected, shared.listFiles(stage));
  if (problems.length > 0) fail(`staged files differ from the manifest:\n  ${problems.join("\n  ")}`);

  const ownLibraries = new Set(expected.map((name) => path.basename(name)));
  for (const name of expected) {
    const file = path.join(stage, name);
    const bytes = fs.readFileSync(file);
    if (!isElf(bytes)) continue;
    const glibc = neededGlibc(bytes);
    if (aboveFloor(glibc)) fail(`${name} needs GLIBC_${glibc.join(".")}, newer than ${GLIBC_FLOOR.join(".")}`);
    // Every library is either in the package or on the list of those the system must have. (Node asks for no other.)
    for (const library of needed(file)) {
      if (!ownLibraries.has(library) && !HOST_LIBRARIES.includes(library)) {
        fail(`${name} needs ${library}, which is neither bundled nor a system library`);
      }
    }
  }
  const launcher = needed(path.join(stage, "wh3mm"));
  if (launcher.some((library) => !["libc.so.6", "libgcc_s.so.1", "ld-linux-x86-64.so.2"].includes(library))) {
    fail(`the launcher must link nothing but the C runtime: ${launcher}`);
  }
  shared.checkReleaseExe(fs.readFileSync(path.join(stage, "wh3mm-app")));

  const addon = path.join(stage, "resources", "headless", "native", nativeFileName("linux", "x64"));
  const probe = capture(path.join(stage, "node"), [
    "-e",
    "process.stdout.write(process.version + ' ' + require(process.argv[1]).nativeVersion())",
    addon,
  ]);
  if (probe !== `v${shared.NODE.version} ${version}`) fail(`bundled node with whmm-node answered ${probe}`);
  capture(path.join(stage, "whmm-cli"), ["--help"], { cwd: os.tmpdir() });
}

async function main() {
  const version = shared.appVersion();
  for (const { source } of runtimeFiles("linux", "x64")) {
    if (!/^native\/whmm-steam-pkg\/|\.(exe|dll)$/i.test(source)) shared.requireInput(source);
  }
  checkWindowsInputs();
  for (const name of SCHEMA_FILES) shared.requireInput(`schema/${name}`);
  shared.requireInput("LICENSE");
  const archive = await nodeArchive();

  shared.runScript("typecheck-full.cjs");
  shared.runScript("build-native.mjs");
  shared.runScript("verify-native.cjs");
  shared.runScript("build-steam-worker.mjs");
  shared.run(
    process.execPath,
    [
      require.resolve("@tauri-apps/cli/tauri.js"),
      "build",
      "--no-bundle",
      "--config",
      "native/crates/whmm-tauri/tauri.conf.json",
    ],
    "tauri build",
  );
  shared.run("cargo", ["build", "--release", "-p", "whmm-launcher"], "launcher", { cwd: path.join(root, "native") });

  const work = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-package-tauri-"));
  try {
    const stage = path.join(work, "stage");
    const { buildHeadlessBundle, stageWhmmNative } = require("./package-cli.cjs");
    const headless = path.join(stage, "resources", "headless");
    const headlessInputs = await buildHeadlessBundle(headless, { mcp: true });
    await stageWhmmNative(headless);

    const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "native/target", "release");
    copyInto(stage, path.join(target, "wh3mm-launcher"), "wh3mm", 0o755);
    copyInto(stage, path.join(target, "wh3mm"), "wh3mm-app", 0o755);
    for (const file of runtimeFiles("linux", "x64")) {
      shared.requireInput(file.source);
      copyInto(
        stage,
        path.join(root, file.source),
        file.target,
        file.target === "resources/whmm-steam" ? 0o755 : 0o644,
      );
    }
    for (const name of SCHEMA_FILES) copyInto(stage, path.join(root, "schema", name), `schema/${name}`);
    copyInto(stage, path.join(root, "LICENSE"), "LICENSE");
    put(stage, "whmm-cli", CLI_SCRIPT, 0o755);
    const unpacked = path.join(work, "node");
    fs.mkdirSync(unpacked);
    const inArchive = [`${NODE_ARCHIVE.name}/bin/node`, `${NODE_ARCHIVE.name}/LICENSE`];
    capture("tar", ["-xJf", archive, "-C", unpacked, ...inArchive]);
    copyInto(stage, path.join(unpacked, inArchive[0]), "node", 0o755);
    copyInto(stage, path.join(unpacked, inArchive[1]), "licenses/Node.js-LICENSE.txt");

    const rendererInputs = JSON.parse(fs.readFileSync(path.join(root, "dist-tauri", "renderer-inputs.json"), "utf8"));
    // `cargo metadata --offline` wants every locked crate of every platform, which a Linux build does not download.
    shared.run("cargo", ["fetch", "--locked"], "cargo fetch", { cwd: path.join(root, "native") });
    const notices = thirdPartyNotices([...rendererInputs, ...headlessInputs], "linux");
    put(stage, "licenses/THIRD-PARTY-NOTICES.txt", notices.text);

    const { bundled, host } = stageSystemFiles(stage, work);
    const licences = libraryNotices(bundled, host);
    for (const [name, content] of licences) put(stage, name, content);

    const expected = [...fixedManifest(), ...iconFiles().keys(), ...licences.keys()].sort();
    put(stage, FILE_LIST, `${expected.join("\n")}\n`);
    checkStage(stage, version, expected);

    const outputDirectory = path.join(root, "out", "make", "zip", "linux", "x64");
    fs.mkdirSync(outputDirectory, { recursive: true });
    const output = path.join(outputDirectory, `wh3mm-linux-x64-${version}.zip`);
    const partial = path.join(outputDirectory, `wh3mm-linux-x64-${version}.partial.zip`);
    fs.rmSync(output, { force: true });
    writeZip(partial, stage, expected);
    await shared.verifyZip(partial, stage, expected);
    await checkModes(partial);
    fs.renameSync(partial, output);
    const unpackedSize = shared.listFiles(stage).reduce((sum, file) => sum + file.size, 0);
    console.log(
      `[package:tauri] ${output}\n[package:tauri] ${expected.length} files, zip ${fs.statSync(output).size} bytes, unpacked ${unpackedSize} bytes, SHA-256 ${shared.sha256(output)}`,
    );
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

module.exports = {
  main,
  fixedManifest,
  writeZip,
  checkModes,
  checkWindowsInputs,
  relocateWebKit,
  neededGlibc,
  aboveFloor,
  HOST_LIBRARIES,
  BUNDLED_LIBRARIES,
  EXECUTABLES,
  WEBKIT_FOLDER,
  WEBKIT_RELOCATED,
  CLI_SCRIPT,
};
