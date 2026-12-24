//! Lookups over the loaded tables, and what one row resolves to.
use std::collections::HashMap;
use std::rc::Rc;

use super::*;

pub(super) struct Joins {
    pub(super) tables: HashMap<&'static str, Rc<Table>>,
    pub(super) locs: Localization,
}

impl Joins {
    pub(super) fn positions(&self, table: &str, field: &str, value: &str) -> Vec<usize> {
        self.tables[table].folded(field, value)
    }

    pub(super) fn rows(&self, table: &str, positions: &[usize]) -> Vec<RowRef> {
        let table = &self.tables[table];
        positions.iter().map(|&at| table.rows[at].clone()).collect()
    }

    pub(super) fn filter(&self, table: &str, field: &str, value: &str) -> Vec<RowRef> {
        self.rows(table, &self.positions(table, field, value))
    }

    pub(super) fn find(&self, table: &str, field: &str, value: &str) -> Option<RowRef> {
        let at = *self.positions(table, field, value).first()?;
        Some(self.tables[table].rows[at].clone())
    }

    /// The rows matching any of the selectors, in table order.
    pub(super) fn matching<'v>(
        &self,
        table: &str,
        selectors: impl IntoIterator<Item = (&'v str, &'v str)>,
    ) -> Vec<RowRef> {
        let mut positions: Vec<usize> = selectors
            .into_iter()
            .flat_map(|(field, value)| self.positions(table, field, value))
            .collect();
        positions.sort_unstable();
        positions.dedup();
        self.rows(table, &positions)
    }
}

pub(super) fn text(row: &Option<RowRef>, field: &str) -> String {
    row.as_ref().map_or_else(String::new, |row| row.text(field))
}

pub(super) fn optional(value: Option<String>) -> Value {
    value.map_or(Value::Undefined, Value::from)
}

pub(super) struct Resolver<'j, 'b, 's, 'a> {
    pub(super) joins: &'j Joins,
    pub(super) session: &'b Session<'s, 'a>,
}

impl Resolver<'_, '_, '_, '_> {
    pub(super) fn evidence(&self, row: &RowRef) -> Value {
        row.evidence(self.session.store)
    }

    pub(super) fn evidence_list(&self, rows: &[RowRef]) -> Value {
        bounded(rows.iter().map(|row| self.evidence(row)).collect())
    }

    pub(super) fn resolve(&self, path: &str, allow_fallback: bool) -> Result<Resolution> {
        resolve_asset(&self.session.store.env, path, allow_fallback)
    }

    pub(super) fn pack_path(&self, resolved: &Resolution) -> Option<&str> {
        resolved
            .winner()
            .map(|winner| self.session.store.pack_path(winner))
    }

    pub(super) fn variant_path(&self, name: &str) -> Result<(Option<RowRef>, String)> {
        let variant = self.joins.find("variants", "variant_name", name);
        let raw = text(&variant, "variant_filename");
        let path = match raw.is_empty() {
            true => String::new(),
            false => variant_mesh_definition_path(&raw),
        };
        if !path.is_empty() {
            normalize_internal_pack_path(&path)?;
        }
        Ok((variant, path))
    }

    pub(super) fn variant(&self, name: &str) -> Result<Value> {
        let (row, path) = self.variant_path(name)?;
        let resolved = match path.is_empty() {
            true => None,
            false => Some(self.resolve(&path, true)?),
        };
        let status = resolved
            .as_ref()
            .map_or("missingVariant", |r| status_name(r.status));
        let mut value = object!("variantName" => name, "path" => &path, "status" => status);
        if let Some(pack) = resolved.as_ref().and_then(|r| self.pack_path(r)) {
            value.set("packPath", pack);
        }
        if let Some(row) = row {
            value.set("evidence", self.evidence(&row));
        }
        Ok(value)
    }

    pub(super) fn engine_model(&self, engine: &Option<RowRef>) -> Result<Value> {
        let raw = text(engine, "model");
        let Some(engine) = engine.as_ref().filter(|_| !raw.is_empty() && raw != ".") else {
            return Ok(Value::Null);
        };
        if is_model_path(&raw) {
            let resolved = self.resolve(&raw, false)?;
            let lower = raw.to_lowercase();
            let load_mode = if lower.ends_with(".rigid_model_v2") {
                "direct"
            } else if lower.ends_with(".wsmodel") {
                "wsmodel"
            } else {
                "assetReference"
            };
            let mut value = object!(
                "loadMode" => load_mode,
                "sourceField" => "model",
                "value" => &raw,
                "path" => &resolved.path,
                "status" => status_name(resolved.status),
            );
            if let Some(pack) = self.pack_path(&resolved) {
                value.set("packPath", pack);
            }
            let store = self.session.store;
            let shadowed: Vec<Value> = resolved
                .shadowed()
                .map(|&c| {
                    object!("packPath" => store.pack_path(c), "filePath" => store.entry_name(c))
                })
                .collect();
            if !shadowed.is_empty() {
                value.set("shadowed", shadowed);
            }
            value.set("evidence", self.evidence(engine));
            return Ok(value);
        }
        let mut value = object!(
            "loadMode" => "battlefieldEngineModel",
            "sourceField" => "model",
            "value" => &raw,
        );
        let Some(animated) = self.joins.find("warscape_animated", "key", &raw) else {
            value.set("status", "missingAnimatedRow");
            value.set("evidence", self.evidence(engine));
            return Ok(value);
        };
        let mut lods = Vec::new();
        let mut all_found = true;
        for lod in self
            .joins
            .filter("warscape_animated_lod", "animated", &animated.text("key"))
        {
            let model_path = lod.text("filename");
            let resolved = match model_path.is_empty() {
                true => None,
                false => Some(self.resolve(&model_path, false)?),
            };
            let status = resolved
                .as_ref()
                .map_or("missingFilename", |r| status_name(r.status));
            all_found &= status == "found";
            let mut item = object!(
                "range" => lod.get("range").clone(),
                "modelPath" => resolved.as_ref().map_or(&model_path, |r| &r.path),
                "status" => status,
            );
            if let Some(pack) = resolved.as_ref().and_then(|r| self.pack_path(r)) {
                item.set("packPath", pack);
            }
            item.set("evidence", self.evidence(&lod));
            lods.push(item);
        }
        let status = match (lods.is_empty(), all_found) {
            (false, true) => "found",
            (false, false) => "incomplete",
            (true, _) => "missingLodRows",
        };
        value.set("status", status);
        value.set("evidence", self.evidence(engine));
        value.set("animated", self.evidence(&animated));
        value.set("lods", lods);
        Ok(value)
    }

    pub(super) fn faction(&self, key: &str) -> Value {
        let faction = self.joins.find("factions", "key", key);
        let subculture = text(&faction, "subculture");
        let culture = text(
            &self
                .joins
                .find("cultures_subcultures", "subculture", &subculture),
            "culture",
        );
        let name = |key: String| optional(self.joins.locs.text(&key));
        let mut value = object!(
            "key" => key,
            "name" => name(format!("factions_screen_name_{key}")),
            "subculture" => &subculture,
            "subcultureName" => name(format!("cultures_subcultures_name_{subculture}")),
            "culture" => &culture,
            "cultureName" => name(format!("cultures_name_{culture}")),
        );
        match faction {
            Some(row) => value.set("evidence", self.evidence(&row)),
            None => value.set("missing", true),
        }
        value
    }

    pub(super) fn localization_evidence(&self, key: &str) -> Option<Value> {
        self.joins.locs.get(self.session, key).map(|entry| {
            object!(
                "packPath" => entry.pack_path,
                "filePath" => entry.file_path,
                "rowIndex" => entry.row_index,
                "key" => entry.loc_key,
            )
        })
    }
}

pub(super) fn status_name(status: Status) -> &'static str {
    match status {
        Status::Found => "found",
        Status::Missing => "missing",
        Status::Ambiguous => "ambiguous",
    }
}

pub(super) fn status_of(value: &Value) -> Option<&str> {
    match value.get("status") {
        Some(Value::Str(status)) => Some(status),
        _ => None,
    }
}

pub(super) fn issue(code: &str, message: String) -> Value {
    object!("code" => code, "message" => message)
}

pub(super) fn with(mut value: Value, key: &str, item: Value) -> Value {
    value.set(key, item);
    value
}
