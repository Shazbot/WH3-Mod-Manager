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

/// Type description of one command: its wire name and the arg / result datatypes (before serde mapping).
pub struct CommandSignature {
    pub name: &'static str,
    pub args: DataType,
    pub result: DataType,
}

/// One registered command. Build with `collect_commands!`.
pub struct Command {
    pub name: &'static str,
    pub(crate) invoke: Arc<dyn Fn(CommandContext, String) -> BoxFuture + Send + Sync>,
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
            invoke: Arc::new(move |ctx, args_json| {
                Box::pin(async move {
                    let args: A = serde_json::from_str(&args_json).map_err(|e| CommandError::invalid_args(e.to_string()))?;
                    let result = f(ctx, args).await?;
                    serde_json::to_string(&result).map_err(|e| CommandError::internal(format!("result failed to serialise: {e}")))
                })
            }),
            describe: |types| (types.define::<A>(), types.define::<R>()),
        }
    }

    pub fn signature(&self, types: &mut Types) -> CommandSignature {
        let (args, result) = (self.describe)(types);
        CommandSignature { name: self.name, args, result }
    }
}

/// Builds the command table from `#[specta::specta] async fn` items in scope, like tauri-specta's `collect_commands!`.
/// The wire name is the function name (`snake_case`).
#[macro_export]
macro_rules! collect_commands {
    ($($name:ident),* $(,)?) => {
        vec![$($crate::Command::new(stringify!($name), $name)),*]
    };
}
