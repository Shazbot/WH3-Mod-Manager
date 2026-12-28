import { describe, expect, it } from "vitest";
import { matchRows, parseRowFilter } from "../src/components/viewer/tableFeatures/rowTextFilter";

const columns = ["unit key", "cost", "unit_name"];
const rows = [
  ["emp_spear", "350", "empire spearmen"],
  ["emp_sword", "400", "swordsmen of the empire"],
  ["dwf_miner", "350", "miners http://x"],
];
const values = columns.map((_name, column) => rows.map((row) => row[column]));

const find = (input: string) => {
  const { rows: matched, count } = matchRows(parseRowFilter(input, columns), values, rows.length);
  const found = Array.from(matched.keys()).filter((row) => matched[row] === 1);
  expect(count).toBe(found.length);
  return found;
};

describe("the all-columns row filter", () => {
  it("wants every term, each in any column", () => {
    expect(find("EMP 350")).toEqual([0]);
    expect(find("  350 ")).toEqual([0, 2]);
    expect(find("nothing")).toEqual([]);
    expect(find("")).toEqual([0, 1, 2]);
  });

  it("keeps quoted phrases together, also unclosed ones", () => {
    expect(find("the empire")).toEqual([1]);
    expect(find("empire swordsmen")).toEqual([1]);
    expect(find('"empire swordsmen"')).toEqual([]);
    expect(find('"empire spear')).toEqual([0]);
  });

  it("limits a term to the named columns, in either spelling", () => {
    expect(find("key:sword")).toEqual([1]);
    expect(find("cost:emp")).toEqual([]);
    for (const name of ["unit_key", '"unit key"', "UNIT_KEY"]) expect(find(`${name}:dwf`)).toEqual([2]);
    expect(find("unit_name:miners")).toEqual([2]);
    expect(find('name:"of the"')).toEqual([1]);
    // Several columns match "unit".
    expect(parseRowFilter("unit:x", columns)[0].columns).toEqual([0, 2]);
  });

  it("excludes", () => {
    expect(find("-emp")).toEqual([2]);
    expect(find("350 -name:empire")).toEqual([2]);
    expect(find('-"spear" -miner')).toEqual([1]);
    expect(find('"-emp"')).toEqual([]);
  });

  it("reads a colon that names no column as text", () => {
    expect(find("http:")).toEqual([2]);
    expect(find("http://x")).toEqual([2]);
    expect(find('"cost:350"')).toEqual([]);
    expect(find(":")).toEqual([2]);
  });

  it("ignores a term that is still being typed", () => {
    expect(find("350 -")).toEqual([0, 2]);
    expect(find("350 cost:")).toEqual([0, 2]);
    expect(find('350 "')).toEqual([0, 2]);
  });

  it("skips cells a row does not have", () => {
    const { rows: matched } = matchRows(parseRowFilter("a", ["k"]), [["a"]], 2);
    expect(Array.from(matched)).toEqual([1, 0]);
  });
});
