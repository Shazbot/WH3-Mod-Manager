import { describe, expect, it } from "vitest";

import {
  ancillaryColourTextLocKey,
  ancillaryExplanationLocKey,
  ancillaryNameLocKey,
  ancillaryUniquenessColor,
} from "../src/ancillariesData/data";

// The data itself is built in the backend (whmm-features/src/ancillaries, test/ancillaries/); what is left here is
// what the renderer shares with the edit store.
describe("ancillary loc keys", () => {
  it("builds the keys of an ancillary's three texts", () => {
    expect(ancillaryNameLocKey("a")).toBe("ancillaries_onscreen_name_a");
    expect(ancillaryExplanationLocKey("a")).toBe("ancillaries_explanation_text_a");
    expect(ancillaryColourTextLocKey("a")).toBe("ancillaries_colour_text_a");
  });

  it("formats a grouping colour", () => {
    expect(ancillaryUniquenessColor({ color: { r: 1, g: 2, b: 3 } } as never)).toBe("rgb(1, 2, 3)");
  });
});
