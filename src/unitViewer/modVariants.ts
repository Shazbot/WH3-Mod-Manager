/** What each mod does to a unit card, from the per mod variants of the unit. */
import { calculateUnitViewerStats } from "./calculator";
import type {
  UnitViewerCalculatedStats,
  UnitViewerContext,
  UnitViewerModVariant,
  UnitViewerUnitModel,
  UnitViewerVariant,
} from "./types";

export type UnitViewerStatSelector<T> = (unit: UnitViewerUnitModel, stats: UnitViewerCalculatedStats) => T;

export interface UnitViewerModPoint {
  /** The mod applied last at this point; absent for vanilla. */
  path?: string;
  unit: UnitViewerUnitModel;
  stats: UnitViewerCalculatedStats;
}

export interface UnitViewerModHistory {
  /** The unit after each mod, in application order. The first point is the baseline. */
  points: UnitViewerModPoint[];
  /** The mod that adds a unit vanilla does not have. */
  addedBy?: string;
}

export interface UnitViewerModChange<T> {
  baseline: T;
  steps: { path: string; from: T; to: T }[];
  /** The mod that last changed the value. */
  lastPath: string;
}

type Variants = { vanilla: UnitViewerVariant; mods: UnitViewerModVariant[] };

const toPoint = (variant: UnitViewerVariant, context: UnitViewerContext, path?: string): UnitViewerModPoint[] =>
  variant.unit
    ? [{ path, unit: variant.unit, stats: calculateUnitViewerStats(variant.unit, variant.constants, context) }]
    : [];

export const getModHistory = ({ vanilla, mods }: Variants, context: UnitViewerContext): UnitViewerModHistory => {
  const points = [...toPoint(vanilla, context), ...mods.flatMap((mod) => toPoint(mod.step, context, mod.path))];
  return { points, addedBy: vanilla.unit ? undefined : points[0]?.path };
};

const isSameValue = (a: unknown, b: unknown) =>
  typeof a === "number" && typeof b === "number" ? Math.abs(a - b) <= 0.0001 : a === b;

/** `undefined` when the value ends where it started. */
export const getModChange = <T>(
  { points }: UnitViewerModHistory,
  select: UnitViewerStatSelector<T>,
): UnitViewerModChange<T> | undefined => {
  const values = points.map((point) => select(point.unit, point.stats));
  if (values.length < 2 || isSameValue(values[0], values[values.length - 1])) return undefined;
  const steps = values
    .slice(1)
    .map((to, index) => ({ path: points[index + 1].path!, from: values[index], to }))
    .filter((step) => !isSameValue(step.from, step.to));
  if (steps.length === 0) return undefined;
  return { baseline: values[0], steps, lastPath: steps[steps.length - 1].path };
};

/** The mod that gave the unit something the baseline lacks (an ability, an attribute). */
export const getAddingMod = (
  { points }: UnitViewerModHistory,
  has: (unit: UnitViewerUnitModel) => boolean,
): string | undefined => {
  if (points.length < 2 || has(points[0].unit) || !has(points[points.length - 1].unit)) return undefined;
  for (let index = points.length - 1; index > 0; index -= 1) {
    if (!has(points[index - 1].unit)) return points[index].path;
  }
  return undefined;
};

const byKey = (a: { key: string }, b: { key: string }) => a.key.localeCompare(b.key);

/** Everything a card shows that is not only text. */
const cardSignature = (variant: UnitViewerVariant, context: UnitViewerContext) => {
  const { unit } = variant;
  if (!unit) return "";
  return JSON.stringify([
    calculateUnitViewerStats(unit, variant.constants, context),
    [unit.wardSave, unit.physicalResistance, unit.missileResistance, unit.magicResistance, unit.fireResistance],
    [unit.meleeWeapon.splashMaxAttacks, unit.meleeWeapon.splashTargetSize],
    [unit.isHighThreat, unit.canSiege, unit.canSkirmish, unit.groundStatEffectGroup],
    unit.attributes.map((attribute) => attribute.key).sort(),
    [...unit.abilities]
      .sort(byKey)
      .map(({ key, passive, isSpell, tooltip }) => [
        key,
        passive,
        isSpell,
        tooltip.overpowerOption,
        tooltip.stats,
        tooltip.bonuses.map((bonus) => [bonus.compareKey, bonus.numericValue, bonus.valueSuffix]),
        [...tooltip.additionalUiEffects].sort(byKey).map((effect) => [effect.key, effect.effectState]),
      ]),
    unit.groundStatEffects.map((effect) => [effect.groundType, effect.stat, effect.multiplier]),
  ]);
};

/**
 * The mods that change the unit, in application order: those whose variant alone differs from vanilla. Without a vanilla
 * unit: those that have the unit on their own, or change it where they are applied.
 */
export const getChangingMods = ({ vanilla, mods }: Variants, context: UnitViewerContext): UnitViewerModVariant[] => {
  if (vanilla.unit) {
    const base = cardSignature(vanilla, context);
    return mods.filter((mod) => mod.alone.missingData || cardSignature(mod.alone, context) !== base);
  }
  return mods.filter(
    (mod, index) =>
      mod.alone.unit ||
      mod.alone.missingData ||
      cardSignature(mod.step, context) !== cardSignature(index > 0 ? mods[index - 1].step : vanilla, context),
  );
};
