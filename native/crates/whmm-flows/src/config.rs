//! A node's config as the executor gets it: `prepareNodeConfig` (`launchFlows.ts`, the launch hop) and
//! `serializeNodeConfigForExecution` (`nodeGraphExecutor.ts`, the manual-run hop). Both build the same object per node
//! type, so one table drives them; the two differences are the dropdown nodes below.
use crate::json::{Json, JsonObject};
use crate::model::SerializedNode;

/// How one config field reads its node data field.
enum Field {
    /// `data.src || default`.
    Or(&'static str, Json),
    /// `data.src ?? default`.
    Nullish(&'static str, Json),
    /// `data.src !== false`.
    NotFalse(&'static str),
    /// `data.src === true`.
    IsTrue(&'static str),
    /// `data.src` as it is (an undefined field is left out).
    Raw(&'static str),
    /// `data.src === "standalone" ? "standalone" : "bundle"`.
    OnnxMode(&'static str),
}

fn s(text: &str) -> Json {
    Json::Str(text.to_string())
}
fn arr() -> Json {
    Json::Arr(Vec::new())
}
fn object() -> Json {
    Json::Obj(JsonObject::new())
}

use Field::{IsTrue, NotFalse, Nullish, OnnxMode, Or, Raw};

/// The config object of a node type, as `(key, how to read it)` in the order of the TypeScript object literal.
/// `None`: the type has no object config (its config is `data.textValue`).
fn fields(node_type: &str, for_prepare: bool) -> Option<Vec<(&'static str, Field)>> {
    Some(match node_type {
        "packfilesdropdown" => vec![
            ("selectedPack", Or("selectedPack", s(""))),
            ("includeBaseGame", Nullish("includeBaseGame", Json::Bool(false))),
        ],
        "removepacksource" => vec![("selectedPack", Or("selectedPack", s("")))],
        // The launch hop wraps the table in an object; the manual hop sends the bare string.
        "tableselectiondropdown" if for_prepare => vec![("selectedTable", Or("selectedTable", s("")))],
        "columnselectiondropdown" if for_prepare => vec![
            ("selectedColumn", Or("selectedColumn", s(""))),
            ("DBNameToDBVersions", Or("DBNameToDBVersions", object())),
        ],
        "groupbycolumns" => vec![
            ("column1", Or("selectedColumn1", s(""))),
            ("column2", Or("selectedColumn2", s(""))),
            ("onlyForMultiple", Or("onlyForMultiple", Json::Bool(false))),
        ],
        "filter" => vec![("filters", Or("filters", arr()))],
        "multifilter" => vec![
            ("selectedColumn", Or("selectedColumn", s(""))),
            ("splitValues", Or("splitValues", arr())),
        ],
        "referencelookup" => vec![
            ("selectedReferenceTable", Or("selectedReferenceTable", s(""))),
            ("includeBaseGame", NotFalse("includeBaseGame")),
        ],
        "reversereferencelookup" => vec![
            ("selectedReverseTable", Or("selectedReverseTable", s(""))),
            ("includeBaseGame", NotFalse("includeBaseGame")),
            ("connectedTableName", Or("connectedTableName", s(""))),
        ],
        "groupedcolumnstotext" => {
            vec![("pattern", Or("pattern", s("{0}: {1}"))), ("joinSeparator", Or("joinSeparator", s("\\n")))]
        }
        "savechanges" => vec![
            ("packName", Or("packName", s(""))),
            ("packedFileName", Or("packedFileName", s(""))),
            ("additionalConfig", Or("textValue", s(""))),
            ("flowExecutionId", Or("flowExecutionId", s(""))),
            ("openInWindows", Nullish("openInWindows", Json::Bool(false))),
            ("openInViewer", Nullish("openInViewer", Json::Bool(false))),
            ("saveAsMoviePack", Nullish("saveAsMoviePack", Json::Bool(false))),
        ],
        "textsurround" => {
            vec![("surroundText", Or("textValue", s(""))), ("groupedTextSelection", Or("groupedTextSelection", s("Text")))]
        }
        "appendtext" => vec![
            ("beforeText", Or("beforeText", s(""))),
            ("afterText", Or("afterText", s(""))),
            ("groupedTextSelection", Or("groupedTextSelection", s("Text"))),
        ],
        "allenabledmods" => vec![("includeBaseGame", NotFalse("includeBaseGame"))],
        "indextable" => vec![("indexColumns", Or("indexColumns", arr()))],
        "lookup" => vec![
            ("lookupColumn", Or("lookupColumn", s(""))),
            ("joinType", Or("joinType", s("inner"))),
            ("indexColumns", Or("indexColumns", arr())),
            ("indexJoinColumn", Or("indexJoinColumn", s(""))),
        ],
        "extracttable" => vec![("tablePrefix", Or("tablePrefix", s("")))],
        "aggregatenested" => vec![
            ("aggregateColumn", Or("aggregateColumn", s(""))),
            ("aggregateType", Or("aggregateType", s("min"))),
            ("filterColumn", Or("filterColumn", s(""))),
            ("filterOperator", Or("filterOperator", s("equals"))),
            ("filterValue", Or("filterValue", s(""))),
        ],
        "generaterows" | "generaterowsschema" => vec![
            ("transformations", Or("transformations", arr())),
            ("outputTables", Or("outputTables", arr())),
            ("DBNameToDBVersions", Or("DBNameToDBVersions", object())),
            ("customSchemaData", Or("customSchemaData", Json::Null)),
        ],
        "addnewcolumn" => vec![
            ("transformations", Or("transformations", arr())),
            ("DBNameToDBVersions", Or("DBNameToDBVersions", object())),
        ],
        "groupby" => {
            vec![("groupByColumns", Or("groupByColumns", arr())), ("aggregations", Or("aggregations", arr()))]
        }
        "deduplicate" => vec![
            ("dedupeByColumns", Or("dedupeByColumns", arr())),
            ("dedupeAgainstVanilla", Or("dedupeAgainstVanilla", Json::Bool(false))),
        ],
        "dumptotsv" => vec![
            ("filename", Or("filename", s(""))),
            ("openInWindows", Nullish("openInWindows", Json::Bool(false))),
            ("openInViewer", Nullish("openInViewer", Json::Bool(false))),
        ],
        "getcountercolumn" => vec![
            ("selectedTable", Or("selectedTable", s(""))),
            ("selectedColumn", Or("selectedColumn", s(""))),
            ("newColumnName", Or("newColumnName", s(""))),
        ],
        "customschema" => vec![("schemaColumns", Or("schemaColumns", arr()))],
        "readtsvfrompack" => vec![("tsvFileName", Or("tsvFileName", s("")))],
        "nativepatch" => vec![
            ("selectedPackName", Or("selectedPackName", s(""))),
            ("templatePath", Or("templatePath", s(""))),
            ("scalarValues", Or("scalarValues", object())),
            ("scalarOptionBindings", Or("scalarOptionBindings", object())),
            ("tableBindings", Or("tableBindings", arr())),
        ],
        "customrowsinput" => {
            vec![("customRows", Or("customRows", arr())), ("tableName", Or("tableName", s("")))]
        }
        "packfileoperations" => vec![("fileOperations", Or("fileOperations", arr()))],
        "edittextfile" => vec![
            ("textFileRules", Or("textFileRules", arr())),
            ("textFileFormatter", Or("textFileFormatter", s("none"))),
            ("ignoreFlowSourcePack", IsTrue("ignoreFlowSourcePack")),
            ("flowSourcePack", Or("flowSourcePack", s(""))),
        ],
        "editxmlfile" => vec![
            ("targetMode", Or("targetMode", s("path"))),
            ("filePath", Or("filePath", s(""))),
            ("ignoreHierarchy", NotFalse("ignoreHierarchy")),
            ("locatorSteps", Or("locatorSteps", arr())),
            ("action", Or("action", s("setAttributes"))),
            ("attributeEdits", Or("attributeEdits", arr())),
            ("replacementXml", Or("replacementXml", s(""))),
        ],
        "editloctext" => vec![("locRules", Or("locRules", arr()))],
        "removetables" => vec![("tablesToRemove", Or("tablesToRemove", arr()))],
        "conditionalbranch" => vec![
            ("selectedFlowOptionId", Or("selectedFlowOptionId", s(""))),
            ("flowOptionChecked", IsTrue("flowOptionChecked")),
            ("flowOptionKind", Or("flowOptionKind", s("checkbox"))),
            ("flowOptionChoiceId", Or("flowOptionChoiceId", s(""))),
        ],
        "deepclone" => vec![
            ("cloneTree", Raw("cloneTree")),
            ("nameTemplate", Or("nameTemplate", s("{original}{variant}"))),
            ("useModdersPrefix", NotFalse("useModdersPrefix")),
            ("moddersPrefix", Or("moddersPrefix", s(""))),
            ("variantAxes", Or("variantAxes", arr())),
            ("columnOverrides", Or("columnOverrides", arr())),
            ("generateLoc", NotFalse("generateLoc")),
            ("autoFollowReferences", NotFalse("autoFollowReferences")),
        ],
        "onnx" => vec![
            ("mode", OnnxMode("mode")),
            ("selectedPackName", Or("selectedPackName", s(""))),
            ("rootTableName", Or("rootTableName", s("main_units_tables"))),
            ("reuseExistingKeys", NotFalse("reuseExistingKeys")),
            ("modelsDirectory", Or("modelsDirectory", s("onnx_models"))),
            ("modelsManifestPath", Or("modelsManifestPath", s("onnx_models/models.json"))),
            ("preprocessorManifestPath", Or("preprocessorManifestPath", s("onnx_models/preprocessor.json"))),
            ("preprocessorModelPath", Or("preprocessorModelPath", s("onnx_models/preprocessor.onnx"))),
            ("standaloneModelPath", Or("standaloneModelPath", s(""))),
            ("standaloneInputBindings", Or("standaloneInputBindings", object())),
            ("standaloneOutputName", Or("standaloneOutputName", s(""))),
            ("inputBindings", Or("inputBindings", object())),
            ("outputBindings", Or("outputBindings", object())),
            ("strength", Nullish("strength", Json::Num(1.0))),
            ("strengthOptionId", Or("strengthOptionId", s(""))),
        ],
        _ => return None,
    })
}

fn read(node: &SerializedNode, field: &Field) -> Option<Json> {
    let value = |key: &str| node.data_get(key);
    match field {
        Field::Or(key, default) => Some(match value(key) {
            Some(found) if found.is_truthy() => found.clone(),
            _ => default.clone(),
        }),
        Field::Nullish(key, default) => Some(match value(key) {
            Some(found) if !matches!(found, Json::Null) => found.clone(),
            _ => default.clone(),
        }),
        Field::NotFalse(key) => Some(Json::Bool(!matches!(value(key), Some(Json::Bool(false))))),
        Field::IsTrue(key) => Some(Json::Bool(matches!(value(key), Some(Json::Bool(true))))),
        Field::Raw(key) => value(key).cloned(),
        Field::OnnxMode(key) => Some(s(if value(key).and_then(Json::as_str) == Some("standalone") { "standalone" } else { "bundle" })),
    }
}

fn config_object(node: &SerializedNode, for_prepare: bool) -> Option<Json> {
    let table = fields(&node.node_type, for_prepare)?;
    let mut object = JsonObject::new();
    for (key, field) in &table {
        if let Some(value) = read(node, field) {
            object.insert(*key, value);
        }
    }
    Some(Json::Obj(object))
}

/// `prepareNodeConfig`: the config object of a prepared launch flow. `None` is an `undefined` config (a node type with
/// no object config and no `textValue`): the executor then falls back to `serialize_node_config_for_execution`.
pub fn prepare_node_config(node: &SerializedNode) -> Option<Json> {
    if let Some(config) = config_object(node, true) {
        return Some(config);
    }
    node.data_get("textValue").cloned()
}

/// `serializeNodeConfigForExecution`: the text a node without a `nodeConfigs` entry gets.
pub fn serialize_node_config_for_execution(node: &SerializedNode) -> String {
    let text_of = |key: &str| match node.data_get(key) {
        Some(found) if found.is_truthy() => found.to_js_string(),
        _ => String::new(),
    };
    match node.node_type.as_str() {
        "tableselectiondropdown" => text_of("selectedTable"),
        "columnselectiondropdown" => text_of("selectedColumn"),
        _ => match config_object(node, false) {
            Some(config) => config.to_json_string(),
            None => text_of("textValue"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    fn node(text: &str) -> SerializedNode {
        SerializedNode::new(Json::parse(text).unwrap().as_obj().unwrap().clone())
    }

    #[test]
    fn defaults_follow_javascript_or_and_nullish() {
        let packs = node(r#"{"id":"a","type":"packfilesdropdown","data":{"selectedPack":0,"includeBaseGame":null}}"#);
        assert_eq!(serialize_node_config_for_execution(&packs), r#"{"selectedPack":"","includeBaseGame":false}"#);
        let mods = node(r#"{"id":"a","type":"allenabledmods","data":{"includeBaseGame":false}}"#);
        assert_eq!(serialize_node_config_for_execution(&mods), r#"{"includeBaseGame":false}"#);
        let mods = node(r#"{"id":"a","type":"allenabledmods","data":{"includeBaseGame":0}}"#);
        assert_eq!(serialize_node_config_for_execution(&mods), r#"{"includeBaseGame":true}"#);
        let text = node(r#"{"id":"a","type":"groupedcolumnstotext","data":{}}"#);
        assert_eq!(serialize_node_config_for_execution(&text), r#"{"pattern":"{0}: {1}","joinSeparator":"\\n"}"#);
    }

    #[test]
    fn dropdown_nodes_differ_between_the_two_hops() {
        let table = node(r#"{"id":"a","type":"tableselectiondropdown","data":{"selectedTable":"land_units_tables"}}"#);
        assert_eq!(serialize_node_config_for_execution(&table), "land_units_tables");
        assert_eq!(prepare_node_config(&table).unwrap().to_json_string(), r#"{"selectedTable":"land_units_tables"}"#);
        let column = node(r#"{"id":"a","type":"columnselectiondropdown","data":{"selectedColumn":"key"}}"#);
        assert_eq!(serialize_node_config_for_execution(&column), "key");
        assert_eq!(prepare_node_config(&column).unwrap().to_json_string(), r#"{"selectedColumn":"key","DBNameToDBVersions":{}}"#);
    }

    #[test]
    fn nodes_without_an_object_config_use_the_text_value() {
        let typed = node(r#"{"id":"a","type":"packedfiles","data":{"textValue":"x.pack"}}"#);
        assert_eq!(serialize_node_config_for_execution(&typed), "x.pack");
        assert_eq!(prepare_node_config(&typed), Some(Json::Str("x.pack".into())));
        let none = node(r#"{"id":"a","type":"packedfiles","data":{}}"#);
        assert_eq!(serialize_node_config_for_execution(&none), "");
        assert_eq!(prepare_node_config(&none), None);
        let empty = node(r#"{"id":"a","type":"packedfiles","data":{"textValue":""}}"#);
        assert_eq!(prepare_node_config(&empty), Some(Json::Str(String::new())));
    }

    #[test]
    fn savechanges_and_onnx_configs_keep_the_literal_key_order() {
        let save = node(r#"{"id":"a","type":"savechanges","data":{"packName":"p","textValue":"x","openInViewer":true}}"#);
        assert_eq!(
            serialize_node_config_for_execution(&save),
            r#"{"packName":"p","packedFileName":"","additionalConfig":"x","flowExecutionId":"","openInWindows":false,"openInViewer":true,"saveAsMoviePack":false}"#
        );
        let onnx = node(r#"{"id":"a","type":"onnx","data":{"mode":"standalone","strength":0}}"#);
        let text = serialize_node_config_for_execution(&onnx);
        assert!(text.starts_with(r#"{"mode":"standalone","selectedPackName":"","rootTableName":"main_units_tables""#));
        assert!(text.ends_with(r#""strength":0,"strengthOptionId":""}"#));
        let deep = node(r#"{"id":"a","type":"deepclone","data":{}}"#);
        // `cloneTree` is undefined: JSON.stringify leaves it out.
        assert!(serialize_node_config_for_execution(&deep).starts_with(r#"{"nameTemplate":"{original}{variant}","useModdersPrefix":true"#));
    }
}
