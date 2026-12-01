import { describe, expect, it } from "vitest";

import { isDBCloneTableIgnored } from "../src/utility/dbCloneTableRouting";

describe("DB clone table routing", () => {
  it("ignores every start_pos table because DB Clone cannot create rows in them", () => {
    expect(isDBCloneTableIgnored("start_pos_regions_tables")).toBe(true);
    expect(isDBCloneTableIgnored("start_pos_region_slot_templates_tables")).toBe(true);
    expect(isDBCloneTableIgnored("db\\start_pos_settlements_tables\\data__")).toBe(true);
    expect(isDBCloneTableIgnored("start_position_tables")).toBe(false);
    expect(isDBCloneTableIgnored("main_units_tables")).toBe(false);
  });
});
