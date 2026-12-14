import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as nodePath from "node:path";

// Shared pieces of the S24-0 freeze. Fixtures under test/fixtures/s24*Golden.json are produced by the
// TypeScript implementation and replayed by both the Vitest files and (S24-1) the Rust tests.
// Regenerate with S24_REGEN=1 (writes the JSON instead of comparing).

import { materialize, type ContentSpec } from "./content";

export { materialize, type ContentSpec };

export interface TreeFile {
  /** Forward-slash path relative to the tree root. */
  path: string;
  content: ContentSpec;
  /** Applied with utimes when present. */
  mtimeMs?: number;
}

export interface TreeSpec {
  files: TreeFile[];
  /** Forward-slash directories to create even when empty. */
  dirs?: string[];
}

export const makeTempRoot = (prefix: string) => fs.mkdtempSync(nodePath.join(os.tmpdir(), `${prefix}-`));
export const removeTempRoot = (root: string) => fs.rmSync(root, { recursive: true, force: true });

export const writeTree = (root: string, tree: TreeSpec) => {
  for (const dir of tree.dirs ?? []) fs.mkdirSync(nodePath.join(root, ...dir.split("/")), { recursive: true });
  for (const file of tree.files) {
    const target = nodePath.join(root, ...file.path.split("/"));
    fs.mkdirSync(nodePath.dirname(target), { recursive: true });
    fs.writeFileSync(target, materialize(file.content));
    if (file.mtimeMs !== undefined) fs.utimesSync(target, new Date(file.mtimeMs), new Date(file.mtimeMs));
  }
};

/** Replace the temp root in text with $ROOT and make separators forward slashes. */
export const normalizeRoot = (value: string, root: string) => value.split(root).join("$ROOT").replace(/\\/g, "/");

/**
 * Like normalizeRoot, but only touches the path that starts at the temp root (up to whitespace or a quote), so
 * pack paths with backslashes elsewhere in the same message stay verbatim.
 */
export const normalizeRootPaths = (value: string, root: string) =>
  value.replace(new RegExp(`${root.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}[^\\s'"]*`, "g"), (match) =>
    match.replace(root, "$ROOT").replace(/\\/g, "/"),
  );

/** Run `body` with process.env.TZ set (Node re-reads it on assignment), then restore it. */
export const withTimeZone = async <T>(tz: string, body: () => Promise<T> | T): Promise<T> => {
  const previous = process.env["TZ"];
  process.env["TZ"] = tz;
  try {
    return await body();
  } finally {
    if (previous === undefined) delete process.env["TZ"];
    else process.env["TZ"] = previous;
  }
};

export const sha256 = (data: Uint8Array) => crypto.createHash("sha256").update(data).digest("hex");

const FIXTURE_DIR = nodePath.join(__dirname, "..", "..", "fixtures");
export const fixturePath = (name: string) => nodePath.join(FIXTURE_DIR, name);

/** With S24_REGEN=1 write the built fixture and return it; otherwise return the stored one. */
export const loadOrRegenerate = <T>(name: string, built: T, stored: unknown): unknown => {
  if (process.env["S24_REGEN"] === "1") {
    fs.writeFileSync(fixturePath(name), `${JSON.stringify(built, null, 2)}\n`);
    return built;
  }
  return stored;
};
