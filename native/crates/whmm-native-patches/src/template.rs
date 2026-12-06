//! `src/nativePatches/flowTemplate.ts`: the flow template, the inputs a flow hands it and the contribution it builds.
use std::collections::HashSet;

use whmm_core::js::cmp_utf16;

use crate::hashing::{base64_encode, sha256_hex};
use crate::jsonparse::parse_json_without_duplicate_keys;
use crate::manifest::{self, MAX_MANIFEST_BYTES};
use whmm_core::json::{Json, JsonObject};

pub const FORMAT: &str = "wh3-native-patch-template";
pub const CONTRIBUTION_FORMAT: &str = "wh3-native-patch-contribution";
pub const MAX_INPUT_ROWS: f64 = 100_000.0;
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CONTRIBUTION_BYTES: usize = 160 * 1024 * 1024;
const MAX_TOTAL_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;
/// A key whose value is `undefined` (format version 1 manifests carry `signatures: undefined`).
pub const UNDEFINED: &str = "\u{0}undefined\u{0}";

type Res<T> = Result<T, String>;

pub struct TableInput {
    pub id: String,
    pub table_name: String,
    pub parameter: String,
    pub max_rows: f64,
    pub group_by: String,
    pub value_column: String,
}

pub struct Template {
    pub id: String,
    pub version: String,
    pub name: String,
    pub native_patch: Json,
    pub scalars: Vec<(String, String)>,
    pub tables: Vec<TableInput>,
    pub fingerprint: String,
    pub raw: Vec<u8>,
}

impl Template {
    pub fn parameters(&self) -> Vec<&Json> {
        self.native_patch.get("parameters").and_then(Json::as_arr).map(|items| items.iter().collect()).unwrap_or_default()
    }

    pub fn parameter(&self, id: &str) -> Option<&Json> {
        self.parameters().into_iter().find(|parameter| parameter.get("id").and_then(Json::as_str) == Some(id))
    }
}

/// `canonical`: keys sorted, values as `JSON.stringify`.
pub fn canonical(value: &Json) -> String {
    match value {
        Json::Arr(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        Json::Obj(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort_by(|a, b| cmp_utf16(a, b));
            let parts: Vec<String> = keys.into_iter().map(|key| format!("{}:{}", Json::Str(key.clone()).to_json_string(), canonical(object.get(key).expect("key"))) ).collect();
            format!("{{{}}}", parts.join(","))
        }
        Json::Str(text) if text == UNDEFINED => "undefined".to_string(),
        other => other.to_json_string(),
    }
}

pub(crate) fn expect_string(value: Option<&Json>, at: &str) -> Res<String> {
    match value {
        Some(Json::Str(text)) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(format!("{at}: expected a nonempty string")),
    }
}

fn expect_id(value: Option<&Json>, at: &str) -> Res<String> {
    let result = expect_string(value, at)?;
    let mut chars = result.chars();
    let ok = chars.next().is_some_and(|first| first.is_ascii_alphanumeric()) && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'));
    if !ok {
        return Err(format!("{at}: invalid identifier '{result}'"));
    }
    Ok(result)
}

pub(crate) fn expect_object<'a>(value: Option<&'a Json>, at: &str) -> Res<&'a JsonObject> {
    match value {
        Some(Json::Obj(object)) => Ok(object),
        _ => Err(format!("{at}: expected an object")),
    }
}

pub(crate) fn expect_array<'a>(value: Option<&'a Json>, at: &str) -> Res<&'a Vec<Json>> {
    match value {
        Some(Json::Arr(items)) => Ok(items),
        _ => Err(format!("{at}: expected an array")),
    }
}

pub(crate) fn expect_integer(value: Option<&Json>, at: &str, min: f64, max: f64) -> Res<f64> {
    match value {
        Some(Json::Num(number)) if number.is_finite() && number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0 && *number >= min && *number <= max => Ok(*number),
        _ => Err(format!("{at}: expected an integer between {} and {}", Json::Num(min).to_js_string(), Json::Num(max).to_js_string())),
    }
}

pub(crate) fn exact_keys(value: &JsonObject, required: &[&str], optional: &[&str], at: &str) -> Res<()> {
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

fn is_number(value: &Json) -> Option<f64> {
    match value {
        Json::Num(number) => Some(*number),
        _ => None,
    }
}

fn fround_finite(value: f64) -> bool {
    (value as f32).is_finite()
}

fn validate_scalar(parameter: &Json, value: &Json, at: &str) -> Res<Json> {
    let kind = parameter.get("type").map(Json::to_js_string).unwrap_or_default();
    match kind.as_str() {
        "bool" => {
            if !matches!(value, Json::Bool(_)) {
                return Err(format!("{at}: expected a boolean"));
            }
        }
        "u32" | "i32" | "f32" => {
            let min = parameter.get("min").and_then(is_number).unwrap_or(f64::NAN);
            let max = parameter.get("max").and_then(is_number).unwrap_or(f64::NAN);
            match is_number(value) {
                Some(number) if number.is_finite() && number >= min && number <= max => {
                    if kind != "f32" && number.fract() != 0.0 {
                        return Err(format!("{at}: expected an integer"));
                    }
                    if kind == "f32" && !fround_finite(number) {
                        return Err(format!("{at}: value is outside float32 range"));
                    }
                }
                _ => return Err(format!("{at}: expected a number within [{}, {}]", Json::Num(min).to_js_string(), Json::Num(max).to_js_string())),
            }
        }
        "ascii_key_list" => {
            let Json::Arr(items) = value else { return Err(format!("{at}: expected ASCII identifier strings")) };
            let mut texts: Vec<&str> = Vec::new();
            for item in items {
                match item {
                    Json::Str(text) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') => texts.push(text),
                    _ => return Err(format!("{at}: expected ASCII identifier strings")),
                }
            }
            let mut unique: Vec<&str> = Vec::new();
            for text in texts {
                if !unique.contains(&text) {
                    unique.push(text);
                }
            }
            let capacity = parameter.get("capacity").and_then(is_number).unwrap_or(f64::NAN);
            let max_key = parameter.get("max_key_bytes").and_then(is_number).unwrap_or(f64::NAN);
            if unique.len() as f64 > capacity || unique.iter().any(|text| text.len() as f64 > max_key) {
                return Err(format!("{at}: list exceeds the declared capacity or key width"));
            }
            return Ok(Json::Arr(unique.into_iter().map(|text| Json::Str(text.to_string())).collect()));
        }
        other => return Err(format!("{at}: parameter type '{other}' cannot be bound as a scalar")),
    }
    Ok(value.clone())
}

fn validate_table_rows(parameter: &Json, declaration: &TableInput, rows: &Json, at: &str) -> Res<Vec<Json>> {
    let list = expect_array(Some(rows), at)?;
    let capacity = parameter.get("capacity").and_then(is_number).unwrap_or(f64::NAN);
    if list.len() as f64 > declaration.max_rows || list.len() as f64 > capacity {
        return Err(format!("{at}: row count exceeds its declared capacity"));
    }
    let columns: Vec<&Json> = parameter.get("columns").and_then(Json::as_arr).map(|items| items.iter().collect()).unwrap_or_default();
    let names: Vec<String> = columns.iter().map(|column| column.get("name").map(Json::to_js_string).unwrap_or_default()).collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut normalized: Vec<Json> = Vec::new();
    for (index, raw) in list.iter().enumerate() {
        let row_at = format!("{at}[{index}]");
        let row = expect_object(Some(raw), &row_at)?;
        exact_keys(row, &name_refs, &[], &row_at)?;
        let mut result = JsonObject::new();
        for column in &columns {
            let name = column.get("name").map(Json::to_js_string).unwrap_or_default();
            let kind = column.get("type").map(Json::to_js_string).unwrap_or_default();
            let value = row.get(&name);
            let column_at = format!("{row_at}.{name}");
            match kind.as_str() {
                "ascii" => {
                    let ok = matches!(value, Some(Json::Str(text)) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-')));
                    if !ok {
                        return Err(format!("{column_at}: expected a nonempty ASCII key"));
                    }
                    let max_bytes = column.get("max_bytes").and_then(is_number).unwrap_or(f64::NAN);
                    if value.and_then(Json::as_str).is_some_and(|text| text.len() as f64 > max_bytes) {
                        return Err(format!("{column_at}: value exceeds max_bytes"));
                    }
                }
                "bool" => {
                    if !matches!(value, Some(Json::Bool(_))) {
                        return Err(format!("{column_at}: expected a boolean"));
                    }
                }
                "u32" => {
                    if !matches!(value, Some(Json::Num(number)) if number.fract() == 0.0 && number.is_finite() && *number >= 0.0 && *number <= 4294967295.0) {
                        return Err(format!("{column_at}: expected u32"));
                    }
                }
                "i32" => {
                    if !matches!(value, Some(Json::Num(number)) if number.fract() == 0.0 && number.is_finite() && *number >= -2147483648.0 && *number <= 2147483647.0) {
                        return Err(format!("{column_at}: expected i32"));
                    }
                }
                "f32" if !matches!(value, Some(Json::Num(number)) if number.is_finite() && fround_finite(*number)) => {
                    return Err(format!("{column_at}: expected finite f32"));
                }
                _ => {}
            }
            result.insert(name, value.cloned().unwrap_or(Json::Null));
        }
        normalized.push(Json::Obj(result));
    }
    // `identical_by_group`: one row per (group, value) pair, the later duplicate replacing the earlier in place.
    let mut pairs: Vec<(String, Json)> = Vec::new();
    for row in normalized {
        let key = format!(
            "{}\0{}",
            row.get(&declaration.group_by).map(Json::to_js_string).unwrap_or_else(|| "undefined".into()),
            row.get(&declaration.value_column).map(Json::to_js_string).unwrap_or_else(|| "undefined".into())
        );
        match pairs.iter_mut().find(|(existing, _)| *existing == key) {
            Some(slot) => slot.1 = row,
            None => pairs.push((key, row)),
        }
    }
    let mut keyed: Vec<(String, Json)> = pairs.into_iter().map(|(_, row)| (canonical(&row), row)).collect();
    keyed.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
    Ok(keyed.into_iter().map(|(_, row)| row).collect())
}

/// `parseNativePatchFlowTemplate`.
pub fn parse_template(raw: &[u8]) -> Res<Template> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err("native patch flow template exceeds the size limit".into());
    }
    let Ok(text) = std::str::from_utf8(raw) else { return Err("native patch flow template is not valid UTF-8".into()) };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let parsed = parse_json_without_duplicate_keys(text)?;
    let root = expect_object(Some(&parsed), "template")?;
    exact_keys(root, &["format", "format_version", "template", "native_patch", "inputs"], &[], "template")?;
    if root.get("format") != Some(&Json::Str(FORMAT.into())) || root.get("format_version") != Some(&Json::Num(1.0)) {
        return Err("unsupported native patch flow template format/version".into());
    }
    let identity = expect_object(root.get("template"), "template.template")?;
    exact_keys(identity, &["id", "version", "name"], &[], "template.template")?;
    let template_id = expect_id(identity.get("id"), "template.template.id")?;
    let template_version = expect_string(identity.get("version"), "template.template.version")?;
    let template_name = expect_string(identity.get("name"), "template.template.name")?;
    let native_source = root.get("native_patch").cloned().unwrap_or(Json::Null);
    let native_bytes = native_source.to_json_string().into_bytes();
    if native_bytes.len() > MAX_MANIFEST_BYTES {
        return Err("native_patch manifest exceeds the size limit".into());
    }
    let native_patch = manifest::parse_and_validate(&native_bytes)?;
    let package = native_patch.get("package");
    if package.and_then(|package| package.get("id")).and_then(Json::as_str) != Some(template_id.as_str())
        || package.and_then(|package| package.get("version")).and_then(Json::as_str) != Some(template_version.as_str())
    {
        return Err("template identity must match native_patch.package id and version".into());
    }
    let inputs = expect_object(root.get("inputs"), "template.inputs")?;
    exact_keys(inputs, &["scalars", "tables"], &[], "template.inputs")?;
    let mut scalars: Vec<(String, String)> = Vec::new();
    for (index, raw) in expect_array(inputs.get("scalars"), "template.inputs.scalars")?.iter().enumerate() {
        let at = format!("template.inputs.scalars[{index}]");
        let item = expect_object(Some(raw), &at)?;
        exact_keys(item, &["id", "parameter"], &[], &at)?;
        scalars.push((expect_id(item.get("id"), &format!("{at}.id"))?, expect_id(item.get("parameter"), &format!("{at}.parameter"))?));
    }
    let mut tables: Vec<TableInput> = Vec::new();
    for (index, raw) in expect_array(inputs.get("tables"), "template.inputs.tables")?.iter().enumerate() {
        let at = format!("template.inputs.tables[{index}]");
        let item = expect_object(Some(raw), &at)?;
        exact_keys(item, &["id", "table_name", "parameter", "max_rows", "group_by", "value_column", "provider_merge"], &[], &at)?;
        if item.get("provider_merge") != Some(&Json::Str("identical_by_group".into())) {
            return Err(format!("{at}.provider_merge: unsupported merge policy"));
        }
        tables.push(TableInput {
            id: expect_id(item.get("id"), &format!("{at}.id"))?,
            table_name: expect_string(item.get("table_name"), &format!("{at}.table_name"))?,
            parameter: expect_id(item.get("parameter"), &format!("{at}.parameter"))?,
            max_rows: expect_integer(item.get("max_rows"), &format!("{at}.max_rows"), 1.0, MAX_INPUT_ROWS)?,
            group_by: expect_string(item.get("group_by"), &format!("{at}.group_by"))?,
            value_column: expect_string(item.get("value_column"), &format!("{at}.value_column"))?,
        });
    }
    let input_ids: Vec<&String> = scalars.iter().map(|(id, _)| id).chain(tables.iter().map(|table| &table.id)).collect();
    if input_ids.iter().collect::<HashSet<_>>().len() != input_ids.len() {
        return Err("template.inputs: duplicate input IDs are not allowed".into());
    }
    let declared: Vec<&String> = scalars.iter().map(|(_, parameter)| parameter).chain(tables.iter().map(|table| &table.parameter)).collect();
    if declared.iter().collect::<HashSet<_>>().len() != declared.len() {
        return Err("template.inputs: a native parameter cannot be bound more than once".into());
    }
    let template = Template { id: template_id, version: template_version, name: template_name, native_patch, scalars, tables, fingerprint: String::new(), raw: raw.to_vec() };
    for (id, parameter) in &template.scalars {
        match template.parameter(parameter) {
            Some(found) if found.get("type") != Some(&Json::Str("table".into())) => {}
            _ => return Err(format!("template.inputs.scalars '{id}' references a missing or non-scalar parameter '{parameter}'")),
        }
    }
    for item in &template.tables {
        let Some(parameter) = template.parameter(&item.parameter).filter(|found| found.get("type") == Some(&Json::Str("table".into()))) else {
            return Err(format!("template.inputs.tables '{}' references a missing table parameter '{}'", item.id, item.parameter));
        };
        let columns: Vec<String> = parameter.get("columns").and_then(Json::as_arr).map(|items| items.iter().map(|column| column.get("name").map(Json::to_js_string).unwrap_or_default()).collect()).unwrap_or_default();
        if columns.len() != 2 || !columns.contains(&item.group_by) || !columns.contains(&item.value_column) || item.group_by == item.value_column {
            return Err(format!("template.inputs.tables '{}' must group the two declared table columns", item.id));
        }
        if item.max_rows > parameter.get("capacity").and_then(is_number).unwrap_or(f64::NAN) {
            return Err(format!("template.inputs.tables '{}' max_rows exceeds the native parameter capacity", item.id));
        }
    }
    let canonical_template = whmm_core::json::obj([
        ("format", Json::Str(FORMAT.into())),
        ("format_version", Json::Num(1.0)),
        ("template", whmm_core::json::obj([("id", Json::Str(template.id.clone())), ("version", Json::Str(template.version.clone())), ("name", Json::Str(template.name.clone()))])),
        ("native_patch", template.native_patch.clone()),
        (
            "inputs",
            whmm_core::json::obj([
                ("scalars", Json::Arr(template.scalars.iter().map(|(id, parameter)| whmm_core::json::obj([("id", Json::Str(id.clone())), ("parameter", Json::Str(parameter.clone()))])).collect())),
                (
                    "tables",
                    Json::Arr(
                        template
                            .tables
                            .iter()
                            .map(|item| {
                                whmm_core::json::obj([
                                    ("id", Json::Str(item.id.clone())),
                                    ("table_name", Json::Str(item.table_name.clone())),
                                    ("parameter", Json::Str(item.parameter.clone())),
                                    ("max_rows", Json::Num(item.max_rows)),
                                    ("group_by", Json::Str(item.group_by.clone())),
                                    ("value_column", Json::Str(item.value_column.clone())),
                                    ("provider_merge", Json::Str("identical_by_group".into())),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
        ),
    ]);
    let fingerprint = sha256_hex(canonical(&canonical_template).as_bytes());
    Ok(Template { fingerprint, ..template })
}

/// The normalised inputs of a flow: `{scalars: {...}, tables: {...}}`.
pub struct Inputs {
    pub scalars: Json,
    pub tables: Vec<(String, Vec<Json>)>,
}

impl Inputs {
    pub fn to_json(&self) -> Json {
        let mut tables = JsonObject::new();
        for (id, rows) in &self.tables {
            tables.insert(id.clone(), Json::Arr(rows.clone()));
        }
        whmm_core::json::obj([("scalars", self.scalars.clone()), ("tables", Json::Obj(tables))])
    }
}

/// `normalizeNativePatchFlowInputs`. `table_values`: the rows by declared input id.
pub fn normalize_inputs(template: &Template, raw_scalars: &Json, table_values: &[(String, Vec<Json>)]) -> Res<Inputs> {
    let scalar_values = expect_object(Some(raw_scalars), "inputs.scalars")?;
    for id in scalar_values.keys() {
        if !template.scalars.iter().any(|(declared, _)| declared == id) {
            return Err(format!("unknown scalar input '{id}'"));
        }
    }
    for (id, _) in table_values {
        if !template.tables.iter().any(|declared| declared.id == *id) {
            return Err(format!("unknown table input '{id}'"));
        }
    }
    let mut aggregate_rows = 0.0;
    let mut estimated = canonical(raw_scalars).len();
    for input in &template.tables {
        let rows: &[Json] = table_values.iter().find(|(id, _)| *id == input.id).map_or(&[], |(_, rows)| rows.as_slice());
        aggregate_rows += rows.len() as f64;
        if rows.len() as f64 > input.max_rows || aggregate_rows > MAX_INPUT_ROWS {
            return Err(format!("inputs.tables.{}: aggregate row count exceeds the declared bound", input.id));
        }
        for row in rows {
            let object = expect_object(Some(row), &format!("inputs.tables.{}", input.id))?;
            for value in object.values() {
                estimated += if let Json::Str(text) = value { text.len() } else { 8 };
                if estimated > MAX_INPUT_BYTES {
                    return Err("aggregate native patch flow inputs exceed the 64 MiB limit".into());
                }
            }
        }
    }
    let mut scalars = JsonObject::new();
    for (id, parameter_id) in &template.scalars {
        let parameter = template.parameter(parameter_id).ok_or("missing parameter")?;
        let value = match scalar_values.get(id) {
            Some(value) => value.clone(),
            None => parameter.get("default").cloned().unwrap_or(Json::Null),
        };
        scalars.insert(id.clone(), validate_scalar(parameter, &value, &format!("inputs.scalars.{id}"))?);
    }
    let mut tables: Vec<(String, Vec<Json>)> = Vec::new();
    let mut row_count = 0.0;
    for input in &template.tables {
        let parameter = template.parameter(&input.parameter).ok_or("missing parameter")?;
        let rows = table_values.iter().find(|(id, _)| *id == input.id).map(|(_, rows)| Json::Arr(rows.clone())).unwrap_or(Json::Arr(Vec::new()));
        let normalized = validate_table_rows(parameter, input, &rows, &format!("inputs.tables.{}", input.id))?;
        row_count += normalized.len() as f64;
        if row_count > MAX_INPUT_ROWS {
            return Err("aggregate table input row count exceeds the limit".into());
        }
        tables.push((input.id.clone(), normalized));
    }
    let inputs = Inputs { scalars: Json::Obj(scalars), tables };
    let mut shape = JsonObject::new();
    shape.insert("scalars", inputs.scalars.clone());
    let Json::Obj(table_object) = inputs.to_json().get("tables").cloned().unwrap_or(Json::Null) else { unreachable!() };
    shape.insert("tables", Json::Obj(table_object));
    if canonical(&Json::Obj(shape)).len() > MAX_INPUT_BYTES {
        return Err("aggregate native patch flow inputs exceed the 64 MiB limit".into());
    }
    Ok(inputs)
}

/// `normalizeNativePatchFlowInputs` on the raw JSON of a contribution (`rawScalars`/`rawTables` as parsed: `null` or a
/// missing value is `{}`, a table value must be an array). Same checks, same order, same texts as the TS function.
pub fn normalize_inputs_raw(template: &Template, raw_scalars: Option<&Json>, raw_tables: Option<&Json>) -> Res<Inputs> {
    let empty = Json::Obj(JsonObject::new());
    fn defined(value: Option<&Json>) -> Option<&Json> {
        value.filter(|value| !matches!(value, Json::Null))
    }
    let scalar_values = expect_object(Some(defined(raw_scalars).unwrap_or(&empty)), "inputs.scalars")?;
    let table_values = expect_object(Some(defined(raw_tables).unwrap_or(&empty)), "inputs.tables")?;
    for id in scalar_values.keys() {
        if !template.scalars.iter().any(|(declared, _)| declared == id) {
            return Err(format!("unknown scalar input '{id}'"));
        }
    }
    for id in table_values.keys() {
        if !template.tables.iter().any(|declared| declared.id == *id) {
            return Err(format!("unknown table input '{id}'"));
        }
    }
    // `tableValues[id] ?? []` (the parser's objects have no prototype, so only own names are found).
    let rows_of = |id: &str| -> Res<Json> {
        match table_values.get(id) {
            Some(Json::Null) | None => Ok(Json::Arr(Vec::new())),
            Some(value) => Ok(value.clone()),
        }
    };
    let mut aggregate_rows = 0.0;
    let mut estimated = canonical(&Json::Obj(scalar_values.clone())).len();
    for input in &template.tables {
        let rows = rows_of(&input.id)?;
        let Json::Arr(rows) = &rows else { return Err(format!("inputs.tables.{}: expected an array", input.id)) };
        aggregate_rows += rows.len() as f64;
        if rows.len() as f64 > input.max_rows || aggregate_rows > MAX_INPUT_ROWS {
            return Err(format!("inputs.tables.{}: aggregate row count exceeds the declared bound", input.id));
        }
        for row in rows {
            let object = expect_object(Some(row), &format!("inputs.tables.{}", input.id))?;
            for value in object.values() {
                estimated += if let Json::Str(text) = value { text.len() } else { 8 };
                if estimated > MAX_INPUT_BYTES {
                    return Err("aggregate native patch flow inputs exceed the 64 MiB limit".into());
                }
            }
        }
    }
    let mut scalars = JsonObject::new();
    for (id, parameter_id) in &template.scalars {
        let parameter = template.parameter(parameter_id).ok_or("missing parameter")?;
        let value = match scalar_values.get(id) {
            Some(value) => value.clone(),
            None => parameter.get("default").cloned().unwrap_or(Json::Null),
        };
        scalars.insert(id.clone(), validate_scalar(parameter, &value, &format!("inputs.scalars.{id}"))?);
    }
    let mut tables: Vec<(String, Vec<Json>)> = Vec::new();
    let mut row_count = 0.0;
    for input in &template.tables {
        let parameter = template.parameter(&input.parameter).ok_or("missing parameter")?;
        let normalized = validate_table_rows(parameter, input, &rows_of(&input.id)?, &format!("inputs.tables.{}", input.id))?;
        row_count += normalized.len() as f64;
        if row_count > MAX_INPUT_ROWS {
            return Err("aggregate table input row count exceeds the limit".into());
        }
        tables.push((input.id.clone(), normalized));
    }
    let inputs = Inputs { scalars: Json::Obj(scalars), tables };
    if canonical(&inputs.to_json()).len() > MAX_INPUT_BYTES {
        return Err("aggregate native patch flow inputs exceed the 64 MiB limit".into());
    }
    Ok(inputs)
}

pub struct Payload {
    pub path: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

fn safe_relative_path(value: &str) -> Res<String> {
    let result = value.replace('\\', "/");
    let bytes = result.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if result.trim().is_empty() {
        return Err("payload.path: expected a nonempty string".into());
    }
    if result.starts_with('/') || drive || result.split('/').any(|part| part.is_empty() || part == "." || part == "..") || result.contains('\0') {
        return Err("payload.path: expected a normalized relative pack path".into());
    }
    Ok(result)
}

/// `createNativePatchFlowContribution`: the contribution as the JSON TypeScript stringifies.
pub fn create_contribution(template: &Template, inputs: &Inputs, source_pack: &str, flow_file: &str, node_id: &str, payloads: &[Payload]) -> Res<Json> {
    let mut total = 0usize;
    let mut items: Vec<Json> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    for payload in payloads {
        let path = safe_relative_path(&payload.path)?;
        let actual = sha256_hex(&payload.bytes);
        if actual != payload.sha256.to_lowercase() {
            return Err(format!("template payload hash mismatch: {path}"));
        }
        total += payload.bytes.len();
        if total > MAX_TOTAL_PAYLOAD_BYTES || total > MAX_INPUT_BYTES {
            return Err("native patch flow template payloads exceed the aggregate size limit".into());
        }
        paths.push(path.to_lowercase());
        items.push(whmm_core::json::obj([
            ("path", Json::Str(path)),
            ("sha256", Json::Str(actual)),
            ("size", Json::Num(payload.bytes.len() as f64)),
            ("base64", Json::Str(base64_encode(&payload.bytes))),
        ]));
    }
    if paths.iter().collect::<HashSet<_>>().len() != items.len() {
        return Err("template payload paths must be unique after normalization".into());
    }
    for (value, name) in [(source_pack, "provenance.sourcePack"), (flow_file, "provenance.flowFile"), (node_id, "provenance.nodeId")] {
        if value.trim().is_empty() {
            return Err(format!("{name}: expected a nonempty string"));
        }
    }
    let contribution = whmm_core::json::obj([
        ("format", Json::Str(CONTRIBUTION_FORMAT.into())),
        ("format_version", Json::Num(1.0)),
        (
            "template",
            whmm_core::json::obj([("id", Json::Str(template.id.clone())), ("version", Json::Str(template.version.clone())), ("fingerprint", Json::Str(template.fingerprint.clone()))]),
        ),
        ("template_base64", Json::Str(base64_encode(&template.raw))),
        ("payloads", Json::Arr(items)),
        ("inputs", inputs.to_json()),
        (
            "provenance",
            whmm_core::json::obj([("sourcePack", Json::Str(source_pack.into())), ("flowFile", Json::Str(flow_file.into())), ("nodeId", Json::Str(node_id.into()))]),
        ),
    ]);
    if contribution.to_json_string().len() > MAX_CONTRIBUTION_BYTES {
        return Err("encoded native patch flow contribution exceeds the 160 MiB limit".into());
    }
    Ok(contribution)
}
