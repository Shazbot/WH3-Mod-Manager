import type { VisualsVariantState } from "../components/VisualsModelPreview";
import type { VariantMeshSelection } from "../visuals/variantMesh";

/**
 * The appearance choices to pass on to the other side. `previous` are the source's selections as last seen; without it
 * (its catalog just arrived) the choices that differ from the source's defaults are passed on. Slots and choices are
 * matched by path and name; what the target lacks or already shows is left out.
 */
export const mirrorAppearance = (
  source: VisualsVariantState,
  previous: Record<string, number> | undefined,
  target: VisualsVariantState | undefined,
): VariantMeshSelection[] => {
  if (!source.catalog || !target?.catalog) return [];
  const selections: VariantMeshSelection[] = [];
  for (const slot of source.catalog.slots) {
    const selected = source.selections[slot.slotPath] ?? slot.defaultChoiceIndex;
    const before = previous ? (previous[slot.slotPath] ?? slot.defaultChoiceIndex) : slot.defaultChoiceIndex;
    if (selected === before) continue;
    const other = target.catalog.slots.find((candidate) => candidate.slotPath === slot.slotPath);
    if (!other) continue;
    let choiceIndex = selected;
    // A negative index stands for "All".
    if (selected >= 0) {
      const label = slot.choices.find((choice) => choice.index === selected)?.label;
      const match = other.choices.find((choice) => choice.label === label);
      if (!match) continue;
      choiceIndex = match.index;
    }
    if ((target.selections[slot.slotPath] ?? other.defaultChoiceIndex) !== choiceIndex) {
      selections.push({ slotPath: slot.slotPath, choiceIndex });
    }
  }
  return selections;
};
