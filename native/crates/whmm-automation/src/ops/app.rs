//! `appControl.ts`: the operations on the running app.
use whmm_core::json::{Json, JsonObject};

use super::{flag, optional_text, Outcome};
use crate::app_client::{Client, StartOptions};
use crate::context::{Context, Progress};
use crate::error::{AutomationError, Result};
use crate::object;
use crate::value::Value;

const SELECTION: [&str; 5] = ["preset", "only", "enable", "disable", "order"];

fn number(request: &JsonObject, key: &str) -> f64 {
    match request.get(key) {
        Some(Json::Num(number)) => *number,
        _ => 0.0,
    }
}

fn start_options(request: &JsonObject) -> StartOptions<'_> {
    StartOptions {
        start_app: flag(request, "startApp"),
        timeout_seconds: number(request, "startTimeoutSeconds"),
        app_path: optional_text(request, "appPath"),
    }
}

/// Copies the fields the request has, in the order given.
fn copy(into: &mut JsonObject, request: &JsonObject, keys: &[&str]) {
    for key in keys {
        if let Some(value) = request.get(key) {
            into.insert(*key, value.clone());
        }
    }
}

/// `hasSelection`: an empty `only` counts, the other empty lists do not.
fn has_selection(request: &JsonObject) -> bool {
    request.contains_key("preset")
        || request.contains_key("only")
        || ["enable", "disable", "order"].iter().any(|key| {
            request
                .get(key)
                .and_then(Json::as_arr)
                .is_some_and(|items| !items.is_empty())
        })
}

/// `{ ...result, startedApp }`.
fn with_started(result: Value, started: bool) -> Value {
    let mut data = match result {
        Value::Obj(entries) => Value::Obj(entries),
        _ => Value::Obj(Vec::new()),
    };
    data.set("startedApp", started);
    data
}

/// Sends `params` and returns the app's result with `startedApp`.
fn send(
    context: &Context,
    request: &JsonObject,
    method: &str,
    params: &JsonObject,
) -> Result<(Value, bool)> {
    Client::new(context)?.request(method, params, &start_options(request))
}

fn plain(data: Value) -> Outcome {
    Outcome {
        data,
        diagnostics: Vec::new(),
    }
}

/// `warningsToDiagnostics`.
fn with_warnings(data: Value) -> Outcome {
    let diagnostics = match data.get("warnings") {
        Some(Value::Arr(warnings)) => warnings
            .iter()
            .map(|message| {
                object!(
                    "code" => "APP_CONTROL_WARNING",
                    "message" => text_of(message),
                    "severity" => "warning"
                )
            })
            .collect(),
        _ => Vec::new(),
    };
    Outcome { data, diagnostics }
}

/// `String(value)`.
fn text_of(value: &Value) -> String {
    match value {
        Value::Str(text) => text.clone(),
        other => Json::parse(&other.to_json())
            .map(|json| json.to_js_string())
            .unwrap_or_default(),
    }
}

fn progress(context: &Context, stage: &str, message: &str) {
    if let Some(sink) = &context.progress {
        sink(&Progress {
            stage: stage.into(),
            message: Some(message.into()),
            ..Default::default()
        });
    }
}

pub fn status(context: &Context, _request: &JsonObject) -> Result<Outcome> {
    let Some(result) = Client::new(context)?.status()? else {
        return Ok(plain(object!("running" => false)));
    };
    let mut data = object!("running" => true);
    if let Value::Obj(entries) = Value::from(&result) {
        for (key, value) in entries {
            data.set(&key, value);
        }
    }
    Ok(plain(data))
}

pub fn mods_list(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let (result, started) = send(context, request, "listMods", &JsonObject::new())?;
    let mut mods = result.get("mods").cloned().unwrap_or(Value::Undefined);
    if flag(request, "enabledOnly") {
        let Value::Arr(items) = &mut mods else {
            return Err(AutomationError::new(
                crate::Code::Internal,
                "WHMM sent an unreadable response",
            ));
        };
        items.retain(|item| match item.get("isEnabled") {
            None | Some(Value::Null | Value::Undefined | Value::Bool(false)) => false,
            Some(Value::Num(number)) => *number != 0.0,
            Some(Value::Str(text)) => !text.is_empty(),
            Some(_) => true,
        });
    }
    let mut data = match result {
        Value::Obj(entries) => Value::Obj(entries),
        _ => Value::Obj(Vec::new()),
    };
    data.set("mods", mods);
    data.set("startedApp", started);
    Ok(plain(data))
}

pub fn presets_list(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let (result, started) = send(context, request, "listPresets", &JsonObject::new())?;
    Ok(plain(with_started(result, started)))
}

pub fn presets_get(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let mut params = JsonObject::new();
    copy(&mut params, request, &["preset"]);
    let (result, started) = send(context, request, "listPresets", &params)?;
    Ok(plain(with_started(result, started)))
}

pub fn mods_set(context: &Context, request: &JsonObject) -> Result<Outcome> {
    if !has_selection(request) {
        return Err(AutomationError::invalid(
            "Provide a preset, only, enable, disable, or order",
        ));
    }
    let mut params = JsonObject::new();
    copy(&mut params, request, &SELECTION);
    copy(&mut params, request, &["dryRun"]);
    let (result, started) = send(context, request, "setMods", &params)?;
    Ok(with_warnings(with_started(result, started)))
}

pub fn game_launch(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let save = request.contains_key("save");
    let continue_last = flag(request, "continueLastSave");
    let mut options = request.get("options").and_then(Json::as_obj).cloned();
    if save && continue_last {
        return Err(AutomationError::invalid(
            "Use save or continueLastSave, not both",
        ));
    }
    let option = |options: &Option<JsonObject>, key: &str| {
        options.as_ref().and_then(|o| o.get(key)).cloned()
    };
    let on =
        |options: &Option<JsonObject>, key: &str| option(options, key) == Some(Json::Bool(true));
    let off =
        |options: &Option<JsonObject>, key: &str| option(options, key) == Some(Json::Bool(false));
    if on(&options, "timeCampaignLoad") {
        if on(&options, "autoStartCustomBattle")
            || continue_last
            || save
            || off(&options, "scriptLogging")
            || off(&options, "autoStartNewCampaign")
        {
            return Err(AutomationError::invalid(
                "timeCampaignLoad needs a new auto-started campaign with script logging; it cannot combine with a custom battle, a save, or turning those options off",
            ));
        }
        if let Some(options) = &mut options {
            options.insert("autoStartNewCampaign", Json::Bool(true));
            options.insert("scriptLogging", Json::Bool(true));
        }
    }
    if on(&options, "autoStartCustomBattle") && on(&options, "autoStartNewCampaign") {
        return Err(AutomationError::invalid(
            "Use autoStartCustomBattle or autoStartNewCampaign, not both",
        ));
    }
    if flag(request, "temporary") && !has_selection(request) {
        return Err(AutomationError::invalid(
            "A temporary launch needs a preset, only, enable, disable, or order",
        ));
    }
    let timing = on(&options, "timeCampaignLoad");
    progress(
        context,
        "launching",
        if timing {
            "Launching the game and timing the campaign load"
        } else if flag(request, "restart") {
            "Relaunching the game"
        } else {
            "Launching the game"
        },
    );
    let mut params = JsonObject::new();
    copy(&mut params, request, &SELECTION);
    copy(
        &mut params,
        request,
        &["temporary", "continueLastSave", "save", "game"],
    );
    if let Some(options) = options {
        params.insert("options", Json::Obj(options));
    }
    params.insert(
        "timeoutSeconds",
        Json::Num(number(request, "launchTimeoutSeconds")),
    );
    if timing {
        params.insert(
            "campaignLoadTimeoutSeconds",
            Json::Num(number(request, "campaignLoadTimeoutSeconds")),
        );
    }
    copy(&mut params, request, &["restart", "stopTimeoutSeconds"]);
    let (result, started) = send(context, request, "launch", &params)?;
    Ok(with_warnings(with_started(result, started)))
}

/// Force-kills the running game through the app and waits until it has exited.
pub fn game_stop(context: &Context, request: &JsonObject) -> Result<Outcome> {
    progress(context, "stopping", "Stopping the game");
    let mut params = JsonObject::new();
    params.insert(
        "timeoutSeconds",
        Json::Num(number(request, "stopTimeoutSeconds")),
    );
    let (result, started) = send(context, request, "stopGame", &params)?;
    Ok(plain(with_started(result, started)))
}
