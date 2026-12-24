// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replay of `test/fixtures/dbCloneTreeGolden.json` (the results of the removed TypeScript builders) with the worlds and
//! command arguments `dbCloneTreeGolden.node.test.ts` froze. The arguments stay text: they hold lone surrogates.
use std::collections::HashMap;
use std::sync::Arc;

use crate::golden_support::{golden_text, items, text, World};
use crate::parity_support::{difference, parse_json};
use crate::{Backend, EventSink};

struct Silent;
impl EventSink for Silent {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn db_clone_tree_answers_are_the_golden_ones() {
    let world = World::load("dbCloneTree");
    let backend = Backend::new("1.0.0", Arc::new(Silent));
    let expected = parse_json(&golden_text("dbCloneTreeGolden.json")).unwrap();
    // a path inside a JSON string
    let inside = |path: String| {
        let quoted = serde_json::to_string(&path).unwrap();
        quoted[1..quoted.len() - 1].to_string()
    };
    let mut next: HashMap<String, usize> = HashMap::new();
    for call in items(world.inputs.get("calls").unwrap()) {
        let name = text(call.get("world").unwrap());
        let mut args = text(call.get("args").unwrap()).replace("\"ROOT/", &format!("\"{}/", inside(world.root_text())));
        // the same pack, spelled in capitals with forward slashes
        let spelled = world.path(&format!("{name}/db.pack")).to_uppercase().replace('\\', "/");
        args = args.replace(&format!("SPELLED/{name}/db.pack"), &inside(spelled));
        // only a case-insensitive file system finds the pack under its capital spelling
        if !cfg!(windows) && text(call.get("args").unwrap()).contains("SPELLED/") {
            *next.entry(name.to_string()).or_default() += 1;
            continue;
        }
        let answer = backend.call(text(call.get("command").unwrap()), &args, None).await.unwrap();
        let index = next.entry(name.to_string()).or_default();
        let label = format!("{name} #{index}");
        if let Some(found) = difference(&parse_json(&answer).unwrap(), &expected[name][*index]["ts"], false) {
            panic!("{label}: {found}\n{args}");
        }
        *index += 1;
    }
    let worlds = expected.as_object().unwrap();
    assert_eq!(next.len(), worlds.len());
    for (name, cases) in worlds {
        assert_eq!(next.get(name), Some(&cases.as_array().unwrap().len()), "{name}");
    }
}
