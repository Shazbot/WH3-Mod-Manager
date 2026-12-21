import { describe, expect, it } from "vitest";

import { resolveManualFlowSourcePack } from "../src/nodeGraph/flowSourcePack";

describe("resolveManualFlowSourcePack", () => {
  it("returns the current pack only for internal flow files", () => {
    expect(resolveManualFlowSourcePack("whmmflows\\build.json", "mods\\author.pack")).toBe("mods\\author.pack");
    expect(resolveManualFlowSourcePack("WHMMFLOWS/build.json", "mods\\author.pack")).toBe("mods\\author.pack");
    expect(resolveManualFlowSourcePack("other\\build.json", "mods\\author.pack")).toBeUndefined();
  });

  it("requires both the selected file and current pack", () => {
    expect(resolveManualFlowSourcePack(undefined, "mods\\author.pack")).toBeUndefined();
    expect(resolveManualFlowSourcePack("whmmflows\\build.json", undefined)).toBeUndefined();
  });
});
