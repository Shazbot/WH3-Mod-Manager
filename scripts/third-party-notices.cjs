"use strict";

/**
 * `licenses/THIRD-PARTY-NOTICES.txt` of the Tauri package: the Rust crates linked into the shipped programs (from
 * `cargo metadata`), the npm packages bundled into the renderer, the icon sets of react-icons, ONNX Runtime and the
 * Valve and Microsoft files. Everything is read from what is installed and from `scripts/licences`; nothing is
 * downloaded. A component without a licence text stops the build unless `REVIEWED` names it.
 */
const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const root = path.resolve(__dirname, "..");

/** The programs of the zip that are built from Rust. */
const SHIPPED_CRATES = ["whmm-tauri", "whmm-cli", "whmm-steam"];
const TARGETS = { win32: "x86_64-pc-windows-msvc", linux: "x86_64-unknown-linux-gnu" };

const LICENCE_FILE = /^(licen[cs]es?|copying|copyright|notice|unlicense)([-._].*)?$/i;
const ALLOWED = /^(MIT(-0)?|Apache-2\.0|0BSD|BSD-[1-4]-Clause|ISC|Zlib|Unicode-(3\.0|DFS-2016)|CC0-1\.0|MPL-2\.0)$/;

const MIT_TEXT = (holder) => `MIT License

Copyright (c) ${holder}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
`;

const licenceText = (name) => fs.readFileSync(path.join(__dirname, "licences", name), "utf8");

const CC_BY = "Creative Commons Attribution 4.0, https://creativecommons.org/licenses/by/4.0/";
const FONT_AWESOME = {
  name: "Font Awesome Free",
  by: "Fonticons, Inc., https://fontawesome.com",
  licence: CC_BY,
  file: "cc-by-4.0.txt",
};
/** The icon sets the app uses from react-icons, by import folder: that package only names their licences. */
const ICON_SETS = {
  bs: { name: "Bootstrap Icons", by: "The Bootstrap Authors", licence: "MIT", file: "bs.txt" },
  fa: { ...FONT_AWESOME, name: "Font Awesome Free 5" },
  fa6: { ...FONT_AWESOME, name: "Font Awesome Free 6" },
  fi: { name: "Feather", by: "Cole Bemis", licence: "MIT", file: "fi.txt" },
  gi: {
    name: "Game Icons",
    by: "Lorc and Delapouite, https://game-icons.net",
    licence: "Creative Commons Attribution 3.0, https://creativecommons.org/licenses/by/3.0/",
  },
  go: { name: "Octicons", by: "GitHub Inc.", licence: "MIT", file: "go.txt" },
  hi: { name: "Heroicons", by: "Refactoring UI Inc.", licence: "MIT", file: "hi.txt" },
  io: { name: "Ionicons 4", by: "Ionic", licence: "MIT", file: "io.txt" },
  io5: { name: "Ionicons 5", by: "Ionic", licence: "MIT", file: "io.txt" },
  lu: { name: "Lucide", by: "Lucide Icons and Contributors", licence: "ISC", file: "lu.txt" },
  md: { name: "Material Design icons", by: "Google", licence: "Apache-2.0", file: "md.txt" },
  pi: { name: "Phosphor Icons", by: "Phosphor Icons", licence: "MIT", file: "pi.txt" },
  tb: { name: "Tabler Icons", by: "Paweł Kuna", licence: "MIT", file: "tb.txt" },
  vsc: { name: "VS Code Codicons", by: "Microsoft Corporation", licence: CC_BY, file: "cc-by-4.0.txt" },
};
/** Game Icons asks for the author of each icon; the folder of the icon in github.com/game-icons/icons names it. */
const GAME_ICON_AUTHORS = {
  GiCastle: "Delapouite",
  GiClassicalKnowledge: "Delapouite",
  GiCrossedSwords: "Lorc",
  GiSettingsKnobs: "Delapouite",
  GiSwapBag: "Lorc",
};

const NO_FILE = "The published package has no licence file.";
/** A package that declares MIT (alone or as a choice): the standard text, naming its declared authors. */
const mit = (holder, note = "") => ({
  note: `${NO_FILE} Standard MIT text, naming the package's declared authors.${note && ` ${note}`}`,
  text: MIT_TEXT(holder),
});
/** A package under a licence whose text is the same as in another shipped component. */
const sameTextAs = (component) => ({
  note: `${NO_FILE} The licence text is the one shipped with ${component}.`,
  component,
});

/**
 * Components whose installed package has no licence file, checked by hand. Keys are `kind:name`. `text` is included
 * when given, `component` borrows another component's texts, and without either the notices say there is none.
 */
const REVIEWED = {
  "other:ONNX Runtime": {
    note: "onnxruntime.dll (Linux: libonnxruntime.so.1) comes from the onnxruntime-node npm package, which has no licence file. Second text: the notices of what it contains.",
  },
  "other:Microsoft Edge WebView2 Bootstrapper": {
    note: "resources/MicrosoftEdgeWebview2Setup.exe, installs the Microsoft Edge WebView2 Runtime the app needs.",
    text:
      "Copyright (c) Microsoft Corporation. Distributed unmodified. The Microsoft Edge WebView2 Runtime is licensed\n" +
      "under Microsoft's terms, which apply to everyone who installs or uses it:\n" +
      "https://developer.microsoft.com/microsoft-edge/api/eula/webview2\n" +
      "The Runtime includes Microsoft Defender SmartScreen, which collects information and sends it to Microsoft, see\n" +
      "https://aka.ms/privacy and\n" +
      "https://learn.microsoft.com/en-us/microsoft-edge/privacy-whitepaper#smartscreen",
  },
  "other:Steamworks SDK Redistributables": {
    note: "resources/steam_api64.dll (Windows) or resources/libsteam_api.so (Linux).",
    text:
      "Copyright (c) Valve Corporation. All rights reserved. Not open source: distributed unmodified, in object code\n" +
      "form, under section 1.1(b) of the Valve Corporation Steamworks SDK Access Agreement:\n" +
      "https://partner.steamgames.com/documentation/sdk_access_agreement\n" +
      "Steam and Steamworks are trademarks of Valve Corporation. WH3 Mod Manager is not affiliated with or endorsed by\n" +
      "Valve.",
  },
  "crate:alloc-stdlib": sameTextAs("crate:alloc-no-stdlib"),
  "crate:clipboard-win": sameTextAs("crate:error-code"),
  "crate:full_moon": sameTextAs("crate:cssparser"),
  "crate:dlopen2": mit("Szymon Wieloch, Ahmed Masud, OpenByte"),
  "crate:libappindicator-sys": mit("Tauri Programme within The Commons Conservancy"),
  "crate:selectors": sameTextAs("crate:cssparser"),
  "crate:fxhash": mit("cbreeden"),
  "crate:mac": mit("Jonathan Reem"),
  "crate:mimalloc": sameTextAs("crate:libmimalloc-sys"),
  "crate:specta": mit("Oscar Beaumont"),
  "crate:specta-serde": mit("Oscar Beaumont"),
  "crate:specta-typescript": mit("Oscar Beaumont"),
  "crate:specta-util": mit("Oscar Beaumont"),
  "crate:steamworks-sys": mit("Thinkofname", "The Steamworks SDK it links to has Valve's own terms."),
  "crate:webview2-com": mit("the webview2-rs authors (github.com/wravery/webview2-rs)"),
  "crate:webview2-com-sys": mit("the webview2-rs authors (github.com/wravery/webview2-rs)"),
  "npm:@headless-tree/core": mit("Lukas Bach"),
  "npm:@headless-tree/react": mit("Lukas Bach"),
  "npm:@uiw/codemirror-extensions-basic-setup": mit("kenny wong"),
  "npm:@uiw/codemirror-theme-vscode": mit("kenny wong"),
  "npm:@uiw/codemirror-themes": mit("kenny wong"),
  "npm:@uiw/react-codemirror": mit("kenny wong"),
  "npm:flowbite-react": mit("the flowbite-react authors"),
};

function fail(message) {
  throw new Error(`[third-party notices] ${message}`);
}

/** Whether one of the alternatives of an SPDX expression consists of allowed licences only. */
function isAllowed(expression) {
  if (!expression) return false;
  const tokens = expression
    .replace(/\//g, " OR ")
    .replace(/\s+WITH\s+[\w.-]+/g, "")
    .match(/\(|\)|[^\s()]+/g);
  let index = 0;
  const either = () => {
    let value = both();
    while (tokens[index] === "OR") {
      index += 1;
      const next = both();
      value ||= next;
    }
    return value;
  };
  const both = () => {
    let value = one();
    while (tokens[index] === "AND") {
      index += 1;
      const next = one();
      value = value && next;
    }
    return value;
  };
  const one = () => {
    const token = tokens[index++];
    if (token !== "(") return ALLOWED.test(token);
    const value = either();
    index += 1;
    return value;
  };
  return either();
}

const readText = (file) =>
  fs
    .readFileSync(file, "utf8")
    .replace(/^\uFEFF/, "")
    .replace(/\r\n?/g, "\n")
    .trim();

/** The licence files of a package folder; `nested` also looks one folder down (C sources vendored by `-sys` crates). */
function licenceFiles(directory, { nested = false } = {}) {
  const found = [];
  const look = (folder, depth) => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const file = path.join(folder, entry.name);
      if (entry.isFile() && LICENCE_FILE.test(entry.name) && !/\.(rs|js|ts|json)$/i.test(entry.name)) found.push(file);
      else if (entry.isDirectory() && /^licen[cs]es?$/i.test(entry.name)) look(file, 1);
      else if (entry.isDirectory() && depth === 0 && nested) look(file, 1);
    }
  };
  look(directory, 0);
  return found.sort();
}

/** The crates linked into the shipped programs: normal dependencies for Windows x64, without procedural macros. */
function linkedCrates(metadata, roots = SHIPPED_CRATES) {
  const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const isMacro = (pkg) =>
    pkg.targets.every((target) => target.kind.includes("proc-macro") || target.kind[0] === "custom-build");
  const queue = roots.map((name) => {
    const pkg = metadata.packages.find((candidate) => candidate.name === name);
    if (!pkg) fail(`cargo metadata does not list ${name}`);
    return pkg.id;
  });
  const seen = new Set(queue);
  while (queue.length > 0) {
    for (const dependency of nodes.get(queue.pop()).deps) {
      if (seen.has(dependency.pkg) || !dependency.dep_kinds.some((kind) => kind.kind === null)) continue;
      if (isMacro(packages.get(dependency.pkg))) continue;
      seen.add(dependency.pkg);
      queue.push(dependency.pkg);
    }
  }
  const members = new Set(metadata.workspace_members);
  return [...seen].filter((id) => !members.has(id)).map((id) => packages.get(id));
}

function cargoMetadata(platform) {
  const result = spawnSync(
    "cargo",
    ["metadata", "--format-version", "1", "--offline", "--locked", "--filter-platform", TARGETS[platform]],
    { cwd: path.join(root, "native"), encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true },
  );
  if (result.status !== 0) fail(`cargo metadata failed: ${result.error?.message ?? result.stderr}`);
  return JSON.parse(result.stdout);
}

function crateComponents(metadata) {
  return linkedCrates(metadata).map((pkg) => {
    const directory = path.dirname(pkg.manifest_path);
    const files = licenceFiles(directory, { nested: Boolean(pkg.links) });
    if (pkg.license_file) files.push(path.resolve(directory, pkg.license_file));
    return {
      kind: "crate",
      name: pkg.name,
      version: pkg.version,
      licence: pkg.license ?? (pkg.license_file ? `see ${pkg.license_file}` : ""),
      texts: [...new Set(files)].map(readText),
    };
  });
}

/** The package folder of a bundled file (`.../node_modules/<name>` or `.../node_modules/@scope/<name>`). */
function packageFolder(file) {
  const parts = path.resolve(root, file).split(/[\\/]/);
  const at = parts.lastIndexOf("node_modules");
  if (at < 0) return;
  return parts.slice(0, at + (parts[at + 1].startsWith("@") ? 3 : 2)).join(path.sep);
}

/** Packages that style sheets pull in through Tailwind's `@import` and `@plugin`; they are not bundler modules. */
function stylePackages(sourceFolder = path.join(root, "src")) {
  const names = new Set();
  for (const file of fs.readdirSync(sourceFolder, { recursive: true })) {
    if (!String(file).endsWith(".css")) continue;
    const css = fs.readFileSync(path.join(sourceFolder, String(file)), "utf8");
    for (const [, name] of css.matchAll(/@(?:import|plugin)\s+["']((?:@[\w.-]+\/)?[a-z][\w.-]*)/g)) names.add(name);
  }
  return [...names];
}

function npmComponents(inputs) {
  const folders = new Set(inputs.map(packageFolder).filter(Boolean));
  return [...folders].map((folder) => {
    const pkg = JSON.parse(fs.readFileSync(path.join(folder, "package.json"), "utf8"));
    const licence = pkg.license?.type ?? pkg.license ?? pkg.licenses?.map((item) => item.type).join(" OR ") ?? "";
    return { kind: "npm", name: pkg.name, version: pkg.version, licence, texts: licenceFiles(folder).map(readText) };
  });
}

function onnxRuntimeComponent() {
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "node_modules", "onnxruntime-node", "package.json"), "utf8"));
  const thirdParty = `onnxruntime-${pkg.version}-third-party.txt`;
  if (!fs.existsSync(path.join(__dirname, "licences", thirdParty))) {
    fail(`scripts/licences/${thirdParty} is missing: save ThirdPartyNotices.txt of onnxruntime v${pkg.version} there`);
  }
  return {
    kind: "other",
    name: "ONNX Runtime",
    version: pkg.version,
    licence: "MIT",
    texts: [MIT_TEXT("Microsoft Corporation").trim(), licenceText(thirdParty).replace(/\r\n?/g, "\n").trim()],
  };
}

function steamworksComponent() {
  return {
    kind: "other",
    name: "Steamworks SDK Redistributables",
    version: "",
    licence: "Valve Corporation Steamworks SDK Access Agreement",
    texts: [],
  };
}

/** The static loader library that `webview2-com-sys` links into the Windows app. */
function webview2LoaderComponent() {
  return {
    kind: "other",
    name: "Microsoft Edge WebView2 Loader",
    version: "",
    licence: "BSD-3-Clause",
    texts: [licenceText("webview2-loader.txt").replace(/\r\n?/g, "\n").trim()],
  };
}

/** The icon sets among the bundled files; a set nobody looked at stops the build. */
function iconComponents(inputs) {
  const folders = new Set(inputs.map((file) => /[\\/]react-icons[\\/](\w+)[\\/]index\.m?js$/.exec(file)?.[1]));
  return [...folders]
    .filter((folder) => folder && folder !== "lib")
    .map((folder) => {
      const set = ICON_SETS[folder] ?? fail(`react-icons/${folder} is not in ICON_SETS: add its author and licence`);
      const authors = Object.entries(GAME_ICON_AUTHORS).map(([icon, author]) => `${icon.slice(2)} by ${author}`);
      return {
        kind: "icons",
        name: set.name,
        version: "",
        licence: set.licence,
        texts: set.file ? [licenceText(`icons/${set.file}`).replace(/\r\n?/g, "\n").trim()] : [],
        note:
          `Icons by ${set.by}. Converted to JavaScript by react-icons; the app sets their size and colour.` +
          (folder === "gi" ? ` Icons made by their authors: ${authors.join(", ")}.` : ""),
      };
    });
}

/** Shipped unmodified in `resources`; its licence asks for the SmartScreen notice (section 9). */
function webview2Component() {
  return {
    kind: "other",
    name: "Microsoft Edge WebView2 Bootstrapper",
    version: "Evergreen",
    licence: "Microsoft Software License Terms",
    texts: [],
  };
}

/** The decompressor built into the `whmm.load.unpacking` launch patch (`tools/nativePatchPackages/zstd`). */
function zstdComponent() {
  return {
    kind: "other",
    name: "zstd (decompressor of the Optimize game launch patch)",
    version: "1.5.6",
    licence: "BSD-3-Clause",
    texts: [readText(path.join(root, "tools", "nativePatchPackages", "zstd", "LICENSE"))],
  };
}

/** The allocator in `tools/mimalloc/WHMMMimalloc.dll`. */
function mimallocComponent() {
  return {
    kind: "other",
    name: "mimalloc",
    version: "3.6.1",
    licence: "MIT",
    texts: [readText(path.join(root, "tools", "mimalloc", "MIMALLOC-LICENSE"))],
  };
}

/** The notices file. Fails, naming them, for components without a licence text that are not reviewed. */
function render(components, reviewed = REVIEWED) {
  const unique = new Map();
  for (const component of components) unique.set(`${component.kind}:${component.name} ${component.version}`, component);
  const sorted = [...unique.values()].sort((a, b) =>
    `${a.kind} ${a.name} ${a.version}`.localeCompare(`${b.kind} ${b.name} ${b.version}`, "en"),
  );
  const texts = [];
  const lines = [];
  const missing = [];
  for (const component of sorted) {
    const entry = reviewed[`${component.kind}:${component.name}`] ?? (component.note ? component : undefined);
    let own = component.texts;
    if (own.length === 0 && entry?.text) own = [entry.text.trim()];
    if (own.length === 0 && entry?.component) {
      own = sorted.find((other) => `${other.kind}:${other.name}` === entry.component && other.texts.length > 0)?.texts;
      if (!own) fail(`${component.kind}:${component.name} borrows the text of ${entry.component}, which has none`);
    }
    if (own.length === 0 && !entry) {
      missing.push(`${component.kind}:${component.name} ${component.version} (${component.licence || "no licence"})`);
      continue;
    }
    const numbers = own.map((text) => {
      if (!texts.includes(text)) texts.push(text);
      return `[${texts.indexOf(text) + 1}]`;
    });
    const kind = { crate: "Rust crate", npm: "npm package", icons: "icon set", other: "library" }[component.kind];
    lines.push(
      `${[component.name, component.version].filter(Boolean).join(" ")} (${kind})`,
      `  licence: ${component.licence || "not declared"}`,
      `  text: ${numbers.join(" ") || (component.kind === "icons" ? "at the licence's address" : "none in the published package")}`,
      ...(entry?.note ? [`  note: ${entry.note}`] : []),
      "",
    );
  }
  if (missing.length > 0) {
    fail(`no licence text and no reviewed entry for:\n  ${missing.join("\n  ")}`);
  }
  return [
    "Third-party software in WH3 Mod Manager",
    "",
    "Each component names the licence texts that belong to it by number; the texts follow the list.",
    "LuaSocket has its licence in its own file, and resources/WH3AssetHost/THIRD-PARTY-NOTICES.txt covers WH3AssetHost.exe.",
    "The source code of a Rust crate is at https://crates.io/crates/<name>/<version>, that of an npm package at",
    "https://www.npmjs.com/package/<name>/v/<version>. Crates under MPL-2.0 are used unmodified.",
    "",
    ...lines,
    ...texts.flatMap((text, index) => [`${"=".repeat(20)} [${index + 1}] ${"=".repeat(20)}`, "", text, ""]),
  ].join("\n");
}

/** `inputs`: the files the renderer bundle was made from. Returns the text and the unusual licences. */
function thirdPartyNotices(inputs, platform = "win32") {
  const styles = stylePackages().map((name) => path.join(root, "node_modules", name, "package.json"));
  const components = [
    ...crateComponents(cargoMetadata(platform)),
    ...npmComponents([...inputs, ...styles]),
    ...iconComponents(inputs),
    onnxRuntimeComponent(),
    steamworksComponent(),
    zstdComponent(),
    mimallocComponent(),
    ...(platform === "win32" ? [webview2Component(), webview2LoaderComponent()] : []),
  ];
  const unusual = components
    .filter((component) => !isAllowed(component.licence))
    .map((component) => `${component.kind}:${component.name} ${component.version}: ${component.licence || "none"}`);
  return { text: render(components), components, unusual: [...new Set(unusual)].sort() };
}

module.exports = {
  thirdPartyNotices,
  render,
  isAllowed,
  linkedCrates,
  packageFolder,
  stylePackages,
  iconComponents,
  REVIEWED,
  ICON_SETS,
  GAME_ICON_AUTHORS,
};
