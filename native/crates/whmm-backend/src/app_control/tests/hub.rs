use std::sync::Arc;

use crate::app_control::hub::{Hub, LaunchOutcome};

fn started() -> LaunchOutcome {
    LaunchOutcome { started: true, message: None }
}

#[test]
fn a_stale_launch_outcome_is_ignored() {
    let hub = Arc::new(Hub::default());
    hub.launch_begin(1);
    assert!(hub.launch_in_progress());
    // The wait gave up (D-AC-LAUNCH-STUCK) and a later launch began: the old reporter must not settle the new one.
    hub.clear_launch();
    assert!(!hub.launch_in_progress());
    hub.launch_begin(2);
    assert!(!hub.launch_outcome(1, started()));
    assert!(hub.launch_in_progress());
    assert!(hub.launch_outcome(2, started()));
    assert!(!hub.launch_in_progress());
    assert!(!hub.launch_outcome(2, started()), "an outcome is reported once");
}

#[test]
fn a_waiter_gets_the_next_outcome_and_unregisters_on_drop() {
    let hub = Arc::new(Hub::default());
    let mut waiter = hub.wait_for_outcome();
    hub.launch_begin(7);
    assert!(hub.launch_outcome(7, LaunchOutcome { started: false, message: Some("no".into()) }));
    assert_eq!(waiter.rx.try_recv().unwrap().message.as_deref(), Some("no"));
    let dropped = hub.wait_for_outcome();
    drop(dropped);
    hub.launch_begin(8);
    assert!(hub.launch_outcome(8, started()));
}

#[test]
fn game_requests_exclude_each_other() {
    let hub = Arc::new(Hub::default());
    let guard = hub.try_acquire().expect("free");
    assert!(hub.try_acquire().is_none());
    assert!(hub.status_launch_in_progress());
    drop(guard);
    assert!(!hub.status_launch_in_progress());
    hub.launch_begin(1);
    assert!(hub.try_acquire().is_none(), "a launch the renderer began also blocks");
}

#[test]
fn one_server_at_a_time() {
    let hub = Arc::new(Hub::default());
    let first = hub.try_serve().expect("first");
    assert!(hub.try_serve().is_none());
    drop(first);
    assert!(hub.try_serve().is_some());
}
