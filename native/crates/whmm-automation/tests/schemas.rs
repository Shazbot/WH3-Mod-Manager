// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The MCP `inputSchema` of all 31 operations against what the Node server lists.
use std::collections::HashMap;

use whmm_automation::requests::operations;
use whmm_automation::schema::input_schema;
use whmm_automation::Json;

#[test]
fn the_input_schemas_are_those_of_the_node_server() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../test/fixtures/headlessParity/golden/mcp.json"
    );
    let golden = Json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut listed: HashMap<String, String> = HashMap::new();
    let array = |value: Option<&Json>| value.and_then(Json::as_arr).cloned().unwrap_or_default();
    for session in golden.as_obj().unwrap().values() {
        for exchange in array(session.get("exchanges")) {
            for message in array(exchange.get("received")) {
                for tool in array(message.get("result").and_then(|r| r.get("tools"))) {
                    let name = tool.get("name").and_then(Json::as_str).unwrap().to_string();
                    listed.insert(name, tool.get("inputSchema").unwrap().to_json_string());
                }
            }
        }
    }
    assert_eq!(operations().len(), 31);
    assert_eq!(listed.len(), 31);
    // Launch options the Rust app added: the Node server never listed them.
    let added = [
        "optimizeGame",
        "nativeLogging",
        "lowDetailAssets",
        "lowDetailModAssets",
        "lowDetailSkipDataMods",
    ]
    .map(|key| format!(r#""{key}":{{"type":"boolean"}},"#))
    .concat();
    let excluded = r#","lowDetailExcludedMods":{"maxItems":5000,"type":"array","items":{"type":"string","minLength":1}}"#;
    for (operation, schema) in operations() {
        assert_eq!(
            input_schema(schema).to_json_string().replace(&added, "").replace(excluded, ""),
            listed[*operation],
            "{operation}"
        );
    }
}
