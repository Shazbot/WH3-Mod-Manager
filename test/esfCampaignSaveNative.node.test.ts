import { describe, expect, it } from "vitest";
import { campaignEditsToJson } from "../src/esfMap/campaignEdits";

describe("campaign save edits JSON", () => {
  it("serialises edits for the native port without losing undefined owners or non-finite numbers", () => {
    const json = JSON.parse(
      campaignEditsToJson({
        ownership: { a: undefined as never, b: "x", c: null },
        actions: [{ type: "update_character", characterId: 1, changes: { x: { before: 1, after: Number.NaN } } }],
      }),
    );
    expect(json.ownership).toEqual({ a: null, b: "x", c: null });
    expect(json.actions[0].changes.x.after).toBe("NaN");
  });
});
