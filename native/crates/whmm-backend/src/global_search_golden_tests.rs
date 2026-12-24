// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replay of `test/fixtures/globalSearchNativeGolden.json` with the calls `globalSearchNative.node.test.ts` froze, plus
//! its assertions about batches, the rigid model scanner, cancel, determinism and the pinned differences.
use std::sync::{Arc, Mutex, OnceLock};

use whmm_core::json::{Json, JsonObject};

use crate::golden_support::{assert_same, at, golden, items, map_strings, object, text, World};
use crate::{Backend, EventSink};

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<(String, String)>>,
    backend: OnceLock<Backend>,
    cancel_at: Mutex<Option<(String, usize)>>,
}

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        let mut events = self.events.lock().unwrap();
        events.push((name.to_string(), payload_json));
        let cancel = self.cancel_at.lock().unwrap().clone();
        if let Some((request_id, at)) = cancel {
            if name == "global_search_progress" && events.iter().filter(|(n, _)| n == name).count() == at {
                self.backend.get().unwrap().cancel(&request_id);
            }
        }
    }
}

struct Run {
    response: Json,
    batches: Vec<Vec<Json>>,
    progress: Vec<Json>,
}

struct Searcher {
    world: World,
    backend: Backend,
    sink: Arc<Recorder>,
}

impl Searcher {
    fn new() -> Searcher {
        let world = World::load("globalSearch");
        // the large pack is frozen compressed
        let packed = world.root.join("mods/alpha.pack.zst");
        let pack = whmm_core::zstd_codec::decompress(&std::fs::read(&packed).unwrap()).unwrap();
        std::fs::write(world.root.join("mods/alpha.pack"), pack).unwrap();
        let sink = Arc::new(Recorder::default());
        let backend = Backend::new("1.0.0", sink.clone());
        let _ = sink.backend.set(backend.clone());
        Searcher { world, backend, sink }
    }

    async fn run(&self, args: &Json, cancel_at: Option<usize>) -> Run {
        self.sink.events.lock().unwrap().clear();
        *self.sink.cancel_at.lock().unwrap() = cancel_at.map(|at| ("search".to_string(), at));
        let args = self.world.real(args).to_json_string();
        let response = self.backend.call("global_search", &args, Some("search")).await.unwrap();
        let mut batches = Vec::new();
        let mut progress = Vec::new();
        for (name, payload) in self.sink.events.lock().unwrap().iter() {
            let payload = Json::parse(payload).unwrap();
            match name.as_str() {
                "global_search_results" => batches.push(items(at(&payload, &["results"])).clone()),
                "global_search_progress" => progress.push(payload),
                _ => {}
            }
        }
        Run { response: Json::parse(&response).unwrap(), batches, progress }
    }

    /// The response without `elapsedMs` and with the temp folder as `<root>`.
    fn normalise(&self, response: &Json) -> JsonObject {
        let root = self.world.root_text();
        let normalised = map_strings(response, &|value| {
            if let Some(rest) = value.strip_prefix(&root) {
                return format!("<root>{}", rest.replace('/', "\\"));
            }
            // paths the frozen vanilla caches hold
            if let Some(rest) = value.strip_prefix("ROOT/") {
                return format!("<root>\\{}", rest.replace('/', "\\"));
            }
            if cfg!(windows) || !value.contains(&root) {
                return value.replace(&root, "<root>");
            }
            // the goldens spell the temp paths as Windows does
            value.replace(&root, "<root>").replace('/', "\\")
        });
        let mut out = normalised.as_obj().unwrap().clone();
        out.remove("elapsedMs");
        out
    }

    /// What the golden stores for a fuzz seed.
    fn digest(&self, response: &Json) -> Json {
        let whole = Json::Obj(self.normalise(response));
        object([
            ("count", Json::Num(items(at(&whole, &["results"])).len() as f64)),
            ("counts", at(&whole, &["counts"]).clone()),
            ("truncated", at(&whole, &["truncated"]).clone()),
            ("sha256", Json::Str(whmm_core::sha256::sha256_hex(whole.to_json_string().as_bytes()))),
        ])
    }

    /// The response as the golden stores it: whole, or with a long result list digested.
    fn snapshot(&self, response: &Json) -> Json {
        let mut out = self.normalise(response);
        let results = items(out.get("results").unwrap()).len();
        if results <= 8 {
            return Json::Obj(out);
        }
        let results_json = out.remove("results").unwrap().to_json_string();
        out.insert("resultCount", Json::Num(results as f64));
        out.insert("resultsSha256", Json::Str(whmm_core::sha256::sha256_hex(results_json.as_bytes())));
        Json::Obj(out)
    }
}

fn results(run: &Run) -> &Vec<Json> {
    items(at(&run.response, &["results"]))
}

fn number(value: &Json, path: &[&str]) -> f64 {
    match at(value, path) {
        Json::Num(n) => *n,
        other => panic!("{path:?} is {}", other.to_json_string()),
    }
}

fn flag(run: &Run, key: &str) -> bool {
    at(&run.response, &[key]).to_json_string() == "true"
}

/// The first target's path: which scan or difference pack a call searches.
fn target(args: &Json) -> String {
    items(at(args, &["targets"]))[0].get("path").and_then(Json::as_str).unwrap_or_default().to_string()
}

fn offsets(run: &Run, encoding: &str) -> Vec<u64> {
    results(run)
        .iter()
        .filter(|hit| text(at(hit, &["encoding"])) == encoding)
        .map(|hit| number(hit, &["offset"]) as u64)
        .collect()
}

/// The golden cases are spread over this many tests, which the harness runs side by side.
const SHARDS: usize = 4;

async fn replay(shard: usize) {
    let search = Searcher::new();
    let expected = golden("globalSearchNativeGolden.json");
    let calls = items(at(&search.world.inputs, &["calls"])).clone();
    for call in calls.iter().filter(|call| call.get("label").is_some()).skip(shard).step_by(SHARDS) {
        let args = at(call, &["args"]);
        let label = text(at(call, &["label"]));
        let run = search.run(args, None).await;
        let fuzz = label.starts_with("fuzz ");
        let stored = if fuzz { search.digest(&run.response) } else { search.snapshot(&run.response) };
        assert_same(&stored, at(&expected, &[label]), label);
        let flat: Vec<Json> = run.batches.concat();
        if !label.starts_with("window ") {
            assert_eq!(Json::Arr(flat).to_json_string(), Json::Arr(results(&run).clone()).to_json_string(), "{label} batches");
        }
        if flag(&run, "success") {
            assert_eq!(text(at(run.progress.last().unwrap(), &["stage"])), "done", "{label}");
            assert_eq!(text(at(&run.progress[0], &["stage"])), "planning", "{label}");
        } else {
            assert!(run.progress.is_empty(), "{label}");
        }
        if label == "all sources and kinds" {
            for (kind, more_than) in [("db", 5.0), ("loc", 3.0), ("text", 5.0), ("rigidModel", 3.0)] {
                assert!(number(&run.response, &["counts", kind]) > more_than, "{kind}");
            }
            assert!(items(at(&run.response, &["warnings"])).len() > 2);
            let reasons: Vec<&str> = items(at(&run.response, &["skippedFiles"])).iter().map(|s| text(at(s, &["reason"]))).collect();
            assert_eq!(reasons, ["unreadable"]);
        }
        if label == "missing and garbage packs" {
            let warnings = items(at(&run.response, &["warnings"]));
            assert!(
                warnings.iter().map(text).any(|w| w.contains("missing.pack: could not read pack (ENOENT: no such file or directory, open '")),
                "{}",
                at(&run.response, &["warnings"]).to_json_string()
            );
        }
    }
}

macro_rules! golden_shards {
    ($($name:ident: $shard:literal),*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() {
            replay($shard).await;
        }
    )*};
}

golden_shards!(global_search_golden_cases_1: 0, global_search_golden_cases_2: 1, global_search_golden_cases_3: 2, global_search_golden_cases_4: 3);

/// Every golden case has a frozen call, and the assertions of the calls without one.
#[tokio::test(flavor = "multi_thread")]
async fn global_search_scanner_batches_cancel_and_pinned_differences() {
    let search = Searcher::new();
    let expected = golden("globalSearchNativeGolden.json");
    let mut labels = JsonObject::new();
    let mut unlabelled = Vec::new();
    let mut pinned = Vec::new();
    for call in items(at(&search.world.inputs, &["calls"])) {
        let args = at(call, &["args"]);
        if target(args).starts_with("ROOT/diff/") {
            pinned.push(args.clone());
        }
        match call.get("label").and_then(Json::as_str) {
            Some(label) => {
                labels.insert(label.to_string(), Json::Null);
            }
            None => unlabelled.push(args.clone()),
        }
    }
    let unused: Vec<&String> = expected.as_obj().unwrap().keys().filter(|key| !labels.contains_key(key)).collect();
    assert!(unused.is_empty(), "golden cases without a frozen call: {unused:?}");

    check_scanner(&search, &unlabelled).await;
    check_batches_cancel_determinism(&search, &unlabelled).await;
    check_pinned_differences(&search, &pinned).await;
}

/// The eight calls of "the rigid model scanner", in the order the test made them.
async fn check_scanner(search: &Searcher, unlabelled: &[Json]) {
    let scans: Vec<&Json> = unlabelled.iter().filter(|args| target(args).starts_with("ROOT/scan/")).collect();
    assert_eq!(scans.len(), 8);
    let mut runs = Vec::new();
    for args in scans {
        runs.push(search.run(args, None).await);
    }
    assert!(offsets(&runs[0], "utf16le").contains(&2));
    assert!(offsets(&runs[1], "utf16le").contains(&1));
    assert!(offsets(&runs[2], "utf8").contains(&4));
    assert_eq!((results(&runs[3]).len(), flag(&runs[3], "truncated")), (2, false));
    assert_eq!((results(&runs[4]).len(), flag(&runs[4], "truncated")), (2, true));
    assert_eq!(offsets(&runs[5], "utf8"), [7]);
    assert!(results(&runs[6]).is_empty());
    assert!(results(&runs[7]).is_empty());
}

async fn check_batches_cancel_determinism(search: &Searcher, unlabelled: &[Json]) {
    let per_file = |limit: f64| {
        unlabelled
            .iter()
            .find(|args| args.get("maxResultsPerFile").is_some_and(|v| matches!(v, Json::Num(n) if *n == limit)) && text(at(args, &["query"])) == "e")
            .expect("a frozen call")
    };
    let long = per_file(100000.0);
    let full = search.run(long, None).await;
    assert!(results(&full).len() > 200);
    assert!(full.batches.len() > 1 && full.batches.iter().all(|batch| batch.len() <= 200));
    assert_eq!(Json::Arr(full.batches.concat()).to_json_string(), Json::Arr(results(&full).clone()).to_json_string());

    let cancelled = search.run(long, Some(3)).await;
    assert!(flag(&cancelled, "success") && flag(&cancelled, "canceled"));
    let found = results(&cancelled);
    assert!(found.len() < results(&full).len());
    assert_eq!(Json::Arr(found.clone()).to_json_string(), Json::Arr(results(&full)[..found.len()].to_vec()).to_json_string());
    assert_eq!(text(at(cancelled.progress.last().unwrap(), &["currentLabel"])), "Search stopped early");

    let repeated = per_file(50.0);
    let first = search.snapshot(&search.run(repeated, None).await.response).to_json_string();
    for _ in 0..3 {
        assert_eq!(search.snapshot(&search.run(repeated, None).await.response).to_json_string(), first);
    }
}

/// Where the Rust engine pins behaviour the TypeScript one did not have.
async fn check_pinned_differences(search: &Searcher, pinned: &[Json]) {
    let mut checked = [0; 5];
    for args in pinned {
        let run = search.run(args, None).await;
        let count = |kind: &str| number(&run.response, &["counts", kind]);
        match target(args).rsplit('/').next().unwrap() {
            "schema.pack" => {
                assert_eq!(count("db"), 1.0);
                checked[0] += 1;
            }
            "utf8.pack" => {
                assert_eq!(text(at(&results(&run)[0], &["value"])), "caf\u{e9} needle");
                assert_eq!(number(&results(&run)[0], &["matchStart"]), 5.0);
                checked[1] += 1;
            }
            "i64.pack" => {
                assert_eq!(text(at(&results(&run)[0], &["value"])), "9007199254740993");
                checked[2] += 1;
            }
            "flag.pack" => {
                assert_eq!(count("db"), 1.0);
                checked[3] += 1;
            }
            "fold.pack" => {
                // the literal searches of the same pack are golden cases
                if at(args, &["regex"]).to_json_string() == "true" {
                    assert_eq!(count("text"), 1.0);
                    checked[4] += 1;
                }
            }
            other => panic!("unknown difference pack {other}"),
        }
    }
    assert_eq!(checked, [1, 1, 1, 1, 2]);
}
