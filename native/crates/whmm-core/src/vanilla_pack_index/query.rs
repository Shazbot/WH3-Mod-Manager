//! The queries of `src/vanillaPackIndex/format.ts` and the pure helpers of `select.ts`, ported step for step.
//!
//! Predicates (`includeFile`, `includeBranch`, `matches`) are closures over UTF-16 code units. Result "maps" keep
//! the JS `Map` semantics: insertion order, and a repeated key replaces the value in the position of the first.
use std::collections::{HashMap, HashSet};

use super::{lower_units, normalize_path, units_to_string, VanillaPackIndex};

const BACKSLASH: u16 = 0x5c;
const MAX_UNIT: u16 = 0xffff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChild {
    pub path: Vec<u16>,
    pub is_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChildrenPage {
    pub children: Vec<TreeChild>,
    pub has_more: bool,
    pub next_offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileSearchResult {
    pub file_paths: Vec<Vec<u16>>,
    pub folder_paths: Vec<Vec<u16>>,
    pub truncated: bool,
}

/// An insertion ordered map with `Map.prototype.set` semantics.
struct OrderedMap<V> {
    positions: HashMap<Vec<u16>, usize>,
    entries: Vec<(Vec<u16>, V)>,
}

impl<V> OrderedMap<V> {
    fn new() -> Self {
        Self { positions: HashMap::new(), entries: Vec::new() }
    }
    fn set(&mut self, key: Vec<u16>, value: V) {
        match self.positions.get(&key) {
            Some(&at) => self.entries[at].1 = value,
            None => {
                self.positions.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }
}

fn concat(parts: &[&[u16]]) -> Vec<u16> {
    parts.concat()
}

fn strip_trailing_backslashes(mut units: Vec<u16>) -> Vec<u16> {
    while units.last() == Some(&BACKSLASH) {
        units.pop();
    }
    units
}

/// `rangePrefix`, and the lower-bound target that ends the folder's range.
fn folder_range(normalized_prefix: &[u16]) -> (Vec<u16>, Vec<u16>) {
    if normalized_prefix.is_empty() {
        (Vec::new(), vec![MAX_UNIT])
    } else {
        (concat(&[normalized_prefix, &[BACKSLASH]]), concat(&[normalized_prefix, &[MAX_UNIT]]))
    }
}

/// `findVanillaPackContaining`.
pub fn find_pack_containing<'a>(index: &'a VanillaPackIndex, pack_file_path: &str) -> Option<&'a str> {
    let rank = index.block().find_rank(&normalize_path(pack_file_path))?;
    index.pack_name_at(rank)
}

/// `collectVanillaFilesUnderPrefix`: `(path, winning pack)` in rank order.
pub fn files_under_prefix<'a>(index: &'a VanillaPackIndex, prefix: &str) -> Vec<(Vec<u16>, &'a str)> {
    let (start, end) = index.block().prefix_range(&normalize_path(prefix));
    let mut files = OrderedMap::new();
    for rank in start..end {
        let path = index.block().entry(rank);
        let pack = index.pack_name_at(rank);
        if let (Some(path), Some(pack)) = (path, pack) {
            files.set(path, pack);
        }
    }
    files.entries
}

/// `findVanillaPacksUnderPrefix`: distinct winning packs under a folder, in load order.
pub fn packs_under_prefix<'a>(index: &'a VanillaPackIndex, prefix: &str) -> Vec<&'a str> {
    let (start, end) = index.block().prefix_range(&normalize_path(prefix));
    let ids: std::collections::BTreeSet<u16> = (start..end).map(|rank| index.pack_id_at(rank)).collect();
    ids.into_iter().filter_map(|id| index.pack_names().get(id as usize).map(String::as_str)).collect()
}

/// `collectVanillaFilesMatching`: walks every path.
pub fn files_matching(index: &VanillaPackIndex, matches: impl Fn(&[u16]) -> bool) -> Vec<(Vec<u16>, &str)> {
    let mut files = OrderedMap::new();
    index.block().for_each(|rank, path| {
        if matches(path) {
            if let Some(pack) = index.pack_name_at(rank) {
                files.set(path.to_vec(), pack);
            }
        }
        true
    });
    files.entries
}

/// `collectVanillaPackTreeChildren`: every immediate child of a folder, keyed by its lower-cased path.
pub fn tree_children(
    index: &VanillaPackIndex,
    prefix: &str,
    include_file: &dyn Fn(&[u16]) -> bool,
    include_branch: &dyn Fn(&[u16]) -> bool,
) -> Vec<TreeChild> {
    let block = index.block();
    let normalized = strip_trailing_backslashes(normalize_path(prefix));
    let (range_prefix, end_target) = folder_range(&normalized);
    let start = block.lower_bound(&range_prefix);
    let end = block.lower_bound(&end_target);
    let mut children: OrderedMap<TreeChild> = OrderedMap::new();

    let mut rank = start;
    while rank < end {
        let Some(file_path) = block.entry(rank) else { break };
        if !file_path.starts_with(&range_prefix) {
            break;
        }
        let relative = &file_path[range_prefix.len()..];
        let Some(separator) = relative.iter().position(|&u| u == BACKSLASH) else {
            if include_file(&file_path) {
                children.set(lower_units(&file_path), TreeChild { path: file_path.clone(), is_branch: false });
            }
            rank += 1;
            continue;
        };
        let child_path = concat(&[&range_prefix, &relative[..separator]]);
        let child_end = block.lower_bound(&concat(&[&child_path, &[BACKSLASH, MAX_UNIT]]));
        if include_branch(&child_path) {
            let branch_prefix = concat(&[&child_path, &[BACKSLASH]]);
            let mut has_included_file = include_file(&file_path);
            if !has_included_file {
                block.for_each_in_range(rank + 1, child_end, |_, candidate| {
                    if !candidate.starts_with(&branch_prefix) {
                        return true;
                    }
                    if include_file(candidate) {
                        has_included_file = true;
                        return false;
                    }
                    true
                });
            }
            if has_included_file {
                children.set(lower_units(&child_path), TreeChild { path: child_path, is_branch: true });
            }
        }
        rank = (rank + 1).max(child_end);
    }
    children.entries.into_iter().map(|(_, child)| child).collect()
}

/// `Math.max(0, Math.floor(Number.isFinite(x) ? x : 0))`, saturating into `usize`.
pub fn js_clamp_count(value: f64) -> usize {
    let value = if value.is_finite() { value.floor() } else { 0.0 };
    value.max(0.0) as usize
}

/// The `addChild` closure of the page variant: counts every distinct child, keeps the ones inside the window.
struct PageBuilder {
    offset: usize,
    limit: usize,
    children: Vec<TreeChild>,
    child_count: usize,
    last_path: Option<Vec<u16>>,
    last_child: Option<usize>,
}

impl PageBuilder {
    fn add(&mut self, child_path: &[u16], is_branch: bool) {
        if self.last_path.as_deref() == Some(child_path) {
            if let (Some(at), true) = (self.last_child, is_branch) {
                self.children[at].is_branch = true;
            }
            return;
        }
        self.last_path = Some(child_path.to_vec());
        self.last_child = None;
        if self.child_count >= self.offset && self.children.len() < self.limit {
            self.last_child = Some(self.children.len());
            self.children.push(TreeChild { path: child_path.to_vec(), is_branch });
        }
        self.child_count += 1;
    }
}

/// `collectVanillaPackTreeChildrenPageFromFlat`.
pub fn tree_children_page(
    index: &VanillaPackIndex,
    prefix: &str,
    offset: f64,
    limit: f64,
    include_file: &dyn Fn(&[u16]) -> bool,
    include_branch: &dyn Fn(&[u16]) -> bool,
) -> TreeChildrenPage {
    let block = index.block();
    let normalized = strip_trailing_backslashes(normalize_path(prefix));
    let (range_prefix, end_target) = folder_range(&normalized);
    let range_start = block.lower_bound(&range_prefix);
    let range_end = block.lower_bound(&end_target);
    let safe_offset = js_clamp_count(offset);
    let safe_limit = js_clamp_count(limit);
    let target_child_count = safe_offset.saturating_add(safe_limit).saturating_add(1);
    let mut page = PageBuilder { offset: safe_offset, limit: safe_limit, children: Vec::new(), child_count: 0, last_path: None, last_child: None };

    let mut rank = range_start;
    while rank < range_end && page.child_count < target_child_count {
        let Some(file_path) = block.entry(rank) else { break };
        if !file_path.starts_with(&range_prefix) {
            break;
        }
        let relative = &file_path[range_prefix.len()..];
        let Some(separator) = relative.iter().position(|&u| u == BACKSLASH) else {
            if include_file(&file_path) {
                page.add(&file_path, false);
            }
            rank += 1;
            continue;
        };
        let child_path = concat(&[&range_prefix, &relative[..separator]]);
        let branch_end = block.lower_bound(&concat(&[&child_path, &[BACKSLASH, MAX_UNIT]]));
        if include_branch(&child_path) {
            let mut has_included_file = include_file(&file_path);
            if !has_included_file {
                let branch_prefix = concat(&[&child_path, &[BACKSLASH]]);
                let branch_start = block.lower_bound(&child_path);
                block.for_each_in_range(branch_start, branch_end, |_, candidate| {
                    if candidate != child_path.as_slice() && !candidate.starts_with(&branch_prefix) {
                        return true;
                    }
                    if include_file(candidate) {
                        has_included_file = true;
                        return false;
                    }
                    true
                });
            }
            if has_included_file {
                page.add(&child_path, true);
            }
        }
        rank = (rank + 1).max(branch_end);
    }

    let has_more = page.child_count > safe_offset.saturating_add(safe_limit);
    let next_offset = has_more.then(|| safe_offset + page.children.len());
    TreeChildrenPage { children: page.children, has_more, next_offset }
}

/// JS `String.prototype.trim` on code units (WhiteSpace and LineTerminator of the spec).
fn is_js_whitespace(unit: u16) -> bool {
    matches!(unit, 0x09..=0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

fn js_trim(units: &[u16]) -> &[u16] {
    let start = units.iter().position(|&u| !is_js_whitespace(u)).unwrap_or(units.len());
    let end = units.iter().rposition(|&u| !is_js_whitespace(u)).map_or(start, |i| i + 1);
    &units[start..end]
}

fn includes(haystack: &[u16], needle: &[u16]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}

/// `searchVanillaPackFileTree` (`maxResults` defaults to 1000 at the caller).
pub fn search_file_tree(
    index: &VanillaPackIndex,
    query: &str,
    max_results: f64,
    include_file: &dyn Fn(&[u16]) -> bool,
) -> FileSearchResult {
    let normalized = normalize_path(query);
    let needle = js_trim(&normalized);
    if needle.is_empty() {
        return FileSearchResult::default();
    }
    let safe_max = js_clamp_count(if max_results.is_finite() { max_results } else { 1000.0 }).max(1);
    let mut result = FileSearchResult::default();
    let mut keys: HashSet<(bool, Vec<u16>)> = HashSet::new();

    let mut add_result = |path: &[u16], is_file: bool, result: &mut FileSearchResult| -> bool {
        let key = (is_file, path.to_vec());
        if keys.contains(&key) {
            return true;
        }
        if keys.len() >= safe_max {
            result.truncated = true;
            return false;
        }
        keys.insert(key);
        if is_file {
            result.file_paths.push(path.to_vec());
        } else {
            result.folder_paths.push(path.to_vec());
        }
        true
    };

    index.block().for_each(|_, file_path| {
        if !include_file(file_path) {
            return true;
        }
        let segments: Vec<&[u16]> = file_path.split(|&u| u == BACKSLASH).collect();
        let file_name = segments.last().copied().unwrap_or(file_path);
        if includes(file_name, needle) && !add_result(file_path, true, &mut result) {
            return false;
        }
        let mut folder_path: Vec<u16> = Vec::new();
        for segment in &segments[..segments.len() - 1] {
            if folder_path.is_empty() {
                folder_path = segment.to_vec();
            } else {
                folder_path.push(BACKSLASH);
                folder_path.extend_from_slice(segment);
            }
            if includes(segment, needle) && !add_result(&folder_path, false, &mut result) {
                return false;
            }
        }
        true
    });
    result
}

// ---------------------------------------------------------------------------------------------------------------
// select.ts

/// JS `toLowerCase` on a Rust string.
fn js_lower(text: &str) -> String {
    units_to_string(&lower_units(&text.encode_utf16().collect::<Vec<u16>>()))
}

/// `packNameOf`: the file name after the last separator of either kind, lower-cased.
fn pack_name_of(pack_path: &str) -> String {
    let start = pack_path.rfind(['\\', '/']).map_or(0, |at| at + 1);
    js_lower(&pack_path[start..])
}

fn select_paths_for_pack_names(names: &HashSet<String>, in_load_order: &[String]) -> Vec<String> {
    in_load_order.iter().filter(|path| names.contains(&pack_name_of(path))).cloned().collect()
}

/// `selectVanillaPacksHoldingFiles`.
pub fn select_packs_holding_files(index: &VanillaPackIndex, file_paths: &[String], pack_paths_in_load_order: &[String]) -> Vec<String> {
    let names: HashSet<String> = file_paths.iter().filter_map(|p| find_pack_containing(index, p)).filter(|n| !n.is_empty()).map(js_lower).collect();
    select_paths_for_pack_names(&names, pack_paths_in_load_order)
}

/// `select_packs_holding_files(index, &[path], packs).first()` for many paths: the pack path per lower-cased pack name
/// (the first one in load order) is computed once instead of once per file.
pub struct FirstPackPathByName(HashMap<String, String>);

impl FirstPackPathByName {
    pub fn new(pack_paths_in_load_order: &[String]) -> Self {
        let mut first: HashMap<String, String> = HashMap::new();
        for path in pack_paths_in_load_order {
            first.entry(pack_name_of(path)).or_insert_with(|| path.clone());
        }
        FirstPackPathByName(first)
    }

    /// The pack path that `select_packs_holding_files` lists first for `file_path`.
    pub fn first_pack_holding(&self, index: &VanillaPackIndex, file_path: &str) -> Option<String> {
        let name = find_pack_containing(index, file_path).filter(|n| !n.is_empty()).map(js_lower)?;
        self.0.get(&name).cloned()
    }
}

/// `selectPackPathsToSearch`.
pub fn select_pack_paths_to_search(
    index: &VanillaPackIndex,
    file_paths: &[String],
    pack_paths_by_priority: &[String],
    vanilla_pack_names: &HashSet<String>,
) -> Vec<String> {
    let vanilla_name_of = |pack_path: &str| -> Option<String> {
        let name = pack_name_of(pack_path);
        // `!!packName`: an empty name is falsy in the TypeScript.
        (vanilla_pack_names.contains(&name) && !name.is_empty()).then_some(name)
    };
    let searchable: HashSet<String> = pack_paths_by_priority.iter().filter_map(|p| vanilla_name_of(p)).collect();
    let mut wanted: HashSet<String> = HashSet::new();
    for file_path in file_paths {
        let Some(name) = find_pack_containing(index, file_path).map(js_lower).filter(|n| !n.is_empty()) else { continue };
        if !searchable.contains(&name) {
            return pack_paths_by_priority.to_vec();
        }
        wanted.insert(name);
    }
    pack_paths_by_priority
        .iter()
        .filter(|path| match vanilla_name_of(path) {
            None => true,
            Some(name) => wanted.contains(&name),
        })
        .cloned()
        .collect()
}

/// `selectVanillaPacksHoldingTables`.
pub fn select_packs_holding_tables(index: &VanillaPackIndex, prefixes: &[String], pack_paths_in_load_order: &[String]) -> Vec<String> {
    let mut names: HashSet<String> = HashSet::new();
    for prefix in prefixes {
        for name in packs_under_prefix(index, prefix) {
            names.insert(js_lower(name));
        }
    }
    select_paths_for_pack_names(&names, pack_paths_in_load_order)
}
