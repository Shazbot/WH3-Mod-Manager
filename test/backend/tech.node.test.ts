import { describe, expect, it } from "vitest";
import { TECH_TABLE_NAMES } from "../../src/backend/tech";

describe("tech backend tables", () => {
  it("lists the ten tables (the prefixes the vanilla packs are chosen by are built in Rust)", () => {
    expect(TECH_TABLE_NAMES).toHaveLength(10);
  });
});
