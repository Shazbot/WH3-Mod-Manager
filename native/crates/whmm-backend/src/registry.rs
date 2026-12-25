use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Serialize;
use specta::datatype::DataType;
use specta::{Type, Types};

use crate::backend::CommandContext;
use crate::error::CommandError;

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<String, CommandError>> + Send>>;
/// A buffer command resolves with its result JSON and the byte buffers it returns.
pub type BufferFuture = Pin<Box<dyn Future<Output = Result<(String, Vec<Vec<u8>>), CommandError>> + Send>>;

/// How a command is invoked. A plain command takes and returns JSON text only. A buffer command also takes byte buffers
/// (the JSON refers to them as `{"$buffer": i}`) and returns some: it is only reachable through
/// `Backend::call_with_buffers` (the napi `commandWithBuffers`), and a plain call of it is `INVALID_ARGS`, as is the
/// reverse.
pub(crate) enum Invoke {
    Plain(Arc<dyn Fn(CommandContext, String) -> BoxFuture + Send + Sync>),
    Buffers(Arc<dyn Fn(CommandContext, String, Vec<Vec<u8>>) -> BufferFuture + Send + Sync>),
}

/// A command's result as the JSON text its callers get.
pub(crate) fn json_text(result: &impl Serialize) -> Result<String, CommandError> {
    serde_json::to_string(result).map_err(|e| CommandError::internal(format!("result failed to serialise: {e}")))
}

/// A command's args from their JSON text, refused as `call` refuses them.
pub(crate) fn args_from_json<A: DeserializeOwned>(json: &str) -> Result<A, CommandError> {
    serde_json::from_str(json).map_err(|e| CommandError::invalid_args(e.to_string()))
}

/// Type description of one command: its wire name and the arg / result datatypes (before serde mapping).
pub struct CommandSignature {
    pub name: &'static str,
    pub args: DataType,
    pub result: DataType,
}

/// One registered command. Build with `collect_commands!`.
pub struct Command {
    pub name: &'static str,
    pub(crate) invoke: Invoke,
    pub(crate) describe: fn(&mut Types) -> (DataType, DataType),
}

impl Command {
    /// `f` is `async fn(CommandContext, Args) -> Result<Res, CommandError>`: deserialises the args JSON, runs it and
    /// serialises the result. `collect_commands!` calls this.
    pub fn new<F, A, R, Fut>(name: &'static str, f: F) -> Self
    where
        F: Fn(CommandContext, A) -> Fut + Send + Sync + Copy + 'static,
        A: DeserializeOwned + Type + Send + 'static,
        R: Serialize + Type + 'static,
        Fut: Future<Output = Result<R, CommandError>> + Send + 'static,
    {
        Command {
            name,
            invoke: Invoke::Plain(Arc::new(move |ctx, args_json| {
                Box::pin(async move {
                    let args: A = args_from_json(&args_json)?;
                    let result = f(ctx, args).await?;
                    json_text(&result)
                })
            })),
            describe: |types| (types.define::<A>(), types.define::<R>()),
        }
    }

    /// `f` is `async fn(CommandContext, Args, Vec<Vec<u8>>) -> Result<(Res, Vec<Vec<u8>>), CommandError>`: a buffer
    /// command. `collect_buffer_commands!` calls this.
    pub fn new_buffers<F, A, R, Fut>(name: &'static str, f: F) -> Self
    where
        F: Fn(CommandContext, A, Vec<Vec<u8>>) -> Fut + Send + Sync + Copy + 'static,
        A: DeserializeOwned + Type + Send + 'static,
        R: Serialize + Type + 'static,
        Fut: Future<Output = Result<(R, Vec<Vec<u8>>), CommandError>> + Send + 'static,
    {
        Command {
            name,
            invoke: Invoke::Buffers(Arc::new(move |ctx, args_json, buffers| {
                Box::pin(async move {
                    let args: A = serde_json::from_str(&args_json).map_err(|e| CommandError::invalid_args(e.to_string()))?;
                    let (result, returned) = f(ctx, args, buffers).await?;
                    Ok((json_text(&result)?, returned))
                })
            })),
            describe: |types| (types.define::<A>(), types.define::<R>()),
        }
    }

    /// `true` for a command registered with `new_buffers`.
    pub fn takes_buffers(&self) -> bool {
        matches!(self.invoke, Invoke::Buffers(_))
    }

    pub fn signature(&self, types: &mut Types) -> CommandSignature {
        let (args, result) = (self.describe)(types);
        CommandSignature { name: self.name, args, result }
    }
}

/// Like `collect_commands!`, for buffer commands (`async fn(CommandContext, Args, Vec<Vec<u8>>) -> Result<(Res,
/// Vec<Vec<u8>>), CommandError>`).
#[macro_export]
macro_rules! collect_buffer_commands {
    ($($name:ident),* $(,)?) => {
        vec![$($crate::Command::new_buffers(stringify!($name), $name)),*]
    };
}

/// Builds the command table from `#[specta::specta] async fn` items in scope, like tauri-specta's `collect_commands!`.
/// The wire name is the function name (`snake_case`).
#[macro_export]
macro_rules! collect_commands {
    ($($name:ident),* $(,)?) => {
        vec![$($crate::Command::new(stringify!($name), $name)),*]
    };
}
