// The payloads of the Skills save goldens (test/fixtures/skillsSavesGolden.json). `packName` defaults to the case name
// and `packDirectory` to the case's output folder.

type Payload = Record<string, unknown>;
export interface SkillsSaveCase {
  name: string;
  channel: "saveSkillsPack" | "saveSkillsChanges";
  data: Payload;
  /** `appData.moddersPrefix` for this case. */
  prefix?: string;
  /** The model the save finds: the built one (default), none, or one the backend no longer has. */
  model?: "none" | "stale";
}

const effect = (effectKey: string, more: Payload = {}) => ({
  effectKey,
  key: effectKey,
  effectScope: "character_to_character_own",
  level: 1,
  value: "5",
  ...more,
});

const node = (nodeId: string, more: Payload = {}) => ({
  nodeId,
  skillId: `skill-${nodeId}`,
  label: `Label ${nodeId}`,
  description: `Description ${nodeId}`,
  row: 1,
  column: 2,
  maxLevel: 3,
  unlockRank: 4,
  imgPath: "ui/campaign ui/skills/icon.png",
  faction: "",
  subculture: "",
  effects: [effect("e_atk")],
  requiredNumParents: 0,
  ...more,
});

const fullNodes = [
  // a new skill: every optional effect field empty, a duplicate effect, non-ASCII text
  node("a", {
    label: "Zażółć gęślą – 剣 🗡",
    description: "Line\nsecond {{tr:rep}} %n",
    imgPath: "UI\\Battle UI\\Ability_Icons\\Ünïcode.png",
    effects: [
      effect("e_atk", { effectScope: "", level: 0, value: "" }),
      effect("e_atk", { effectScope: "", level: 0, value: "" }),
      effect("e_hp", { effectScope: "faction_to_faction_own", level: 2, value: "-1.5" }),
      effect("e_neg", { value: "not a number", level: "7" }),
    ],
  }),
  // an existing skill kept as it is
  node("b", { row: 2, column: 3, existingSkillKey: "s2", faction: "f1", visibleInUI: false, requiredNumParents: 2 }),
  // an existing skill cloned
  node("c", { row: 3, column: 0, existingSkillKey: "s3", cloneSkill: true, subculture: "sub1", visibleInUI: true }),
  // empty optional values
  node("d", {
    row: 0,
    column: 0,
    label: "",
    description: "",
    imgPath: "",
    unlockRank: undefined,
    effects: [],
    faction: "f1",
    subculture: "sub1",
    requiredNumParents: undefined,
  }),
  node("e", { effects: undefined, imgPath: "custom/folder/x.png", unlockRank: null }),
];

const fullEdges = [
  { source: "a", target: "b", linkType: "SUBSET_REQUIRED" },
  {
    source: "b",
    target: "c",
    linkType: "",
    parentLinkPosition: "3",
    childLinkPosition: "2",
    parentLinkPositionOffset: "1.25",
    childLinkPositionOffset: "-4",
  },
  { source: "a", target: "gone", linkType: "REQUIRED" },
  { source: "a", target: "b", linkType: "REQUIRED", parentLinkPosition: "" },
];

const fullLocks = [
  { lockedNodeId: "a", lockingSkillKey: "skill-b", requiredLevel: 2 },
  { lockedNodeId: "b", lockingSkillKey: "s3", requiredLevel: 1 },
  { lockedNodeId: "c", lockingSkillKey: "a", requiredLevel: 3 },
  { lockedNodeId: "d", lockingSkillKey: "not_in_tree", requiredLevel: 0 },
  { lockedNodeId: "gone", lockingSkillKey: "a", requiredLevel: 1 },
];

const allPlaceholders = "${prefix}-${xxx}-${setSuffix}-${yyy}-${timestamp}-${row}-${r}-${column}-${c}-${other}";

const pack = (more: Payload = {}): Payload => ({
  subtype: "st1",
  subtypeIndex: 0,
  nodes: fullNodes,
  edges: fullEdges,
  skillLocks: fullLocks,
  cloneAllSkills: false,
  generationTimestamp: "111",
  ...more,
});

const replaced = (suffix: string, more: Payload = {}) => ({
  originalNodeKey: `n_old_${suffix}`,
  newNodeKey: `n_new_${suffix}`,
  characterSkillKey: `s_old_${suffix}`,
  newSkillKey: `s_new_${suffix}`,
  label: `Replaced ${suffix}`,
  description: "Ünï replaced",
  imgPath: "ui\\campaign ui\\skills\\r.png",
  unlockRank: 2,
  effects: [effect("e_atk", { effectScope: "", level: 0, value: "" })],
  maxLevel: 1,
  tier: 3,
  indent: 2,
  faction: "",
  subculture: "",
  requiredNumParents: 1,
  ...more,
});

const fresh = (suffix: string, more: Payload = {}) => ({
  newNodeKey: `n_add_${suffix}`,
  newSkillKey: `s_add_${suffix}`,
  shouldCreateCharacterSkill: true,
  tier: 1,
  indent: 4,
  faction: "f1",
  subculture: "sub1",
  requiredNumParents: 0,
  label: `New ${suffix}`,
  description: "",
  imgPath: "",
  unlockRank: 0,
  effects: [effect("e_hp"), effect("e_hp")],
  maxLevel: 1,
  ...more,
});

const override = (suffix: string, more: Payload = {}) => ({
  originalNodeKey: `n_keep_${suffix}`,
  characterSkillKey: `s_keep_${suffix}`,
  tier: 0,
  indent: 0,
  faction: "",
  subculture: "",
  requiredNumParents: 0,
  ...more,
});

const changes = (more: Payload = {}): Payload => ({
  subtype: "st1",
  subtypeIndex: 0,
  overrideNodes: [],
  replacedNodes: [],
  newNodes: [],
  deletedNodeKeys: [],
  edges: [],
  skillLocks: [],
  generationTimestamp: "222",
  ...more,
});

const fullChanges = changes({
  overrideNodes: [override("1"), override("2", { visibleInUI: false, faction: "f1", requiredNumParents: 2 })],
  replacedNodes: [
    replaced("full"),
    replaced("shared", { newSkillKey: "" }),
    replaced("nolabel", { label: undefined }),
    replaced("noeffects", { effects: undefined }),
    replaced("norank", { unlockRank: undefined }),
    replaced("nullrank", { unlockRank: null, label: "", description: "" }),
  ],
  newNodes: [fresh("1"), fresh("2", { shouldCreateCharacterSkill: false }), fresh("3", { label: "", effects: [] })],
  deletedNodeKeys: ["n_del_1", "n_del_2"],
  edges: [
    { parentKey: "n_add_1", childKey: "n_new_full", linkType: "SUBSET_REQUIRED", parentLinkPosition: "4" },
    { parentKey: "x", childKey: "y", linkType: "", childLinkPositionOffset: "2.5" },
  ],
  skillLocks: [{ lockedNodeKey: "n_add_1", lockingSkillKey: "s1", requiredLevel: 2 }],
});

export const skillsSaveCases: SkillsSaveCase[] = [
  { name: "pack_full", channel: "saveSkillsPack", data: pack(), prefix: "  my_pre__ " },
  { name: "pack_no_prefix", channel: "saveSkillsPack", data: pack(), prefix: "___" },
  { name: "pack_clone_all", channel: "saveSkillsPack", data: pack({ cloneAllSkills: true }) },
  {
    name: "pack_templates",
    channel: "saveSkillsPack",
    prefix: "pre",
    data: pack({
      tableNameTemplate: `  ${allPlaceholders}  `,
      nodeKeyTemplate: allPlaceholders,
      skillKeyTemplate: ` s_${allPlaceholders}_ `,
    }),
  },
  {
    name: "pack_blank_templates",
    channel: "saveSkillsPack",
    data: pack({ tableNameTemplate: "  ", nodeKeyTemplate: "", skillKeyTemplate: " " }),
  },
  {
    // no campaign, faction or subculture: no scope hash, so the templates collide with the data's keys
    name: "pack_collisions",
    channel: "saveSkillsPack",
    data: pack({
      subtype: "no_such_subtype",
      nodes: [
        node("a"),
        node("b"),
        node("c"),
        node("d", { existingSkillKey: "s1_3" }),
        node("e", { existingSkillKey: "kept", cloneSkill: true }),
      ],
      nodeKeyTemplate: "n1",
      skillKeyTemplate: "s1",
      edges: [],
      skillLocks: [],
    }),
  },
  {
    name: "pack_scoped_underscore",
    channel: "saveSkillsPack",
    data: pack({
      nodes: [node("a", { faction: "f1" }), node("b", { subculture: "sub1" }), node("c", { faction: " ", row: 9 })],
      nodeKeyTemplate: "key_",
      skillKeyTemplate: "key_",
    }),
  },
  { name: "pack_other_set", channel: "saveSkillsPack", data: pack({ subtypeIndex: 1 }) },
  { name: "pack_karl", channel: "saveSkillsPack", data: pack({ subtype: "wh_main_emp_karl_franz" }) },
  { name: "pack_index_out_of_range", channel: "saveSkillsPack", data: pack({ subtypeIndex: 9 }) },
  { name: "pack_index_negative", channel: "saveSkillsPack", data: pack({ subtypeIndex: -1 }) },
  { name: "pack_empty", channel: "saveSkillsPack", data: pack({ nodes: [], edges: [], skillLocks: [] }) },
  {
    name: "pack_no_locks_no_links",
    channel: "saveSkillsPack",
    data: pack({ edges: [{ source: "a", target: "gone" }], skillLocks: undefined }),
  },
  { name: "pack_suffix.pack", channel: "saveSkillsPack", data: pack({ packName: "pack_suffix.pack" }) },
  { name: "pack_default_folder", channel: "saveSkillsPack", data: pack({ packDirectory: "" }) },
  { name: "pack_clock", channel: "saveSkillsPack", data: pack({ generationTimestamp: "" }) },
  { name: "pack_no_model", channel: "saveSkillsPack", data: pack(), model: "none" },
  { name: "pack_stale_model", channel: "saveSkillsPack", data: pack(), model: "stale" },

  { name: "changes_full", channel: "saveSkillsChanges", data: fullChanges, prefix: "  my_pre__ " },
  {
    name: "changes_template",
    channel: "saveSkillsChanges",
    data: { ...fullChanges, subtypeIndex: 1, tableNameTemplate: allPlaceholders },
  },
  {
    name: "changes_only_deleted",
    channel: "saveSkillsChanges",
    data: changes({ deletedNodeKeys: ["n1"], skillLocks: undefined }),
  },
  {
    name: "changes_only_edges",
    channel: "saveSkillsChanges",
    data: changes({ edges: [{ parentKey: "n1", childKey: "n2" }] }),
  },
  {
    name: "changes_only_locks",
    channel: "saveSkillsChanges",
    data: changes({ skillLocks: [{ lockedNodeKey: "n1", lockingSkillKey: "s1", requiredLevel: 1 }] }),
  },
  {
    name: "changes_clock_suffix.pack",
    channel: "saveSkillsChanges",
    data: changes({ deletedNodeKeys: ["n1"], generationTimestamp: undefined, packName: "changes_clock_suffix.pack" }),
  },
  {
    name: "changes_default_folder",
    channel: "saveSkillsChanges",
    data: changes({ deletedNodeKeys: ["n1"], packDirectory: "" }),
  },
  { name: "changes_none", channel: "saveSkillsChanges", data: changes() },
  { name: "changes_bad_index", channel: "saveSkillsChanges", data: changes({ subtypeIndex: 9 }) },
  { name: "changes_bad_subtype", channel: "saveSkillsChanges", data: changes({ subtype: "no_such_subtype" }) },
  { name: "changes_no_model", channel: "saveSkillsChanges", data: fullChanges, model: "none" },
  { name: "changes_stale_model", channel: "saveSkillsChanges", data: fullChanges, model: "stale" },
];
