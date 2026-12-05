//! `validateSelectedComposition`, `validateReferenceSymbols` and `validateFixupAndParameterFields` of `planner.ts`.
use std::collections::{HashMap, HashSet};

use whmm_core::json::{Json, JsonObject};

use crate::discovery::Candidate;
use crate::failure::{NativePatchPackageError, PlanError};
use crate::jsx::{array, get, has, hex_bytes, js_string, number, object, text};

pub const MAX_NATIVE_PATCH_PACKAGES: usize = 256;

type Res<T> = Result<T, String>;

pub(crate) fn package_id(manifest: &Json) -> &str {
    get(manifest, "package").and_then(|package| text(package, "id")).unwrap_or("")
}

pub(crate) fn package_version(manifest: &Json) -> &str {
    get(manifest, "package").and_then(|package| text(package, "version")).unwrap_or("")
}

fn package_error(message: String, package_ids: Vec<String>) -> PlanError {
    PlanError::Package(NativePatchPackageError { message, package_ids, packages: Vec::new() })
}

fn parse_big(value: &str) -> u128 {
    let trimmed = value.trim();
    match trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        Some(hex) => u128::from_str_radix(hex, 16).unwrap_or(0),
        None => trimmed.parse().unwrap_or(0),
    }
}

/// `validateSelectedComposition`.
pub fn validate_selected_composition(packages: &[Candidate]) -> Result<(), PlanError> {
    for candidate in packages {
        if let Some(message) = &candidate.validation_error {
            return Err(package_error(message.clone(), vec![package_id(&candidate.manifest).to_string()]));
        }
    }
    if packages.len() > MAX_NATIVE_PATCH_PACKAGES {
        return Err(package_error(format!("more than {MAX_NATIVE_PATCH_PACKAGES} native patch packages are selected"), Vec::new()));
    }
    let selected_by_id: HashMap<&str, &Candidate> = packages.iter().map(|candidate| (package_id(&candidate.manifest), candidate)).collect();
    fn target_hash(candidate: &Candidate) -> Option<&str> {
        get(&candidate.manifest, "target").and_then(|target| text(target, "sha256")).filter(|hash| !hash.is_empty())
    }
    let target_hashes: HashSet<&str> = packages.iter().filter_map(|candidate| target_hash(candidate)).collect();
    if target_hashes.len() > 1 {
        return Err(package_error(
            "selected native patches target different Warhammer3.exe builds".into(),
            packages.iter().filter(|item| target_hash(item).is_some()).map(|item| package_id(&item.manifest).to_string()).collect(),
        ));
    }
    let mut claims: HashMap<String, String> = HashMap::new();
    let mut write_ranges: Vec<(u128, u128, String, String)> = Vec::new();
    for candidate in packages {
        let manifest = &candidate.manifest;
        let id = package_id(manifest);
        for dependency in array(manifest, "requires") {
            let dependency_id = text(dependency, "id").unwrap_or("");
            let dependency_version = text(dependency, "version").unwrap_or("");
            let installed = selected_by_id.get(dependency_id);
            if installed.is_none_or(|installed| package_version(&installed.manifest) != dependency_version) {
                return Err(package_error(format!("{id} requires {dependency_id}@{dependency_version}"), vec![id.to_string()]));
            }
        }
        for conflict in array(manifest, "conflicts") {
            let conflict = conflict.as_str().unwrap_or("");
            if selected_by_id.contains_key(conflict) {
                return Err(package_error(format!("{id} conflicts with selected package {conflict}"), vec![id.to_string(), conflict.to_string()]));
            }
        }
        for claim in array(manifest, "claims") {
            let (domain, key) = (text(claim, "domain").unwrap_or(""), text(claim, "key").unwrap_or(""));
            let claim_key = format!("{domain}\0{key}");
            if let Some(owner) = claims.get(&claim_key) {
                return Err(package_error(format!("native patch claim {domain}:{key} is shared by {owner} and {id}"), vec![owner.clone(), id.to_string()]));
            }
            claims.insert(claim_key, id.to_string());
        }
        for write in array(manifest, "writes") {
            let Some(address) = get(write, "at") else { continue };
            if !get(address, "module").is_some_and(Json::is_truthy) {
                continue;
            }
            let start = parse_big(&js_string(get(address, "rva")));
            let end = start + hex_bytes(text(write, "expected").unwrap_or("")).len() as u128;
            let owner = format!("{id}:{}", js_string(get(write, "id")));
            if let Some((_, _, collision_owner, collision_package)) = write_ranges.iter().find(|(range_start, range_end, _, _)| start < *range_end && *range_start < end) {
                return Err(package_error(format!("native module writes overlap: {collision_owner} and {owner}"), vec![collision_package.clone(), id.to_string()]));
            }
            write_ranges.push((start, end, owner, id.to_string()));
        }
    }
    Ok(())
}

struct SymbolCheck<'a> {
    blocks: HashMap<String, &'a Json>,
    signatures: HashSet<String>,
    symbols: &'a JsonObject,
    active: Vec<String>,
    complete: HashSet<String>,
}

impl SymbolCheck<'_> {
    fn check_ref(&mut self, reference: &Json, at: &str, depth: usize) -> Res<()> {
        if depth > 64 {
            return Err(format!("{at}: address reference nesting is too deep"));
        }
        if has(reference, "block") {
            let name = js_string(get(reference, "block"));
            let Some(block) = self.blocks.get(&name) else { return Err(format!("{at}: unknown block '{name}'")) };
            if let (Some(offset), Some(size)) = (number(reference, "offset"), number(block, "size")) {
                if offset > size {
                    return Err(format!("{at}: block offset exceeds '{name}' size"));
                }
            }
        } else if has(reference, "symbol") {
            self.visit_symbol(&js_string(get(reference, "symbol")))?;
        } else if has(reference, "signature") {
            let name = js_string(get(reference, "signature"));
            if !self.signatures.contains(&name) {
                return Err(format!("{at}: unknown signature '{name}'"));
            }
        } else if has(reference, "relative") {
            if let Some(from) = get(reference, "relative").and_then(|relative| get(relative, "from")) {
                self.check_ref(from, &format!("{at}.relative.from"), depth + 1)?;
            }
        }
        Ok(())
    }

    /// `name in symbols`: the parser builds its objects without a prototype, so only own names are found.
    fn visit_symbol(&mut self, name: &str) -> Res<()> {
        let own = self.symbols.get(name);
        if own.is_none() {
            return Err(format!("symbols: unknown symbol '{name}'"));
        }
        if self.active.iter().any(|active| active == name) {
            return Err(format!("symbols: cycle detected at '{name}'"));
        }
        if self.complete.contains(name) {
            return Ok(());
        }
        self.active.push(name.to_string());
        if let Some(reference) = own {
            self.check_ref(reference, &format!("symbols.{name}"), 0)?;
        }
        self.active.retain(|active| active != name);
        self.complete.insert(name.to_string());
        Ok(())
    }
}

/// `capacity * rowBytes` of a table parameter: ascii columns take `max_bytes + 1`, every other 4.
fn table_row_bytes(parameter: &Json) -> f64 {
    array(parameter, "columns").iter().map(|column| if text(column, "type") == Some("ascii") { number(column, "max_bytes").unwrap_or(f64::NAN) + 1.0 } else { 4.0 }).sum()
}

/// `validateReferenceSymbols`.
pub fn validate_reference_symbols(manifest: &Json) -> Res<()> {
    let blocks: HashMap<String, &Json> = array(manifest, "blocks").iter().map(|block| (js_string(get(block, "id")), block)).collect();
    let signatures: HashSet<String> = match get(manifest, "signatures") {
        Some(Json::Arr(items)) => items.iter().map(|signature| js_string(get(signature, "id"))).collect(),
        _ => HashSet::new(),
    };
    let empty = JsonObject::new();
    let symbols = object(manifest, "symbols").unwrap_or(&empty);
    let mut check = SymbolCheck { blocks, signatures, symbols, active: Vec::new(), complete: HashSet::new() };
    for name in symbols.keys() {
        check.visit_symbol(name)?;
    }
    let mut all_references: Vec<(String, &Json)> = Vec::new();
    for kind in ["guards", "writes"] {
        for (index, item) in array(manifest, kind).iter().enumerate() {
            if let Some(at) = get(item, "at") {
                all_references.push((format!("{kind}[{index}]"), at));
            }
        }
    }
    for (index, item) in array(manifest, "runtime_functions").iter().enumerate() {
        for key in ["begin", "end", "unwind"] {
            if let Some(reference) = get(item, key) {
                all_references.push((format!("runtime_functions[{index}]"), reference));
            }
        }
    }
    for (index, fixup) in array(manifest, "fixups").iter().enumerate() {
        if let Some(target) = get(fixup, "target") {
            all_references.push((format!("fixups[{index}].target"), target));
        }
        if let Some(relative_to) = get(fixup, "relative_to").filter(|value| value.is_truthy()) {
            if !has(relative_to, "write") {
                all_references.push((format!("fixups[{index}].relative_to"), relative_to));
            }
        }
        if let Some(base) = get(fixup, "base").filter(|value| value.is_truthy()) {
            all_references.push((format!("fixups[{index}].base"), base));
        }
    }
    for (at, reference) in all_references {
        check.check_ref(reference, &at, 0)?;
    }
    for (index, parameter) in array(manifest, "parameters").iter().enumerate() {
        let check_destination = |field: Option<&Json>, length: f64, field_name: &str| -> Res<()> {
            let block_id = field.map(|field| js_string(get(field, "block"))).unwrap_or_default();
            let Some(block) = check.blocks.get(&block_id) else { return Err(format!("parameters[{index}].{field_name}: unknown block '{block_id}'")) };
            let offset = field.and_then(|field| number(field, "offset")).unwrap_or(f64::NAN);
            if offset + length > number(block, "size").unwrap_or(f64::NAN) {
                return Err(format!("parameters[{index}].{field_name}: destination exceeds block size"));
            }
            Ok(())
        };
        match text(parameter, "type") {
            Some("ascii_key_list") => {
                check_destination(get(parameter, "count_at"), 4.0, "count_at")?;
                let capacity = number(parameter, "capacity").unwrap_or(f64::NAN);
                let slot = number(parameter, "max_key_bytes").unwrap_or(f64::NAN) + 1.0;
                check_destination(get(parameter, "entries_at"), capacity * slot, "entries_at")?;
            }
            Some("table") => {
                let row_bytes = table_row_bytes(parameter);
                check_destination(get(parameter, "count_at"), 4.0, "count_at")?;
                check_destination(get(parameter, "entries_at"), number(parameter, "capacity").unwrap_or(f64::NAN) * row_bytes, "entries_at")?;
            }
            kind => check_destination(get(parameter, "at"), if kind == Some("bool") { 1.0 } else { 4.0 }, "at")?,
        }
    }
    Ok(())
}

#[derive(Default)]
struct Occupied(HashMap<String, Vec<(f64, f64, String)>>);

impl Occupied {
    fn reserve(&mut self, key: String, start: f64, length: f64, owner: &str) -> Res<()> {
        let safe = |value: f64| value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0;
        if !safe(start) || !safe(length) || start < 0.0 || length <= 0.0 {
            return Err(format!("{owner}: invalid field range"));
        }
        let end = start + length;
        if !safe(end) {
            return Err(format!("{owner}: field arithmetic overflow"));
        }
        let ranges = self.0.entry(key).or_default();
        if let Some((_, _, other)) = ranges.iter().find(|(range_start, range_end, _)| start < *range_end && *range_start < end) {
            return Err(format!("{owner}: overlaps {other}"));
        }
        ranges.push((start, end, owner.to_string()));
        Ok(())
    }
}

/// `validateFixupAndParameterFields`.
pub fn validate_fixup_and_parameter_fields(manifest: &Json) -> Res<()> {
    let block_by_id: HashMap<String, &Json> = array(manifest, "blocks").iter().map(|block| (js_string(get(block, "id")), block)).collect();
    let write_by_id: HashMap<String, &Json> = array(manifest, "writes").iter().map(|write| (js_string(get(write, "id")), write)).collect();
    let mut occupied = Occupied::default();
    for (index, fixup) in array(manifest, "fixups").iter().enumerate() {
        let at = get(fixup, "at").unwrap_or(&Json::Null);
        let size = match text(fixup, "kind") {
            Some("rel8") => 1.0,
            Some("abs64") => 8.0,
            _ => 4.0,
        };
        let offset = number(at, "offset").unwrap_or(f64::NAN);
        if has(at, "block") {
            let block_id = js_string(get(at, "block"));
            let block = block_by_id.get(&block_id);
            if block.is_none_or(|block| offset + size > number(block, "size").unwrap_or(f64::NAN)) {
                return Err(format!("fixups[{index}].at exceeds its block"));
            }
            occupied.reserve(format!("block:{block_id}"), offset, size, &format!("fixups[{index}]"))?;
        } else {
            let write_id = js_string(get(at, "write"));
            let Some(write) = write_by_id.get(&write_id) else { return Err(format!("fixups[{index}].at references unknown write '{write_id}'")) };
            let length = hex_bytes(text(write, "bytes").unwrap_or("")).len() as f64;
            if offset + size > length {
                return Err(format!("fixups[{index}].at exceeds write '{write_id}'"));
            }
            occupied.reserve(format!("write:{write_id}"), offset, size, &format!("fixups[{index}]"))?;
        }
        if let Some(relative_to) = get(fixup, "relative_to").filter(|value| value.is_truthy()) {
            if has(relative_to, "write") {
                let write_id = js_string(get(relative_to, "write"));
                let Some(anchor) = write_by_id.get(&write_id) else { return Err(format!("fixups[{index}].relative_to references unknown write '{write_id}'")) };
                let anchor_length = hex_bytes(text(anchor, "bytes").unwrap_or("")).len() as f64;
                if number(relative_to, "offset").unwrap_or(f64::NAN) > anchor_length {
                    return Err(format!("fixups[{index}].relative_to exceeds write '{write_id}'"));
                }
            }
        }
    }
    for (index, parameter) in array(manifest, "parameters").iter().enumerate() {
        let mut fields: Vec<(Option<&Json>, f64, &str)> = Vec::new();
        match text(parameter, "type") {
            Some("ascii_key_list") => {
                fields.push((get(parameter, "count_at"), 4.0, "count_at"));
                let slot = number(parameter, "max_key_bytes").unwrap_or(f64::NAN) + 1.0;
                fields.push((get(parameter, "entries_at"), number(parameter, "capacity").unwrap_or(f64::NAN) * slot, "entries_at"));
            }
            Some("table") => {
                fields.push((get(parameter, "count_at"), 4.0, "count_at"));
                fields.push((get(parameter, "entries_at"), number(parameter, "capacity").unwrap_or(f64::NAN) * table_row_bytes(parameter), "entries_at"));
            }
            kind => fields.push((get(parameter, "at"), if kind == Some("bool") { 1.0 } else { 4.0 }, "at")),
        }
        for (field, size, field_name) in fields {
            let block_id = field.map(|field| js_string(get(field, "block"))).unwrap_or_default();
            let offset = field.and_then(|field| number(field, "offset")).unwrap_or(f64::NAN);
            let block = block_by_id.get(&block_id);
            if block.is_none_or(|block| offset + size > number(block, "size").unwrap_or(f64::NAN)) {
                return Err(format!("parameters[{index}].{field_name} exceeds its block"));
            }
            occupied.reserve(format!("block:{block_id}"), offset, size, &format!("parameters[{index}].{field_name}"))?;
        }
    }
    Ok(())
}
