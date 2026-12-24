// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Cancel checkpoints (S22-1): cancelling at every checkpoint of each entry point stops with the cancelled error,
//! never returns bytes, and an uncancelled run equals the legacy wrapper byte for byte.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::campaign_save::{
    apply_campaign_edits_json, apply_campaign_edits_json_with, read_campaign_state,
    read_campaign_state_with,
};
use crate::cancel::{self, CancelCheck};
use crate::edit::startpos::{
    remove_factions_from_startpos, remove_factions_from_startpos_with, StartposOptions,
};
use crate::error::Result;

const MINI_COMPRESSED: &[u8] = include_bytes!("../tests/fixtures/mini_startpos.compressed.esf");
const MINI_COMPRESSED_REMOVED: &[u8] =
    include_bytes!("../tests/fixtures/mini_removed.compressed.esf");
const STATE: &[u8] = include_bytes!("../tests/fixtures/mini_state.esf");
const SAVE_COMPRESSED: &[u8] = include_bytes!("../tests/fixtures/mini_campaign.compressed.esf");
const GOLDEN: &str = include_str!("../tests/fixtures/mini_campaign.golden.json");

/// A check that counts its calls and turns `true` from the `cancel_at`-th call on (0 = never).
fn counting(cancel_at: usize) -> (CancelCheck, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let check: CancelCheck = Arc::new(move || {
        let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
        cancel_at != 0 && n >= cancel_at
    });
    (check, calls)
}

/// Runs `run` once uncancelled (counting the checkpoints), then cancelled at each checkpoint in turn. A tiny tick
/// interval makes the node walks and the writer count as checkpoints too.
fn sweep<T: PartialEq + std::fmt::Debug>(
    run: impl Fn(CancelCheck) -> Result<T>,
    expected: impl Fn(&T),
) -> usize {
    let (check, calls) = counting(0);
    let baseline = cancel::with_tick_interval(7, || run(check)).unwrap();
    expected(&baseline);
    let total = calls.load(Ordering::SeqCst);
    assert!(total > 10, "expected many checkpoints, got {total}");
    for at in 1..=total {
        let (check, _) = counting(at);
        let outcome = cancel::with_tick_interval(7, || run(check));
        let error = outcome.expect_err(&format!(
            "cancelling at checkpoint {at} of {total} must stop the run"
        ));
        assert!(error.is_cancelled(), "checkpoint {at}: {error}");
    }
    let (check, _) = counting(total + 1);
    let again = cancel::with_tick_interval(7, || run(check)).unwrap();
    assert_eq!(again, baseline, "an uncancelled run is deterministic");
    total
}

#[test]
fn startpos_removal_cancels_at_every_checkpoint() {
    let options = StartposOptions {
        keep_region_owners: true,
        transfers: Vec::new(),
    };
    let request: Vec<String> = ["faction_06", "faction_07", "faction_09"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let legacy = remove_factions_from_startpos(MINI_COMPRESSED, &request, &options, &mut |_| {})
        .unwrap()
        .0;
    assert_eq!(legacy, MINI_COMPRESSED_REMOVED);
    let total = sweep(
        |check| {
            remove_factions_from_startpos_with(
                MINI_COMPRESSED,
                &request,
                &options,
                &mut |_| {},
                check,
            )
            .map(|(bytes, report)| (bytes, report.kept_region_owners))
        },
        |(bytes, _)| assert_eq!(bytes.as_slice(), MINI_COMPRESSED_REMOVED),
    );
    // decompress, parse, key walk, tree, 10 removal passes, write, verify, recompress and the reopen check
    assert!(total >= 25, "{total}");
}

#[test]
fn campaign_read_cancels_at_every_checkpoint() {
    let legacy = read_campaign_state(STATE.to_vec(), None).unwrap();
    sweep(
        |check| read_campaign_state_with(STATE.to_vec(), None, check).map(|state| state.to_json()),
        |json| assert_eq!(json, &legacy),
    );
    let compressed_legacy = read_campaign_state(SAVE_COMPRESSED.to_vec(), None).unwrap();
    sweep(
        |check| {
            read_campaign_state_with(SAVE_COMPRESSED.to_vec(), None, check)
                .map(|state| state.to_json())
        },
        |json| assert_eq!(json, &compressed_legacy),
    );
}

#[test]
fn campaign_edit_cancels_at_every_checkpoint() {
    let golden: serde_json::Value = serde_json::from_str(GOLDEN).unwrap();
    let scenarios = golden.get("scenarios").and_then(|s| s.as_array()).unwrap();
    let scenario = scenarios
        .iter()
        .find(|s| s["name"] == "combined" && s["input"] == "compressed")
        .unwrap();
    let edits = serde_json::to_string(scenario.get("edits").unwrap()).unwrap();
    let (legacy_buffer, legacy_json) = apply_campaign_edits_json(SAVE_COMPRESSED, &edits).unwrap();
    assert!(legacy_buffer.is_some());
    sweep(
        |check| {
            apply_campaign_edits_json_with(SAVE_COMPRESSED, &edits, check)
                .map(|outcome| (outcome.buffer, outcome.applied, outcome.skipped))
        },
        |(buffer, applied, skipped)| {
            assert_eq!(buffer, &legacy_buffer);
            let json: serde_json::Value = serde_json::from_str(&legacy_json).unwrap();
            assert_eq!(json["applied"].as_array().unwrap().len(), applied.len());
            assert_eq!(json["skipped"].as_array().unwrap().len(), skipped.len());
        },
    );
}

#[test]
fn scope_is_restored_and_free_when_absent() {
    assert!(cancel::checkpoint().is_ok());
    let (always, _) = counting(1);
    let result: Result<()> = cancel::with_cancel(always, || Ok(()));
    assert!(result.unwrap_err().is_cancelled());
    // the scope ended with the call: nothing is installed any more
    assert!(cancel::checkpoint().is_ok());
    assert_eq!(cancel::interval(), cancel::TICK_INTERVAL);
}
