//! The save-path reads (`saveTechnologyPack` / `saveTechnologyChanges`): row records and small lookups out of the
//! model, as the TypeScript `cachedTechnologyData` maps gave them.
use super::extract::{field, opt_string, Record, Tech, UiGroupRow};
use crate::effects::GetLoc;
use crate::skills::JsObject;
use crate::visuals::resolve_text_replacements;
use serde::Serialize;
use std::collections::HashSet;

/// A row record as a JSON object in schema order.
pub type RecordObject = JsObject<String>;

fn object(record: &Record) -> RecordObject {
    JsObject(record.clone())
}

/// `{effectKey, value?}` of `technologyToEffects`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechEffectRefOut {
    pub effect_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Only the fields of the asked kind are present.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechQueryResult {
    /// `setRows` / `nodeRows` / `linkRows` / `technologyRows`: the rows asked for (all when no keys), by key, in the
    /// order the tables gave them. A key that does not exist is left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<JsObject<RecordObject>>,
    /// `effectRows`: technology key to effect key to the `technology_effects_junction` row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_rows: Option<JsObject<JsObject<RecordObject>>>,
    /// `effectScopes`: effect key to the first scope any junction row gave it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_scopes: Option<JsObject<String>>,
    /// `technologyToEffects`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technology_to_effects: Option<JsObject<Vec<TechEffectRefOut>>>,
    /// `uiTabToNodes`: the whole map.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_tab_to_nodes: Option<JsObject<Vec<String>>>,
    /// `uiGroups`: the groups asked for (all when no keys).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_groups: Option<JsObject<UiGroupRow>>,
    /// `usedUniqueIndexes`: every non-empty `unique_index` of the technology rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unique_indexes: Option<Vec<String>>,
    /// `locs`: key to the text, `{{tr:}}` resolved (`resolveTechnologyLoc`); keys without a text are left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locs: Option<JsObject<String>>,
    /// `rawLocs`: key to the text as the loc chain holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_locs: Option<JsObject<String>>,
}

/// Rows of one table by key: the keys asked for that exist, or all of them.
fn pick_rows<'a>(
    all: impl Iterator<Item = (&'a String, &'a Record)>,
    keys: Option<&[String]>,
) -> JsObject<RecordObject> {
    match keys {
        None => JsObject(all.map(|(k, r)| (k.clone(), object(r))).collect()),
        Some(keys) => {
            let wanted: HashSet<&str> = keys.iter().map(String::as_str).collect();
            JsObject(all.filter(|(k, _)| wanted.contains(k.as_str())).map(|(k, r)| (k.clone(), object(r))).collect())
        }
    }
}

/// Runs one query. `Err` is an unknown kind.
pub fn run(tech: &Tech, get: GetLoc<'_>, kind: &str, keys: Option<&[String]>) -> Result<TechQueryResult, String> {
    let mut out = TechQueryResult::default();
    let wanted = |key: &str| keys.is_none_or(|k| k.iter().any(|x| x == key));
    match kind {
        "setRows" => out.rows = Some(pick_rows(tech.raw.sets.iter(), keys)),
        "nodeRows" => out.rows = Some(pick_rows(tech.raw.nodes.iter(), keys)),
        "linkRows" => out.rows = Some(pick_rows(tech.raw.links.iter(), keys)),
        "technologyRows" => out.rows = Some(pick_rows(tech.raw.technologies.iter(), keys)),
        "effectRows" => {
            out.effect_rows = Some(JsObject(
                tech.raw
                    .tech_effects
                    .iter()
                    .filter(|(t, _)| wanted(t))
                    .map(|(t, effects)| (t.clone(), JsObject(effects.iter().map(|(e, r)| (e.clone(), object(r))).collect())))
                    .collect(),
            ))
        }
        "effectScopes" => {
            out.effect_scopes =
                Some(JsObject(tech.raw.effect_scopes.iter().filter(|(e, _)| wanted(e)).map(|(e, s)| (e.clone(), s.clone())).collect()))
        }
        "technologyToEffects" => {
            let mut list: Vec<(String, Vec<TechEffectRefOut>)> = Vec::new();
            for (technology, effects) in tech.raw.tech_effects.iter().filter(|(t, _)| wanted(t)) {
                let refs = effects
                    .iter()
                    .map(|(effect, rec)| TechEffectRefOut { effect_key: effect.clone(), value: opt_string(field(rec, "value")) })
                    .collect();
                list.push((technology.clone(), refs));
            }
            out.technology_to_effects = Some(JsObject(list));
        }
        "uiTabToNodes" => {
            out.ui_tab_to_nodes = Some(JsObject(tech.raw.ui_tab_to_nodes.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
        }
        "uiGroups" => {
            out.ui_groups =
                Some(JsObject(tech.raw.ui_groups.iter().filter(|(k, _)| wanted(k)).map(|(k, g)| (k.clone(), g.clone())).collect()))
        }
        "usedUniqueIndexes" => {
            let mut seen = HashSet::new();
            let mut list = Vec::new();
            for record in tech.raw.technologies.values() {
                let index = field(record, "unique_index").unwrap_or("").trim().to_string();
                if !index.is_empty() && seen.insert(index.clone()) {
                    list.push(index);
                }
            }
            out.unique_indexes = Some(list);
        }
        "locs" => {
            let list = keys
                .unwrap_or(&[])
                .iter()
                .filter_map(|key| {
                    let localized = get(key)?;
                    let resolved = match resolve_text_replacements(Some(&localized), get) {
                        Some(r) if !r.is_empty() => r,
                        _ => localized,
                    };
                    Some((key.clone(), resolved))
                })
                .collect();
            out.locs = Some(JsObject(list));
        }
        "rawLocs" => {
            out.raw_locs = Some(JsObject(keys.unwrap_or(&[]).iter().filter_map(|key| Some((key.clone(), get(key)?))).collect()));
        }
        other => return Err(format!("Unknown tech query {other}")),
    }
    Ok(out)
}
