//! Port of `test/nodeGraph/deepClone.node.test.ts`, `deepCloneFileCopies` and `deepCloneFilenameFields`.
//! The plan engine runs over hand-built tables placed in the table memo, the Rust counterpart of TS's `loadTable` dep.
use super::*;
use crate::context::{AppData, FlowEnvironment, RunKind};
use crate::determinism::Determinism;
use crate::taint::{InputTaint, TaintScope};

fn json(text: &str) -> Json {
    Json::parse(text).unwrap()
}

fn context() -> FlowContext {
    let env = FlowEnvironment {
        kind: RunKind::Manual,
        game_path: String::new(),
        data_folder: String::new(),
        mods_folder: String::new(),
        app_data: AppData { current_game: "wh3".into(), enabled_mods: vec![], all_mods: vec![], all_vanilla_pack_names: vec![], modders_prefix: String::new() },
        schemas: Json::Null,
        default_table_versions: Json::Null,
        mod_load_order: Vec::new(),
        native_patch_packs: Vec::new(),
        deep_clone_references: Json::Null,
        vanilla_db_cache_path: None,
        vanilla_pack_index: None,
        onnx_runtime_path: None,
    };
    FlowContext::new(Arc::new(env), Determinism::from_spec(None, 0).unwrap())
}

/// A column: `name`, `name*` (key), `name>table.column` (reference), `name:I32` (type), `name=path` (filename path).
fn field(spec: &str) -> Json {
    let (spec, path) = spec.split_once('=').map_or((spec, None), |(name, path)| (name, Some(path)));
    let (spec, reference) = spec.split_once('>').map_or((spec, None), |(name, target)| (name, target.split_once('.')));
    let (spec, ty) = spec.split_once(':').unwrap_or((spec, "StringU8"));
    let key = spec.ends_with('*');
    let text = |value: &str| Json::Str(value.to_string());
    obj([
        ("name", text(spec.trim_end_matches('*'))),
        ("field_type", text(ty)),
        ("is_key", Json::Bool(key)),
        ("default_value", text("")),
        ("is_filename", Json::Bool(path.is_some())),
        ("filename_relative_path", path.map_or(Json::Null, text)),
        ("is_reference", Json::Arr(reference.map_or(Vec::new(), |(table, column)| vec![text(table), text(column)]))),
    ])
}

struct Table {
    name: &'static str,
    columns: &'static [&'static str],
    localised: &'static [&'static str],
    rows: Vec<Vec<&'static str>>,
}

fn table(name: &'static str, columns: &'static [&'static str], rows: &[&[&'static str]]) -> Table {
    Table { name, columns, localised: &[], rows: rows.iter().map(|row| row.to_vec()).collect() }
}

fn loaded(spec: &Table) -> Arc<LoadedFile> {
    let fields: Vec<Json> = spec.columns.iter().map(|column| field(column)).collect();
    let localised: Vec<Json> = spec.localised.iter().map(|column| field(column)).collect();
    let mut schema = vec![("version", Json::Num(1.0)), ("fields", Json::Arr(fields.clone()))];
    if !localised.is_empty() {
        schema.push(("localised_fields", Json::Arr(localised)));
        schema.push(("localised_key_order", Json::Arr(vec![Json::Num(0.0)])));
    }
    let schema = schema_of(Json::Obj(schema.into_iter().map(|(key, value)| (key.to_string(), value)).collect())).unwrap();
    let cells = spec
        .rows
        .iter()
        .flat_map(|row| {
            fields.iter().enumerate().map(|(index, field)| {
                let ty = field_type(field);
                let value = row.get(index).copied().unwrap_or("");
                SynthCell(obj([
                    ("name", Json::Str(field_name(field))),
                    ("type", Json::Str(ty)),
                    ("fields", Json::Arr(vec![obj([("type", Json::Str("String".into())), ("val", Json::Str(value.to_string()))])])),
                    ("resolvedKeyValue", Json::Str(value.to_string())),
                    ("isKey", field.get("is_key").cloned().unwrap()),
                ]))
            })
        })
        .collect();
    Arc::new(LoadedFile { table: Arc::new(PackedTable::hand_built(format!("db\\{}\\data__", spec.name), Some(schema), cells)) })
}

const PORTHOLES: &str = "ui\\units\\minspec_portholes\\";
const OWNERSHIP: &str = "main_unit_ownership_content_pack_junctions_tables";

/// emp_spearmen -> emp_spearmen_land -> emp_spearmen_stats, caste "melee_infantry", one grouping row.
fn tables() -> Vec<Table> {
    let mut main = table(
        "main_units_tables",
        &[
            "unit*=ui/units/minspec_portholes/%.png;ui/units/minspec_portholes/%_mask1.png;ui/units/minspec_portholes/%_mask2.png",
            "land_unit>land_units_tables.key",
            "caste>unit_castes_tables.caste",
            "cost:I32",
        ],
        &[
            &["emp_spearmen", "emp_spearmen_land", "melee_infantry", "500"],
            &["other_unit", "other_land", "melee_infantry", "300"],
            // Shares the land unit of the clone source: reachable from the renamed key, never to be emitted.
            &["emp_spearmen_veteran", "emp_spearmen_land", "melee_infantry", "700"],
        ],
    );
    main.localised = &["onscreen_name"];
    vec![
        main,
        table("land_units_tables", &["key*", "shield", "man_entity>unit_stats_land_tables.key"], &[&["emp_spearmen_land", "0", "emp_spearmen_stats"], &["other_land", "0", "other_stats"]]),
        table("unit_stats_land_tables", &["key*", "attack"], &[&["emp_spearmen_stats", "12"], &["other_stats", "9"]]),
        table("unit_castes_tables", &["caste*", "label"], &[&["melee_infantry", "Melee Infantry"]]),
        table("units_to_groupings_tables", &["unit>main_units_tables.unit", "grouping"], &[&["emp_spearmen", "empire_core"]]),
        table("unit_permissions_tables", &["unit>main_units_tables.unit", "faction"], &[&["emp_spearmen", "emp_empire"], &["emp_spearmen", "emp_secessionists"], &["other_unit", "emp_empire"]]),
        table(OWNERSHIP, &["unit>main_units_tables.unit", "content_pack"], &[&["emp_spearmen", "base_game"]]),
        table("land_units_to_abilities_tables", &["land_unit*>land_units_tables.key", "ability*"], &[&["emp_spearmen_land", "wall_defence"], &["other_land", "charge_defence"]]),
        table("building_units_allowed_tables", &["key*", "unit>main_units_tables.unit", "building"], &[&["12345", "emp_spearmen", "emp_barracks"]]),
    ]
}

/// The same inversion schema.ts performs to build `gameToDBFieldsReferencedBy`.
fn reverse_references(tables: &[Table]) -> Json {
    let mut index: Vec<(String, String, Vec<Json>)> = Vec::new();
    for table in tables {
        for spec in table.columns {
            let field = field(spec);
            let Some([target, column]) = field.get("is_reference").and_then(Json::as_arr).map(Vec::as_slice) else { continue };
            let (target, column) = (target.to_js_string(), column.to_js_string());
            let pair = Json::Arr(vec![Json::Str(table.name.to_string()), Json::Str(field_name(&field))]);
            match index.iter_mut().find(|(t, c, _)| *t == target && *c == column) {
                Some(slot) => slot.2.push(pair),
                None => index.push((target, column, vec![pair])),
            }
        }
    }
    let mut out = JsonObject::new();
    for (target, column, pairs) in index {
        let mut columns = out.get(&target).and_then(Json::as_obj).cloned().unwrap_or_default();
        columns.insert(column.as_str(), Json::Arr(pairs));
        out.insert(target.as_str(), Json::Obj(columns));
    }
    Json::Obj(out)
}

const TREE: &str = r#"{"table":"main_units_tables","keyColumn":"unit","linkColumn":"","direction":"forward","selected":true,"children":[
  {"table":"land_units_tables","keyColumn":"key","linkColumn":"land_unit","direction":"forward","selected":true,"children":[
    {"table":"unit_stats_land_tables","keyColumn":"key","linkColumn":"man_entity","direction":"forward","selected":true,"children":[]}]},
  {"table":"unit_castes_tables","keyColumn":"caste","linkColumn":"caste","direction":"forward","selected":false,"children":[]},
  {"table":"units_to_groupings_tables","keyColumn":"","linkColumn":"unit","direction":"reverse","selected":true,"children":[]}]}"#;

fn plan(tree: &str) -> Plan {
    Plan {
        tree: TreeNode::parse(&json(tree)),
        name_template: "my_new_unit{variant}".into(),
        use_prefix: false,
        prefix: String::new(),
        axes: Vec::new(),
        overrides: Vec::new(),
        generate_loc: false,
        auto_follow: false,
    }
}

fn following() -> Plan {
    Plan { auto_follow: true, ..plan(TREE) }
}

fn axes(text: &str) -> Vec<Json> {
    json(text).as_arr().unwrap().clone()
}

fn overrides(items: &[(&str, &str, &str)]) -> Vec<Override> {
    items.iter().map(|(table, column, value)| Override { table: Some(table.to_string()), column: Some(column.to_string()), value: value.to_string() }).collect()
}

const SHIELDS: &str = r#"[{"id":"shield","values":[{"id":"a","suffix":"_shielded","overrides":[]},{"id":"b","suffix":"_unshielded","overrides":[]}]}]"#;

struct Run {
    tables: Vec<Table>,
    root: Table,
    refs: Vec<(&'static str, Json)>,
    loc: Vec<(&'static str, &'static str)>,
    files: Option<Vec<String>>,
}

impl Run {
    fn new() -> Run {
        let tables = tables();
        let reverse = reverse_references(&tables);
        let root = table("main_units_tables", tables[0].columns, &[&["emp_spearmen", "emp_spearmen_land", "melee_infantry", "500"]]);
        Run { root: Table { localised: tables[0].localised, ..root }, tables, refs: vec![("reverseReferencesByTable", reverse)], loc: Vec::new(), files: None }
    }

    fn numeric_id(mut self, table: &str, field: &str) -> Run {
        self.refs.push(("numericIdFieldByTable", obj_of(table, Json::Str(field.to_string()))));
        self
    }

    fn files(mut self, names: &[String]) -> Run {
        self.files = Some(names.to_vec());
        self
    }

    fn run(&self, plan: &Plan) -> Res<Output> {
        let mut ctx = context();
        let input = crate::model::InputData::Null;
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "n", node_type: "deepclone", text_value: "", input: &input, config: None, scope: &mut scope };
        let refs = Json::Obj(self.refs.iter().map(|(key, value)| (key.to_string(), value.clone())).collect());
        let art = self.files.as_ref().map(|files| Art {
            names: files.iter().map(|name| (name.clone(), "test.pack".to_string())).collect(),
            index: files.iter().enumerate().map(|(at, name)| (name.clone(), at)).collect(),
        });
        let mut memo: HashMap<String, Vec<Arc<LoadedFile>>> = self.tables.iter().map(|table| (table.name.to_string(), vec![loaded(table)])).collect();
        for name in [OWNERSHIP, "deepclone_loc"] {
            memo.entry(name.to_string()).or_default();
        }
        let loc: HashMap<String, String> = self.loc.iter().map(|(key, text)| (key.to_string(), text.to_string())).collect();
        let mut engine = Engine {
            ctx: &mut ctx,
            call: &mut call,
            search_packs: Vec::new(),
            loaded: HashMap::new(),
            memo,
            column_values: HashMap::new(),
            generated_ids: HashMap::new(),
            warnings: Vec::new(),
            collisions: Vec::new(),
            refs,
            art,
            file_copies: Vec::new(),
            copy_targets: HashSet::new(),
            loc_lookups: vec![loc],
        };
        let result = run_plan(&mut engine, &[loaded(&self.root)], plan)?;
        Ok(Output { result, warnings: std::mem::take(&mut engine.warnings), collisions: std::mem::take(&mut engine.collisions) })
    }

    fn ok(&self, plan: &Plan) -> Output {
        self.run(plan).unwrap()
    }
}

fn obj_of(key: &str, value: Json) -> Json {
    Json::Obj(std::iter::once((key.to_string(), value)).collect())
}

struct Output {
    result: PlanResult,
    warnings: Vec<String>,
    collisions: Vec<String>,
}

fn text(rows: &[Vec<RowCell>], row: usize, column: &str) -> String {
    rows[row]
        .iter()
        .find_map(|cell| match cell {
            RowCell::Synth(cell) if cell.name() == column => Some(cell.resolved_text()),
            _ => None,
        })
        .unwrap()
}

impl Output {
    fn rows(&self, table: &str) -> Option<&[Vec<RowCell>]> {
        self.result.tables.iter().find(|entry| entry.table_name == table).map(|entry| entry.rows.as_slice())
    }

    fn column(&self, table: &str, column: &str) -> Vec<String> {
        let rows = self.rows(table).unwrap_or_else(|| panic!("no {table}"));
        (0..rows.len()).map(|row| text(rows, row, column)).collect()
    }

    fn sorted(&self, table: &str, column: &str) -> Vec<String> {
        let mut values = self.column(table, column);
        values.sort();
        values
    }

    fn pairs(&self, table: &str, key: &str, value: &str) -> Vec<(String, String)> {
        self.column(table, key).into_iter().zip(self.column(table, value)).collect()
    }

    fn targets(&self) -> Vec<String> {
        let mut targets: Vec<String> = self.result.file_copies.iter().map(|(_, target)| target.clone()).collect();
        targets.sort();
        targets
    }

    fn warned(&self, needle: &str) -> Vec<&String> {
        self.warnings.iter().filter(|warning| warning.contains(needle)).collect()
    }
}

#[test]
fn variants_are_the_cartesian_product_of_the_axes() {
    let empty = expand_variants(&[]);
    assert_eq!(empty.len(), 1);
    assert!(empty[0].suffix.is_empty() && empty[0].overrides.is_empty());
    let variants = expand_variants(&axes(
        r#"[{"id":"shield","values":[{"suffix":"_shielded","overrides":[]},{"suffix":"_unshielded","overrides":[]}]},
            {"id":"tier","values":[{"suffix":"_t1","overrides":[]},{"suffix":"_t2","overrides":[]}]}]"#,
    ));
    let suffixes: Vec<&str> = variants.iter().map(|variant| variant.suffix.as_str()).collect();
    assert_eq!(suffixes, ["_shielded_t1", "_shielded_t2", "_unshielded_t1", "_unshielded_t2"]);
}

#[test]
fn range_axes_expand_like_the_editor() {
    let range = |extra: &str| expand_variants(&axes(&format!(r#"[{{"id":"index","kind":"range","values":[],{extra}}}]"#)));
    let suffixes = |extra: &str| range(extra).into_iter().map(|variant| variant.suffix).collect::<Vec<_>>();
    assert_eq!(suffixes(r#""rangeStart":"1","rangeEnd":"5""#), ["_1", "_2", "_3", "_4", "_5"]);
    let hundreds = suffixes(r#""rangeStart":"1","rangeEnd":"500""#);
    assert_eq!((hundreds.len(), hundreds[0].as_str(), hundreds[499].as_str()), (500, "_1", "_500"));
    assert_eq!(suffixes(r#""rangeStart":"1","rangeEnd":"3","rangeSuffix":"_variant{n}b""#), ["_variant1b", "_variant2b", "_variant3b"]);
    assert_eq!(suffixes(r#""rangeStart":"1","rangeEnd":"9","rangeStep":"3""#), ["_1", "_4", "_7"]);
    assert_eq!(suffixes(r#""rangeStart":"3","rangeEnd":"1","rangeStep":"-1""#), ["_3", "_2", "_1"]);

    let substituted = range(r#""rangeStart":"1","rangeEnd":"3","rangeOverrides":[{"table":"main_units_tables","column":"cost","value":"{n}00"}]"#);
    assert_eq!(substituted.iter().map(|variant| variant.overrides[0].value.as_str()).collect::<Vec<_>>(), ["100", "200", "300"]);

    let both = expand_variants(&axes(
        r#"[{"kind":"range","rangeStart":"1","rangeEnd":"2"},{"values":[{"suffix":"_shielded","overrides":[]},{"suffix":"_unshielded","overrides":[]}]}]"#,
    ));
    assert_eq!(both.iter().map(|variant| variant.suffix.as_str()).collect::<Vec<_>>(), ["_1_shielded", "_1_unshielded", "_2_shielded", "_2_unshielded"]);

    let unsaved_start = suffixes(r#""rangeEnd":"100","rangeStep":"1","rangeSuffix":"_{n}""#);
    assert_eq!((unsaved_start.len(), unsaved_start[0].as_str(), unsaved_start[99].as_str()), (100, "_1", "_100"));
    assert_eq!(suffixes(r#""rangeStart":"","rangeEnd":"3""#), ["_1", "_2", "_3"]);

    for cannot_count in [r#""rangeEnd":"5","rangeStep":"0""#, r#""rangeEnd":"""#, r#""rangeEnd":"abc""#, r#""rangeStart":"5","rangeEnd":"1""#] {
        let variants = range(cannot_count);
        assert!(variants.len() == 1 && variants[0].suffix.is_empty() && variants[0].overrides.is_empty(), "{cannot_count}");
    }
    assert!(range(r#""rangeEnd":"100000000""#).len() <= MAX_VARIANTS + 1);
}

#[test]
fn the_selected_reference_closure_is_cloned_and_the_rest_stays_shared() {
    let result = Run::new().ok(&plan(TREE));
    let mut names: Vec<&str> = result.result.tables.iter().map(|table| table.table_name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["land_units_tables", "main_units_tables", "unit_stats_land_tables", "units_to_groupings_tables"]);
    assert_eq!(result.column("main_units_tables", "unit"), ["my_new_unit"]);
    assert_eq!(result.column("main_units_tables", "land_unit"), ["my_new_unit"]);
    assert_eq!(result.column("main_units_tables", "caste"), ["melee_infantry"]);
    assert_eq!(result.column("land_units_tables", "key"), ["my_new_unit"]);
    assert_eq!(result.column("land_units_tables", "man_entity"), ["my_new_unit"]);
    assert_eq!(result.column("unit_stats_land_tables", "key"), ["my_new_unit"]);
    assert_eq!(result.column("unit_stats_land_tables", "attack"), ["12"]);
    // A keyless reverse row is copied and pointed at the new key.
    assert_eq!(result.column("units_to_groupings_tables", "unit"), ["my_new_unit"]);
    assert_eq!(result.column("units_to_groupings_tables", "grouping"), ["empire_core"]);
    // Auto follow is off, so nothing outside the plan is reached.
    assert!(result.rows("unit_permissions_tables").is_none());
}

#[test]
fn two_axes_land_each_override_on_the_right_rows() {
    let mut fan = plan(TREE);
    fan.axes = axes(
        r#"[{"values":[{"suffix":"_shielded","overrides":[{"table":"land_units_tables","column":"shield","value":"1"}]},
                       {"suffix":"_unshielded","overrides":[{"table":"land_units_tables","column":"shield","value":"0"}]}]},
            {"values":[{"suffix":"_t1","overrides":[{"table":"main_units_tables","column":"cost","value":"500"}]},
                       {"suffix":"_t2","overrides":[{"table":"main_units_tables","column":"cost","value":"900"}]}]}]"#,
    );
    let result = Run::new().ok(&fan);
    for table in ["main_units_tables", "land_units_tables", "units_to_groupings_tables"] {
        assert_eq!(result.rows(table).unwrap().len(), 4, "{table}");
    }
    let keys = ["my_new_unit_shielded_t1", "my_new_unit_shielded_t2", "my_new_unit_unshielded_t1", "my_new_unit_unshielded_t2"];
    assert_eq!(result.column("main_units_tables", "unit"), keys);
    assert_eq!(result.column("main_units_tables", "land_unit"), keys);
    let with = |values: [&str; 4]| keys.iter().zip(values).map(|(key, value)| (key.to_string(), value.to_string())).collect::<Vec<_>>();
    assert_eq!(result.pairs("land_units_tables", "key", "shield"), with(["1", "1", "0", "0"]));
    assert_eq!(result.pairs("main_units_tables", "unit", "cost"), with(["500", "900", "500", "900"]));
}

#[test]
fn templates_prefixes_and_collisions() {
    let own = Plan { name_template: "{selfOriginal}_clone{variant}".into(), ..plan(TREE) };
    let result = Run::new().ok(&own);
    assert_eq!(result.column("main_units_tables", "unit"), ["emp_spearmen_clone"]);
    assert_eq!(result.column("land_units_tables", "key"), ["emp_spearmen_land_clone"]);
    assert_eq!(result.column("main_units_tables", "land_unit"), ["emp_spearmen_land_clone"]);

    for template in ["my_new_unit{variant}", "abc_my_new_unit{variant}"] {
        let prefixed = Plan { name_template: template.into(), use_prefix: true, prefix: "abc_".into(), ..plan(TREE) };
        assert_eq!(Run::new().ok(&prefixed).column("main_units_tables", "unit"), ["abc_my_new_unit"]);
    }

    let taken = Plan { name_template: "other_unit".into(), ..plan(TREE) };
    let result = Run::new().ok(&taken);
    assert!(result.collisions.contains(&"main_units_tables.unit already contains 'other_unit'".to_string()));
    assert_eq!(result.rows("main_units_tables").unwrap().len(), 1);

    for prefix in ["", "   "] {
        let missing = Plan { use_prefix: true, prefix: prefix.into(), ..plan(TREE) };
        let error = Run::new().run(&missing).err().unwrap();
        assert!(error.contains("no prefix is saved with the flow"), "{error}");
    }
    assert_eq!(Run::new().ok(&plan(TREE)).column("main_units_tables", "unit"), ["my_new_unit"]);
}

#[test]
fn loc_rows_are_keyed_on_the_clone_and_copy_the_original_text() {
    let with_loc = Plan { generate_loc: true, axes: axes(SHIELDS), ..plan(TREE) };
    let mut run = Run::new();
    run.loc = vec![("main_units_onscreen_name_emp_spearmen", "Spearmen")];
    let result = run.ok(&with_loc);
    let (rows, _) = result.result.loc.as_ref().unwrap();
    assert_eq!(rows.len(), 2);
    let found: Vec<(String, String)> = (0..2).map(|row| (text(rows, row, "key"), text(rows, row, "text"))).collect();
    assert_eq!(
        found,
        [
            ("main_units_onscreen_name_my_new_unit_shielded".to_string(), "Spearmen".to_string()),
            ("main_units_onscreen_name_my_new_unit_unshielded".to_string(), "Spearmen".to_string()),
        ]
    );
}

#[test]
fn synthetic_numeric_ids_are_regenerated() {
    let result = Run::new().numeric_id("units_to_groupings_tables", "grouping").ok(&plan(TREE));
    let grouping = &result.column("units_to_groupings_tables", "grouping")[0];
    assert_ne!(grouping, "empire_core");
    assert!(grouping.parse::<f64>().is_ok(), "{grouping}");

    let result = Run::new().numeric_id("building_units_allowed_tables", "key").ok(&following());
    assert_eq!(result.column("building_units_allowed_tables", "unit"), ["my_new_unit"]);
    assert_eq!(result.column("building_units_allowed_tables", "building"), ["emp_barracks"]);
    assert_ne!(result.column("building_units_allowed_tables", "key"), ["12345"]);
}

#[test]
fn auto_follow_copies_the_rows_that_reference_renamed_keys() {
    let result = Run::new().ok(&following());
    assert_eq!(result.column("unit_permissions_tables", "unit"), ["my_new_unit", "my_new_unit"]);
    assert_eq!(result.sorted("unit_permissions_tables", "faction"), ["emp_empire", "emp_secessionists"]);
    // A key renamed below the root is followed too.
    assert_eq!(result.column("land_units_to_abilities_tables", "land_unit"), ["my_new_unit"]);
    assert_eq!(result.column("land_units_to_abilities_tables", "ability"), ["wall_defence"]);
    // A row whose identity would be reused is skipped with a warning; ownership junctions are never copied.
    assert!(result.rows("building_units_allowed_tables").is_none());
    assert!(!result.warned("building_units_allowed_tables").is_empty());
    assert!(result.rows(OWNERSHIP).is_none());
    // The veteran keeps its own key, so it must not be emitted; nothing is emitted twice.
    assert_eq!(result.column("main_units_tables", "unit"), ["my_new_unit"]);
    assert_eq!(result.rows("units_to_groupings_tables").unwrap().len(), 1);

    let variants = Run::new().ok(&Plan { axes: axes(SHIELDS), ..following() });
    assert_eq!(variants.sorted("unit_permissions_tables", "unit"), ["my_new_unit_shielded", "my_new_unit_shielded", "my_new_unit_unshielded", "my_new_unit_unshielded"]);
}

#[test]
fn unchecked_reverse_references_in_the_tree_are_still_followed() {
    let tree = TREE
        .replace(r#""direction":"reverse","selected":true"#, r#""direction":"reverse","selected":false"#)
        .replace(r#""children":[]}]}"#, r#""children":[]},{"table":"unit_permissions_tables","keyColumn":"","linkColumn":"unit","direction":"reverse","selected":false,"children":[]}]}"#);
    let result = Run::new().ok(&Plan { auto_follow: true, ..plan(&tree) });
    assert_eq!(result.rows("units_to_groupings_tables").unwrap().len(), 1);
    assert_eq!(result.rows("unit_permissions_tables").unwrap().len(), 2);
}

#[test]
fn column_overrides_evaluate_formulas_against_the_original() {
    let cost = |value: &str| {
        let result = Run::new().ok(&Plan { overrides: overrides(&[("main_units_tables", "cost", value)]), ..plan(TREE) });
        (result.column("main_units_tables", "cost")[0].clone(), result.warned("unresolved flow option").len())
    };
    assert_eq!(cost("x*2"), ("1000".to_string(), 0));
    assert_eq!(cost("x*1.5+1"), ("751".to_string(), 0));
    assert_eq!(cost("1.5*x"), ("750".to_string(), 0));
    assert_eq!(cost("{{missingOption}}*x"), ("{{missingOption}}*x".to_string(), 1));

    let literal = Plan { overrides: overrides(&[("main_units_tables", "cost", "900"), ("main_units_tables", "caste", "xbow_infantry")]), ..plan(TREE) };
    let result = Run::new().ok(&literal);
    assert_eq!(result.column("main_units_tables", "cost"), ["900"]);
    assert_eq!(result.column("main_units_tables", "caste"), ["xbow_infantry"]);

    let mut tiers = plan(TREE);
    tiers.axes = axes(
        r#"[{"values":[{"suffix":"_t1","overrides":[{"table":"main_units_tables","column":"cost","value":"x"}]},
                       {"suffix":"_t2","overrides":[{"table":"main_units_tables","column":"cost","value":"x*2"}]}]}]"#,
    );
    let result = Run::new().ok(&tiers);
    assert_eq!(
        result.pairs("main_units_tables", "unit", "cost"),
        [("my_new_unit_t1".to_string(), "500".to_string()), ("my_new_unit_t2".to_string(), "1000".to_string())]
    );
}

#[test]
fn portholes_and_their_masks_follow_the_new_keys() {
    let art = |name: &str| format!("{PORTHOLES}{name}.png");
    let targets = |files: &[&str]| Run::new().files(&files.iter().map(|name| art(name)).collect::<Vec<_>>()).ok(&plan(TREE)).targets();
    let expected = |names: &[&str]| names.iter().map(|name| art(name)).collect::<Vec<_>>();

    let single = Run::new().files(&[art("emp_spearmen")]).ok(&plan(TREE));
    assert_eq!(single.result.file_copies, [(art("emp_spearmen"), art("my_new_unit"))]);
    // mask3 is missing, so mask4 is not picked up.
    assert_eq!(
        targets(&["emp_spearmen", "emp_spearmen_mask1", "emp_spearmen_mask2", "emp_spearmen_mask4"]),
        expected(&["my_new_unit", "my_new_unit_mask1", "my_new_unit_mask2"])
    );
    assert!(targets(&[]).is_empty());
    assert_eq!(targets(&["emp_spearmen_mask1"]), expected(&["my_new_unit_mask1"]));
    // Masks past the two the schema lists.
    assert_eq!(
        targets(&["emp_spearmen", "emp_spearmen_mask1", "emp_spearmen_mask2", "emp_spearmen_mask3"]),
        expected(&["my_new_unit", "my_new_unit_mask1", "my_new_unit_mask2", "my_new_unit_mask3"])
    );
    // land_units_tables is cloned too, but its schema names no file.
    let others = Run::new().files(&[art("emp_spearmen"), art("emp_spearmen_land")]).ok(&plan(TREE));
    assert_eq!(others.result.file_copies.iter().map(|(source, _)| source.clone()).collect::<Vec<_>>(), [art("emp_spearmen")]);
    let variants = Run::new().files(&[art("emp_spearmen"), art("emp_spearmen_mask1")]).ok(&Plan { axes: axes(SHIELDS), ..plan(TREE) });
    assert_eq!(
        variants.targets(),
        expected(&["my_new_unit_shielded", "my_new_unit_shielded_mask1", "my_new_unit_unshielded", "my_new_unit_unshielded_mask1"])
    );
    assert!(Run::new().ok(&plan(TREE)).result.file_copies.is_empty());
}

#[test]
fn variant_template_warnings_and_the_variant_limit() {
    let without = Plan { name_template: "my_new_unit".into(), axes: axes(SHIELDS), ..plan(TREE) };
    let result = Run::new().ok(&without);
    assert!(result.collisions.is_empty());
    let warnings = result.warned("{variant}");
    assert!(warnings[0].contains("main_units_tables") && warnings[0].contains("2 variants"), "{warnings:?}");
    assert_eq!(warnings.iter().filter(|warning| warning.contains("main_units_tables")).count(), 1);
    assert!(Run::new().ok(&Plan { axes: axes(SHIELDS), ..plan(TREE) }).warned("{variant}").is_empty());
    assert!(Run::new().ok(&Plan { name_template: "my_new_unit".into(), ..plan(TREE) }).warned("{variant}").is_empty());

    // 2^11 = 2048, just past the limit.
    let many: Vec<String> = (0..11).map(|axis| format!(r#"{{"values":[{{"suffix":"_{axis}a","overrides":[]}},{{"suffix":"_{axis}b","overrides":[]}}]}}"#)).collect();
    let error = Run::new().run(&Plan { axes: axes(&format!("[{}]", many.join(","))), ..plan(TREE) }).err().unwrap();
    assert!(error.contains("above the limit"), "{error}");
}

#[test]
fn filename_paths_are_split_into_pack_patterns() {
    let paths = |value: Option<&str>| parse_filename_paths(&value.map_or_else(|| json("{}"), |text| obj([("filename_relative_path", Json::Str(text.into()))])));
    assert_eq!(paths(Some("variantmeshes/variantmeshdefinitions/%.variantmeshdefinition")), ["variantmeshes\\variantmeshdefinitions\\%.variantmeshdefinition"]);
    assert_eq!(
        paths(Some("ui/units/icons/%.png;ui/units/mask/%_mask1.png;ui/units/mask/%_mask2.png")),
        ["ui\\units\\icons\\%.png", "ui\\units\\mask\\%_mask1.png", "ui\\units\\mask\\%_mask2.png"]
    );
    assert_eq!(paths(Some("%/*")), ["%\\*"]);
    assert!(parse_filename_paths(&json(r#"{"filename_relative_path":null}"#)).is_empty());
    for nothing in [None, Some(""), Some("   ")] {
        assert!(paths(nothing).is_empty(), "{nothing:?}");
    }
}

const MESHES: &str = "variantmeshes\\variantmeshdefinitions\\";

fn clone_variant(row: &[&'static str], files: Option<&[String]>) -> Output {
    let spec = table("variants_tables", &["variant_name*", "tech_folder=%/*", "variant_filename=variantmeshes/variantmeshdefinitions/%.variantmeshdefinition"], &[row]);
    let tree = r#"{"table":"variants_tables","keyColumn":"variant_name","linkColumn":"","direction":"forward","selected":true,"children":[]}"#;
    let mut run = Run { tables: Vec::new(), root: spec, refs: Vec::new(), loc: Vec::new(), files: files.map(<[String]>::to_vec) };
    run.tables.push(table("variants_tables", run.root.columns, &[row]));
    run.ok(&Plan { name_template: "{selfOriginal}_clone".into(), ..plan(tree) })
}

#[test]
fn files_named_through_filename_paths_are_copied_and_the_cell_repointed() {
    let mesh = |name: &str| format!("{MESHES}{name}.variantmeshdefinition");
    let cell = |result: &Output, column: &str| result.column("variants_tables", column)[0].clone();

    let found = clone_variant(&["xyxyxy", "", "xyxyxy"], Some(&[mesh("xyxyxy")]));
    assert_eq!(found.result.file_copies, [(mesh("xyxyxy"), mesh("xyxyxy_clone"))]);
    assert_eq!(cell(&found, "variant_name"), "xyxyxy_clone");
    assert_eq!(cell(&found, "variant_filename"), "xyxyxy_clone");

    let missing = clone_variant(&["xyxyxy", "", "xyxyxy"], Some(&[]));
    assert!(missing.result.file_copies.is_empty());
    assert_eq!(cell(&missing, "variant_filename"), "xyxyxy");

    let folder = "variantmeshes\\wh_variantmodels\\emp\\xyxyxy";
    let files = [format!("{folder}\\body.rigid_model_v2"), format!("{folder}\\head.rigid_model_v2")];
    let wildcard = clone_variant(&["xyxyxy", "variantmeshes\\wh_variantmodels\\emp\\xyxyxy", ""], Some(&files));
    assert_eq!(
        wildcard.result.file_copies.iter().map(|(_, target)| target.clone()).collect::<Vec<_>>(),
        [format!("{folder}_clone\\body.rigid_model_v2"), format!("{folder}_clone\\head.rigid_model_v2")]
    );
    assert_eq!(cell(&wildcard, "tech_folder"), format!("{folder}_clone"));

    // The filename and the row key are unrelated, so the copy is named after the new key.
    let unrelated = clone_variant(&["wh_main_emp_greatswords", "", "emp_greatswords"], Some(&[mesh("emp_greatswords")]));
    assert_eq!(unrelated.result.file_copies, [(mesh("emp_greatswords"), mesh("wh_main_emp_greatswords_clone"))]);
    assert_eq!(cell(&unrelated, "variant_filename"), "wh_main_emp_greatswords_clone");

    assert!(clone_variant(&["xyxyxy", "", "xyxyxy"], None).result.file_copies.is_empty());
}

#[test]
fn a_key_is_swapped_inside_a_path_cell() {
    // `replaceKeyInValue`, seen through the wildcard pattern: every occurrence, nothing without the key.
    let folder = |value: &'static str, key: &'static str| {
        let files = [format!("{value}\\a.bin")];
        clone_variant(&[key, value, ""], Some(&files)).column("variants_tables", "tech_folder")[0].clone()
    };
    assert_eq!(folder("a/emp/emp", "emp"), "a/emp_clone/emp_clone");
    assert_eq!(folder("emp_spearmen", "emp_spearmen"), "emp_spearmen_clone");
    assert_eq!(folder("shared/asset", "emp_spearmen"), "shared/asset");
    assert_eq!(folder("anything", ""), "anything");
}

#[test]
fn file_copies_carry_the_source_bytes_of_the_pack_that_holds_them() {
    use whmm_core::pack::PackGame;
    use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};

    let folder = std::env::temp_dir().join(format!("whmm-deepclone-art-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let name = |file: &str| format!("{PORTHOLES}{file}");
    let pack = |file: &str, entries: &[&str]| {
        let path = folder.join(file);
        let entries = entries.iter().map(|entry| PackWriteEntry::buffer(name(entry), format!("bytes:{entry}").into_bytes(), false)).collect();
        write_pack_sorted(path.to_str().unwrap(), PackGame::Wh3, entries, &[], PackType::Mod).unwrap();
        path.to_string_lossy().into_owned()
    };
    let ui = pack("ui.pack", &["greatswords_mask1.png"]);
    let own = pack("my_mod.pack", &["greatswords.png"]);
    let corrupt = folder.join("corrupt.pack");
    std::fs::write(&corrupt, b"not a pack").unwrap();
    let corrupt = corrupt.to_string_lossy().into_owned();

    let art = |holders: &[(&str, &str)]| Art {
        names: holders.iter().map(|(file, pack)| (name(file), pack.to_string())).collect(),
        index: holders.iter().enumerate().map(|(at, (file, _))| (name(file), at)).collect(),
    };
    let copies = [(name("greatswords.png"), name("abc_greatswords.png")), (name("greatswords_mask1.png"), name("abc_greatswords_mask1.png"))];
    let written = |art: Option<&Art>| {
        file_copy_entries(&mut context(), art, &copies, "source", "source_path")
            .iter()
            .map(|entry| (entry.table.name.clone(), entry.table.raw.as_ref().unwrap().to_vec(), entry.table.file_size))
            .collect::<Vec<_>>()
    };
    let expected = |file: &str| {
        let bytes = format!("bytes:{file}").into_bytes();
        let size = bytes.len() as u32;
        (name(&format!("abc_{file}")), bytes, size)
    };
    // Each file is read from its own pack.
    let both = art(&[("greatswords.png", &own), ("greatswords_mask1.png", &ui)]);
    assert_eq!(written(Some(&both)), [expected("greatswords.png"), expected("greatswords_mask1.png")]);
    // A file no pack holds, one its pack does not contain and a pack that does not open are left out.
    assert!(written(Some(&art(&[]))).is_empty());
    assert_eq!(written(Some(&art(&[("greatswords.png", &own), ("greatswords_mask1.png", &own)]))), [expected("greatswords.png")]);
    assert_eq!(written(Some(&art(&[("greatswords.png", &corrupt), ("greatswords_mask1.png", &ui)]))), [expected("greatswords_mask1.png")]);
    std::fs::remove_dir_all(folder).unwrap();
}
