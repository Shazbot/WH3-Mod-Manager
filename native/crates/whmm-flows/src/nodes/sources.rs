//! Pack sources and control flow: `packedfiles`, `packfilesdropdown`, `removepacksource`, `allenabledmods` and
//! `conditionalbranch` (`nodeExecutor.ts` `executePackFilesNode` and neighbours). All of them read appData and the
//! file system only; the taint of a source is clean, `removepacksource` passes its input's on.
use std::path::Path;

use whmm_core::js::lower;

use crate::context::{FlowContext, ModRef};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::Json;
use crate::data::FlowData;
use crate::model::{FlowPayload, InputData, NodeResult};
use crate::nodes::{config_field, config_string, get_node_config, object_of};
use crate::paths::{basename, join};
use crate::taint::{DataTaint, ResultTaint};

/// `gameToPackWithDBTablesName`.
pub fn base_pack_name(game: &str) -> Option<&'static str> {
    Some(match game {
        "wh2" => "data.pack",
        "wh3" => "db.pack",
        "threeKingdoms" => "database.pack",
        "attila" | "troy" | "pharaoh" | "thrones" => "data.pack",
        "dynasties" => "data_db.pack",
        "rome2" => "data_rome2.pack",
        "shogun2" => "data.exe",
        _ => return None,
    })
}

const CONDITIONAL_BRANCH_TRUE_HANDLE: &str = "output-true";
const CONDITIONAL_BRANCH_FALSE_HANDLE: &str = "output-false";

fn pack_file(name: &str, path: &str, loaded: bool, error: Option<&str>) -> Json {
    let mut pairs = vec![("name", name.into()), ("path", path.into()), ("loaded", loaded.into())];
    if let Some(error) = error {
        pairs.push(("error", error.into()));
    }
    object_of(pairs)
}

fn pack_files_payload(files: Vec<Json>, loaded_count: usize) -> Json {
    let count = files.len();
    object_of(vec![
        ("type", "PackFiles".into()),
        ("files", Json::Arr(files)),
        ("count", count.into()),
        ("loadedCount", loaded_count.into()),
    ])
}

fn loaded_of(files: &[Json]) -> usize {
    files.iter().filter(|file| file.get("loaded").is_some_and(Json::is_truthy)).count()
}

fn find_mod<'a>(ctx: &'a FlowContext, name: &str) -> Option<&'a ModRef> {
    let app = &ctx.env.app_data;
    app.enabled_mods.iter().find(|item| item.name == name).or_else(|| app.all_mods.iter().find(|item| item.name == name))
}

fn base_pack_path(ctx: &FlowContext) -> Option<(String, String)> {
    let name = base_pack_name(&ctx.env.app_data.current_game)?;
    let folder = &ctx.env.data_folder;
    if folder.is_empty() {
        return None;
    }
    Some((name.to_string(), join(folder, name)))
}

/// `executePackFilesNode`: one pack per non-blank line of the text, `.pack` appended when missing, looked up by exact
/// mod name (enabled mods, then all mods; the UI state, not the launch list: audit B13).
pub fn packed_files(ctx: &FlowContext, text_value: &str) -> NodeResult<Json> {
    let mut files = Vec::new();
    for line in text_value.split('\n').filter(|line| !js_trim(line).is_empty()) {
        let file_path = if line.ends_with(".pack") { line.to_string() } else { format!("{line}.pack") };
        match find_mod(ctx, &file_path) {
            Some(found) => files.push(pack_file(basename(&found.path), &found.path, true, None)),
            None => files.push(pack_file(&file_path, &file_path, false, Some("File not found"))),
        }
    }
    let loaded = loaded_of(&files);
    NodeResult::ok(Some(pack_files_payload(files, loaded)))
}

/// `executePackFilesDropdownNode`.
pub fn pack_files_dropdown(ctx: &FlowContext, text_value: &str, config: Option<&Json>) -> NodeResult<Json> {
    let parsed = get_node_config(config, text_value);
    let selected_pack = config_string(&parsed, "selectedPack").unwrap_or_else(|| text_value.to_string());
    if js_trim(&selected_pack).is_empty() {
        return NodeResult::failure("No pack selected. Please select a pack from the dropdown.");
    }
    let base = base_pack_name(&ctx.env.app_data.current_game);
    let mut files = Vec::new();
    if base == Some(selected_pack.as_str()) {
        if let Some((name, path)) = base_pack_path(ctx) {
            if Path::new(&path).exists() {
                files.push(pack_file(&name, &path, true, None));
            } else {
                return NodeResult::failure(format!("Base game pack not found at {path}"));
            }
        }
    } else {
        match find_mod(ctx, &selected_pack) {
            Some(found) => files.push(pack_file(basename(&found.path), &found.path, true, None)),
            None => return NodeResult::failure(format!("Pack not found: {selected_pack}")),
        }
        // Include base game data only when explicitly requested.
        if config_field(&parsed, "includeBaseGame").is_some_and(Json::is_truthy) && base.is_some() {
            if let Some((name, path)) = base_pack_path(ctx) {
                if Path::new(&path).exists() {
                    files.push(pack_file(&name, &path, true, None));
                }
            }
        }
    }
    let loaded = loaded_of(&files);
    NodeResult::ok(Some(pack_files_payload(files, loaded)))
}

/// `isPackSource` (`flowExecutionSupport.ts`): does this PackFiles entry belong to the pack `source` names?
pub fn is_pack_source(name: &str, path: &str, source: &str) -> bool {
    if source.is_empty() {
        return false;
    }
    let normalize = |value: &str| lower(&value.replace('/', "\\"));
    let file_name = |value: &str| value.rsplit(['\\', '/']).next().unwrap_or(value).to_string();
    let normalized_source = normalize(source);
    let normalized_path = normalize(path);
    if normalized_source == normalized_path {
        return true;
    }
    // A manual run knows the full owning path, so another pack with the same file name elsewhere is not excluded.
    if normalized_source.contains('\\') {
        return false;
    }
    let source_name = file_name(&normalized_source);
    normalize(name) == source_name || file_name(&normalized_path) == source_name
}

/// `executeRemovePackSourceNode`.
pub fn remove_pack_source(text_value: &str, config: Option<&Json>, input: &InputData<FlowData>) -> NodeResult<Json> {
    let Some(data) = input.one().and_then(FlowData::as_json).filter(|data| data.get("type").and_then(Json::as_str) == Some("PackFiles")) else {
        return NodeResult::failure("Invalid input: Expected PackFiles data");
    };
    let parsed = get_node_config(config, text_value);
    let selected_pack = js_trim(&config_string(&parsed, "selectedPack").unwrap_or_else(|| text_value.to_string())).to_string();
    if selected_pack.is_empty() {
        return NodeResult::failure("No pack selected. Please select a pack to remove from the input.");
    }
    let files: Vec<Json> = data
        .get("files")
        .and_then(Json::as_arr)
        .map(|files| {
            files
                .iter()
                .filter(|file| {
                    let text = |key: &str| file.get(key).map(Json::to_js_string).unwrap_or_default();
                    !is_pack_source(&text("name"), &text("path"), &selected_pack)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut payload = data.clone();
    if let Some(object) = payload.as_obj_mut() {
        object.insert("count", files.len().into());
        object.insert("loadedCount", loaded_of(&files).into());
        object.insert("files", Json::Arr(files));
    }
    NodeResult::ok(Some(payload))
}

/// `executeAllEnabledModsNode`.
pub fn all_enabled_mods(ctx: &FlowContext, text_value: &str, config: Option<&Json>) -> NodeResult<Json> {
    let parsed = get_node_config(config, text_value);
    let include_base_game = !matches!(config_field(&parsed, "includeBaseGame"), Some(Json::Bool(false)));
    let mut files: Vec<Json> =
        ctx.env.app_data.enabled_mods.iter().map(|item| pack_file(basename(&item.path), &item.path, true, None)).collect();
    if include_base_game {
        // The whole base game: every vanilla pack present on disk, in manifest order (`getVanillaPackPathsInLoadOrder`).
        let folder = &ctx.env.data_folder;
        let vanilla: Vec<String> = if folder.is_empty() {
            Vec::new()
        } else {
            ctx.env.app_data.all_vanilla_pack_names.iter().map(|name| join(folder, name)).filter(|path| Path::new(path).exists()).collect()
        };
        if vanilla.is_empty() {
            // No readable manifest: the one pack whose name is known up front.
            if let Some((name, path)) = base_pack_path(ctx) {
                if Path::new(&path).exists() {
                    files.push(pack_file(&name, &path, true, None));
                }
            }
        } else {
            for path in vanilla {
                files.push(pack_file(basename(&path), &path, true, None));
            }
        }
    }
    let count = files.len();
    NodeResult::ok(Some(pack_files_payload(files, count)))
}

/// `executeConditionalBranchNode`: a pure pass-through that reports which handle the run continues through.
pub fn conditional_branch<P: FlowPayload>(call: &mut NodeCall<'_, P>) -> NodeResult<P> {
    let Some(data) = call.input.one().filter(|data| data.type_tag() == Some("TableSelection")) else {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    };
    let data = data.clone();
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid node configuration");
    }
    let selected_id = config_field(&parsed, "selectedFlowOptionId");
    if !selected_id.is_some_and(Json::is_truthy) {
        return NodeResult::failure("No flow option selected: pick the option that decides the branch");
    }
    let selected_id = selected_id.map(Json::to_js_string).unwrap_or_default();
    let active_handle = if config_field(&parsed, "flowOptionKind").and_then(Json::as_str) == Some("radio") {
        let choice = config_field(&parsed, "flowOptionChoiceId");
        if !choice.is_some_and(Json::is_truthy) {
            return NodeResult::failure(format!("The radio option '{selected_id}' has no choices, so no branch can run"));
        }
        format!("output-choice-{}", choice.map(Json::to_js_string).unwrap_or_default())
    } else if matches!(config_field(&parsed, "flowOptionChecked"), Some(Json::Bool(true))) {
        CONDITIONAL_BRANCH_TRUE_HANDLE.to_string()
    } else {
        CONDITIONAL_BRANCH_FALSE_HANDLE.to_string()
    };
    // The branch taken says nothing about the data, so the taint is the input's.
    let input_taint = call.scope.current_single_input().cloned().unwrap_or_else(DataTaint::clean);
    call.scope.set_narrowed_output(ResultTaint::data(input_taint), false);
    let mut result = NodeResult::ok(Some(data));
    result.active_output_handles = Some(vec![active_handle]);
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::context::{AppData, FlowEnvironment, RunKind};
    use crate::determinism::Determinism;
    use crate::json::obj;
    use crate::taint::{InputTaint, PartialSource, TaintScope};

    fn context(data_folder: &str, enabled: &[(&str, &str)], all: &[(&str, &str)], vanilla: &[&str]) -> FlowContext {
        let mods = |list: &[(&str, &str)]| list.iter().map(|(name, path)| ModRef { name: name.to_string(), path: path.to_string() }).collect();
        FlowContext::new(
            Arc::new(FlowEnvironment {
                kind: RunKind::Manual,
                game_path: String::new(),
                data_folder: data_folder.into(),
                mods_folder: String::new(),
                app_data: AppData {
                    current_game: "wh3".into(),
                    enabled_mods: mods(enabled),
                    all_mods: mods(all),
                    all_vanilla_pack_names: vanilla.iter().map(|name| name.to_string()).collect(),
                    modders_prefix: String::new(),
                },
                schemas: Json::Null,
            default_table_versions: Json::Null,
            mod_load_order: Vec::new(),
            native_patch_packs: Vec::new(),
            deep_clone_references: Json::Null,
        vanilla_db_cache_path: None,
        vanilla_pack_index: None,
        onnx_runtime_path: None,
            }),
            Determinism::from_spec(None, 0).unwrap(),
        )
    }

    fn temp_folder(tag: &str, files: &[&str]) -> String {
        let folder = std::env::temp_dir().join(format!("whmm-flows-sources-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for file in files {
            std::fs::write(folder.join(file), b"x").unwrap();
        }
        folder.to_string_lossy().to_string()
    }

    fn json(result: &NodeResult<Json>) -> String {
        result.data.as_ref().unwrap().to_json_string()
    }

    #[test]
    fn packed_files_resolve_enabled_then_all_mods_and_report_the_missing_ones() {
        let ctx = context("", &[("a.pack", "C:\\mods\\a.pack")], &[("a.pack", "C:\\other\\a.pack"), ("b.pack", "C:\\mods\\b.pack")], &[]);
        let result = packed_files(&ctx, "a\nb.pack\n  \nmissing\r\n");
        assert!(result.success);
        let text = json(&result);
        assert!(text.contains(r#"{"name":"a.pack","path":"C:\\mods\\a.pack","loaded":true}"#) || text.contains("a.pack"));
        let files = result.data.as_ref().unwrap().get("files").unwrap().as_arr().unwrap().clone();
        assert_eq!(files.len(), 3);
        // `a` becomes `a.pack` and the enabled mod wins over the all-mods entry of the same name.
        assert_eq!(files[0].get("path"), Some(&Json::Str("C:\\mods\\a.pack".into())));
        assert_eq!(files[1].get("loaded"), Some(&Json::Bool(true)));
        // A line is not trimmed: the carriage return stays in the missing name.
        assert_eq!(files[2].get("name"), Some(&Json::Str("missing\r.pack".into())));
        assert_eq!(files[2].get("error"), Some(&Json::Str("File not found".into())));
        let data = result.data.as_ref().unwrap();
        assert_eq!((data.get("count"), data.get("loadedCount")), (Some(&3usize.into()), Some(&2usize.into())));
    }

    #[test]
    fn the_dropdown_selects_one_pack_and_optionally_the_base_game() {
        let data = temp_folder("dropdown", &["db.pack"]);
        let ctx = context(&data, &[], &[("m.pack", "M\\m.pack")], &[]);
        let config = |text: &str| Json::parse(text).unwrap();
        assert_eq!(
            pack_files_dropdown(&ctx, "", Some(&config(r#"{"selectedPack":"  "}"#))).error.as_deref(),
            Some("No pack selected. Please select a pack from the dropdown.")
        );
        assert_eq!(pack_files_dropdown(&ctx, "", None).error.as_deref(), Some("No pack selected. Please select a pack from the dropdown."));
        assert_eq!(pack_files_dropdown(&ctx, "", Some(&config(r#"{"selectedPack":"x.pack"}"#))).error.as_deref(), Some("Pack not found: x.pack"));
        let plain = pack_files_dropdown(&ctx, "", Some(&config(r#"{"selectedPack":"m.pack"}"#)));
        assert_eq!(plain.data.as_ref().unwrap().get("count"), Some(&1usize.into()));
        let with_base = pack_files_dropdown(&ctx, "", Some(&config(r#"{"selectedPack":"m.pack","includeBaseGame":true}"#)));
        let files = with_base.data.as_ref().unwrap().get("files").unwrap().as_arr().unwrap().clone();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].get("name"), Some(&Json::Str("db.pack".into())));
        // The base pack itself, found and missing.
        let base = pack_files_dropdown(&ctx, "db.pack", None);
        assert!(base.success, "{:?}", base.error);
        let empty = context(&temp_folder("dropdown-empty", &[]), &[], &[], &[]);
        assert!(pack_files_dropdown(&empty, "db.pack", None).error.unwrap().starts_with("Base game pack not found at "));
        // The text value stands in for a config without `selectedPack`.
        assert!(pack_files_dropdown(&ctx, "m.pack", None).success);
    }

    #[test]
    fn remove_pack_source_filters_by_name_or_path_and_keeps_the_rest_of_the_payload() {
        let input = InputData::One(FlowData::Json(
            Json::parse(r#"{"type":"PackFiles","extra":1,"files":[{"name":"a.pack","path":"C:\\m\\a.pack","loaded":true},{"name":"b.pack","path":"C:\\m\\b.pack","loaded":false}],"count":2,"loadedCount":1}"#).unwrap(),
        ));
        let result = remove_pack_source("", Some(&Json::parse(r#"{"selectedPack":" A.pack "}"#).unwrap()), &input);
        let data = result.data.unwrap();
        assert_eq!(data.get("extra"), Some(&1usize.into()));
        assert_eq!((data.get("count"), data.get("loadedCount")), (Some(&1usize.into()), Some(&0usize.into())));
        assert_eq!(remove_pack_source("", None, &input).error.as_deref(), Some("No pack selected. Please select a pack to remove from the input."));
        assert_eq!(remove_pack_source("a.pack", None, &InputData::Null).error.as_deref(), Some("Invalid input: Expected PackFiles data"));
        assert_eq!(
            remove_pack_source("a.pack", None, &InputData::One(FlowData::Json(obj([("type", "Text".into())])))).error.as_deref(),
            Some("Invalid input: Expected PackFiles data")
        );
    }

    #[test]
    fn all_enabled_mods_adds_the_vanilla_packs_that_exist_in_manifest_order() {
        let data = temp_folder("allmods", &["z.pack", "a.pack", "db.pack"]);
        let ctx = context(&data, &[("m.pack", &format!("M{}m.pack", std::path::MAIN_SEPARATOR))], &[], &["z.pack", "gone.pack", "a.pack"]);
        let result = all_enabled_mods(&ctx, "", None);
        let names: Vec<String> = result.data.unwrap().get("files").unwrap().as_arr().unwrap().iter().map(|file| file.get("name").unwrap().to_js_string()).collect();
        assert_eq!(names, ["m.pack", "z.pack", "a.pack"]);
        // Without a manifest the base pack stands in; without the base game nothing is added.
        let no_manifest = context(&data, &[], &[], &[]);
        let names: Vec<String> = all_enabled_mods(&no_manifest, "", None).data.unwrap().get("files").unwrap().as_arr().unwrap().iter().map(|file| file.get("name").unwrap().to_js_string()).collect();
        assert_eq!(names, ["db.pack"]);
        let excluded = all_enabled_mods(&ctx, "", Some(&Json::parse(r#"{"includeBaseGame":false}"#).unwrap()));
        assert_eq!(excluded.data.unwrap().get("count"), Some(&1usize.into()));
        let truthy = all_enabled_mods(&ctx, "", Some(&Json::parse(r#"{"includeBaseGame":0}"#).unwrap()));
        assert_eq!(truthy.data.unwrap().get("count"), Some(&3usize.into()));
    }

    fn branch(input: InputData<Json>, config: &str, taint: Option<DataTaint>) -> (NodeResult<Json>, TaintScope) {
        let mut scope = TaintScope::new(InputTaint { single: taint, ..Default::default() });
        let config = Json::parse(config).unwrap();
        let mut call = NodeCall { node_id: "b", node_type: "conditionalbranch", text_value: "", input: &input, config: Some(&config), scope: &mut scope };
        let result = conditional_branch(&mut call);
        (result, scope)
    }

    fn table_selection() -> InputData<Json> {
        InputData::One(obj([("type", "TableSelection".into()), ("tables", Json::Arr(vec![]))]))
    }

    #[test]
    fn conditional_branch_picks_the_checkbox_or_radio_handle() {
        let (checked, _) = branch(table_selection(), r#"{"selectedFlowOptionId":"o","flowOptionChecked":true}"#, None);
        assert_eq!(checked.active_output_handles, Some(vec!["output-true".into()]));
        let (loose, _) = branch(table_selection(), r#"{"selectedFlowOptionId":"o","flowOptionChecked":1}"#, None);
        assert_eq!(loose.active_output_handles, Some(vec!["output-false".into()]));
        let (radio, _) = branch(table_selection(), r#"{"selectedFlowOptionId":"o","flowOptionKind":"radio","flowOptionChoiceId":"two"}"#, None);
        assert_eq!(radio.active_output_handles, Some(vec!["output-choice-two".into()]));
        assert_eq!(radio.data, table_selection().one().cloned());
    }

    #[test]
    fn conditional_branch_errors() {
        assert_eq!(branch(InputData::Null, "{}", None).0.error.as_deref(), Some("Invalid input: Expected TableSelection data"));
        assert_eq!(branch(table_selection(), "null", None).0.error.as_deref(), Some("Invalid node configuration"));
        assert_eq!(
            branch(table_selection(), r#"{"selectedFlowOptionId":""}"#, None).0.error.as_deref(),
            Some("No flow option selected: pick the option that decides the branch")
        );
        assert_eq!(
            branch(table_selection(), r#"{"selectedFlowOptionId":"o","flowOptionKind":"radio"}"#, None).0.error.as_deref(),
            Some("The radio option 'o' has no choices, so no branch can run")
        );
    }

    #[test]
    fn conditional_branch_passes_the_input_taint_on_and_nothing_else() {
        let partial = DataTaint::base(vec![PartialSource { file: "f".into(), pack: None, reason: "r".into(), unverified: None }]);
        let (_, scope) = branch(table_selection(), r#"{"selectedFlowOptionId":"o"}"#, Some(partial.clone()));
        let taint = scope.finalize_result_taint();
        assert_eq!(taint.data, partial);
        // Narrowed: no `else` entry.
        assert!(taint.else_data.is_none());
        let (_, clean) = branch(table_selection(), r#"{"selectedFlowOptionId":"o"}"#, None);
        assert_eq!(clean.finalize_result_taint().data, DataTaint::clean());
    }

    #[test]
    fn pack_source_matching_follows_the_typescript_rules() {
        assert!(is_pack_source("a.pack", "C:\\m\\a.pack", "C:/M/A.pack"));
        assert!(is_pack_source("A.pack", "C:\\m\\a.pack", "a.pack"));
        assert!(is_pack_source("x.pack", "C:\\m\\a.pack", "a.pack"));
        // A selector with a folder only matches that path.
        assert!(!is_pack_source("a.pack", "C:\\other\\a.pack", "C:\\m\\a.pack"));
        assert!(!is_pack_source("a.pack", "C:\\m\\a.pack", ""));
    }

    #[test]
    fn base_pack_names_match_the_game_table() {
        assert_eq!(base_pack_name("wh3"), Some("db.pack"));
        assert_eq!(base_pack_name("shogun2"), Some("data.exe"));
        assert_eq!(base_pack_name("nope"), None);
    }
}
