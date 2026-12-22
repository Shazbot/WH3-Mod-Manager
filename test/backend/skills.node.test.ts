import { describe, expect, it } from "vitest";
import { SKILLS_TABLE_NAMES } from "../../src/backend/skills";

describe("skills backend tables", () => {
  it("lists every table prefix once", () => {
    expect(new Set(SKILLS_TABLE_NAMES).size).toBe(SKILLS_TABLE_NAMES.length);
    expect(SKILLS_TABLE_NAMES[0]).toBe("effects_tables");
  });
});
