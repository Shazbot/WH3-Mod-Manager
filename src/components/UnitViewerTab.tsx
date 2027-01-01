import React, { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AutoSizer, List, type ListRowProps } from "react-virtualized";
import {
  IoAdd,
  IoArrowBack,
  IoArrowForward,
  IoCheckmark,
  IoChevronDown,
  IoChevronForward,
  IoClose,
  IoGrid,
  IoList,
  IoSearch,
} from "react-icons/io5";
import {
  setUnitViewerMode,
  setUnitViewerShowModdedStats,
  setUnitViewerShowUnitCard,
  setUnitViewerShowWireframe,
  setUnitViewerUnsyncedAnimations,
} from "../appSlice";
import { useAppDispatch, useAppSelector } from "../hooks";
import { unitAssetUrl } from "../assetUrls";
import { useLocalizations } from "../localizationContext";
import { useDeferredWhileInactive } from "./useDeferredWhileInactive";
import AbilityTooltipCard from "./skillsViewer/AbilityTooltipCard";
import { calculateUnitViewerStats } from "../unitViewer/calculator";
import {
  ALL_UNIT_MODS,
  matchesLookFilters,
  matchesUnitFilters,
  modTouchesUnit,
  UNIT_CHANGE_FILTERS,
  UNIT_LOOK_FILTERS,
  VANILLA_UNIT_MODS,
  type UnitChangeFilter,
  type UnitLookFilter,
} from "../unitViewer/changeFilter";
import { getPartAnimationProfile, getUnitViewerAnimationProfile } from "../unitViewer/animationProfile";
import { getPreviewCompanions, getPreviewViews } from "../unitViewer/previewParts";
import LookComparison from "./LookComparison";
import {
  getAddingMod,
  getChangingMods,
  getModChange,
  getModHistory,
  type UnitViewerModChange,
  type UnitViewerModHistory,
  type UnitViewerStatSelector,
} from "../unitViewer/modVariants";
import type {
  UnitViewerAbility,
  UnitViewerCalculatedStats,
  UnitViewerCatalogGroup,
  UnitViewerCatalogUnit,
  UnitViewerConstants,
  UnitViewerContext,
  UnitViewerFatigue,
  UnitViewerModVariantsResponse,
  UnitViewerUiGroup,
  UnitViewerUnitModel,
  UnitViewerUnitSize,
  UnitViewerVariant,
} from "../unitViewer/types";
import type { UnitViewerVisualPart } from "../unitViewer/types";

const VisualsModelPreview = lazy(() => import("./VisualsModelPreview"));

type BrowserRow =
  | { kind: "group"; group: UnitViewerCatalogGroup }
  | { kind: "section"; sectionRowKey: string; name: string; unitCount: number }
  | { kind: "unit"; groupKey: string; unit: UnitViewerCatalogUnit };

/** Collapse key for a subculture's caste section, kept distinct from the subculture's own key. */
const sectionRowKeyOf = (groupKey: string, sectionKey: string) => `${groupKey}\0${sectionKey}`;

type ComparisonSelection = "first" | "left" | `unit:${string}`;

const DEFAULT_CONTEXT: UnitViewerContext = {
  unitSize: "ultra",
  rank: 0,
  fatigue: "threshold_fresh",
};

const formatLocalized = (
  template: string | undefined,
  fallback: string,
  replacements: Record<string, string | number> = {},
) =>
  Object.entries(replacements).reduce(
    (text, [key, value]) => text.replaceAll(`{{${key}}}`, String(value)),
    template || fallback,
  );

const getModLabel = (mod: { humanName?: string; name: string }) =>
  mod.humanName?.trim() || mod.name.replace(/\.pack$/i, "");

const getUnitDisplayName = (unit: { name: string; mountName?: string }) =>
  unit.mountName ? `${unit.name} (${unit.mountName})` : unit.name;

/** Splits a subculture's units into the roster sections the panel renders, in display order. */
const groupUnitsIntoSections = (units: UnitViewerCatalogUnit[], unitGroups: UnitViewerUiGroup[]) => {
  const unitsByUiGroup = new Map<string, UnitViewerCatalogUnit[]>();
  for (const unit of units) {
    const sectionUnits = unitsByUiGroup.get(unit.uiGroupKey) || [];
    sectionUnits.push(unit);
    unitsByUiGroup.set(unit.uiGroupKey, sectionUnits);
  }
  const knownKeys = new Set(unitGroups.map((unitGroup) => unitGroup.key));
  return [
    ...unitGroups,
    ...Array.from(unitsByUiGroup.keys())
      .filter((key) => !knownKeys.has(key))
      .map((key) => ({ key, name: key, order: Number.MAX_SAFE_INTEGER })),
  ]
    .filter((unitGroup) => unitsByUiGroup.has(unitGroup.key))
    .map((unitGroup) => ({ ...unitGroup, units: unitsByUiGroup.get(unitGroup.key)! }));
};

const isMissingUnitViewerSessionError = (message: string) => /unit viewer session (?:expired|missing)/i.test(message);

const FATIGUE_LABELS: Record<UnitViewerFatigue, string> = {
  threshold_fresh: "Fresh",
  threshold_active: "Active",
  threshold_winded: "Winded",
  threshold_tired: "Tired",
  threshold_very_tired: "Very Tired",
  threshold_exhausted: "Exhausted",
};

const UnitCasteBadge = ({ caste }: { caste: string }) => {
  const localized = useLocalizations();
  const normalized = caste.toLowerCase();
  if (normalized === "lord") {
    return (
      <span
        aria-hidden="true"
        title={localized.unitViewerLord || "Lord"}
        className="mr-1.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded border border-amber-500/80 bg-amber-950 text-[11px] font-bold text-amber-200"
      >
        L
      </span>
    );
  }
  if (normalized === "hero") {
    return (
      <span
        aria-hidden="true"
        title={localized.unitViewerHero || "Hero"}
        className="mr-1.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded border border-cyan-500/80 bg-cyan-950 text-[11px] font-bold text-cyan-200"
      >
        H
      </span>
    );
  }
  return null;
};

const formatValue = (value: number | undefined, suffix = "") =>
  value == undefined ? "—" : `${Number.isInteger(value) ? value : Math.round(value * 100) / 100}${suffix}`;

const getDeltaClass = (delta: number, lowerIsBetter: boolean) => {
  if (Math.abs(delta) < 0.0001) return "text-gray-400";
  const isBetter = lowerIsBetter ? delta < 0 : delta > 0;
  return isBetter ? "text-lime-300" : "text-red-300";
};

const StatValue = ({
  value,
  baseline,
  suffix,
  lowerIsBetter = false,
}: {
  value: number | undefined;
  baseline?: number;
  suffix?: string;
  lowerIsBetter?: boolean;
}) => {
  const delta = value != undefined && baseline != undefined ? value - baseline : 0;
  return (
    <span className="whitespace-nowrap font-medium tabular-nums text-gray-100">
      {formatValue(value, suffix)}
      {baseline != undefined && value != undefined && Math.abs(delta) > 0.0001 && (
        <span className={`ml-1 text-[13px] font-semibold ${getDeltaClass(delta, lowerIsBetter)}`}>
          ({delta > 0 ? "+" : ""}
          {formatValue(delta, suffix)})
        </span>
      )}
    </span>
  );
};

type StatMod<T> = { change: UnitViewerModChange<T>; getName: (path: string) => string };

const formatStepValue = (value: number | string | undefined, suffix?: string) =>
  typeof value === "number" ? formatValue(value, suffix) : value || "—";

/** Each mod that changed the value, in application order. */
const getModStepsTitle = <T extends number | string | undefined>(mod: StatMod<T>, suffix?: string) =>
  mod.change.steps
    .map(
      (step) =>
        `${mod.getName(step.path)}: ${formatStepValue(step.from, suffix)} -> ${formatStepValue(step.to, suffix)}`,
    )
    .join("\n");

const StatLabel = ({ label, iconData, modName }: { label: string; iconData?: string; modName?: string }) => (
  <span className="flex min-w-0 items-center gap-2 text-gray-300">
    <span className="inline-flex h-5 w-5 shrink-0 items-center justify-center">
      {iconData && <img src={iconData} className="h-5 w-5 object-contain" alt="" title={label} />}
    </span>
    {modName ? (
      <span className="min-w-0 leading-tight">
        <span className="block truncate">{label}</span>
        <span className="block truncate text-[11px] text-gray-400">{modName}</span>
      </span>
    ) : (
      <span className="truncate">{label}</span>
    )}
  </span>
);

const StatRow = ({
  label,
  value,
  baseline,
  suffix,
  lowerIsBetter,
  iconData,
  mod,
}: {
  label: string;
  value: number | undefined;
  baseline?: number;
  suffix?: string;
  lowerIsBetter?: boolean;
  iconData?: string;
  mod?: StatMod<number | undefined>;
}) => (
  <div
    className="grid h-10 grid-cols-[minmax(8rem,1fr)_minmax(8.5rem,auto)] items-center gap-3 overflow-hidden border-b border-gray-700/60 px-3 text-[15px]"
    title={mod && getModStepsTitle(mod, suffix)}
  >
    <StatLabel label={label} iconData={iconData} modName={mod && mod.getName(mod.change.lastPath)} />
    <span className="text-right">
      <StatValue value={value} baseline={baseline} suffix={suffix} lowerIsBetter={lowerIsBetter} />
    </span>
  </div>
);

const StatTextRow = ({
  label,
  value,
  iconData,
  mod,
}: {
  label: string;
  value: string;
  iconData?: string;
  mod?: StatMod<string | undefined>;
}) => (
  <div
    className="grid h-10 grid-cols-[minmax(8rem,1fr)_minmax(8.5rem,auto)] items-center gap-3 overflow-hidden border-b border-gray-700/60 px-3 text-[15px]"
    title={mod && getModStepsTitle(mod)}
  >
    <StatLabel label={label} iconData={iconData} modName={mod && mod.getName(mod.change.lastPath)} />
    <span className="truncate text-right font-medium text-gray-100">{value || "—"}</span>
  </div>
);

const Section = ({ title, children }: { title: string; children: React.ReactNode }) => (
  <section className="mt-2 overflow-hidden rounded border border-gray-600/90 bg-gray-900/75">
    <h3 className="bg-gray-800 px-3 py-2 text-[15px] font-semibold text-amber-100">{title}</h3>
    {children}
  </section>
);

const AbilityButton = ({
  ability,
  icons,
  compareAbility,
  modName,
}: {
  ability: UnitViewerAbility;
  icons: Record<string, string>;
  compareAbility?: UnitViewerAbility;
  /** The mod that added the ability. */
  modName?: string;
}) => {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const tooltipRef = useRef<HTMLDivElement>(null);
  const [isHovered, setIsHovered] = useState(false);
  const [isFocused, setIsFocused] = useState(false);
  const [isPinned, setIsPinned] = useState(false);
  const [position, setPosition] = useState({ left: 8, top: 8, width: 430, maxHeight: 400 });
  const isOpen = isHovered || isFocused || isPinned;
  const icon = ability.tooltip.iconPath ? icons[ability.tooltip.iconPath] : undefined;

  useLayoutEffect(() => {
    if (!isOpen) return;
    const updatePosition = () => {
      const button = buttonRef.current;
      if (!button) return;
      const rect = button.getBoundingClientRect();
      const viewportWidth = window.innerWidth;
      const viewportHeight = window.innerHeight;
      const width = Math.min(430, Math.max(240, viewportWidth - 16));
      const measuredHeight = tooltipRef.current?.scrollHeight || 400;
      const below = Math.max(0, viewportHeight - rect.bottom - 8);
      const above = Math.max(0, rect.top - 8);
      const placeBelow = below >= Math.min(measuredHeight, 240) || below >= above;
      const maxHeight = Math.max(120, placeBelow ? below : above);
      const height = Math.min(measuredHeight, maxHeight);
      setPosition({
        left: Math.max(8, Math.min(rect.left, viewportWidth - width - 8)),
        top: placeBelow ? rect.bottom + 6 : Math.max(8, rect.top - height - 6),
        width,
        maxHeight,
      });
    };
    updatePosition();
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [isOpen]);

  return (
    <div>
      <button
        ref={buttonRef}
        type="button"
        className="flex w-full items-center gap-2 rounded border border-gray-700 bg-gray-900 px-2 py-1.5 text-left text-xs hover:border-amber-500 focus:border-amber-400 focus:outline-hidden"
        onMouseEnter={() => setIsHovered(true)}
        onMouseLeave={() => setIsHovered(false)}
        onFocus={() => setIsFocused(true)}
        onBlur={() => setIsFocused(false)}
        onClick={() => setIsPinned((pinned) => !pinned)}
        aria-expanded={isOpen}
      >
        {icon ? (
          <img src={icon} className="h-8 w-8 object-contain" alt="" />
        ) : (
          <span className="h-8 w-8 rounded bg-gray-700" />
        )}
        <span className="min-w-0 leading-tight">
          {ability.tooltip.name}
          {modName && (
            <span className="block truncate text-[11px] text-gray-400" title={modName}>
              {modName}
            </span>
          )}
        </span>
      </button>
      {isOpen &&
        createPortal(
          <div
            ref={tooltipRef}
            className="fixed z-10000 overflow-y-auto shadow-2xl"
            style={{ left: position.left, top: position.top, width: position.width, maxHeight: position.maxHeight }}
            role="tooltip"
          >
            <AbilityTooltipCard ability={ability.tooltip} compareAbility={compareAbility?.tooltip} icons={icons} />
          </div>,
          document.body,
        )}
    </div>
  );
};

const UnitCard = ({
  unit,
  stats,
  compareUnit,
  compareStats,
  statIconPaths,
  icons,
  imageSrc,
  onRemove,
  onMoveLeft,
  onMoveRight,
  modHistory,
  getModName,
  caption,
  warning,
}: {
  unit: UnitViewerUnitModel;
  stats: UnitViewerCalculatedStats;
  compareUnit?: UnitViewerUnitModel;
  compareStats?: UnitViewerCalculatedStats;
  statIconPaths: Record<string, string>;
  icons: Record<string, string>;
  imageSrc?: string;
  /** Absent for a card that cannot be removed or moved. */
  onRemove?: () => void;
  onMoveLeft?: () => void;
  onMoveRight?: () => void;
  /** Set to show what the mods changed: the deltas are then against the start of the history. */
  modHistory?: UnitViewerModHistory;
  getModName: (path: string) => string;
  /** Which packs the card is of. */
  caption?: string;
  warning?: string;
}) => {
  const localized = useLocalizations();
  const getMod = <T,>(select: UnitViewerStatSelector<T>): StatMod<T> | undefined => {
    const change = modHistory && getModChange(modHistory, select);
    return change && { change, getName: getModName };
  };
  /** The value, what it is compared with, and the mod that changed it. */
  const statProps = (select: UnitViewerStatSelector<number | undefined>) => {
    const mod = getMod(select);
    const compared = compareUnit && compareStats ? select(compareUnit, compareStats) : undefined;
    return { value: select(unit, stats), baseline: mod ? mod.change.baseline : compared, mod };
  };
  const addedBy = (has: (candidate: UnitViewerUnitModel) => boolean) => {
    const path = modHistory && getAddingMod(modHistory, has);
    return path ? getModName(path) : undefined;
  };
  const statIcon = (statKey: string) => icons[statIconPaths[statKey]];
  const compareAbilities = new Map((compareUnit?.abilities || []).map((ability) => [ability.key, ability]));
  const abilitiesBySection = {
    active: unit.abilities.filter((ability) => !ability.passive && !ability.isSpell),
    spells: unit.abilities.filter((ability) => ability.isSpell),
    passive: unit.abilities.filter((ability) => ability.passive && !ability.isSpell),
  };
  return (
    <article className="w-[370px] shrink-0 rounded border border-gray-600 bg-gray-900/90 text-gray-100 shadow-xl">
      <header className="sticky top-0 z-20 flex h-[86px] items-center gap-3 overflow-hidden border-b border-gray-700 bg-gray-900 px-3 py-2">
        {imageSrc ? (
          <img src={imageSrc} className="h-16 w-16 shrink-0 object-contain" alt="" />
        ) : (
          <div className="flex h-16 w-16 shrink-0 items-center justify-center bg-gray-800 text-2xl text-gray-600">
            ?
          </div>
        )}
        <div className="min-w-0 flex-1">
          {caption && (
            <div className="truncate text-[13px] font-semibold leading-tight text-gray-100" title={caption}>
              {caption}
            </div>
          )}
          <div className={`font-semibold leading-tight text-amber-100 ${caption ? "truncate" : ""}`}>{unit.name}</div>
          <div className={`${caption ? "" : "mt-1 "}truncate text-[11px] text-gray-500`} title={unit.key}>
            {unit.key}
          </div>
          {unit.mountName && <div className="truncate text-[11px] text-gray-400">{unit.mountName}</div>}
        </div>
        {onRemove && (
          <div className="flex self-start">
            <button
              type="button"
              disabled={!onMoveLeft}
              onClick={onMoveLeft}
              className="p-1 text-gray-400 hover:text-white disabled:text-gray-700"
              aria-label={formatLocalized(localized.unitViewerMoveUnitLeft, "Move {{name}} left", {
                name: getUnitDisplayName(unit),
              })}
            >
              <IoArrowBack size={17} />
            </button>
            <button
              type="button"
              disabled={!onMoveRight}
              onClick={onMoveRight}
              className="p-1 text-gray-400 hover:text-white disabled:text-gray-700"
              aria-label={formatLocalized(localized.unitViewerMoveUnitRight, "Move {{name}} right", {
                name: getUnitDisplayName(unit),
              })}
            >
              <IoArrowForward size={17} />
            </button>
            <button
              type="button"
              onClick={onRemove}
              className="p-1 text-gray-400 hover:text-white"
              aria-label={formatLocalized(localized.unitViewerRemoveUnit, "Remove {{name}}", {
                name: getUnitDisplayName(unit),
              })}
            >
              <IoClose size={19} />
            </button>
          </div>
        )}
      </header>

      <div className="px-2 pb-3">
        {warning && (
          <div
            role="alert"
            className="mt-2 rounded border border-amber-700 bg-amber-950/70 px-3 py-2 text-xs text-amber-200"
          >
            {warning}
          </div>
        )}
        <Section title={localized.unitViewerCosts || "Costs"}>
          <StatRow
            label={localized.unitViewerStatSpCost || "SP Cost"}
            {...statProps((_, s) => s.recruitmentCost)}
            lowerIsBetter
          />
          <StatRow
            label={localized.unitViewerStatSpUpkeep || "SP Upkeep"}
            {...statProps((_, s) => s.upkeepCost)}
            lowerIsBetter
          />
          <StatRow
            label={localized.unitViewerStatMpCost || "MP Cost"}
            {...statProps((_, s) => s.multiplayerCost)}
            lowerIsBetter
          />
        </Section>
        <Section title={localized.unitViewerDefence || "Defence"}>
          <StatRow
            label={localized.unitViewerStatHealth || "Health"}
            {...statProps((_, s) => s.health)}
            iconData={statIcon("stat_health")}
          />
          <StatRow label={localized.unitViewerStatEntities || "Entities"} {...statProps((_, s) => s.entityCount)} />
          <StatRow
            label={localized.unitViewerStatHealthPerEntity || "Health / Entity"}
            {...statProps((_, s) => s.healthPerEntity)}
            iconData={statIcon("stat_health")}
          />
          <StatRow label={localized.unitViewerStatBarrier || "Barrier"} {...statProps((_, s) => s.barrier)} />
          <StatRow
            label={localized.unitViewerStatArmour || "Armour"}
            {...statProps((_, s) => s.armour)}
            iconData={statIcon("stat_armour")}
          />
          <StatRow
            label={localized.unitViewerStatMissileBlock || "Missile Block"}
            {...statProps((_, s) => s.shieldBlock)}
            suffix="%"
            iconData={statIcon("stat_missile_block_chance")}
          />
          <StatRow
            label={localized.unitViewerStatWardSave || "Ward Save"}
            {...statProps((u) => u.wardSave)}
            suffix="%"
            iconData={statIcon("stat_resistance_all")}
          />
          <StatRow
            label={localized.unitViewerStatPhysicalResistance || "Physical Resistance"}
            {...statProps((u) => u.physicalResistance)}
            suffix="%"
            iconData={statIcon("stat_resistance_physical")}
          />
          <StatRow
            label={localized.unitViewerStatMissileResistance || "Missile Resistance"}
            {...statProps((u) => u.missileResistance)}
            suffix="%"
            iconData={statIcon("stat_resistance_missile")}
          />
          <StatRow
            label={localized.unitViewerStatMagicResistance || "Magic Resistance"}
            {...statProps((u) => u.magicResistance)}
            suffix="%"
            iconData={statIcon("stat_resistance_magic")}
          />
          <StatRow
            label={localized.unitViewerStatFireResistance || "Fire Resistance"}
            {...statProps((u) => u.fireResistance)}
            suffix="%"
            iconData={statIcon("stat_resistance_flame")}
          />
        </Section>
        <Section title={localized.unitViewerBattleStats || "Battle Stats"}>
          <StatRow
            label={localized.unitViewerStatLeadership || "Leadership"}
            {...statProps((_, s) => s.leadership)}
            iconData={statIcon("stat_morale")}
          />
          <StatRow
            label={localized.unitViewerStatSpeed || "Speed"}
            {...statProps((_, s) => s.speed)}
            iconData={statIcon("scalar_speed")}
          />
          <StatRow
            label={localized.unitViewerStatChargeSpeed || "Charge Speed"}
            {...statProps((_, s) => s.chargeSpeed)}
            iconData={statIcon("scalar_charge_speed")}
          />
          <StatRow
            label={localized.unitViewerStatMeleeAttack || "Melee Attack"}
            {...statProps((_, s) => s.meleeAttack)}
            iconData={statIcon("stat_melee_attack")}
          />
          <StatRow
            label={localized.unitViewerStatMeleeDefence || "Melee Defence"}
            {...statProps((_, s) => s.meleeDefence)}
            iconData={statIcon("stat_melee_defence")}
          />
          <StatRow
            label={localized.unitViewerStatWeaponStrength || "Weapon Strength"}
            {...statProps((_, s) => s.weaponStrength)}
            iconData={statIcon("stat_weapon_damage")}
          />
          <StatRow
            label={localized.unitViewerStatBaseDamage || "Base Damage"}
            {...statProps((_, s) => s.baseDamage)}
            iconData={statIcon("stat_melee_damage_base")}
          />
          <StatRow
            label={localized.unitViewerStatApDamage || "AP Damage"}
            {...statProps((_, s) => s.apDamage)}
            iconData={statIcon("stat_melee_damage_ap")}
          />
          <StatRow
            label={localized.unitViewerStatBonusVsLarge || "Bonus vs Large"}
            {...statProps((_, s) => s.bonusVsLarge)}
            iconData={statIcon("stat_bonus_vs_large")}
          />
          <StatRow
            label={localized.unitViewerStatBonusVsInfantry || "Bonus vs Infantry"}
            {...statProps((_, s) => s.bonusVsInfantry)}
            iconData={statIcon("stat_bonus_vs_infantry")}
          />
          <StatRow
            label={localized.unitViewerStatChargeBonus || "Charge Bonus"}
            {...statProps((_, s) => s.chargeBonus)}
            iconData={statIcon("stat_charge_bonus")}
          />
          <StatRow
            label={localized.unitViewerStatAttackInterval || "Attack Interval"}
            {...statProps((_, s) => s.attackInterval)}
            suffix="s"
            lowerIsBetter
          />
          <StatRow
            label={localized.unitViewerStatSplashMaxAttacks || "Splash Max Attacks"}
            {...statProps((u) => u.meleeWeapon.splashMaxAttacks)}
          />
          <StatTextRow
            label={localized.unitViewerStatSplashTargetSize || "Splash Target Size"}
            value={unit.meleeWeapon.splashTargetSize || ""}
            mod={getMod((u) => u.meleeWeapon.splashTargetSize)}
          />
          <StatRow
            label={localized.unitViewerStatMass || "Mass"}
            {...statProps((_, s) => s.mass)}
            iconData={statIcon("stat_mass")}
          />
        </Section>
        {[
          {
            label: localized.unitViewerMissileWeapon || "Missile Weapon",
            of: (s: UnitViewerCalculatedStats) => s.primaryMissile,
          },
          {
            label: localized.unitViewerSecondaryMissile || "Secondary Missile",
            of: (s: UnitViewerCalculatedStats) => s.secondaryMissile,
          },
        ]
          .filter((missile) => missile.of(stats))
          .map((missile) => (
            <Section key={missile.label} title={missile.label}>
              <StatRow
                label={localized.unitViewerStatAmmunition || "Ammunition"}
                {...statProps((_, s) => missile.of(s)?.ammo)}
                iconData={statIcon("stat_ammo")}
              />
              <StatRow
                label={localized.unitViewerStatRange || "Range"}
                {...statProps((_, s) => missile.of(s)?.range)}
                iconData={statIcon("scalar_missile_range")}
              />
              <StatRow
                label={localized.unitViewerStatDamagePer10Seconds || "Damage / 10s"}
                {...statProps((_, s) => missile.of(s)?.damagePerTenSeconds)}
                iconData={statIcon("stat_missile_damage_over_time")}
              />
              <StatRow
                label={localized.unitViewerStatReloadTime || "Reload Time"}
                {...statProps((_, s) => missile.of(s)?.reloadTime)}
                suffix="s"
                lowerIsBetter
                iconData={statIcon("stat_reloading")}
              />
              <StatRow
                label={localized.unitViewerStatProjectileDamage || "Projectile Damage"}
                {...statProps((_, s) => missile.of(s)?.baseDamage)}
                iconData={statIcon("scalar_missile_damage_base")}
              />
              <StatRow
                label={localized.unitViewerStatProjectileAp || "Projectile AP"}
                {...statProps((_, s) => missile.of(s)?.apDamage)}
                iconData={statIcon("scalar_missile_damage_ap")}
              />
              <StatRow
                label={localized.unitViewerStatExplosionDamage || "Explosion Damage"}
                {...statProps((_, s) => missile.of(s)?.explosionBaseDamage)}
                iconData={statIcon("scalar_missile_explosion_damage_base")}
              />
              <StatRow
                label={localized.unitViewerStatExplosionAp || "Explosion AP"}
                {...statProps((_, s) => missile.of(s)?.explosionApDamage)}
                iconData={statIcon("scalar_missile_explosion_damage_ap")}
              />
              <StatRow
                label={localized.unitViewerStatExplosionRadius || "Explosion Radius"}
                {...statProps((_, s) => missile.of(s)?.explosionRadius)}
              />
              <StatRow
                label={localized.unitViewerStatShotsPerVolley || "Shots / Volley"}
                {...statProps((_, s) => missile.of(s)?.shotsPerVolley)}
              />
              <StatRow
                label={localized.unitViewerStatProjectiles || "Projectiles"}
                {...statProps((_, s) => missile.of(s)?.projectileNumber)}
              />
              <StatRow
                label={localized.unitViewerStatBurstSize || "Burst Size"}
                {...statProps((_, s) => missile.of(s)?.burstSize)}
              />
              <StatRow
                label={localized.unitViewerStatBonusVsLarge || "Bonus vs Large"}
                {...statProps((_, s) => missile.of(s)?.bonusVsLarge)}
                iconData={statIcon("stat_bonus_vs_large")}
              />
              <StatRow
                label={localized.unitViewerStatBonusVsInfantry || "Bonus vs Infantry"}
                {...statProps((_, s) => missile.of(s)?.bonusVsInfantry)}
                iconData={statIcon("stat_bonus_vs_infantry")}
              />
            </Section>
          ))}
        <Section title={localized.unitViewerAdditional || "Additional"}>
          <div className="flex flex-wrap gap-1.5 p-2 text-xs">
            {unit.isHighThreat && (
              <span className="rounded bg-red-950 px-2 py-1">{localized.unitViewerHighThreat || "High Threat"}</span>
            )}
            {unit.canSiege && (
              <span className="rounded bg-amber-950 px-2 py-1">
                {localized.unitViewerSiegeAttacker || "Siege Attacker"}
              </span>
            )}
            {unit.canSkirmish && (
              <span className="rounded bg-green-950 px-2 py-1">{localized.unitViewerSkirmisher || "Skirmisher"}</span>
            )}
            {unit.groundStatEffectGroup && (
              <span className="rounded bg-gray-800 px-2 py-1">
                {formatLocalized(localized.unitViewerGround, "Ground: {{name}}", { name: unit.groundStatEffectGroup })}
              </span>
            )}
            {stats.fatigueModifier !== 0 && (
              <span className="rounded bg-gray-800 px-2 py-1">
                {formatLocalized(localized.unitViewerVigourValue, "Vigour: {{value}}", {
                  value: stats.fatigueModifier,
                })}
              </span>
            )}
          </div>
          {unit.groundStatEffects.length > 0 && (
            <div className="space-y-1 border-t border-gray-800 p-2 text-xs text-gray-300">
              {unit.groundStatEffects.map((effect, index) => (
                <div key={`${effect.groundType}:${effect.stat}:${index}`}>
                  {effect.groundType}: {effect.stat} {effect.multiplier >= 1 ? "+" : ""}
                  {Math.round((effect.multiplier - 1) * 100)}%
                </div>
              ))}
            </div>
          )}
        </Section>
        {unit.attributes.length > 0 && (
          <Section title={localized.unitViewerUnitAttributes || "Unit Attributes"}>
            <div className="space-y-1.5 p-2">
              {unit.attributes.map((attribute) => {
                const modName = addedBy((candidate) => candidate.attributes.some(({ key }) => key === attribute.key));
                return (
                  <div
                    key={attribute.key}
                    title={attribute.description}
                    className="flex min-h-9 items-center gap-2 rounded bg-gray-900 px-2 py-1 text-xs text-gray-200"
                  >
                    {icons[attribute.iconPath] ? (
                      <img src={icons[attribute.iconPath]} className="h-7 w-7 shrink-0 object-contain" alt="" />
                    ) : (
                      <span className="h-7 w-7 shrink-0 rounded bg-gray-800" />
                    )}
                    <span className="min-w-0">
                      {attribute.name}
                      {modName && <span className="block truncate text-[11px] text-gray-400">{modName}</span>}
                    </span>
                  </div>
                );
              })}
            </div>
          </Section>
        )}
        {(["active", "spells", "passive"] as const).map(
          (section) =>
            abilitiesBySection[section].length > 0 && (
              <Section
                key={section}
                title={
                  section === "active"
                    ? localized.unitViewerAbilities || "Abilities"
                    : section === "spells"
                      ? localized.unitViewerSpells || "Spells"
                      : localized.unitViewerPassiveAbilities || "Passive Abilities"
                }
              >
                <div className="space-y-1.5 p-2">
                  {abilitiesBySection[section].map((ability) => (
                    <AbilityButton
                      key={ability.key}
                      ability={ability}
                      icons={icons}
                      compareAbility={compareAbilities.get(ability.key)}
                      modName={addedBy((candidate) => candidate.abilities.some(({ key }) => key === ability.key))}
                    />
                  ))}
                </div>
              </Section>
            ),
        )}
      </div>
    </article>
  );
};

/** A card's place holding only a message. */
const CardNotice = ({ caption, children }: { caption?: string; children: React.ReactNode }) => (
  <div className="flex h-40 w-[370px] shrink-0 flex-col items-center justify-center gap-2 rounded border border-gray-700 bg-gray-900 px-4 text-center text-gray-300">
    {caption && <div className="max-w-full truncate font-semibold text-gray-100">{caption}</div>}
    <div>{children}</div>
  </div>
);

const RosterUnitTile = memo(
  ({
    unit,
    imageSrc,
    isSelected,
    onToggle,
    mode,
  }: {
    unit: UnitViewerCatalogUnit;
    imageSrc?: string;
    isSelected: boolean;
    onToggle: (unitKey: string) => void;
    mode: UnitViewerMode;
  }) => {
    const localized = useLocalizations();
    const isVisualizeMode = mode !== "compare";
    return (
      <button
        type="button"
        title={unit.key}
        aria-pressed={isSelected}
        aria-label={formatLocalized(
          isSelected
            ? isVisualizeMode
              ? localized.unitViewerRemoveFromVisualization
              : localized.unitViewerRemoveFromComparison
            : isVisualizeMode
              ? localized.unitViewerVisualizeUnit
              : localized.unitViewerAddToComparison,
          isSelected
            ? isVisualizeMode
              ? "Remove {{name}} from visualization"
              : "Remove {{name}} from comparison"
            : isVisualizeMode
              ? "Visualize {{name}}"
              : "Add {{name}} to comparison",
          { name: getUnitDisplayName(unit) },
        )}
        onClick={() => onToggle(unit.key)}
        className={`flex w-full flex-col gap-1 rounded border p-1.5 text-left transition-colors ${isSelected ? "border-amber-400 bg-amber-900/40" : "border-gray-700 bg-gray-900 hover:border-amber-500/70 hover:bg-gray-800"}`}
      >
        <span
          className="relative block w-full overflow-hidden rounded bg-gray-900"
          style={{ aspectRatio: "164 / 212" }}
        >
          {imageSrc ? (
            <img src={imageSrc} loading="lazy" decoding="async" className="h-full w-full object-cover" alt="" />
          ) : (
            <span className="flex h-full w-full items-center justify-center text-2xl text-gray-700">?</span>
          )}
          <span
            className={`absolute bottom-1 right-1 inline-flex h-6 w-6 items-center justify-center rounded-full border shadow-sm ${isSelected ? "border-amber-300 bg-amber-500 text-gray-950" : "border-gray-600 bg-gray-900/90 text-gray-200"}`}
          >
            {isSelected ? <IoCheckmark size={15} /> : <IoAdd size={15} />}
          </span>
        </span>
        <span className="flex min-h-8 items-start text-[13px] leading-tight text-gray-200">
          <UnitCasteBadge caste={unit.caste} />
          <span className="line-clamp-2">{getUnitDisplayName(unit)}</span>
        </span>
      </button>
    );
  },
);

type UnitViewerTabProps = {
  /** False while the tab is mounted but hidden, so rebuilds wait for the user to come back. */
  isActive?: boolean;
};

const UnitViewerTab = memo(({ isActive = true }: UnitViewerTabProps) => {
  const dispatch = useAppDispatch();
  const localized = useLocalizations();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const unitViewerMode = useAppSelector((state) => state.app.unitViewerMode);
  const unitViewerShowWireframe = useAppSelector((state) => state.app.unitViewerShowWireframe);
  const unitViewerUnsyncedAnimations = useAppSelector((state) => state.app.unitViewerUnsyncedAnimations);
  const unitViewerShowUnitCard = useAppSelector((state) => state.app.unitViewerShowUnitCard);
  const unitViewerShowModdedStats = useAppSelector((state) => state.app.unitViewerShowModdedStats);
  const isVisualizeMode = unitViewerMode === "visualize";
  const isModsMode = unitViewerMode === "mods";
  const isLookMode = unitViewerMode === "visualizeMods";
  const isSingleSelection = unitViewerMode !== "compare";
  const mods = useAppSelector((state) => state.app.currentPreset.mods);
  const enabledMods = useMemo(() => mods.filter((mod) => mod.isEnabled), [mods]);
  const signature = enabledMods
    .map((mod) => `${mod.path}:${mod.loadOrder ?? ""}:${mod.lastChangedLocal ?? ""}:${mod.lastChanged ?? ""}`)
    .join("|");
  // While hidden this stays at the signature the tab last saw, so enabling a mod elsewhere queues the
  // catalog rebuild instead of running it; switching back releases the current signature.
  const signatureToLoad = useDeferredWhileInactive(isActive, signature);
  const enabledModsRef = useRef(enabledMods);
  useLayoutEffect(() => {
    enabledModsRef.current = enabledMods;
  });
  const [groups, setGroups] = useState<UnitViewerCatalogGroup[]>([]);
  const [unitGroups, setUnitGroups] = useState<UnitViewerUiGroup[]>([]);
  const [constants, setConstants] = useState<UnitViewerConstants>();
  const [sessionId, setSessionId] = useState<string>();
  const sessionIdRef = useRef<string>(undefined);
  const [sessionRefreshToken, setSessionRefreshToken] = useState(0);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [filter, setFilter] = useState("");
  const [unitModFilter, setUnitModFilter] = useState(ALL_UNIT_MODS);
  const [unitChangeFilter, setUnitChangeFilter] = useState<UnitChangeFilter>("modifiedAndNew");
  const [unitLookFilter, setUnitLookFilter] = useState<UnitLookFilter>("changed");
  /** The units whose looks the mods change, found once per session when the tab is first opened. */
  const [lookScan, setLookScan] = useState<{
    sessionId: string;
    units?: Record<string, string[]>;
    error?: string;
  }>();
  const lookScanRequestedRef = useRef<string>(undefined);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [details, setDetails] = useState<Record<string, UnitViewerUnitModel>>({});
  const [icons, setIcons] = useState<Record<string, Record<string, string>>>({});
  const [statIcons, setStatIcons] = useState<Record<string, string>>({});
  const [loadingKeys, setLoadingKeys] = useState<Set<string>>(new Set());
  const [context, setContext] = useState<UnitViewerContext>(DEFAULT_CONTEXT);
  const [comparison, setComparison] = useState<ComparisonSelection>("first");
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(false);
  const [isRosterOpen, setIsRosterOpen] = useState(false);
  const [previewViewId, setPreviewViewId] = useState("");
  const [rosterGroupKey, setRosterGroupKey] = useState<string>();
  const [loadingCards, setLoadingCards] = useState(false);
  const [modVariants, setModVariants] = useState<{
    unitKey: string;
    sessionId: string;
    response?: UnitViewerModVariantsResponse;
    error?: string;
  }>();
  const localizedRef = useRef(localized);
  useLayoutEffect(() => {
    localizedRef.current = localized;
  });
  const changeFilterLabels: Record<UnitChangeFilter, string> = {
    modifiedAndNew: localized.unitViewerChangeModifiedAndNew || "Modified and new",
    modified: localized.unitViewerChangeModified || "Only modified",
    new: localized.unitViewerChangeNew || "Only new",
    all: localized.unitViewerAll || "All",
  };
  const fatigueLabels: Record<UnitViewerFatigue, string> = {
    threshold_fresh: localized.unitViewerFresh || FATIGUE_LABELS.threshold_fresh,
    threshold_active: localized.unitViewerActive || FATIGUE_LABELS.threshold_active,
    threshold_winded: localized.unitViewerWinded || FATIGUE_LABELS.threshold_winded,
    threshold_tired: localized.unitViewerTired || FATIGUE_LABELS.threshold_tired,
    threshold_very_tired: localized.unitViewerVeryTired || FATIGUE_LABELS.threshold_very_tired,
    threshold_exhausted: localized.unitViewerExhausted || FATIGUE_LABELS.threshold_exhausted,
  };

  /**
   * A unit card is addressed, not fetched: the asset protocol resolves it out of the session's packs
   * and Chromium owns the decoded image. What used to be held here was the base64 of every card in a
   * subculture at once.
   */
  const cardImageSrc = useCallback(
    (assetPath: string | undefined) => (sessionId && assetPath ? unitAssetUrl(sessionId, assetPath) : undefined),
    [sessionId],
  );

  const recoverMissingSession = useCallback((failedSessionId: string) => {
    if (sessionIdRef.current !== failedSessionId) return false;
    sessionIdRef.current = undefined;
    setSessionId(undefined);
    setDetails({});
    setIcons({});
    setStatIcons({});
    setLoadingKeys(new Set());
    setModVariants(undefined);
    setLookScan(undefined);
    setError(undefined);
    setSessionRefreshToken((token) => token + 1);
    return true;
  }, []);

  const toggleSelectedUnit = useCallback(
    (unitKey: string) => {
      setSelectedKeys((keys) => {
        if (keys.includes(unitKey)) return keys.filter((key) => key !== unitKey);
        return isSingleSelection ? [unitKey] : [...keys, unitKey];
      });
    },
    [isSingleSelection],
  );

  const changeUnitViewerMode = useCallback(
    (mode: UnitViewerMode) => {
      dispatch(setUnitViewerMode(mode));
      if (mode !== "compare") setSelectedKeys((keys) => keys.slice(0, 1));
      // Units a mod adds have no vanilla model to show.
      if (mode === "visualizeMods") {
        const added = new Set(
          groups.flatMap((group) => group.units.filter((unit) => unit.addedBy).map((unit) => unit.key)),
        );
        setSelectedKeys((keys) => keys.filter((key) => !added.has(key)));
        setUnitModFilter((value) => (value === VANILLA_UNIT_MODS ? ALL_UNIT_MODS : value));
      }
    },
    [dispatch, groups],
  );

  useEffect(() => {
    if (currentGame !== "wh3") return;
    let cancelled = false;
    sessionIdRef.current = undefined;
    setSessionId(undefined);
    setLoadingKeys(new Set());
    setLoading(true);
    setError(undefined);
    window.api
      ?.getUnitViewerCatalog(enabledModsRef.current)
      .then((result) => {
        if (cancelled) return;
        if (!result?.success || !result.sessionId || !result.groups || !result.constants) {
          setError(result?.error || localizedRef.current.unitViewerLoadFailed || "Failed to load Unit Viewer");
          setGroups([]);
          return;
        }
        sessionIdRef.current = result.sessionId;
        setSessionId(result.sessionId);
        setGroups(result.groups);
        setUnitGroups(result.unitGroups || []);
        setConstants(result.constants);
        setStatIcons(result.statIcons || {});
        setCollapsed((current) =>
          Object.fromEntries(result.groups!.map((group) => [group.key, current[group.key] ?? true])),
        );
        const available = new Set(result.groups.flatMap((group) => group.units.map((unit) => unit.key)));
        setSelectedKeys((keys) => keys.filter((key) => available.has(key)));
        setDetails({});
        setIcons({});
      })
      .catch((reason) => {
        if (!cancelled)
          setError(
            reason instanceof Error
              ? reason.message
              : localizedRef.current.unitViewerLoadFailed || "Failed to load Unit Viewer",
          );
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // `signatureToLoad` already encodes every enabled mod's path, load order and change stamps, so it
    // is the dependency that matters. Depending on `enabledMods` too rebuilt the catalog every time
    // pack reading handed Redux a fresh mods array, and each rebuild reads packs again — a loop.
  }, [currentGame, sessionRefreshToken, signatureToLoad]);

  useEffect(() => {
    if (!sessionId) return;
    const requestedSessionId = sessionId;
    for (const key of selectedKeys) {
      if (details[key] || loadingKeys.has(key)) continue;
      setLoadingKeys((current) => new Set(current).add(key));
      window.api
        ?.getUnitViewerDetails(requestedSessionId, key)
        .then((result) => {
          if (!result?.success || !result.unit)
            throw new Error(
              result?.error ||
                formatLocalized(localizedRef.current.unitViewerDetailsLoadFailed, "Failed to load {{key}}", { key }),
            );
          if (sessionIdRef.current !== requestedSessionId) return;
          setDetails((current) => ({ ...current, [key]: result.unit! }));
          setIcons((current) => ({ ...current, [key]: result.icons || {} }));
        })
        .catch((reason) => {
          const message =
            reason instanceof Error
              ? reason.message
              : formatLocalized(localizedRef.current.unitViewerDetailsLoadFailed, "Failed to load {{key}}", { key });
          if (isMissingUnitViewerSessionError(message) && recoverMissingSession(requestedSessionId)) return;
          if (sessionIdRef.current === requestedSessionId) setError(message);
        })
        .finally(() =>
          setLoadingKeys((current) => {
            const next = new Set(current);
            next.delete(key);
            return next;
          }),
        );
    }
  }, [details, loadingKeys, recoverMissingSession, selectedKeys, sessionId]);

  const wantsModVariants = isModsMode || (isVisualizeMode && unitViewerShowUnitCard && unitViewerShowModdedStats);
  const modVariantsKey = wantsModVariants && selectedKeys.length === 1 ? selectedKeys[0] : undefined;
  useEffect(() => {
    if (!sessionId || !modVariantsKey) return;
    const request = { unitKey: modVariantsKey, sessionId };
    let cancelled = false;
    const fail = (message: string) => {
      if (cancelled || sessionIdRef.current !== request.sessionId) return;
      if (isMissingUnitViewerSessionError(message) && recoverMissingSession(request.sessionId)) return;
      setModVariants({ ...request, error: message });
    };
    const fallback = () =>
      formatLocalized(localizedRef.current.unitViewerDetailsLoadFailed, "Failed to load {{key}}", {
        key: request.unitKey,
      });
    window.api
      ?.getUnitViewerModVariants(request.sessionId, request.unitKey)
      .then((response) => {
        if (!response?.success || !response.vanilla || !response.mods) return fail(response?.error || fallback());
        if (!cancelled && sessionIdRef.current === request.sessionId) setModVariants({ ...request, response });
      })
      .catch((reason) => fail(reason instanceof Error ? reason.message : fallback()));
    return () => {
      cancelled = true;
    };
  }, [modVariantsKey, recoverMissingSession, sessionId]);

  useEffect(() => {
    if (!sessionId || !isLookMode || !isActive || lookScanRequestedRef.current === sessionId) return;
    const requested = sessionId;
    lookScanRequestedRef.current = requested;
    const fail = (message: string) => {
      if (sessionIdRef.current !== requested) return;
      if (isMissingUnitViewerSessionError(message) && recoverMissingSession(requested)) return;
      setLookScan({ sessionId: requested, error: message });
    };
    setLookScan({ sessionId: requested });
    window.api
      ?.getUnitViewerLookChanges(requested)
      .then((response) => {
        if (!response?.success || !response.units) return fail(response?.error || "Failed to find changed units");
        if (sessionIdRef.current === requested) setLookScan({ sessionId: requested, units: response.units });
      })
      .catch((reason) => fail(reason instanceof Error ? reason.message : "Failed to find changed units"));
  }, [isActive, isLookMode, recoverMissingSession, sessionId]);
  const shownLookScan = lookScan && lookScan.sessionId === sessionId ? lookScan : undefined;
  const lookChanges = shownLookScan?.units;

  const unitModOptions = useMemo(
    () =>
      enabledMods
        .filter((mod) =>
          isLookMode
            ? Object.values(lookChanges ?? {}).some((paths) => paths.includes(mod.path))
            : groups.some((group) =>
                group.units.some(
                  (unit) => unit.originPackPath === mod.path || (isModsMode && modTouchesUnit(unit, mod.path)),
                ),
              ),
        )
        .map((mod) => ({ value: mod.path, label: getModLabel(mod) })),
    [enabledMods, groups, isLookMode, isModsMode, lookChanges],
  );

  useEffect(() => {
    if (
      unitModFilter === ALL_UNIT_MODS ||
      unitModFilter === VANILLA_UNIT_MODS ||
      unitModOptions.some((mod) => mod.value === unitModFilter)
    )
      return;
    setUnitModFilter(ALL_UNIT_MODS);
  }, [unitModFilter, unitModOptions]);

  const activeChangeFilter = isModsMode ? unitChangeFilter : undefined;
  const groupsForModFilter = useMemo(() => {
    if (isLookMode)
      return groups
        .map((group) => ({
          ...group,
          units: group.units.filter((unit) => matchesLookFilters(unit, unitModFilter, unitLookFilter, lookChanges)),
        }))
        .filter((group) => group.units.length > 0);
    if (unitModFilter === ALL_UNIT_MODS && (!activeChangeFilter || activeChangeFilter === "all")) return groups;
    return groups
      .map((group) => ({
        ...group,
        units: group.units.filter((unit) => matchesUnitFilters(unit, unitModFilter, activeChangeFilter)),
      }))
      .filter((group) => group.units.length > 0);
  }, [activeChangeFilter, groups, isLookMode, lookChanges, unitLookFilter, unitModFilter]);
  // By mod mode filters by default, so say why the list is empty.
  const noUnitsForFilters = (isModsMode || isLookMode) && groups.length > 0 && groupsForModFilter.length === 0;
  const lookScanNote = !isLookMode
    ? undefined
    : shownLookScan?.error
      ? localized.unitViewerLookScanFailed || "Could not find the changed units, so all units are listed."
      : lookChanges
        ? undefined
        : localized.unitViewerFindingLooks || "Finding units whose looks changed. All units are listed meanwhile.";
  const previewMods = useMemo(
    () => enabledMods.map(({ name, path, loadOrder }) => ({ name, path, loadOrder })),
    [enabledMods],
  );
  const noUnitsForFiltersText = localized.unitViewerNoUnitsForFilters || "No units match these filters.";

  const filterLower = filter.trim().toLowerCase();
  const browserRows = useMemo(() => {
    const rows: BrowserRow[] = [];
    for (const group of groupsForModFilter) {
      const filteredUnits = filterLower
        ? group.units.filter((unit) =>
            `${getUnitDisplayName(unit)} ${unit.key} ${unit.category} ${unit.caste}`
              .toLowerCase()
              .includes(filterLower),
          )
        : group.units;
      if (filteredUnits.length === 0 && !group.name.toLowerCase().includes(filterLower)) continue;
      rows.push({ kind: "group", group: { ...group, units: filteredUnits } });
      if (collapsed[group.key] === false || filterLower) {
        for (const section of groupUnitsIntoSections(filteredUnits, unitGroups)) {
          const sectionRowKey = sectionRowKeyOf(group.key, section.key);
          rows.push({ kind: "section", sectionRowKey, name: section.name, unitCount: section.units.length });
          // Sections open by default: the subculture above them is the collapse the user asked for.
          if (collapsed[sectionRowKey] !== true || filterLower) {
            for (const unit of section.units) rows.push({ kind: "unit", groupKey: group.key, unit });
          }
        }
      }
    }
    return rows;
  }, [collapsed, filterLower, groupsForModFilter, unitGroups]);

  const rosterGroup = useMemo(
    () => groupsForModFilter.find((group) => group.key === rosterGroupKey) || groupsForModFilter[0],
    [groupsForModFilter, rosterGroupKey],
  );

  // Card paths in the order the panel lays them out, so the first page fills the top of the scroll.
  const rosterCardPaths = useMemo(() => {
    if (!rosterGroup) return [];
    return Array.from(
      new Set(
        groupUnitsIntoSections(rosterGroup.units, unitGroups)
          .flatMap((section) => section.units)
          .map((unit) => unit.unitCardPath)
          .filter((path): path is string => !!path),
      ),
    );
  }, [rosterGroup, unitGroups]);

  /**
   * The cards are read out of the packs up front, then drawn from their URLs.
   *
   * Only the reading is worth batching: one pass resolves a whole subculture with a single read per
   * pack, where letting each `<img>` arrive on its own would re-read the packs a card at a time. The
   * images themselves never travel through here.
   */
  useEffect(() => {
    if (!isRosterOpen || !sessionId || !rosterGroup) return;
    if (rosterCardPaths.length === 0) return;
    const requestedSessionId = sessionId;
    let cancelled = false;
    setLoadingCards(true);
    window.api
      ?.prewarmUnitViewerAssets(requestedSessionId, rosterCardPaths)
      .then((result) => {
        if (cancelled || sessionIdRef.current !== requestedSessionId) return;
        if (!result?.success && result?.error && isMissingUnitViewerSessionError(result.error)) {
          recoverMissingSession(requestedSessionId);
        }
      })
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) setLoadingCards(false);
      });
    return () => {
      cancelled = true;
    };
  }, [isRosterOpen, recoverMissingSession, rosterCardPaths, rosterGroup, sessionId]);

  const rosterSections = useMemo(() => {
    if (!rosterGroup) return [];
    const units = filterLower
      ? rosterGroup.units.filter((unit) =>
          `${getUnitDisplayName(unit)} ${unit.key} ${unit.category} ${unit.caste}`.toLowerCase().includes(filterLower),
        )
      : rosterGroup.units;
    return groupUnitsIntoSections(units, unitGroups);
  }, [filterLower, rosterGroup, unitGroups]);

  useEffect(() => {
    if (!isRosterOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setIsRosterOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isRosterOpen]);

  const calculated = useMemo(() => {
    if (!constants) return {} as Record<string, UnitViewerCalculatedStats>;
    return Object.fromEntries(
      Object.entries(details).map(([key, unit]) => [key, calculateUnitViewerStats(unit, constants, context)]),
    );
  }, [constants, context, details]);
  const unitNames = useMemo(
    () => new Map(groups.flatMap((group) => group.units.map((unit) => [unit.key, getUnitDisplayName(unit)] as const))),
    [groups],
  );

  useEffect(() => {
    if (!comparison.startsWith("unit:")) return;
    const comparisonKey = comparison.slice("unit:".length);
    if (!selectedKeys.includes(comparisonKey)) setComparison("first");
  }, [comparison, selectedKeys]);

  const previewUnitKey = selectedKeys.length === 1 ? selectedKeys[0] : undefined;
  useEffect(() => {
    setPreviewViewId("");
  }, [previewUnitKey]);

  const getComparisonKey = (unitKey: string, index: number) => {
    let comparisonKey: string | undefined;
    if (comparison === "first") comparisonKey = selectedKeys[0];
    else if (comparison === "left") comparisonKey = index > 0 ? selectedKeys[index - 1] : undefined;
    else comparisonKey = comparison.slice("unit:".length);
    return comparisonKey === unitKey ? undefined : comparisonKey;
  };

  const moveSelectedUnit = (index: number, offset: -1 | 1) => {
    setSelectedKeys((keys) => {
      const destination = index + offset;
      if (index < 0 || destination < 0 || destination >= keys.length) return keys;
      const next = [...keys];
      [next[index], next[destination]] = [next[destination], next[index]];
      return next;
    });
  };

  const renderBrowserRow = ({ index, key, style }: ListRowProps) => {
    const row = browserRows[index];
    if (row.kind === "group") {
      const isCollapsed = collapsed[row.group.key] !== false && !filterLower;
      return (
        <button
          key={key}
          style={style}
          type="button"
          className="flex w-full items-center gap-1 border-b border-gray-800 bg-gray-900 px-2 text-left text-sm font-semibold text-amber-100 hover:bg-gray-800"
          onClick={() => setCollapsed((current) => ({ ...current, [row.group.key]: current[row.group.key] === false }))}
        >
          {isCollapsed ? <IoChevronForward /> : <IoChevronDown />}
          <span className="truncate">{row.group.name}</span>
          <span className="ml-auto text-xs text-gray-500">{row.group.units.length}</span>
        </button>
      );
    }
    if (row.kind === "section") {
      const isCollapsed = collapsed[row.sectionRowKey] === true && !filterLower;
      return (
        <button
          key={key}
          style={style}
          type="button"
          className="flex w-full items-center gap-1 border-b border-gray-800/60 bg-gray-900/50 px-4 text-left text-xs font-semibold uppercase tracking-wide text-gray-300 hover:bg-gray-800"
          onClick={() =>
            setCollapsed((current) => ({ ...current, [row.sectionRowKey]: current[row.sectionRowKey] !== true }))
          }
        >
          {isCollapsed ? <IoChevronForward /> : <IoChevronDown />}
          <span className="truncate">{row.name}</span>
          <span className="ml-auto text-xs font-normal normal-case text-gray-500">{row.unitCount}</span>
        </button>
      );
    }
    const isSelected = selectedKeys.includes(row.unit.key);
    return (
      <button
        key={key}
        style={style}
        type="button"
        aria-label={getUnitDisplayName(row.unit)}
        className={`flex w-full items-center border-b border-gray-800/60 px-7 text-left text-sm ${isSelected ? "bg-amber-900/60 text-amber-100" : "bg-neutral-800 text-gray-300 hover:bg-gray-700"}`}
        title={row.unit.key}
        onClick={() => toggleSelectedUnit(row.unit.key)}
      >
        <UnitCasteBadge caste={row.unit.caste} />
        <span className="truncate">{row.unit.name}</span>
        {row.unit.mountName && <span className="ml-1 shrink-0 text-gray-400">({row.unit.mountName})</span>}
      </button>
    );
  };

  const getModName = useCallback(
    (path: string) => {
      const mod = enabledMods.find((candidate) => candidate.path === path);
      return mod ? getModLabel(mod) : getModLabel({ name: path.split(/[\\/]/).pop() || path });
    },
    [enabledMods],
  );
  const shownModVariants =
    modVariants && modVariants.unitKey === modVariantsKey && modVariants.sessionId === sessionId
      ? modVariants
      : undefined;
  const vanillaVariant = shownModVariants?.response?.vanilla;
  const modSteps = shownModVariants?.response?.mods;
  const modHistory = useMemo(
    () =>
      vanillaVariant && modSteps ? getModHistory({ vanilla: vanillaVariant, mods: modSteps }, context) : undefined,
    [context, modSteps, vanillaVariant],
  );
  const addedByCaption = modHistory?.addedBy
    ? formatLocalized(localized.unitViewerAddedBy, "Added by {{name}}", { name: getModName(modHistory.addedBy) })
    : undefined;

  const renderModCards = () => {
    if (!modVariantsKey || !shownModVariants)
      return <CardNotice>{localized.unitViewerLoadingUnit || "Loading unit…"}</CardNotice>;
    if (!vanillaVariant || !modSteps)
      return (
        <CardNotice>
          <span className="text-red-300">{shownModVariants.error}</span>
        </CardNotice>
      );
    const cardIcons = { ...statIcons, ...(shownModVariants.response?.icons || {}) };
    const vanillaStats = vanillaVariant.unit
      ? calculateUnitViewerStats(vanillaVariant.unit, vanillaVariant.constants, context)
      : undefined;
    const card = (variant: UnitViewerVariant, caption: string, key: string, isVanilla?: boolean) => {
      if (!variant.unit)
        return (
          <CardNotice key={key} caption={caption}>
            {localized.unitViewerNotWithModAlone || "This unit does not exist with this mod alone."}
          </CardNotice>
        );
      return (
        <UnitCard
          key={key}
          unit={variant.unit}
          stats={calculateUnitViewerStats(variant.unit, variant.constants, context)}
          compareUnit={isVanilla ? undefined : vanillaVariant.unit}
          compareStats={isVanilla ? undefined : vanillaStats}
          statIconPaths={constants?.statIconPaths || {}}
          icons={cardIcons}
          imageSrc={cardImageSrc(variant.unit.unitCardPath)}
          getModName={getModName}
          caption={caption}
          warning={
            variant.missingData
              ? localized.unitViewerMissingModData ||
                "This unit uses data that is missing with this mod alone. Another enabled mod has it."
              : undefined
          }
        />
      );
    };
    // The mod list order: the last applied mod is the first in the list.
    const changing = getChangingMods({ vanilla: vanillaVariant, mods: modSteps }, context).reverse();
    return (
      <>
        {vanillaVariant.unit && card(vanillaVariant, localized.unitViewerVanilla || "Vanilla", "vanilla", true)}
        {changing.map((mod) =>
          card(mod.alone, mod.path === modHistory?.addedBy ? addedByCaption! : getModName(mod.path), `mod:${mod.path}`),
        )}
        {changing.length === 0 && (
          <CardNotice>{localized.unitViewerNoModChanges || "No enabled mod changes this unit."}</CardNotice>
        )}
      </>
    );
  };

  const previewUnit = selectedKeys.length === 1 ? details[selectedKeys[0]] : undefined;
  const previewViews = useMemo(() => getPreviewViews(previewUnit?.visualParts ?? []), [previewUnit?.visualParts]);
  const previewView = previewViews.find((view) => view.id === previewViewId) ?? previewViews[0];
  const previewPrimaryPart = previewView?.parts[0] ?? previewUnit?.visualParts?.[0];
  const previewCompanions = useMemo(
    () => (previewUnit ? getPreviewCompanions(previewView, previewPrimaryPart, previewUnit) : undefined),
    [previewView, previewPrimaryPart, previewUnit],
  );

  if (currentGame !== "wh3")
    return (
      <div className="px-6 py-4 text-gray-300">
        {localized.unitViewerOnlyWarhammer3 || "Unit Viewer is available only for Warhammer 3."}
      </div>
    );
  const visibleUnitCardKeys =
    isModsMode || isLookMode || (isVisualizeMode && !unitViewerShowUnitCard) ? [] : selectedKeys;

  // Base surfaces use neutral-800: the app body colour (index.css) they showed through before
  // Tailwind 3.3 made the gray-950 shade resolve.
  return (
    <div className="fixed bottom-0 left-12 right-0 top-8 flex overflow-hidden bg-neutral-800 text-white">
      <aside className="flex w-[330px] shrink-0 flex-col border-r border-gray-700">
        <div className="p-3">
          <div className="mb-2 flex items-center gap-2">
            <h1 className="text-lg font-semibold text-amber-100">{localized.unitViewerTab || "Unit Viewer"}</h1>
            <div className="ml-auto flex overflow-hidden rounded border border-gray-700">
              <button
                type="button"
                aria-label={localized.unitViewerBrowseListAria || "Browse units as a list"}
                aria-pressed={!isRosterOpen}
                title={localized.unitViewerListBrowserTitle || "List browser"}
                onClick={() => setIsRosterOpen(false)}
                className={`px-2 py-1 ${isRosterOpen ? "bg-gray-900 text-gray-400 hover:text-white" : "bg-amber-700 text-white"}`}
              >
                <IoList size={16} />
              </button>
              <button
                type="button"
                aria-label={localized.unitViewerBrowseCardsAria || "Browse unit cards by category"}
                aria-pressed={isRosterOpen}
                title={localized.unitViewerCardBrowserTitle || "Card browser"}
                onClick={() => setIsRosterOpen(true)}
                className={`px-2 py-1 ${isRosterOpen ? "bg-amber-700 text-white" : "bg-gray-900 text-gray-400 hover:text-white"}`}
              >
                <IoGrid size={16} />
              </button>
            </div>
          </div>
          <label className="mb-2 flex items-center gap-2 text-xs text-gray-400">
            <span className="shrink-0">{localized.unitViewerFilterByMod || "Filter by mod"}</span>
            <select
              value={unitModFilter}
              onChange={(event) => setUnitModFilter(event.target.value)}
              className="min-w-0 flex-1 rounded border border-gray-700 bg-gray-900 px-2 py-1.5 text-white"
            >
              <option value={ALL_UNIT_MODS}>{localized.unitViewerAll || "All"}</option>
              {!isLookMode && <option value={VANILLA_UNIT_MODS}>{localized.unitViewerVanilla || "Vanilla"}</option>}
              {unitModOptions.map((mod) => (
                <option key={mod.value} value={mod.value}>
                  {mod.label}
                </option>
              ))}
            </select>
          </label>
          <label className="flex items-center gap-2 rounded border border-gray-700 bg-gray-900 px-2">
            <IoSearch className="text-gray-500" />
            <input
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
              placeholder={localized.unitViewerSearchUnitsOrKeys || "Search units or keys"}
              className="w-full bg-transparent py-2 text-sm outline-hidden"
            />
          </label>
          {lookScanNote && <div className="mt-2 text-xs text-gray-400">{lookScanNote}</div>}
        </div>
        <div className="min-h-0 flex-1">
          {loading ? (
            <div className="p-4 text-sm text-gray-400">
              {localized.unitViewerLoadingUnits || "Loading units and enabled mods…"}
            </div>
          ) : error && groups.length === 0 ? (
            <div className="p-4 text-sm text-red-300">{error}</div>
          ) : noUnitsForFilters ? (
            <div className="p-4 text-sm text-gray-400">{noUnitsForFiltersText}</div>
          ) : (
            <AutoSizer>
              {({ height, width }) => (
                <List
                  width={width}
                  height={height}
                  rowCount={browserRows.length}
                  rowHeight={34}
                  rowRenderer={renderBrowserRow}
                  overscanRowCount={12}
                />
              )}
            </AutoSizer>
          )}
        </div>
      </aside>
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <div className="flex min-h-14 shrink-0 flex-wrap items-center gap-x-4 gap-y-2 border-b border-gray-700 bg-gray-900 px-4 py-2">
          <div
            className="flex rounded border border-gray-700 bg-gray-900 p-0.5"
            role="tablist"
            aria-label={localized.unitViewerMode || "Unit viewer mode"}
          >
            {(["visualize", "compare", "mods", "visualizeMods"] as const).map((mode) => (
              <button
                key={mode}
                type="button"
                role="tab"
                aria-selected={unitViewerMode === mode}
                onClick={() => changeUnitViewerMode(mode)}
                className={`rounded px-2 py-1 text-xs ${
                  unitViewerMode === mode
                    ? "bg-blue-800 text-gray-100"
                    : "text-gray-400 hover:bg-gray-800 hover:text-gray-200"
                }`}
              >
                {mode === "visualize"
                  ? localized.unitViewerVisualize || "Visualize"
                  : mode === "compare"
                    ? localized.unitViewerCompare || "Compare"
                    : mode === "mods"
                      ? localized.unitViewerByMod || "By mod"
                      : localized.unitViewerVisualizeByMod || "Visualize by mod"}
              </button>
            ))}
          </div>
          {isModsMode && (
            <label className="text-xs text-gray-400">
              {localized.unitViewerChangeFilter || "Units"}{" "}
              <select
                value={unitChangeFilter}
                onChange={(event) => setUnitChangeFilter(event.target.value as UnitChangeFilter)}
                disabled={unitModFilter === VANILLA_UNIT_MODS}
                className="ml-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white disabled:cursor-not-allowed disabled:opacity-50"
              >
                {UNIT_CHANGE_FILTERS.map((value) => (
                  <option key={value} value={value}>
                    {changeFilterLabels[value]}
                  </option>
                ))}
              </select>
            </label>
          )}
          {isLookMode && (
            <label className="text-xs text-gray-400">
              {localized.unitViewerChangeFilter || "Units"}{" "}
              <select
                value={unitLookFilter}
                onChange={(event) => setUnitLookFilter(event.target.value as UnitLookFilter)}
                disabled={unitModFilter !== ALL_UNIT_MODS || !lookChanges}
                className="ml-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white disabled:cursor-not-allowed disabled:opacity-50"
              >
                {UNIT_LOOK_FILTERS.map((value) => (
                  <option key={value} value={value}>
                    {value === "changed"
                      ? localized.unitViewerChangedLooks || "Changed looks"
                      : localized.unitViewerAll || "All"}
                  </option>
                ))}
              </select>
            </label>
          )}
          {!isLookMode && (
            <>
              <label className="text-xs text-gray-400">
                {localized.unitViewerUnitSize || "Unit Size"}{" "}
                <select
                  value={context.unitSize}
                  onChange={(event) =>
                    setContext((current) => ({ ...current, unitSize: event.target.value as UnitViewerUnitSize }))
                  }
                  className="ml-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
                >
                  {(["small", "medium", "large", "ultra"] as UnitViewerUnitSize[]).map((size) => (
                    <option key={size} value={size}>
                      {size[0].toUpperCase() + size.slice(1)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="text-xs text-gray-400">
                {localized.unitViewerRank || "Rank"}{" "}
                <select
                  value={context.rank}
                  onChange={(event) => setContext((current) => ({ ...current, rank: Number(event.target.value) }))}
                  className="ml-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
                >
                  {Array.from({ length: 10 }, (_, rank) => (
                    <option key={rank} value={rank}>
                      {rank}
                    </option>
                  ))}
                </select>
              </label>
              <label className="text-xs text-gray-400">
                {localized.unitViewerVigour || "Vigour"}{" "}
                <select
                  value={context.fatigue}
                  onChange={(event) =>
                    setContext((current) => ({ ...current, fatigue: event.target.value as UnitViewerFatigue }))
                  }
                  className="ml-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
                >
                  {Object.entries(fatigueLabels).map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
              </label>
            </>
          )}
          {isVisualizeMode && (
            <>
              <label className="flex items-center gap-1 text-xs text-gray-400">
                <input
                  type="checkbox"
                  checked={unitViewerShowUnitCard}
                  onChange={(event) => dispatch(setUnitViewerShowUnitCard(event.target.checked))}
                  className="h-3.5 w-3.5 accent-blue-500"
                />
                {localized.unitViewerShowUnitCard || "Show unit card"}
              </label>
              {unitViewerShowUnitCard && (
                <label className="flex items-center gap-1 text-xs text-gray-400">
                  <input
                    type="checkbox"
                    checked={unitViewerShowModdedStats}
                    onChange={(event) => dispatch(setUnitViewerShowModdedStats(event.target.checked))}
                    className="h-3.5 w-3.5 accent-blue-500"
                  />
                  {localized.unitViewerShowModdedStats || "Modded stats"}
                </label>
              )}
            </>
          )}
          {(isVisualizeMode || isLookMode) && (
            <>
              <label className="flex items-center gap-1 text-xs text-gray-400">
                <input
                  type="checkbox"
                  checked={unitViewerShowWireframe}
                  onChange={(event) => dispatch(setUnitViewerShowWireframe(event.target.checked))}
                  className="h-3.5 w-3.5 accent-blue-500"
                />
                {localized.unitViewerShowWireframe || "Show wireframe"}
              </label>
              <label className="flex items-center gap-1 text-xs text-gray-400">
                <input
                  type="checkbox"
                  checked={unitViewerUnsyncedAnimations}
                  onChange={(event) => dispatch(setUnitViewerUnsyncedAnimations(event.target.checked))}
                  className="h-3.5 w-3.5 accent-blue-500"
                />
                {localized.unitViewerUnsyncedAnimations || "Unsynced Anims"}
              </label>
            </>
          )}
          {unitViewerMode === "compare" && (
            <label className="text-xs text-gray-400">
              {localized.unitViewerComparison || "Comparison"}{" "}
              <select
                value={comparison}
                onChange={(event) => setComparison(event.target.value as ComparisonSelection)}
                className="ml-1 max-w-52 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
              >
                <option value="first">{localized.unitViewerCompareToFirst || "Compare to first"}</option>
                {selectedKeys.map((key) => (
                  <option key={key} value={`unit:${key}`}>
                    {formatLocalized(localized.unitViewerCompareTo, "Compare to {{name}}", {
                      name: details[key]?.name || unitNames.get(key) || key,
                    })}
                  </option>
                ))}
                <option value="left">{localized.unitViewerCompareToLeft || "Compare to left position"}</option>
              </select>
            </label>
          )}
          <span className="ml-auto text-xs text-gray-500">
            {formatLocalized(localized.unitViewerSelected, "{{count}} selected", { count: selectedKeys.length })}
          </span>
        </div>
        {error && groups.length > 0 && (
          <div className="border-b border-red-900 bg-red-950/70 px-4 py-2 text-sm text-red-200">{error}</div>
        )}
        {isVisualizeMode && shownModVariants?.error && (
          <div className="border-b border-red-900 bg-red-950/70 px-4 py-2 text-sm text-red-200">
            {shownModVariants.error}
          </div>
        )}
        <div className="min-h-0 flex-1 overflow-auto p-4">
          {selectedKeys.length === 0 ? (
            <div className="flex h-full items-center justify-center text-gray-500">
              {isVisualizeMode
                ? localized.unitViewerSelectUnitToVisualize || "Select a unit from the roster to visualize it."
                : isLookMode
                  ? localized.unitViewerSelectUnitForLooks ||
                    "Select a unit from the roster to see it from vanilla and from the mods."
                  : isModsMode
                    ? localized.unitViewerSelectUnitForMods ||
                      "Select a unit from the roster to see what each mod changes."
                    : localized.unitViewerSelectUnits || "Select units from the roster to compare them."}
            </div>
          ) : (
            <div className="flex items-start gap-3">
              {isModsMode && renderModCards()}
              {isLookMode && sessionId && selectedKeys.length === 1 && (
                <LookComparison
                  sessionId={sessionId}
                  unitKey={selectedKeys[0]}
                  unit={previewUnit}
                  changingMods={lookChanges?.[selectedKeys[0]]}
                  scanDone={!!lookChanges}
                  enabledMods={previewMods}
                  getModName={getModName}
                  isActive={isActive}
                  showWireframe={unitViewerShowWireframe}
                  unsyncedAnimations={unitViewerUnsyncedAnimations}
                  onError={(failedSession, message) =>
                    isMissingUnitViewerSessionError(message) && recoverMissingSession(failedSession)
                  }
                />
              )}
              {visibleUnitCardKeys.map((key, index) => {
                const unit = details[key];
                const stats = calculated[key];
                if (!unit || !stats)
                  return <CardNotice key={key}>{localized.unitViewerLoadingUnit || "Loading unit…"}</CardNotice>;
                const comparisonKey = getComparisonKey(key, index);
                return (
                  <UnitCard
                    key={key}
                    unit={unit}
                    stats={stats}
                    compareUnit={comparisonKey ? details[comparisonKey] : undefined}
                    compareStats={comparisonKey ? calculated[comparisonKey] : undefined}
                    statIconPaths={constants?.statIconPaths || {}}
                    icons={{ ...statIcons, ...(icons[key] || {}) }}
                    imageSrc={cardImageSrc(details[key]?.unitCardPath)}
                    modHistory={isVisualizeMode ? modHistory : undefined}
                    getModName={getModName}
                    caption={isVisualizeMode ? addedByCaption : undefined}
                    onRemove={() => setSelectedKeys((keys) => keys.filter((unitKey) => unitKey !== key))}
                    onMoveLeft={index > 0 ? () => moveSelectedUnit(index, -1) : undefined}
                    onMoveRight={index < selectedKeys.length - 1 ? () => moveSelectedUnit(index, 1) : undefined}
                  />
                );
              })}
              {isVisualizeMode && previewUnit?.variantMeshPath && (
                <section
                  aria-label="Unit render preview"
                  className="sticky top-0 h-[calc(100vh-8rem)] min-h-[420px] min-w-[360px] flex-1 overflow-hidden rounded border border-gray-600 bg-gray-950 shadow-xl"
                >
                  {previewViews.length > 1 && (
                    <select
                      aria-label="Preview view"
                      value={previewView?.id}
                      onChange={(event) => setPreviewViewId(event.target.value)}
                      className="absolute right-2 top-2 z-10 h-8 rounded border border-gray-600 bg-gray-900/90 px-2 text-xs text-gray-200 shadow-sm hover:border-blue-400 hover:text-white focus:border-blue-400 focus:outline-hidden"
                    >
                      {previewViews.map((view) => (
                        <option key={view.id} value={view.id}>
                          {view.label}
                        </option>
                      ))}
                    </select>
                  )}
                  <Suspense
                    fallback={
                      <div className="flex h-full items-center justify-center text-sm text-gray-400">
                        Loading preview…
                      </div>
                    }
                  >
                    <VisualsModelPreview
                      assetPath={previewPrimaryPart?.variantMeshPath ?? previewUnit.variantMeshPath}
                      animationProfile={
                        previewPrimaryPart
                          ? getPartAnimationProfile(previewPrimaryPart, previewUnit)
                          : getUnitViewerAnimationProfile(previewUnit)
                      }
                      companionModels={previewCompanions}
                      primaryModelRole={previewPrimaryPart?.role}
                      primaryModelCount={previewPrimaryPart?.count}
                      primaryAnimationTable={previewPrimaryPart?.animationTable}
                      isActive={isActive}
                      variantMeshSessionId={sessionId}
                      showWireframe={unitViewerShowWireframe}
                      unsyncedAnimations={unitViewerUnsyncedAnimations}
                      unitVariantContext={previewUnit.painterVariantContext}
                      enablePainting
                    />
                  </Suspense>
                </section>
              )}
            </div>
          )}
        </div>
      </main>
      {isRosterOpen && (
        <div
          role="dialog"
          aria-label={localized.unitViewerCardBrowserAria || "Unit card browser"}
          className="absolute inset-0 z-40 flex flex-col bg-neutral-800"
        >
          <div className="flex min-h-14 shrink-0 flex-wrap items-center gap-x-4 gap-y-2 border-b border-gray-700 bg-gray-900 px-4 py-2">
            <h2 className="text-lg font-semibold text-amber-100">{localized.unitViewerCardsTitle || "Unit Cards"}</h2>
            <label className="text-xs text-gray-400">
              {localized.unitViewerFactionGroup || "Faction Group"}{" "}
              <select
                aria-label={localized.unitViewerSubculture || "Subculture"}
                value={rosterGroup?.key || ""}
                onChange={(event) => setRosterGroupKey(event.target.value)}
                className="ml-1 max-w-72 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
              >
                {(isModsMode || isLookMode ? groupsForModFilter : groups).map((group) => (
                  <option key={group.key} value={group.key}>
                    {group.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex min-w-52 items-center gap-2 rounded border border-gray-700 bg-gray-800 px-2">
              <IoSearch className="text-gray-500" />
              <input
                value={filter}
                onChange={(event) => setFilter(event.target.value)}
                placeholder={localized.unitViewerSearchUnitsOrKeys || "Search units or keys"}
                aria-label={localized.unitViewerSearchCardsAria || "Search unit cards"}
                className="w-full bg-transparent py-1 text-sm outline-hidden"
              />
            </label>
            {loadingCards && (
              <span className="text-xs text-gray-400">{localized.unitViewerLoadingCards || "Loading unit cards…"}</span>
            )}
            <span className="ml-auto text-xs text-gray-500">
              {formatLocalized(localized.unitViewerSelected, "{{count}} selected", { count: selectedKeys.length })}
            </span>
            <button
              type="button"
              onClick={() => setIsRosterOpen(false)}
              aria-label={localized.unitViewerCloseCardsAria || "Close unit card browser"}
              className="flex items-center gap-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-sm text-gray-200 hover:border-amber-500 hover:text-white"
            >
              <IoClose size={18} /> {localized.unitViewerClose || "Close"}
            </button>
          </div>
          <div className="min-h-0 flex-1 overflow-auto p-4">
            {loading ? (
              <div className="text-sm text-gray-400">
                {localized.unitViewerLoadingUnits || "Loading units and enabled mods…"}
              </div>
            ) : rosterSections.length === 0 ? (
              <div className="flex h-full items-center justify-center text-gray-500">
                {noUnitsForFilters
                  ? noUnitsForFiltersText
                  : localized.unitViewerNoUnitsMatch || "No units match the current search."}
              </div>
            ) : (
              rosterSections.map((section) => (
                <section key={section.key} className="mb-5">
                  <h3 className="mb-2 flex items-baseline gap-2 border-b border-gray-700 pb-1 text-[15px] font-semibold text-amber-100">
                    {section.name}
                    <span className="text-xs font-normal text-gray-500">{section.units.length}</span>
                  </h3>
                  <div className="grid grid-cols-[repeat(auto-fill,minmax(118px,1fr))] gap-2">
                    {section.units.map((unit) => (
                      <RosterUnitTile
                        key={unit.key}
                        unit={unit}
                        imageSrc={cardImageSrc(unit.unitCardPath)}
                        isSelected={selectedKeys.includes(unit.key)}
                        onToggle={toggleSelectedUnit}
                        mode={unitViewerMode}
                      />
                    ))}
                  </div>
                </section>
              ))
            )}
          </div>
        </div>
      )}
    </div>
  );
});

export default UnitViewerTab;
