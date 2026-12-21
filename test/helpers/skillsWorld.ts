// A small synthetic world for the skills data (S3b-1): a game data folder with a `db.pack` (the vanilla tables, one
// vanilla icon) and a `local_en.pack`, and three mods that exercise the overlay rules: a changed skill icon and effect
// priority, a set item that is added and one that is disabled, a new node and link, a mod row replacing an auto unlock,
// a mod loc overriding a vanilla text, a new set and a new subtype, and an icon overwritten by a later mod. Tables are
// written with the real bundled schema so the TypeScript and Rust readers see the same layout. The expected answers
// were produced by the retired TypeScript build and by Rust (see test/skills/skillsNativeSynthetic.node.test.ts).
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import type { DBVersion } from "../../src/packFileTypes";
import { writeRawPack } from "../../src/packCore";
import { locTable } from "./vanillaCacheSynthetic";
import { metadata, table, type Row, type SchemaFor } from "./visualsUnitsWorld";

export interface SkillsWorld {
  root: string;
  dataFolder: string;
  mods: Array<{ path: string; humanName: string; name: string; loadOrder: number }>;
}

/** Row values as readable strings; booleans of the schema are parsed from `true`/`false`/`1`/`0`. */
const typed = (schemaFor: SchemaFor, name: string, rows: Array<Record<string, string | number>>): Row[] => {
  const schema: DBVersion = schemaFor(name);
  return rows.map((row) => {
    const out: Row = {};
    for (const [key, value] of Object.entries(row)) {
      const field = schema.fields.find((candidate) => candidate.name === key);
      if (!field) throw new Error(`${name} has no column ${key}`);
      if (field.field_type === "Boolean") out[key] = value === "true" || value === "1" || value === 1;
      else if (["I16", "I32", "F32", "F64"].includes(field.field_type)) out[key] = Number(value);
      else out[key] = value;
    }
    return out;
  });
};

export const buildSkillsWorld = async (
  root: string,
  schemaFor: SchemaFor,
  /** Extra packed files of `db.pack` (the save goldens add tables with an older version). */
  extraDbFiles: Array<{ name: string; buffer: Buffer }> = [],
): Promise<SkillsWorld> => {
  const dataFolder = path.join(root, "game", "data");
  const modFolder = path.join(root, "mods");
  mkdirSync(dataFolder, { recursive: true });
  mkdirSync(modFolder, { recursive: true });
  const t = (name: string, rows: Array<Record<string, string | number>>) =>
    table(schemaFor, name, typed(schemaFor, name, rows));
  const png = (name: string, tag: string) => ({ name, buffer: Buffer.from(`png:${tag}`) });

  await writeRawPack(
    path.join(dataFolder, "db.pack"),
    [
      t("effects_tables", [
        { effect: "e_atk", icon: "atk.png", is_positive_value_good: "true", priority: 5 },
        { effect: "e_hp", icon: "hp.png", is_positive_value_good: "true", priority: 3 },
        { effect: "e_neg", icon: "neg.png", is_positive_value_good: "false", priority: 1 },
        { effect: "e_ab", icon: "ab.png", is_positive_value_good: "true", priority: 2 },
        { effect: "e_attr", icon: "", is_positive_value_good: "true", priority: 0 },
        { effect: "e_hidden", icon: "", is_positive_value_good: "true", priority: 9 },
      ]),
      t("character_skill_node_sets_tables", [
        {
          key: "set_kf",
          agent_subtype_key: "wh_main_emp_karl_franz",
          agent_key: "general",
          campaign_key: "camp",
          faction_key: "f1",
          subculture: "sub1",
          for_army: "true",
          for_navy: "false",
        },
        {
          key: "set_a",
          agent_subtype_key: "st1",
          agent_key: "hero",
          campaign_key: "camp",
          faction_key: "f1",
          subculture: "sub1",
          for_army: "true",
          for_navy: "false",
        },
        {
          key: "set_b",
          agent_subtype_key: "st1",
          agent_key: "hero",
          campaign_key: "camp",
          faction_key: "f1",
          subculture: "sub1",
          for_army: "true",
          for_navy: "false",
        },
        {
          key: "set_c",
          agent_subtype_key: "st2",
          agent_key: "hero",
          campaign_key: "camp",
          faction_key: "f2",
          subculture: "sub2",
          for_army: "false",
          for_navy: "true",
        },
      ]),
      t("factions_tables", [
        { key: "f1", subculture: "sub1" },
        { key: "f2", subculture: "sub2" },
      ]),
      t("cultures_subcultures_tables", [
        { subculture: "sub1", culture: "wh_main_emp_empire" },
        { subculture: "sub2", culture: "wh_main_vmp_vampire_counts" },
      ]),
      t("faction_agent_permitted_subtypes_tables", [
        { faction: "f1", subtype: "st1", mod_disabled: "false" },
        { faction: "f1", subtype: "wh_main_emp_karl_franz", mod_disabled: "false" },
        { faction: "f2", subtype: "st2", mod_disabled: "false" },
      ]),
      t("character_skill_node_set_items_tables", [
        { set: "set_kf", item: "n1", mod_disabled: "false" },
        { set: "set_a", item: "n1", mod_disabled: "false" },
        { set: "set_a", item: "n2", mod_disabled: "false" },
        { set: "set_a", item: "n3", mod_disabled: "false" },
        { set: "set_a", item: "n4", mod_disabled: "false" },
        { set: "set_b", item: "n5", mod_disabled: "false" },
        { set: "set_c", item: "n7", mod_disabled: "false" },
      ]),
      t("character_skill_node_links_tables", [
        {
          child_key: "n2",
          parent_key: "n1",
          link_type: "REQUIRED",
          parent_link_position: "2",
          child_link_position: "0",
        },
        {
          child_key: "n3",
          parent_key: "n1",
          link_type: "REQUIRED",
          parent_link_position: "3",
          child_link_position: "0",
        },
        {
          child_key: "n4",
          parent_key: "n2",
          link_type: "SUBSET_REQUIRED",
          parent_link_position: "2",
          child_link_position: "0",
        },
        {
          child_key: "n4",
          parent_key: "n3",
          link_type: "SUBSET_REQUIRED",
          parent_link_position: "2",
          child_link_position: "0",
        },
      ]),
      t("character_skill_nodes_tables", [
        {
          key: "n1",
          character_skill_key: "s1",
          tier: 1,
          indent: 0,
          faction_key: "",
          subculture: "",
          required_num_parents: 0,
          visible_in_ui: "true",
        },
        {
          key: "n2",
          character_skill_key: "s2",
          tier: 2,
          indent: 0,
          faction_key: "",
          subculture: "",
          required_num_parents: 0,
          visible_in_ui: "true",
        },
        {
          key: "n3",
          character_skill_key: "s3",
          tier: 2,
          indent: 1,
          faction_key: "",
          subculture: "",
          required_num_parents: 0,
          visible_in_ui: "true",
        },
        {
          key: "n4",
          character_skill_key: "s4",
          tier: 3,
          indent: 0,
          faction_key: "",
          subculture: "",
          required_num_parents: 2,
          visible_in_ui: "true",
        },
        {
          key: "n5",
          character_skill_key: "s5",
          tier: 1,
          indent: 0,
          faction_key: "",
          subculture: "",
          required_num_parents: 0,
          visible_in_ui: "false",
        },
        {
          key: "n7",
          character_skill_key: "s7",
          tier: 1,
          indent: 0,
          faction_key: "f2",
          subculture: "sub2",
          required_num_parents: 0,
          visible_in_ui: "true",
        },
      ]),
      t("character_skills_tables", [
        { key: "s1", image_path: "s1.png", unlocked_at_rank: 0 },
        { key: "s2", image_path: "s2.png", unlocked_at_rank: 0 },
        { key: "s3", image_path: "sub/s3.png", unlocked_at_rank: 2 },
        { key: "s4", image_path: "s4.png", unlocked_at_rank: 4 },
        { key: "s5", image_path: "s5.png", unlocked_at_rank: 0 },
        { key: "s7", image_path: "s7.png", unlocked_at_rank: 0 },
      ]),
      t("character_skills_to_level_reached_criterias_tables", [
        { character_skill: "s1", character_level: 3, upgrade_to_skill_level: 2 },
      ]),
      t("ui_tagged_images_tables", [{ key: "tag_x", image_path: "UI/Campaign UI/Effect_bundles/tag_x.png" }]),
      t("effect_bonus_value_unit_attribute_junctions_tables", [{ effect: "e_attr", unit_attribute: "unbreakable" }]),
      t("character_skill_nodes_skill_locks_tables", [{ character_skill: "s4", character_skill_node: "n2", level: 1 }]),
      t("character_skill_level_to_effects_junctions_tables", [
        {
          character_skill_key: "s1",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 5,
          effect_key: "e_atk",
        },
        {
          character_skill_key: "s1",
          effect_scope: "character_to_character_own",
          level: 2,
          value: 10,
          effect_key: "e_atk",
        },
        {
          character_skill_key: "s1",
          effect_scope: "character_to_character_own",
          level: 3,
          value: 100,
          effect_key: "e_hp",
        },
        {
          character_skill_key: "s2",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 1,
          effect_key: "e_ab",
        },
        {
          character_skill_key: "s2",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 1,
          effect_key: "e_hidden",
        },
        {
          character_skill_key: "s3",
          effect_scope: "character_to_character_own",
          level: 1,
          value: -5,
          effect_key: "e_neg",
        },
        { character_skill_key: "s3", effect_scope: "faction_to_force_own", level: 1, value: 2, effect_key: "e_atk" },
        {
          character_skill_key: "s4",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 1,
          effect_key: "e_attr",
        },
        {
          character_skill_key: "s5",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 1,
          effect_key: "e_hp",
        },
        {
          character_skill_key: "s7",
          effect_scope: "character_to_character_own",
          level: 1,
          value: 1,
          effect_key: "e_hp",
        },
      ]),
      t("effect_bonus_value_unit_ability_junctions_tables", [
        { effect: "e_ab", bonus_value_id: "enable", unit_ability: "ab1" },
        { effect: "e_ab", bonus_value_id: "enable_other", unit_ability: "ab2" },
        { effect: "e_atk", bonus_value_id: "modify", unit_ability: "ab1" },
      ]),
      t("unit_abilities_tables", [
        { key: "ab1", icon_name: "ab1", type: "wh_type_spell", source_type: "lore" },
        { key: "ab2", icon_name: "ab2", type: "wh_type_augment", source_type: "lore" },
      ]),
      t("unit_special_abilities_tables", [
        {
          key: "ab1",
          target_intercept_range: 100,
          recharge_time: 30,
          active_time: 10,
          effect_range: -1,
          mana_cost: 5,
          miscast_chance: 0.1,
          min_range: 0,
          num_effected_friendly_units: 3,
          target_friends: "true",
        },
        {
          key: "ab2",
          target_intercept_range: 0,
          recharge_time: 0,
          active_time: 0,
          effect_range: 40.5,
          mana_cost: 0,
          miscast_chance: 0,
          min_range: 0,
          num_effected_friendly_units: 0,
        },
      ]),
      png("ui\\campaign ui\\skills\\s2.png", "vanilla s2"),
      png("ui\\campaign ui\\skills\\s1.png", "vanilla s1"),
      png("ui\\campaign ui\\effect_bundles\\atk.png", "atk"),
      ...extraDbFiles,
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [
      {
        name: "text\\db\\vanilla.loc",
        buffer: locTable([
          ["character_skills_localised_name_s1", "Skill One"],
          ["character_skills_localised_description_s1", "Does {{tr:rep}} things"],
          ["character_skills_localised_name_s2", "Skill Two"],
          ["character_skills_localised_name_s3", "Skill Three"],
          ["character_skills_localised_name_s4", "Skill Four"],
          ["character_skills_localised_name_s7", "Skill Seven"],
          ["ui_text_replacements_localised_text_rep", "Rep"],
          ["effects_description_e_atk", "Melee attack %n%"],
          ["effects_description_e_hp", "Hit points %+n [[img:tag_x]][[/img]]"],
          ["effects_description_e_neg", "Worse %n"],
          ["effects_description_e_ab", "Enables an ability"],
          ["cultures_subcultures_name_sub1", "Empire folk"],
          ["unit_abilities_onscreen_name_ab1", "Ability One"],
          ["unit_abilities_tooltip_ab1", "Hits {{tr:rep}}"],
        ]),
      },
    ],
    metadata,
  );
  const mods: SkillsWorld["mods"] = [];
  const addMod = async (name: string, humanName: string, entries: Array<{ name: string; buffer: Buffer }>) => {
    const file = path.join(modFolder, name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  await addMod("a_mod.pack", "Mod A", [
    t("character_skills_tables", [
      { key: "s1", image_path: "new_s1.png", unlocked_at_rank: 0 },
      { key: "s6", image_path: "s6.png", unlocked_at_rank: 0 },
    ]),
    t("effects_tables", [{ effect: "e_atk", icon: "atk.png", is_positive_value_good: "true", priority: 7 }]),
    t("character_skill_node_set_items_tables", [
      { set: "set_a", item: "n6", mod_disabled: "false" },
      { set: "set_a", item: "n3", mod_disabled: "true" },
    ]),
    t("character_skill_nodes_tables", [
      {
        key: "n6",
        character_skill_key: "s6",
        tier: 3,
        indent: 1,
        faction_key: "",
        subculture: "",
        required_num_parents: 0,
        visible_in_ui: "true",
      },
    ]),
    t("character_skill_node_links_tables", [
      { child_key: "n6", parent_key: "n4", link_type: "REQUIRED", parent_link_position: "2", child_link_position: "0" },
    ]),
    t("character_skill_level_to_effects_junctions_tables", [
      {
        character_skill_key: "s6",
        effect_scope: "character_to_character_own",
        level: 1,
        value: 3,
        effect_key: "e_atk",
      },
      {
        character_skill_key: "s1",
        effect_scope: "character_to_character_own",
        level: 2,
        value: 12,
        effect_key: "e_atk",
      },
    ]),
    t("character_skills_to_level_reached_criterias_tables", [
      { character_skill: "s1", character_level: 6, upgrade_to_skill_level: 2 },
    ]),
    {
      name: "text\\db\\a.loc",
      buffer: locTable([
        ["character_skills_localised_name_s1", "Skill One (mod A)"],
        ["character_skills_localised_name_s6", "Skill Six"],
        ["effects_description_e_atk", "Attack %n% (A)"],
      ]),
    },
    png("ui\\campaign ui\\skills\\new_s1.png", "mod a new_s1"),
  ]);
  await addMod("b_mod.pack", "Mod B", [
    t("character_skill_node_sets_tables", [
      {
        key: "set_d",
        agent_subtype_key: "st1",
        agent_key: "hero",
        campaign_key: "camp",
        faction_key: "f1",
        subculture: "sub1",
        for_army: "true",
        for_navy: "false",
      },
      {
        key: "set_e",
        agent_subtype_key: "st3",
        agent_key: "hero",
        campaign_key: "camp",
        faction_key: "f3",
        subculture: "sub1",
        for_army: "true",
        for_navy: "false",
      },
    ]),
    t("factions_tables", [{ key: "f3", subculture: "sub1" }]),
    t("faction_agent_permitted_subtypes_tables", [{ faction: "f3", subtype: "st3", mod_disabled: "false" }]),
    t("character_skill_node_set_items_tables", [
      { set: "set_d", item: "n1", mod_disabled: "false" },
      { set: "set_d", item: "n8", mod_disabled: "false" },
      { set: "set_e", item: "n8", mod_disabled: "false" },
    ]),
    t("character_skill_nodes_tables", [
      {
        key: "n8",
        character_skill_key: "s8",
        tier: 2,
        indent: 0,
        faction_key: "",
        subculture: "",
        required_num_parents: 0,
        visible_in_ui: "true",
      },
    ]),
    t("character_skills_tables", [{ key: "s8", image_path: "s8.png", unlocked_at_rank: 1 }]),
    t("character_skill_node_links_tables", [
      { child_key: "n8", parent_key: "n1", link_type: "REQUIRED", parent_link_position: "2", child_link_position: "0" },
    ]),
    t("character_skill_level_to_effects_junctions_tables", [
      { character_skill_key: "s8", effect_scope: "character_to_character_own", level: 1, value: 1, effect_key: "e_ab" },
    ]),
    {
      name: "text\\db\\b.loc",
      buffer: locTable([
        ["character_skills_localised_name_s1", "Skill One (mod B)"],
        ["character_skills_localised_name_s8", "Skill Eight"],
      ]),
    },
    png("ui\\campaign ui\\skills\\s2.png", "mod b s2"),
    png("ui\\campaign ui\\skills\\s8.png", "mod b s8"),
  ]);
  await addMod("c_plain.pack", "Mod C", [{ name: "script\\x.lua", buffer: Buffer.from("-- nothing") }]);
  return { root, dataFolder, mods };
};
