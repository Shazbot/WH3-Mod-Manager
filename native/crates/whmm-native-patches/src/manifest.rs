//! `parseAndValidateNativePatchManifest` (`src/nativePatches/manifest.ts`): the structural schema (ajv, see `schema.rs`)
//! plus the semantic validation, with TypeScript's error texts. The validated manifest is returned as the JSON TypeScript
//! mutates it into (lower-cased hashes, a normalised RVA, a defaulted signature scope, de-duplicated default key lists).
use std::collections::HashSet;

use crate::jsonparse::parse_json_without_duplicate_keys;
use crate::{schema, semver};
use whmm_core::json::{Json, JsonObject};

pub const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_BLOCK_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
const LOADER_VERSION: &str = "2.2.0";
const CAPABILITIES: [&str; 6] = ["blocks.v1", "fixups.v1", "win64-unwind.v1", "startup-activation.v1", "signatures.v2", "table-parameters.v1"];
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

type Res<T> = Result<T, String>;

pub fn text_of(value: Option<&Json>) -> String {
    value.map(Json::to_js_string).unwrap_or_else(|| "undefined".into())
}

fn exact_keys(value: &JsonObject, required: &[&str], optional: &[&str], at: &str) -> Res<()> {
    for key in required {
        if !value.contains_key(key) {
            return Err(format!("{at}: missing required field '{key}'"));
        }
    }
    for key in value.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return Err(format!("{at}: unknown field '{key}'"));
        }
    }
    Ok(())
}

fn object<'a>(value: Option<&'a Json>, at: &str) -> Res<&'a JsonObject> {
    match value {
        Some(Json::Obj(object)) => Ok(object),
        _ => Err(format!("{at}: expected an object")),
    }
}

fn array<'a>(value: Option<&'a Json>, at: &str) -> Res<&'a Vec<Json>> {
    match value {
        Some(Json::Arr(items)) => Ok(items),
        _ => Err(format!("{at}: expected an array")),
    }
}

fn string<'a>(value: Option<&'a Json>, at: &str, non_empty: bool) -> Res<&'a str> {
    match value {
        Some(Json::Str(text)) if !(non_empty && text.is_empty()) => Ok(text),
        _ => Err(format!("{at}: expected a string")),
    }
}

fn safe_integer(value: Option<&Json>) -> Option<f64> {
    match value {
        Some(Json::Num(number)) if number.is_finite() && number.fract() == 0.0 && number.abs() <= MAX_SAFE => Some(*number),
        _ => None,
    }
}

fn integer(value: Option<&Json>, at: &str, min: f64, max: f64) -> Res<f64> {
    match safe_integer(value) {
        Some(number) if number >= min && number <= max => Ok(number),
        _ => Err(format!("{at}: expected a safe integer between {} and {}", Json::Num(min).to_js_string(), Json::Num(max).to_js_string())),
    }
}

fn is_id(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphanumeric()) && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn id<'a>(value: Option<&'a Json>, at: &str) -> Res<&'a str> {
    let result = string(value, at, true)?;
    if !is_id(result) {
        return Err(format!("{at}: invalid ASCII identifier '{result}'"));
    }
    Ok(result)
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256(value: Option<&Json>, at: &str) -> Res<String> {
    let result = string(value, at, true)?;
    if !is_sha256(result) {
        return Err(format!("{at}: expected a SHA-256 hex digest"));
    }
    Ok(result.to_lowercase())
}

fn hex_bytes(value: Option<&Json>, at: &str, allow_empty: bool) -> Res<usize> {
    let text = string(value, at, !allow_empty)?;
    if text.len() % 2 != 0 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) || (!allow_empty && text.is_empty()) {
        return Err(format!("{at}: expected contiguous even-length hexadecimal bytes"));
    }
    Ok(text.len() / 2)
}

fn path_value(value: Option<&Json>, at: &str) -> Res<()> {
    let text = string(value, at, true)?;
    let drive = text.len() >= 2 && text.as_bytes()[0].is_ascii_alphabetic() && text.as_bytes()[1] == b':';
    if text.contains('\0') || text.starts_with('/') || text.starts_with('\\') || drive {
        return Err(format!("{at}: path must be relative to the feature manifest"));
    }
    if text.replace('\\', "/").split('/').any(|piece| piece == ".." || piece.is_empty()) {
        return Err(format!("{at}: path contains an empty or traversal component"));
    }
    Ok(())
}

/// `rva`: validates `0x...` (at most 64 bits) and returns the normalised `0x<lower-case hex>`.
fn rva(value: Option<&Json>, at: &str) -> Res<String> {
    let text = string(value, at, true)?;
    let digits = text.strip_prefix("0x").filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let Some(digits) = digits else { return Err(format!("{at}: expected an RVA like 0x1234")) };
    let trimmed = digits.trim_start_matches('0').to_lowercase();
    if trimmed.len() > 16 {
        return Err(format!("{at}: RVA exceeds 64-bit range"));
    }
    Ok(format!("0x{}", if trimmed.is_empty() { "0" } else { trimmed.as_str() }))
}

fn safe_string_array(value: Option<&Json>, at: &str, identifiers: bool) -> Res<Vec<String>> {
    let mut result = Vec::new();
    for (index, entry) in array(value, at)?.iter().enumerate() {
        let current = string(Some(entry), &format!("{at}[{index}]"), true)?;
        if identifiers {
            id(Some(entry), &format!("{at}[{index}]"))?;
        }
        result.push(current.to_string());
    }
    let unique: HashSet<&String> = result.iter().collect();
    if unique.len() != result.len() {
        return Err(format!("{at}: duplicate values are not allowed"));
    }
    Ok(result)
}

fn has(object: &JsonObject, key: &str) -> bool {
    object.contains_key(key)
}

fn validate_address(value: Option<&Json>, at: &str, version: u8) -> Res<()> {
    let reference = object(value, at)?;
    if has(reference, "module") {
        exact_keys(reference, &["module", "rva"], &[], at)?;
        if reference.get("module") != Some(&Json::Str("game".into())) {
            return Err(format!("{at}.module: only the 'game' module is supported"));
        }
        rva(reference.get("rva"), &format!("{at}.rva"))?;
    } else if has(reference, "block") {
        exact_keys(reference, &["block", "offset"], &[], at)?;
        id(reference.get("block"), &format!("{at}.block"))?;
        integer(reference.get("offset"), &format!("{at}.offset"), 0.0, MAX_SAFE)?;
    } else if has(reference, "symbol") {
        exact_keys(reference, &["symbol"], &[], at)?;
        id(reference.get("symbol"), &format!("{at}.symbol"))?;
    } else if has(reference, "signature") {
        if version < 2 {
            return Err(format!("{at}: signature references require format version 2"));
        }
        exact_keys(reference, &["signature"], &["offset"], at)?;
        id(reference.get("signature"), &format!("{at}.signature"))?;
        if has(reference, "offset") {
            integer(reference.get("offset"), &format!("{at}.offset"), -MAX_SAFE, MAX_SAFE)?;
        }
    } else if has(reference, "relative") {
        if version < 2 {
            return Err(format!("{at}: derived references require format version 2"));
        }
        exact_keys(reference, &["relative"], &[], at)?;
        let relative = object(reference.get("relative"), &format!("{at}.relative"))?;
        exact_keys(relative, &["from", "kind", "operand_offset", "instruction_end_offset"], &[], &format!("{at}.relative"))?;
        validate_address(relative.get("from"), &format!("{at}.relative.from"), version)?;
        let kind = relative.get("kind");
        if kind != Some(&Json::Str("rel8".into())) && kind != Some(&Json::Str("rel32".into())) {
            return Err(format!("{at}.relative.kind: expected rel8 or rel32"));
        }
        let width = if kind == Some(&Json::Str("rel8".into())) { 1.0 } else { 4.0 };
        let operand = integer(relative.get("operand_offset"), &format!("{at}.relative.operand_offset"), 0.0, 1048576.0)?;
        let end = integer(relative.get("instruction_end_offset"), &format!("{at}.relative.instruction_end_offset"), 1.0, 1048576.0)?;
        if operand + width > end {
            return Err(format!("{at}.relative: operand must end at or before instruction_end_offset"));
        }
    } else {
        return Err(format!("{at}: expected exactly one module, block, symbol, signature, or relative reference"));
    }
    Ok(())
}

fn validate_blocks(value: Option<&Json>) -> Res<()> {
    let mut ids: Vec<&str> = Vec::new();
    for (index, raw) in array(value, "blocks")?.iter().enumerate() {
        let at = format!("blocks[{index}]");
        let block = object(Some(raw), &at)?;
        exact_keys(block, &["id", "size", "alignment", "protection", "source"], &[], &at)?;
        ids.push(id(block.get("id"), &format!("{at}.id"))?);
        integer(block.get("size"), &format!("{at}.size"), 1.0, MAX_BLOCK_BYTES)?;
        let alignment = integer(block.get("alignment"), &format!("{at}.alignment"), 1.0, 1048576.0)?;
        if (alignment as u64) & (alignment as u64 - 1) != 0 {
            return Err(format!("{at}.alignment: expected a power of two"));
        }
        if !matches!(block.get("protection"), Some(Json::Str(text)) if ["rx", "r", "rw"].contains(&text.as_str())) {
            return Err(format!("{at}.protection: expected rx, r, or rw"));
        }
        let source = object(block.get("source"), &format!("{at}.source"))?;
        let kinds: Vec<&str> = ["file", "base64", "hex", "zero"].into_iter().filter(|key| has(source, key)).collect();
        if kinds.len() != 1 {
            return Err(format!("{at}.source: exactly one of file, base64, hex, or zero is required"));
        }
        let kind = kinds[0];
        exact_keys(source, &[kind], if kind == "zero" { &[] } else { &["sha256"] }, &format!("{at}.source"))?;
        match kind {
            "file" => {
                path_value(source.get("file"), &format!("{at}.source.file"))?;
                sha256(source.get("sha256"), &format!("{at}.source.sha256"))?;
            }
            "base64" => {
                string(source.get("base64"), &format!("{at}.source.base64"), false)?;
                sha256(source.get("sha256"), &format!("{at}.source.sha256"))?;
            }
            "hex" => {
                hex_bytes(source.get("hex"), &format!("{at}.source.hex"), true)?;
                if has(source, "sha256") {
                    sha256(source.get("sha256"), &format!("{at}.source.sha256"))?;
                }
            }
            _ => {
                if source.get("zero") != Some(&Json::Bool(true)) {
                    return Err(format!("{at}.source.zero: expected true"));
                }
            }
        }
    }
    let unique: HashSet<&&str> = ids.iter().collect();
    if unique.len() != ids.len() {
        return Err("blocks: duplicate block IDs are not allowed".into());
    }
    Ok(())
}

fn validate_signatures(root: &mut JsonObject, version: u8) -> Res<()> {
    if version == 1 {
        if root.contains_key("signatures") {
            return Err("signatures are not supported in format version 1".into());
        }
        return Ok(());
    }
    let mut checked: Vec<String> = Vec::new();
    let Some(Json::Arr(items)) = root.get_mut("signatures") else { return Err("signatures: expected an array".into()) };
    for (index, raw) in items.iter_mut().enumerate() {
        let at = format!("signatures[{index}]");
        let Json::Obj(signature) = raw else { return Err(format!("{at}: expected an object")) };
        exact_keys(signature, &["id", "module", "pattern"], &["scope"], &at)?;
        checked.push(id(signature.get("id"), &format!("{at}.id"))?.to_string());
        if signature.get("module") != Some(&Json::Str("game".into())) {
            return Err(format!("{at}.module: only the game module is supported"));
        }
        let pattern = string(signature.get("pattern"), &format!("{at}.pattern"), true)?;
        let tokens: Vec<&str> = pattern.split(' ').collect();
        let token_ok = |token: &&str| *token == "??" || (token.len() == 2 && token.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if !tokens.iter().all(token_ok) {
            return Err(format!("{at}.pattern: use space-separated byte pairs or ?? wildcards"));
        }
        if tokens.iter().all(|token| *token == "??") {
            return Err(format!("{at}.pattern: at least one fixed byte is required"));
        }
        let scope = match signature.get("scope") {
            None => Json::Str("executable".into()),
            Some(value) => value.clone(),
        };
        if scope != Json::Str("executable".into()) && scope != Json::Str("readable".into()) {
            return Err(format!("{at}.scope: expected executable or readable"));
        }
        signature.insert("scope", scope);
    }
    let unique: HashSet<&String> = checked.iter().collect();
    if unique.len() != checked.len() {
        return Err("signatures: duplicate IDs are not allowed".into());
    }
    Ok(())
}

fn validate_symbols(value: Option<&Json>, version: u8) -> Res<()> {
    let symbols = object(value, "symbols")?;
    for (name, reference) in symbols.iter() {
        if !is_id(name) {
            return Err(format!("symbols key '{name}': invalid ASCII identifier '{name}'"));
        }
        validate_address(Some(reference), &format!("symbols.{name}"), version)?;
        if version == 1 {
            if let Json::Obj(reference) = reference {
                if has(reference, "symbol") || has(reference, "signature") || has(reference, "relative") {
                    return Err(format!("symbols.{name}: format version 1 symbols may reference only game module or block addresses"));
                }
            }
        }
    }
    Ok(())
}

fn validate_guards_and_writes(root: &JsonObject, version: u8) -> Res<()> {
    let mut guard_ids: Vec<&str> = Vec::new();
    for (index, raw) in array(root.get("guards"), "guards")?.iter().enumerate() {
        let at = format!("guards[{index}]");
        let guard = object(Some(raw), &at)?;
        exact_keys(guard, &["id", "at", "expected"], &[], &at)?;
        guard_ids.push(id(guard.get("id"), &format!("{at}.id"))?);
        validate_address(guard.get("at"), &format!("{at}.at"), version)?;
        hex_bytes(guard.get("expected"), &format!("{at}.expected"), false)?;
    }
    let mut write_ids: Vec<&str> = Vec::new();
    for (index, raw) in array(root.get("writes"), "writes")?.iter().enumerate() {
        let at = format!("writes[{index}]");
        let write = object(Some(raw), &at)?;
        exact_keys(write, &["id", "at", "expected", "bytes"], &[], &at)?;
        write_ids.push(id(write.get("id"), &format!("{at}.id"))?);
        validate_address(write.get("at"), &format!("{at}.at"), version)?;
        let expected = hex_bytes(write.get("expected"), &format!("{at}.expected"), false)?;
        let bytes = hex_bytes(write.get("bytes"), &format!("{at}.bytes"), false)?;
        if expected != bytes {
            return Err(format!("{at}: expected and bytes lengths must match"));
        }
    }
    if guard_ids.iter().collect::<HashSet<_>>().len() != guard_ids.len() {
        return Err("guards: duplicate IDs are not allowed".into());
    }
    if write_ids.iter().collect::<HashSet<_>>().len() != write_ids.len() {
        return Err("writes: duplicate IDs are not allowed".into());
    }
    Ok(())
}

fn is_module_reference(reference: &Json, symbols: &JsonObject, active: &mut Vec<String>) -> Res<bool> {
    let Json::Obj(reference) = reference else { return Ok(false) };
    if has(reference, "module") || has(reference, "signature") {
        return Ok(true);
    }
    if has(reference, "block") {
        return Ok(false);
    }
    if has(reference, "symbol") {
        let name = text_of(reference.get("symbol"));
        if active.contains(&name) {
            return Err(format!("symbols: cycle detected at '{name}'"));
        }
        let Some(target) = symbols.get(&name) else { return Err(format!("symbols: unknown symbol '{name}'")) };
        active.push(name);
        let result = is_module_reference(target, symbols, active);
        active.pop();
        return result;
    }
    match reference.get("relative").and_then(|relative| relative.get("from")) {
        Some(from) => is_module_reference(from, symbols, active),
        None => Ok(false),
    }
}

fn location(value: Option<&Json>, at: &str, kinds: &[&str]) -> Res<()> {
    let object = object(value, at)?;
    for kind in kinds {
        if has(object, kind) {
            exact_keys(object, &[kind, "offset"], &[], at)?;
            id(object.get(kind), &format!("{at}.{kind}"))?;
            integer(object.get("offset"), &format!("{at}.offset"), 0.0, MAX_SAFE)?;
            return Ok(());
        }
    }
    Err(format!("{at}: expected block or write field location"))
}

fn validate_fixups(value: Option<&Json>, version: u8) -> Res<()> {
    for (index, raw) in array(value, "fixups")?.iter().enumerate() {
        let at = format!("fixups[{index}]");
        let fixup = object(Some(raw), &at)?;
        let mut fields = vec!["kind", "at", "target", "addend"];
        match fixup.get("kind") {
            Some(Json::Str(kind)) if kind == "rel8" || kind == "rel32" => fields.push("relative_to"),
            Some(Json::Str(kind)) if kind == "rva32" => fields.push("base"),
            Some(Json::Str(kind)) if kind == "abs64" => {}
            _ => return Err(format!("{at}.kind: unsupported fixup kind")),
        }
        exact_keys(fixup, &fields, &[], &at)?;
        location(fixup.get("at"), &format!("{at}.at"), &["block", "write"])?;
        validate_address(fixup.get("target"), &format!("{at}.target"), version)?;
        integer(fixup.get("addend"), &format!("{at}.addend"), -MAX_SAFE, MAX_SAFE)?;
        if has(fixup, "relative_to") {
            let relative_to = object(fixup.get("relative_to"), &format!("{at}.relative_to"))?;
            if has(relative_to, "write") {
                exact_keys(relative_to, &["write", "offset"], &[], &format!("{at}.relative_to"))?;
                id(relative_to.get("write"), &format!("{at}.relative_to.write"))?;
                integer(relative_to.get("offset"), &format!("{at}.relative_to.offset"), 0.0, MAX_SAFE)?;
            } else {
                validate_address(fixup.get("relative_to"), &format!("{at}.relative_to"), version)?;
            }
        }
        if has(fixup, "base") {
            validate_address(fixup.get("base"), &format!("{at}.base"), version)?;
        }
    }
    Ok(())
}

fn validate_runtime_functions(value: Option<&Json>, version: u8) -> Res<()> {
    for (index, raw) in array(value, "runtime_functions")?.iter().enumerate() {
        let at = format!("runtime_functions[{index}]");
        let item = object(Some(raw), &at)?;
        exact_keys(item, &["begin", "end", "unwind"], &[], &at)?;
        for key in ["begin", "end", "unwind"] {
            validate_address(item.get(key), &format!("{at}.{key}"), version)?;
        }
    }
    Ok(())
}

fn at_block(value: Option<&Json>, at: &str) -> Res<()> {
    let target = object(value, at)?;
    exact_keys(target, &["block", "offset"], &[], at)?;
    id(target.get("block"), &format!("{at}.block"))?;
    integer(target.get("offset"), &format!("{at}.offset"), 0.0, MAX_SAFE)?;
    Ok(())
}

fn finite(value: Option<&Json>) -> Option<f64> {
    match value {
        Some(Json::Num(number)) if number.is_finite() => Some(*number),
        _ => None,
    }
}

fn validate_parameters(list: &mut [Json]) -> Res<()> {
    for (index, raw) in list.iter_mut().enumerate() {
        let at = format!("parameters[{index}]");
        let Json::Obj(parameter) = raw else { return Err(format!("{at}: expected an object")) };
        id(parameter.get("id"), &format!("{at}.id"))?;
        let kind = parameter.get("type").and_then(Json::as_str).unwrap_or("").to_string();
        let kind_known = matches!(parameter.get("type"), Some(Json::Str(_)));
        match (kind_known, kind.as_str()) {
            (true, "bool") => {
                exact_keys(parameter, &["id", "type", "default", "at"], &[], &at)?;
                if !matches!(parameter.get("default"), Some(Json::Bool(_))) {
                    return Err(format!("{at}.default: expected a boolean"));
                }
                at_block(parameter.get("at"), &format!("{at}.at"))?;
            }
            (true, "u32" | "i32" | "f32") => {
                exact_keys(parameter, &["id", "type", "default", "min", "max", "at"], &[], &at)?;
                let mut numbers = Vec::new();
                for key in ["default", "min", "max"] {
                    match finite(parameter.get(key)) {
                        Some(number) => numbers.push(number),
                        None => return Err(format!("{at}.{key}: expected a finite number")),
                    }
                }
                let (default, min, max) = (numbers[0], numbers[1], numbers[2]);
                if !(min <= default && default <= max) {
                    return Err(format!("{at}: default must be between min and max"));
                }
                if kind == "f32" && [min, max, default].iter().any(|value| !(*value as f32).is_finite()) {
                    return Err(format!("{at}: f32 values must remain finite when encoded as float32"));
                }
                let integral = [min, max, default].iter().all(|value| value.fract() == 0.0);
                if kind == "u32" && (min < 0.0 || max > 4294967295.0 || !integral) {
                    return Err(format!("{at}: u32 values must be integral and within the unsigned 32-bit range"));
                }
                if kind == "i32" && (min < -2147483648.0 || max > 2147483647.0 || !integral) {
                    return Err(format!("{at}: i32 values must be integral and within the signed 32-bit range"));
                }
                at_block(parameter.get("at"), &format!("{at}.at"))?;
            }
            (true, "ascii_key_list") => {
                exact_keys(parameter, &["id", "type", "default", "capacity", "max_key_bytes", "count_at", "entries_at"], &[], &at)?;
                let mut values: Vec<String> = Vec::new();
                for (item, value) in array(parameter.get("default"), &format!("{at}.default"))?.iter().enumerate() {
                    values.push(string(Some(value), &format!("{at}.default[{item}]"), true)?.to_string());
                }
                if values.iter().any(|key| key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')) {
                    return Err(format!("{at}.default: keys must be nonempty ASCII identifiers"));
                }
                let mut unique: Vec<String> = Vec::new();
                for value in values {
                    if !unique.contains(&value) {
                        unique.push(value);
                    }
                }
                let capacity = integer(parameter.get("capacity"), &format!("{at}.capacity"), 1.0, 1048576.0)?;
                let max_key = integer(parameter.get("max_key_bytes"), &format!("{at}.max_key_bytes"), 1.0, 1048576.0)?;
                if unique.len() as f64 > capacity || unique.iter().any(|key| key.len() as f64 > max_key) {
                    return Err(format!("{at}.default: list exceeds the declared capacity or key width"));
                }
                parameter.insert("default", Json::Arr(unique.into_iter().map(Json::Str).collect()));
                for key in ["count_at", "entries_at"] {
                    at_block(parameter.get(key), &format!("{at}.{key}"))?;
                }
            }
            (true, "table") => {
                exact_keys(parameter, &["id", "type", "capacity", "columns", "count_at", "entries_at"], &[], &at)?;
                let capacity = integer(parameter.get("capacity"), &format!("{at}.capacity"), 1.0, 100_000.0)?;
                let mut names: Vec<String> = Vec::new();
                let mut row_bytes = 0.0;
                for (column_index, raw_column) in array(parameter.get("columns"), &format!("{at}.columns"))?.iter().enumerate() {
                    let column_at = format!("{at}.columns[{column_index}]");
                    let column = object(Some(raw_column), &column_at)?;
                    match column.get("type") {
                        Some(Json::Str(kind)) if kind == "ascii" => {
                            exact_keys(column, &["name", "type", "max_bytes"], &[], &column_at)?;
                            names.push(id(column.get("name"), &format!("{column_at}.name"))?.to_string());
                            row_bytes += integer(column.get("max_bytes"), &format!("{column_at}.max_bytes"), 1.0, 4096.0)? + 1.0;
                        }
                        Some(Json::Str(kind)) if ["bool", "u32", "i32", "f32"].contains(&kind.as_str()) => {
                            exact_keys(column, &["name", "type"], &[], &column_at)?;
                            names.push(id(column.get("name"), &format!("{column_at}.name"))?.to_string());
                            row_bytes += 4.0;
                        }
                        _ => return Err(format!("{column_at}.type: unsupported table column type")),
                    }
                }
                if names.is_empty() || names.len() > 16 {
                    return Err(format!("{at}.columns: expected 1 to 16 typed columns"));
                }
                if names.iter().collect::<HashSet<_>>().len() != names.len() {
                    return Err(format!("{at}.columns: duplicate column names are not allowed"));
                }
                if row_bytes * capacity > 64.0 * 1024.0 * 1024.0 {
                    return Err(format!("{at}: encoded table exceeds the 64 MiB bound"));
                }
                for key in ["count_at", "entries_at"] {
                    at_block(parameter.get(key), &format!("{at}.{key}"))?;
                }
            }
            _ => return Err(format!("{at}.type: unsupported parameter type")),
        }
    }
    Ok(())
}

fn validate_assets(value: Option<&Json>) -> Res<()> {
    for (index, raw) in array(value, "assets")?.iter().enumerate() {
        let at = format!("assets[{index}]");
        let asset = object(Some(raw), &at)?;
        exact_keys(asset, &["id", "virtual_path", "sha256", "type", "required"], &[], &at)?;
        id(asset.get("id"), &format!("{at}.id"))?;
        path_value(asset.get("virtual_path"), &format!("{at}.virtual_path"))?;
        sha256(asset.get("sha256"), &format!("{at}.sha256"))?;
        if asset.get("type") != Some(&Json::Str("pack_entry".into())) || asset.get("required") != Some(&Json::Bool(true)) {
            return Err(format!("{at}: only required pack_entry assets are supported"));
        }
    }
    Ok(())
}

fn uses_v2_address(reference: &Json, symbols: &JsonObject, active: &mut Vec<String>) -> bool {
    let Json::Obj(reference) = reference else { return false };
    if has(reference, "signature") || has(reference, "relative") {
        return true;
    }
    if has(reference, "symbol") {
        let name = text_of(reference.get("symbol"));
        if active.contains(&name) {
            return false;
        }
        let Some(target) = symbols.get(&name) else { return false };
        active.push(name);
        let result = uses_v2_address(target, symbols, active);
        active.pop();
        return result;
    }
    false
}

/// `parseAndValidateNativePatchManifest`.
pub fn parse_and_validate(bytes: &[u8]) -> Res<Json> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!("manifest exceeds {MAX_MANIFEST_BYTES} bytes"));
    }
    let Ok(source) = std::str::from_utf8(bytes) else { return Err("manifest is not valid UTF-8".into()) };
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut parsed = parse_json_without_duplicate_keys(source)?;
    object(Some(&parsed), "manifest")?;
    let Json::Obj(root) = &mut parsed else { unreachable!() };
    exact_keys(
        root,
        &[
            "format", "format_version", "package", "requires_loader", "target", "lifecycle", "allocation_policy", "requires", "conflicts", "claims", "blocks",
            "symbols", "guards", "writes", "fixups", "runtime_functions",
        ],
        &["parameters", "assets", "validation", "extensions", "signatures", "on_failure"],
        "manifest",
    )?;
    if root.get("format") != Some(&Json::Str("wh3-native-patch".into())) {
        return Err("format must be 'wh3-native-patch'".into());
    }
    let version: u8 = match root.get("format_version") {
        Some(Json::Num(number)) if *number == 1.0 => 1,
        Some(Json::Num(number)) if *number == 2.0 => 2,
        Some(Json::Num(number)) if *number == 3.0 => 3,
        _ => return Err("unsupported format_version; supported versions are 1, 2, and 3".into()),
    };
    schema::validate(&parsed, version)?;
    let Json::Obj(root) = &mut parsed else { unreachable!() };
    if let Some(policy) = root.get("on_failure") {
        if !matches!(policy, Json::Str(text) if ["abort", "warn", "silent"].contains(&text.as_str())) {
            return Err("on_failure must be 'abort', 'warn', or 'silent'".into());
        }
    }

    let package = object(root.get("package"), "package")?;
    exact_keys(package, &["id", "version", "name"], &["description"], "package")?;
    id(package.get("id"), "package.id")?;
    let package_version = string(package.get("version"), "package.version", true)?;
    if !semver::valid(package_version) {
        return Err("package.version must be a valid SemVer version".into());
    }
    string(package.get("name"), "package.name", true)?;
    if has(package, "description") {
        string(package.get("description"), "package.description", false)?;
    }

    let loader = object(root.get("requires_loader"), "requires_loader")?;
    exact_keys(loader, &["min_version", "capabilities"], &[], "requires_loader")?;
    let min_loader = string(loader.get("min_version"), "requires_loader.min_version", true)?;
    if !semver::valid(min_loader) || !semver::gte(LOADER_VERSION, min_loader) {
        return Err(format!("requires_loader.min_version {min_loader} is not supported by loader {LOADER_VERSION}"));
    }
    let capabilities = safe_string_array(loader.get("capabilities"), "requires_loader.capabilities", true)?;
    for capability in &capabilities {
        if !CAPABILITIES.contains(&capability.as_str()) {
            return Err(format!("requires_loader.capabilities: unsupported capability '{capability}'"));
        }
    }

    {
        let target = object(root.get("target"), "target")?;
        exact_keys(target, &["id", "filename", "machine"], &["sha256"], "target")?;
        if target.get("id") != Some(&Json::Str("game".into())) || target.get("filename") != Some(&Json::Str("Warhammer3.exe".into())) || target.get("machine") != Some(&Json::Str("amd64".into())) {
            return Err("target must identify the x64 Warhammer3.exe game module".into());
        }
        if version == 1 && !has(target, "sha256") {
            return Err("target.sha256 is required in format version 1".into());
        }
    }
    if let Some(Json::Obj(target)) = root.get_mut("target") {
        if target.contains_key("sha256") {
            let lowered = sha256(target.get("sha256"), "target.sha256")?;
            target.insert("sha256", Json::Str(lowered));
        }
    }

    {
        let lifecycle = object(root.get("lifecycle"), "lifecycle")?;
        exact_keys(lifecycle, &["apply", "before", "change", "lifetime"], &[], "lifecycle")?;
        let expected = [("apply", "startup"), ("before", "game_initialization"), ("change", "restart"), ("lifetime", "process")];
        if expected.iter().any(|(key, value)| lifecycle.get(key) != Some(&Json::Str((*value).into()))) {
            return Err("lifecycle must be startup/game_initialization/restart/process".into());
        }
    }
    {
        let allocation = object(root.get("allocation_policy"), "allocation_policy")?;
        exact_keys(allocation, &["type", "module", "min_rva", "max_rva_exclusive"], &[], "allocation_policy")?;
        if allocation.get("type") != Some(&Json::Str("module_window".into())) || allocation.get("module") != Some(&Json::Str("game".into())) {
            return Err("allocation_policy must use a game module_window".into());
        }
        if allocation.get("min_rva") != Some(&Json::Str("after_image".into())) {
            return Err("allocation_policy.min_rva must be 'after_image'".into());
        }
    }
    if let Some(Json::Obj(allocation)) = root.get_mut("allocation_policy") {
        let normalised = rva(allocation.get("max_rva_exclusive"), "allocation_policy.max_rva_exclusive")?;
        allocation.insert("max_rva_exclusive", Json::Str(normalised.clone()));
        if normalised != "0x80000000" {
            return Err("allocation_policy.max_rva_exclusive must be 0x80000000".into());
        }
    }

    let mut dependency_ids: Vec<String> = Vec::new();
    for (index, raw) in array(root.get("requires"), "requires")?.iter().enumerate() {
        let at = format!("requires[{index}]");
        let dependency = object(Some(raw), &at)?;
        exact_keys(dependency, &["id", "version"], &[], &at)?;
        dependency_ids.push(id(dependency.get("id"), &format!("{at}.id"))?.to_string());
        let dependency_version = string(dependency.get("version"), &format!("{at}.version"), true)?;
        if !semver::valid(dependency_version) {
            return Err(format!("{at}.version must be valid SemVer"));
        }
    }
    if dependency_ids.iter().collect::<HashSet<_>>().len() != dependency_ids.len() {
        return Err("requires: duplicate package IDs are not allowed".into());
    }
    safe_string_array(root.get("conflicts"), "conflicts", true)?;
    let mut claim_keys: Vec<String> = Vec::new();
    for (index, raw) in array(root.get("claims"), "claims")?.iter().enumerate() {
        let at = format!("claims[{index}]");
        let claim = object(Some(raw), &at)?;
        exact_keys(claim, &["domain", "key"], &["name"], &at)?;
        let domain = id(claim.get("domain"), &format!("{at}.domain"))?;
        let key = string(claim.get("key"), &format!("{at}.key"), true)?;
        if has(claim, "name") {
            string(claim.get("name"), &format!("{at}.name"), false)?;
        }
        claim_keys.push(format!("{domain}\0{key}"));
    }
    if claim_keys.iter().collect::<HashSet<_>>().len() != claim_keys.len() {
        return Err("claims: duplicate (domain, key) pairs are not allowed".into());
    }

    validate_blocks(root.get("blocks"))?;
    validate_signatures(root, version)?;
    if version == 1 {
        // `root.signatures = undefined`: the key exists with no value (it still counts in the canonical form).
        root.insert("signatures", Json::Str(crate::template::UNDEFINED.into()));
    }
    validate_symbols(root.get("symbols"), version)?;
    validate_guards_and_writes(root, version)?;
    {
        let symbols = object(root.get("symbols"), "symbols")?;
        for kind in ["guards", "writes"] {
            for (index, operation) in array(root.get(kind), kind)?.iter().enumerate() {
                let at = operation.get("at").cloned().unwrap_or(Json::Null);
                if !is_module_reference(&at, symbols, &mut Vec::new())? {
                    return Err(format!("{kind}[{index}].at must resolve to a game-module address"));
                }
            }
        }
    }
    validate_fixups(root.get("fixups"), version)?;
    validate_runtime_functions(root.get("runtime_functions"), version)?;
    let mut parameters = match root.get("parameters") {
        None => Vec::new(),
        Some(Json::Arr(items)) => items.clone(),
        Some(_) => return Err("parameters: expected an array".into()),
    };
    validate_parameters(&mut parameters)?;
    let has_table = parameters.iter().any(|parameter| parameter.get("type") == Some(&Json::Str("table".into())));
    if version < 3 && has_table {
        return Err("table parameters require format version 3".into());
    }
    if has_table && !capabilities.iter().any(|capability| capability == "table-parameters.v1") {
        return Err("requires_loader.capabilities must include 'table-parameters.v1' when using table parameters".into());
    }
    root.insert("parameters", Json::Arr(parameters.clone()));
    validate_assets(root.get("assets").or(Some(&Json::Arr(Vec::new()))))?;
    if !has(root, "assets") {
        root.insert("assets", Json::Arr(Vec::new()));
    }

    {
        let symbols = object(root.get("symbols"), "symbols")?;
        let mut references: Vec<&Json> = symbols.values().collect();
        for kind in ["guards", "writes"] {
            for item in array(root.get(kind), kind)? {
                if let Some(at) = item.get("at") {
                    references.push(at);
                }
            }
        }
        for fixup in array(root.get("fixups"), "fixups")? {
            for key in ["target", "relative_to", "base"] {
                if let Some(reference) = fixup.get(key) {
                    references.push(reference);
                }
            }
        }
        for item in array(root.get("runtime_functions"), "runtime_functions")? {
            for key in ["begin", "end", "unwind"] {
                if let Some(reference) = item.get(key) {
                    references.push(reference);
                }
            }
        }
        let signature_count = match root.get("signatures") {
            Some(Json::Arr(items)) => items.len(),
            _ => 0,
        };
        if (signature_count > 0 || references.iter().any(|reference| uses_v2_address(reference, symbols, &mut Vec::new()))) && !capabilities.iter().any(|capability| capability == "signatures.v2") {
            return Err("requires_loader.capabilities must include 'signatures.v2' when using signatures or derived references".into());
        }
    }
    let parameter_ids: Vec<String> = parameters.iter().map(|parameter| text_of(parameter.get("id"))).collect();
    if parameter_ids.iter().collect::<HashSet<_>>().len() != parameter_ids.len() {
        return Err("parameters: duplicate IDs are not allowed".into());
    }
    let asset_ids: Vec<String> = array(root.get("assets"), "assets")?.iter().map(|asset| text_of(asset.get("id"))).collect();
    if asset_ids.iter().collect::<HashSet<_>>().len() != asset_ids.len() {
        return Err("assets: duplicate IDs are not allowed".into());
    }
    if let Some(validation) = root.get("validation") {
        let validation = object(Some(validation), "validation")?;
        exact_keys(validation, &[], &["offline_behavior", "in_game_behavior", "runtime_delivery", "limitations"], "validation")?;
        for (key, value) in validation.iter() {
            string(Some(value), &format!("validation.{key}"), false)?;
        }
    }
    if let Some(extensions) = root.get("extensions") {
        object(Some(extensions), "extensions")?;
    }
    Ok(parsed)
}
