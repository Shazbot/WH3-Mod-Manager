//! `campaign_save_read` and `campaign_save_write` (S22-1) on the `whmm-esf` fixtures.
use serde_json::{json, Value};

use crate::packs::tests::{backend, call, temp_dir};

const PLAIN: &[u8] = include_bytes!("../../whmm-esf/tests/fixtures/mini_campaign.esf");
const COMPRESSED: &[u8] =
    include_bytes!("../../whmm-esf/tests/fixtures/mini_campaign.compressed.esf");
const STATE: &[u8] = include_bytes!("../../whmm-esf/tests/fixtures/mini_state.esf");
const COMBINED_COMPRESSED: &[u8] =
    include_bytes!("../../whmm-esf/tests/fixtures/mini_campaign.combined.compressed.esf");
const MOVE_PLAIN: &[u8] =
    include_bytes!("../../whmm-esf/tests/fixtures/mini_campaign.move.plain.esf");
const GOLDEN: &str = include_str!("../../whmm-esf/tests/fixtures/mini_campaign.golden.json");

fn scenario(name: &str, input: &str) -> Value {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    golden["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name && s["input"] == input)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn read_answers_the_map_text_key_and_warnings() {
    let dir = temp_dir("save-read");
    let b = backend();
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    for (name, bytes, expected) in [
        ("plain.save", PLAIN, "stateNoResources"),
        ("state.save", STATE, "miniState"),
        ("compressed.save", COMPRESSED, "stateNoResources"),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, bytes).unwrap();
        let result = call(
            &b,
            "campaign_save_read",
            json!({"filePath": file.to_string_lossy()}),
        )
        .await
        .unwrap();
        let state = &golden[expected];
        assert_eq!(result["campaignKey"], state["campaignKey"], "{name}");
        assert_eq!(result["warnings"], state["warnings"], "{name}");
        let text = result["text"].as_str().unwrap();
        assert!(text.starts_with("{\"regions\":["), "{name}");
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            parsed,
            json!({"regions": state["regions"], "faction_to_chars": state["faction_to_chars"]}),
            "{name}"
        );
    }
    // a signature the Buildings model does not hold: the read goes on without resources (and logs)
    let file = dir.join("plain.save");
    let unresolved = call(
        &b,
        "campaign_save_read",
        json!({"filePath": file.to_string_lossy(), "buildingsSignature": "nope"}),
    )
    .await
    .unwrap();
    let plain = call(
        &b,
        "campaign_save_read",
        json!({"filePath": file.to_string_lossy()}),
    )
    .await
    .unwrap();
    assert_eq!(unresolved, plain);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn read_failures_use_the_node_texts_and_a_cancelled_read_is_cancelled() {
    let dir = temp_dir("save-read-fail");
    let b = backend();
    let missing = dir.join("missing.save");
    let error = call(
        &b,
        "campaign_save_read",
        json!({"filePath": missing.to_string_lossy()}),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "ENOENT: no such file or directory, open '{}'",
            missing.to_string_lossy()
        )
    );
    let garbage = dir.join("garbage.save");
    std::fs::write(&garbage, b"abc").unwrap();
    let error = call(
        &b,
        "campaign_save_read",
        json!({"filePath": garbage.to_string_lossy()}),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.message,
        "Invalid ESF file: expected at least 16 bytes."
    );
    let ctx = crate::CommandContext::for_test_on_backend(b.clone(), "c");
    ctx.cancel_for_test();
    let file = dir.join("ok.save");
    std::fs::write(&file, STATE).unwrap();
    let args = serde_json::from_value(json!({"filePath": file.to_string_lossy()})).unwrap();
    assert_eq!(
        crate::campaign_save::campaign_save_read(ctx, args)
            .await
            .unwrap_err()
            .code,
        "CANCELLED"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn write_applies_edits_atomically_and_matches_the_fixtures() {
    let dir = temp_dir("save-write");
    let b = backend();
    let source = dir.join("source.save");
    std::fs::write(&source, PLAIN).unwrap();
    let edits = scenario("move", "plain");
    let output = dir.join("out.save");
    let result = call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": edits["edits"].to_string()})).await.unwrap();
    assert_eq!(result["applied"], edits["applied"]);
    assert_eq!(result["skipped"], edits["skipped"]);
    assert_eq!(std::fs::read(&output).unwrap(), MOVE_PLAIN);
    assert_eq!(
        std::fs::read(&source).unwrap(),
        PLAIN,
        "the source is untouched"
    );
    // compressed input, the whole combined scenario
    let combined = scenario("combined", "compressed");
    std::fs::write(&source, COMPRESSED).unwrap();
    call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": combined["edits"].to_string()})).await.unwrap();
    assert_eq!(
        std::fs::read(&output).unwrap(),
        COMBINED_COMPRESSED,
        "an existing output is replaced"
    );
    // nothing applicable: the output is a copy of the source
    let skips = scenario("skips", "plain");
    std::fs::write(&source, PLAIN).unwrap();
    let copy = dir.join("copy.save");
    let result = call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": copy.to_string_lossy(), "editsJson": skips["edits"].to_string()})).await.unwrap();
    assert_eq!(result["applied"], json!([]));
    assert_eq!(std::fs::read(&copy).unwrap(), PLAIN);
    // no temp file stays beside the outputs
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains("whmm-tmp")), "{names:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn write_failures_leave_an_existing_output_untouched() {
    let dir = temp_dir("save-write-fail");
    let b = backend();
    let source = dir.join("source.save");
    std::fs::write(&source, PLAIN).unwrap();
    let output = dir.join("out.save");
    std::fs::write(&output, b"previous").unwrap();
    // a codec failure (the edits type error) writes nothing
    let error = call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": "{}"})).await.unwrap_err();
    assert_eq!(error.message, "edits.actions is not iterable");
    assert_eq!(std::fs::read(&output).unwrap(), b"previous");
    let error = call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": "not json"})).await.unwrap_err();
    assert!(
        error.message.starts_with("Invalid JSON: "),
        "{}",
        error.message
    );
    // a missing source and a missing output folder
    let gone = dir.join("gone.save");
    let error = call(&b, "campaign_save_write", json!({"sourcePath": gone.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": "{\"actions\":[]}"})).await.unwrap_err();
    assert!(
        error
            .message
            .starts_with("ENOENT: no such file or directory, open '"),
        "{}",
        error.message
    );
    let nowhere = dir.join("nowhere").join("out.save");
    let error = call(&b, "campaign_save_write", json!({"sourcePath": source.to_string_lossy(), "outputPath": nowhere.to_string_lossy(), "editsJson": "{\"actions\":[]}"})).await.unwrap_err();
    assert!(
        error
            .message
            .starts_with(&format!("Failed to write {}: ", nowhere.to_string_lossy())),
        "{}",
        error.message
    );
    // a cancelled write
    let ctx = crate::CommandContext::for_test_on_backend(b.clone(), "c");
    ctx.cancel_for_test();
    let args = serde_json::from_value(json!({"sourcePath": source.to_string_lossy(), "outputPath": output.to_string_lossy(), "editsJson": "{\"actions\":[]}"})).unwrap();
    assert_eq!(
        crate::campaign_save::campaign_save_write(ctx, args)
            .await
            .unwrap_err()
            .code,
        "CANCELLED"
    );
    assert_eq!(std::fs::read(&output).unwrap(), b"previous");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resources_are_mapped_by_lower_cased_key_and_a_later_row_wins() {
    use crate::buildings::BuildingsSlotTemplateResource as Row;
    let row = |key: &str, resource: &str| Row {
        key: key.into(),
        resource: resource.into(),
    };
    let map = crate::campaign_save::map_resources(vec![
        row("TPL_Main", "res_main"),
        row("tpl_main", "res_override"),
        row("Tpl_\u{c9}", "res_e"),
    ]);
    assert_eq!(map.len(), 2);
    assert_eq!(map["tpl_main"], "res_override");
    assert_eq!(map["tpl_\u{e9}"], "res_e");
}
