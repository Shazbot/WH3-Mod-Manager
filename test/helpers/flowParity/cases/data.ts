import type { DBVersion } from "../../../../src/packFileTypes";
import { col, dbEntry, schemaOf, type PackEntry } from "./lib";

/** Shared synthetic schemas. Version 1 everywhere; table names are real WH3 names so name-based rules behave. */
export const landUnits: DBVersion = schemaOf([
  col("key", "StringU8", { key: true }),
  col("category", "StringU8", { ref: ["unit_categories_tables", "key"] }),
  col("hit_points", "I32"),
  col("damage", "I32"),
  col("speed", "F32"),
  col("is_ranged", "Boolean"),
  col("cost", "I32"),
]);
export const mainUnits: DBVersion = schemaOf([
  col("unit", "StringU8", { key: true }),
  col("land_unit", "StringU8", { ref: ["land_units_tables", "key"] }),
  col("caste", "StringU8"),
  col("recruitment_cost", "I32"),
  col("tier", "I32"),
]);
export const unitCategories: DBVersion = schemaOf([col("key", "StringU8", { key: true }), col("label", "StringU8")]);
/** A key + text table, the shape Edit Loc Text edits. */
export const locLike: DBVersion = schemaOf([col("key", "StringU8", { key: true }), col("text", "StringU8")]);
/** A key-less table: rows are identified by position. */
export const keyless: DBVersion = schemaOf([col("a", "StringU8"), col("b", "I32")]);

export const standardSchemas = (): Record<string, DBVersion[]> => ({
  land_units_tables: [landUnits],
  main_units_tables: [mainUnits],
  unit_categories_tables: [unitCategories],
  loc_like_tables: [locLike],
  keyless_tables: [keyless],
});

export const LAND_ROWS: unknown[][] = [
  ["wh_inf_a", "infantry", 100, 20, 5.5, false, 500],
  ["wh_cav_b", "cavalry", 200, 35, 9.25, false, 900],
  ["wh_rng_c", "ranged", 60, 50, 6.7, true, 700],
  ["wh_inf_d", "infantry", 120, 25, 0.1, false, 600],
];
export const MAIN_ROWS: unknown[][] = [
  ["u_inf_a", "wh_inf_a", "melee_infantry", 500, 1],
  ["u_cav_b", "wh_cav_b", "cavalry", 900, 2],
  ["u_rng_c", "wh_rng_c", "ranged_infantry", 700, 1],
];
export const CATEGORY_ROWS: unknown[][] = [
  ["infantry", "Infantry"],
  ["cavalry", "Cavalry"],
  ["ranged", "Ranged"],
];

/** The base mod: three tables. */
export const baseModEntries = (): PackEntry[] => [
  dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS),
  dbEntry(mainUnits, "main_units_tables", "data__", MAIN_ROWS),
  dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
];

/** A second mod: its land_units file sorts before `data__` (`aa_`), so its rows win for shared keys (effective rows: the lowest file name wins). */
export const overrideModEntries = (): PackEntry[] => [
  dbEntry(landUnits, "land_units_tables", "aa_override", [
    ["wh_cav_b", "cavalry", 250, 40, 9.25, false, 950],
    ["wh_new_e", "infantry", 80, 10, 4, false, 300],
    ["wh_\u00dcnit_f", "ranged", 90, 15, 7.125, true, 450],
    ["wh_neg_g", "infantry", -5, -3, -2.5, false, 0],
    ["wh_$&_dollar", "ranged", 70, 12, 3.3, true, 350],
  ]),
];

export const run = (
  nodes: ReturnType<typeof import("./lib").node>[],
  connections: ReturnType<typeof import("./lib").edge>[],
  extra: Partial<import("../types").FlowParityRun> = {},
): import("../types").FlowParityRun => ({ nodes, connections, ...extra });
