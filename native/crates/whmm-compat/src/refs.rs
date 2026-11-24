//! DB table reference resolution: the Rust twin of `findPackTableReferencesOptimized` and `refSorting`
//! (`src/modCompat/missingDBTableReferences.ts`, removed in S1b-3b) plus the reference maps of `src/schema.ts`.
//!
//! Three steps, like the TypeScript loop: [`collect_pack_refs`] reads the key and reference columns of one pack
//! (parallel per pack), the own keys of every pack are merged, then [`resolve_missing_refs`] reports the references
//! whose value no pack defines.
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use whmm_core::db::{FieldType, Schema};

use crate::collation;
use crate::js::is_object_prototype_member;
use crate::keys::resolve_key_value;
use crate::model::PackData;
use crate::paths::get_db_version;
use crate::result::{DbRefOrigin, OrderedMap};

/// `[target table, target field]`.
pub type Target = (String, String);

/// `gameToDBFieldsThatReference[game][table]`: field -> referenced `[table, field]`. Versions are walked from the
/// last to the first (newest is first in the schema) so the newest definition wins; references to tables without a
/// schema are dropped.
pub fn table_targets(schema: &Schema, table: &str) -> HashMap<String, Target> {
    let mut out = HashMap::new();
    let Some(versions) = schema.versions(table) else { return out };
    for version in versions.iter().rev() {
        for field in &version.fields {
            let Some(reference) = field.is_reference.as_ref().filter(|r| r.len() >= 2) else { continue };
            let target = format!("{}_tables", reference[0]);
            if schema.versions(&target).is_none() {
                continue;
            }
            out.insert(field.name.clone(), (target, reference[1].clone()));
        }
    }
    out
}

/// `gameToReferences` and `gameToDBFieldsThatReference` of one game.
#[derive(Debug, Default)]
pub struct ReferenceMaps {
    /// Table -> the fields other tables reference (`gameToReferences`).
    pub referenced_fields: HashMap<String, Vec<String>>,
    /// Table -> field -> target (`gameToDBFieldsThatReference`); tables without any reference are absent.
    pub targets: HashMap<String, HashMap<String, Target>>,
}

impl ReferenceMaps {
    pub fn build(schema: &Schema) -> Self {
        let mut maps = ReferenceMaps::default();
        for table in schema.table_names() {
            let Some(versions) = schema.versions(table) else { continue };
            for version in versions {
                for field in &version.fields {
                    let Some(reference) = field.is_reference.as_ref().filter(|r| r.len() >= 2) else { continue };
                    let target = format!("{}_tables", reference[0]);
                    if schema.versions(&target).is_none() {
                        continue;
                    }
                    let fields = maps.referenced_fields.entry(target).or_default();
                    if !fields.contains(&reference[1]) {
                        fields.push(reference[1].clone());
                    }
                }
            }
            let targets = table_targets(schema, table);
            if !targets.is_empty() {
                maps.targets.insert(table.clone(), targets);
            }
        }
        maps
    }
}

/// The values one pack references in one target field: first-seen order plus a membership set.
#[derive(Debug, Default)]
pub struct RefValues {
    pub values: Vec<String>,
    seen: HashSet<String>,
}

/// `PackTableReferences` of one pack, plus the own keys it contributes to `allOwnKeys`.
#[derive(Debug, Default)]
pub struct PackRefs {
    /// `(table, field)` -> the non-empty key values of the referenced fields.
    pub own_keys: HashMap<(String, String), HashSet<String>>,
    /// Target table -> target field -> referenced values, in creation order.
    pub refs: OrderedMap<OrderedMap<RefValues>>,
    /// Target table -> where the references came from, in insertion order.
    pub ref_origins: OrderedMap<Vec<DbRefOrigin>>,
}

fn slot<V: Default>(map: &mut OrderedMap<V>, key: &str) -> usize {
    match map.0.iter().position(|(k, _)| k == key) {
        Some(i) => i,
        None => {
            map.0.push((key.to_string(), V::default()));
            map.0.len() - 1
        }
    }
}

enum RefTarget<'a> {
    None,
    Valid { table: &'a str, field: &'a str, is_vanilla: bool },
    /// The column is named like an `Object.prototype` member: the TypeScript lookup returns a function, which then
    /// fails to destructure. See `collect_pack_refs`.
    Malformed,
}

struct Column<'a> {
    index: usize,
    field_type: &'a FieldType,
    own_key: Option<(String, String)>,
    target: RefTarget<'a>,
    origin_field: &'a str,
    ref_slot: Option<(usize, usize)>,
    origins_slot: Option<usize>,
    seen_slot: Option<usize>,
}

/// `planReferenceColumns` + the row loop of `findPackTableReferencesOptimized` for one pack.
///
/// `is_vanilla_pack`: the pack name is one of `appData.vanillaPacks` (no references are built for those, but their
/// own keys count). `vanilla_db_names`: tables present in the vanilla packs (`appData.vanillaPacksDBFileNames`).
///
/// A column that references a target but is named after an `Object.prototype` member makes the TypeScript throw at
/// that column in the first row; the exception is caught per table, so the rest of the table is skipped while the
/// work done on the earlier columns of that row (own keys, created `refs` entries) stays. Reproduced here.
pub fn collect_pack_refs(
    pack: &PackData,
    maps: &ReferenceMaps,
    schema: &Schema,
    is_vanilla_pack: bool,
    vanilla_db_names: &HashSet<String>,
) -> PackRefs {
    let mut out = PackRefs::default();
    let mut origin_seen_index: HashMap<(String, String, String, String, String), usize> = HashMap::new();
    let mut origin_seen: Vec<HashSet<String>> = Vec::new();

    for table in &pack.tables {
        let Some(version) = get_db_version(schema, &table.db_name, table.version) else { continue };
        let width = version.fields.len();
        // `chunkSchemaIntoRows`: only complete rows of the layout (the table holds only complete rows in `rows`).
        if width == 0 || table.rows.first().is_none_or(|r| r.len() != width) {
            continue;
        }
        let own_names = maps.referenced_fields.get(&table.db_name);
        let table_targets = if is_vanilla_pack { None } else { maps.targets.get(&table.db_name) };
        let mut columns: Vec<Column> = Vec::new();
        for (index, field) in version.fields.iter().enumerate() {
            let is_own_key = own_names.is_some_and(|names| names.contains(&field.name));
            let target = match table_targets {
                None => RefTarget::None,
                Some(targets) => match targets.get(&field.name) {
                    Some((table, field)) => {
                        RefTarget::Valid { table, field, is_vanilla: vanilla_db_names.contains(table.as_str()) }
                    }
                    None if is_object_prototype_member(&field.name) => RefTarget::Malformed,
                    None => RefTarget::None,
                },
            };
            if !is_own_key && matches!(target, RefTarget::None) {
                continue;
            }
            columns.push(Column {
                index,
                field_type: &field.field_type,
                own_key: is_own_key.then(|| (table.db_name.clone(), field.name.clone())),
                target,
                origin_field: &field.name,
                ref_slot: None,
                origins_slot: None,
                seen_slot: None,
            });
        }
        if columns.is_empty() {
            continue;
        }

        'rows: for row in &table.rows {
            for column in columns.iter_mut() {
                let value = resolve_key_value(column.field_type, &row[column.index]);

                if let Some(key) = &column.own_key {
                    if !value.is_empty() {
                        let set = match out.own_keys.get_mut(key) {
                            Some(set) => set,
                            None => out.own_keys.entry(key.clone()).or_default(),
                        };
                        if !set.contains(&value) {
                            set.insert(value.clone());
                        }
                    }
                }

                match column.target {
                    RefTarget::None => {}
                    RefTarget::Malformed => break 'rows,
                    RefTarget::Valid { table: target_table, field: target_field, is_vanilla } => {
                        let (ti, fi) = match column.ref_slot {
                            Some(s) => s,
                            None => {
                                let ti = slot(&mut out.refs, target_table);
                                let fi = slot(&mut out.refs.0[ti].1, target_field);
                                column.ref_slot = Some((ti, fi));
                                (ti, fi)
                            }
                        };
                        // an Assembly Kit target is ignored
                        if value.is_empty() || !is_vanilla {
                            continue;
                        }
                        let values = &mut out.refs.0[ti].1 .0[fi].1;
                        if values.seen.insert(value.clone()) {
                            values.values.push(value.clone());
                        }

                        let origins = match column.origins_slot {
                            Some(s) => s,
                            None => {
                                let s = slot(&mut out.ref_origins, target_table);
                                column.origins_slot = Some(s);
                                s
                            }
                        };
                        let seen = match column.seen_slot {
                            Some(s) => s,
                            None => {
                                // Everything in a `DBRefOrigin` but `value` is constant for a column, so the dedupe key is
                                // the column plus the value.
                                let key = (
                                    table.db_name.clone(),
                                    target_table.to_string(),
                                    column.origin_field.to_string(),
                                    target_field.to_string(),
                                    table.file_name.clone(),
                                );
                                let s = *origin_seen_index.entry(key).or_insert_with(|| {
                                    origin_seen.push(HashSet::new());
                                    origin_seen.len() - 1
                                });
                                column.seen_slot = Some(s);
                                s
                            }
                        };
                        if origin_seen[seen].insert(value.clone()) {
                            out.ref_origins.0[origins].1.push(DbRefOrigin {
                                origin_db_file_name: table.db_name.clone(),
                                target_db_file_name: target_table.to_string(),
                                value,
                                origin_field_name: column.origin_field.to_string(),
                                target_field_name: target_field.to_string(),
                                origin_file_suffix: table.file_name.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

fn optional_nontext_fields() -> &'static HashMap<String, Vec<String>> {
    static CONFIG: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../schema/optional_nontext_fields.json"))
            .expect("schema/optional_nontext_fields.json")
    })
}

/// Startpos and other keys that the game tolerates not existing: table -> field -> values.
fn additional_field_keys() -> &'static HashMap<String, HashMap<String, Vec<String>>> {
    static CONFIG: OnceLock<HashMap<String, HashMap<String, Vec<String>>>> = OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../schema/additional_field_keys.json"))
            .expect("schema/additional_field_keys.json")
    })
}

/// `refSorting`: target table, target field, value, origin field, origin table, origin file (`localeCompare`).
pub fn ref_sorting(a: &DbRefOrigin, b: &DbRefOrigin) -> std::cmp::Ordering {
    collation::compare(&a.target_db_file_name, &b.target_db_file_name)
        .then_with(|| collation::compare(&a.target_field_name, &b.target_field_name))
        .then_with(|| collation::compare(&a.value, &b.value))
        .then_with(|| collation::compare(&a.origin_field_name, &b.origin_field_name))
        .then_with(|| collation::compare(&a.origin_db_file_name, &b.origin_db_file_name))
        .then_with(|| collation::compare(&a.origin_file_suffix, &b.origin_file_suffix))
}

/// The second half of `findPackTableReferencesOptimized` plus the sort of `findPackTableMissingReferences`.
///
/// `packs`: name and collected references of every pack in load order. `own_keys`: the union of every pack's own
/// keys (`allOwnKeys`). `vanilla_pack_names` packs are not checked.
pub fn resolve_missing_refs(
    packs: &[(&str, &PackRefs)],
    own_keys: &HashMap<(String, String), HashSet<String>>,
    vanilla_pack_names: &HashSet<String>,
    vanilla_db_names: &HashSet<String>,
    schema: &Schema,
) -> OrderedMap<Vec<DbRefOrigin>> {
    // `packsTableReferences[pack.name] = ...`: a repeated name keeps its first position and the last pack's data.
    let mut ordered: Vec<(&str, &PackRefs)> = Vec::new();
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for (name, refs) in packs {
        match positions.get(name) {
            Some(&i) => ordered[i].1 = refs,
            None => {
                positions.insert(name, ordered.len());
                ordered.push((name, refs));
            }
        }
    }

    let optional = optional_nontext_fields();
    let additional = additional_field_keys();
    let mut found: OrderedMap<Vec<DbRefOrigin>> = OrderedMap::default();
    for (pack_name, pack) in ordered {
        if vanilla_pack_names.contains(pack_name) {
            continue;
        }
        for (target_table, fields) in &pack.refs.0 {
            let Some(versions) = schema.versions(target_table) else { continue };
            // an Assembly Kit table is ignored
            if !vanilla_db_names.contains(target_table) {
                continue;
            }
            // (target field, value) -> indexes into the origins, in order; built on first use
            let mut index: Option<HashMap<(&str, &str), Vec<usize>>> = None;
            for (target_field, ref_values) in &fields.0 {
                if !versions.iter().any(|v| v.fields.iter().any(|f| &f.name == target_field)) {
                    continue;
                }
                let defined = own_keys.get(&(target_table.clone(), target_field.clone()));
                for ref_key in &ref_values.values {
                    if defined.is_some_and(|set| set.contains(ref_key)) {
                        continue;
                    }
                    let Some(origins) = pack.ref_origins.get(target_table) else { continue };
                    let index = index.get_or_insert_with(|| {
                        let mut map: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
                        for (i, o) in origins.iter().enumerate() {
                            map.entry((o.target_field_name.as_str(), o.value.as_str())).or_default().push(i);
                        }
                        map
                    });
                    let Some(hits) = index.get(&(target_field.as_str(), ref_key.as_str())) else { continue };
                    for &i in hits {
                        let origin = &origins[i];
                        // an optional non-text field with the value 0 is not a reference
                        if origin.value == "0"
                            && optional
                                .get(&origin.origin_db_file_name)
                                .is_some_and(|fields| fields.contains(&origin.origin_field_name))
                        {
                            continue;
                        }
                        if additional
                            .get(&origin.target_db_file_name)
                            .and_then(|fields| fields.get(&origin.target_field_name))
                            .is_some_and(|values| values.contains(&origin.value))
                        {
                            continue;
                        }
                        let at = slot(&mut found, pack_name);
                        found.0[at].1.push(origin.clone());
                    }
                }
            }
        }
    }
    for (_, list) in found.0.iter_mut() {
        list.sort_by(ref_sorting);
    }
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use whmm_core::db::CellValue;

    use super::*;
    use crate::model::LoadedTable;

    const SCHEMA: &str = r#"{"definitions": {
      "units_tables": [{"version":0,"fields":[
        {"name":"key","field_type":"StringU8","is_key":true},{"name":"id","field_type":"I32"}]}],
      "assembly_tables": [{"version":0,"fields":[{"name":"key","field_type":"StringU8","is_key":true}]}],
      "campaigns_tables": [{"version":0,"fields":[{"name":"campaign_name","field_type":"StringU8","is_key":true}]}],
      "refs_tables": [{"version":0,"fields":[
        {"name":"unit","field_type":"StringU8","is_reference":["units","key"]},
        {"name":"asm","field_type":"StringU8","is_reference":["assembly","key"]},
        {"name":"camp","field_type":"StringU8","is_reference":["campaigns","campaign_name"]},
        {"name":"gone","field_type":"StringU8","is_reference":["units","missing_field"]},
        {"name":"nowhere","field_type":"StringU8","is_reference":["unknown","key"]}]}],
      "ancillaries_tables": [{"version":0,"fields":[
        {"name":"precedence","field_type":"I32","is_reference":["units","id"]},
        {"name":"other","field_type":"I32","is_reference":["units","id"]}]}],
      "proto_tables": [{"version":0,"fields":[
        {"name":"unit","field_type":"StringU8","is_reference":["units","key"]},
        {"name":"constructor","field_type":"StringU8"},
        {"name":"late","field_type":"StringU8","is_reference":["units","key"]}]}]
    }}"#;

    fn schema() -> Schema {
        Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap()
    }

    fn s(v: &str) -> CellValue {
        CellValue::StringU8(v.to_string())
    }

    fn table(db: &str, sub: &str, version: Option<i32>, rows: Vec<Vec<CellValue>>) -> Arc<LoadedTable> {
        Arc::new(LoadedTable {
            file_name: format!("db\\{db}\\{sub}"),
            db_name: db.to_string(),
            subname: sub.to_string(),
            version,
            rows,
            tail: Vec::new(),
        })
    }

    fn pack(name: &str, tables: Vec<Arc<LoadedTable>>) -> PackData {
        PackData { name: name.to_string(), path: name.to_string(), is_vanilla: false, reader: None, files: Vec::new(), tables }
    }

    fn refs_row(unit: &str, asm: &str, camp: &str) -> Vec<CellValue> {
        vec![s(unit), s(asm), s(camp), s(""), s("")]
    }

    fn vanilla_names() -> HashSet<String> {
        ["units_tables", "campaigns_tables"].iter().map(|n| n.to_string()).collect()
    }

    fn names(list: &[&str]) -> HashSet<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    /// Runs collect + merge + resolve over `packs`; `vanilla_packs` are the packs whose references are not checked.
    fn run(packs: &[PackData], vanilla_packs: &[&str]) -> OrderedMap<Vec<DbRefOrigin>> {
        let schema = schema();
        let maps = ReferenceMaps::build(&schema);
        let vanilla_pack_names = names(vanilla_packs);
        let vanilla_db = vanilla_names();
        let collected: Vec<PackRefs> = packs
            .iter()
            .map(|p| collect_pack_refs(p, &maps, &schema, vanilla_pack_names.contains(&p.name), &vanilla_db))
            .collect();
        let mut own: HashMap<(String, String), HashSet<String>> = HashMap::new();
        for c in &collected {
            for (k, v) in &c.own_keys {
                own.entry(k.clone()).or_default().extend(v.iter().cloned());
            }
        }
        let entries: Vec<(&str, &PackRefs)> = packs.iter().map(|p| p.name.as_str()).zip(collected.iter()).collect();
        resolve_missing_refs(&entries, &own, &vanilla_pack_names, &vanilla_db, &schema)
    }

    fn values(map: &OrderedMap<Vec<DbRefOrigin>>, pack: &str) -> Vec<String> {
        map.get(pack).map(|l| l.iter().map(|o| o.value.clone()).collect()).unwrap_or_default()
    }

    #[test]
    fn maps_follow_the_schema() {
        let maps = ReferenceMaps::build(&schema());
        assert_eq!(maps.referenced_fields["units_tables"], vec!["key", "missing_field", "id"]);
        assert_eq!(maps.targets["refs_tables"]["unit"], ("units_tables".to_string(), "key".to_string()));
        assert!(!maps.targets["refs_tables"].contains_key("nowhere"));
        assert!(!maps.targets.contains_key("units_tables"));
    }

    #[test]
    fn reports_a_value_nobody_defines() {
        let p = pack("a.pack", vec![table("refs_tables", "t", None, vec![refs_row("ghost", "", "")])]);
        let out = run(&[p], &[]);
        let list = out.get("a.pack").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0],
            DbRefOrigin {
                origin_db_file_name: "refs_tables".into(),
                target_db_file_name: "units_tables".into(),
                value: "ghost".into(),
                origin_field_name: "unit".into(),
                target_field_name: "key".into(),
                origin_file_suffix: "db\\refs_tables\\t".into(),
            }
        );
    }

    #[test]
    fn own_key_in_another_pack_or_vanilla_satisfies_the_reference() {
        let user = pack("a.pack", vec![table("refs_tables", "t", None, vec![refs_row("b_unit", "", ""), refs_row("v_unit", "", ""), refs_row("ghost", "", "")])]);
        let other = pack("b.pack", vec![table("units_tables", "t", None, vec![vec![s("b_unit"), CellValue::I32(1)]])]);
        let vanilla = pack("db.pack", vec![table("units_tables", "t", None, vec![vec![s("v_unit"), CellValue::I32(2)]])]);
        let out = run(&[user, other, vanilla], &["db.pack"]);
        assert_eq!(values(&out, "a.pack"), vec!["ghost"]);
        assert!(out.get("b.pack").is_none());
    }

    #[test]
    fn target_that_is_not_a_vanilla_table_is_ignored() {
        let p = pack("a.pack", vec![table("refs_tables", "t", None, vec![refs_row("", "asm_key", "")])]);
        let schema = schema();
        let maps = ReferenceMaps::build(&schema);
        let collected = collect_pack_refs(&p, &maps, &schema, false, &vanilla_names());
        // the (empty) refs entry exists, but there is no origin and nothing is reported
        assert!(collected.refs.get("assembly_tables").is_some());
        assert!(collected.ref_origins.get("assembly_tables").is_none());
        assert!(run(&[p], &[]).is_empty());
    }

    #[test]
    fn optional_non_text_zero_is_skipped_but_other_values_are_not() {
        let rows = vec![vec![CellValue::I32(0), CellValue::I32(0)], vec![CellValue::I32(7), CellValue::I32(0)]];
        let p = pack("a.pack", vec![table("ancillaries_tables", "t", None, rows)]);
        let out = run(&[p], &[]);
        // `precedence` is optional (skipped at 0), `other` is not
        let list = out.get("a.pack").unwrap();
        let got: Vec<(&str, &str)> = list.iter().map(|o| (o.origin_field_name.as_str(), o.value.as_str())).collect();
        assert_eq!(got, vec![("other", "0"), ("precedence", "7")]);
    }

    #[test]
    fn additional_field_keys_are_skipped() {
        let p = pack("a.pack", vec![table("refs_tables", "t", None, vec![refs_row("", "", "cr_oldworld"), refs_row("", "", "cr_nope")])]);
        assert_eq!(values(&run(&[p], &[]), "a.pack"), vec!["cr_nope"]);
    }

    #[test]
    fn duplicate_values_and_columns_are_deduped() {
        let p = pack(
            "a.pack",
            vec![
                table("refs_tables", "t", None, vec![refs_row("x", "", ""), refs_row("x", "", ""), refs_row("y", "", "")]),
                // the same table file name twice shares the dedupe, a second file gets its own origin
                table("refs_tables", "u", None, vec![refs_row("x", "", "")]),
            ],
        );
        let out = run(&[p], &[]);
        let list = out.get("a.pack").unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list.iter().filter(|o| o.value == "x").count(), 2);
    }

    #[test]
    fn vanilla_pack_references_are_not_built_but_its_keys_count() {
        let schema = schema();
        let maps = ReferenceMaps::build(&schema);
        let p = pack("db.pack", vec![table("refs_tables", "t", None, vec![refs_row("ghost", "", "")]), table("units_tables", "t", None, vec![vec![s("k"), CellValue::I32(3)]])]);
        let collected = collect_pack_refs(&p, &maps, &schema, true, &vanilla_names());
        assert!(collected.refs.is_empty());
        assert!(collected.ref_origins.is_empty());
        assert!(collected.own_keys[&("units_tables".to_string(), "key".to_string())].contains("k"));
        assert!(collected.own_keys[&("units_tables".to_string(), "id".to_string())].contains("3"));
        assert!(run(&[p], &["db.pack"]).is_empty());
    }

    #[test]
    fn newer_file_version_than_the_schema_skips_the_table() {
        let p = pack("a.pack", vec![table("refs_tables", "t", Some(3), vec![refs_row("ghost", "", "")])]);
        assert!(run(&[p], &[]).is_empty());
    }

    #[test]
    fn target_field_missing_from_the_schema_is_skipped() {
        let row = vec![s(""), s(""), s(""), s("ghost"), s("")];
        let p = pack("a.pack", vec![table("refs_tables", "t", None, vec![row])]);
        assert!(run(&[p], &[]).is_empty());
    }

    #[test]
    fn prototype_named_column_aborts_the_table() {
        let schema = schema();
        let maps = ReferenceMaps::build(&schema);
        let rows = vec![vec![s("a"), s("b"), s("c")], vec![s("d"), s("e"), s("f")]];
        let p = pack("a.pack", vec![table("proto_tables", "t", None, rows)]);
        let collected = collect_pack_refs(&p, &maps, &schema, false, &vanilla_names());
        // the column before `constructor` ran for the first row only, `late` never ran
        let units = collected.refs.get("units_tables").unwrap();
        assert_eq!(units.get("key").unwrap().values, vec!["a"]);
        assert_eq!(collected.ref_origins.get("units_tables").unwrap().len(), 1);
        // a vanilla pack builds no references, so it is not affected
        let vanilla = collect_pack_refs(&p, &maps, &schema, true, &vanilla_names());
        assert!(vanilla.refs.is_empty());
    }

    #[test]
    fn sorted_by_the_six_keys() {
        let rows = vec![
            vec![s("b"), s(""), s(""), s(""), s("")],
            vec![s("A"), s(""), s(""), s(""), s("")],
            vec![s("a"), s(""), s(""), s(""), s("")],
        ];
        let anc = vec![vec![CellValue::I32(10), CellValue::I32(2)]];
        let p = pack("a.pack", vec![table("refs_tables", "t", None, rows), table("ancillaries_tables", "t", None, anc)]);
        let out = run(&[p], &[]);
        let got: Vec<(String, String, String)> = out
            .get("a.pack")
            .unwrap()
            .iter()
            .map(|o| (o.target_field_name.clone(), o.value.clone(), o.origin_db_file_name.clone()))
            .collect();
        // field `id` < `key`; "2" < "10" is false in the collation sense ("10" < "2")
        assert_eq!(
            got,
            vec![
                ("id".to_string(), "10".to_string(), "ancillaries_tables".to_string()),
                ("id".to_string(), "2".to_string(), "ancillaries_tables".to_string()),
                ("key".to_string(), "a".to_string(), "refs_tables".to_string()),
                ("key".to_string(), "A".to_string(), "refs_tables".to_string()),
                ("key".to_string(), "b".to_string(), "refs_tables".to_string()),
            ]
        );
    }
}
