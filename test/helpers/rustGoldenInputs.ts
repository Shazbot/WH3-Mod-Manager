// The inputs the Rust golden tests (native/crates/whmm-backend/src/*golden*_tests.rs) replay: the worlds the helpers here
// build and the requests the TypeScript layer makes of them, frozen under test/fixtures/goldenInputs/<group>. A run of
// the Vitest file checks that the frozen copy still equals what the helpers build; WHMM_UPDATE_RUST_INPUTS=1 rewrites
// it. Goes away together with the helpers; the fixtures stay.
import * as fs from "node:fs";
import * as path from "node:path";
import { expect } from "vitest";

const FIXTURES = path.resolve(__dirname, "../fixtures/goldenInputs");

const filesBelow = (directory: string, prefix = ""): string[] => {
  if (!fs.existsSync(directory)) return [];
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const relative = prefix + entry.name;
    return entry.isDirectory() ? filesBelow(path.join(directory, entry.name), `${relative}/`) : [relative];
  });
};

/** `JSON.stringify` with every path under `root` spelled `ROOT/...`. */
const portable = (value: unknown, root: string) =>
  JSON.stringify(value, (_key, item) =>
    // modification times are the replay's: it sets those of its own copy
    _key === "lastChangedLocal" ? 0 : typeof item === "string" && item.includes(root) ? item.split(root).join("ROOT").replace(/\\/g, "/") : item,
  );

/** `files` are the world, by the path they have in the group folder. */
export const freezeRustFiles = (group: string, files: Record<string, Uint8Array>, inputs: unknown, root: string) => {
  const target = path.join(FIXTURES, group);
  const json = portable(inputs, root) + "\n";
  if (process.env.WHMM_UPDATE_RUST_INPUTS === "1") {
    fs.rmSync(target, { recursive: true, force: true });
    for (const [name, bytes] of Object.entries({ ...files, "inputs.json": Buffer.from(json) })) {
      fs.mkdirSync(path.dirname(path.join(target, name)), { recursive: true });
      fs.writeFileSync(path.join(target, name), bytes);
    }
    return;
  }
  expect(filesBelow(target).sort(), `${group}: frozen files`).toEqual([...Object.keys(files), "inputs.json"].sort());
  for (const [name, bytes] of Object.entries(files))
    expect(fs.readFileSync(path.join(target, name)).equals(Buffer.from(bytes)), `${group}/${name}`).toBe(true);
  expect(fs.readFileSync(path.join(target, "inputs.json"), "utf8"), `${group}/inputs.json`).toBe(json);
};

/** `freezeRustFiles` of everything under the folders `directories` of `root`. */
export const freezeRustWorld = (
  group: string,
  root: string,
  directories: string[],
  inputs: unknown,
  /** Files frozen differently from the built ones; `undefined` leaves one out. */
  replaced: Record<string, Uint8Array | undefined> = {},
) => {
  const files: Record<string, Uint8Array> = {};
  for (const directory of directories) {
    const names = filesBelow(path.join(root, directory));
    expect(names.length, `${group}: nothing under ${directory}`).toBeGreaterThan(0);
    for (const name of names) files[directory ? `${directory}/${name}` : name] = fs.readFileSync(path.join(root, directory, name));
  }
  for (const [name, bytes] of Object.entries(replaced)) {
    if (bytes) files[name] = bytes;
    else delete files[name];
  }
  freezeRustFiles(group, files, inputs, root);
};
