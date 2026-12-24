//! `collectUnitVisualIndex`: the roots of each unit with the rows that lead to them.
use std::collections::HashSet;

use super::*;
use crate::policy::pack_file_path_key;

/// `UnitVisualRecord`: what the asset users of a unit report about it.
pub struct UnitRecord {
    pub unit_key: String,
    pub land_unit_key: String,
    pub localized_name: Value,
    pub loc_key: String,
    pub scope_source: &'static str,
    pub unscoped: bool,
    pub factions: Value,
    pub custom_battle_permissions: Value,
    pub campaign_rules: Value,
    pub character_art_candidates: Value,
    /// The castes of the `main_units` rows among the unit's evidence, lower case; filled for an evidence sink.
    pub castes: Vec<String>,
    /// Where `loc_key` was found; `Undefined` when it was not.
    pub loc_evidence: Value,
}

pub struct VisualIndex {
    pub roots: Vec<UnitRoot>,
    pub units: Vec<UnitRecord>,
    pub missing_tables: Vec<&'static str>,
}

/// `evidenceFrom`: the row evidence objects anywhere below a value.
fn evidence_from(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Arr(items) => items.iter().for_each(|item| evidence_from(item, out)),
        Value::Obj(entries) => {
            let is_row = matches!(value.get("filePath"), Some(Value::Str(_)))
                && matches!(value.get("rowIndex"), Some(Value::Num(_)));
            match is_row {
                true => out.push(value.clone()),
                false => entries
                    .iter()
                    .for_each(|(_, item)| evidence_from(item, out)),
            }
        }
        _ => {}
    }
}

fn flattened(values: &[&Value]) -> Vec<Value> {
    let mut out = Vec::new();
    values
        .iter()
        .for_each(|value| evidence_from(value, &mut out));
    out
}

fn path_of<'v>(value: &'v Value, keys: &[&str]) -> &'v Value {
    keys.iter().fold(value, |value, key| {
        value.get(key).unwrap_or(&Value::Undefined)
    })
}

fn items_of<'v>(value: &'v Value, keys: &[&str]) -> &'v [Value] {
    match path_of(value, keys) {
        Value::Obj(entries) => match entries.iter().find(|(k, _)| k == "items") {
            Some((_, Value::Arr(items))) => items,
            _ => &[],
        },
        Value::Arr(items) => items,
        _ => &[],
    }
}

fn string_of(value: &Value, key: &str) -> String {
    value.get(key).map_or_else(String::new, js_text)
}

/// Given each unit with the row evidence of it and its visuals, which is too large to keep for every unit.
pub type EvidenceSink<'f> = &'f mut dyn FnMut(&UnitRecord, &[Value]);

/// `collectUnitVisualIndex`.
pub fn visual_index(
    session: &mut Session,
    unit_keys: Option<&HashSet<String>>,
    mut sink: Option<EvidenceSink>,
) -> Result<VisualIndex> {
    let resolved = resolve_records(session, None, unit_keys)?;
    let mut seen_missing: HashSet<String> = HashSet::new();
    let mut seen_issues: HashSet<(String, String)> = HashSet::new();
    for existing in &session.diagnostics {
        let code = string_of(existing, "code");
        seen_missing.insert(format!("{code}\0{}", string_of(existing, "path")));
        seen_issues.insert((code, string_of(existing, "message")));
    }
    for table in &resolved.missing_tables {
        let path = format!("db\\{table}_tables");
        let code = "UNIT_VISUAL_JOIN_TABLE_MISSING";
        if seen_missing.insert(format!("{code}\0{path}")) {
            let message = format!("Unit visual joins are incomplete because {path} is unavailable");
            seen_issues.insert((code.to_string(), message.clone()));
            session.warn(code, message, Some(&path));
        }
    }
    for item in &resolved.items {
        for issue in items_of(item, &["optimization", "issues"]) {
            let code = string_of(issue, "code");
            let message = string_of(issue, "message");
            if seen_issues.insert((code.clone(), message.clone())) {
                session.warn(&code, message, None);
            }
        }
    }

    // A sink reads each unit's evidence as it passes; keeping it for every root as well would take gigabytes.
    let slim = sink.is_some();
    let context = session.store.context;
    let total = resolved.items.len();
    let report = |completed: usize, message: String| {
        if let Some(progress) = &context.progress {
            progress(&Progress {
                stage: "hydration".into(),
                completed: Some(completed as u64),
                total: Some(total as u64),
                units: Some(completed as u64),
                message: Some(message),
                ..Default::default()
            });
        }
    };
    report(0, "Hydrating unit evidence".to_string());
    let mut units = Vec::new();
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for (position, item) in resolved.items.iter().enumerate() {
        session.check()?;
        let hydrated = position + 1;
        if hydrated & 255 == 0 || hydrated == total {
            report(hydrated, format!("Hydrated {hydrated} of {total} units"));
        }
        let unit_key = string_of(item, "mainUnitKey");
        let land_unit_key = string_of(item, "landUnitKey");
        let factions = path_of(item, &["roster", "factions"]);
        let permissions = items_of(item, &["roster", "permissions"]);
        let campaign: Vec<&Value> = [
            "buildings",
            "exclusiveFactionPermissions",
            "mercenaryGroups",
            "unitSets",
        ]
        .iter()
        .map(|key| path_of(item, &["campaignRecruitment", key]))
        .collect();
        let art: Vec<&Value> = [
            "subtypes",
            "subcultureOverrides",
            "factionPermissions",
            "artSets",
            "arts",
            "uniforms",
        ]
        .iter()
        .map(|key| path_of(item, &["characters", key]))
        .collect();
        let permission_list = Value::Arr(permissions.to_vec());
        let scope_source = match string_of(path_of(item, &["roster"]), "scopeSource").as_str() {
            "customBattlePermissions" => "customBattlePermissions",
            _ => "visualFallback",
        };
        let unscoped = *path_of(item, &["roster", "unscoped"]) == Value::Bool(true);
        let faction_list = Value::Arr(items_of(item, &["roster", "factions"]).to_vec());
        let localized_name = item
            .get("localizedName")
            .cloned()
            .unwrap_or(Value::Undefined);
        units.push(UnitRecord {
            unit_key: unit_key.clone(),
            land_unit_key: land_unit_key.clone(),
            localized_name: localized_name.clone(),
            loc_key: string_of(item, "locKey"),
            scope_source,
            unscoped,
            factions: faction_list,
            custom_battle_permissions: permission_list.clone(),
            campaign_rules: match slim {
                true => Value::Undefined,
                false => Value::Arr(flattened(&campaign)),
            },
            character_art_candidates: match slim {
                true => Value::Undefined,
                false => Value::Arr(flattened(&art)),
            },
            castes: Vec::new(),
            loc_evidence: item.get("locEvidence").cloned().unwrap_or(Value::Undefined),
        });

        if let (Some(sink), Some(unit)) = (sink.as_mut(), units.last_mut()) {
            let mut evidence = vec![
                path_of(item, &["mainUnit"]),
                path_of(item, &["landUnit"]),
                factions,
                &permission_list,
            ];
            evidence.extend(&campaign);
            evidence.extend(&art);
            evidence.push(path_of(item, &["visuals"]));
            let evidence = flattened(&evidence);
            unit.castes = evidence
                .iter()
                .filter(|record| {
                    matches!(record.get("table"), Some(Value::Str(table))
                        if pack_file_path_key(table).ends_with("main_units_tables"))
                })
                .filter_map(|record| match record.get("row")?.get("caste") {
                    Some(Value::Str(caste)) if !caste.is_empty() => Some(caste.to_lowercase()),
                    _ => None,
                })
                .collect();
            sink(unit, &evidence);
        }

        // The evidence every root of the unit starts with.
        let mut shared = vec![
            path_of(item, &["mainUnit"]),
            path_of(item, &["landUnit"]),
            factions,
            &permission_list,
        ];
        shared.extend(&campaign);
        shared.extend(&art);
        let shared = match slim {
            true => Vec::new(),
            false => flattened(&shared),
        };
        let mut add = |kind: &'static str, reason: &str, visual: &Value| {
            let asset = match (visual.get("path"), visual.get("modelPath")) {
                (Some(Value::Str(path)), _) => path,
                (_, Some(Value::Str(path))) => path,
                _ => return,
            };
            if asset.is_empty() {
                return;
            }
            let identity = [
                &normalize_root_path(asset),
                &unit_key,
                &land_unit_key,
                kind,
                reason,
            ]
            .join("\0");
            if !seen.insert(identity) {
                return;
            }
            let mut root =
                UnitRoot::discovered(asset.clone(), &unit_key, &land_unit_key, kind, reason);
            root.scope_source = scope_source;
            root.unscoped = unscoped;
            if !slim {
                let mut evidence = shared.clone();
                evidence_from(path_of(visual, &["evidence"]), &mut evidence);
                evidence_from(visual, &mut evidence);
                root.localized_name = localized_name.clone();
                root.evidence = Value::Arr(evidence);
            }
            roots.push(root);
        };
        let visuals = path_of(item, &["visuals"]);
        for visual in items_of(visuals, &["variants"]) {
            add("variant", "unit variant", visual);
        }
        add(
            "mount",
            "land unit mount",
            path_of(visuals, &["mount", "variant"]),
        );
        add(
            "engine",
            "land unit engine variant",
            path_of(visuals, &["engine", "variant"]),
        );
        let model = path_of(visuals, &["engine", "model"]);
        add("engine", "land unit engine model", model);
        for lod in items_of(model, &["lods"]) {
            add("engine", "land unit engine LOD", lod);
        }
        for extra in items_of(visuals, &["extraEngines"]) {
            let model = path_of(extra, &["model"]);
            add("extraEngine", "extra engine model", model);
            for lod in items_of(model, &["lods"]) {
                add("extraEngine", "extra engine LOD", lod);
            }
            add(
                "extraEngine",
                "extra engine variant",
                path_of(extra, &["variant"]),
            );
        }
        for uniform in items_of(item, &["characters", "uniforms"]) {
            add(
                "characterUniform",
                "character uniform candidate",
                path_of(uniform, &["battleVariant"]),
            );
        }
    }
    Ok(VisualIndex {
        roots,
        units,
        missing_tables: resolved.missing_tables,
    })
}
