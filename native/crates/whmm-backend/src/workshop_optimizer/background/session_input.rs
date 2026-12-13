use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::events::BackendEvent;

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    #[specta(type = f64)]
    pub wvfc_generation: u64,
    pub game: String,
    pub user_data_units: Vec<u16>,
}

#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionInputRequested {
    pub request_id: String,
}

impl BackendEvent for SessionInputRequested {
    const NAME: &'static str = "workshop_optimizer_background_session_input_requested";
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionInputArgs {
    pub request_id: String,
    pub input: SessionInput,
}

struct Pending {
    id: String,
    response: oneshot::Sender<SessionInput>,
}

#[derive(Default)]
pub(super) struct SessionInputExchange {
    pending: Mutex<Option<Pending>>,
}

struct RequestGuard<'a> {
    exchange: &'a SessionInputExchange,
    id: String,
}

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        self.exchange.take(&self.id);
    }
}

impl SessionInputExchange {
    fn take(&self, id: &str) -> Option<Pending> {
        let mut pending = self.pending.lock().ok()?;
        if pending.as_ref().is_some_and(|request| request.id == id) {
            pending.take()
        } else {
            None
        }
    }

    /// The desktop adapter samples Electron-owned values when the pass reaches the
    /// session open. An update made during folder selection cannot stale this input.
    pub(super) async fn request(&self, ctx: &CommandContext) -> Result<SessionInput, CommandError> {
        ctx.check_cancelled()?;
        let (response, receive) = oneshot::channel();
        let id = whmm_native_patches::helper::host::random_uuid();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| CommandError::internal("optimizer session input lock poisoned"))?;
            if pending.is_some() {
                return Err(CommandError::internal(
                    "optimizer session input already pending",
                ));
            }
            *pending = Some(Pending {
                id: id.clone(),
                response,
            });
        }
        let _request = RequestGuard {
            exchange: self,
            id: id.clone(),
        };
        ctx.emit(&SessionInputRequested { request_id: id });
        tokio::select! {
            biased;
            _ = ctx.cancelled() => Err(CommandError::cancelled()),
            input = receive => input.map_err(|_| CommandError::internal("optimizer session input dropped")),
        }
    }

    fn reply(&self, args: SessionInputArgs) -> bool {
        self.take(&args.request_id)
            .is_some_and(|request| request.response.send(args.input).is_ok())
    }
}

#[specta::specta]
pub async fn workshop_optimizer_background_session_input(
    ctx: CommandContext,
    args: SessionInputArgs,
) -> Result<bool, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .workshop_optimizer_background
        .session_input
        .reply(args))
}

pub fn commands() -> Vec<crate::registry::Command> {
    crate::collect_commands![workshop_optimizer_background_session_input]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::events::EventSink;

    struct Sink(tokio::sync::mpsc::UnboundedSender<SessionInputRequested>);

    impl EventSink for Sink {
        fn emit(&self, name: &str, payload_json: String) {
            assert_eq!(name, SessionInputRequested::NAME);
            self.0
                .send(serde_json::from_str(&payload_json).unwrap())
                .unwrap();
        }
    }

    fn reply(request_id: String) -> SessionInputArgs {
        SessionInputArgs {
            request_id,
            input: SessionInput {
                wvfc_generation: 19,
                game: "wh3".into(),
                user_data_units: "temp".encode_utf16().collect(),
            },
        }
    }

    #[tokio::test]
    async fn uses_the_correlated_value_at_open() {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let ctx = CommandContext::for_test_with_sink(Arc::new(Sink(send)));
        let exchange = SessionInputExchange::default();
        let (input, ()) = tokio::join!(exchange.request(&ctx), async {
            let request = receive.recv().await.unwrap();
            assert!(!exchange.reply(reply("stale".into())));
            assert!(exchange.reply(reply(request.request_id)));
        });
        assert_eq!(input.unwrap().wvfc_generation, 19);
    }

    #[tokio::test]
    async fn cancellation_reaps_the_request_and_ignores_late_replies() {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let ctx = CommandContext::for_test_with_sink(Arc::new(Sink(send)));
        let exchange = SessionInputExchange::default();
        let (input, request) = tokio::join!(exchange.request(&ctx), async {
            let request = receive.recv().await.unwrap();
            ctx.cancel();
            request
        });
        assert_eq!(input.unwrap_err().code, crate::error::CANCELLED);
        assert!(!exchange.reply(reply(request.request_id)));
        assert!(exchange.pending.lock().unwrap().is_none());
    }
}
