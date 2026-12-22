// The tables the technology build reads; the Rust list is pinned to this one (`test/appFeatureTables.node.test.ts`).

/** The ten tables the technology build reads. */
export const TECH_TABLE_NAMES: readonly string[] = [
  "technology_node_sets_tables",
  "technology_nodes_tables",
  "technology_node_links_tables",
  "technology_ui_tabs_tables",
  "technology_ui_tabs_to_technology_nodes_junctions_tables",
  "technology_ui_groups_tables",
  "technology_ui_groups_to_technology_nodes_junctions_tables",
  "technologies_tables",
  "effects_tables",
  "technology_effects_junction_tables",
];
