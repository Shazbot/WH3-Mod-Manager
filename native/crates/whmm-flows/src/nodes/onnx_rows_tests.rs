//! Port of `test/nodeGraph/onnxRows.node.test.ts`.
use super::*;
use crate::nodes::onnx_flow::OutputMode;
use crate::nodes::tableops::schema_of;

fn table(name: &str, columns: &[(&str, &str)], rows: &[&[&str]]) -> Arc<TableEntry> {
    let fields = columns
        .iter()
        .enumerate()
        .map(|(index, (column, ty))| obj([("name", Json::Str(column.to_string())), ("field_type", Json::Str(ty.to_string())), ("is_key", Json::Bool(index == 0))]))
        .collect();
    let schema = schema_of(obj([("version", Json::Num(1.0)), ("fields", Json::Arr(fields))])).unwrap();
    let cells = rows
        .iter()
        .flat_map(|row| {
            row.iter().zip(columns).map(|(value, (column, ty))| {
                let (resolved, fields) = parse_edited_cell_value(ty, value).unwrap();
                SynthCell(obj([("name", Json::Str(column.to_string())), ("resolvedKeyValue", Json::Str(resolved)), ("fields", fields)]))
            })
        })
        .collect();
    Arc::new(TableEntry {
        name: name.to_string(),
        file_name: format!("db\\{name}\\test"),
        source_name: "test.pack".to_string(),
        source_path: "test.pack".to_string(),
        table: Arc::new(PackedTable::hand_built(format!("db\\{name}\\test"), Some(schema), cells)),
        adjusted: None,
        output: None,
    })
}

const KEY_LINK: [(&str, &str); 2] = [("key", "StringU8"), ("link", "StringU8")];
const KEY_DAMAGE: [(&str, &str); 2] = [("key", "StringU8"), ("damage", "I32")];

fn step(table: &str, target: &str) -> JoinStep {
    JoinStep { table_name: table.to_string(), column: "link".to_string(), target_table: target.to_string(), target_column: "key".to_string() }
}

struct Fixture {
    input: Vec<Arc<TableEntry>>,
    linked: Vec<Arc<TableEntry>>,
    models: Vec<ModelDefinition>,
    bindings: HashMap<String, OutputBinding>,
    predictions: HashMap<String, Vec<f32>>,
    identity: &'static str,
    reuse: bool,
}

fn model(key: &str, column: &str) -> ModelDefinition {
    ModelDefinition { key: key.to_string(), file: None, constant: None, default_table_name: "linked_tables".to_string(), default_column: column.to_string() }
}

fn fixture() -> Fixture {
    let binding = OutputBinding {
        enabled: true,
        table_name: "linked_tables".to_string(),
        column: "damage".to_string(),
        path: vec![step("roots_tables", "linked_tables")],
        mode: OutputMode::Delta,
        strength: None,
        round_prediction: false,
    };
    Fixture {
        input: vec![table("roots_tables", &KEY_LINK, &[&["a", "shared"], &["b", "shared"]])],
        linked: vec![table("linked_tables", &KEY_DAMAGE, &[&["shared", "10"]])],
        models: vec![model("prediction", "damage")],
        bindings: HashMap::from([("prediction".to_string(), binding)]),
        predictions: HashMap::from([("prediction".to_string(), vec![2.4, 4.6])]),
        identity: "flow/node",
        reuse: true,
    }
}

fn unique_fixture() -> Fixture {
    Fixture {
        input: vec![table("roots_tables", &KEY_LINK, &[&["a", "one"], &["b", "two"]])],
        linked: vec![table("linked_tables", &KEY_DAMAGE, &[&["one", "10"], &["two", "20"]])],
        ..fixture()
    }
}

type Rows = Vec<Vec<String>>;

fn rows(entry: &TableEntry) -> Rows {
    chunk_rows(entry).iter().map(|row| row.iter().map(|cell| entry.table.resolved(cell)).collect()).collect()
}

fn column(entry: &TableEntry, index: usize) -> Vec<String> {
    rows(entry).into_iter().map(|row| row[index].clone()).collect()
}

fn named<'a>(tables: &'a [Arc<TableEntry>], name: &str) -> &'a TableEntry {
    tables.iter().find(|table| table.name == name).unwrap()
}

fn strings(rows: &[&[&str]]) -> Rows {
    rows.iter().map(|row| row.iter().map(|value| value.to_string()).collect()).collect()
}

impl Fixture {
    fn apply(&self) -> Res<Vec<Arc<TableEntry>>> {
        apply_predictions(&ApplyRequest {
            input: &self.input,
            root_table_name: "roots_tables",
            models: &self.models,
            bindings: &self.bindings,
            predictions: &self.predictions,
            linked: &self.linked,
            collision: &self.linked,
            strength: 1.0,
            clone_identity: self.identity,
            reuse_existing_keys: self.reuse,
        })
    }

    fn ok(&self) -> Vec<Arc<TableEntry>> {
        self.apply().unwrap()
    }

    fn predict(mut self, values: &[f32]) -> Fixture {
        self.predictions.insert("prediction".to_string(), values.to_vec());
        self
    }

    fn binding(&mut self) -> &mut OutputBinding {
        self.bindings.get_mut("prediction").unwrap()
    }

    fn sources(&self) -> Vec<Rows> {
        self.input.iter().chain(&self.linked).map(|table| rows(table)).collect()
    }
}

#[test]
fn unshared_keys_are_reused_and_the_sources_are_left_alone() {
    let request = unique_fixture();
    let original = request.sources();
    let result = request.ok();
    assert_eq!(column(&result[0], 1), ["one", "two"]);
    assert_eq!(rows(&result[1]), strings(&[&["one", "12"], &["two", "25"]]));
    assert_eq!(request.sources(), original);
}

#[test]
fn reuse_can_be_turned_off() {
    let result = Fixture { reuse: false, ..unique_fixture() }.ok();
    let links = column(&result[0], 1);
    assert!(!links.contains(&"one".to_string()) && !links.contains(&"two".to_string()), "{links:?}");
    assert_eq!(column(&result[1], 1), ["12", "25"]);
}

#[test]
fn several_models_on_one_row_count_as_one_owner() {
    let columns = [("key", "StringU8"), ("damage", "I32"), ("armour", "I32")];
    let mut request = fixture();
    request.input = vec![table("roots_tables", &KEY_LINK, &[&["a", "one"]])];
    request.linked = vec![table("linked_tables", &columns, &[&["one", "10", "20"]])];
    request.models.push(model("armour", "armour"));
    let armour = OutputBinding { column: "armour".to_string(), ..request.bindings["prediction"].clone() };
    request.bindings.insert("armour".to_string(), armour);
    request.predictions = HashMap::from([("prediction".to_string(), vec![2.0]), ("armour".to_string(), vec![3.0])]);
    assert_eq!(rows(&request.ok()[1]), strings(&[&["one", "12", "23"]]));
}

#[test]
fn unique_keys_are_reused_and_shared_ones_cloned_in_the_same_table() {
    let mut request = unique_fixture().predict(&[2.4, 4.6, 7.2]);
    request.input = vec![table("roots_tables", &KEY_LINK, &[&["a", "one"], &["b", "two"], &["c", "two"]])];
    let result = request.ok();
    let links = column(&result[0], 1);
    assert_eq!(links[0], "one");
    assert!(!links[1..].contains(&"two".to_string()));
    assert_eq!(links.iter().collect::<HashSet<_>>().len(), 3);
    assert_eq!(column(&result[1], 1), ["12", "25", "27"]);
}

#[test]
fn reused_keys_carried_in_the_input_are_not_duplicated() {
    let mut request = unique_fixture();
    request.input.push(request.linked[0].clone());
    let result = request.ok();
    let output: Rows = result.iter().filter(|table| table.name == "linked_tables").flat_map(|table| rows(table)).collect();
    assert_eq!(output, strings(&[&["one", "12"], &["two", "25"]]));
}

#[test]
fn unique_intermediate_keys_are_kept_and_their_shared_child_cloned() {
    let mut request = fixture();
    request.input = vec![table("roots_tables", &KEY_LINK, &[&["a", "ma"], &["b", "mb"]])];
    request.linked.push(table("middle_tables", &KEY_LINK, &[&["ma", "shared"], &["mb", "shared"]]));
    request.binding().path = vec![step("roots_tables", "middle_tables"), step("middle_tables", "linked_tables")];
    let result = request.ok();
    assert_eq!(column(&result[0], 1), ["ma", "mb"]);
    let middle = named(&result, "middle_tables");
    assert_eq!(column(middle, 0), ["ma", "mb"]);
    assert_eq!(column(middle, 1), column(named(&result, "linked_tables"), 0));
    assert!(!column(middle, 1).contains(&"shared".to_string()));
}

#[test]
fn a_shared_row_is_protected_even_when_one_root_changes_nothing() {
    let result = fixture().predict(&[2.0, 0.0]).ok();
    let links = column(&result[0], 1);
    assert_ne!(links[0], "shared");
    assert_eq!(links[1], "shared");
    assert_eq!(rows(&result[1]).len(), 1);
}

#[test]
fn a_delta_is_rounded_before_strength() {
    let mut request = fixture().predict(&[2.5, -2.5]);
    request.linked = vec![table("linked_tables", &[("key", "StringU8"), ("damage", "F32")], &[&["shared", "1.25"]])];
    request.binding().round_prediction = true;
    request.binding().strength = Some(Json::Num(0.5));
    assert_eq!(column(&request.ok()[1], 1), ["2.75", "0.25"]);
}

#[test]
fn shared_linked_rows_are_isolated_per_root_and_repeatably() {
    let request = fixture();
    let snapshot = request.sources();
    let result = request.ok();
    assert_eq!(column(&result[0], 0), ["a", "b"]);
    let links = column(&result[0], 1);
    assert_ne!(links[0], links[1]);
    assert_eq!(column(&result[1], 0), links);
    assert_eq!(column(&result[1], 1), ["12", "15"]);
    assert_eq!(request.sources(), snapshot);
    let again = request.ok();
    assert_eq!(result.iter().map(|table| (table.name.clone(), rows(table))).collect::<Vec<_>>(), again.iter().map(|table| (table.name.clone(), rows(table))).collect::<Vec<_>>());
}

#[test]
fn clone_keys_are_scoped_to_the_flow_and_node() {
    let first = column(&fixture().ok()[1], 0)[0].clone();
    assert_ne!(column(&Fixture { identity: "another-flow/node", ..fixture() }.ok()[1], 0)[0], first);
}

#[test]
fn a_zero_strength_output_clones_nothing() {
    let mut request = fixture();
    request.binding().strength = Some(Json::Num(0.0));
    let result = request.ok();
    assert_eq!(result.len(), 1);
    assert_eq!(column(&result[0], 1), ["shared", "shared"]);
}

#[test]
fn non_finite_and_out_of_range_predictions_fail_whole() {
    for value in [f32::INFINITY, f32::NAN, 4_294_967_296.0] {
        assert!(fixture().predict(&[2.4, value]).apply().is_err(), "{value}");
    }
}

#[test]
fn intermediate_rows_are_cloned_when_a_descendant_changes() {
    let mut request = fixture();
    request.input = vec![table("roots_tables", &KEY_LINK, &[&["a", "middle"], &["b", "middle"]])];
    request.linked.push(table("middle_tables", &KEY_LINK, &[&["middle", "shared"]]));
    request.binding().path = vec![step("roots_tables", "middle_tables"), step("middle_tables", "linked_tables")];
    let result = request.ok();
    let middle = named(&result, "middle_tables");
    assert_eq!(column(middle, 0), column(&result[0], 1));
    assert_eq!(column(named(&result, "linked_tables"), 0), column(middle, 1));
    assert_eq!(column(middle, 0).into_iter().collect::<HashSet<_>>().len(), 2);
}
