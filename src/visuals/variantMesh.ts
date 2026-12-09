/** A choice made in one VMD slot. The path is structural so it remains stable across labels. */
export interface VariantMeshSelection {
  slotPath: string;
  choiceIndex: number;
}

export interface VariantMeshChoice {
  /** Index in the VMD's effective candidate order: inline meshes first, then references. */
  index: number;
  key: string;
  label: string;
  targetPath?: string;
  kind: "inline" | "reference";
}

export interface VariantMeshSlot {
  /** Structural path, for example root/slot[0]/choice[1]/slot[0]. */
  slotPath: string;
  name: string;
  label: string;
  attachmentPoint?: string;
  choices: VariantMeshChoice[];
  defaultChoiceIndex: number;
  /** The parent choice must be selected for this slot to exist in the composition. */
  parent?: VariantMeshSelection;
}

export interface VariantMeshCatalog {
  assetPath: string;
  slots: VariantMeshSlot[];
  combinationCount: number;
  combinationCountCapped: boolean;
  diagnostics: string[];
}

export interface VariantMeshCatalogResponse {
  success: boolean;
  catalog?: VariantMeshCatalog;
  error?: string;
}

/** Returns only slots whose parent choices are active in the supplied selection. */
export const getActiveVariantMeshSlots = (
  catalog: VariantMeshCatalog,
  selections: Readonly<Record<string, number>>,
): VariantMeshSlot[] => {
  const slotsByPath = new Map(catalog.slots.map((slot) => [slot.slotPath, slot]));
  const activeCache = new Map<string, boolean>();
  const isActive = (slot: VariantMeshSlot): boolean => {
    const cached = activeCache.get(slot.slotPath);
    if (cached !== undefined) return cached;
    const parent = slot.parent;
    const active =
      !parent ||
      (slotsByPath.has(parent.slotPath) &&
        isActive(slotsByPath.get(parent.slotPath)!) &&
        (selections[parent.slotPath] ?? slotsByPath.get(parent.slotPath)!.defaultChoiceIndex) === parent.choiceIndex);
    activeCache.set(slot.slotPath, active);
    return active;
  };
  return catalog.slots.filter(isActive);
};

/** Tech animations named after the meshes in the default appearance, including linked VMDs. */
export const getVariantMeshTechAnimationPaths = (catalog: VariantMeshCatalog): string[] => {
  const paths = getActiveVariantMeshSlots(catalog, {}).flatMap((slot) => {
    const path = slot.choices.find((choice) => choice.index === slot.defaultChoiceIndex)?.targetPath;
    const match = path && /^(.*)[\\/]([^\\/]+)\.(?:wsmodel|rigid_model_v2)$/i.exec(path);
    return match ? [`${match[1]}\\tech\\${match[2]}.anim`.replaceAll("/", "\\").toLowerCase()] : [];
  });
  return [...new Set(paths)];
};
