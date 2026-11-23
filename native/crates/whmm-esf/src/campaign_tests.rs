//! Tests for the campaign save port. The goldens in `tests/fixtures/mini_campaign.*` are produced by the TypeScript
//! implementation (`test/esfCampaignSaveNative.node.test.ts`, `WHMM_WRITE_ESF_FIXTURES=1`).

use std::collections::HashMap;

use crate::campaign_save::{apply_campaign_edits_json, parse_resource_map, read_campaign_state};
use crate::campaign_state::{extract_from_buffer, health_percent};
use crate::edit::campaign_edits::{apply_campaign_edits, ApplyOptions, LAND_RANK_XP_THRESHOLDS};
use crate::json::{self, js_num_str, js_round, parse, to_js_string, to_number, truthy, Json};

const PLAIN: &[u8] = include_bytes!("../tests/fixtures/mini_campaign.esf");
const COMPRESSED: &[u8] = include_bytes!("../tests/fixtures/mini_campaign.compressed.esf");
const STATE: &[u8] = include_bytes!("../tests/fixtures/mini_state.esf");
const STATE_STARTPOS: &[u8] = include_bytes!("../tests/fixtures/mini_state_startpos.esf");
const GOLDEN: &str = include_str!("../tests/fixtures/mini_campaign.golden.json");

fn fixture(name: &str) -> &'static [u8] {
    match name {
        "mini_campaign.building.plain.esf" => include_bytes!("../tests/fixtures/mini_campaign.building.plain.esf"),
        "mini_campaign.combined.compressed.esf" => {
            include_bytes!("../tests/fixtures/mini_campaign.combined.compressed.esf")
        }
        "mini_campaign.combined.plain.esf" => include_bytes!("../tests/fixtures/mini_campaign.combined.plain.esf"),
        "mini_campaign.diplo_treaties.plain.esf" => {
            include_bytes!("../tests/fixtures/mini_campaign.diplo_treaties.plain.esf")
        }
        "mini_campaign.diplo_vassal_turn.plain.esf" => {
            include_bytes!("../tests/fixtures/mini_campaign.diplo_vassal_turn.plain.esf")
        }
        "mini_campaign.move.plain.esf" => include_bytes!("../tests/fixtures/mini_campaign.move.plain.esf"),
        "mini_campaign.transfer.compressed.esf" => {
            include_bytes!("../tests/fixtures/mini_campaign.transfer.compressed.esf")
        }
        "mini_campaign.transfer.plain.esf" => include_bytes!("../tests/fixtures/mini_campaign.transfer.plain.esf"),
        "mini_campaign.unit_health_xp.plain.esf" => {
            include_bytes!("../tests/fixtures/mini_campaign.unit_health_xp.plain.esf")
        }
        other => panic!("fixture {other} is not embedded"),
    }
}

fn golden() -> Json {
    parse(GOLDEN).expect("golden json")
}

fn strings(value: &Json) -> Vec<String> {
    match value {
        Json::Arr(items) => items.iter().map(|i| to_js_string(Some(i))).collect(),
        other => panic!("not an array: {other:?}"),
    }
}

#[test]
fn extracts_the_golden_state_with_and_without_resources() {
    let golden = golden();
    let resources: HashMap<String, String> =
        parse_resource_map(&json_text(golden.get("resources").unwrap())).unwrap();
    for outer in [PLAIN, COMPRESSED] {
        let with = read_campaign_state(outer.to_vec(), Some(&resources)).unwrap();
        assert_eq!(&parse(&with).unwrap(), golden.get("state").unwrap());
        let without = read_campaign_state(outer.to_vec(), None).unwrap();
        assert_eq!(&parse(&without).unwrap(), golden.get("stateNoResources").unwrap());
    }
}

#[test]
fn extracts_special_cases_from_save_and_startpos_roots() {
    let golden = golden();
    let save = read_campaign_state(STATE.to_vec(), None).unwrap();
    assert_eq!(&parse(&save).unwrap(), golden.get("miniState").unwrap());
    let startpos = read_campaign_state(STATE_STARTPOS.to_vec(), None).unwrap();
    assert_eq!(&parse(&startpos).unwrap(), golden.get("miniStateStartpos").unwrap());

    let state = extract_from_buffer(STATE, None).unwrap();
    assert_eq!(state.campaign_key.as_deref(), Some("wh3_main_combi"));
    // The garrison commander and the out-of-play character are left out; the embedded champion is off-map.
    let chars = &state.faction_to_chars[0].chars;
    assert_eq!(chars.iter().map(|c| c.id).collect::<Vec<_>>(), vec![122, 140]);
    assert_eq!((chars[1].x, chars[1].y), (65535, 65535));
    assert_eq!(chars[0].units.as_ref().unwrap()[1].health, 50.0);
    assert_eq!(state.regions[1].faction, None);
    assert_eq!(state.regions[1].buildings, None);
    let diplo = &state.faction_to_chars[0].diplo;
    assert_eq!(diplo.war, ["other_63"]);
    assert_eq!(diplo.mil_ally, ["other_64"]);
    assert_eq!(diplo.non_aggression, ["other_64"]);
    assert_eq!(diplo.trade, ["other_65"]);
    assert_eq!(diplo.mil_access, ["other_65"]);
    assert!(!state.warnings.is_empty());
}

fn json_text(value: &Json) -> String {
    match value {
        Json::Null => "null".to_string(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => {
            let mut out = String::new();
            json::write_num(&mut out, *n);
            out
        }
        Json::Str(s) => {
            let mut out = String::new();
            json::write_str(&mut out, s);
            out
        }
        Json::Arr(items) => format!("[{}]", items.iter().map(json_text).collect::<Vec<_>>().join(",")),
        Json::Obj(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(k, v)| {
                    let mut key = String::new();
                    json::write_str(&mut key, k);
                    format!("{key}:{}", json_text(v))
                })
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

#[test]
fn applies_every_golden_scenario_byte_identically() {
    let golden = golden();
    let Some(Json::Arr(scenarios)) = golden.get("scenarios") else { panic!("scenarios") };
    assert!(scenarios.len() >= 8);
    for scenario in scenarios {
        let name = to_js_string(scenario.get("name"));
        let input = if to_js_string(scenario.get("input")) == "plain" { PLAIN } else { COMPRESSED };
        let edits = scenario.get("edits").unwrap();
        let outcome = apply_campaign_edits(input, edits, &ApplyOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        // The sparse tree (default) and the full tree write the same bytes.
        let full = apply_campaign_edits(input, edits, &ApplyOptions { full_tree: true, ..Default::default() })
            .unwrap_or_else(|e| panic!("{name} (full tree): {e}"));
        assert_eq!(full, outcome, "{name}: sparse and full tree differ");
        assert_eq!(outcome.applied, strings(scenario.get("applied").unwrap()), "{name} applied");
        assert_eq!(outcome.skipped, strings(scenario.get("skipped").unwrap()), "{name} skipped");
        match scenario.get("output") {
            Some(Json::Str(file)) => {
                assert!(outcome.buffer.as_deref() == Some(fixture(file)), "{name}: output bytes differ");
            }
            _ => assert!(outcome.buffer.is_none(), "{name}: expected the save to be unchanged"),
        }
    }
}

#[test]
fn json_entry_point_returns_the_result_object() {
    let golden = golden();
    let Some(Json::Arr(scenarios)) = golden.get("scenarios") else { panic!("scenarios") };
    let scenario = scenarios.iter().find(|s| to_js_string(s.get("name")) == "move").unwrap();
    let (buffer, result) = apply_campaign_edits_json(PLAIN, &json_text(scenario.get("edits").unwrap())).unwrap();
    assert!(buffer.is_some());
    let result = parse(&result).unwrap();
    assert_eq!(strings(result.get("applied").unwrap()), strings(scenario.get("applied").unwrap()));
    assert_eq!(strings(result.get("skipped").unwrap()), Vec::<String>::new());
}

#[test]
fn reports_the_typescript_error_text_for_invalid_edits() {
    let golden = golden();
    let Some(Json::Arr(invalid)) = golden.get("invalid") else { panic!("invalid") };
    assert!(invalid.len() >= 5);
    for case in invalid {
        let name = to_js_string(case.get("name"));
        let error = apply_campaign_edits(PLAIN, case.get("edits").unwrap(), &ApplyOptions::default())
            .expect_err(&name);
        assert_eq!(error.to_string(), to_js_string(case.get("error")), "{name}");
    }
}

#[test]
fn rewrites_unchanged_saves_only_when_asked() {
    let edits = parse("{\"actions\":[]}").unwrap();
    let untouched = apply_campaign_edits(PLAIN, &edits, &ApplyOptions::default()).unwrap();
    assert!(untouched.buffer.is_none());
    let rewritten = apply_campaign_edits(PLAIN, &edits, &ApplyOptions { always_rewrite: true, ..Default::default() }).unwrap();
    // The writer reproduces the source exactly when nothing changed.
    assert_eq!(rewritten.buffer.as_deref(), Some(PLAIN));
}

#[test]
fn repack_of_a_transfer_matches_the_compressed_golden() {
    let golden = golden();
    let Some(Json::Arr(scenarios)) = golden.get("scenarios") else { panic!("scenarios") };
    let transfer = scenarios
        .iter()
        .find(|s| to_js_string(s.get("name")) == "transfer" && to_js_string(s.get("input")) == "compressed")
        .unwrap();
    let outcome = apply_campaign_edits(COMPRESSED, transfer.get("edits").unwrap(), &ApplyOptions::default()).unwrap();
    assert_eq!(outcome.buffer.as_deref(), Some(fixture("mini_campaign.transfer.compressed.esf")));
    assert_eq!(outcome.applied.len(), 1);
}

#[test]
fn rejects_malformed_files_with_the_codec_messages() {
    let edits = parse("{\"actions\":[]}").unwrap();
    let message = |bytes: &[u8]| apply_campaign_edits(bytes, &edits, &ApplyOptions::default()).unwrap_err().to_string();
    assert_eq!(message(&[]), "Invalid ESF file: expected at least 16 bytes.");
    assert_eq!(message(&[0; 10]), "Invalid ESF file: expected at least 16 bytes.");
    let mut unknown = vec![0x34, 0x12, 0, 0];
    unknown.resize(44, 0);
    assert!(message(&unknown).len() > 0);
    let error = read_campaign_state(PLAIN[..PLAIN.len() - 6].to_vec(), None).unwrap_err();
    assert!(!error.to_string().is_empty());
}

#[test]
fn javascript_number_text() {
    for (value, text) in [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (122.0, "122"),
        (-5.5, "-5.5"),
        (0.000001, "0.000001"),
        (1e-7, "1e-7"),
        (1.5e-7, "1.5e-7"),
        (1e21, "1e+21"),
        (1.2345e25, "1.2345e+25"),
        (123456789012345680000.0, "123456789012345680000"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
    ] {
        assert_eq!(js_num_str(value), text);
    }
}

#[test]
fn javascript_coercions() {
    assert_eq!(to_number(Some(&Json::Str(" 12 ".into()))), 12.0);
    assert_eq!(to_number(Some(&Json::Str("".into()))), 0.0);
    assert_eq!(to_number(Some(&Json::Str("0x1f".into()))), 31.0);
    assert_eq!(to_number(Some(&Json::Str("1e3".into()))), 1000.0);
    assert_eq!(to_number(Some(&Json::Str("Infinity".into()))), f64::INFINITY);
    assert_eq!(to_number(Some(&Json::Str("-Infinity".into()))), f64::NEG_INFINITY);
    for bad in ["abc", "1 2", "inf", "nan", "1e", "+", ".", "0x", "1_000"] {
        assert!(to_number(Some(&Json::Str(bad.into()))).is_nan(), "{bad}");
    }
    assert_eq!(to_number(Some(&Json::Str(".5".into()))), 0.5);
    assert_eq!(to_number(Some(&Json::Str("5.".into()))), 5.0);
    assert_eq!(to_number(None).is_nan(), true);
    assert_eq!(to_number(Some(&Json::Null)), 0.0);
    assert_eq!(to_number(Some(&Json::Bool(true))), 1.0);
    assert!(!truthy(Some(&Json::Num(f64::NAN))));
    assert!(truthy(Some(&Json::Arr(vec![]))));
    assert_eq!(to_js_string(None), "undefined");
    assert_eq!(to_js_string(Some(&Json::Arr(vec![Json::Num(1.0), Json::Null, Json::Str("a".into())]))), "1,,a");
    assert_eq!(js_round(2.5), 3.0);
    assert_eq!(js_round(-2.5), -2.0);
    assert_eq!(js_round(0.49999999999999994), 0.0);
    assert_eq!(js_round(4.5), 5.0);
}

#[test]
fn json_parser_keeps_order_and_decodes_escapes() {
    let value = parse(" {\"b\":1,\"a\":[true,null,\"x\\u00e9\\ud83d\\ude00\\n\"],\"b\":2.5e1} ").unwrap();
    let Json::Obj(entries) = &value else { panic!() };
    assert_eq!(entries.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    assert_eq!(value.get("b"), Some(&Json::Num(25.0)));
    assert_eq!(
        value.get("a"),
        Some(&Json::Arr(vec![Json::Bool(true), Json::Null, Json::Str("x\u{e9}\u{1f600}\n".into())]))
    );
    assert!(parse("{\"a\":}").is_err());
    assert!(parse("[1,]").is_err());
    assert!(parse("1 2").is_err());
    assert!(parse("").is_err());
}

#[test]
fn health_percent_matches_the_extractor() {
    assert_eq!(health_percent(45, 90), 50.0);
    assert_eq!(health_percent(7, 0), 100.0);
    assert_eq!(health_percent(200, 100), 100.0);
    assert_eq!(health_percent(1, 3), (1.0f64 / 3.0) * 100.0);
    assert_eq!(LAND_RANK_XP_THRESHOLDS[3], 2400);
}
