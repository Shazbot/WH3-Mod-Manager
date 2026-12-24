//! `localization_lookup`, and `finishLookup`, which it shares with `unit_resolve`.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use whmm_core::collation;
use whmm_core::js::cmp_utf16;
use whmm_core::json::{Json, JsonObject};

use super::{count, flag, report, strings, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Result};
use crate::object;
use crate::references::localization::{load, matches_lookup, row_loc_keys};
use crate::references::rows::{canonical_table, js_text, Session};
use crate::references::store::Store;
use crate::references::{prepare, Inputs};
use crate::tables::{bundled_schema, localised_field_names};
use crate::value::Value;

/// The environment inputs every request of this family has.
pub(super) fn environment_inputs<'a>(request: &'a JsonObject) -> Inputs<'a> {
    Inputs {
        mod_packs: strings(request, "packPaths"),
        vanilla_packs: strings(request, "vanillaPackPaths"),
        game_data: super::optional_text(request, "gameDataPath"),
        with_vanilla: flag(request, "withVanilla"),
        visuals_only: false,
        reuse: None,
    }
}

/// The result with a page of `items`; the report has all of them.
pub(super) fn finish(
    context: &Context,
    request: &JsonObject,
    session: &Session,
    items: Vec<Value>,
    metadata: Value,
    preview: impl Fn(&Value) -> Value,
) -> Result<Outcome> {
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let total = items.len();
    let start = offset.min(total);
    let page: Vec<Value> = items[start..offset.saturating_add(limit).min(total)]
        .iter()
        .map(preview)
        .collect();
    let mut reported = None;
    if super::optional_text(request, "reportPath").is_some() {
        let mut full = metadata.clone();
        full.set("complete", session.complete);
        full.set("total", total);
        full.set("items", items);
        full.set("diagnostics", session.diagnostics.clone());
        reported = report(context, request, &session.store.env.source_paths, &full)?;
    }
    let has_more = offset.saturating_add(page.len()) < total;
    let next = match has_more {
        true => Value::from(offset + page.len()),
        false => Value::Null,
    };
    let mut data = metadata;
    data.set("complete", session.complete);
    data.set("total", total);
    data.set("items", page);
    data.set("offset", offset);
    data.set("limit", limit);
    data.set("hasMore", has_more);
    data.set("nextOffset", next);
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: session.diagnostics.clone(),
    })
}

struct Match {
    value: Value,
    references: Vec<Value>,
    found: bool,
}

pub(super) fn lookup(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let environment = prepare(context, &environment_inputs(request))?;
    let store = Store::new(context, environment);
    let mut session = Session::new(&store);
    let locs = load(&mut session)?;
    let query = text(request, "query");
    let search_by = text(request, "searchBy");
    let contains = text(request, "match") == "contains";
    let case_sensitive = flag(request, "caseSensitive");
    let matches = |value: &str| matches_lookup(value, query, contains, case_sensitive);

    let mut found: HashMap<String, Match> = HashMap::new();
    let mut add = |key: String, value: Value| {
        found.insert(
            key,
            Match {
                value,
                references: Vec::new(),
                found: true,
            },
        );
    };
    if search_by == "locKey" && !contains && case_sensitive {
        if let Some(entry) = locs.get(&session, query) {
            add(entry.loc_key.clone(), entry.value());
        }
    } else if search_by != "dbKey" {
        let entries = match search_by {
            "text" => locs.filter(&session, true, |_, text| matches(text))?,
            _ => locs.filter(&session, false, |key, _| matches(key))?,
        };
        for entry in entries {
            add(entry.loc_key.clone(), entry.value());
        }
    }

    let requested: Option<Vec<&str>> = match request.get("tables") {
        Some(Json::Arr(items)) => Some(items.iter().filter_map(Json::as_str).collect()),
        _ => None,
    };
    let tables: Vec<String> = match &requested {
        Some(tables) => tables
            .iter()
            .map(|table| {
                let lower = table.to_ascii_lowercase();
                match lower.starts_with("db\\") || lower.starts_with("db/") {
                    true => canonical_table(table),
                    false => canonical_table(&format!("db\\{table}")),
                }
            })
            .collect(),
        None => store
            .env
            .db_files
            .iter()
            .map(|(table, _)| table.to_string())
            .collect(),
    };
    let schema = bundled_schema();
    let bare = |table: &str| table.strip_prefix("db\\").unwrap_or(table).to_string();
    for table in requested.iter().flatten() {
        let key = bare(&canonical_table(table));
        if schema.versions(&key).is_none() {
            return Err(AutomationError::invalid(format!(
                "Unknown localization table: {table}"
            )));
        }
    }

    // The tables that can have rows of interest.
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    let keys: Vec<&String> = found.keys().collect();
    for table in &tables {
        if !seen.insert(table) {
            continue;
        }
        let name = bare(table);
        let fields = localised_field_names(&name);
        if fields.is_empty() {
            continue;
        }
        let base = name.strip_suffix("_tables").unwrap_or(&name);
        if search_by != "dbKey" {
            let mut prefixes: Vec<String> = fields
                .iter()
                .map(|field| format!("{base}_{field}_"))
                .collect();
            prefixes.sort();
            prefixes.dedup();
            let any = keys
                .iter()
                .any(|key| prefixes.iter().any(|prefix| key.starts_with(prefix)));
            if !any {
                continue;
            }
        }
        wanted.push(table.clone());
    }
    session.prefetch(&wanted);
    for table in &wanted {
        let table = session.table(table)?;
        for row in &table.rows {
            session.check()?;
            let keys = row.keys();
            if search_by == "dbKey" && !keys.iter().any(|(_, value)| matches(&js_text(value))) {
                continue;
            }
            for (field, loc_key) in row_loc_keys(row) {
                if search_by == "dbKey" && !found.contains_key(&loc_key) {
                    let entry = locs.get(&session, &loc_key);
                    let value = entry.as_ref().map_or_else(
                        || {
                            object!(
                                "locKey" => &loc_key,
                                "text" => "",
                                "rawText" => "",
                                "packPath" => "",
                                "filePath" => "",
                                "rowIndex" => -1,
                            )
                        },
                        |entry| entry.value(),
                    );
                    found.insert(
                        loc_key.clone(),
                        Match {
                            value,
                            references: Vec::new(),
                            found: entry.is_some(),
                        },
                    );
                }
                if let Some(matched) = found.get_mut(&loc_key) {
                    let mut reference = row.evidence(&store);
                    reference.set("field", field);
                    reference.set("keys", Value::Obj(keys.clone()));
                    matched.references.push(reference);
                }
            }
        }
    }

    let mut ordered: Vec<(String, Match)> = found.into_iter().collect();
    ordered.sort_by(|a, b| match collation::compare(&a.0, &b.0) {
        Ordering::Equal => cmp_utf16(&a.0, &b.0),
        order => order,
    });
    let items: Vec<Value> = ordered
        .into_iter()
        .map(|(_, matched)| {
            let count = matched.references.len();
            let mut value = matched.value;
            value.set("dbReferences", matched.references);
            value.set("translationFound", matched.found);
            value.set("dbReferenceCount", count);
            value.set("dbReferencesTruncated", false);
            value
        })
        .collect();
    let reference_limit = count(request, "referenceLimit");
    let metadata = object!("searchBy" => search_by, "query" => query);
    finish(context, request, &session, items, metadata, |item| {
        let mut value = item.clone();
        if let Some(Value::Arr(references)) = item.get("dbReferences") {
            let truncated = references.len() > reference_limit;
            value.set(
                "dbReferences",
                references
                    .iter()
                    .take(reference_limit)
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            value.set("dbReferencesTruncated", truncated);
        }
        value
    })
}
