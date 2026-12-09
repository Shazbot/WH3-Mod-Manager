import { describe, expect, it } from "vitest";

import {
  getActiveVariantMeshSlots,
  getVariantMeshTechAnimationPaths,
  type VariantMeshCatalog,
} from "../src/visuals/variantMesh";

const catalog: VariantMeshCatalog = {
  assetPath: "root.variantmeshdefinition",
  combinationCount: 2,
  combinationCountCapped: false,
  diagnostics: [],
  slots: [
    {
      slotPath: "root/slot[0]",
      name: "helmet",
      label: "Helmet",
      choices: [
        {
          index: 0,
          key: "root/slot[0]/choice[0]",
          label: "Plain",
          kind: "inline",
          targetPath: "Models/Human/helmet.rigid_model_v2",
        },
        { index: 1, key: "root/slot[0]/choice[1]", label: "Crested", kind: "inline" },
      ],
      defaultChoiceIndex: 0,
    },
    {
      slotPath: "root/slot[0]/choice[1]/slot[0]",
      name: "crest",
      label: "Crest",
      choices: [
        {
          index: 0,
          key: "root/slot[0]/choice[1]/slot[0]/choice[0]",
          label: "Red",
          kind: "inline",
          targetPath: "Models/Human/crest.wsmodel",
        },
      ],
      defaultChoiceIndex: 0,
      parent: { slotPath: "root/slot[0]", choiceIndex: 1 },
    },
  ],
};

describe("variant mesh preview helpers", () => {
  it("returns only slots whose parent choices are active", () => {
    expect(getActiveVariantMeshSlots(catalog, { "root/slot[0]": 0 }).map((slot) => slot.name)).toEqual(["helmet"]);
    expect(getActiveVariantMeshSlots(catalog, { "root/slot[0]": 1 }).map((slot) => slot.name)).toEqual([
      "helmet",
      "crest",
    ]);
  });

  it("uses default active meshes to form tech animation paths", () => {
    expect(getVariantMeshTechAnimationPaths(catalog)).toEqual([
      "models\\human\\tech\\helmet.anim",
    ]);
    expect(getVariantMeshTechAnimationPaths({ ...catalog, slots: catalog.slots.slice(0, 1) })).toEqual([
      "models\\human\\tech\\helmet.anim",
    ]);
  });
});
