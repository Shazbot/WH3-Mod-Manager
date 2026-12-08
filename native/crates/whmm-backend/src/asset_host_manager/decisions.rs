//! The decision relay (`requestDecisionFromManager`, `respondWh3AssetHostDecision`). Pending decisions are kept per
//! session (bug fix 2): `(session, requestId)`, in arrival order. Everything that settles a decision removes it from
//! this list under its mutex, so respond, the 110 s timer, cancellation and disposal cannot settle one twice.
use std::sync::{Arc, Weak};

use super::clock::TimerHandle;
use super::commands::AssetHostManagerResult;
use super::events::{
    AssetHostDecisionCancelled, AssetHostDecisionPayload, AssetHostDecisionRequest,
};
use super::launcher::HostSession;
use super::{AssetHostManager, Inner};
use crate::asset_host_serve::parse_decision_request;

pub(crate) struct PendingDecision {
    session_id: String,
    request_id: String,
    session: Weak<dyn HostSession>,
    timer: Option<TimerHandle>,
}

impl Inner {
    /// A validated `decisionRequest` frame of session `session_id`: relay it to the renderer and start the 110 s timer.
    pub(crate) fn on_host_decision(
        self: &Arc<Self>,
        session_id: &str,
        session: Weak<dyn HostSession>,
        payload: &str,
    ) {
        let Some(fields) = parse_decision_request(payload) else {
            return;
        };
        let request_id = fields.request_id.clone();
        let weak = self.weak();
        let (timer_session, timer_request) = (session_id.to_string(), request_id.clone());
        let timer = self.clock.after(
            self.config.decision_timeout,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.settle_timeout(&timer_session, &timer_request);
                }
            }),
        );
        {
            let mut pending = self.decisions.lock().unwrap_or_else(|p| p.into_inner());
            // A repeated id of the same session replaces the earlier entry, as the TypeScript map does.
            if let Some(position) = pending
                .iter()
                .position(|p| p.session_id == session_id && p.request_id == request_id)
            {
                if let Some(old) = pending.remove(position).timer {
                    old.cancel();
                }
            }
            pending.push(PendingDecision {
                session_id: session_id.to_string(),
                request_id: request_id.clone(),
                session,
                timer: Some(timer),
            });
        }
        self.emit(&AssetHostDecisionRequest {
            request_id: request_id.clone(),
            decision: AssetHostDecisionPayload {
                protocol_version: 1,
                request_id,
                command: "decisionRequest".to_string(),
                decision_type: "missingSkeleton".to_string(),
                skeleton_name: fields.skeleton_name,
                message: fields.message,
            },
        });
    }

    /// The 110 s timer: answers `cancelExport` to the host and closes the renderer's modal.
    fn settle_timeout(&self, session_id: &str, request_id: &str) {
        let removed = {
            let mut pending = self.decisions.lock().unwrap_or_else(|p| p.into_inner());
            pending
                .iter()
                .position(|p| p.session_id == session_id && p.request_id == request_id)
                .map(|position| pending.remove(position))
        };
        let Some(decision) = removed else { return };
        self.emit(&AssetHostDecisionCancelled {
            request_id: decision.request_id.clone(),
        });
        if let Some(session) = decision.session.upgrade() {
            session.decide(&decision.request_id, "cancelExport");
        }
    }

    /// Cancels every pending decision of the given sessions (dispose, stop, reset, a failed start, app exit): the host is
    /// being torn down, so no answer is sent, only the renderer is told (bug fix 3).
    pub(crate) fn cancel_session_decisions(&self, session_ids: &[&str]) {
        let removed: Vec<PendingDecision> = {
            let mut pending = self.decisions.lock().unwrap_or_else(|p| p.into_inner());
            let (cancelled, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *pending)
                .into_iter()
                .partition(|p| session_ids.contains(&p.session_id.as_str()));
            *pending = kept;
            cancelled
        };
        for decision in removed {
            if let Some(timer) = decision.timer {
                timer.cancel();
            }
            self.emit(&AssetHostDecisionCancelled {
                request_id: decision.request_id,
            });
        }
    }
}

impl AssetHostManager {
    /// `respondWh3AssetHostDecision`; the validation order and the three error texts are the TypeScript ones.
    /// `request_id` / `action` are `None` when the renderer sent something that is not a string.
    pub(crate) fn respond_decision(
        &self,
        request_id: Option<String>,
        action: Option<String>,
    ) -> AssetHostManagerResult {
        let Some(request_id) = request_id.filter(|id| !id.is_empty()) else {
            return AssetHostManagerResult::failed("A decision request id is required.");
        };
        let action = match action.as_deref() {
            Some(action @ ("continueWithoutSkeleton" | "cancelExport")) => action.to_string(),
            _ => return AssetHostManagerResult::failed("Unsupported asset-host decision."),
        };
        let inner = &self.inner;
        let removed = {
            let mut pending = inner.decisions.lock().unwrap_or_else(|p| p.into_inner());
            // The newest session first: an id is unique within a host, and the newest host is the live one.
            pending
                .iter()
                .rposition(|p| p.request_id == request_id)
                .map(|position| pending.remove(position))
        };
        let Some(decision) = removed else {
            return AssetHostManagerResult::failed("The asset-host decision is no longer pending.");
        };
        if let Some(timer) = decision.timer {
            timer.cancel();
        }
        if let Some(session) = decision.session.upgrade() {
            session.decide(&request_id, &action);
        }
        AssetHostManagerResult::ok()
    }
}
