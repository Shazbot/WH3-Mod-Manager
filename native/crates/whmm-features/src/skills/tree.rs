//! One tree's skills: ports of `getNodesToParents` and `getSkills` (`src/skills.ts`), the layout rules included
//! (columns per row, faction/subculture variants, convergence-gate groups).
use super::extract::{AutoUnlock, Effect, NodeLink, NodeSkill, SkillRow, SkillsCore};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::HashMap;

/// A skill of the tree as the renderer receives it (`Skill`); `None` fields are `undefined` and omitted.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TreeSkill {
    pub title: String,
    pub description: String,
    #[serde(serialize_with = "super::js_num")]
    #[specta(type = f64)]
    pub x: f64,
    #[serde(serialize_with = "super::js_num")]
    #[specta(type = f64)]
    pub y: f64,
    pub img: String,
    pub effects: Vec<Effect>,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_to_node: Option<String>,
    #[serde(serialize_with = "super::js_num")]
    #[specta(type = f64)]
    pub max_level: f64,
    pub orig_indent: String,
    pub orig_tier: String,
    #[serde(rename = "isHiddentInUI")]
    pub is_hiddent_in_ui: bool,
    pub node_id: String,
    pub faction: String,
    pub subculture: String,
    #[serde(serialize_with = "super::js_num")]
    #[specta(type = f64)]
    pub unlock_rank: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_unlocks: Option<Vec<AutoUnlock>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localized_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localized_description: Option<String>,
}

/// `Number.parseInt(text)` as a float (NaN when there is no number).
fn parse_int(text: &str) -> f64 {
    super::extract::js_parse_int(text).map_or(f64::NAN, |v| v as f64)
}

/// A comparator on `a - b` where a NaN difference compares equal (what `Array#sort` does with a NaN result).
fn diff_order(a: f64, b: f64) -> Ordering {
    let d = a - b;
    if d.is_nan() {
        Ordering::Equal
    } else {
        d.partial_cmp(&0.0).unwrap_or(Ordering::Equal)
    }
}

struct Parent {
    y: f64,
    id: String,
    node_id: String,
}

/// The node of the parent a node is linked to: the first of its links' skills by tier (`linkedToNode`).
fn linked_to_node<'a>(
    node: &str,
    links: &HashMap<&str, &'a Vec<NodeLink>>,
    nodes: &'a HashMap<String, NodeSkill>,
) -> Option<&'a str> {
    let list = links.get(node)?;
    let mut skills: Vec<&NodeSkill> = list.iter().filter_map(|l| nodes.get(&l.child)).collect();
    skills.sort_by(|a, b| diff_order(parse_int(&a.tier), parse_int(&b.tier)));
    skills
        .first()
        .map(|s| s.node.as_str())
        .filter(|n| !n.is_empty())
}

/// `getNodesToParents` then `getSkills`. Nodes without a skill row are skipped (the TypeScript would throw).
pub fn build_tree_skills(core: &SkillsCore, nodes_in_tree: &[String]) -> Vec<TreeSkill> {
    let links: HashMap<&str, &Vec<NodeLink>> = core
        .node_links
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let effects: HashMap<&str, &Vec<Effect>> = core
        .skills_to_effects
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let skill_rows: HashMap<&str, &SkillRow> = {
        // `skills.find` takes the first row with the key; keys are unique
        core.skills.iter().map(|s| (s.key.as_str(), s)).collect()
    };
    let nodes: Vec<&String> = nodes_in_tree
        .iter()
        .filter(|n| core.node_to_skill.contains_key(*n))
        .collect();

    // nodesToParents (insertion order of the keys)
    let mut parent_order: Vec<String> = Vec::new();
    let mut nodes_to_parents: HashMap<String, Vec<Parent>> = HashMap::new();
    for node in &nodes {
        let skill = &core.node_to_skill[*node];
        if let Some(linked) = linked_to_node(node, &links, &core.node_to_skill) {
            let list = nodes_to_parents
                .entry(linked.to_string())
                .or_insert_with(|| {
                    parent_order.push(linked.to_string());
                    Vec::new()
                });
            list.push(Parent {
                y: parse_int(&skill.tier),
                id: skill.skill.clone(),
                node_id: (*node).clone(),
            });
        }
    }

    let mut skills: Vec<TreeSkill> = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let skill = &core.node_to_skill[*node];
        let mut linked = linked_to_node(node, &links, &core.node_to_skill).map(str::to_string);
        if let Some(l) = linked.clone() {
            if let Some(parents) = nodes_to_parents.get_mut(&l) {
                parents.sort_by(|a, b| diff_order(a.y, b.y));
                if parents.last().is_some_and(|last| last.id != skill.skill) && !parents.is_empty()
                {
                    linked = None;
                }
            }
        }
        let row = skill_rows.get(skill.skill.as_str());
        let max_level = row.map_or(1.0, |r| {
            if r.max_level == 0.0 || r.max_level.is_nan() {
                1.0
            } else {
                r.max_level
            }
        });
        skills.push(TreeSkill {
            title: String::new(),
            description: String::new(),
            x: parse_int(&skill.indent),
            y: parse_int(&skill.tier),
            img: row.map(|r| r.icon_path.clone()).unwrap_or_default(),
            effects: effects
                .get(skill.skill.as_str())
                .map(|e| (*e).clone())
                .unwrap_or_default(),
            id: skill.skill.clone(),
            linked_to_node: linked,
            max_level,
            orig_indent: skill.indent.clone(),
            orig_tier: skill.tier.clone(),
            is_hiddent_in_ui: skill.visible_in_ui == "0",
            node_id: (*node).clone(),
            faction: skill.faction_key.clone(),
            subculture: skill.subculture.clone(),
            unlock_rank: row.map_or(0.0, |r| r.unlock_rank),
            auto_unlocks: core.skills_to_auto_unlocks.get(&skill.skill).cloned(),
            group: None,
            localized_title: None,
            localized_description: None,
        });
    }
    layout_columns(&mut skills);
    assign_groups(core, &mut skills, &parent_order, &nodes_to_parents);
    skills
}

fn is_variant(s: &TreeSkill) -> bool {
    !s.faction.is_empty() || !s.subculture.is_empty()
}

/// Rows are the skills sharing an `x`, visited like `Object.values(groupBy(...))` (integer-like keys ascending,
/// then the others in insertion order).
fn layout_columns(skills: &mut [TreeSkill]) {
    let mut order: Vec<String> = Vec::new();
    let mut rows: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, s) in skills.iter().enumerate() {
        let key = whmm_core::js::number_to_string(s.x);
        rows.entry(key.clone())
            .or_insert_with(|| {
                order.push(key.clone());
                Vec::new()
            })
            .push(i);
    }
    let integer_like = |k: &str| {
        k.len() < 11
            && k.bytes().all(|b| b.is_ascii_digit())
            && (k == "0" || !k.starts_with('0'))
            && k.parse::<u64>().is_ok_and(|v| v < 4294967295)
    };
    let mut ints: Vec<&String> = order.iter().filter(|k| integer_like(k)).collect();
    ints.sort_by_key(|k| k.parse::<u64>().unwrap_or(0));
    let rest = order.iter().filter(|k| !integer_like(k));
    let visit: Vec<String> = ints.into_iter().chain(rest).cloned().collect();
    for key in visit {
        let mut row = rows.remove(&key).unwrap_or_default();
        row.sort_by(|&a, &b| {
            let by_y = {
                let d = skills[a].y - skills[b].y;
                if d.is_nan() || d == 0.0 {
                    Ordering::Equal
                } else {
                    d.partial_cmp(&0.0).unwrap_or(Ordering::Equal)
                }
            };
            by_y.then_with(|| (is_variant(&skills[a]) as i32).cmp(&(is_variant(&skills[b]) as i32)))
        });
        let starting = if skills[row[0]].x == 0.0 { 1.0 } else { 0.0 };
        let mut j: f64 = 0.0;
        for i in 0..row.len() {
            let cur = row[i];
            if is_variant(&skills[cur])
                && row.iter().take(i).any(|&other| {
                    other != cur
                        && skills[other].orig_indent == skills[cur].orig_indent
                        && skills[other].orig_tier == skills[cur].orig_tier
                })
            {
                j -= 1.0;
            }
            skills[cur].y = starting + j;
            j += 1.0;
        }
    }
}

fn assign_groups(
    core: &SkillsCore,
    skills: &mut [TreeSkill],
    parent_order: &[String],
    nodes_to_parents: &HashMap<String, Vec<Parent>>,
) {
    let mut by_node: HashMap<&str, usize> = HashMap::new();
    for (i, s) in skills.iter().enumerate() {
        by_node.entry(s.node_id.as_str()).or_insert(i);
    }
    let by_node: HashMap<String, usize> = by_node
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    for node in parent_order {
        let parents = &nodes_to_parents[node];
        if parents.len() < 2 {
            continue;
        }
        for p in parents {
            if let Some(&i) = by_node.get(&p.node_id) {
                skills[i].group = Some(node.clone());
            }
        }
    }
    let subset_children: std::collections::HashSet<&str> = core
        .node_links
        .iter()
        .flat_map(|(_, l)| l.iter())
        .filter(|l| l.link_type == "SUBSET_REQUIRED")
        .map(|l| l.child.as_str())
        .collect();
    for (parent_node, links) in &core.node_links {
        if !subset_children.contains(parent_node.as_str()) {
            continue;
        }
        let mut children: Vec<&str> = Vec::new();
        for l in links.iter().filter(|l| l.link_type == "REQUIRED") {
            if !children.contains(&l.child.as_str()) {
                children.push(&l.child);
            }
        }
        if children.len() < 2 {
            continue;
        }
        let Some(&pi) = by_node.get(parent_node) else {
            continue;
        };
        if skills[pi].is_hiddent_in_ui {
            continue;
        }
        let px = skills[pi].x;
        let same_row: Vec<usize> = children
            .iter()
            .filter_map(|c| by_node.get(*c).copied())
            .filter(|&i| !skills[i].is_hiddent_in_ui && skills[i].x == px)
            .collect();
        if same_row.len() < 2 {
            continue;
        }
        for i in same_row {
            if skills[i].group.as_deref().unwrap_or("").is_empty() {
                skills[i].group = Some(format!("req:{parent_node}"));
            }
        }
    }
}

/// A node's requirements (`getNodeRequirements`); `single`/`multiple` are omitted when unset. On the wire the keys come
/// in the order the TypeScript object got them (`field_order`; see `OrderedRequirement`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NodeRequirement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub single: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multiple: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub num_multiple: Option<Option<i64>>,
    /// Fields in the order they were first set: 0 `single`, 1 `multiple`, 2 `numMultiple`.
    #[serde(skip)]
    field_order: Vec<u8>,
}

impl NodeRequirement {
    fn note_field(&mut self, field: u8) {
        if !self.field_order.contains(&field) {
            self.field_order.push(field);
        }
    }
}

/// A `NodeRequirement` serialised with its keys in `field_order` (a JS object keeps insertion order).
#[derive(Debug, Clone, PartialEq)]
pub struct OrderedRequirement(pub NodeRequirement);

impl specta::Type for OrderedRequirement {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <NodeRequirement as specta::Type>::definition(types)
    }
}

impl Serialize for OrderedRequirement {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let this = &self.0;
        let mut order = this.field_order.clone();
        // Values set without going through the link walk (tests) still serialise, in field order.
        for (field, is_set) in [(0u8, this.single.is_some()), (1, this.multiple.is_some()), (2, this.num_multiple.is_some())] {
            if is_set && !order.contains(&field) {
                order.push(field);
            }
        }
        let mut map = serializer.serialize_map(None)?;
        for field in order {
            match field {
                0 => {
                    if let Some(v) = &this.single {
                        map.serialize_entry("single", v)?;
                    }
                }
                1 => {
                    if let Some(v) = &this.multiple {
                        map.serialize_entry("multiple", v)?;
                    }
                }
                _ => {
                    if let Some(v) = &this.num_multiple {
                        match v {
                            Some(n) => map.serialize_entry("numMultiple", n)?,
                            None => map.serialize_entry("numMultiple", &Option::<i64>::None)?,
                        }
                    }
                }
            }
        }
        map.end()
    }
}

/// `getNodeRequirements` over the whole game's links, keyed by child node in first-seen order.
pub fn node_requirements(core: &SkillsCore) -> Vec<(String, NodeRequirement)> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, NodeRequirement> = HashMap::new();
    for (parent, links) in &core.node_links {
        for link in links {
            let req = map.entry(link.child.clone()).or_insert_with(|| {
                order.push(link.child.clone());
                NodeRequirement::default()
            });
            match link.link_type.as_str() {
                "REQUIRED" => {
                    req.note_field(0);
                    let list = req.single.get_or_insert_with(Vec::new);
                    if !list.contains(parent) {
                        list.push(parent.clone());
                    }
                }
                "SUBSET_REQUIRED" => {
                    req.note_field(1);
                    let list = req.multiple.get_or_insert_with(Vec::new);
                    if !list.contains(parent) {
                        list.push(parent.clone());
                        if let Some(data) = core.node_to_skill.get(&link.child) {
                            req.note_field(2);
                            req.num_multiple = Some(data.required_num_parents);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    order
        .into_iter()
        .map(|k| {
            let v = map.remove(&k).unwrap_or_default();
            (k, v)
        })
        .collect()
}

/// `pickTreeNodeData`: the links, requirements and locks of the tree's nodes (the tree's node keys plus its skills'
/// node ids), in that order (`pickTreeNodeEntries` walks the node ids).
pub struct TreeNodeData {
    pub node_links: Vec<(String, Vec<NodeLink>)>,
    pub node_requirements: Vec<(String, OrderedRequirement)>,
    pub node_to_skill_locks: Vec<(String, Vec<(String, f64)>)>,
}

pub fn pick_tree_node_data(
    core: &SkillsCore,
    nodes: &[String],
    skills: &[TreeSkill],
) -> TreeNodeData {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<&str> = nodes
        .iter()
        .map(String::as_str)
        .chain(skills.iter().map(|s| s.node_id.as_str()))
        .filter(|id| seen.insert(*id))
        .collect();
    let links: HashMap<&str, &Vec<NodeLink>> = core
        .node_links
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let locks: HashMap<&str, &Vec<(String, f64)>> = core
        .node_to_skill_locks
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let mut requirements: HashMap<String, NodeRequirement> =
        node_requirements(core).into_iter().collect();
    TreeNodeData {
        node_links: ids
            .iter()
            .filter_map(|id| links.get(id).map(|v| (id.to_string(), (*v).clone())))
            .collect(),
        node_requirements: ids
            .iter()
            .filter_map(|id| requirements.remove(*id).map(|v| (id.to_string(), OrderedRequirement(v))))
            .collect(),
        node_to_skill_locks: ids
            .iter()
            .filter_map(|id| locks.get(id).map(|v| (id.to_string(), (*v).clone())))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::extract::RawCore;

    fn node(core: &mut RawCore, key: &str, skill: &str, tier: &str, indent: &str, faction: &str) {
        core.nodes.upsert(
            key,
            NodeSkill {
                node: key.into(),
                skill: skill.into(),
                tier: tier.into(),
                indent: indent.into(),
                visible_in_ui: "1".into(),
                faction_key: faction.into(),
                subculture: String::new(),
                required_num_parents: Some(1),
            },
        );
    }

    fn link(core: &mut RawCore, parent: &str, child: &str, ty: &str) {
        let list = core.node_links.entry_or_insert_with(parent, Vec::new);
        list.push(NodeLink {
            child: child.into(),
            child_link_position: "a".into(),
            parent_link_position: "b".into(),
            child_link_position_offset: String::new(),
            parent_link_position_offset: String::new(),
            link_type: ty.into(),
        });
    }

    #[test]
    fn columns_variants_and_convergence_groups() {
        let mut raw = RawCore::default();
        // row 0 holds the gate and two variants sharing a tier/indent spot; row 1 holds two REQUIRED children of the gate
        node(&mut raw, "gate", "sg", "1", "1", "");
        node(&mut raw, "v1", "s1", "2", "1", "");
        node(&mut raw, "v2", "s2", "2", "1", "fac");
        node(&mut raw, "c1", "sc1", "0", "1", "");
        node(&mut raw, "c2", "sc2", "5", "1", "");
        link(&mut raw, "gate", "c1", "REQUIRED");
        link(&mut raw, "gate", "c2", "REQUIRED");
        link(&mut raw, "other", "gate", "SUBSET_REQUIRED");
        let core = raw.derive();
        let nodes: Vec<String> = ["gate", "v1", "v2", "c1", "c2", "missing"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let skills = build_tree_skills(&core, &nodes);
        assert_eq!(skills.len(), 5);
        let by = |n: &str| skills.iter().find(|s| s.node_id == n).unwrap();
        // row x=1 sorted by tier: c1 (0), gate (1), v1 (2), v2 (2, variant after base, shares v1's column), c2 (5)
        assert_eq!(
            (by("c1").y, by("gate").y, by("v1").y, by("v2").y, by("c2").y),
            (0.0, 1.0, 2.0, 2.0, 3.0)
        );
        // the gate is a SUBSET_REQUIRED child elsewhere, so its two same-row REQUIRED children are grouped
        assert_eq!(by("c1").group.as_deref(), Some("req:gate"));
        assert!(by("gate").group.is_none());
        let json = serde_json::to_string(by("gate")).unwrap();
        assert!(json.contains("\"isHiddentInUI\":false") && json.contains("\"x\":1,"));
    }

    #[test]
    fn requirement_keys_follow_the_order_they_were_first_set() {
        let mut raw = RawCore::default();
        node(&mut raw, "a", "sa", "1", "1", "");
        node(&mut raw, "b", "sb", "1", "1", "");
        // `b` is first seen as a SUBSET_REQUIRED child, then gets a REQUIRED parent: multiple, numMultiple, single
        link(&mut raw, "p1", "b", "SUBSET_REQUIRED");
        link(&mut raw, "p2", "b", "REQUIRED");
        // `a` is REQUIRED first: single, multiple, numMultiple
        link(&mut raw, "p1", "a", "REQUIRED");
        link(&mut raw, "p3", "a", "SUBSET_REQUIRED");
        let core = raw.derive();
        let by: HashMap<String, String> = node_requirements(&core)
            .into_iter()
            .map(|(k, v)| (k, serde_json::to_string(&OrderedRequirement(v)).unwrap()))
            .collect();
        assert_eq!(by["b"], r#"{"multiple":["p1"],"numMultiple":1,"single":["p2"]}"#);
        assert_eq!(by["a"], r#"{"single":["p1"],"multiple":["p3"],"numMultiple":1}"#);
    }
}
