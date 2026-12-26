//! Lifecycle behaviour against the scripted fake host, outside the scenario table: gate ordering of real commands, the
//! Rust-only fixes seen end to end, app exit, pid events and the Linux platform answer.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use serde_json::{json, Value};

use super::super::lifecycle::StartInputs;
use super::fake::Rig;

async fn settle() {
    for _ in 0..300 {
        tokio::task::yield_now().await;
    }
}

fn inputs() -> StartInputs {
    StartInputs {
        executable: Ok(PathBuf::from("WH3AssetHost.exe")),
        parent_pid: 1,
        app_data: None,
    }
}

fn names(rig: &Rig) -> Vec<String> {
    rig.sink.names()
}

fn payloads(rig: &Rig, name: &str) -> Vec<Value> {
    rig.sink
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, p)| p.clone())
        .collect()
}

const INACTIVE: &str = "WH3AssetHost is no longer needed because its viewer tab is inactive.";

/// A stop and a start issued in the same tick (stop first, ordinals 1 and 2) end started, even when the runtime polls
/// the start first.
#[tokio::test]
async fn stop_then_start_in_the_same_tick_end_started_whatever_the_poll_order() {
    let rig = Rig::new(true, HashMap::new());
    let start = tokio::spawn({
        let manager = rig.manager.clone();
        async move { manager.start(2, inputs()).await }
    });
    let stop = tokio::spawn({
        let manager = rig.manager.clone();
        async move { manager.stop(1).await }
    });
    assert!(stop.await.unwrap().success);
    let started = start.await.unwrap();
    assert!(started.success, "{started:?}");
    let state = rig.manager.inner.state();
    assert!(
        state.active
            && state
                .running
                .as_ref()
                .is_some_and(|host| host.session.is_connected())
    );
    assert_eq!(rig.world.hosts.lock().unwrap().len(), 1);
}

/// And the mirror image: start (1) then stop (2), arriving swapped, end stopped. The start fails either with the stop's
/// dispose (its hello was already in flight) or with the inactive tab, depending on how far it got.
#[tokio::test]
async fn start_then_stop_in_the_same_tick_end_stopped_whatever_the_poll_order() {
    let rig = Rig::new(true, HashMap::new());
    let stop = tokio::spawn({
        let manager = rig.manager.clone();
        async move { manager.stop(2).await }
    });
    let start = tokio::spawn({
        let manager = rig.manager.clone();
        async move { manager.start(1, inputs()).await }
    });
    assert!(stop.await.unwrap().success);
    let started = start.await.unwrap();
    assert!(!started.success);
    assert!(
        matches!(
            started.error.as_deref(),
            Some(INACTIVE | "WH3AssetHost client was disposed.")
        ),
        "{started:?}"
    );
    let state = rig.manager.inner.state();
    assert!(!state.active && state.running.is_none());
    assert!(rig
        .world
        .hosts
        .lock()
        .unwrap()
        .iter()
        .all(|host| host.disposed.load(Ordering::SeqCst)));
}

/// Bug fix 1 end to end: the host answers the hello with an error frame whose `requestId` is empty. The start fails at
/// once with the host's message instead of waiting for the 120 s request timeout.
#[tokio::test]
async fn an_empty_request_id_error_frame_fails_the_start_with_the_hosts_message() {
    let script = HashMap::from([(
        "hello".to_string(),
        vec![
            json!({"hostFrame": {"requestId": "", "code": "MalformedJson", "message": "The request was not valid JSON."}}),
        ],
    )]);
    let rig = Rig::new(true, script);
    let started = rig.manager.start(1, inputs()).await;
    assert_eq!(
        (started.success, started.error.as_deref()),
        (false, Some("The request was not valid JSON."))
    );
    // The failed current-generation start disposed the client and reset.
    assert!(names(&rig).contains(&"asset_host_reset".to_string()));
}

#[tokio::test]
async fn the_decision_timer_answers_cancel_to_the_host_and_closes_the_modal() {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    rig.world.hosts.lock().unwrap()[0].send_decision("d1", "skeleton");
    settle().await;
    let requests = payloads(&rig, "asset_host_decision_request");
    assert_eq!(
        requests,
        [
            json!({"requestId":"d1","decision":{"protocolVersion":1,"requestId":"d1","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"skeleton"}})
        ]
    );
    rig.clock.advance(109_999);
    settle().await;
    assert!(payloads(&rig, "asset_host_decision_cancelled").is_empty());
    rig.clock.advance(1);
    settle().await;
    assert_eq!(
        payloads(&rig, "asset_host_decision_cancelled"),
        [json!({"requestId":"d1"})]
    );
    assert_eq!(
        *rig.world.decision_frames.lock().unwrap(),
        [(0, "d1".to_string(), "cancelExport".to_string())]
    );
    assert_eq!(rig.clock.pending(), 0);
}

#[tokio::test]
async fn a_respond_sends_the_answer_to_the_host_and_stops_the_timer() {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    rig.world.hosts.lock().unwrap()[0].send_decision("d1", "skeleton");
    settle().await;
    let answer = rig
        .manager
        .respond_decision(Some("d1".into()), Some("continueWithoutSkeleton".into()));
    assert!(answer.success);
    settle().await;
    assert_eq!(
        *rig.world.decision_frames.lock().unwrap(),
        [(0, "d1".to_string(), "continueWithoutSkeleton".to_string())]
    );
    assert_eq!(rig.clock.pending(), 0);
    rig.clock.advance(200_000);
    settle().await;
    assert!(payloads(&rig, "asset_host_decision_cancelled").is_empty());
}

#[tokio::test]
async fn app_exit_is_idempotent_cancels_decisions_and_refuses_later_starts() {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    rig.world.hosts.lock().unwrap()[0].send_decision("d1", "skeleton");
    settle().await;
    assert!(rig.manager.app_exit(2).await.success);
    assert!(rig.manager.app_exit(3).await.success);
    let resets = names(&rig)
        .iter()
        .filter(|name| *name == "asset_host_reset")
        .count();
    assert_eq!(resets, 1, "the second app exit has nothing to dispose");
    assert_eq!(payloads(&rig, "asset_host_decision_cancelled").len(), 1);
    let later = rig.manager.start(4, inputs()).await;
    assert_eq!(
        (later.success, later.error.as_deref()),
        (false, Some("WH3AssetHost is shutting down."))
    );
    assert_eq!(rig.world.hosts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_pid_is_announced_at_start_and_cleared_when_the_host_is_disposed() {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    assert_eq!(payloads(&rig, "asset_host_pid"), [json!({"pid": 1000})]);
    assert!(rig.manager.stop(2).await.success);
    assert_eq!(
        payloads(&rig, "asset_host_pid"),
        [json!({"pid": 1000}), json!({"pid": null})]
    );
    // A second stop announces nothing more.
    assert!(rig.manager.stop(3).await.success);
    assert_eq!(payloads(&rig, "asset_host_pid").len(), 2);
}

/// The vanilla cache relay has no timeout; stopping the start ends the wait and the start reports the inactive tab.
#[tokio::test]
async fn the_vanilla_cache_relay_has_no_timeout_and_a_stop_cancels_the_wait() {
    let rig = Rig::new(false, HashMap::new());
    let start = tokio::spawn({
        let manager = rig.manager.clone();
        async move { manager.start(1, inputs()).await }
    });
    settle().await;
    assert_eq!(payloads(&rig, "asset_host_vanilla_cache_request").len(), 1);
    rig.clock.advance(3_600_000);
    settle().await;
    assert!(!start.is_finished());
    assert!(rig.manager.stop(2).await.success);
    let started = start.await.unwrap();
    assert_eq!(
        (started.success, started.error.as_deref()),
        (false, Some(INACTIVE))
    );
    assert!(
        !rig.manager.respond_vanilla_cache("vanilla-cache-1", None),
        "the cancelled request is gone"
    );
}

#[tokio::test]
async fn dispose_operation_host_disposes_the_running_host_with_its_decisions_and_other_hosts_with_a_reset(
) {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    rig.world.hosts.lock().unwrap()[0].send_decision("d1", "skeleton");
    settle().await;
    let running = rig.manager.inner.state().running.clone().unwrap();
    rig.manager.inner.dispose_operation_host(&running);
    assert_eq!(payloads(&rig, "asset_host_decision_cancelled").len(), 1);
    assert!(rig.manager.inner.state().running.is_none());
    assert!(names(&rig).contains(&"asset_host_reset".to_string()));
    // A host that is not the running one is disposed with a reset of its own.
    let before = names(&rig)
        .iter()
        .filter(|name| *name == "asset_host_reset")
        .count();
    rig.manager.inner.dispose_operation_host(&running);
    assert_eq!(
        names(&rig)
            .iter()
            .filter(|name| *name == "asset_host_reset")
            .count(),
        before + 1
    );
}

#[tokio::test]
async fn an_unresolvable_executable_fails_inside_the_start_after_the_running_host_was_disposed() {
    let rig = Rig::new(true, HashMap::new());
    assert!(rig.manager.start(1, inputs()).await.success);
    rig.world.hosts.lock().unwrap()[0]
        .connected
        .store(false, Ordering::SeqCst);
    let failed = rig
        .manager
        .start(
            2,
            StartInputs {
                executable: Err("not found".to_string()),
                parent_pid: 1,
                app_data: None,
            },
        )
        .await;
    assert_eq!(
        (failed.success, failed.error.as_deref()),
        (false, Some("not found"))
    );
    assert_eq!(
        names(&rig)
            .iter()
            .filter(|name| *name == "asset_host_reset")
            .count(),
        1
    );
    assert_eq!(
        rig.world.hosts.lock().unwrap().len(),
        1,
        "no second host was launched"
    );
}

/// Off Windows the real launcher needs the app data folder for its connect file; a failed start resets like any other.
/// The connecting launcher itself is tested in `launcher_unix_tests.rs`.
#[cfg(not(windows))]
#[tokio::test]
async fn the_real_launcher_needs_the_app_data_folder_off_windows() {
    use std::sync::{Arc, Mutex};

    let sink = Arc::new(super::fake::RigSink {
        events: Mutex::new(Vec::new()),
        manager: Default::default(),
        auto_vanilla: true,
    });
    let manager = super::super::AssetHostManager::new(sink.clone());
    let started = manager.start(1, inputs()).await;
    assert_eq!(
        (started.success, started.error.as_deref()),
        (false, Some("The app data folder is unknown."))
    );
    assert!(sink.names().contains(&"asset_host_reset".to_string()));
}
