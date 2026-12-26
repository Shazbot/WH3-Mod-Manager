//! The client of the control pipe of the running app: `src/automation/appControl.ts`. One request per connection, one
//! JSON line each way. An operation is one future, raced against the cancel token: a cancel ends every wait in it (the
//! connect, the reply that `game launch` may wait an hour for, the pause between two tries, a child process).
mod launch;
mod relay;
mod transport;

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use whmm_platform::endpoint::{current_user_name, endpoint_for};
use whmm_platform::PROTOCOL_VERSION as CONTROL_PROTOCOL_VERSION;
use whmm_core::json::{Json, JsonObject};

use crate::context::{Context, Progress};
use crate::error::{AutomationError, Code, Result};
use crate::value::Value;

/// A reply longer than this is refused.
pub const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;

/// How the app's pipe is reached.
#[derive(Debug, Clone)]
pub enum Link {
    /// The named pipe (Windows) or Unix socket of this name.
    Endpoint(String),
    /// Under WSL the app's Windows pipe is relayed through `powershell.exe`.
    WindowsRelay,
}

/// Where the app is and what is run to reach or start it. Tests give their own values.
#[derive(Debug, Clone)]
pub struct AppHost {
    pub link: Link,
    /// The folder of the running tool: the app is looked for beside it.
    pub tool_directory: Option<PathBuf>,
    /// The two programs of the WSL relay.
    pub powershell: PathBuf,
    pub wslpath: PathBuf,
}

impl AppHost {
    /// The app of the signed-in user.
    pub fn current(context: &Context) -> Self {
        let wsl = cfg!(target_os = "linux")
            && ["WSL_DISTRO_NAME", "WSL_INTEROP"]
                .iter()
                .any(|name| context.env(name).is_some_and(|value| !value.is_empty()));
        let link = if wsl {
            Link::WindowsRelay
        } else {
            Link::Endpoint(endpoint_for(cfg!(windows), &current_user_name(), &|name| {
                context.env(name).map(str::to_string)
            }))
        };
        Self {
            link,
            tool_directory: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(PathBuf::from)),
            powershell: "powershell.exe".into(),
            wslpath: "wslpath".into(),
        }
    }
}

/// What the app operations share of their request.
pub struct StartOptions<'a> {
    pub start_app: bool,
    pub timeout_seconds: f64,
    pub app_path: Option<&'a str>,
}

enum Failure {
    /// Nothing listens on the pipe.
    NotRunning,
    Error(AutomationError),
}

impl From<AutomationError> for Failure {
    fn from(error: AutomationError) -> Self {
        Failure::Error(error)
    }
}

pub struct Client<'a> {
    context: &'a Context,
    host: &'a AppHost,
}

fn internal(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Internal, message)
}

fn unreadable() -> AutomationError {
    internal("WHMM sent an unreadable response")
}

fn cancelled_or<T>(context: &Context, work: impl Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| internal(error.to_string()))?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            () = async {
                // The token is a flag that a signal handler sets; nothing can wake on it.
                while !context.cancel.is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => Err(AutomationError::cancelled()),
            result = work => result,
        }
    })
}

/// A version 4 UUID: the app only needs it to tell requests apart.
fn request_id() -> String {
    let random = || {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        hasher.finish()
    };
    let (a, b) = (random(), random());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        0x8000 | ((b >> 48) & 0x3fff),
        b & 0xffff_ffff_ffff
    )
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

/// `errorCodes`: the code of the app as a code of the tools.
fn tool_code(app_code: Option<&str>) -> Code {
    match app_code {
        Some("NOT_READY" | "DISABLED") => Code::IoAccess,
        Some("INVALID_ARGUMENT") => Code::InvalidArgument,
        Some("CONFLICT") => Code::Conflict,
        Some("VALIDATION") => Code::Validation,
        _ => Code::Internal,
    }
}

/// The parts of a response line.
enum Response {
    Ok(Option<Json>),
    Refused {
        code: Option<Json>,
        message: String,
        details: Option<Json>,
    },
}

fn parse_response(line: &[u8]) -> Result<Response> {
    let response = Json::parse(&String::from_utf8_lossy(line)).map_err(|_| unreadable())?;
    if response.get("ok").is_some_and(Json::is_truthy) {
        return Ok(Response::Ok(response.get("result").cloned()));
    }
    let error = response
        .get("error")
        .and_then(Json::as_obj)
        .ok_or_else(unreadable)?;
    Ok(Response::Refused {
        code: error.get("code").cloned(),
        message: error
            .get("message")
            .map(Json::to_js_string)
            .unwrap_or_default(),
        details: error.get("details").cloned(),
    })
}

impl<'a> Client<'a> {
    pub fn new(context: &'a Context) -> Result<Self> {
        let host = context.app.as_ref().ok_or_else(|| {
            AutomationError::new(Code::IoAccess, "Control of the WHMM app is not set up")
        })?;
        Ok(Self { context, host })
    }

    async fn exchange(
        &self,
        method: &str,
        params: Option<&JsonObject>,
    ) -> std::result::Result<Response, Failure> {
        let mut request = JsonObject::new();
        request.insert("v", Json::Num(f64::from(CONTROL_PROTOCOL_VERSION)));
        request.insert("id", Json::Str(request_id()));
        request.insert("method", method.into());
        if let Some(params) = params {
            request.insert("params", Json::Obj(params.clone()));
        }
        let line = Json::Obj(request).to_json_string();
        let reply = match &self.host.link {
            Link::Endpoint(endpoint) => transport::exchange(endpoint, &line).await?,
            Link::WindowsRelay => relay::exchange(self.host, &line).await?,
        };
        Ok(parse_response(&reply)?)
    }

    /// `app_status`: never starts the app. `None` when it is not running.
    pub fn status(&self) -> Result<Option<Json>> {
        cancelled_or(self.context, async {
            match self.exchange("status", None).await {
                Ok(Response::Ok(result)) => Ok(Some(result.unwrap_or(Json::Null))),
                Ok(Response::Refused { message, .. }) => Err(internal(message)),
                Err(Failure::NotRunning) => Ok(None),
                Err(Failure::Error(error)) => Err(error),
            }
        })
    }

    /// Sends one request, starting the app and waiting for it to load when allowed. Returns the app's result and
    /// whether the app was started.
    pub fn request(
        &self,
        method: &str,
        params: &JsonObject,
        options: &StartOptions<'_>,
    ) -> Result<(Value, bool)> {
        cancelled_or(self.context, async {
            let deadline = Instant::now() + Duration::from_secs_f64(options.timeout_seconds);
            let mut started = false;
            loop {
                self.context.cancel.check()?;
                match self.exchange(method, Some(params)).await {
                    Ok(Response::Ok(result)) => {
                        let result = result.as_ref().map(Value::from).unwrap_or(Value::Undefined);
                        return Ok((result, started));
                    }
                    Ok(Response::Refused {
                        code,
                        message,
                        details,
                    }) => {
                        let app_code = code.as_ref().and_then(Json::as_str);
                        if app_code != Some("NOT_READY") {
                            let mut extra = Vec::new();
                            if let Some(code) = &code {
                                extra.push(("appCode".to_string(), Value::from(code)));
                            }
                            if let Some(details) = &details {
                                extra.push(("appDetails".to_string(), Value::from(details)));
                            }
                            return Err(AutomationError::with(
                                tool_code(app_code),
                                message,
                                Value::Obj(extra),
                            ));
                        }
                    }
                    Err(Failure::Error(error)) => return Err(error),
                    Err(Failure::NotRunning) => {
                        if !options.start_app {
                            return Err(AutomationError::new(
                                Code::IoAccess,
                                "WHMM is not running. Start it, or run without --no-start-app.",
                            ));
                        }
                        if !started {
                            progress(self.context, "starting", "Starting WHMM");
                            launch::start_app(self.context, self.host, options.app_path).await?;
                            started = true;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return Err(AutomationError::new(
                        Code::IoAccess,
                        format!(
                            "WHMM did not finish loading within {} seconds",
                            options.timeout_seconds
                        ),
                    ));
                }
                progress(self.context, "waiting", "Waiting for WHMM to load");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids_are_version_4_uuids_and_differ() {
        let id = request_id();
        let parts: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(parts, [8, 4, 4, 4, 12]);
        assert_eq!(&id[14..15], "4");
        assert!("89ab".contains(&id[19..20]));
        assert_ne!(id, request_id());
    }
}
