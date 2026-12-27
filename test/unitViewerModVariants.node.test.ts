import { describe, expect, it } from "vitest";

import { getAddingMod, getChangingMods, getModChange, getModHistory } from "../src/unitViewer/modVariants";
import type { UnitViewerContext, UnitViewerUnitModel, UnitViewerVariant } from "../src/unitViewer/types";
import fixtureData from "./fixtures/unitViewerDomFixtures.json";

const { constants, units } = fixtureData.built as unknown as {
  constants: UnitViewerVariant["constants"];
  units: Record<string, UnitViewerUnitModel>;
};
const base = units.unit_a;
const context: UnitViewerContext = { unitSize: "ultra", rank: 0, fatigue: "threshold_fresh" };

const variant = (changes?: Partial<UnitViewerUnitModel>): UnitViewerVariant => ({
  constants,
  unit: changes && { ...base, ...changes },
});
const mod = (path: string, alone: UnitViewerVariant, step: UnitViewerVariant) => ({ path, alone, step });

describe("unit viewer mod variants", () => {
  it("lists the steps that changed a value and the mod that changed it last", () => {
    const history = getModHistory(
      {
        vanilla: variant({ armour: 10 }),
        mods: [
          mod("a", variant({ armour: 20 }), variant({ armour: 20 })),
          mod("b", variant({ armour: 10 }), variant({ armour: 20 })),
          mod("c", variant({ armour: 35 }), variant({ armour: 35 })),
        ],
      },
      context,
    );

    expect(getModChange(history, (_, stats) => stats.armour)).toEqual({
      baseline: 10,
      steps: [
        { path: "a", from: 10, to: 20 },
        { path: "c", from: 20, to: 35 },
      ],
      lastPath: "c",
    });
    expect(getModChange(history, (_, stats) => stats.health)).toBeUndefined();
  });

  it("shows nothing when the value ends at vanilla", () => {
    const history = getModHistory(
      {
        vanilla: variant({ armour: 10 }),
        mods: [
          mod("a", variant({ armour: 20 }), variant({ armour: 20 })),
          mod("b", variant({ armour: 10 }), variant({ armour: 10 })),
        ],
      },
      context,
    );

    expect(getModChange(history, (_, stats) => stats.armour)).toBeUndefined();
  });

  it("starts a mod added unit at the mod that adds it", () => {
    const variants = {
      vanilla: variant(),
      mods: [
        mod("other", variant(), variant()),
        mod("adds", variant({ armour: 10 }), variant({ armour: 10 })),
        mod("changes", variant(), variant({ armour: 30 })),
      ],
    };
    const history = getModHistory(variants, context);

    expect(history.addedBy).toBe("adds");
    expect(getModChange(history, (_, stats) => stats.armour)).toMatchObject({ baseline: 10, lastPath: "changes" });
    expect(getChangingMods(variants, context).map((entry) => entry.path)).toEqual(["adds", "changes"]);
  });

  it("names the mod that added an attribute", () => {
    const attributes = [{ key: "new", name: "New", description: "", iconPath: "" }];
    const history = getModHistory(
      { vanilla: variant({ attributes: [] }), mods: [mod("a", variant({ attributes }), variant({ attributes }))] },
      context,
    );

    expect(getAddingMod(history, (unit) => unit.attributes.some(({ key }) => key === "new"))).toBe("a");
    expect(getAddingMod(history, () => true)).toBeUndefined();
  });

  it("keeps the mods whose variant alone changes the card, not those that only change text", () => {
    const renamed = variant({ name: "Renamed", abilities: base.abilities.map((ability) => ({ ...ability })) });
    const ability = base.abilities[0];
    const variants = {
      vanilla: variant({}),
      mods: [
        mod("text", renamed, renamed),
        mod(
          "tooltip",
          variant({ abilities: [{ ...ability, tooltip: { ...ability.tooltip, stats: { cooldown: 99 } } }] }),
          variant({}),
        ),
        mod("missing", { ...variant({}), missingData: true }, variant({})),
        mod("broken", variant(), variant({})),
      ],
    };

    expect(getChangingMods(variants, context).map((entry) => entry.path)).toEqual(["tooltip", "missing", "broken"]);
  });
});
