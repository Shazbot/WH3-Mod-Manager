"use strict";

/**
 * `licenses/THIRD-PARTY-NOTICES.txt` of the Tauri package: the Rust crates linked into the shipped programs (from
 * `cargo metadata`), the npm packages bundled into the renderer and headless bundles, and ONNX Runtime. Everything is
 * read from what is installed; nothing is downloaded. A component without a licence text stops the build unless
 * `REVIEWED` names it.
 */
const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const root = path.resolve(__dirname, "..");

/** The programs of the zip that are built from Rust. */
const SHIPPED_CRATES = ["whmm-tauri", "whmm-node", "whmm-steam"];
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
    note: "onnxruntime.dll comes from the onnxruntime-node npm package, which has no licence file.",
    text: MIT_TEXT("Microsoft Corporation"),
  },
  "other:Microsoft Edge WebView2 Bootstrapper": {
    note: "resources/MicrosoftEdgeWebview2Setup.exe, installs the Microsoft Edge WebView2 Runtime the app needs.",
    text:
      "Copyright (c) Microsoft Corporation. Distributed unmodified. The Microsoft Edge WebView2 Runtime is licensed\n" +
      "under Microsoft's terms: https://developer.microsoft.com/microsoft-edge/api/eula/webview2\n" +
      "The Runtime includes Microsoft Defender SmartScreen, which collects information and sends it to Microsoft, see\n" +
      "https://aka.ms/privacy",
  },
  "crate:alloc-stdlib": sameTextAs("crate:alloc-no-stdlib"),
  "crate:clipboard-win": sameTextAs("crate:error-code"),
  "crate:full_moon": sameTextAs("crate:cssparser"),
  "crate:dlopen2": mit("Szymon Wieloch, Ahmed Masud, OpenByte"),
  "crate:libappindicator-sys": mit("Tauri Programme within The Commons Conservancy"),
  "crate:selectors": sameTextAs("crate:cssparser"),
  "crate:fxhash": mit("cbreeden"),
  "crate:mac": mit("Jonathan Reem"),
  "crate:napi": mit("Nathan Sobo, Yinan Long"),
  "crate:napi-sys": mit("LongYinan"),
  "crate:specta": mit("Oscar Beaumont"),
  "crate:specta-serde": mit("Oscar Beaumont"),
  "crate:specta-typescript": mit("Oscar Beaumont"),
  "crate:specta-util": mit("Oscar Beaumont"),
  "crate:steamworks-sys": mit("Thinkofname", "The Steamworks SDK it links to has Valve's own terms."),
  "crate:webview2-com": mit("the webview2-rs authors (github.com/wravery/webview2-rs)"),
  "crate:webview2-com-sys": mit(
    "the webview2-rs authors (github.com/wravery/webview2-rs)",
    "The WebView2 loader it links has Microsoft's own terms.",
  ),
  "npm:@headless-tree/core": mit("Lukas Bach"),
  "npm:@headless-tree/react": mit("Lukas Bach"),
  "npm:@uiw/codemirror-extensions-basic-setup": mit("kenny wong"),
  "npm:@uiw/codemirror-theme-vscode": mit("kenny wong"),
  "npm:@uiw/codemirror-themes": mit("kenny wong"),
  "npm:@uiw/react-codemirror": mit("kenny wong"),
  "npm:flowbite-react": mit("the flowbite-react authors"),
  "npm:binary-search": { note: `${NO_FILE} CC0-1.0 places it in the public domain.` },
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
  return { kind: "other", name: "ONNX Runtime", version: pkg.version, licence: "MIT", texts: [] };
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
    const entry = reviewed[`${component.kind}:${component.name}`];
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
    const kind = { crate: "Rust crate", npm: "npm package", other: "library" }[component.kind];
    lines.push(
      `${component.name} ${component.version} (${kind})`,
      `  licence: ${component.licence || "not declared"}`,
      `  text: ${numbers.join(" ") || "none in the published package"}`,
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
    "Node.js and LuaSocket have their licences in their own files.",
    "",
    ...lines,
    ...texts.flatMap((text, index) => [`${"=".repeat(20)} [${index + 1}] ${"=".repeat(20)}`, "", text, ""]),
  ].join("\n");
}

/** `inputs`: the files the renderer and headless bundles were made from. Returns the text and the unusual licences. */
function thirdPartyNotices(inputs, platform = "win32") {
  const styles = stylePackages().map((name) => path.join(root, "node_modules", name, "package.json"));
  const components = [
    ...crateComponents(cargoMetadata(platform)),
    ...npmComponents([...inputs, ...styles]),
    onnxRuntimeComponent(),
    ...(platform === "win32" ? [webview2Component()] : []),
  ];
  const unusual = components
    .filter((component) => !isAllowed(component.licence))
    .map((component) => `${component.kind}:${component.name} ${component.version}: ${component.licence || "none"}`);
  return { text: render(components), components, unusual: [...new Set(unusual)].sort() };
}

module.exports = { thirdPartyNotices, render, isAllowed, linkedCrates, packageFolder, stylePackages, REVIEWED };
