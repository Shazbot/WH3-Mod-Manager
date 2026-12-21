// The payloads of the Technology save goldens (test/fixtures/techSavesGolden.json). `packName` defaults to the case
// name and `packDirectory` to the case's output folder. A pack case may be built from the loaded tree of `set_a`.

type Payload = Record<string, unknown>;
export interface TechSaveCase {
  name: string;
  channel: "saveTechnologyPack" | "saveTechnologyChanges";
  data: Payload | ((tree: Payload) => Payload);
  /** `appData.moddersPrefix` for this case. */
  prefix?: string;
  /** The first unique index the save draws (the data uses 11-16 and 21). */
  uniqueIndexBase?: number;
}

const effect = (effectKey: unknown, value?: unknown) => ({ effectKey, localizedKey: "x", value });

const newNode = (nodeKey: string, technologyKey: string, more: Payload = {}) => ({
  nodeKey,
  technologyKey,
  displayName: `Name ${technologyKey}`,
  tier: 2,
  indent: 3,
  setKey: "set_a",
  requiredParents: 1,
  researchPointsRequired: 120,
  isHidden: false,
  pixelOffsetX: 1,
  pixelOffsetY: -2.5,
  ...more,
});

const link = (parentKey: string, childKey: string, more: Payload = {}) => ({
  parentKey,
  childKey,
  parentLinkPosition: 2,
  childLinkPosition: 0,
  parentLinkPositionOffset: 0.25,
  childLinkPositionOffset: -1,
  initialDescentTiers: 1,
  visibleInUi: false,
  ...more,
});

const changes = (more: Payload = {}): Payload => ({
  setKey: "set_a",
  changedNodes: [],
  changedLinks: [],
  hiddenTechnologies: [],
  ...more,
});

const effects = [
  effect("e_atk", "5"),
  effect("e_modonly", "-2"),
  effect("e_hp"),
  effect("e_atk", "9"),
  effect(" ", "1"),
];

const fullChanges = changes({
  tableNameOverride: "  ${prefix}_${xxx}_${nodeSet}_${yyy}_${row}${r}_${column}${c}_${timestamp}  ",
  changedNodes: [
    { nodeKey: "n_a2", tier: 3, indent: 1 },
    { nodeKey: "n_a3", tier: 2, indent: 2 },
    { nodeKey: "n_a4", tier: 9, indent: 9 },
    { nodeKey: "no_such_node", tier: 1, indent: 1 },
  ],
  changedLinks: [
    link("n_a1", "n_a3"),
    link("n_a1", "n_a2", { visibleInUi: true }),
    link("n_new1", "n_a2"),
    link("n_a2", "n_a4"),
  ],
  hiddenTechnologies: [
    { technologyKey: "t_two", isHidden: true },
    { technologyKey: "t_three", isHidden: false },
    { technologyKey: "t_four", isHidden: false },
    { technologyKey: "t_missing", isHidden: true },
  ],
  newNodes: [
    newNode("n_new1", "t_brand", {
      displayName: "Zażółć – 剣",
      shortDescription: "short",
      longDescription: "long",
      iconPath: "  ui\\campaign ui\\technologies\\t1_icon.PNG ",
      effects,
      optionalUiGroup: "grp_a",
      campaignKey: "main_warhammer",
    }),
    newNode("n_new2", "t_one", { effects: [effect("e_hp", "1")] }),
    newNode("n_new3", "t_bare", {
      displayName: "",
      shortDescription: "",
      iconPath: "a/b/c.jpeg",
      isHidden: true,
      buildingLevel: "custom_level",
    }),
    newNode("n_new4", "t_nulls", {
      buildingLevel: null,
      iconPath: null,
      shortDescription: null,
      longDescription: null,
    }),
    newNode("n_new5", "t_blank_level", { buildingLevel: "   " }),
  ],
  deletedNodeKeys: ["n_a4"],
  deletedLinkKeys: ["n_a2|n_a4"],
  uiTabToNodes: {
    tab_civ: ["n_a1", "n_new2", "n_new1"],
    "10": ["n_new3"],
    tab_mil: ["n_a3"],
    "2": ["n_new4", "n_new4"],
  },
  editedNodes: [
    {
      nodeKey: "n_a3",
      technologyKey: "t_three",
      displayName: "Renamed Three",
      shortDescription: "S3",
      longDescription: null,
      effects,
      isHidden: false,
      iconPath: "ui\\campaign ui\\technologies\\t2_icon.png",
      researchPointsRequired: 7,
      requiredParents: 2,
      campaignKey: null,
      factionKey: "f_x",
      pixelOffsetX: 5,
      pixelOffsetY: 6,
    },
    { nodeKey: "n_a1", effects: [effect("e_atk", "50")], buildingLevel: "", iconPath: null },
    { nodeKey: "n_a2", technologyKey: "  t_two  ", buildingLevel: null, displayName: "", shortDescription: "" },
    { nodeKey: "no_such_node", tier: 1 },
    { nodeKey: "n_a4", technologyKey: "t_four", displayName: "deleted node, its technology is still edited" },
  ],
});

const editNewTechnology = changes({
  editedNodes: [
    {
      nodeKey: "n_a1",
      technologyKey: "t_from_edit",
      displayName: "From edit",
      researchPointsRequired: 33,
      effects: [effect("e_atk", "1"), effect("e_hp", "2"), effect("e_neg"), effect("e_unknown", "3")],
    },
    {
      nodeKey: "n_a2",
      technologyKey: "t_from_edit_2",
      isHidden: true,
      buildingLevel: "lvl",
      effects: [effect("e_unused")],
    },
    { nodeKey: "no_such_node", technologyKey: "t_no_source", effects: [effect("e_atk", "4")] },
    { nodeKey: "n_a3", technologyKey: "   " },
  ],
});

const node = (nodeKey: string, technologyKey: string, more: Payload = {}) => ({
  nodeKey,
  technologyKey,
  setKey: "set_a",
  tier: 1,
  indent: 0,
  requiredParents: 0,
  pixelOffsetX: 0,
  pixelOffsetY: 0,
  researchPointsRequired: 100,
  displayName: `Name ${technologyKey}`,
  isHidden: false,
  ...more,
});

const scopedNodes = [
  node("n_a1", "t_one", { campaignKey: "main_warhammer", optionalUiGroup: "grp_b", effects }),
  node("n_a2", "t_two", {
    factionKey: "f_a",
    tier: 2,
    optionalUiGroup: "grp_a",
    shortDescription: "s",
    longDescription: "l",
  }),
  node("n_a3", "t_three", { campaignKey: " ", factionKey: null, indent: 1, optionalUiGroup: "Zed", iconPath: "x.png" }),
  node("n_a4", "t_fresh", { indent: 2, optionalUiGroup: "  ", isHidden: true, effects: [effect("e_unknown", "1")] }),
  node("n_a4", "t_fresh", {
    indent: 3,
    optionalUiGroup: "_under",
    buildingLevel: null,
    effects: [effect("e_unknown", "2")],
  }),
  node("other", "t_five", { setKey: "set_b" }),
];

const scopedPack = (more: Payload = {}): Payload => ({
  setKey: "set_a",
  nodes: scopedNodes,
  links: [
    link("n_a1", "n_a2"),
    link("n_a1", "n_a2", { parentLinkPosition: 4 }),
    link("n_a1", "n_a3"),
    link("n_a2", "other"),
    link("n_a3", "n_a4", { visibleInUi: true }),
  ],
  uiTabToNodes: { tab_mil: ["n_a3", "n_a4", "n_b1"], "7": ["n_a1", "n_a1"], tab_civ: ["n_a2"] },
  uiGroupBounds: [
    { groupKey: "grp_a", topLeftNode: "n_a2", bottomRightNode: "n_a3", optionalTopRightNode: "n_a1" },
    { groupKey: "grp_c", topLeftNode: "n_a1", bottomRightNode: "n_a2", optionalBottomLeftNode: "n_b1" },
    { groupKey: "grp_b", topLeftNode: "n_b1", bottomRightNode: "n_a2" },
  ],
  ...more,
});

/** The loaded tree's nodes in the shape the renderer sends. */
const treeNodes = (tree: Payload) =>
  (tree.nodes as Payload[]).map((n) => ({
    nodeKey: n.nodeKey,
    technologyKey: n.technologyKey,
    setKey: n.setKey,
    tier: n.tier,
    indent: n.indent,
    requiredParents: n.requiredParents,
    campaignKey: n.campaignKey,
    factionKey: n.factionKey,
    pixelOffsetX: n.pixelOffsetX,
    pixelOffsetY: n.pixelOffsetY,
    optionalUiGroup: n.optionalUiGroup,
    researchPointsRequired: n.researchPointsRequired,
    buildingLevel: n.buildingLevel,
    displayName: n.localizedName,
    shortDescription: n.shortDescription,
    longDescription: n.longDescription,
    iconPath: n.iconPath,
    isHidden: n.isHidden,
    effects: n.effects,
  }));

const wholeTree = (tree: Payload, more: Payload = {}): Payload => ({
  setKey: "set_a",
  nodes: treeNodes(tree),
  links: tree.links,
  uiTabToNodes: tree.uiTabToNodes,
  uiGroupBounds: tree.uiGroupBounds,
  ...more,
});

const allPlaceholders = "${prefix}-${xxx}-${nodeSet}-${yyy}-${timestamp}-${row}-${r}-${column}-${c}-${other}";

export const techSaveCases: TechSaveCase[] = [
  {
    name: "changes_full",
    channel: "saveTechnologyChanges",
    data: fullChanges,
    prefix: "  my_pre__ ",
    uniqueIndexBase: 10,
  },
  {
    name: "changes_no_fallback",
    channel: "saveTechnologyChanges",
    data: changes({ newNodes: [newNode("n_x", "t_x", { effects: [effect("e_atk", "1")] })] }),
  },
  { name: "changes_edit_new_technology", channel: "saveTechnologyChanges", data: editNewTechnology },
  {
    name: "changes_one_fallback",
    channel: "saveTechnologyChanges",
    data: changes({ newNodes: [newNode("n_x", "t_x", { effects: [effect("e_unknown")] })] }),
  },
  {
    name: "changes_same_definition_twice",
    channel: "saveTechnologyChanges",
    data: changes({
      newNodes: [
        newNode("n_x", "t_x", { effects: [effect("e_hp", "2"), effect("e_atk", "1")] }),
        newNode("n_y", "t_x", { effects: [effect("e_atk", "1"), effect("e_hp", "2")] }),
      ],
    }),
  },
  {
    name: "changes_conflicting_definitions",
    channel: "saveTechnologyChanges",
    data: changes({ newNodes: [newNode("n_x", "t_x"), newNode("n_y", "t_x", { isHidden: true })] }),
  },
  {
    name: "changes_duplicate_node_key",
    channel: "saveTechnologyChanges",
    data: changes({ newNodes: [newNode("n_x", "t_x"), newNode("n_x", "t_y")] }),
  },
  {
    name: "changes_node_key_exists",
    channel: "saveTechnologyChanges",
    data: changes({ newNodes: [newNode("n_b1", "t_x")] }),
  },
  { name: "changes_nothing", channel: "saveTechnologyChanges", data: changes({ newNodes: [], editedNodes: [] }) },
  {
    name: "changes_only_hidden_unknown",
    channel: "saveTechnologyChanges",
    data: changes({ hiddenTechnologies: [{ technologyKey: "t_missing", isHidden: true }] }),
  },
  {
    name: "changes_only_hidden",
    channel: "saveTechnologyChanges",
    data: changes({ hiddenTechnologies: [{ technologyKey: "t_one", isHidden: false }] }),
  },
  { name: "changes_only_links", channel: "saveTechnologyChanges", data: changes({ changedLinks: [link("a", "b")] }) },
  {
    name: "changes_only_node_deletions",
    channel: "saveTechnologyChanges",
    data: changes({ deletedNodeKeys: ["n_a2", "n_a3"], deletedLinkKeys: [] }),
  },
  {
    name: "changes_only_link_deletions",
    channel: "saveTechnologyChanges",
    data: changes({ deletedLinkKeys: ["n_a1|n_a2"] }),
  },
  {
    name: "changes_default_name.pack",
    channel: "saveTechnologyChanges",
    data: changes({ packName: "changes_default_name.pack", changedNodes: [{ nodeKey: "n_a1", tier: 1, indent: 1 }] }),
  },
  {
    name: "changes_default_folder",
    channel: "saveTechnologyChanges",
    data: changes({ packDirectory: "", changedNodes: [{ nodeKey: "n_a1", tier: 1, indent: 1 }] }),
  },
  {
    name: "pack_clone_all",
    channel: "saveTechnologyPack",
    prefix: "pre_",
    uniqueIndexBase: 10,
    data: scopedPack({
      technologyNodeSetOverride: "  ${prefix}_${nodeSet}_clone  ",
      cloneTechnologies: true,
    }),
  },
  {
    name: "pack_templates",
    channel: "saveTechnologyPack",
    data: scopedPack({
      technologyNodeSetOverride: allPlaceholders,
      cloneTechnologies: true,
      tableNameOverride: allPlaceholders,
      nodeKeyTemplate: ` n_\${indent}_${allPlaceholders}_ `,
      technologyKeyTemplate: `t_${allPlaceholders}`,
    }),
  },
  {
    name: "pack_clone_set_only",
    channel: "saveTechnologyPack",
    data: scopedPack({ technologyNodeSetOverride: "set_clone" }),
  },
  { name: "pack_same_set", channel: "saveTechnologyPack", data: scopedPack() },
  {
    name: "pack_same_set_clone_technologies",
    channel: "saveTechnologyPack",
    data: scopedPack({ cloneTechnologies: true, technologyNodeSetOverride: "   " }),
  },
  { name: "pack_tree_unchanged", channel: "saveTechnologyPack", data: (tree) => wholeTree(tree) },
  {
    name: "pack_tree_edited",
    channel: "saveTechnologyPack",
    data: (tree) =>
      wholeTree(tree, {
        nodes: treeNodes(tree).map((n, i) =>
          i === 0
            ? { ...n, displayName: "Edited", shortDescription: "new short", tier: 5, effects: [effect("e_hp", "9")] }
            : i === 1
              ? { ...n, researchPointsRequired: 1, iconPath: "other.png" }
              : n,
        ),
        uiTabToNodes: { tab_civ: ["n_a1"], tab_mil: ["n_a2", "n_a3", "n_a4"] },
      }),
  },
  {
    name: "pack_tree_cloned",
    channel: "saveTechnologyPack",
    data: (tree) => wholeTree(tree, { technologyNodeSetOverride: "set_copy", cloneTechnologies: true }),
  },
  {
    name: "pack_new_set.pack",
    channel: "saveTechnologyPack",
    data: (tree) =>
      wholeTree(tree, {
        packName: "pack_new_set.pack",
        packDirectory: "",
        setKey: "set_unknown",
        nodes: treeNodes(tree).map((n) => ({ ...n, setKey: "set_unknown" })),
        links: [],
        uiTabToNodes: {},
        uiGroupBounds: [],
      }),
  },
  { name: "pack_no_name", channel: "saveTechnologyPack", data: scopedPack({ packName: "  " }) },
  {
    name: "pack_no_set",
    channel: "saveTechnologyPack",
    data: scopedPack({ setKey: "  ", technologyNodeSetOverride: " " }),
  },
  {
    name: "pack_set_resolves_blank",
    channel: "saveTechnologyPack",
    data: scopedPack({ technologyNodeSetOverride: "${row}" }),
  },
  { name: "pack_no_nodes", channel: "saveTechnologyPack", data: scopedPack({ setKey: "set_b_none" }) },
  {
    name: "pack_duplicate_node_key",
    channel: "saveTechnologyPack",
    data: scopedPack({ technologyNodeSetOverride: "c", nodeKeyTemplate: "same" }),
  },
  {
    name: "pack_node_key_exists",
    channel: "saveTechnologyPack",
    data: scopedPack({ technologyNodeSetOverride: "c", nodes: [node("n_a1", "t_one")], nodeKeyTemplate: "n_b1" }),
  },
  {
    name: "pack_duplicate_technology_key",
    channel: "saveTechnologyPack",
    data: scopedPack({ cloneTechnologies: true, technologyKeyTemplate: "same" }),
  },
  {
    name: "pack_technology_key_exists",
    channel: "saveTechnologyPack",
    data: scopedPack({ cloneTechnologies: true, nodes: [node("n_a1", "t_one")], technologyKeyTemplate: "t_two" }),
  },
  {
    name: "pack_conflicting_definitions",
    channel: "saveTechnologyPack",
    data: scopedPack({ nodes: [node("n_a1", "t_x"), node("n_a2", "t_x", { displayName: "Other" })] }),
  },
  {
    name: "pack_shared_new_technology",
    channel: "saveTechnologyPack",
    data: scopedPack({
      nodes: [
        node("n_a1", "t_x", { displayName: "", effects: [effect("e_hp", "2"), effect("e_atk", "1")] }),
        node("n_a2", "t_x", { displayName: "t_x", effects: [effect("e_atk", "1"), effect("e_hp", "2")] }),
      ],
    }),
  },
];
