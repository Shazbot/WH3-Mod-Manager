//! `collectUnitVisualRoots` of `visualRoots.ts`: the assets each unit is drawn with, without the reports about it. The
//! GUI's visuals catalog, which the Node tools use as a shortcut when it exists, is not read.
use std::collections::{HashMap, HashSet};

use super::rows::{RowRef, Session};
use super::variant_mesh_definition_path;
use crate::context::Progress;
use crate::error::Result;
use crate::policy::pack_file_path_key;
use crate::value::Value;

/// `UnitVisualRoot`.
#[derive(Debug, Clone)]
pub struct UnitRoot {
    pub path: String,
    pub unit_key: String,
    pub land_unit_key: String,
    pub localized_name: Value,
    pub loc_key: String,
    pub root_kind: &'static str,
    pub reason: String,
    pub scope_source: &'static str,
    pub unscoped: bool,
    pub factions: Value,
    pub custom_battle_permissions: Value,
    pub campaign_rules: Value,
    pub character_art_candidates: Value,
    pub evidence: Value,
}

impl UnitRoot {
    /// What two matches of the same root agree on.
    pub fn identity(&self) -> Value {
        Value::Arr(vec![
            Value::from(&self.path),
            Value::from(&self.unit_key),
            Value::from(&self.land_unit_key),
            Value::from(self.root_kind),
            Value::from(&self.reason),
        ])
    }

    pub fn discovered(
        path: String,
        unit_key: &str,
        land_unit_key: &str,
        root_kind: &'static str,
        reason: &str,
    ) -> Self {
        Self {
            path,
            unit_key: unit_key.to_string(),
            land_unit_key: land_unit_key.to_string(),
            localized_name: Value::Undefined,
            loc_key: format!("land_units_onscreen_name_{land_unit_key}"),
            root_kind,
            reason: reason.to_string(),
            scope_source: "visualFallback",
            unscoped: false,
            factions: Value::Arr(Vec::new()),
            custom_battle_permissions: Value::Arr(Vec::new()),
            campaign_rules: Value::Arr(Vec::new()),
            character_art_candidates: Value::Arr(Vec::new()),
            evidence: Value::Arr(Vec::new()),
        }
    }
}

const ROOT_TABLES: [&str; 15] = [
    "main_units",
    "land_units",
    "unit_variants",
    "variants",
    "mounts",
    "battlefield_engines",
    "warscape_animated",
    "warscape_animated_lod",
    "land_units_to_extra_engines",
    "units_custom_battle_permissions",
    "agent_subtypes",
    "agent_subtype_subculture_overrides",
    "campaign_character_art_sets",
    "campaign_character_arts",
    "agent_uniforms",
];

/// `/\.(?:rigid_model_v2|wsmodel|variantmeshdefinition)$/i`
pub fn is_model_path(value: &str) -> bool {
    let lower = value.to_lowercase();
    [".rigid_model_v2", ".wsmodel", ".variantmeshdefinition"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

pub struct RootScan {
    pub roots: Vec<UnitRoot>,
    pub total_units: usize,
    pub selected_units: usize,
    pub scanned_units: usize,
}

struct Tables {
    by_name: HashMap<&'static str, std::rc::Rc<super::rows::Table>>,
}

impl Tables {
    fn rows(&self, table: &str, field: &str, key: &str) -> Vec<RowRef> {
        let Some(table) = self.by_name.get(table) else {
            return Vec::new();
        };
        table
            .folded(field, key)
            .into_iter()
            .map(|at| table.rows[at].clone())
            .collect()
    }

    fn first(&self, table: &str, field: &str, key: &str) -> Option<RowRef> {
        let table = self.by_name.get(table)?;
        let at = *table.folded(field, key).first()?;
        Some(table.rows[at].clone())
    }
}

struct Scan<'t> {
    tables: &'t Tables,
    roots: Vec<UnitRoot>,
    seen: HashSet<String>,
    unit: String,
    land: String,
}

impl Scan<'_> {
    fn add(&mut self, path: &str, kind: &'static str, reason: &str) {
        if path.is_empty() || path == "." {
            return;
        }
        let key = [
            &self.unit,
            &self.land,
            &pack_file_path_key(path),
            kind,
            reason,
        ]
        .join("\0");
        if !self.seen.insert(key) {
            return;
        }
        self.roots.push(UnitRoot::discovered(
            path.to_string(),
            &self.unit,
            &self.land,
            kind,
            reason,
        ));
    }

    fn variant(&mut self, session: &mut Session, key: &str, kind: &'static str, reason: &str) {
        if key.is_empty() || key == "." {
            return;
        }
        let filename = self
            .tables
            .first("variants", "variant_name", key)
            .map_or_else(String::new, |row| row.text("variant_filename"));
        if filename.is_empty() {
            missing(session, format!("Variant {key} was not resolved"));
            return;
        }
        self.add(&variant_mesh_definition_path(&filename), kind, reason);
    }

    fn engine(&mut self, session: &mut Session, key: &str, kind: &'static str) {
        if key.is_empty() || key == "." {
            return;
        }
        let Some(row) = self.tables.first("battlefield_engines", "key", key) else {
            missing(session, format!("Engine {key} was not resolved"));
            return;
        };
        let label = match kind {
            "engine" => "land unit engine",
            _ => "extra engine",
        };
        self.variant(
            session,
            &row.text("variant"),
            kind,
            &format!("{label} variant"),
        );
        let model = row.text("model");
        if model.is_empty() || model == "." {
            return;
        }
        if is_model_path(&model) {
            self.add(&model, kind, &format!("{label} model"));
            return;
        }
        let lods = self
            .tables
            .first("warscape_animated", "key", &model)
            .map_or_else(Vec::new, |animated| {
                self.tables
                    .rows("warscape_animated_lod", "animated", &animated.text("key"))
            });
        if lods.is_empty() {
            missing(
                session,
                format!("Engine {key} model {model} was not resolved"),
            );
        }
        for lod in lods {
            self.add(&lod.text("filename"), kind, &format!("{label} LOD"));
        }
    }
}

fn missing(session: &mut Session, message: String) {
    session.complete = false;
    session.warn("UNRESOLVED_UNIT_VISUAL", message, None);
}

/// Strings once each, in the order they were first seen.
fn distinct(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

pub fn collect(session: &mut Session, unit_keys: Option<&HashSet<String>>) -> Result<RootScan> {
    let logical: Vec<String> = ROOT_TABLES
        .iter()
        .map(|table| format!("db\\{table}_tables"))
        .collect();
    session.prefetch(&logical);
    let mut tables = Tables {
        by_name: HashMap::new(),
    };
    for (table, logical) in ROOT_TABLES.into_iter().zip(&logical) {
        session.check()?;
        tables.by_name.insert(table, session.table(logical)?);
        if matches!(table, "main_units" | "land_units" | "unit_variants")
            && session.store.env.db_files.get(logical).is_empty()
        {
            session.complete = false;
            session.warn(
                "UNIT_VISUAL_JOIN_TABLE_MISSING",
                format!("Unit visual roots need {logical}"),
                Some(logical),
            );
        }
    }
    let main_units = tables.by_name["main_units"].clone();
    let total = main_units.rows.len();
    let context = session.store.context;
    let report = |completed: usize, message: String| {
        if let Some(progress) = &context.progress {
            progress(&Progress {
                stage: "roots".into(),
                completed: Some(completed as u64),
                total: Some(total as u64),
                units: Some(completed as u64),
                message: Some(message),
                ..Default::default()
            });
        }
    };
    report(0, "Scanning unit visual roots".to_string());
    let mut scan = Scan {
        tables: &tables,
        roots: Vec::new(),
        seen: HashSet::new(),
        unit: String::new(),
        land: String::new(),
    };
    let (mut scanned, mut selected) = (0, 0);
    for main in &main_units.rows {
        session.check()?;
        scanned += 1;
        if scanned & 255 == 0 || scanned == total {
            report(scanned, format!("Scanned {scanned} of {total} units"));
        }
        scan.unit = main.text("unit");
        scan.land = main.text("land_unit");
        if unit_keys.is_some_and(|keys| {
            !keys.contains(&scan.unit.to_lowercase()) && !keys.contains(&scan.land.to_lowercase())
        }) {
            continue;
        }
        selected += 1;
        let (unit, land_key) = (scan.unit.clone(), scan.land.clone());
        let land = tables.first("land_units", "key", &land_key);
        if land.is_none() {
            missing(session, format!("Land unit {land_key} was not resolved"));
        }
        let of_land = |field: &str| {
            land.as_ref()
                .map_or_else(String::new, |row| row.text(field))
        };
        for row in tables.rows("unit_variants", "unit", &land_key) {
            scan.variant(session, &row.text("variant"), "variant", "unit variant");
        }
        let mount_key = of_land("mount");
        if !mount_key.is_empty() && mount_key != "." {
            match tables.first("mounts", "key", &mount_key) {
                Some(mount) => {
                    scan.variant(session, &mount.text("variant"), "mount", "land unit mount")
                }
                None => missing(session, format!("Mount {mount_key} was not resolved")),
            }
        }
        scan.engine(session, &of_land("engine"), "engine");
        for row in tables.rows("land_units_to_extra_engines", "land_unit", &land_key) {
            scan.engine(session, &row.text("battle_engine"), "extraEngine");
        }
        let subtypes = tables
            .rows("agent_subtypes", "associated_unit_override", &unit)
            .into_iter()
            .map(|row| row.text("key"))
            .chain(
                tables
                    .rows(
                        "agent_subtype_subculture_overrides",
                        "associated_unit_override",
                        &unit,
                    )
                    .into_iter()
                    .map(|row| row.text("subtype")),
            )
            .filter(|key| !key.is_empty());
        let arts: Vec<RowRef> = distinct(subtypes)
            .iter()
            .flat_map(|key| tables.rows("campaign_character_art_sets", "agent_subtype", key))
            .flat_map(|set| {
                tables.rows(
                    "campaign_character_arts",
                    "art_set_id",
                    &set.text("art_set_id"),
                )
            })
            .collect();
        let uniforms = tables
            .rows("units_custom_battle_permissions", "unit", &unit)
            .into_iter()
            .map(|row| row.text("general_uniform"))
            .chain(arts.iter().flat_map(|row| {
                ["uniform", "sea_uniform", "navy_uniform"].map(|field| row.text(field))
            }))
            .filter(|key| !key.is_empty() && key != ".");
        for key in distinct(uniforms) {
            let Some(uniform) = tables.first("agent_uniforms", "uniform_name", &key) else {
                missing(session, format!("Agent uniform {key} was not resolved"));
                continue;
            };
            let battle = uniform.text("battle_filename");
            let variant = match battle.is_empty() || battle == "." {
                true => uniform.text("filename"),
                false => battle,
            };
            scan.variant(
                session,
                &variant,
                "characterUniform",
                "character uniform candidate",
            );
        }
    }
    Ok(RootScan {
        roots: scan.roots,
        total_units: total,
        selected_units: selected,
        scanned_units: scanned,
    })
}
