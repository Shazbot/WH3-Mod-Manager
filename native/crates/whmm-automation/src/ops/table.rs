//! `pack_read_table`, `pack_query_table` and `pack_patch_table`.
use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use whmm_core::db::{rewrite_rows, serialize_cell, CellValue, DbField, FieldType, RowCell};
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
use whmm_flows::js_coerce::{js_trim, string_to_number};

use super::write::{assert_unique_internal_paths, publish_pack};
use super::{count, flag, optional_text, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{open_pack, open_source_pack, read_payload, Pack};
use crate::policy::pack_file_path_key;
use crate::tables::{
    cached_table, cell_json, field_extras, load_packed_table, FieldExtra, LoadedTable, TableData,
};
use crate::value::Value;

struct Filter {
    field: String,
    op: String,
    value: Json,
}

/// A filter whose value has been checked against its field.
struct Checked {
    index: usize,
    op: String,
    /// Several for `in`, else one.
    values: Vec<Value>,
}

fn objects<'a>(request: &'a JsonObject, key: &str) -> impl Iterator<Item = &'a JsonObject> {
    let items: &[Json] = match request.get(key) {
        Some(Json::Arr(items)) => items,
        _ => &[],
    };
    items.iter().filter_map(|item| match item {
        Json::Obj(object) => Some(object),
        _ => None,
    })
}

fn filters(request: &JsonObject, key: &str) -> Vec<Filter> {
    objects(request, key)
        .map(|filter| Filter {
            field: text(filter, "field").to_string(),
            op: text(filter, "op").to_string(),
            value: filter.get("value").cloned().unwrap_or_default(),
        })
        .collect()
}

fn unknown_field(name: &str) -> AutomationError {
    AutomationError::invalid(format!("Unknown table field: {name}"))
}

/// `resolveField`: the one field of that name.
fn resolve_field(fields: &[DbField], name: &str) -> Result<usize> {
    let mut matches = fields
        .iter()
        .enumerate()
        .filter(|(_, field)| field.name == name)
        .map(|(index, _)| index);
    match (matches.next(), matches.next()) {
        (Some(index), None) => Ok(index),
        (None, _) => Err(unknown_field(name)),
        _ => Err(AutomationError::invalid(format!(
            "Ambiguous table field name: {name}"
        ))),
    }
}

fn is_numeric(field_type: &FieldType) -> bool {
    matches!(
        field_type,
        FieldType::ColourRGB
            | FieldType::F32
            | FieldType::I16
            | FieldType::I32
            | FieldType::I64
            | FieldType::F64
    )
}

fn is_string(field_type: &FieldType) -> bool {
    matches!(
        field_type,
        FieldType::StringU8 | FieldType::StringU16 | FieldType::OptionalStringU8
    )
}

/// `/^-?(0|[1-9]\d*)$/` within 64 bits, as `BigInt(value).toString()`.
fn integer_text(value: &str) -> Option<i64> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let canonical = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits.len() == 1 || !digits.starts_with('0'));
    canonical.then(|| value.parse().ok()).flatten()
}

/// `validateCellValue`.
fn validate_cell(field: &DbField, value: &Json) -> Result<Value> {
    let whole = |number: &f64, limit: f64| {
        number.fract() == 0.0 && *number >= -limit && *number <= limit - 1.0
    };
    let string_u8 = |value: &String| {
        if value.len() > 0xffff {
            return Err(AutomationError::new(
                Code::Validation,
                format!(
                    "Field {} requires a UTF-8 StringU8 value of at most 65535 bytes",
                    field.name
                ),
            ));
        }
        Ok(Value::from(value))
    };
    match (&field.field_type, value) {
        (FieldType::Boolean, Json::Bool(flag)) => return Ok(Value::Bool(*flag)),
        (FieldType::OptionalStringU8, Json::Null) => return Ok(Value::Null),
        (FieldType::OptionalStringU8 | FieldType::StringU8, Json::Str(text)) => {
            return string_u8(text)
        }
        (FieldType::StringU16, Json::Str(text)) => return Ok(Value::from(text)),
        (FieldType::I64, Json::Str(text)) => {
            if let Some(integer) = integer_text(text) {
                return Ok(Value::Str(integer.to_string()));
            }
        }
        (FieldType::I16, Json::Num(n)) if whole(n, 32_768.0) => return Ok(Value::Num(*n)),
        (FieldType::I32 | FieldType::ColourRGB, Json::Num(n)) if whole(n, 2_147_483_648.0) => {
            return Ok(Value::Num(*n))
        }
        (FieldType::F32, Json::Num(n)) if n.is_finite() && (*n as f32).is_finite() => {
            return Ok(Value::Num(*n))
        }
        (FieldType::F64, Json::Num(n)) if n.is_finite() => return Ok(Value::Num(*n)),
        _ => {}
    }
    Err(AutomationError::with(
        Code::Validation,
        format!(
            "Value for field {} does not match {}",
            field.name,
            field.field_type.name()
        ),
        object!(
            "field" => &field.name,
            "fieldType" => field.field_type.name(),
            "value" => Value::from(value),
        ),
    ))
}

/// `validateFilters`.
fn validate_filters(fields: &[DbField], filters: &[Filter]) -> Result<Vec<Checked>> {
    filters
        .iter()
        .map(|filter| {
            let index = resolve_field(fields, &filter.field)?;
            let field = &fields[index];
            let op = filter.op.as_str();
            let fail = |message: String| Err(AutomationError::new(Code::Validation, message));
            let values = if op == "contains" {
                match &filter.value {
                    Json::Str(text) if is_string(&field.field_type) => vec![Value::from(text)],
                    _ => {
                        return fail(format!(
                            "contains requires a string field and string value ({})",
                            field.name
                        ))
                    }
                }
            } else if op == "in" {
                let Json::Arr(items) = &filter.value else {
                    return fail(format!("in requires an array value ({})", field.name));
                };
                items
                    .iter()
                    .map(|item| validate_cell(field, item))
                    .collect::<Result<_>>()?
            } else {
                if matches!(filter.value, Json::Arr(_)) {
                    return fail(format!("{op} requires a scalar ({})", field.name));
                }
                let ordering = matches!(op, "lt" | "lte" | "gt" | "gte");
                if ordering && !is_numeric(&field.field_type) && !is_string(&field.field_type) {
                    return fail(format!(
                        "{op} is unsupported for {} ({})",
                        field.field_type.name(),
                        field.name
                    ));
                }
                if ordering && filter.value == Json::Null {
                    return fail(format!("{op} does not accept null ({})", field.name));
                }
                vec![validate_cell(field, &filter.value)?]
            };
            Ok(Checked {
                index,
                op: filter.op.clone(),
                values,
            })
        })
        .collect()
}

fn units(value: &Value) -> Vec<u16> {
    match value {
        Value::Str(text) => text.encode_utf16().collect(),
        Value::Utf16(units) => units.clone(),
        _ => Vec::new(),
    }
}

/// `compareValues`.
fn compare(field_type: &FieldType, left: &Value, right: &Value) -> Ordering {
    match (left, right) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        (Value::Str(a), Value::Str(b)) if *field_type == FieldType::I64 => {
            a.parse::<i64>().ok().cmp(&b.parse::<i64>().ok())
        }
        (Value::Num(a), Value::Num(b)) => a.partial_cmp(b).unwrap_or(Ordering::Greater),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Str(a), Value::Str(b)) => whmm_core::js::cmp_utf16(a, b),
        (a, b) => units(a).cmp(&units(b)),
    }
}

/// Whether a row passes; `value` is the row's value of a field.
fn matches<'a>(
    fields: &[DbField],
    filters: &[Checked],
    value: impl Fn(usize) -> &'a Value,
) -> bool {
    filters.iter().all(|filter| {
        let field_type = &fields[filter.index].field_type;
        let value = value(filter.index);
        if filter.op == "contains" {
            if !matches!(value, Value::Str(_) | Value::Utf16(_)) {
                return false;
            }
            let (haystack, needle) = (units(value), units(&filter.values[0]));
            return needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle);
        }
        if filter.op == "in" {
            return filter
                .values
                .iter()
                .any(|candidate| compare(field_type, value, candidate).is_eq());
        }
        let order = compare(field_type, value, &filter.values[0]);
        match filter.op.as_str() {
            "eq" => order.is_eq(),
            "ne" => order.is_ne(),
            "lt" => order.is_lt(),
            "lte" => order.is_le(),
            "gt" => order.is_gt(),
            _ => order.is_ge(),
        }
    })
}

/// `queryTableRows`: the indices of the matching rows, sorted.
fn query_rows(
    fields: &[DbField],
    rows: &[Vec<Value>],
    filters: &[Filter],
    sort: &[(String, bool)],
) -> Result<Vec<usize>> {
    let filters = validate_filters(fields, filters)?;
    let sort = sort
        .iter()
        .map(|(name, ascending)| {
            let index = resolve_field(fields, name)?;
            if fields[index].field_type == FieldType::Boolean {
                return Err(AutomationError::new(
                    Code::Validation,
                    format!(
                        "Sorting is unsupported for Boolean field {}",
                        fields[index].name
                    ),
                ));
            }
            Ok((index, *ascending))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut found: Vec<usize> = (0..rows.len())
        .filter(|row| matches(fields, &filters, |field| &rows[*row][field]))
        .collect();
    if !sort.is_empty() {
        // A stable sort over ascending indices keeps equal rows in their order.
        found.sort_by(|a, b| {
            sort.iter()
                .map(|(index, ascending)| {
                    let order = compare(
                        &fields[*index].field_type,
                        &rows[*a][*index],
                        &rows[*b][*index],
                    );
                    if *ascending {
                        order
                    } else {
                        order.reverse()
                    }
                })
                .find(|order| order.is_ne())
                .unwrap_or(Ordering::Equal)
        });
    }
    Ok(found)
}

/// `queryTableRows` without a sort, for the `where` of a reference root: the indices of the matching rows. The filters
/// are those of a validated request.
pub(crate) fn filter_table_rows(
    fields: &[DbField],
    rows: &[Vec<Value>],
    where_filters: &[Json],
) -> Result<Vec<usize>> {
    let filters: Vec<Filter> = where_filters
        .iter()
        .filter_map(|filter| match filter {
            Json::Obj(filter) => Some(Filter {
                field: text(filter, "field").to_string(),
                op: text(filter, "op").to_string(),
                value: filter.get("value").cloned().unwrap_or_default(),
            }),
            _ => None,
        })
        .collect();
    query_rows(fields, rows, &filters, &[])
}

/// `readAutomationReadonlyTable`.
fn load_readonly(context: &Context, pack: &Pack, index: usize) -> Result<Arc<TableData>> {
    let changed = "Pack changed since its index was read";
    let name = &pack.entry(index).name;
    cached_table(context, pack.path(), pack.identity(), index, name, || {
        pack.check_unchanged(changed)?;
        // The cache service lets a payload that cannot be read through as an unexpected error.
        let payload = pack.read_payload(context, index).map_err(|error| {
            match context.use_cache && error.code != Code::Cancelled {
                true => AutomationError::new(Code::Internal, error.message),
                false => error,
            }
        })?;
        pack.check_unchanged(changed)?;
        Ok(payload)
    })
}

fn run_read(context: &Context, request: &JsonObject, query: bool) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let index = pack.find_entry(text(request, "tablePath"))?;
    let table = load_readonly(context, &pack, index)?;
    let fields = &table.version.fields;
    let rows = &table.rows;
    let (filters, sort) = match query {
        true => (
            filters(request, "filters"),
            objects(request, "sort")
                .map(|s| (text(s, "field").to_string(), text(s, "direction") == "asc"))
                .collect(),
        ),
        false => (Vec::new(), Vec::new()),
    };
    let found = query_rows(fields, rows, &filters, &sort)?;

    let requested: Option<Vec<&str>> = match request.get("columns") {
        Some(Json::Arr(items)) => Some(items.iter().filter_map(Json::as_str).collect()),
        _ => None,
    };
    let names: Vec<&str> = match &requested {
        Some(columns) => columns.clone(),
        None => fields.iter().map(|f| f.name.as_str()).collect(),
    };
    let mut columns = Vec::with_capacity(names.len());
    let mut selected = Vec::with_capacity(names.len());
    for name in &names {
        let index = resolve_field(fields, name)?;
        let field = &fields[index];
        selected.push(index);
        columns.push(object!(
            "name" => &field.name,
            "type" => field.field_type.name(),
            "isKey" => if table.is_loc { field.name == "key" } else { field.is_key },
        ));
    }
    let row_value = |row: usize| {
        let mut out: Vec<(String, Value)> = Vec::with_capacity(selected.len());
        for &index in &selected {
            // A column asked for twice keeps its first place.
            if requested.is_none() || !out.iter().any(|(k, _)| *k == fields[index].name) {
                out.push((fields[index].name.clone(), rows[row][index].clone()));
            }
        }
        Value::Obj(out)
    };

    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let total = found.len();
    let end = offset.saturating_add(limit);
    let page: Vec<Value> = found[offset.min(total)..end.min(total)]
        .iter()
        .map(|row| row_value(*row))
        .collect();
    let next = match end < total {
        true => Value::from(end),
        false => Value::Null,
    };
    let mut data = object!(
        "packPath" => pack.path(),
        "tablePath" => &pack.entry(index).name,
        "version" => table.version.version,
        "isLoc" => table.is_loc,
        "totalRows" => total,
        "columns" => columns,
        "offset" => offset,
        "limit" => limit,
        "rows" => page.clone(),
        "nextOffset" => next.clone(),
        "hasMore" => end < total,
    );
    if optional_text(request, "reportPath").is_some() {
        let mut full = data.clone();
        full.set(
            "rows",
            found.iter().map(|row| row_value(*row)).collect::<Vec<_>>(),
        );
        full.set(
            "preview",
            object!(
                "offset" => offset,
                "limit" => limit,
                "rows" => page,
                "nextOffset" => next,
                "hasMore" => end < total,
            ),
        );
        if let Some(path) = report(context, request, &[pack.path().to_string()], &full)? {
            data.set("reportPath", path);
        }
    }
    Ok(Outcome {
        data,
        diagnostics: Vec::new(),
    })
}

pub(super) fn read_table(context: &Context, request: &JsonObject) -> Result<Outcome> {
    run_read(context, request, false)
}

pub(super) fn query_table(context: &Context, request: &JsonObject) -> Result<Outcome> {
    run_read(context, request, true)
}

/// `defaultJsonValue`: what an inserted row holds in a column it does not name.
fn default_value(field: &DbField, extra: Option<&str>) -> Result<Option<Json>> {
    let digits = |value: &str| {
        let digits = value.strip_prefix('-').unwrap_or(value);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    Ok(match (&field.field_type, extra) {
        (FieldType::Boolean, Some("true" | "1")) => Some(Json::Bool(true)),
        (FieldType::Boolean, Some("false" | "0")) => Some(Json::Bool(false)),
        (FieldType::Boolean, _) => None,
        (FieldType::OptionalStringU8, None | Some("")) => Some(Json::Null),
        (FieldType::OptionalStringU8 | FieldType::StringU8 | FieldType::StringU16, value) => {
            Some(value.map_or(Json::Null, Json::from))
        }
        (FieldType::I64, value) => value.filter(|v| digits(v)).map(Json::from),
        (FieldType::Unknown(_), _) => None,
        // The Node tools fail this way on a numeric column whose default is null.
        (_, None) => {
            return Err(AutomationError::new(
                Code::Internal,
                "Cannot read properties of null (reading 'trim')",
            ))
        }
        (_, Some(value)) if js_trim(value).is_empty() => None,
        (_, Some(value)) => Some(string_to_number(value))
            .filter(|n| n.is_finite())
            .map(Json::Num),
    })
}

/// A cell that a patch wrote: its value as the row reads it back, and what is stored.
#[derive(Clone)]
struct Written {
    value: Value,
    cell: CellValue,
}

/// `fieldsFromJsonValue` of a value that is present.
fn written(field: &DbField, raw: &Json) -> Result<Written> {
    let value = validate_cell(field, raw)?;
    let string = match &value {
        Value::Str(text) => text.as_str(),
        _ => "",
    };
    let number = match &value {
        Value::Num(n) => *n,
        _ => 0.0,
    };
    let cell = match &field.field_type {
        FieldType::Boolean => CellValue::Boolean(u8::from(value == Value::Bool(true))),
        FieldType::OptionalStringU8 => CellValue::OptionalStringU8(match &value {
            Value::Null => None,
            _ => Some(string.to_string()),
        }),
        FieldType::StringU8 => CellValue::StringU8(string.to_string()),
        FieldType::StringU16 => {
            if string.len() > 0xffff {
                return Err(AutomationError::new(
                    Code::Validation,
                    format!("Field {} exceeds the StringU16 length limit", field.name),
                ));
            }
            CellValue::StringU16(string.encode_utf16().collect())
        }
        FieldType::I64 => CellValue::I64(string.parse().unwrap_or_default()),
        FieldType::I16 => CellValue::I16(number as i16),
        FieldType::I32 | FieldType::ColourRGB => CellValue::I32(number as i32),
        FieldType::F32 => CellValue::F32(number as f32),
        _ => CellValue::F64(number),
    };
    Ok(Written { value, cell })
}

enum PatchCell<'a> {
    Original(&'a whmm_core::db::Cell),
    Written(Written),
}

fn known_fields(fields: &[DbField], record: &JsonObject) -> Result<()> {
    let unknown: Vec<&String> = record
        .keys()
        .filter(|key| !fields.iter().any(|field| field.name == **key))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let names = unknown
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Err(AutomationError::with(
        Code::InvalidArgument,
        format!("Unknown table field(s): {names}"),
        object!("fields" => Value::strings(&unknown)),
    ))
}

fn record<'a>(patch: &'a JsonObject, key: &str) -> Option<&'a JsonObject> {
    match patch.get(key) {
        Some(Json::Obj(object)) => Some(object),
        _ => None,
    }
}

/// `patchRows` and `rewriteDbTableRows`: the new table bytes and the number of rows.
fn patch_table_bytes(
    context: &Context,
    request: &JsonObject,
    table: &LoadedTable,
    source: &[u8],
) -> Result<(Vec<u8>, usize)> {
    let fields = &table.version.fields;
    let extras: Vec<FieldExtra> = match table.is_loc {
        // The loc fields of `packFileTypes.ts`.
        true => ["", "", "false"]
            .into_iter()
            .map(|value| FieldExtra {
                default_value: Some(value.to_string()),
                ..Default::default()
            })
            .collect(),
        false => field_extras(&table.table, table.version.version),
    };
    let mut rows: Vec<Vec<PatchCell>> = table
        .parsed
        .rows
        .iter()
        .map(|row| row.iter().map(PatchCell::Original).collect())
        .collect();
    let empty = JsonObject::new();
    for patch in objects(request, "patches") {
        context.cancel.check()?;
        let op = text(patch, "op");
        if op == "insert" {
            let row = record(patch, "row").unwrap_or(&empty);
            known_fields(fields, row)?;
            let mut cells = Vec::with_capacity(fields.len());
            for (index, field) in fields.iter().enumerate() {
                let value = match row.get(&field.name) {
                    Some(value) => value.clone(),
                    None => {
                        let extra = extras.get(index).and_then(|e| e.default_value.as_deref());
                        default_value(field, extra)?.ok_or_else(|| {
                            AutomationError::with(
                                Code::Validation,
                                format!("Missing required value for field {}", field.name),
                                object!("field" => &field.name),
                            )
                        })?
                    }
                };
                cells.push(PatchCell::Written(written(field, &value)?));
            }
            rows.push(cells);
            continue;
        }
        let wanted = filters(patch, "where");
        let filtered: Vec<Option<usize>> = wanted
            .iter()
            .map(|f| fields.iter().position(|field| field.name == f.field))
            .collect();
        let mut matching = Vec::new();
        let mut checked = None;
        for (row_index, row) in rows.iter().enumerate() {
            if row_index & 255 == 0 {
                context.cancel.check()?;
            }
            let mut values = Vec::with_capacity(wanted.len());
            for (filter, index) in wanted.iter().zip(&filtered) {
                let index = index.ok_or_else(|| unknown_field(&filter.field))?;
                values.push((
                    index,
                    match &row[index] {
                        PatchCell::Original(cell) => {
                            cell_json(&fields[index].field_type, &cell.value)?
                        }
                        PatchCell::Written(written) => written.value.clone(),
                    },
                ));
            }
            // The filters are only checked, and so only rejected, when there is a row to test.
            if checked.is_none() {
                checked = Some(validate_filters(fields, &wanted)?);
            }
            let found = checked.as_deref().is_some_and(|checked| {
                matches(fields, checked, |field| {
                    values
                        .iter()
                        .find(|(index, _)| *index == field)
                        .map_or(&Value::Null, |(_, value)| value)
                })
            });
            if found {
                matching.push(row_index);
            }
        }
        if matching.len() != 1 {
            return Err(AutomationError::with(
                Code::Conflict,
                format!(
                    "{op} selector must match exactly one row; matched {}",
                    matching.len()
                ),
                object!("matchedRows" => matching.len()),
            ));
        }
        let row_index = matching[0];
        if op == "delete" {
            rows.remove(row_index);
            continue;
        }
        let set = record(patch, "set").unwrap_or(&empty);
        known_fields(fields, set)?;
        let mut changes = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            if let Some(value) = set.get(&field.name) {
                changes.push((index, written(field, value)?));
            }
        }
        for (index, change) in changes {
            rows[row_index][index] = PatchCell::Written(change);
        }
    }

    let stored = |index: usize, cell: &PatchCell| -> Result<Vec<u8>> {
        match cell {
            PatchCell::Original(cell) => Ok(source[cell.range.clone()].to_vec()),
            PatchCell::Written(written) => {
                let mut out = Vec::new();
                serialize_cell(&fields[index].field_type, &written.cell, &mut out)
                    .map_err(|e| AutomationError::new(Code::Internal, e.0))?;
                Ok(out)
            }
        }
    };
    let keys: Vec<usize> = (0..fields.len())
        .filter(|i| match table.is_loc {
            true => fields[*i].name == "key",
            false => fields[*i].is_key,
        })
        .collect();
    if !keys.is_empty() {
        let mut seen = HashSet::new();
        for row in &rows {
            let key = keys
                .iter()
                .map(|i| stored(*i, &row[*i]))
                .collect::<Result<Vec<_>>>()?;
            if let Some(key) = seen.replace(key) {
                let hex: Vec<String> = key
                    .iter()
                    .map(|bytes| bytes.iter().map(|b| format!("{b:02x}")).collect())
                    .collect();
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Resulting table contains duplicate schema key",
                    object!("key" => Value::strings(&hex).to_json()),
                ));
            }
        }
    }
    let row_count = rows.len();
    let cells: Vec<Vec<RowCell>> = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| match cell {
                    PatchCell::Original(cell) => RowCell::Original(cell.range.clone()),
                    PatchCell::Written(written) => RowCell::Value(written.cell),
                })
                .collect()
        })
        .collect();
    let bytes = rewrite_rows(source, &table.parsed, &table.version, &cells)
        .map_err(|e| AutomationError::new(Code::Internal, e.0))?;
    Ok((bytes, row_count))
}

pub(super) fn patch_table(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_source_pack(context, text(request, "packPath"))?;
    let target = pack.find_entry(text(request, "tablePath"))?;
    let entry = pack.entry(target);
    let original = pack.read_payload(context, target)?;
    let table = load_packed_table(&entry.name, &original)?;
    let (bytes, row_count) = patch_table_bytes(context, request, &table, &original)?;

    let index = pack.index();
    let key = pack_file_path_key(&entry.name);
    let mut entries: Vec<PackWriteEntry> = (0..index.entries.len())
        .filter(|i| pack_file_path_key(&index.entries[*i].name) != key)
        .map(|i| PackWriteEntry::from_index_entry(index, i))
        .collect();
    let mut patched = PackWriteEntry::buffer(entry.name.clone(), bytes, false);
    patched.file_name_hash = entry.file_name_hash;
    entries.push(patched);
    assert_unique_internal_paths(entries.iter().map(|e| e.name.as_str()))?;

    let metadata = PackWriteMetadata::from_index(index);
    let published = publish_pack(
        context,
        text(request, "outputPath"),
        flag(request, "overwrite"),
        &[pack.path().to_string()],
        |path| write_raw_pack(path, &entries, &metadata),
        |path| {
            let written = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
                .map_err(|e| AutomationError::new(Code::Internal, e.0))?;
            let wanted = pack_file_path_key(&entry.name);
            let found = written
                .index()
                .entries
                .iter()
                .position(|e| pack_file_path_key(&e.name) == wanted)
                .ok_or_else(|| {
                    AutomationError::new(
                        Code::Validation,
                        format!("Packed file not found: {}", entry.name),
                    )
                })?;
            let check = read_payload(context, &written, found)?;
            load_packed_table(&written.index().entries[found].name, &check)?;
            pack.check_unchanged("Pack changed since its index was read")
        },
    )?;
    let mut data = object!(
        "inputPath" => pack.path(),
        "outputPath" => &published,
        "tablePath" => &entry.name,
        "rowCount" => row_count,
    );
    // The published pack is left out: the report need not read it, and the write root need not be a read root.
    let sources = [pack.path().to_string()];
    if let Some(path) = report(context, request, &sources, &data)? {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: Vec::new(),
    })
}
