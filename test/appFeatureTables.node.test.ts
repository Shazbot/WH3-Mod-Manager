import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { ANCILLARIES_TABLE_NAMES } from "../src/backend/ancillaries";
import { SKILLS_TABLE_NAMES } from "../src/backend/skills";
import { TECH_TABLE_NAMES } from "../src/backend/tech";
import { UNIT_VIEWER_TABLE_NAMES } from "../src/backend/unitViewer";
import { BUILDINGS_TABLES } from "../src/buildingsData/data";
import { getSchemaFileName } from "../src/schema";
import { gameToPackWithDBTablesName, type SupportedGames } from "../src/supportedGames";

// The Rust feature layer (`native/crates/whmm-backend/src/app/feature/tables.rs`, `app/games.rs`) chooses the vanilla packs
// a build reads by these lists and names the schema and db pack of each game. They are copies of the TypeScript tables
// (which the renderer and the headless tools still use): any drift is a build that reads other packs than it should.
const crates = path.resolve(__dirname, "../native/crates");
const read = (file: string) => fs.readFileSync(path.join(crates, file), "utf8");

const rustList = (source: string, name: string): string[] => {
  const match = new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`).exec(source);
  if (!match) throw new Error(`${name} is not in the Rust source`);
  return [...match[1].matchAll(/"([^"]+)"/g)].map((entry) => entry[1]);
};

describe("the Rust feature table lists are the TypeScript ones", () => {
  const tables = read("whmm-backend/src/app/feature/tables.rs");
  it.each([
    ["SKILLS_TABLE_NAMES", SKILLS_TABLE_NAMES],
    ["TECH_TABLE_NAMES", TECH_TABLE_NAMES],
    ["UNIT_VIEWER_TABLE_NAMES", UNIT_VIEWER_TABLE_NAMES],
    ["ANCILLARIES_TABLE_NAMES", ANCILLARIES_TABLE_NAMES],
    ["BUILDINGS_TABLES", BUILDINGS_TABLES],
  ] as const)("%s", (name, typescript) => {
    const rust = rustList(tables, name);
    expect(rust.length).toBeGreaterThan(0);
    expect(rust).toEqual([...typescript]);
  });
});

describe("the Rust game tables are the TypeScript ones", () => {
  const games = Object.keys(gameToPackWithDBTablesName) as SupportedGames[];

  it("names the schema file of every game", () => {
    const source = read("whmm-backend/src/app/games.rs");
    const body = /pub fn schema_file_name[\s\S]*?\n}\n/.exec(source)?.[0] ?? "";
    const rust = Object.fromEntries([...body.matchAll(/"(\w+)" => "([^"]+)"/g)].map((entry) => [entry[1], entry[2]]));
    expect(Object.keys(rust).sort()).toEqual([...games].sort());
    for (const game of games) expect(rust[game], game).toBe(getSchemaFileName(game));
  });

  it("names the pack with the DB tables of every game", () => {
    const source = read("whmm-flows/src/nodes/sources.rs");
    const body = /pub fn base_pack_name[\s\S]*?\n}\n/.exec(source)?.[0] ?? "";
    const rust: Record<string, string> = {};
    for (const line of body.matchAll(/((?:"\w+"(?: \| )?)+) => "([^"]+)"/g))
      for (const game of line[1].matchAll(/"(\w+)"/g)) rust[game[1]] = line[2];
    expect(Object.keys(rust).sort()).toEqual([...games].sort());
    for (const game of games) expect(rust[game], game).toBe(gameToPackWithDBTablesName[game]);
  });
});
