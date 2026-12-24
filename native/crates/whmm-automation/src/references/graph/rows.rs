//! The DB side of the walk: rows as nodes, their table references and the files their columns name.
use std::collections::HashSet;

use rayon::prelude::*;

use whmm_core::json::Json;

use super::*;

/// `parseFilenameRelativePaths`.
fn relative_patterns(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(';')
        .map(|pattern| pattern.trim().replace('/', "\\"))
        .filter(|pattern| !pattern.is_empty())
        .collect()
}

/// `String.prototype.replace("%", value)`: the first `%` only, with the `$` escapes of a replacement string.
fn substitute(pattern: &str, value: &str) -> String {
    let replacement = value.replace("$$", "$").replace("$&", "%");
    pattern.replacen('%', &replacement, 1)
}

impl Builder<'_, '_, '_> {
    pub(super) fn add_db_root(&mut self, file_path: &str, filters: &[Json]) -> Result<()> {
        let normalized = normalize_internal_pack_path(file_path)?;
        let store = self.session.store;
        let logical = table_logical_name(&normalized).ok_or_else(|| {
            AutomationError::invalid(format!(
                "DB row root must name a live DB table file: {file_path}"
            ))
        })?;
        let key = pack_file_path_key(&normalized);
        let exact: Vec<Candidate> = store
            .env
            .db_files
            .get(&logical)
            .iter()
            .filter(|&&c| pack_file_path_key(store.entry_name(c)) == key)
            .copied()
            .collect();
        if exact.is_empty() {
            return Err(AutomationError::invalid(format!(
                "DB table file is not present in the supplied packs: {normalized}"
            )));
        }
        let highest = exact.iter().map(|c| c.provider).max();
        let mut top = exact.iter().filter(|c| Some(c.provider) == highest);
        let (first, second) = (top.next(), top.next());
        let Some((&schema_file, None)) = first.map(|first| (first, second)) else {
            return Err(AutomationError::new(
                Code::Conflict,
                format!("DB table path is duplicated in the winning pack: {normalized}"),
            ));
        };
        let checked = store
            .table(schema_file)
            .and_then(|table| filter_table_rows(&table.version.fields, &[], filters));
        if let Err(error) = checked {
            if error.code == Code::Unsupported || is_fatal(&error) {
                return Err(error);
            }
            return Err(AutomationError::with(
                Code::InvalidArgument,
                error.message,
                object!("filePath" => &normalized),
            ));
        }
        let rows = self.session.exact_rows(&normalized)?;
        let mut matches = Vec::new();
        if let Some(first) = rows.first() {
            let found = filter_table_rows(&first.data.version.fields, &first.data.rows, filters)?;
            matches = found.into_iter().map(|at| rows[at].clone()).collect();
        }
        if matches.is_empty() {
            self.fail(
                "DB_ROOT_NOT_FOUND",
                format!("No effective row matches the selector in {normalized}"),
                Some(&normalized),
            );
        }
        for row in matches {
            self.add_row_root(row);
        }
        Ok(())
    }

    /// The node of a row, without its coverage.
    pub(super) fn row_node(&self, row: &RowRef, coverage: Option<&'static str>) -> Node {
        let store = self.session.store;
        let id = row.id(store);
        let path = store.entry_name(row.file).to_string();
        let mut value = object!(
            "id" => &id,
            "path" => &path,
            "type" => "db-row",
            "status" => "found",
        );
        if let Some(coverage) = coverage {
            value.set("coverage", coverage);
        }
        value.set("provider", store.pack_path(row.file));
        value.set("providerKind", store.kind(row.file));
        value.set("rowIndex", row.row_index);
        value.set("table", &*row.logical);
        let mut node = Node::new(id, path, Value::Null);
        node.value = value;
        node.found = true;
        node.table = Some(row.logical.to_string());
        node.coverage = coverage.unwrap_or("");
        node
    }

    pub fn add_row_root(&mut self, row: RowRef) {
        let mut node = self.row_node(&row, Some("pending"));
        let keys = row.keys();
        if !keys.is_empty() {
            node.value.set("key", Value::Obj(keys));
        }
        let id = node.id.clone();
        self.add_node(node);
        if self.has(&id) {
            self.rows.insert(id.clone(), row.clone());
            self.roots.push(id.clone());
            self.enqueue(Item::Db(row), &id, 0);
        }
    }

    /// An edge to a row found through a column of another, and the row's place in the queue.
    pub(super) fn link_row(
        &mut self,
        source: &str,
        target: &RowRef,
        relationship: &'static str,
        source_field: &str,
        target_field: Option<&'static str>,
        depth: usize,
    ) {
        let mut node = self.row_node(target, None);
        node.value.set("key", Value::Obj(target.keys()));
        let id = node.id.clone();
        self.add_node(node);
        let mut details = Details {
            source_field: Some(source_field.to_string()),
            ..Default::default()
        };
        if let Some(field) = target_field {
            details.rest.push(("targetField", field.into()));
        }
        self.add_edge(source, &id, relationship, details, None, "found");
        if self.has(&id) {
            self.rows.insert(id.clone(), target.clone());
            self.enqueue(Item::Db(target.clone()), &id, depth + 1);
        }
    }

    /// The paths a cell of a filename column names.
    pub(super) fn filename_paths(&self, patterns: &[String], value: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut add = |path: String, found: &mut Vec<String>| {
            if seen.insert(path.clone()) {
                found.push(path);
            }
        };
        let store = self.session.store;
        for pattern in patterns {
            if self.hit_limit {
                break;
            }
            if pattern.contains('*') {
                let substituted = substitute(pattern, value);
                let prefix = substituted.split('*').next().unwrap_or_default();
                if prefix.is_empty() {
                    continue;
                }
                let prefix = pack_file_path_key(prefix);
                let assets: Vec<(&str, &[Candidate])> = store.env.assets.iter().collect();
                let names: Vec<&str> = assets
                    .par_iter()
                    .filter_map(|(key, candidates)| {
                        let name = store.entry_name(*candidates.first()?);
                        key.starts_with(&prefix).then_some(name)
                    })
                    .collect();
                for name in names {
                    add(name.to_string(), &mut found);
                }
            } else {
                let exact = pattern.replace('%', value);
                if !exact.is_empty() {
                    add(normalize_pack_file_path(&exact), &mut found);
                }
            }
        }
        found
    }

    pub(super) fn process_row(&mut self, id: &str, row: &RowRef, depth: usize) -> Result<()> {
        if let Some(node) = self.node_mut(id) {
            node.set_coverage("supportedFields");
        }
        let store = self.session.store;
        let name = store.entry_name(row.file);
        let data = row.data.clone();
        for (column, field) in data.version.fields.iter().enumerate() {
            if self.hit_limit {
                break;
            }
            let value = &row.cells()[column];
            let text = match value {
                Value::Str(_) | Value::Utf16(_) => Some(js_text(value)),
                _ => None,
            };
            if *value == Value::Null || text.as_ref().is_some_and(|t| t.trim().is_empty()) {
                continue;
            }
            let extra = data.extra.fields.get(column);
            if &*row.logical == "db\\battlefield_engines_tables" && field.name == "model" {
                if let Some(model) = text.as_ref().filter(|model| {
                    matches!(
                        path_extension(&normalize_pack_file_path(model)).as_str(),
                        "rigid_model_v2" | "wsmodel" | "variantmeshdefinition"
                    )
                }) {
                    let details = Details {
                        source_field: Some(field.name.clone()),
                        ..Default::default()
                    };
                    self.add_asset_reference(id, model, "db-filename", details, depth + 1)?;
                    continue;
                }
            }
            if let Some(reference) = field.is_reference.as_ref().filter(|r| !r.is_empty()) {
                if reference.len() < 2 || reference[1].is_empty() {
                    self.fail(
                        "UNSUPPORTED_DB_REFERENCE_SCHEMA",
                        format!("Reference field {} has no target-field mapping", field.name),
                        Some(name),
                    );
                    continue;
                }
                let target_table = format!("{}_tables", reference[0]).to_lowercase();
                let logical = canonical_table(&format!(
                    "db\\{}",
                    target_table.strip_prefix("db\\").unwrap_or(&target_table)
                ));
                let target_field = &reference[1];
                let candidates = self.session.table(&logical)?.strict(target_field, value);
                if let [target] = candidates.as_slice() {
                    self.link_row(id, target, "db-reference", &field.name, None, depth);
                } else {
                    let (kind, status, what) = match candidates.is_empty() {
                        false => ("AMBIGUOUS_DB_REFERENCE", "ambiguous", "Multiple rows match"),
                        true => ("MISSING_DB_REFERENCE", "missing", "No row matches"),
                    };
                    let target = format!(
                        "dbrow:{status}::{logical}::{target_field}::{}",
                        value.to_json()
                    );
                    let mut node = object!(
                        "id" => &target,
                        "path" => &logical,
                        "table" => &logical,
                        "type" => "db-row",
                        "status" => status,
                    );
                    if !candidates.is_empty() {
                        let rows = candidates.iter().map(|row| {
                            object!(
                                "packPath" => store.pack_path(row.file),
                                "entryPath" => store.entry_name(row.file),
                            )
                        });
                        node.set("candidates", rows.collect::<Vec<_>>());
                    }
                    let mut node_record = Node::new(target.clone(), logical.clone(), node);
                    node_record.table = Some(logical.clone());
                    self.add_node(node_record);
                    let details = Details {
                        source_field: Some(field.name.clone()),
                        ..Default::default()
                    };
                    self.add_edge(id, &target, "db-reference", details, None, status);
                    self.fail(
                        kind,
                        format!("{what} {logical}.{target_field}={}", js_text(value)),
                        Some(name),
                    );
                }
            }

            let Some(text) = text else { continue };
            let relative = extra.and_then(|e| e.filename_relative_path.as_deref());
            let is_filename = extra.is_some_and(|e| e.is_filename);
            let patterns = relative_patterns(relative);
            let direct = is_filename
                && patterns.is_empty()
                && !path_extension(&normalize_pack_file_path(&text)).is_empty();
            if is_filename && patterns.is_empty() && !direct {
                self.fail(
                    "UNSUPPORTED_FILENAME_MAPPING",
                    format!("Filename field {} has no packed path mapping", field.name),
                    Some(name),
                );
                continue;
            }
            if patterns.is_empty() && !direct {
                continue;
            }
            let matched = match patterns.is_empty() {
                true => vec![normalize_pack_file_path(&text)],
                false => self.filename_paths(&patterns, &text),
            };
            if matched.is_empty() {
                self.fail(
                    "MISSING_FILENAME_REFERENCE",
                    format!("No packed asset matches {}={text}", field.name),
                    Some(name),
                );
            }
            for path in matched {
                if self.hit_limit {
                    break;
                }
                let details = Details {
                    source_field: Some(field.name.clone()),
                    ..Default::default()
                };
                self.add_asset_reference(id, &path, "db-filename", details, depth + 1)?;
            }
        }
        if &*row.logical == "db\\warscape_animated_tables" {
            let key = row.get("key").clone();
            let empty = js_text(&key).trim().is_empty();
            if !empty {
                let lods = self
                    .session
                    .table("db\\warscape_animated_lod_tables")?
                    .strict("animated", &key);
                if lods.is_empty() {
                    self.fail(
                        "MISSING_ANIMATED_LOD",
                        format!(
                            "No warscape_animated_lod row references warscape_animated.key={}",
                            js_text(&key)
                        ),
                        Some(name),
                    );
                }
                for target in lods {
                    self.link_row(id, &target, "animated-lod", "key", Some("animated"), depth);
                }
            }
        }
        Ok(())
    }
}
