import { describe, expect, it } from "vitest";

import { calculateUnitViewerStats } from "../src/unitViewer/calculator";
import { createLocLookup, resolveCharacterExperienceThreshold } from "../src/unitViewer/data";
import type {
  UnitViewerCharacterExperienceData,
  UnitViewerConstants,
  UnitViewerEntity,
  UnitViewerUnitModel,
} from "../src/unitViewer/types";

const rider: UnitViewerEntity = {
  key: "rider",
  type: "man",
  walkSpeed: 1.5,
  runSpeed: 3.3,
  flySpeed: 0,
  chargeSpeed: 4.5,
  mass: 100,
  hitPoints: 8,
  size: "medium",
};

const constants: UnitViewerConstants = {
  experienceBonuses: [
    { stat: "stat_melee_attack", growthRate: 0.6, growthScalar: 0.12 },
    { stat: "stat_melee_defence", growthRate: 0.6, growthScalar: 0.12 },
    { stat: "stat_morale", growthRate: 0, growthScalar: 1.06 },
    { stat: "stat_reloading", growthRate: 0, growthScalar: 2 },
  ],
  rankBonuses: Array.from({ length: 10 }, (_, rank) => ({
    rank,
    fatigueModifier: rank >= 9 ? -4 : 0,
    multiplayerFixedCost: rank * 11,
    multiplayerCostMultiplier: 1 + rank * 0.03,
  })),
  fatigueEffects: {
    threshold_exhausted: {
      scalar_speed: 0.85,
      stat_armour: 0.75,
      stat_charge_bonus: 0.7,
      stat_melee_attack: 0.7,
      stat_melee_damage_ap: 0.9,
      stat_melee_defence: 0.9,
      stat_reloading: 0.9,
    },
  },
  fatigueMorale: { threshold_exhausted: -6 },
  sizeScaling: [
    "stat_melee_damage_base",
    "stat_melee_damage_ap",
    "scalar_missile_damage_base",
    "scalar_missile_damage_ap",
    "scalar_missile_explosion_damage_base",
    "scalar_missile_explosion_damage_ap",
  ].flatMap((stat) => [
    { stat, size: "small" as const, singleEntityValue: 0.25, multiEntityValue: 1 },
    { stat, size: "medium" as const, singleEntityValue: 0.5, multiEntityValue: 1 },
    { stat, size: "large" as const, singleEntityValue: 0.75, multiEntityValue: 1 },
    { stat, size: "ultra" as const, singleEntityValue: 1, multiEntityValue: 1 },
  ]),
  statIconPaths: {},
};

const makeUnit = (overrides: Partial<UnitViewerUnitModel>): UnitViewerUnitModel => ({
  key: "unit",
  landUnitKey: "unit",
  name: "Unit",
  caste: "melee_cavalry",
  category: "cavalry",
  numMen: 60,
  multiplayerCost: 1100,
  recruitmentCost: 1100,
  upkeepCost: 275,
  barrierHealth: 0,
  isRenown: false,
  isHighThreat: false,
  canSiege: false,
  canSkirmish: false,
  accuracy: 10,
  armour: 90,
  shieldBlock: 0,
  chargeBonus: 40,
  meleeAttack: 40,
  meleeDefence: 39,
  leadership: 75,
  bonusHitPoints: 100,
  numMounts: 60,
  numEngines: 0,
  reload: 0,
  primaryAmmo: 0,
  secondaryAmmo: 0,
  fireResistance: 0,
  magicResistance: 0,
  physicalResistance: 0,
  missileResistance: 0,
  wardSave: 0,
  groundStatEffectGroup: "large",
  groundStatEffects: [],
  baseEntity: rider,
  mountEntity: { ...rider, key: "horse", runSpeed: 8.4, chargeSpeed: 10.8, mass: 1000 },
  visualParts: [],
  meleeWeapon: {
    key: "weapon",
    baseDamage: 14,
    apDamage: 38,
    bonusVsLarge: 0,
    bonusVsInfantry: 0,
    attackInterval: 4.3,
    splashMaxAttacks: 1,
    isMagical: false,
    ignitionAmount: 0,
  },
  attributes: [],
  abilities: [],
  ...overrides,
});

const freshUltra = { unitSize: "ultra" as const, rank: 0, fatigue: "threshold_fresh" as const };

describe("Unit Viewer calculations", () => {
  it("matches the reference Questing Knights and Grail Knights card values", () => {
    const questing = calculateUnitViewerStats(makeUnit({}), constants, freshUltra);
    expect(questing).toMatchObject({
      entityCount: 60,
      health: 6960,
      healthPerEntity: 116,
      armour: 90,
      leadership: 75,
      speed: 84,
      chargeSpeed: 108,
      meleeAttack: 40,
      meleeDefence: 39,
      weaponStrength: 52,
      baseDamage: 14,
      apDamage: 38,
      chargeBonus: 40,
      mass: 1000,
    });

    const grail = calculateUnitViewerStats(
      makeUnit({
        key: "wh_main_brt_cav_grail_knights",
        numMen: 48,
        numMounts: 48,
        bonusHitPoints: 136,
        armour: 120,
        shieldBlock: 35,
        leadership: 80,
        meleeAttack: 38,
        meleeDefence: 34,
        chargeBonus: 75,
        multiplayerCost: 1850,
        mountEntity: { ...rider, key: "heavy_horse", runSpeed: 8.4, chargeSpeed: 10.8, mass: 1200 },
        meleeWeapon: {
          ...makeUnit({}).meleeWeapon,
          baseDamage: 18,
          apDamage: 28,
          bonusVsLarge: 18,
          attackInterval: 5.1,
        },
      }),
      constants,
      freshUltra,
    );
    expect(grail).toMatchObject({
      entityCount: 48,
      health: 7296,
      healthPerEntity: 152,
      armour: 120,
      shieldBlock: 35,
      leadership: 80,
      speed: 84,
      chargeSpeed: 108,
      weaponStrength: 46,
      mass: 1200,
    });
  });

  it("matches Organ Gun and Sunmaker engine health and missile calculations", () => {
    const engineEntity = {
      ...rider,
      key: "engine",
      type: "artillery",
      hitPoints: 425,
      runSpeed: 2,
      chargeSpeed: 2,
      mass: 2000,
    };
    const organ = calculateUnitViewerStats(
      makeUnit({
        key: "wh_main_dwf_art_organ_gun",
        caste: "warmachine",
        category: "artillery",
        numMen: 32,
        numMounts: 0,
        mountEntity: undefined,
        numEngines: 4,
        engineEntity,
        bonusHitPoints: 70,
        armour: 40,
        leadership: 64,
        meleeAttack: 16,
        meleeDefence: 20,
        chargeBonus: 2,
        primaryAmmo: 96,
        multiplayerCost: 1000,
        meleeWeapon: { ...makeUnit({}).meleeWeapon, baseDamage: 21, apDamage: 7 },
        primaryMissileWeapon: {
          key: "organ",
          useSecondaryAmmoPool: false,
          projectile: {
            key: "organ_shot",
            range: 300,
            baseDamage: 22,
            apDamage: 68,
            projectileNumber: 1,
            shotsPerVolley: 4,
            burstSize: 1,
            baseReloadTime: 12,
            bonusVsLarge: 0,
            bonusVsInfantry: 0,
            explosionBaseDamage: 0,
            explosionApDamage: 0,
            explosionRadius: 0,
            isMagical: false,
            ignitionAmount: 0,
          },
        },
      }),
      constants,
      freshUltra,
    );
    expect(organ).toMatchObject({ entityCount: 4, health: 4476, healthPerEntity: 1119, speed: 20, mass: 2000 });
    expect(organ.primaryMissile).toMatchObject({ ammo: 24, range: 300, damagePerTenSeconds: 300, reloadTime: 12 });

    const sunmaker = calculateUnitViewerStats(
      makeUnit({
        key: "wh_dlc04_emp_art_sunmaker_0",
        caste: "warmachine",
        category: "artillery",
        numMen: 44,
        numMounts: 0,
        mountEntity: undefined,
        numEngines: 4,
        engineEntity,
        bonusHitPoints: 48,
        reload: 18,
        primaryAmmo: 72,
        primaryMissileWeapon: {
          key: "sunmaker",
          useSecondaryAmmoPool: false,
          projectile: {
            key: "rocket",
            range: 480,
            baseDamage: 30,
            apDamage: 70,
            projectileNumber: 1,
            shotsPerVolley: 9,
            burstSize: 1,
            baseReloadTime: 25,
            bonusVsLarge: 0,
            bonusVsInfantry: 0,
            explosionBaseDamage: 22,
            explosionApDamage: 51,
            explosionRadius: 6,
            isMagical: false,
            ignitionAmount: 1,
          },
        },
      }),
      constants,
      freshUltra,
    );
    expect(sunmaker).toMatchObject({ entityCount: 4, health: 4356, healthPerEntity: 1089 });
    expect(sunmaker.primaryMissile).toMatchObject({ ammo: 8, range: 480, damagePerTenSeconds: 760, reloadTime: 20.5 });
  });

  it("applies rank, vigour, and single-entity unit-size modifiers", () => {
    const ranked = calculateUnitViewerStats(makeUnit({}), constants, {
      unitSize: "ultra",
      rank: 9,
      fatigue: "threshold_exhausted",
    });
    expect(ranked).toMatchObject({
      multiplayerCost: 1496,
      armour: 68,
      leadership: 79,
      speed: 71,
      chargeSpeed: 92,
      meleeAttack: 35,
      meleeDefence: 44,
      apDamage: 34,
      chargeBonus: 28,
      fatigueModifier: -4,
    });
  });
});

describe("Unit Viewer loc lookup", () => {
  const trieOf = (entries: Record<string, string>) => ({
    get: (key: string) => entries[key],
  });

  it("lets a later pack shadow an earlier one, including with an empty override", () => {
    const getLoc = createLocLookup([
      trieOf({ shared: "vanilla", vanilla_only: "kept", blanked: "vanilla text" }),
      undefined,
      trieOf({ shared: "mod", mod_only: "added", blanked: "" }),
    ]);

    expect(getLoc("shared")).toBe("mod");
    expect(getLoc("vanilla_only")).toBe("kept");
    expect(getLoc("mod_only")).toBe("added");
    // An empty override returns "" rather than falling through to the earlier pack. The flattened
    // map used to drop empty values entirely (Trie.getEntries skips falsy ones), so this differs -
    // harmlessly, because every caller falls back with `||`, which treats "" and undefined alike.
    expect(getLoc("blanked")).toBe("");
    expect(getLoc("missing")).toBeUndefined();
  });

  it("reads only the keys it is asked for instead of enumerating every entry", () => {
    const reads: string[] = [];
    const getLoc = createLocLookup([
      {
        get: (key: string) => {
          reads.push(key);
          return key === "wanted" ? "value" : undefined;
        },
      },
    ]);

    expect(getLoc("wanted")).toBe("value");
    expect(getLoc("other")).toBeUndefined();
    expect(reads).toEqual(["wanted", "other"]);
  });

  it.each(["present", "empty", "missing"])("reads a repeated %s key only once per source", (key) => {
    const reads: string[] = [];
    const entries: Record<string, string> = { present: "value", empty: "" };
    const getLoc = createLocLookup([
      {
        get: (key) => {
          reads.push(key);
          return entries[key];
        },
      },
    ]);

    expect(getLoc(key)).toBe(entries[key]);
    expect(getLoc(key)).toBe(entries[key]);
    expect(reads).toEqual([key]);
  });

  it("does not carry cached values or misses into a new lookup", () => {
    const vanilla = { shared: "vanilla", blanked: "vanilla text" };
    const mod: Record<string, string> = { shared: "old mod", blanked: "" };
    const oldLookup = createLocLookup([trieOf(vanilla), trieOf(mod)]);
    expect(oldLookup("shared")).toBe("old mod");
    expect(oldLookup("missing")).toBeUndefined();
    expect(oldLookup("blanked")).toBe("");

    mod.shared = "new mod";
    mod.missing = "new value";
    const newLookup = createLocLookup([trieOf(vanilla), trieOf(mod)]);
    expect(newLookup("shared")).toBe("new mod");
    expect(newLookup("missing")).toBe("new value");
    expect(newLookup("blanked")).toBe("");
    expect(createLocLookup([trieOf(mod), trieOf(vanilla)])("shared")).toBe("vanilla");
  });
});

describe("Unit Viewer character experience", () => {
  it("resolves character XP with campaign and agent-specific rows taking precedence", () => {
    const characterExperience: UnitViewerCharacterExperienceData = {
      tiers: [
        { agentKey: "", rank: 4, experienceThreshold: 1000, forArmy: false, forNavy: false },
        { agentKey: "general", rank: 4, experienceThreshold: 1500, forArmy: true, forNavy: false },
        {
          agentKey: "general",
          rank: 4,
          experienceThreshold: 2000,
          campaignKey: "campaign_a",
          forArmy: true,
          forNavy: false,
        },
      ],
      permittedSubtypes: [{ faction: "faction_a", agentKey: "general", subtype: "lord_a" }],
    };

    expect(
      resolveCharacterExperienceThreshold(characterExperience, {
        faction: "faction_a",
        subtype: "lord_a",
        campaign: "campaign_a",
        rank: 4,
        forArmy: true,
      }),
    ).toBe(2000);
    expect(
      resolveCharacterExperienceThreshold(characterExperience, {
        faction: "faction_a",
        subtype: "lord_a",
        campaign: "campaign_b",
        rank: 4,
        forArmy: true,
      }),
    ).toBe(1500);
    expect(
      resolveCharacterExperienceThreshold(characterExperience, {
        rank: 4,
        forArmy: false,
      }),
    ).toBe(1000);
  });
});
