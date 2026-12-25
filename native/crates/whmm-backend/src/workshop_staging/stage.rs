use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

use super::plan::{StageArgs, StageError, StageReply};
use super::progress::{self, StagingPhase, StagingProgress};

struct CancellationLink(tokio::task::JoinHandle<()>);

impl Drop for CancellationLink {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn workshop_staging_stage(
    ctx: CommandContext,
    args: StageArgs,
) -> Result<StageReply, CommandError> {
    let skip_registration = if let Some(request_id) = args.skip_request_id.as_deref() {
        Some(ctx.backend().begin(Some(request_id))?)
    } else {
        None
    };
    let optimizer_ctx = skip_registration
        .as_ref()
        .map(|(skip_ctx, _guard)| ctx.with_cancel_token(skip_ctx.cancel_token()));
    let _cancellation_link = optimizer_ctx.as_ref().map(|optimizer_ctx| {
        let stage_ctx = ctx.clone();
        let optimizer_ctx = optimizer_ctx.clone();
        CancellationLink(tokio::spawn(async move {
            tokio::select! {
                _ = stage_ctx.cancelled() => optimizer_ctx.cancel(),
                _ = optimizer_ctx.cancelled() => {},
            }
        }))
    });
    let plan = match super::plan::build(&ctx, optimizer_ctx.as_ref(), &args).await {
        Ok(plan) => plan,
        Err(error) => {
            if error.code == "CANCELED" {
                progress::emit(
                    &ctx,
                    StagingProgress {
                        phase: StagingPhase::Canceled,
                        current: 0,
                        total: 0,
                        file_index: None,
                        file_count: None,
                        bytes_copied: None,
                        total_bytes: None,
                        mod_name: None,
                        message: Some("Workshop mod staging canceled".into()),
                        fraction: None,
                        mods_done: None,
                        mods_total: None,
                        from_cache: None,
                    },
                );
            }
            return Ok(StageReply::Error(error));
        }
    };
    if ctx.is_cancelled() {
        progress::emit(
            &ctx,
            StagingProgress {
                phase: StagingPhase::Canceled,
                current: 0,
                total: plan.entries.len() as u64,
                file_index: None,
                file_count: None,
                bytes_copied: None,
                total_bytes: None,
                mod_name: None,
                message: Some("Workshop mod staging canceled".into()),
                fraction: None,
                mods_done: None,
                mods_total: None,
                from_cache: None,
            },
        );
        return Ok(StageReply::Error(StageError {
            code: "CANCELED".into(),
            message: "Workshop mod staging was canceled.".into(),
            required_bytes: None,
            available_bytes: None,
            destination_path: Some(plan.destination_path),
        }));
    }
    match super::execute::execute(&ctx, optimizer_ctx.as_ref(), &plan, &args).await {
        Ok(result) => Ok(StageReply::Result(result)),
        Err(error) => Ok(StageReply::Error(error)),
    }
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![workshop_staging_stage]
}

#[cfg(test)]
mod tests {
    use crate::events::EventSink;
    use std::sync::{Arc, Mutex};

    struct CancelAtCheckpoint {
        backend: Mutex<Option<crate::Backend>>,
        events: Mutex<Vec<serde_json::Value>>,
    }

    impl EventSink for CancelAtCheckpoint {
        fn emit(&self, name: &str, payload_json: String) {
            if name != "workshop_staging_progress" {
                return;
            }
            let payload: serde_json::Value = serde_json::from_str(&payload_json).unwrap();
            if payload["phase"] == "checkpointing" {
                if let Some(backend) = self.backend.lock().unwrap().as_ref() {
                    backend.cancel("stage-cancel");
                }
            }
            self.events.lock().unwrap().push(payload);
        }
    }

    #[tokio::test]
    async fn cancellation_after_checkpoint_emits_one_terminal_with_checkpoint_count() {
        let root = std::env::temp_dir().join(format!(
            "whmm-stage-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workshop = root.join("workshop");
        let game = root.join("game");
        std::fs::create_dir_all(&workshop).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        let source = workshop.join("one.pack");
        std::fs::write(&source, b"small staging pack").unwrap();
        let sink = Arc::new(CancelAtCheckpoint {
            backend: Mutex::new(None),
            events: Mutex::new(Vec::new()),
        });
        let backend = crate::Backend::new("test", sink.clone());
        *sink.backend.lock().unwrap() = Some(backend.clone());
        let args = serde_json::json!({
            "gameFolder": game,
            "dataFolder": root.join("data"),
            "mode": "copy",
            "mods": [{"name":"one.pack", "path":source, "isEnabled":true}]
        });
        let result: serde_json::Value = serde_json::from_str(
            &backend
                .call(
                    "workshop_staging_stage",
                    &args.to_string(),
                    Some("stage-cancel"),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result["code"], "CANCELED");
        let events = sink.events.lock().unwrap();
        let terminal = events
            .iter()
            .filter(|event| event["phase"] == "canceled")
            .collect::<Vec<_>>();
        assert_eq!(terminal.len(), 1);
        assert_eq!(terminal[0]["current"], 1);
        drop(events);
        std::fs::remove_dir_all(root).unwrap();
    }
}
