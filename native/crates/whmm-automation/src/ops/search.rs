//! `pack_search`. Entries are searched on several threads and merged in pack order.
use rayon::prelude::*;
use whmm_core::json::{Json, JsonObject};
use whmm_core::search_text::{is_text_path, normalize_name};
use whmm_search::matcher::Matcher;
use whmm_search::scan::scan_text_units;
use whmm_search::units::{decode_packed_text, encode};

use super::{count, flag, optional_text, pack::PathFilter, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{open_pack, Pack};
use crate::policy::normalize_internal_pack_path;
use crate::tables::{load_packed_table, parse_db_table_path, table_rows};
use crate::value::Value;

/// Entries handed to the threads between merges, which bounds the results held beyond the limit.
const CHUNK: usize = 64;
const MAX_MATCHES_PER_FILE: f64 = 100.0;
const EXCERPT_LENGTH: i64 = 240;

struct Search<'a> {
    context: &'a Context,
    pack: &'a Pack,
    queries: Vec<String>,
    matchers: Vec<Matcher>,
    batched: bool,
    content: bool,
    filter: Option<PathFilter>,
    max_results: usize,
}

/// What one entry adds.
#[derive(Default)]
struct Found {
    results: Vec<Value>,
    diagnostics: Vec<Value>,
    truncated: bool,
}

fn diagnostic(code: &str, message: &str, severity: &str, path: &str) -> Value {
    object!("code" => code, "message" => message, "severity" => severity, "path" => path)
}

impl Search<'_> {
    fn add(&self, found: &mut Found, result: Value) {
        if found.results.len() < self.max_results {
            found.results.push(result);
        } else {
            found.truncated = true;
        }
    }

    fn matched(&self, value: &[u16]) -> Vec<&String> {
        self.queries
            .iter()
            .zip(&self.matchers)
            .filter(|(_, m)| m.test(value))
            .map(|(q, _)| q)
            .collect()
    }

    fn with_queries(&self, mut result: Value, queries: &[&String]) -> Value {
        if self.batched {
            result.set("queries", Value::strings(queries));
        }
        result
    }

    fn entry(&self, index: usize) -> Result<Found> {
        self.context.cancel.check()?;
        let mut found = Found::default();
        let entry = self.pack.entry(index);
        if self
            .filter
            .as_ref()
            .is_some_and(|filter| !filter.matches(&entry.name))
        {
            return Ok(found);
        }
        let by_name = self.matched(&encode(&entry.name));
        if !by_name.is_empty() {
            let result = object!("kind" => "filename", "filePath" => &entry.name);
            let result = self.with_queries(result, &by_name);
            self.add(&mut found, result);
        }
        if !self.content {
            return Ok(found);
        }
        let is_text = is_text_path(&normalize_name(&entry.name));
        let lower = normalize_internal_pack_path(&entry.name)?.to_lowercase();
        let table_path = parse_db_table_path(&lower);
        if is_text && u64::from(entry.file_size) > self.context.max_payload_bytes {
            let message = "Text entry exceeds the configured read limit";
            found.diagnostics.push(diagnostic(
                "SKIPPED_TOO_LARGE",
                message,
                "warning",
                &entry.name,
            ));
        } else if is_text {
            self.text_entry(index, &mut found)?;
        } else if let Some(table) = table_path.filter(|table| table.folder == "db") {
            if let Err(error) = self.table_entry(index, table.name, &mut found) {
                if matches!(error.code, Code::Cancelled | Code::IoAccess) {
                    return Err(error);
                }
                let code = match error.code {
                    Code::Unsupported => "SKIPPED_UNSUPPORTED_DB",
                    _ => "SKIPPED_INVALID_DB",
                };
                found
                    .diagnostics
                    .push(diagnostic(code, &error.message, "warning", &entry.name));
            }
        }
        Ok(found)
    }

    fn text_entry(&self, index: usize, found: &mut Found) -> Result<()> {
        let entry = self.pack.entry(index);
        let buffer = match self.pack.read_payload(self.context, index) {
            Ok(buffer) => buffer,
            Err(error) if matches!(error.code, Code::Cancelled | Code::IoAccess) => {
                return Err(error)
            }
            Err(error) => {
                found.diagnostics.push(diagnostic(
                    "SKIPPED_UNREADABLE",
                    &error.message,
                    "warning",
                    &entry.name,
                ));
                return Ok(());
            }
        };
        let decoded = decode_packed_text(&buffer);
        // Matches several queries found, in the order they were first seen.
        let mut groups = Vec::new();
        let mut seen = std::collections::HashMap::new();
        let mut truncated = false;
        for (query, matcher) in self.queries.iter().zip(&self.matchers) {
            let scan = scan_text_units(&decoded, matcher, MAX_MATCHES_PER_FILE, EXCERPT_LENGTH);
            truncated |= scan.truncated;
            for (hit, excerpt) in scan.matches {
                self.context.cancel.check()?;
                let key = (
                    hit.line,
                    hit.column,
                    hit.offset,
                    excerpt,
                    hit.match_start_in_excerpt,
                    hit.match_end_in_excerpt,
                );
                let group = *seen.entry(key.clone()).or_insert_with(|| {
                    groups.push((key, Vec::new()));
                    groups.len() - 1
                });
                groups[group].1.push(query);
            }
        }
        for ((line, column, offset, excerpt, start, end), queries) in groups {
            let result = object!(
                "kind" => "text",
                "filePath" => &entry.name,
                "line" => line,
                "column" => column,
                "offset" => offset,
                "excerpt" => Value::utf16(&excerpt),
                "matchStartInExcerpt" => start,
                "matchEndInExcerpt" => end,
            );
            let result = self.with_queries(result, &queries);
            self.add(found, result);
        }
        if truncated {
            let message = "Additional matches in this entry were omitted";
            found.diagnostics.push(diagnostic(
                "TRUNCATED_FILE_MATCHES",
                message,
                "info",
                &entry.name,
            ));
        }
        Ok(())
    }

    fn table_entry(&self, index: usize, table_name: &str, found: &mut Found) -> Result<()> {
        let entry = self.pack.entry(index);
        let buffer = self.pack.read_payload(self.context, index)?;
        let table = load_packed_table(&entry.name, &buffer)?;
        let rows = table_rows(&table)?;
        if table.is_loc {
            return Ok(());
        }
        let fields = &table.version.fields;
        for (row_index, row) in rows.iter().enumerate() {
            self.context.cancel.check()?;
            for (field, value) in fields.iter().zip(row) {
                let matched = match value {
                    Value::Null => continue,
                    Value::Str(text) => self.matched(&encode(text)),
                    Value::Utf16(units) => self.matched(units),
                    other => self.matched(&encode(&other.to_json())),
                };
                if matched.is_empty() {
                    continue;
                }
                if found.results.len() >= self.max_results {
                    found.truncated = true;
                    return Ok(());
                }
                let keys: Vec<(String, Value)> = fields
                    .iter()
                    .zip(row)
                    .filter(|(field, _)| field.is_key)
                    .map(|(field, value)| (field.name.clone(), value.clone()))
                    .collect();
                let identity = if keys.is_empty() {
                    object!("rowIndex" => row_index)
                } else {
                    Value::Obj(keys)
                };
                let result = object!(
                    "kind" => "db",
                    "filePath" => &entry.name,
                    "table" => table_name,
                    "rowIndex" => row_index,
                    "rowIdentity" => identity,
                    "field" => &field.name,
                    "typedValue" => value.clone(),
                );
                let result = self.with_queries(result, &matched);
                self.add(found, result);
            }
        }
        Ok(())
    }
}

pub(super) fn search(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let query = optional_text(request, "query");
    let batch = request.get("queries").and_then(Json::as_arr);
    if query.is_some() == batch.is_some() {
        return Err(AutomationError::invalid(
            "pack search requires exactly one of query or queries",
        ));
    }
    let queries: Vec<String> = match batch {
        Some(batch) => batch
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_string)
            .collect(),
        None => vec![query.unwrap_or_default().to_string()],
    };
    let matchers: Vec<Matcher> = queries
        .iter()
        .map(|q| {
            Matcher::new(
                &encode(q),
                flag(request, "caseSensitive"),
                flag(request, "regex"),
            )
        })
        .collect();
    if matchers.iter().any(|m| !m.is_valid_regex()) {
        return Err(AutomationError::invalid(
            "Search regular expression is invalid or too long",
        ));
    }
    let entries = pack.index().entries.len();
    let glob = optional_text(request, "fileGlob").filter(|g| !g.is_empty() && entries > 0);
    let search = Search {
        context,
        pack: &pack,
        queries,
        matchers,
        batched: batch.is_some(),
        content: flag(request, "content"),
        filter: match glob {
            Some(glob) => Some(PathFilter::new(None, Some(glob))?),
            None => None,
        },
        max_results: count(request, "maxResults"),
    };

    let mut results = Vec::new();
    let mut diagnostics = Vec::new();
    let mut truncated = false;
    let changed = "Pack changed since its index was read";
    let indices: Vec<usize> = (0..entries).collect();
    for chunk in indices.chunks(CHUNK) {
        context.cancel.check()?;
        pack.check_unchanged(changed)?;
        let outcomes: Vec<Result<Found>> =
            chunk.par_iter().map(|index| search.entry(*index)).collect();
        pack.check_unchanged(changed)?;
        for outcome in outcomes {
            let found = outcome?;
            truncated |= found.truncated;
            for result in found.results {
                if results.len() < search.max_results {
                    results.push(result);
                } else {
                    truncated = true;
                }
            }
            diagnostics.extend(found.diagnostics);
        }
    }

    let mut data = object!("packPath" => pack.path());
    if search.batched {
        data.set("queries", Value::strings(&search.queries));
    } else {
        data.set("query", &search.queries[0]);
    }
    data.set("results", results);
    data.set("truncated", truncated);
    if let Some(path) = report(context, request, &[pack.path().to_string()], &data)? {
        data.set("reportPath", path);
    }
    Ok(Outcome { data, diagnostics })
}
