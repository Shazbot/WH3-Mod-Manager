//! `buildRequest`: the command line becomes an operation request. Every command and flag is checked here.
use whmm_automation::{AutomationError, Context, Json, JsonObject, Result};

use crate::args::Args;

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(AutomationError::invalid(message))
}

/// `--input`: a JSON object that fills the request.
fn read_input(path: Option<&str>, context: &Context) -> Result<JsonObject> {
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return Ok(JsonObject::new());
    };
    let (_, bytes) = context.policy.read_file(path)?;
    let parsed = Json::parse(&String::from_utf8_lossy(&bytes)).map_err(|_| {
        AutomationError::with(
            whmm_automation::Code::InvalidArgument,
            format!("Could not parse JSON input file: {path}"),
            whmm_automation::Value::Obj(Vec::new()),
        )
    })?;
    match parsed {
        Json::Obj(object) => Ok(object),
        _ => invalid("JSON input must contain an object"),
    }
}

fn numeric(args: &Args, flag: &str) -> Result<Option<f64>> {
    let Some(value) = args.get(flag) else {
        return Ok(None);
    };
    parse_number(value, flag).map(Some)
}

pub fn parse_number(value: &str, flag: &str) -> Result<f64> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return invalid(format!("--{flag} must be a non-negative integer"));
    }
    match value.parse::<f64>() {
        Ok(number) if number <= 9_007_199_254_740_991.0 => Ok(number),
        _ => invalid(format!("--{flag} exceeds the safe integer range")),
    }
}

fn positionals(command: &[String], min: usize, max: usize) -> Result<()> {
    if command.len() < min || command.len() > max {
        return invalid(format!(
            "Unexpected positional arguments: {}",
            command.join(" ")
        ));
    }
    Ok(())
}

/// A request being assembled; setting a key again keeps its place.
struct Request(JsonObject);

impl Request {
    fn set(&mut self, key: &str, value: impl Into<Json>) {
        self.0.insert(key, value.into());
    }
    fn text(&mut self, key: &str, value: Option<&str>) {
        if let Some(value) = value {
            self.set(key, value);
        }
    }
    fn number(&mut self, key: &str, value: Option<f64>) {
        if let Some(value) = value {
            self.set(key, value);
        }
    }
    fn list(&mut self, key: &str, values: Option<&[String]>) {
        if let Some(values) = values {
            self.set(key, strings(values));
        }
    }
    fn flag(&mut self, key: &str, present: bool) {
        if present {
            self.set(key, true);
        }
    }
    /// `--output`, else what the input file says.
    fn output(&mut self, args: &Args, extra: &JsonObject) {
        match args.get("output") {
            Some(path) => self.set("outputPath", path),
            None => {
                if let Some(value) = extra.get("outputPath") {
                    self.set("outputPath", value.clone());
                }
            }
        }
    }
    fn done(mut self, operation: &str) -> Result<JsonObject> {
        self.set("operation", operation);
        Ok(self.0)
    }
}

fn strings(values: &[String]) -> Json {
    Json::Arr(values.iter().map(|v| Json::Str(v.clone())).collect())
}

const APP_FLAGS: [&str; 28] = [
    "preset",
    "only",
    "enable",
    "disable",
    "order",
    "dry-run",
    "enabled-only",
    "temporary",
    "continue",
    "save",
    "skip-intros",
    "script-logging",
    "optimize-game",
    "native-logging",
    "low-detail-assets",
    "no-low-detail-mods",
    "low-detail-data-mods",
    "low-detail-exclude",
    "lua-socket",
    "auto-start-battle",
    "auto-start-campaign",
    "game",
    "launch-timeout",
    "restart",
    "stop-timeout",
    "no-start-app",
    "start-timeout",
    "app-path",
];

const LAUNCH_FLAGS: [&str; 25] = [
    "preset",
    "only",
    "enable",
    "disable",
    "order",
    "temporary",
    "continue",
    "save",
    "skip-intros",
    "script-logging",
    "optimize-game",
    "native-logging",
    "low-detail-assets",
    "no-low-detail-mods",
    "low-detail-data-mods",
    "low-detail-exclude",
    "lua-socket",
    "time-campaign-load",
    "campaign-load-timeout",
    "auto-start-battle",
    "auto-start-campaign",
    "game",
    "launch-timeout",
    "restart",
    "stop-timeout",
];
const SET_FLAGS: [&str; 6] = ["preset", "only", "enable", "disable", "order", "dry-run"];
const START_FLAGS: [&str; 3] = ["no-start-app", "start-timeout", "app-path"];

/// `app status`, `mods list|set`, `presets list|show`, `game launch`: requests to the running app.
fn app_request(command: &[String], args: &Args, mut request: Request) -> Result<JsonObject> {
    positionals(command, 2, 2)?;
    let (group, action) = (command[0].as_str(), command[1].as_str());
    let (operation, allowed): (&str, &[&str]) = match (group, action) {
        ("app", "status") => ("app_status", &[]),
        ("mods", "list") => ("mods_list", &["enabled-only"]),
        ("presets", "list") => ("presets_list", &[]),
        ("presets", "show") => ("presets_get", &["preset"]),
        ("mods", "set") => ("mods_set", &SET_FLAGS),
        ("game", "launch" | "relaunch") => ("game_launch", &LAUNCH_FLAGS),
        ("game", "stop") => ("game_stop", &["stop-timeout"]),
        _ => return invalid(format!("Unknown command: {}", command.join(" "))),
    };
    for flag in LAUNCH_FLAGS
        .iter()
        .chain(&SET_FLAGS)
        .chain(&["enabled-only", "preset"])
        .chain(&START_FLAGS)
    {
        let ok =
            allowed.contains(flag) || (operation != "app_status" && START_FLAGS.contains(flag));
        if args.has(flag) && !ok {
            return invalid(format!("--{flag} is not used by {group} {action}"));
        }
    }
    request.text("preset", args.get("preset"));
    for key in ["only", "enable", "disable", "order"] {
        request.list(key, args.all(key));
    }
    request.flag("dryRun", args.has("dry-run"));
    request.flag("enabledOnly", args.has("enabled-only"));
    request.flag("temporary", args.has("temporary"));
    request.flag("continueLastSave", args.has("continue"));
    request.text("save", args.get("save"));
    request.text("game", args.get("game"));
    let mut options = request
        .0
        .get("options")
        .and_then(Json::as_obj)
        .cloned()
        .unwrap_or_default();
    for (flag, key) in [
        ("skip-intros", "skipIntroMovies"),
        ("script-logging", "scriptLogging"),
        ("optimize-game", "optimizeGame"),
        ("native-logging", "nativeLogging"),
        ("low-detail-assets", "lowDetailAssets"),
        ("lua-socket", "luaSocket"),
        ("time-campaign-load", "timeCampaignLoad"),
        ("auto-start-battle", "autoStartCustomBattle"),
        ("auto-start-campaign", "autoStartNewCampaign"),
    ] {
        if args.has(flag) {
            options.insert(key, Json::Bool(true));
        }
    }
    // the sub-options of the low-detail assets are on by default, so their flags turn them off
    for (flag, key) in
        [("no-low-detail-mods", "lowDetailModAssets"), ("low-detail-data-mods", "lowDetailSkipDataMods")]
    {
        if args.has(flag) {
            options.insert(key, Json::Bool(false));
        }
    }
    if let Some(mods) = args.all("low-detail-exclude") {
        options.insert("lowDetailExcludedMods", strings(mods));
    }
    if !options.is_empty() {
        request.set("options", options);
    }
    let launch = numeric(args, "launch-timeout")?;
    request.number("launchTimeoutSeconds", launch);
    let campaign = numeric(args, "campaign-load-timeout")?;
    request.number("campaignLoadTimeoutSeconds", campaign);
    request.flag("restart", args.has("restart") || action == "relaunch");
    let stop = numeric(args, "stop-timeout")?;
    request.number("stopTimeoutSeconds", stop);
    if args.has("no-start-app") {
        request.set("startApp", false);
    }
    let start = numeric(args, "start-timeout")?;
    request.number("startTimeoutSeconds", start);
    request.text("appPath", args.get("app-path"));
    request.done(operation)
}

/// `--paths-from`: the nonblank lines of a small UTF-8 file.
fn paths_from(
    args: &Args,
    context: &Context,
    asset_users: bool,
    unit_resolve: bool,
    has_positional: bool,
    extra: &JsonObject,
) -> Result<Option<Vec<String>>> {
    let Some(path) = args.get("paths-from") else {
        return Ok(None);
    };
    if !asset_users && !unit_resolve {
        return invalid("--paths-from requires asset users or unit resolve");
    }
    let too_large = "--paths-from file exceeds 1 MiB";
    let list = context.policy.assert_read_path(path)?;
    let size = std::fs::metadata(&list)
        .map_err(|e| whmm_automation::error::fs_error(&e, "stat", &list))?
        .len();
    if size > 1024 * 1024 {
        return invalid(too_large);
    }
    let (_, bytes) = context.policy.read_file(&list)?;
    if bytes.len() > 1024 * 1024 {
        return invalid(too_large);
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return invalid("--paths-from must contain UTF-8 text");
    };
    let lines: Vec<String> = text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .split('\n')
        .map(|line| whmm_core::js::js_trim(line).to_string())
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() || lines.len() > 1000 {
        return invalid("--paths-from must contain between 1 and 1000 nonblank lines");
    }
    let fields: [&str; 2] = if asset_users {
        ["targetPath", "targetPaths"]
    } else {
        ["query", "queries"]
    };
    if has_positional || fields.iter().any(|field| extra.contains_key(field)) {
        return invalid("Use --paths-from without a positional or JSON query/path");
    }
    Ok(Some(lines))
}

fn table_operation(action: Option<&str>) -> Result<&'static str> {
    match action {
        Some("read") => Ok("pack_read_table"),
        Some("query") => Ok("pack_query_table"),
        Some("patch") => Ok("pack_patch_table"),
        other => invalid(format!(
            "Unknown table command: {}",
            other.unwrap_or("(empty)")
        )),
    }
}

pub fn build(command: &[String], args: &Args, context: &Context) -> Result<JsonObject> {
    let extra = read_input(args.get("input"), context)?;
    let mut request = Request(extra.clone());
    let at = |index: usize| command.get(index).map(String::as_str);
    let (group, action, first, second) = (at(0).unwrap_or(""), at(1), at(2), at(3));
    let action_name = action.unwrap_or("");
    if matches!(group, "app" | "mods" | "game" | "presets") {
        return app_request(command, args, request);
    }
    if let Some(flag) = APP_FLAGS.iter().find(|flag| args.has(flag)) {
        return invalid(format!(
            "--{flag} requires an app, mods, presets, or game command"
        ));
    }
    let asset_users = group == "asset" && action_name == "users";
    let unit_resolve = group == "unit" && action_name == "resolve";
    let affected_diff = group == "pack"
        && action_name == "diff"
        && (args.has("affected-units") || extra.get("affectedUnits").is_some_and(Json::is_truthy));
    let asset_user_flags = args.has("unit")
        || args.has("root-glob")
        || args.has("max-work-nodes")
        || args.has("max-work-edges");
    request.text("reportPath", args.get("report"));
    request.flag("overwrite", args.has("overwrite"));
    let offset = numeric(args, "offset")?;
    let limit = numeric(args, "limit")?;
    request.number("offset", offset);
    request.number("limit", limit);

    if asset_user_flags && !asset_users {
        return invalid("--unit, --root-glob, and --max-work-* require asset users");
    }
    const TRAVERSAL: [(&str, &str); 4] = [
        ("max-depth", "Depth"),
        ("max-nodes", "Nodes"),
        ("max-edges", "Edges"),
        ("max-roots", "Roots"),
    ];
    if TRAVERSAL.iter().any(|(flag, _)| args.has(flag)) && !asset_users && !affected_diff {
        return invalid("Traversal budgets require asset users or pack diff --affected-units");
    }
    const SCAN: [(&str, &str); 2] = [
        ("max-scan-sources", "ScanSources"),
        ("max-index-edges", "IndexEdges"),
    ];
    if SCAN.iter().any(|(flag, _)| args.has(flag))
        && !asset_users
        && !affected_diff
        && !unit_resolve
    {
        return invalid(
            "Incoming-reference budgets require asset users, unit resolve, or affected diff",
        );
    }
    for (flag, field) in SCAN {
        let value = numeric(args, flag)?;
        let prefix = if affected_diff { "affectedMax" } else { "max" };
        request.number(&format!("{prefix}{field}"), value);
    }
    let paths_from = paths_from(
        args,
        context,
        asset_users,
        unit_resolve,
        second.is_some(),
        &extra,
    )?;
    if args.has("with-vanilla") || args.has("game-data") {
        let supported = match group {
            "pack" => matches!(
                action_name,
                "extract" | "validate" | "subset" | "textures" | "diff"
            ),
            "asset" => matches!(
                action_name,
                "resolve" | "references" | "materials" | "users"
            ),
            "loc" => action_name == "lookup",
            "unit" => action_name == "resolve",
            _ => false,
        };
        if !supported {
            return invalid(
                "--with-vanilla and --game-data require extract, validate, subset, textures, diff, asset, loc lookup, or unit resolve",
            );
        }
        request.flag("withVanilla", args.has("with-vanilla"));
        request.text("gameDataPath", args.get("game-data"));
    }
    let extract_flags = [
        "folder",
        "loose-file",
        "table-format",
        "keys-first",
        "language",
    ];
    if extract_flags.iter().any(|flag| args.has(flag))
        && !(group == "pack" && action_name == "extract")
    {
        return invalid("--folder, --loose-file, --table-format, --keys-first, and --language require pack extract");
    }
    let has_output = || args.get("output").is_some() || extra.contains_key("outputPath");
    // `values.output ?? extra.outputPath`, which must be a string.
    let required_output = |request: &mut Request, usage: &str| -> Result<()> {
        match args
            .get("output")
            .or_else(|| extra.get("outputPath").and_then(Json::as_str))
        {
            Some(path) => {
                request.set("outputPath", path);
                Ok(())
            }
            None => invalid(usage),
        }
    };

    if group == "rigid" && matches!(action_name, "inspect" | "patch") {
        positionals(command, 4, 4)?;
        request.text("packPath", first);
        request.text("filePath", second);
        if action_name == "inspect" {
            request.flag("textureSlotsOnly", args.has("texture-slots-only"));
            return request.done("rigid_inspect");
        }
        required_output(&mut request, "rigid patch requires --output <packPath>")?;
        return request.done("rigid_patch");
    }
    if group == "pack" {
        match action_name {
            "extract" => {
                required_output(&mut request, "pack extract requires --output <directory>")?;
                if command.len() > 2 {
                    request.list("packPaths", Some(&command[2..]));
                }
                request.list("folders", args.all("folder"));
                request.list("looseFiles", args.all("loose-file"));
                request.text("tableFormat", args.get("table-format"));
                request.flag("keysFirst", args.has("keys-first"));
                request.text("language", args.get("language"));
                return request.done("pack_extract");
            }
            "textures" => {
                positionals(command, 3, 3)?;
                request.text("packPath", first);
                request.text("glob", args.get("glob"));
                request.flag("effective", args.has("effective"));
                return request.done("pack_textures");
            }
            "texture" => {
                positionals(command, 5, 5)?;
                if first != Some("inspect") {
                    return invalid(format!(
                        "Unknown texture command: {}",
                        first.unwrap_or_default()
                    ));
                }
                let mip = numeric(args, "mip")?;
                let surface = numeric(args, "surface")?;
                request.text("packPath", second);
                request.text("filePath", at(4));
                request.number("mipLevel", mip);
                request.number("surface", surface);
                request.text("outputPath", args.get("output"));
                return request.done("pack_texture_inspect");
            }
            "info" => {
                positionals(command, 3, 3)?;
                request.text("packPath", first);
                return request.done("pack_info");
            }
            "list" => {
                positionals(command, 3, 3)?;
                request.text("pathPrefix", args.get("path-prefix"));
                request.text("glob", args.get("glob"));
                request.text("packPath", first);
                return request.done("pack_list_files");
            }
            "read" => {
                positionals(command, 4, 4)?;
                request.text("packPath", first);
                request.text("filePath", second);
                request.text(
                    "extractTo",
                    args.get("extract-to").or_else(|| args.get("output")),
                );
                return request.done("pack_read_file");
            }
            "search" => {
                positionals(command, 3, 4)?;
                if args.has("query") && second.is_some() {
                    return invalid(
                        "Provide the search query either as a positional argument or --query",
                    );
                }
                let max_results = numeric(args, "max-results")?;
                let query = args
                    .get("query")
                    .or(second)
                    .map(|q| Json::Str(q.to_string()))
                    .or_else(|| extra.get("query").cloned());
                if let (Some(glob), Some(file_glob)) = (args.get("glob"), args.get("file-glob")) {
                    if glob != file_glob {
                        return invalid("--glob and --file-glob must agree when both are supplied");
                    }
                }
                request.text("packPath", first);
                if let Some(query) = query {
                    request.set("query", query);
                }
                request.text(
                    "fileGlob",
                    args.get("glob").or_else(|| args.get("file-glob")),
                );
                request.flag("caseSensitive", args.has("case-sensitive"));
                request.flag("regex", args.has("regex"));
                if args.has("no-content") {
                    request.set("content", false);
                }
                request.number("maxResults", max_results);
                return request.done("pack_search");
            }
            "create" => {
                let named = args.get("output").is_some_and(|o| !o.is_empty())
                    || extra.get("outputPath").is_some_and(Json::is_truthy);
                let count = if named { 2 } else { 3 };
                positionals(command, count, count)?;
                request.output(args, &extra);
                if args.get("output").is_none()
                    && extra.get("outputPath").is_none_or(|v| *v == Json::Null)
                {
                    request.text("outputPath", first);
                }
                request.text("packType", args.get("pack-type"));
                return request.done("pack_create");
            }
            "write" => {
                positionals(command, 3, 3)?;
                request.text("packPath", first);
                if has_output() {
                    request.output(args, &extra);
                }
                return request.done("pack_write_files");
            }
            "validate" => {
                positionals(command, 3, 3)?;
                request.text("packPath", first);
                request.text("baselinePackPath", args.get("baseline"));
                request.flag("fullPayloads", args.has("full-payloads"));
                return request.done("pack_validate");
            }
            "clone" => {
                positionals(command, 3, 3)?;
                request.text("packPath", first);
                request.output(args, &extra);
                request.flag("verifySha256", args.has("verify-sha256"));
                return request.done("pack_clone");
            }
            "diff" => {
                positionals(command, 4, 4)?;
                request.flag("details", args.has("details"));
                if args.has("no-moves") {
                    request.set("detectMoves", false);
                }
                request.flag("affectedUnits", args.has("affected-units"));
                for (flag, field) in TRAVERSAL {
                    let value = numeric(args, flag)?;
                    request.number(&format!("affectedMax{field}"), value);
                }
                request.text("pathPrefix", args.get("path-prefix"));
                request.text("glob", args.get("glob"));
                let semantic_offset = numeric(args, "semantic-offset")?;
                let semantic_limit = numeric(args, "semantic-limit")?;
                request.number("semanticOffset", semantic_offset);
                request.number("semanticLimit", semantic_limit);
                request.text("beforePath", first);
                request.text("afterPath", second);
                return request.done("pack_diff");
            }
            "subset" => {
                positionals(command, 3, 3)?;
                if args.has("strict") && args.has("no-strict") {
                    return invalid("Use only one of --strict or --no-strict");
                }
                let mut globs: Vec<String> = extra
                    .get("globs")
                    .and_then(Json::as_arr)
                    .map(|globs| {
                        globs
                            .iter()
                            .filter_map(Json::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                globs.extend(args.all("include").unwrap_or_default().iter().cloned());
                match extra
                    .get("sourcePackPaths")
                    .filter(|v| v.as_arr().is_some())
                {
                    Some(paths) => request.set("sourcePackPaths", paths.clone()),
                    None => request.set(
                        "sourcePackPaths",
                        Json::Arr(first.map(Json::from).into_iter().collect()),
                    ),
                }
                request.output(args, &extra);
                if !globs.is_empty() {
                    request.set("globs", strings(&globs));
                }
                request.text("closure", args.get("closure"));
                request.text("mode", args.get("mode"));
                if args.has("strict") {
                    request.set("strict", true);
                } else if args.has("no-strict") {
                    request.set("strict", false);
                }
                request.flag("includeVanilla", args.has("include-vanilla"));
                return request.done("pack_subset");
            }
            "table" => {
                let operation = table_operation(first)?;
                positionals(command, 5, 5)?;
                request.text("packPath", second);
                request.text("tablePath", at(4));
                if has_output() {
                    request.output(args, &extra);
                }
                return request.done(operation);
            }
            _ => {}
        }
    }
    if group == "asset" {
        if action_name == "users" {
            positionals(command, 3, 4)?;
            request.text("packPath", first);
            match &paths_from {
                Some(paths) => request.set("targetPaths", strings(paths)),
                None => request.text("targetPath", second),
            }
            for (flag, field) in [
                ("max-depth", "maxDepth"),
                ("max-nodes", "maxNodes"),
                ("max-edges", "maxEdges"),
                ("max-roots", "maxRoots"),
                ("max-work-nodes", "maxWorkNodes"),
                ("max-work-edges", "maxWorkEdges"),
            ] {
                let value = numeric(args, flag)?;
                request.number(field, value);
            }
            request.list("unitKeys", args.all("unit"));
            request.text("rootGlob", args.get("root-glob"));
            return request.done("asset_users");
        }
        positionals(command, 2, 2)?;
        if args.get("input").is_none_or(str::is_empty) {
            return invalid(format!("asset {action_name} requires --input <jsonFile>"));
        }
        match action_name {
            "resolve" => return request.done("asset_resolve_references"),
            "references" | "find-references" => return request.done("asset_find_references"),
            "materials" => return request.done("asset_materials"),
            _ => {}
        }
    }
    if (group == "loc" && action_name == "lookup") || unit_resolve {
        if group == "unit" && command.len() >= 3 {
            positionals(command, 3, 4)?;
            request.text("searchBy", args.get("search-by"));
            request.text("match", args.get("match"));
            let mut packs: Vec<String> = extra
                .get("packPaths")
                .and_then(Json::as_arr)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Json::as_str)
                        .filter(|p| Some(*p) != first)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            packs.extend(first.map(str::to_string));
            request.set("packPaths", strings(&packs));
            match &paths_from {
                Some(paths) => request.set("queries", strings(paths)),
                None => request.text("query", second),
            }
            return request.done("unit_resolve");
        }
        positionals(command, 2, 2)?;
        if args.get("input").is_none_or(str::is_empty) {
            return invalid(format!("{group} {action_name} requires --input <jsonFile>"));
        }
        if group == "unit" {
            request.text("searchBy", args.get("search-by"));
            request.text("match", args.get("match"));
        }
        if let Some(paths) = &paths_from {
            request.set("queries", strings(paths));
        }
        return request.done(if group == "loc" {
            "localization_lookup"
        } else {
            "unit_resolve"
        });
    }
    if group == "table" {
        positionals(command, 4, 4)?;
        let operation = table_operation(action)?;
        request.text("packPath", first);
        request.text("tablePath", second);
        if has_output() {
            request.output(args, &extra);
        }
        return request.done(operation);
    }
    let name = command.join(" ");
    invalid(format!(
        "Unknown command: {}",
        if name.is_empty() { "(empty)" } else { &name }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use whmm_automation::policy::FilesystemPolicy;
    use whmm_automation::CancelToken;

    #[test]
    fn launch_option_flags_become_the_options_of_the_request() {
        let arguments = [
            "game",
            "launch",
            "--optimize-game",
            "--native-logging",
            "--low-detail-assets",
            "--no-low-detail-mods",
            "--low-detail-data-mods",
            "--low-detail-exclude",
            "a.pack",
            "--low-detail-exclude=b",
        ]
        .map(str::to_string);
        let args = crate::args::parse(&arguments).unwrap();
        let policy = FilesystemPolicy::new(None, None, CancelToken::default());
        let context = Context::new(policy);
        let request = build(&["game".into(), "launch".into()], &args, &context).unwrap();
        let options = request.get("options").and_then(Json::as_obj).unwrap();
        for key in ["optimizeGame", "nativeLogging", "lowDetailAssets"] {
            assert_eq!(options.get(key), Some(&Json::Bool(true)), "{key}");
        }
        for key in ["lowDetailModAssets", "lowDetailSkipDataMods"] {
            assert_eq!(options.get(key), Some(&Json::Bool(false)), "{key}");
        }
        let excluded = options.get("lowDetailExcludedMods").map(Json::to_json_string);
        assert_eq!(excluded.as_deref(), Some(r#"["a.pack","b"]"#));
    }
}
