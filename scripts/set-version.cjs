#!/usr/bin/env node
/**
 * Sets the app version everywhere it is written: `yarn set-version 3.2.0`, or `major`, `minor` or `patch` to raise the
 * one in `package.json`. It only edits files: committing, tagging and pushing stay manual (docs/NATIVE.md, "Release
 * checklist").
 */
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const PARTS = ["major", "minor", "patch"];

/** Replaces the version that `pattern` captures between its first and last group; `pattern` must match. */
function replaceVersion(text, pattern, version, file) {
  let count = 0;
  const result = text.replace(pattern, (_match, before, after) => {
    count += 1;
    return `${before}${version}${after}`;
  });
  if (count === 0) throw new Error(`[set-version] no version found in ${file}`);
  return result;
}

/** The lockfile entries of the workspace's own crates: the only ones without a `source`. */
function setLockVersion(text, version, file) {
  let count = 0;
  const result = text
    .split(/(?=^\[\[package\]\]\r?$)/m)
    .map((entry) => {
      if (!/^name = "whmm-/m.test(entry) || /^source = /m.test(entry)) return entry;
      count += 1;
      return replaceVersion(entry, /^(version = ")[^"]+(")/m, version, file);
    })
    .join("");
  if (count === 0) throw new Error(`[set-version] no workspace crates found in ${file}`);
  return result;
}

const FILES = {
  "package.json": (text, version, file) => replaceVersion(text, /^( {2}"version": ")[^"]+(")/m, version, file),
  "native/Cargo.toml": (text, version, file) =>
    replaceVersion(text, /^(\[workspace\.package\][^[]*?^version\s*=\s*")[^"]+(")/m, version, file),
  "native/Cargo.lock": setLockVersion,
  // The version the MCP server reports about itself. Other versions in the file come from fixed test replies.
  "test/fixtures/headlessParity/golden/mcp.json": (text, version, file) =>
    replaceVersion(text, /("name":"wh3mm-pack-tools","version":")[^"]+(")/g, version, file),
};

function nextVersion(current, requested) {
  if (/^(0|[1-9]\d*)(\.(0|[1-9]\d*)){2}$/.test(requested ?? "")) return requested;
  const part = PARTS.indexOf(requested);
  if (part < 0) throw new Error("usage: yarn set-version <MAJOR.MINOR.PATCH | major | minor | patch>");
  return current
    .split(".")
    .map((number, index) => (index < part ? number : index === part ? Number(number) + 1 : 0))
    .join(".");
}

/** Writes nothing unless every file could be updated. Returns the version and the files that changed. */
function setVersion(requested, projectRoot = root) {
  const read = (file) => fs.readFileSync(path.join(projectRoot, file), "utf8");
  const version = nextVersion(JSON.parse(read("package.json")).version, requested);
  const changed = Object.entries(FILES)
    .map(([file, update]) => ({ file, before: read(file), update }))
    .map(({ file, before, update }) => ({ file, before, after: update(before, version, file) }))
    .filter(({ before, after }) => before !== after);
  for (const { file, after } of changed) fs.writeFileSync(path.join(projectRoot, file), after);
  return { version, changed: changed.map(({ file }) => file) };
}

if (require.main === module) {
  try {
    const { version, changed } = setVersion(process.argv[2]);
    console.log(
      changed.length > 0 ? `${version}: updated ${changed.join(", ")}` : `${version}: already set everywhere`,
    );
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

module.exports = { nextVersion, setVersion };
