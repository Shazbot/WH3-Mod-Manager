//! The faction removal goldens that `test/esfNative.node.test.ts` pinned through the napi call (S22-2 moved them here):
//! 68 cases (one fixture file, `whmm-esf/tests/fixtures/removal_cases.json`) frozen from the former TypeScript
//! implementation: output sha256 and the whole report on success, the error text on failure.

use serde_json::{json, Map, Value};
use whmm_core::sha256::sha256_hex;
use whmm_esf::cancel::never;
use whmm_esf::edit::startpos::{remove_factions_from_startpos_with, StartposOptions, StartposReport};

use crate::buildings::base64_decode;

const CASES: &str = include_str!("../../whmm-esf/tests/fixtures/removal_cases.json");
const MINI: &[u8] = include_bytes!("../../whmm-esf/tests/fixtures/mini_startpos.esf");
const MINI_COMPRESSED: &[u8] = include_bytes!("../../whmm-esf/tests/fixtures/mini_startpos.compressed.esf");

/// The report as the old napi layer handed it to JavaScript (camelCase, the `RemoveFactionsFromStartposReport` shape).
fn report_json(r: &StartposReport) -> Value {
    let report = &r.report;
    let indexed: Map<String, Value> = report.indexed_lists.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let transfers: Map<String, Value> = report.transfers.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    json!({
        "requested": report.requested,
        "removedKeys": report.removed_keys,
        "absentKeys": report.absent_keys,
        "factionsBefore": report.factions_before,
        "factionsAfter": report.factions_after,
        "charactersRemoved": report.characters_removed,
        "mobilesRemoved": report.mobiles_removed,
        "unitsRemoved": report.units_removed,
        "postsRemoved": report.posts_removed,
        "mobileDependents": {
            "beliefsRemoved": report.mobile_dependents.beliefs_removed,
            "mapsRemoved": report.mobile_dependents.maps_removed,
        },
        "relationshipsRemoved": report.relationships_removed,
        "pairsRemoved": report.pairs_removed,
        "indexedLists": indexed,
        "factionIdFieldsRemapped": report.faction_id_fields_remapped,
        "stancesRemoved": report.stances_removed,
        "managersRemoved": report.managers_removed,
        "inactiveTargetsWithoutManager": report.inactive_targets_without_manager,
        "historicalMapsRemoved": report.historical_maps_removed,
        "beliefsRemoved": report.beliefs_removed,
        "familyRemoved": report.family_removed,
        "namesRemoved": report.names_removed,
        "componentsRemoved": report.components_removed,
        "mobileReferencesRemoved": report.mobile_references_removed,
        "dependentReferencesRemoved": report.dependent_references_removed,
        "ownershipRowsRemoved": report.ownership_rows_removed,
        "regionReferencesTransferred": report.region_references_transferred,
        "regionOwnerIdsRemapped": report.region_owner_ids_remapped,
        "provinceOwnerIdsRemapped": report.province_owner_ids_remapped,
        "factionKeyedRows": {
            "removed": report.faction_keyed_rows.removed,
            "remapped": report.faction_keyed_rows.remapped,
        },
        "caiSettlementReferences": {
            "ownersRemapped": report.cai_settlement_references.owners_remapped,
            "garrisonReferencesCleared": report.cai_settlement_references.garrison_references_cleared,
            "regionGroupArraysRemapped": report.cai_settlement_references.region_group_arrays_remapped,
        },
        "caiMilitaryForceBuildingSlotsRemoved": report.cai_military_force_building_slots_removed,
        "caiTechnologiesRemoved": report.cai_technologies_removed,
        "transfers": transfers,
        "keptRegionOwners": r.kept_region_owners,
    })
}

fn input_bytes(input: &Value) -> Vec<u8> {
    if let Some(text) = input.get("base64").and_then(Value::as_str) {
        return base64_decode(text).expect("valid base64 in the fixture");
    }
    let mut bytes = match input["base"].as_str().unwrap() {
        "mini" => MINI.to_vec(),
        "miniCompressed" => MINI_COMPRESSED.to_vec(),
        other => panic!("unknown base {other}"),
    };
    if let Some(at) = input.get("flipAt").and_then(Value::as_u64) {
        bytes[at as usize] ^= input["flipXor"].as_u64().unwrap() as u8;
    }
    bytes
}

#[test]
fn every_removal_case_matches_the_typescript_golden() {
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    assert_eq!(cases.len(), 68);
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        let keys: Vec<String> = case["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_owned()).collect();
        let options = StartposOptions {
            keep_region_owners: case["options"]["keepRegionOwners"].as_bool().unwrap(),
            // JavaScript key order: the fixture's `transfers` object keeps it
            transfers: case["options"]
                .get("transfers")
                .and_then(Value::as_object)
                .map(|map| map.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect())
                .unwrap_or_default(),
        };
        let expected = &case["expected"];
        let outcome = remove_factions_from_startpos_with(&input_bytes(&case["input"]), &keys, &options, &mut |_| {}, never());
        if expected["ok"].as_bool().unwrap() {
            let (bytes, report) = outcome.unwrap_or_else(|e| panic!("{id}: expected success, got {}", e.0));
            assert_eq!(sha256_hex(&bytes), expected["sha256"].as_str().unwrap(), "{id}");
            assert_eq!(report_json(&report), expected["report"], "{id}");
        } else {
            assert_eq!(outcome.unwrap_err().0, expected["error"].as_str().unwrap(), "{id}");
        }
    }
}
