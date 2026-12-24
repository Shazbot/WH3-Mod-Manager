//! The checklist of an affected-units result: the units by what changed for them, their factions, and the changed
//! assets no unit uses.
use std::collections::{HashMap, HashSet};

use whmm_core::collation;

use super::affected::Unit;
use crate::context::Context;
use crate::error::Result;
use crate::object;
use crate::ops::Ordered;
use crate::policy::pack_file_path_key;
use crate::references::rows::js_text;
use crate::references::units::UnitRecord;
use crate::value::Value;

/// A changed internal path with the larger of its two sizes.
pub(super) struct ChangedPath {
    pub key: String,
    pub path: String,
    pub bytes: u64,
    pub status: &'static str,
}

/// What `changedPathCoverage` says about a path.
pub(super) struct Coverage {
    pub key: String,
    pub status: &'static str,
    pub complete: bool,
    pub value: Value,
}

struct Row<'u> {
    key: &'u str,
    bytes: u64,
    /// Path keys and paths of the changed files of the unit.
    files: HashSet<String>,
    brief: Value,
    value: Value,
}

struct Faction {
    key: String,
    name: Option<String>,
    evidence: &'static str,
    units: Ordered<()>,
}

fn source_of(state: &[(&'static str, Value)]) -> &'static str {
    match field(state, "scopeSource") {
        Some(Value::Str(s)) if s == "customBattlePermissions" => "customBattlePermission",
        Some(Value::Str(s)) if s == "visualFallback" => "visualFallback",
        _ => "unknown",
    }
}

fn field<'v>(detail: &'v [(&'static str, Value)], name: &str) -> Option<&'v Value> {
    detail.iter().find(|(key, _)| *key == name).map(|(_, v)| v)
}

/// The factions of a state: key and name.
fn factions_of(detail: &[(&'static str, Value)]) -> Vec<(String, Option<String>)> {
    let Some(Value::Arr(items)) = field(detail, "factions") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|faction| {
            let key = faction.get("key").map_or_else(String::new, js_text);
            let name = match faction.get("name") {
                Some(Value::Str(name)) => Some(name.clone()),
                _ => None,
            };
            (!key.is_empty()).then_some((key, name))
        })
        .collect()
}

fn campaign_path_hint(path: &str) -> bool {
    path.split('\\').any(|segment| {
        ["campaign", "campaign_map", "campaignmap"].contains(&segment.to_lowercase().as_str())
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn checklist(
    context: &Context,
    items: &[&Unit],
    changed: &[ChangedPath],
    asset_keys: &[String],
    coverage: &[Coverage],
    details: &[HashMap<String, &UnitRecord>; 2],
    metadata_complete: bool,
    metadata_diagnostics: Vec<Value>,
    byte_metric: &str,
) -> Result<Value> {
    let mut groups: Ordered<Faction> = Ordered::new();
    let mut unscoped: Ordered<Value> = Ordered::new();
    let mut unknown = Vec::new();
    for unit in items {
        context.cancel.check()?;
        let mut recognized = false;
        let mut any_unscoped = false;
        for state in &unit.states {
            let source = source_of(&state.detail);
            for (key, name) in factions_of(&state.detail) {
                recognized = true;
                let group = groups.entry(&format!("{source}:{key}"), || Faction {
                    key: key.clone(),
                    name,
                    evidence: source,
                    units: Ordered::new(),
                });
                let owner = match unit.unit_key.is_empty() {
                    true => "(land-only)",
                    false => &unit.unit_key,
                };
                group
                    .units
                    .entry(&format!("{owner}/{}", unit.land_unit_key), || ());
            }
            if field(&state.detail, "unscoped") == Some(&Value::Bool(true)) {
                any_unscoped = true;
                let key = Value::strings([&unit.unit_key, &unit.land_unit_key]).to_json();
                unscoped.entry(&format!("{key}{source}"), || {
                    object!(
                        "unitKey" => &unit.unit_key,
                        "landUnitKey" => &unit.land_unit_key,
                        "classification" => source,
                    )
                });
            }
        }
        if !recognized && !any_unscoped {
            unknown.push(object!(
                "unitKey" => &unit.unit_key,
                "landUnitKey" => &unit.land_unit_key,
            ));
        }
    }

    let bytes_of: HashMap<&str, u64> = changed.iter().map(|c| (c.key.as_str(), c.bytes)).collect();
    let mut rows = Vec::with_capacity(items.len());
    for unit in items {
        context.cancel.check()?;
        let mut files: Ordered<(String, u64)> = Ordered::new();
        let mut factions: Ordered<(String, Option<String>)> = Ordered::new();
        let mut mount = false;
        for state in &unit.states {
            if source_of(&state.detail) == "customBattlePermission" {
                for (key, name) in factions_of(&state.detail) {
                    *factions.entry(&key, || (key.clone(), None)) = (key.clone(), name);
                }
            }
            for item in &state.paths {
                let path = match (item.get("path"), item.get("filePath")) {
                    (Some(Value::Str(path)), _) | (_, Some(Value::Str(path))) => path,
                    _ => continue,
                };
                if path.is_empty() {
                    continue;
                }
                let key = pack_file_path_key(path);
                let bytes = bytes_of.get(key.as_str()).copied().unwrap_or(0);
                *files.entry(&key, || (path.clone(), bytes)) = (path.clone(), bytes);
                mount |= matches!(item.get("rootKind"), Some(Value::Str(kind)) if kind == "mount");
            }
        }
        let identity = format!("{}\0{}", unit.unit_key, unit.land_unit_key);
        let caste = details
            .iter()
            .filter_map(|side| side.get(&identity))
            .find_map(|record| record.castes.first());
        let role = match caste {
            _ if mount => "mount",
            Some(caste) if caste.contains("lord") => "lord",
            Some(caste) if caste.contains("hero") => "hero",
            Some(_) => "unit",
            None => "unknown",
        };
        let name = unit
            .states
            .iter()
            .find_map(|state| match field(&state.detail, "localizedName") {
                Some(value @ Value::Str(_)) => Some(value.clone()),
                _ => None,
            })
            .unwrap_or(Value::Null);
        let key: &str = match unit.unit_key.is_empty() {
            true => &unit.land_unit_key,
            false => &unit.unit_key,
        };
        let unit_key = match unit.unit_key.is_empty() {
            true => Value::Null,
            false => Value::from(&unit.unit_key),
        };
        let mut files: Vec<&(String, u64)> = files.values().collect();
        files.sort_by(|a, b| collation::compare(&a.0, &b.0));
        let bytes = files.iter().map(|file| file.1).sum();
        let mut factions: Vec<&(String, Option<String>)> = factions.values().collect();
        factions.sort_by(|a, b| collation::compare(&a.0, &b.0));
        let faction_status = match factions.is_empty() {
            true => "unknown",
            false => "explicit",
        };
        let factions: Vec<Value> = factions
            .into_iter()
            .map(|(key, name)| {
                let mut value = object!("key" => key);
                if let Some(name) = name {
                    value.set("name", name);
                }
                value
            })
            .collect();
        let value = object!(
            "key" => key,
            "unitKey" => unit_key.clone(),
            "landUnitKey" => &unit.land_unit_key,
            "name" => name.clone(),
            "role" => role,
            "customBattleFactions" => factions,
            "factionStatus" => faction_status,
            "changedFiles" => files
                .iter()
                .map(|(path, bytes)| object!("path" => path, "bytes" => *bytes))
                .collect::<Vec<_>>(),
            "changedBytes" => bytes,
        );
        rows.push(Row {
            key,
            bytes,
            files: files.iter().map(|f| pack_file_path_key(&f.0)).collect(),
            brief: object!(
                "key" => key,
                "unitKey" => unit_key,
                "landUnitKey" => &unit.land_unit_key,
                "name" => name,
            ),
            value,
        });
    }
    rows.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| collation::compare(a.key, b.key))
    });

    let mut mapped: HashMap<&str, Vec<&Value>> = HashMap::new();
    for row in &rows {
        for file in &row.files {
            mapped.entry(file).or_default().push(&row.brief);
        }
    }
    let coverage: HashMap<&str, &Coverage> = coverage.iter().map(|c| (c.key.as_str(), c)).collect();
    let asset_keys: HashSet<&str> = asset_keys.iter().map(String::as_str).collect();
    let assets = || {
        changed
            .iter()
            .filter(|c| asset_keys.contains(c.key.as_str()))
    };
    let mut campaign: Vec<(&ChangedPath, Value)> = Vec::new();
    for item in assets().filter(|item| campaign_path_hint(&item.path)) {
        context.cancel.check()?;
        let found = coverage.get(item.key.as_str());
        let status = found.map_or("incomplete", |c| c.status);
        let complete = found.is_some_and(|c| c.complete);
        let units: Vec<Value> = mapped
            .get(item.key.as_str())
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|&brief| brief.clone())
            .collect();
        let reason = if !units.is_empty() {
            "Path suggests campaign use and also maps to battle unit(s); the campaign role still needs review."
        } else if status == "noMatch" && complete {
            "No custom-battle unit visual mapping was found; review campaign-map or other non-battle use."
        } else if status == "matched" {
            "Incoming visual references were found, but no unit mapping was confirmed; review campaign use and source evidence."
        } else {
            "Path suggests campaign use; battle use is unconfirmed because visual coverage is incomplete."
        };
        campaign.push((
            item,
            object!(
                "path" => &item.path,
                "bytes" => item.bytes,
                "classification" => "campaign-review-candidate",
                "campaignOnly" => false,
                "status" => status,
                "complete" => complete,
                "mappedUnits" => units,
                "reason" => reason,
            ),
        ));
    }
    campaign.sort_by(|a, b| {
        b.0.bytes
            .cmp(&a.0.bytes)
            .then_with(|| collation::compare(&a.0.path, &b.0.path))
    });
    let unmapped: Vec<Value> = assets()
        .filter(|item| !mapped.contains_key(item.key.as_str()) && !campaign_path_hint(&item.path))
        .map(|item| {
            object!(
                "path" => &item.path,
                "bytes" => item.bytes,
                "status" => coverage.get(item.key.as_str()).map_or("incomplete", |c| c.status),
            )
        })
        .collect();

    let mut factions: Vec<&Faction> = groups.values().collect();
    factions.sort_by(|a, b| {
        collation::compare(&a.key, &b.key).then_with(|| collation::compare(a.evidence, b.evidence))
    });
    let factions: Vec<Value> = factions
        .into_iter()
        .map(|group| {
            let mut value = object!("key" => &group.key);
            if let Some(name) = &group.name {
                value.set("name", name);
            }
            value.set("evidence", group.evidence);
            value.set(
                "units",
                Value::strings(group.units.iter().map(|(unit, _)| unit)),
            );
            value
        })
        .collect();
    let campaign: Vec<Value> = campaign.into_iter().map(|(_, value)| value).collect();
    let unscoped: Vec<Value> = unscoped.values().cloned().collect();
    let units: Vec<Value> = rows.into_iter().map(|row| row.value).collect();
    Ok(object!(
        "units" => units,
        "campaignReviewAssets" => campaign,
        "unmappedAssets" => unmapped,
        "metadataCoverage" => object!(
            "complete" => metadata_complete,
            "diagnostics" => metadata_diagnostics,
        ),
        "byteMetric" => byte_metric,
        "factions" => factions,
        "unscoped" => unscoped,
        "unknown" => unknown,
    ))
}
