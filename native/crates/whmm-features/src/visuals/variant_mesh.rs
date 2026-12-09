//! `buildVariantMeshCatalog` (`src/visuals/variantMesh.ts`): the selectable catalog of a variantmeshdefinition, built over
//! a caller-supplied reader. Pure: no I/O, the XML comes from `whmm_core::xml_check::parse_tree`.
//!
//! Rules kept from the TypeScript, including its quirks: definitions are memoised per catalog by lower-cased normalized
//! path and the memo is order dependent (a definition first reached under another stack is reused even where it
//! would cycle); a cycle yields a diagnostic and no node; `stump_*` slots are skipped; a read error adds its own
//! diagnostic and then the "was not found" one; every diagnostic string is copied.
use std::collections::HashMap;
use std::rc::Rc;

use serde::Serialize;
use whmm_core::js::{is_js_whitespace, lower};
use whmm_core::xml_check::{parse_tree, XmlValue};

use super::{js_trim, normalize_pack_file_path};

const MAX_COMBINATION_COUNT: u64 = 1_000_000;

/// What a reader found for a definition path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadResult {
    /// No such file (`undefined`). Empty text is treated the same way.
    Missing,
    /// The read threw; the message is `error.message`.
    Error(String),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VariantMeshSelection {
    pub slot_path: String,
    #[specta(type = f64)]
    pub choice_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VariantMeshChoice {
    #[specta(type = f64)]
    pub index: usize,
    pub key: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    pub kind: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VariantMeshSlot {
    pub slot_path: String,
    pub name: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_point: Option<String>,
    pub choices: Vec<VariantMeshChoice>,
    #[specta(type = f64)]
    pub default_choice_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<VariantMeshSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VariantMeshCatalog {
    pub asset_path: String,
    pub slots: Vec<VariantMeshSlot>,
    #[specta(type = f64)]
    pub combination_count: u64,
    pub combination_count_capped: bool,
    pub diagnostics: Vec<String>,
}

struct Node {
    model_definition: Option<Rc<Node>>,
    slots: Vec<ResolvedSlot>,
}

struct Candidate {
    index: usize,
    inline: bool,
    target_path: Option<String>,
    node: Option<Rc<Node>>,
}

struct ResolvedSlot {
    name: String,
    attachment_point: Option<String>,
    candidates: Vec<Candidate>,
}

/// A `parse` result value as the TypeScript sees one of its raw nodes.
fn attr<'a>(raw: &'a XmlValue, name: &str) -> Option<&'a XmlValue> {
    match raw {
        XmlValue::Object(o) => o.get(name),
        _ => None,
    }
}

/// `asString`: only strings count, trimmed.
fn as_string(value: Option<&XmlValue>) -> String {
    match value {
        Some(XmlValue::Str(s)) => js_trim(s).to_string(),
        _ => String::new(),
    }
}

fn normalize_value(value: Option<&XmlValue>) -> String {
    normalize_pack_file_path(&as_string(value))
}

/// `asArray`: an array as is, nothing as empty, anything else as one item.
fn as_array(value: Option<&XmlValue>) -> Vec<&XmlValue> {
    match value {
        Some(XmlValue::Array(items)) => items.iter().collect(),
        Some(other) => vec![other],
        None => Vec::new(),
    }
}

fn is_variant_mesh_definition_path(value: &str) -> bool {
    lower(value).ends_with(".variantmeshdefinition")
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `labelOfPath`.
fn label_of_path(value: Option<&str>, fallback: &str) -> String {
    let Some(value) = value.filter(|v| !v.is_empty()) else { return fallback.to_string() };
    let file_name = value.rsplit('\\').next().filter(|s| !s.is_empty()).unwrap_or(value);
    // /\.(?:variantmeshdefinition|rigid_model_v2|wsmodel)$/i: ASCII case folding only.
    let stripped = [".variantmeshdefinition", ".rigid_model_v2", ".wsmodel"]
        .iter()
        .find_map(|ext| {
            let start = file_name.len().checked_sub(ext.len())?;
            (file_name.is_char_boundary(start) && file_name[start..].eq_ignore_ascii_case(ext))
                .then(|| &file_name[..start])
        })
        .unwrap_or(file_name);
    // [_.-]+ to one space, then \s+ to one space.
    let mut spaced = String::with_capacity(stripped.len());
    let mut separator = false;
    for c in stripped.chars() {
        if matches!(c, '_' | '.' | '-') {
            if !separator {
                spaced.push(' ');
            }
            separator = true;
        } else {
            spaced.push(c);
            separator = false;
        }
    }
    let mut collapsed = String::with_capacity(spaced.len());
    let mut space = false;
    for c in spaced.chars() {
        if u16::try_from(c as u32).is_ok_and(is_js_whitespace) {
            if !space {
                collapsed.push(' ');
            }
            space = true;
        } else {
            collapsed.push(c);
            space = false;
        }
    }
    // .trim() then /\b\w/g to upper case: an ASCII word character right after a non-word one (or the start).
    let mut label = String::new();
    let mut previous_word = false;
    for c in js_trim(&collapsed).chars() {
        let word = is_word(c);
        label.push(if word && !previous_word { c.to_ascii_uppercase() } else { c });
        previous_word = word;
    }
    if label.is_empty() {
        fallback.to_string()
    } else {
        label
    }
}

fn capped_multiply(first: u64, second: u64, capped: &mut bool) -> u64 {
    if first == 0 || second == 0 {
        return 0;
    }
    if first > MAX_COMBINATION_COUNT / second {
        *capped = true;
        return MAX_COMBINATION_COUNT;
    }
    first * second
}

fn combination_count_of(node: &Node, capped: &mut bool) -> u64 {
    let mut count = node.model_definition.as_ref().map_or(1, |n| combination_count_of(n, capped));
    for slot in &node.slots {
        if slot.candidates.is_empty() {
            continue;
        }
        let mut slot_count = 0u64;
        for candidate in &slot.candidates {
            let candidate_count = candidate.node.as_ref().map_or(1, |n| combination_count_of(n, capped));
            slot_count = MAX_COMBINATION_COUNT.min(slot_count + candidate_count);
            if slot_count == MAX_COMBINATION_COUNT {
                *capped = true;
            }
        }
        count = capped_multiply(count, slot_count, capped);
    }
    count
}

struct Builder<'a, F: FnMut(&str) -> ReadResult> {
    read: &'a mut F,
    diagnostics: Vec<String>,
    /// `definitionCache`: lower-cased normalized path to the finished result (a missing node is cached too).
    cache: HashMap<String, Option<Rc<Node>>>,
    /// `activeDefinitions`.
    active: Vec<String>,
}

impl<F: FnMut(&str) -> ReadResult> Builder<'_, F> {
    fn read_text(&mut self, path: &str) -> Option<String> {
        match (self.read)(path) {
            ReadResult::Text(text) => Some(text),
            ReadResult::Missing => None,
            ReadResult::Error(message) => {
                self.diagnostics.push(format!("Unable to read VariantMeshDefinition '{path}': {message}"));
                None
            }
        }
    }

    fn parse_node(&mut self, raw: &XmlValue, owner_path: &str) -> Rc<Node> {
        let model_path = normalize_value(attr(raw, "@_model"));
        let model_definition = if !model_path.is_empty() && is_variant_mesh_definition_path(&model_path) {
            self.resolve_definition(&model_path, &format!("model reference in '{owner_path}'"))
        } else {
            None
        };
        let mut slots = Vec::new();
        let raw_slots = match raw {
            XmlValue::Object(o) => as_array(o.get("SLOT")),
            _ => Vec::new(),
        };
        for raw_slot in raw_slots {
            let slot_name = as_string(attr(raw_slot, "@_name"));
            if lower(&slot_name).starts_with("stump_") {
                continue;
            }
            let attach = as_string(attr(raw_slot, "@_attach_point"));
            let mut slot = ResolvedSlot {
                name: slot_name,
                attachment_point: (!attach.is_empty()).then_some(attach),
                candidates: Vec::new(),
            };
            let mut candidate_index = 0;
            let (inline, references) = match raw_slot {
                XmlValue::Object(o) => (as_array(o.get("VARIANT_MESH")), as_array(o.get("VARIANT_MESH_REFERENCE"))),
                _ => (Vec::new(), Vec::new()),
            };
            // The game loader keeps these as separate collections and resolves inline meshes first.
            for raw_child in inline {
                let target = normalize_value(attr(raw_child, "@_model"));
                let node = self.parse_node(raw_child, owner_path);
                slot.candidates.push(Candidate {
                    index: candidate_index,
                    inline: true,
                    target_path: (!target.is_empty()).then_some(target),
                    node: Some(node),
                });
                candidate_index += 1;
            }
            for raw_reference in references {
                let target = normalize_value(attr(raw_reference, "@_definition"));
                let target_path = (!target.is_empty()).then_some(target);
                let node = match &target_path {
                    Some(t) if is_variant_mesh_definition_path(t) => {
                        let context = format!("slot '{}' in '{owner_path}'", slot.name);
                        self.resolve_definition(t, &context)
                    }
                    Some(_) => Some(Rc::new(Node { model_definition: None, slots: Vec::new() })),
                    None => None,
                };
                slot.candidates.push(Candidate { index: candidate_index, inline: false, target_path, node });
                candidate_index += 1;
            }
            slots.push(slot);
        }
        Rc::new(Node { model_definition, slots })
    }

    fn resolve_definition(&mut self, path: &str, context: &str) -> Option<Rc<Node>> {
        let normalized = normalize_pack_file_path(path);
        if normalized.is_empty() {
            self.diagnostics.push(format!("Empty VariantMeshDefinition reference in {context}."));
            return None;
        }
        let key = lower(&normalized);
        if self.active.contains(&key) {
            let mut chain = self.active.clone();
            chain.push(key);
            self.diagnostics.push(format!(
                "VariantMeshDefinition cycle detected while resolving {context}: {}.",
                chain.join(" -> ")
            ));
            return None;
        }
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        self.active.push(key.clone());
        let result = self.resolve_uncached(&normalized, context);
        self.active.pop();
        self.cache.insert(key, result.clone());
        result
    }

    fn resolve_uncached(&mut self, normalized: &str, context: &str) -> Option<Rc<Node>> {
        let text = self.read_text(normalized).filter(|t| !t.is_empty());
        let Some(text) = text else {
            self.diagnostics
                .push(format!("VariantMeshDefinition '{normalized}' was not found while resolving {context}."));
            return None;
        };
        match parse_root(&text, normalized) {
            Ok(raw) => Some(self.parse_node(&raw, normalized)),
            Err(message) => {
                self.diagnostics.push(format!("Unable to parse VariantMeshDefinition '{normalized}': {message}"));
                None
            }
        }
    }
}

fn is_array_tag(name: &str) -> bool {
    matches!(name, "SLOT" | "VARIANT_MESH" | "VARIANT_MESH_REFERENCE")
}

/// `parseRoot`: the first VARIANT_MESH of the document, which must be an object.
fn parse_root(text: &str, asset_path: &str) -> Result<XmlValue, String> {
    let parsed = parse_tree(text, &is_array_tag)?;
    let root = match &parsed {
        XmlValue::Object(o) => o.get("VARIANT_MESH"),
        _ => None,
    };
    let first = match root {
        Some(XmlValue::Array(items)) => items.first(),
        other => other,
    };
    match first {
        Some(object @ XmlValue::Object(_)) => Ok(object.clone()),
        _ => Err(format!("No VARIANT_MESH root was found in '{asset_path}'.")),
    }
}

fn collect_slots(
    node: &Node,
    node_path: &str,
    parent: Option<&VariantMeshSelection>,
    slots: &mut Vec<VariantMeshSlot>,
) {
    if let Some(model) = &node.model_definition {
        collect_slots(model, &format!("{node_path}/model"), parent, slots);
    }
    for (slot_index, slot) in node.slots.iter().enumerate() {
        let slot_path = format!("{node_path}/slot[{slot_index}]");
        let choices: Vec<VariantMeshChoice> = slot
            .candidates
            .iter()
            .map(|c| VariantMeshChoice {
                index: c.index,
                key: format!("{slot_path}/choice[{}]", c.index),
                label: label_of_path(c.target_path.as_deref(), &format!("Variant {}", c.index + 1)),
                target_path: c.target_path.clone(),
                kind: if c.inline { "inline" } else { "reference" },
            })
            .collect();
        let default_choice_index = choices.first().map_or(0, |c| c.index);
        slots.push(VariantMeshSlot {
            slot_path: slot_path.clone(),
            name: if slot.name.is_empty() { format!("slot_{}", slot_index + 1) } else { slot.name.clone() },
            label: label_of_path(Some(&slot.name), &format!("Slot {}", slot_index + 1)),
            attachment_point: slot.attachment_point.clone(),
            choices,
            default_choice_index,
            parent: parent.cloned(),
        });
        for candidate in &slot.candidates {
            if let Some(child) = &candidate.node {
                let selection = VariantMeshSelection { slot_path: slot_path.clone(), choice_index: candidate.index };
                collect_slots(child, &format!("{slot_path}/choice[{}]", candidate.index), Some(&selection), slots);
            }
        }
    }
}

/// Builds the catalog of `asset_path`; `read` returns the text of a definition path (already normalized).
pub fn build_variant_mesh_catalog(asset_path: &str, mut read: impl FnMut(&str) -> ReadResult) -> VariantMeshCatalog {
    let normalized_asset_path = normalize_pack_file_path(asset_path);
    let mut builder = Builder { read: &mut read, diagnostics: Vec::new(), cache: HashMap::new(), active: Vec::new() };
    let root = builder.resolve_definition(&normalized_asset_path, "root");
    let diagnostics = builder.diagnostics;
    let Some(root) = root else {
        return VariantMeshCatalog {
            asset_path: normalized_asset_path,
            slots: Vec::new(),
            combination_count: 1,
            combination_count_capped: false,
            diagnostics,
        };
    };
    let mut slots = Vec::new();
    collect_slots(&root, "root", None, &mut slots);
    let mut capped = false;
    let combination_count = combination_count_of(&root, &mut capped);
    VariantMeshCatalog {
        asset_path: normalized_asset_path,
        slots,
        combination_count,
        combination_count_capped: capped,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(files: &[(&str, &str)]) -> impl FnMut(&str) -> ReadResult {
        let files: HashMap<String, String> = files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect();
        move |path| match files.get(path) {
            Some(text) => ReadResult::Text(text.clone()),
            None => ReadResult::Missing,
        }
    }

    const R: &str = "variantmeshes\\r.variantmeshdefinition";
    const A: &str = "variantmeshes\\a.variantmeshdefinition";
    const B: &str = "variantmeshes\\b.variantmeshdefinition";

    fn vmd(body: &str) -> String {
        format!("<VARIANT_MESH>{body}</VARIANT_MESH>")
    }

    fn slot(name: &str, definition: &str) -> String {
        format!("<SLOT name=\"{name}\"><VARIANT_MESH_REFERENCE definition=\"{definition}\"/></SLOT>")
    }

    #[test]
    fn labels_follow_the_typescript_regexes() {
        // Expected values printed by node for the same inputs through the TypeScript `labelOfPath`.
        let cases = [
            ("a\\b\\c-d_e.f.wsmodel", "C D E F"),
            ("x.RIGID_MODEL_V2", "X"),
            (".wsmodel", "FB"),
            ("été_ünit", "éTé üNit"),
            ("a__b  c", "A B C"),
            ("dir\\", "Dir\\"),
            ("9lives_ab", "9lives Ab"),
            ("a.b.c", "A B C"),
            ("ÀBc deF", "ÀBc DeF"),
            ("a.Variantmeshdefinition", "A"),
            ("x\u{a0}y  z", "X Y Z"),
            ("İx.wsmodel", "İX"),
            ("-_-", "FB"),
            (" ", "FB"),
            ("wm.dotted", "Wm Dotted"),
        ];
        for (input, want) in cases {
            assert_eq!(label_of_path(Some(input), "FB"), want, "{input:?}");
        }
        assert_eq!(label_of_path(None, "FB"), "FB");
        assert_eq!(label_of_path(Some(""), "FB"), "FB");
    }

    #[test]
    fn slots_names_stumps_and_choice_order() {
        let text = vmd("<SLOT name=\"Stump_a\"><VARIANT_MESH model=\"x.rigid_model_v2\"/></SLOT>\
             <SLOT attach_point=\" ap \"><VARIANT_MESH_REFERENCE definition=\"v/ref.variantmeshdefinition\"/>\
             <VARIANT_MESH model=\"v/in.wsmodel\"/></SLOT><SLOT name=\"empty\"/>");
        let catalog = build_variant_mesh_catalog("/", |_| ReadResult::Missing);
        assert_eq!(catalog.diagnostics, ["Empty VariantMeshDefinition reference in root."]);
        assert_eq!((catalog.asset_path.as_str(), catalog.combination_count), ("", 1));
        let catalog = build_variant_mesh_catalog(R, world(&[(R, &text)]));
        assert_eq!(catalog.slots.len(), 2);
        let first = &catalog.slots[0];
        assert_eq!(
            (first.slot_path.as_str(), first.name.as_str(), first.label.as_str()),
            ("root/slot[0]", "slot_1", "Slot 1")
        );
        assert_eq!(first.attachment_point.as_deref(), Some("ap"));
        // Inline meshes come first, then the references.
        assert_eq!(first.choices[0].kind, "inline");
        assert_eq!(first.choices[1].kind, "reference");
        assert_eq!(first.choices[0].target_path.as_deref(), Some("v\\in.wsmodel"));
        assert_eq!(first.choices[1].key, "root/slot[0]/choice[1]");
        // The reference is a definition that cannot be read.
        assert_eq!(
            catalog.diagnostics,
            [format!(
                "VariantMeshDefinition 'v\\ref.variantmeshdefinition' was not found while resolving slot '' in '{R}'."
            )]
        );
        let empty = &catalog.slots[1];
        assert_eq!(
            (empty.slot_path.as_str(), empty.name.as_str(), empty.default_choice_index),
            ("root/slot[1]", "empty", 0)
        );
        assert!(empty.choices.is_empty());
    }

    #[test]
    fn cycles_and_the_order_dependent_memo() {
        let files = [
            (R, vmd(&format!("{}{}", slot("s1", A), slot("s2", B)))),
            (A, vmd(&slot("a", B))),
            (B, vmd(&slot("b", A))),
        ];
        let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
        let catalog = build_variant_mesh_catalog(R, world(&refs));
        // B is resolved first under R -> A -> B, where A is on the stack; that result is kept for R's second slot.
        assert_eq!(
            catalog.diagnostics,
            [format!(
                "VariantMeshDefinition cycle detected while resolving slot 'b' in '{B}': {R} -> {A} -> {B} -> {A}."
            )]
        );
        let paths: Vec<&str> = catalog.slots.iter().map(|s| s.slot_path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "root/slot[0]",
                "root/slot[0]/choice[0]/slot[0]",
                "root/slot[0]/choice[0]/slot[0]/choice[0]/slot[0]",
                "root/slot[1]",
                "root/slot[1]/choice[0]/slot[0]"
            ]
        );
        // Starting at A instead, the same files give a different memo: B -> A is the cycle again but A is the root.
        let from_a = build_variant_mesh_catalog(A, world(&refs));
        assert_eq!(from_a.diagnostics.len(), 1);
        assert!(from_a.diagnostics[0].ends_with(&format!("{A} -> {B} -> {A}.")));
    }

    #[test]
    fn read_errors_missing_and_parse_diagnostics() {
        let mut calls = Vec::new();
        let catalog = build_variant_mesh_catalog(R, |path| {
            calls.push(path.to_string());
            ReadResult::Error("disk on fire".to_string())
        });
        assert_eq!(
            catalog.diagnostics,
            [
                format!("Unable to read VariantMeshDefinition '{R}': disk on fire"),
                format!("VariantMeshDefinition '{R}' was not found while resolving root.")
            ]
        );
        assert_eq!((catalog.combination_count, catalog.combination_count_capped, calls.len()), (1, false, 1));
        // Empty text is "not found".
        let catalog = build_variant_mesh_catalog(R, world(&[(R, "")]));
        assert_eq!(catalog.diagnostics, [format!("VariantMeshDefinition '{R}' was not found while resolving root.")]);
        // A parser throw and a document without an object root.
        let catalog = build_variant_mesh_catalog(R, world(&[(R, "<VARIANT_MESH><!-- x")]));
        assert_eq!(
            catalog.diagnostics,
            [format!("Unable to parse VariantMeshDefinition '{R}': Comment is not closed.")]
        );
        let catalog = build_variant_mesh_catalog(R, world(&[(R, "<VARIANT_MESH/>")]));
        assert_eq!(
            catalog.diagnostics,
            [format!("Unable to parse VariantMeshDefinition '{R}': No VARIANT_MESH root was found in '{R}'.")]
        );
        // An empty reference.
        let text = vmd("<VARIANT_MESH model=\" \"/><VARIANT_MESH_REFERENCE/>");
        assert!(build_variant_mesh_catalog(R, world(&[(R, &text)])).diagnostics.is_empty());
        let text = vmd(&format!("<VARIANT_MESH model=\"{A}\"/>"));
        let catalog = build_variant_mesh_catalog(R, world(&[(R, &text), (A, &vmd(""))]));
        assert!(catalog.diagnostics.is_empty());
    }

    #[test]
    fn model_definitions_and_the_combination_cap() {
        // A model-linked definition comes first under `/model`.
        let text = format!("<VARIANT_MESH model=\"{A}\">{}</VARIANT_MESH>", slot("own", B));
        let catalog = build_variant_mesh_catalog(
            R,
            world(&[
                (R, &text),
                (A, &vmd("<SLOT name=\"m\"><VARIANT_MESH model=\"p.wsmodel\"/></SLOT>")),
                (B, &vmd("")),
            ]),
        );
        let paths: Vec<&str> = catalog.slots.iter().map(|s| s.slot_path.as_str()).collect();
        assert_eq!(paths[0], "root/model/slot[0]");
        assert_eq!(catalog.combination_count, 1);
        // 7 slots of 10 inline meshes: 10^7 is capped at 10^6.
        let many = format!("<SLOT name=\"s\">{}</SLOT>", "<VARIANT_MESH model=\"m.wsmodel\"/>".repeat(10)).repeat(7);
        let catalog = build_variant_mesh_catalog(R, world(&[(R, &vmd(&many))]));
        assert_eq!((catalog.combination_count, catalog.combination_count_capped), (1_000_000, true));
        let few = format!("<SLOT name=\"s\">{}</SLOT>", "<VARIANT_MESH model=\"m.wsmodel\"/>".repeat(3)).repeat(3);
        let catalog = build_variant_mesh_catalog(R, world(&[(R, &vmd(&few))]));
        assert_eq!((catalog.combination_count, catalog.combination_count_capped), (27, false));
    }

    #[test]
    fn json_shape_matches_the_typescript_catalog() {
        let text = vmd("<SLOT name=\"x\"><VARIANT_MESH model=\"a.wsmodel\"/></SLOT>");
        let json = serde_json::to_string(&build_variant_mesh_catalog(R, world(&[(R, &text)]))).unwrap();
        assert_eq!(
            json,
            "{\"assetPath\":\"variantmeshes\\\\r.variantmeshdefinition\",\"slots\":[{\"slotPath\":\"root/slot[0]\",\"name\":\"x\",\"label\":\"X\",\"choices\":[{\"index\":0,\"key\":\"root/slot[0]/choice[0]\",\"label\":\"A\",\"targetPath\":\"a.wsmodel\",\"kind\":\"inline\"}],\"defaultChoiceIndex\":0}],\"combinationCount\":1,\"combinationCountCapped\":false,\"diagnostics\":[]}"
        );
    }
}
