//! The visual roots of a unit item, each with the rows that lead to it.
use std::collections::HashMap;

use super::*;

pub(super) const UNDEFINED: &Value = &Value::Undefined;

pub(super) fn member<'v>(value: &'v Value, key: &str) -> &'v Value {
    value.get(key).unwrap_or(UNDEFINED)
}

pub(super) fn items_of(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => &[],
    }
}

pub(super) fn string<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    match value.get(key) {
        Some(Value::Str(text)) => Some(text),
        _ => None,
    }
}

pub(super) fn found_path<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    string(value, key).filter(|path| !path.is_empty() && string(value, "status") == Some("found"))
}

#[derive(Default)]
pub(super) struct Roots {
    pub(super) roots: Vec<String>,
    pub(super) contexts: HashMap<String, Vec<Value>>,
}

impl Roots {
    pub(super) fn add(&mut self, path: &str, context: Value) {
        self.roots.push(path.to_string());
        self.contexts
            .entry(pack_file_path_key(path))
            .or_default()
            .push(context);
    }
}

/// A visual root of a unit, with the rows that lead to it.
pub(super) struct UnitLinks<'v> {
    unit_key: &'v str,
    main: &'v Value,
    land: &'v Value,
}

impl UnitLinks<'_> {
    pub(super) fn add(
        &self,
        roots: &mut Roots,
        path: &str,
        (source, field): (&str, &str),
        evidence: &Value,
        extra: Value,
    ) {
        let context = object!(
            "kind" => "unit",
            "rootPath" => path,
            "unitKey" => self.unit_key,
            "evidence" => object!(
                "mainUnit" => self.main.clone(),
                "landUnit" => self.land.clone(),
                "visualSource" => evidence.clone(),
                "targetEvidence" => extra.clone(),
            ),
            "links" => vec![
                object!("source" => source, "sourceField" => field, "evidence" => evidence.clone()),
                object!("targetField" => "key", "evidence" => extra),
            ],
        );
        roots.add(path, context);
    }
}

/// The visual roots of one unit item, in the order of the TypeScript.
pub(super) fn add_unit_roots(roots: &mut Roots, unit_key: &str, item: &Value) {
    let links = UnitLinks {
        unit_key,
        main: member(item, "mainUnit"),
        land: member(item, "landUnit"),
    };
    let visuals = member(item, "visuals");
    for variant in items_of(member(member(visuals, "variants"), "items")) {
        if let Some(path) = found_path(variant, "path") {
            let extra = object!(
                "variantName" => member(variant, "variantName").clone(),
                "path" => member(variant, "path").clone(),
                "packPath" => member(variant, "packPath").clone(),
            );
            links.add(
                roots,
                path,
                ("unit_variants", "variant"),
                member(variant, "evidence"),
                extra,
            );
        }
    }
    // `record(null) ?? {}`
    let empty = Value::Obj(Vec::new());
    let object_or_empty = |value: &Value| match value {
        Value::Obj(_) => value.clone(),
        _ => empty.clone(),
    };
    let mount = object_or_empty(member(visuals, "mount"));
    let engine = object_or_empty(member(visuals, "engine"));
    for (row, source) in [(&mount, "mounts"), (&engine, "battlefield_engines")] {
        let variant = member(row, "variant");
        if let Some(path) = found_path(variant, "path") {
            links.add(roots, path, (source, "variant"), row, variant.clone());
        }
    }
    for extra in items_of(member(member(visuals, "extraEngines"), "items")) {
        let model = member(extra, "model");
        for lod in items_of(member(model, "lods")) {
            if let Some(path) = found_path(lod, "modelPath") {
                let target = object!(
                    "engine" => member(extra, "engine").clone(),
                    "animated" => member(model, "animated").clone(),
                    "lod" => lod.clone(),
                );
                links.add(
                    roots,
                    path,
                    ("land_units_to_extra_engines", "battle_engine"),
                    member(extra, "evidence"),
                    target,
                );
            }
        }
        if let Some(path) = found_path(model, "path") {
            links.add(
                roots,
                path,
                ("battlefield_engines", "model"),
                member(extra, "engine"),
                model.clone(),
            );
        }
    }
    let model = object_or_empty(member(&engine, "model"));
    for lod in items_of(member(&model, "lods")) {
        if let Some(path) = found_path(lod, "modelPath") {
            let target =
                object!("animated" => member(&model, "animated").clone(), "lod" => lod.clone());
            links.add(
                roots,
                path,
                ("battlefield_engines", "model"),
                &engine,
                target,
            );
        }
    }
    if let Some(path) = found_path(&model, "path") {
        links.add(
            roots,
            path,
            ("battlefield_engines", "model"),
            &engine,
            model.clone(),
        );
    }
}

/// `/VISUAL|MOUNT|ENGINE|MISSING_LAND_UNIT|NO_MAIN_UNIT/i`
pub(super) fn is_visual_issue(code: &str) -> bool {
    let code = code.to_ascii_uppercase();
    [
        "VISUAL",
        "MOUNT",
        "ENGINE",
        "MISSING_LAND_UNIT",
        "NO_MAIN_UNIT",
    ]
    .iter()
    .any(|part| code.contains(part))
}
