//! What the launch reads out of the renderer's loose JSON, and the exact text it emits, for odd input: missing, null,
//! empty, zero, `"false"`, a number as a string, a wrong type. The adapters at the top call the code under test; the
//! inputs and expected texts below them do not depend on how the values are held.

use super::*;
use whmm_core::json::Json;

// ---------------------------------------------------------------------------------------------------------------
// Adapters

fn parse(text: &str) -> Json {
    Json::parse(text).unwrap()
}

/// `name|path|modDirectory|inModding|workshop|sortName`.
fn mod_meaning(text: &str) -> String {
    let m = LaunchMod::from_json(&parse(text));
    format!(
        "{}|{}|{}|{}|{}|{}",
        m.name,
        m.path,
        m.mod_directory,
        m.is_in_modding,
        m.is_workshop,
        native::sort_name(&m)
    )
}

/// The optimizer's `SelectionMod` of a mod, or why its command refuses it (without the position in the JSON text).
fn selection_text(text: &str) -> String {
    match staging::selection_mod(&LaunchMod::from_json(&parse(text))) {
        Ok(selection) => serde_json::to_value(selection).unwrap().to_string(),
        Err(error) => error.message.split(" at line").next().unwrap().to_owned(),
    }
}

fn mode_of(options: &str) -> &'static str {
    LaunchOptions::from_json(&parse(options)).staging_mode
}

fn optimizer_options_text(value: Option<&str>) -> String {
    let value = value.map(parse);
    // Through `Value`, whose keys are sorted.
    serde_json::to_value(staging::normalize_optimizer_options(value.as_ref())).unwrap().to_string()
}

fn event_text(progress: &str) -> String {
    let progress = serde_json::from_str(progress).unwrap();
    serde_json::to_string(&staging::progress_event("r", &progress, staging::EventStatus::Running)).unwrap()
}

/// `userFlowOptions` and `packDataOverwrites` as the flow run (and so the v17 cache key) receives them.
fn flow_option_text(options: &str) -> String {
    let (user, overwrites) = flow::flow_option_values(&LaunchOptions::from_json(&parse(options)));
    let mut both = serde_json::json!({ "userFlowOptions": user, "packDataOverwrites": overwrites });
    both.sort_all_objects();
    both.to_string()
}

// ---------------------------------------------------------------------------------------------------------------
// Inputs and expected texts

const MODS: [&str; 6] = [
    r#"{}"#,
    r#"{"name":null,"path":null,"modDirectory":null,"isInModding":null,"isInData":null,"sourceKind":null,"humanName":null,"workshopId":null,"reqModIdToName":null,"dependencyPacks":null}"#,
    r#"{"name":"","path":"","modDirectory":"","isInModding":"","isInData":"","sourceKind":"","humanName":"","workshopId":""}"#,
    r#"{"name":0,"path":0,"modDirectory":0,"isInModding":0,"isInData":0,"sourceKind":0,"humanName":0,"workshopId":0,"reqModIdToName":0,"dependencyPacks":0}"#,
    r#"{"name":"false","path":"5","modDirectory":"0","isInModding":"false","isInData":"false","sourceKind":"false","humanName":"  x  ","workshopId":"0","reqModIdToName":[["1","a"]],"dependencyPacks":["b"]}"#,
    r#"{"name":[1,2],"path":{"a":1},"modDirectory":true,"isInModding":[],"isInData":{},"sourceKind":1.5,"humanName":"   ","workshopId":{},"reqModIdToName":"s","dependencyPacks":false}"#,
];

const MOD_MEANINGS: [&str; 6] = [
    "|||false|true|",
    "null|null|null|false|true|null",
    "|||false|true|",
    "0|0|0|false|true|0",
    "false|5|0|true|false|x",
    "1,2|[object Object]|true|true|false|1,2",
];

/// One wrong type at a time among the values passed on whole.
const REFUSED: [&str; 5] = [
    r#"{"humanName":5}"#,
    r#"{"workshopId":123}"#,
    r#"{"reqModIdToName":[["1"]]}"#,
    r#"{"dependencyPacks":[1]}"#,
    r#"{"humanName":"n","workshopId":"12","reqModIdToName":[["1","a"]],"dependencyPacks":[]}"#,
];

const REFUSALS: [&str; 5] = [
    "invalid type: integer `5`, expected a string",
    "invalid type: integer `123`, expected a string",
    "invalid length 1, expected a tuple of size 2",
    "invalid type: integer `1`, expected a string",
    "{\"dependencyPacks\":[],\"humanName\":\"n\",\"isInData\":false,\"isInModding\":false,\"modDirectory\":\"\",\"name\":\"\",\"path\":\"\",\"reqModIdToName\":[[\"1\",\"a\"]],\"sourceKind\":\"workshop\",\"workshopId\":\"12\"}",
];

const SELECTIONS: [&str; 6] = [
    "{\"dependencyPacks\":null,\"humanName\":null,\"isInData\":false,\"isInModding\":false,\"modDirectory\":\"\",\"name\":\"\",\"path\":\"\",\"reqModIdToName\":null,\"sourceKind\":\"workshop\",\"workshopId\":null}",
    "{\"dependencyPacks\":null,\"humanName\":null,\"isInData\":false,\"isInModding\":false,\"modDirectory\":\"null\",\"name\":\"null\",\"path\":\"null\",\"reqModIdToName\":null,\"sourceKind\":\"workshop\",\"workshopId\":null}",
    "{\"dependencyPacks\":null,\"humanName\":null,\"isInData\":false,\"isInModding\":false,\"modDirectory\":\"\",\"name\":\"\",\"path\":\"\",\"reqModIdToName\":null,\"sourceKind\":\"workshop\",\"workshopId\":null}",
    "invalid type: integer `0`, expected a sequence",
    "{\"dependencyPacks\":[\"b\"],\"humanName\":\"  x  \",\"isInData\":true,\"isInModding\":true,\"modDirectory\":\"0\",\"name\":\"false\",\"path\":\"5\",\"reqModIdToName\":[[\"1\",\"a\"]],\"sourceKind\":\"false\",\"workshopId\":\"0\"}",
    "invalid type: boolean `false`, expected a sequence",
];

#[test]
fn each_mod_field_is_read_by_its_rule() {
    assert_eq!(MODS.map(mod_meaning), MOD_MEANINGS);
    assert_eq!(MODS.map(selection_text), SELECTIONS);
    assert_eq!(REFUSED.map(selection_text), REFUSALS);
}

#[test]
fn only_the_two_exact_staging_mode_strings_stage() {
    let modes = [
        "null",
        "{}",
        r#"{"workshopModStagingMode":null}"#,
        r#"{"workshopModStagingMode":""}"#,
        r#"{"workshopModStagingMode":0}"#,
        r#"{"workshopModStagingMode":"false"}"#,
        r#"{"workshopModStagingMode":"COPY"}"#,
        r#"{"workshopModStagingMode":"copy"}"#,
        r#"{"workshopModStagingMode":"symlink"}"#,
    ]
    .map(mode_of);
    assert_eq!(
        modes,
        [
            "disabled", "disabled", "disabled", "disabled", "disabled", "disabled", "disabled",
            "copy", "symlink"
        ]
    );
}

const OPTIMIZER_OPTIONS: [Option<&str>; 4] = [
    None,
    Some("null"),
    Some("5"),
    Some(
        r#"{"mergeCompatibleMeshes":"false","shareAtlasesAcrossVmds":0,"optimizeGeometry":false,"atlasAllVmds":true,"scoreAllGameUnits":null,"reportDiagnostics":1,"switchOpaqueAlphaShaders":false,"armyScope":"culture","siblingScope":"x","unknown":true}"#,
    ),
];

const OPTIMIZER_TEXTS: [&str; 4] = [
    "{\"armyScope\":\"subculture\",\"atlasAllVmds\":false,\"buildAtlases\":false,\"compactTextures\":true,\"crossRigidMerges\":true,\"crossRigidOnly\":false,\"downscaleTextures\":true,\"dropUnreadAlpha\":true,\"lodAwareAtlasPlanning\":true,\"mergeCompatibleMeshes\":true,\"optimizeGeometry\":true,\"pruneDeadFiles\":true,\"remakeEditorLods\":true,\"reportDiagnostics\":false,\"scoreAllGameUnits\":false,\"shareAtlasesAcrossVmds\":true,\"sharedTextureRepack\":true,\"siblingScope\":\"model\",\"switchOpaqueAlphaShaders\":true}",
    "{\"armyScope\":\"subculture\",\"atlasAllVmds\":false,\"buildAtlases\":false,\"compactTextures\":true,\"crossRigidMerges\":true,\"crossRigidOnly\":false,\"downscaleTextures\":true,\"dropUnreadAlpha\":true,\"lodAwareAtlasPlanning\":true,\"mergeCompatibleMeshes\":true,\"optimizeGeometry\":true,\"pruneDeadFiles\":true,\"remakeEditorLods\":true,\"reportDiagnostics\":false,\"scoreAllGameUnits\":false,\"shareAtlasesAcrossVmds\":true,\"sharedTextureRepack\":true,\"siblingScope\":\"model\",\"switchOpaqueAlphaShaders\":true}",
    "{\"armyScope\":\"subculture\",\"atlasAllVmds\":false,\"buildAtlases\":false,\"compactTextures\":true,\"crossRigidMerges\":true,\"crossRigidOnly\":false,\"downscaleTextures\":true,\"dropUnreadAlpha\":true,\"lodAwareAtlasPlanning\":true,\"mergeCompatibleMeshes\":true,\"optimizeGeometry\":true,\"pruneDeadFiles\":true,\"remakeEditorLods\":true,\"reportDiagnostics\":false,\"scoreAllGameUnits\":false,\"shareAtlasesAcrossVmds\":true,\"sharedTextureRepack\":true,\"siblingScope\":\"model\",\"switchOpaqueAlphaShaders\":true}",
    "{\"armyScope\":\"culture\",\"atlasAllVmds\":true,\"buildAtlases\":false,\"compactTextures\":true,\"crossRigidMerges\":true,\"crossRigidOnly\":false,\"downscaleTextures\":true,\"dropUnreadAlpha\":true,\"lodAwareAtlasPlanning\":true,\"mergeCompatibleMeshes\":true,\"optimizeGeometry\":false,\"pruneDeadFiles\":true,\"remakeEditorLods\":true,\"reportDiagnostics\":false,\"scoreAllGameUnits\":false,\"shareAtlasesAcrossVmds\":true,\"sharedTextureRepack\":true,\"siblingScope\":\"model\",\"switchOpaqueAlphaShaders\":false}",
];

#[test]
fn optimizer_options_take_only_booleans_and_known_scopes() {
    assert_eq!(
        OPTIMIZER_OPTIONS.map(optimizer_options_text),
        OPTIMIZER_TEXTS
    );
}

const PROGRESS: [&str; 9] = [
    r#"{"phase":"planning","current":0,"total":0}"#,
    r#"{"phase":"planning","current":1,"total":2,"message":""}"#,
    r#"{"phase":"copying","current":0,"total":3,"bytesCopied":5,"totalBytes":10,"modName":"","message":"m","fromCache":false}"#,
    r#"{"phase":"compressing","current":5,"total":2,"message":"x","modName":"a","fileIndex":1,"fileCount":0}"#,
    r#"{"phase":"optimizing","current":0,"total":4,"fraction":1.5,"modsDone":2,"fromCache":true}"#,
    r#"{"phase":"pruning","current":0,"total":0,"fraction":-0.25,"bytesCopied":0,"totalBytes":0}"#,
    r#"{"phase":"canceled","current":1,"total":3,"message":"stop"}"#,
    r#"{"phase":"checkpointing","current":2,"total":3,"fileIndex":1,"fileCount":4}"#,
    r#"{"phase":"completed","current":3,"total":3,"modsDone":1,"modsTotal":2}"#,
];

const EVENTS: [&str; 9] = [
    "{\"runId\":\"r\",\"stage\":\"preparing\",\"status\":\"running\"}",
    "{\"runId\":\"r\",\"stage\":\"preparing\",\"status\":\"running\"}",
    "{\"bytesCopied\":5,\"completedMods\":0,\"detail\":\"m\",\"percent\":17,\"runId\":\"r\",\"stage\":\"copying\",\"status\":\"running\",\"totalBytes\":10,\"totalMods\":3}",
    "{\"completedMods\":2,\"currentFile\":\"x\",\"currentMod\":\"a\",\"detail\":\"x\",\"fileCount\":0,\"fileIndex\":1,\"percent\":100,\"runId\":\"r\",\"stage\":\"compressing\",\"status\":\"running\",\"totalMods\":2}",
    "{\"completedMods\":2,\"fromCache\":true,\"percent\":100,\"runId\":\"r\",\"stage\":\"optimizing\",\"status\":\"running\",\"totalMods\":4}",
    "{\"bytesCopied\":0,\"completedMods\":0,\"percent\":0,\"runId\":\"r\",\"stage\":\"cleaning\",\"status\":\"running\",\"totalBytes\":0,\"totalMods\":0}",
    "{\"completedMods\":1,\"detail\":\"stop\",\"percent\":33,\"runId\":\"r\",\"stage\":\"cleaning\",\"status\":\"running\",\"totalMods\":3}",
    "{\"completedMods\":2,\"fileCount\":4,\"fileIndex\":1,\"percent\":75,\"runId\":\"r\",\"stage\":\"saving\",\"status\":\"running\",\"totalMods\":3}",
    "{\"completedMods\":3,\"percent\":100,\"runId\":\"r\",\"stage\":\"complete\",\"status\":\"running\",\"totalMods\":3}",
];

#[test]
fn progress_events_keep_their_text() {
    assert_eq!(PROGRESS.map(event_text), EVENTS);
}

#[test]
fn flow_options_reach_the_flow_run_whole() {
    let texts = [
        "null",
        "{}",
        r#"{"userFlowOptions":null,"packDataOverwrites":null}"#,
        r#"{"userFlowOptions":0,"packDataOverwrites":"false"}"#,
        r#"{"userFlowOptions":{"b":{"y":1.0,"x":"1"},"a":[]},"packDataOverwrites":{"p":[{"packFilePath":"t","n":2}],"q":[]}}"#,
    ]
    .map(flow_option_text);
    assert_eq!(
        texts,
        [
            "{\"packDataOverwrites\":{},\"userFlowOptions\":{}}",
            "{\"packDataOverwrites\":{},\"userFlowOptions\":{}}",
            "{\"packDataOverwrites\":null,\"userFlowOptions\":null}",
            "{\"packDataOverwrites\":\"false\",\"userFlowOptions\":0}",
            "{\"packDataOverwrites\":{\"p\":[{\"n\":2,\"packFilePath\":\"t\"}],\"q\":[]},\"userFlowOptions\":{\"a\":[],\"b\":{\"x\":\"1\",\"y\":1}}}",
        ]
    );
}

#[test]
fn the_low_detail_sub_options_are_on_unless_false() {
    let read = |text: &str| {
        let options = LaunchOptions::from_json(&Json::parse(text).unwrap());
        (options.low_detail_mod_assets, options.low_detail_skip_data_mods)
    };
    assert_eq!(read("{}"), (true, true));
    assert_eq!(read(r#"{"isLowDetailModAssetsEnabled":false}"#), (false, true));
    assert_eq!(read(r#"{"isLowDetailSkipDataModsEnabled":false}"#), (true, false));
    let excluded = |text: &str| LaunchOptions::from_json(&Json::parse(text).unwrap()).low_detail_excluded_mods;
    assert!(excluded("{}").is_empty() && excluded(r#"{"lowDetailExcludedMods":"a"}"#).is_empty());
    assert_eq!(excluded(r#"{"lowDetailExcludedMods":["a.pack",1]}"#), ["a.pack"]);
}
