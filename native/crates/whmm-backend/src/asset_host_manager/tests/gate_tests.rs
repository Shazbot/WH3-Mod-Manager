use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::gate::{Gate, LOST_ORDINAL_TIMEOUT};
use super::clock::ManualClock;

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn gate() -> (Arc<Gate>, ManualClock, Arc<Mutex<Vec<u32>>>) {
    let clock = ManualClock::default();
    (
        Arc::new(Gate::new(Arc::new(clock.clone()), LOST_ORDINAL_TIMEOUT)),
        clock,
        Arc::default(),
    )
}

/// Spawns a command that enters the gate with `ordinal`, logs, and releases the ticket at once.
fn command(
    gate: &Arc<Gate>,
    log: &Arc<Mutex<Vec<u32>>>,
    ordinal: u32,
) -> tokio::task::JoinHandle<()> {
    let (gate, log) = (gate.clone(), log.clone());
    tokio::spawn(async move {
        let _ticket = gate.enter(ordinal).await;
        log.lock().unwrap().push(ordinal);
    })
}

#[tokio::test]
async fn commands_arriving_out_of_order_are_admitted_in_ordinal_order() {
    let (gate, _clock, log) = gate();
    for ordinal in [3, 1, 4, 2] {
        command(&gate, &log, ordinal);
    }
    settle().await;
    assert_eq!(*log.lock().unwrap(), [1, 2, 3, 4]);
    assert_eq!(gate.next(), 5);
}

#[tokio::test]
async fn the_next_ordinal_waits_for_the_ticket_to_be_dropped() {
    let (gate, _clock, log) = gate();
    let first = gate.enter(1).await;
    command(&gate, &log, 2);
    settle().await;
    assert!(
        log.lock().unwrap().is_empty(),
        "ordinal 2 must wait while ticket 1 is held"
    );
    drop(first);
    settle().await;
    assert_eq!(*log.lock().unwrap(), [2]);
}

#[tokio::test]
async fn a_lost_ordinal_is_skipped_after_five_seconds_and_a_late_arrival_is_admitted_at_once() {
    let (gate, clock, log) = gate();
    // Ordinal 1 never arrives (a lost number): 2 and 3 wait for it.
    command(&gate, &log, 3);
    command(&gate, &log, 2);
    settle().await;
    clock.advance(LOST_ORDINAL_TIMEOUT.as_millis() as u64 - 1);
    settle().await;
    assert!(log.lock().unwrap().is_empty());
    clock.advance(1);
    settle().await;
    assert_eq!(
        *log.lock().unwrap(),
        [2, 3],
        "the lowest waiting ordinal skips ahead, the next follows it"
    );
    // The lost one shows up after all: admitted immediately, unordered, and it releases nothing.
    command(&gate, &log, 1);
    settle().await;
    assert_eq!(*log.lock().unwrap(), [2, 3, 1]);
    assert_eq!(gate.next(), 4);
}

#[tokio::test]
async fn the_timer_is_cancelled_when_the_ordinal_arrives_in_time() {
    let (gate, clock, log) = gate();
    command(&gate, &log, 2);
    settle().await;
    command(&gate, &log, 1);
    settle().await;
    assert_eq!(*log.lock().unwrap(), [1, 2]);
    assert_eq!(clock.pending(), 0, "no lost-ordinal timer is left behind");
    clock.advance(Duration::from_secs(60).as_millis() as u64);
    assert_eq!(gate.next(), 3);
}
