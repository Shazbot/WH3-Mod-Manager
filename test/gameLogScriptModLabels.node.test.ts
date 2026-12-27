import { describe, expect, it } from "vitest";
import { scriptModLabels } from "../src/gameLog/scriptModLabels";

const script = "script\\campaign\\mod\\wizard.lua";
const a = { path: "K:\\a.pack", name: "a.pack", humanName: "Mod A" };
const b = { path: "K:\\b.pack", name: "b.pack", humanName: "" };
const errors = new Map([[4, script]]);

describe("scriptModLabels", () => {
  it("names the first enabled mod in load order and lists the others", () => {
    const label = scriptModLabels(errors, { [script]: [a.path, b.path] }, [a, b], [b, a]).get(4);
    expect(label).toEqual({
      text: "wizard.lua · b.pack",
      title: `${script}\nPack: b.pack\nAlso in: Mod A`,
      packPath: b.path,
    });
  });

  it("prefers an enabled mod over a disabled one listed earlier", () => {
    const label = scriptModLabels(errors, { [script]: [a.path, b.path] }, [a, b], [b]).get(4);
    expect(label?.packPath).toBe(b.path);
    expect(label?.text).not.toContain("not enabled now");
  });

  it("says when only a disabled mod has the script", () => {
    const label = scriptModLabels(errors, { [script]: [a.path] }, [a, b], [b]).get(4);
    expect(label?.text).toBe("wizard.lua · Mod A (not enabled now)");
  });

  it("gives no label to a script no installed mod has", () => {
    expect(scriptModLabels(errors, {}, [a, b], [a, b]).size).toBe(0);
  });
});
