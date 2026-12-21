//! Load order rules ("pack A loads before pack B") as the automatic order uses them: a port of the pure half of
//! `src/loadOrderRules.ts` (`resolveLoadOrderRules`, `applyLoadOrderEdges`) plus the active-edge plumbing of
//! `src/modSortingHelpers.ts` (`sortByNameAndLoadOrder` with the rules in force, `src/mainLoadOrderRules.ts`).
//!
//! TypeScript main keeps the resolved edges in a module variable that `refreshMainLoadOrderRules` rebuilds whenever
//! the rules or the scan change. Rust reads the mirrored AppState fields (`loadOrderRules`, `modLoadOrderRules`,
//! `disabledModLoadOrderRules`, `loadOrderRuleDisabledPacks`, `allMods`) at the moment of sorting instead, which gives
//! the same edges. Pinned by `test/launch-baseline/load-order-sort-golden.json` (generated from the TypeScript by
//! `test/launch-baseline/load-order-sort-cases.cjs`).
//!
//! One approximation: the deterministic ordering of candidate rules uses `String#localeCompare`. [`locale_compare`]
//! follows the ICU root collation for ASCII (punctuation, digits, then letters with lowercase before uppercase) and
//! orders other characters by code point after the letters. It only decides which rule of a cycle is dropped.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use whmm_core::json::Json;
use whmm_flows::js_coerce::js_trim;

use super::config::{mod_name, sort_by_name_and_load_order_with};

/// `LoadOrderRule`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadOrderRule {
    pub before: String,
    pub after: String,
    pub source_pack_name: Option<String>,
    pub subject_pack_name: String,
}

impl LoadOrderRule {
    fn from_json(value: &Json, source: Option<&str>) -> Self {
        let text = |key: &str| value.get(key).map(Json::to_js_string).unwrap_or_default();
        Self {
            before: text("before"),
            after: text("after"),
            source_pack_name: source.map(str::to_owned),
            subject_pack_name: text("subjectPackName"),
        }
    }
}

/// `LoadOrderEdges`: earlier pack key -> the pack keys that must follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoadOrderEdges {
    successors: HashMap<String, HashSet<String>>,
    subjects: HashSet<String>,
    edge_count: usize,
}

impl LoadOrderEdges {
    #[cfg(test)]
    pub(crate) fn edge_count(&self) -> usize {
        self.edge_count
    }
}

/// `normalizeLoadOrderPackName`.
fn normalize_pack_name(pack_name: &str) -> String {
    let trimmed = js_trim(pack_name);
    let without_folders = trimmed
        .rfind(['\\', '/'])
        .map_or(trimmed, |at| &trimmed[at + 1..]);
    if without_folders.is_empty() {
        return String::new();
    }
    if without_folders.to_lowercase().ends_with(".pack") {
        without_folders.to_owned()
    } else {
        format!("{without_folders}.pack")
    }
}

/// `loadOrderPackNameKey`.
pub(crate) fn pack_key(pack_name: &str) -> String {
    normalize_pack_name(pack_name).to_lowercase()
}

fn rule_key(rule: &LoadOrderRule) -> String {
    [
        rule.source_pack_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .map(pack_key)
            .unwrap_or_default(),
        pack_key(&rule.before),
        pack_key(&rule.after),
    ]
    .join("\t")
}

fn pair_key(rule: &LoadOrderRule) -> String {
    let mut keys = [pack_key(&rule.before), pack_key(&rule.after)];
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys.join("\t")
}

/// `buildLoadOrderEdges`.
fn build_edges(rules: &[LoadOrderRule]) -> LoadOrderEdges {
    let mut edges = LoadOrderEdges::default();
    for rule in rules {
        let (before, after) = (pack_key(&rule.before), pack_key(&rule.after));
        if before.is_empty() || after.is_empty() || before == after {
            continue;
        }
        if edges
            .successors
            .entry(before.clone())
            .or_default()
            .insert(after.clone())
        {
            edges.edge_count += 1;
        }
        let subject = pack_key(&rule.subject_pack_name);
        if subject == before || subject == after {
            edges.subjects.insert(subject);
        } else {
            edges.subjects.insert(before);
            edges.subjects.insert(after);
        }
    }
    edges
}

fn can_reach(successors: &HashMap<String, HashSet<String>>, from: &str, to: &str) -> bool {
    let mut seen: HashSet<&str> = HashSet::from([from]);
    let mut stack = vec![from];
    while let Some(current) = stack.pop() {
        if current == to {
            return true;
        }
        for next in successors.get(current).into_iter().flatten() {
            if seen.insert(next.as_str()) {
                stack.push(next.as_str());
            }
        }
    }
    false
}

/// ICU root collation weight of an ASCII character: `(primary, case)`; `None` for anything else.
fn ascii_weight(ch: char) -> Option<(u32, u32)> {
    const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    if ch.is_ascii_whitespace() || ch == '\u{0b}' {
        return Some((1 + ch as u32, 0));
    }
    if let Some(position) = PUNCTUATION.find(ch) {
        return Some((100 + position as u32, 0));
    }
    if ch.is_ascii_digit() {
        return Some((200 + ch as u32 - '0' as u32, 0));
    }
    if ch.is_ascii_alphabetic() {
        let lower = ch.to_ascii_lowercase() as u32 - 'a' as u32;
        return Some((300 + lower, u32::from(ch.is_ascii_uppercase())));
    }
    None
}

/// `String#localeCompare` of two names (see the module text for what is approximated).
pub(crate) fn locale_compare(first: &str, second: &str) -> Ordering {
    let primary = |ch: char| -> (u32, u32) {
        ascii_weight(ch).unwrap_or_else(|| {
            let lower = ch.to_lowercase().next().unwrap_or(ch);
            (1000 + lower as u32, u32::from(lower != ch))
        })
    };
    let weights = |text: &str| text.chars().map(primary).collect::<Vec<_>>();
    let (a, b) = (weights(first), weights(second));
    let by_primary = a.iter().map(|w| w.0).cmp(b.iter().map(|w| w.0));
    if by_primary != Ordering::Equal {
        return by_primary;
    }
    a.iter().map(|w| w.1).cmp(b.iter().map(|w| w.1))
}

fn compare_for_determinism(first: &LoadOrderRule, second: &LoadOrderRule) -> Ordering {
    locale_compare(
        first.source_pack_name.as_deref().unwrap_or_default(),
        second.source_pack_name.as_deref().unwrap_or_default(),
    )
    .then_with(|| locale_compare(&pack_key(&first.before), &pack_key(&second.before)))
    .then_with(|| locale_compare(&pack_key(&first.after), &pack_key(&second.after)))
}

/// The inputs of `resolveLoadOrderRules`.
pub(crate) struct ResolveInput {
    pub user_rules: Vec<LoadOrderRule>,
    /// Pack name -> the rules that pack ships, in the order the object lists them.
    pub mod_rules: Vec<(String, Vec<LoadOrderRule>)>,
    pub disabled_rule_keys: HashSet<String>,
    pub disabled_pack_names: Vec<String>,
    pub present_pack_names: Vec<String>,
}

/// `resolveLoadOrderRules`, edges only (the conflict lists are for the rules tab).
pub(crate) fn resolve_load_order_rules(input: &ResolveInput) -> LoadOrderEdges {
    let present: HashSet<String> = input
        .present_pack_names
        .iter()
        .map(|n| pack_key(n))
        .collect();
    let disabled_packs: HashSet<String> = input
        .disabled_pack_names
        .iter()
        .map(|n| pack_key(n))
        .collect();

    // 1. Mod rules the user switched off never reach a later stage.
    let mut live_mod_rules: Vec<LoadOrderRule> = Vec::new();
    for (source, rules) in &input.mod_rules {
        let pack_disabled = disabled_packs.contains(&pack_key(source));
        for rule in rules {
            let rule = LoadOrderRule {
                source_pack_name: Some(source.clone()),
                ..rule.clone()
            };
            if !(pack_disabled || input.disabled_rule_keys.contains(&rule_key(&rule))) {
                live_mod_rules.push(rule);
            }
        }
    }

    // 2. A rule needs both of its packs present.
    let usable = |rule: &LoadOrderRule| {
        let (before, after) = (pack_key(&rule.before), pack_key(&rule.after));
        !(before.is_empty() || after.is_empty() || before == after)
            && present.contains(&before)
            && present.contains(&after)
    };
    let user_rules: Vec<LoadOrderRule> = input
        .user_rules
        .iter()
        .map(|rule| LoadOrderRule {
            source_pack_name: None,
            ..rule.clone()
        })
        .filter(|rule| usable(rule))
        .collect();
    let mod_rules: Vec<LoadOrderRule> = live_mod_rules
        .into_iter()
        .filter(|rule| usable(rule))
        .collect();

    // 3. One rule per pair, the user's own always winning (a Map: a repeated key keeps its first position).
    let mut pair_order: Vec<String> = Vec::new();
    let mut by_pair: HashMap<String, LoadOrderRule> = HashMap::new();
    for rule in user_rules {
        let key = pair_key(&rule);
        if by_pair.insert(key.clone(), rule).is_none() {
            pair_order.push(key);
        }
    }
    let user_pairs: HashSet<String> = pair_order.iter().cloned().collect();
    let mut mod_pair_order: Vec<String> = Vec::new();
    let mut mod_by_pair: HashMap<String, Vec<LoadOrderRule>> = HashMap::new();
    for rule in mod_rules {
        let key = pair_key(&rule);
        if user_pairs.contains(&key) {
            continue;
        }
        mod_by_pair
            .entry(key.clone())
            .or_insert_with(|| {
                mod_pair_order.push(key);
                Vec::new()
            })
            .push(rule);
    }

    // 4. Mods that disagree about a pair cancel out.
    for key in mod_pair_order {
        let rules = &mod_by_pair[&key];
        let direction = pack_key(&rules[0].before);
        if rules.iter().all(|rule| pack_key(&rule.before) == direction)
            && by_pair.insert(key.clone(), rules[0].clone()).is_none()
        {
            pair_order.push(key);
        }
    }

    // 5. Accept edges in a fixed order so the rule dropped to break a cycle never varies.
    let mut candidates: Vec<LoadOrderRule> =
        pair_order.iter().map(|key| by_pair[key].clone()).collect();
    candidates.sort_by(|first, second| {
        match (
            first.source_pack_name.is_none(),
            second.source_pack_name.is_none(),
        ) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => compare_for_determinism(first, second),
        }
    });
    let mut accepted: HashMap<String, HashSet<String>> = HashMap::new();
    let mut rules: Vec<LoadOrderRule> = Vec::new();
    for rule in candidates {
        let (before, after) = (pack_key(&rule.before), pack_key(&rule.after));
        if can_reach(&accepted, &after, &before) {
            continue;
        }
        accepted.entry(before).or_default().insert(after);
        rules.push(rule);
    }
    build_edges(&rules)
}

fn transitive_successors(edges: &LoadOrderEdges) -> HashMap<String, HashSet<String>> {
    let mut result = HashMap::new();
    for (start, direct) in &edges.successors {
        let mut reached: HashSet<String> = HashSet::new();
        let mut stack: Vec<&String> = direct.iter().collect();
        while let Some(key) = stack.pop() {
            if !reached.insert(key.clone()) {
                continue;
            }
            stack.extend(edges.successors.get(key).into_iter().flatten());
        }
        reached.remove(start);
        result.insert(start.clone(), reached);
    }
    result
}

fn place_movers<T: Clone>(
    sorted: &[T],
    key_of: &impl Fn(&T) -> String,
    movers: &HashSet<String>,
    successors: &HashMap<String, HashSet<String>>,
    predecessors: &HashMap<String, HashSet<String>>,
) -> Vec<T> {
    let mut result: Vec<T> = sorted
        .iter()
        .filter(|item| !movers.contains(&key_of(item)))
        .cloned()
        .collect();
    for (base, item) in sorted.iter().enumerate() {
        let key = key_of(item);
        if !movers.contains(&key) {
            continue;
        }
        let (must_follow, must_precede) = (predecessors.get(&key), successors.get(&key));
        let (mut earliest, mut latest) = (0usize, result.len());
        for (index, placed) in result.iter().enumerate() {
            let placed_key = key_of(placed);
            if must_follow.is_some_and(|set| set.contains(&placed_key)) {
                earliest = earliest.max(index + 1);
            }
            if must_precede.is_some_and(|set| set.contains(&placed_key)) {
                latest = latest.min(index);
            }
        }
        let preferred = base.min(result.len());
        let at = earliest.max(latest.min(preferred));
        result.insert(at, item.clone());
    }
    result
}

fn violated_edges<T>(
    order: &[T],
    key_of: &impl Fn(&T) -> String,
    edges: &LoadOrderEdges,
) -> Vec<(String, String)> {
    let mut position: HashMap<String, usize> = HashMap::new();
    for (index, item) in order.iter().enumerate() {
        position.entry(key_of(item)).or_insert(index);
    }
    let mut violated = Vec::new();
    for (before, afters) in &edges.successors {
        let Some(before_position) = position.get(before) else {
            continue;
        };
        for after in afters {
            if position
                .get(after)
                .is_some_and(|after_position| before_position > after_position)
            {
                violated.push((before.clone(), after.clone()));
            }
        }
    }
    violated
}

/// `applyLoadOrderEdges`: reorders an already sorted list so it also satisfies the rules, moving as little as possible.
pub(crate) fn apply_load_order_edges<T: Clone>(
    sorted: Vec<T>,
    key_of: impl Fn(&T) -> String,
    edges: &LoadOrderEdges,
) -> Vec<T> {
    if edges.edge_count == 0 || sorted.len() < 2 {
        return sorted;
    }
    let successors = transitive_successors(edges);
    let mut predecessors: HashMap<String, HashSet<String>> = HashMap::new();
    for (before, afters) in &successors {
        for after in afters {
            predecessors
                .entry(after.clone())
                .or_default()
                .insert(before.clone());
        }
    }
    let mut movers = edges.subjects.clone();
    let mut result = place_movers(&sorted, &key_of, &movers, &successors, &predecessors);
    loop {
        let violated = violated_edges(&result, &key_of, edges);
        if violated.is_empty() {
            break;
        }
        let before_count = movers.len();
        for (before, after) in violated {
            movers.insert(before);
            movers.insert(after);
        }
        if movers.len() == before_count {
            break;
        }
        result = place_movers(&sorted, &key_of, &movers, &successors, &predecessors);
    }
    result
}

/// `sortByNameAndLoadOrder(mods, edges)` on renderer `Mod` objects.
pub(crate) fn sort_mods_with_edges(mods: Vec<Json>, edges: &LoadOrderEdges) -> Vec<Json> {
    sort_by_name_and_load_order_with(mods, &|sorted| {
        apply_load_order_edges(sorted, |item| pack_key(&mod_name(item)), edges)
    })
}

fn rules_of(value: Option<&Json>, source: Option<&str>) -> Vec<LoadOrderRule> {
    value
        .and_then(Json::as_arr)
        .into_iter()
        .flatten()
        .map(|rule| LoadOrderRule::from_json(rule, source))
        .collect()
}

fn strings_of(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_arr)
        .into_iter()
        .flatten()
        .map(Json::to_js_string)
        .collect()
}

impl super::state::AppState {
    /// `refreshMainLoadOrderRules`: the edges the mirrored rules and the scanned packs give right now.
    pub(crate) fn load_order_edges(&self) -> LoadOrderEdges {
        let input = self.read(|inner| {
            let fields = &inner.fields;
            ResolveInput {
                user_rules: rules_of(fields.get("loadOrderRules"), None),
                mod_rules: fields
                    .get("modLoadOrderRules")
                    .and_then(Json::as_obj)
                    .into_iter()
                    .flat_map(|object| object.iter())
                    .map(|(name, rules)| (name.clone(), rules_of(Some(rules), Some(name))))
                    .collect(),
                disabled_rule_keys: strings_of(fields.get("disabledModLoadOrderRules"))
                    .into_iter()
                    .collect(),
                disabled_pack_names: strings_of(fields.get("loadOrderRuleDisabledPacks")),
                present_pack_names: fields
                    .get("allMods")
                    .and_then(Json::as_arr)
                    .into_iter()
                    .flatten()
                    .map(|item| item.get("name").map(Json::to_js_string).unwrap_or_default())
                    .collect(),
            }
        });
        resolve_load_order_rules(&input)
    }

    /// `sortByNameAndLoadOrder` with the active rules: what main's launch, manual-flow and list code call.
    pub(crate) fn sort_by_name_and_load_order(&self, mods: Vec<Json>) -> Vec<Json> {
        let edges = self.load_order_edges();
        sort_mods_with_edges(mods, &edges)
    }
}

#[cfg(test)]
#[path = "load_order_rules_tests.rs"]
mod tests;
