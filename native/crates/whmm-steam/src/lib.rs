use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

const INSTALLED: u32 = 4;
const NEEDS_UPDATE: u32 = 8;
const DOWNLOADING: u32 = 16;
const DOWNLOAD_PENDING: u32 = 32;

/// Steam API surface used by the legacy Steam worker. Tests inject a fake implementation.
pub trait SteamClient {
    fn subscribed_items(&mut self) -> Result<Vec<u64>, String>;
    fn download(&mut self, id: u64, high_priority: bool) -> Result<bool, String>;
    fn unsubscribe(&mut self, id: u64) -> Result<(), String>;
    fn subscribe(&mut self, id: u64) -> Result<(), String>;
    fn finish_subscriptions(&mut self) {}
    fn get_items(&mut self, ids: &[u64]) -> Result<Vec<Value>, String>;
    fn get_items_each(&mut self, ids: &[u64]) -> Vec<Result<Vec<Value>, String>> {
        ids.iter().map(|id| self.get_items(&[*id])).collect()
    }
    fn dependencies(&mut self, id: u64) -> Result<Vec<u64>, String>;
    fn dependencies_many(&mut self, ids: &[u64]) -> Vec<Result<Vec<u64>, String>> {
        ids.iter().map(|id| self.dependencies(*id)).collect()
    }
    fn author_name(&mut self, id: u64, retry: bool) -> Result<String, String>;
    fn state(&mut self, id: u64) -> Result<u32, String>;
    fn install_info(&mut self, id: u64) -> Result<Option<Value>, String>;
    fn download_info(&mut self, id: u64) -> Result<Option<(u64, u64)>, String>;
    fn create_item(&mut self, app_id: u32) -> Result<(u64, bool), CreateItemError>;
    #[allow(clippy::too_many_arguments)]
    fn update_item(
        &mut self,
        id: u64,
        app_id: u32,
        content_path: &str,
        preview_path: &str,
        tags: &[String],
        title: Option<&str>,
        progress: &mut dyn FnMut(Value),
    ) -> Result<(u64, bool), Value>;
}

#[derive(Debug)]
pub enum CreateItemError {
    Synchronous,
    Rejected(String),
}

pub trait Timer {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&mut self, ms: u64);
}

pub struct SystemTimer(Instant);
impl Default for SystemTimer {
    fn default() -> Self {
        Self(Instant::now())
    }
}
impl Timer for SystemTimer {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
    fn sleep_ms(&mut self, ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }
}

#[derive(Debug, PartialEq)]
pub struct RunResult {
    pub exit_code: i32,
    pub delay_ms: u64,
}

fn parse_ids(raw: Option<&String>) -> Vec<u64> {
    raw.map(String::as_str)
        .unwrap_or("")
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|s| s.parse().ok())
        .collect()
}
pub fn parse_mode_item_ids(argv: &[String]) -> Vec<u64> {
    parse_ids(argv.get(4))
}

fn push(send: &mut dyn FnMut(Value) -> Result<(), String>, msg: Value) {
    if let Err(error) = send(json!({"msg": msg})) {
        append_sublog(&format!("ERROR stdout: {error}"));
    }
}
fn try_push(send: &mut dyn FnMut(Value) -> Result<(), String>, msg: Value) -> Result<(), String> {
    send(json!({"msg":msg}))
}

pub fn append_sublog(message: &str) {
    let path = std::env::var_os("WHMM_SUBLOG_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join("wh3-mod-manager")
                .join("sublog.txt")
        });
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(file, "{message}")
    })();
    if let Err(error) = result {
        eprintln!("Unable to write Steam worker diagnostics: {error}");
    }
}

fn item_payload(client: &mut dyn SteamClient, ids: &[u64]) -> Vec<Value> {
    if ids.is_empty() {
        return Vec::new();
    }
    match client.get_items(ids) {
        Ok(items) => items,
        Err(error) => {
            append_sublog(&format!(
                "ERROR getItems.batch ids={}: {error}",
                ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",")
            ));
            client
                .get_items_each(ids)
                .into_iter()
                .zip(ids)
                .flat_map(|(result, id)| match result {
                    Ok(items) => items,
                    Err(error) => {
                        append_sublog(&format!("ERROR getItems.single ids={id}: {error}"));
                        Vec::new()
                    }
                })
                .collect()
        }
    }
}

fn value_string(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

/// Runs one live Steam worker mode. Messages are already JSON IPC payloads; the executable adds
/// the line protocol envelope and writes one JSON object per line.
pub fn run_mode(
    client: &mut dyn SteamClient,
    argv: &[String],
    timer: &mut dyn Timer,
    send: &mut dyn FnMut(Value) -> Result<(), String>,
) -> RunResult {
    let mode = argv.get(3).map(String::as_str).unwrap_or("");
    let mut result = RunResult {
        exit_code: 0,
        delay_ms: 0,
    };
    match mode {
        "justRun" => result.delay_ms = 200,
        "getSubscribedIds" => {
            if let Ok(ids) = client.subscribed_items() {
                push(
                    send,
                    Value::Array(ids.into_iter().map(|id| json!(id.to_string())).collect()),
                );
            }
            result.delay_ms = 300;
        }
        "download" => {
            for id in argv.get(4).map(String::as_str).unwrap_or("").split(';') {
                if let Ok(id) = id.parse::<u64>() {
                    if let Ok(ok) = client.download(id, false) {
                        push(send, json!(format!("for id: {ok}")));
                    }
                }
            }
            result.delay_ms = 300;
        }
        "unsubscribe" => {
            for id in argv.get(4).map(String::as_str).unwrap_or("").split(';') {
                if let Ok(id) = id.parse::<u64>() {
                    let _ = client.unsubscribe(id);
                }
            }
            result.delay_ms = 200;
            timer.sleep_ms(200);
            push(send, json!("done"));
            result.delay_ms = 0;
        }
        "getItems" => {
            let items = item_payload(client, &parse_ids(argv.get(4)));
            push(send, json!(items));
            result.delay_ms = 200;
        }
        "getModsData" => {
            let ids = parse_ids(argv.get(4));
            let items = item_payload(client, &ids);
            let mut dependencies = Map::new();
            for (id, result) in ids.iter().zip(client.dependencies_many(&ids)) {
                let deps = match result {
                    Ok(deps) => deps,
                    Err(error) => {
                        append_sublog(&format!("ERROR getItemDependencies ids={id}: {error}"));
                        Vec::new()
                    }
                };
                dependencies.insert(
                    id.to_string(),
                    json!(deps.iter().map(u64::to_string).collect::<Vec<_>>()),
                );
            }
            let mut seen_authors = HashSet::new();
            let author_ids = items
                .iter()
                .filter_map(|item| item.pointer("/owner/steamId64").map(value_string))
                .filter(|id| seen_authors.insert(id.clone()))
                .collect::<Vec<_>>();
            let mut authors = Map::new();
            let mut unknown_authors = Vec::new();
            for id in author_ids {
                if let Ok(numeric) = id.parse::<u64>() {
                    let name = client
                        .author_name(numeric, false)
                        .unwrap_or_else(|_| "[unknown]".into());
                    if name == "[unknown]" {
                        unknown_authors.push((id, numeric, name));
                    } else {
                        authors.insert(id, json!(name));
                    }
                }
            }
            timer.sleep_ms(1500);
            for (id, numeric, old_name) in unknown_authors {
                let name = client.author_name(numeric, true).unwrap_or(old_name);
                authors.insert(id, json!(name));
            }
            let diagnostics = items
                .iter()
                .map(|item| {
                    let id = item
                        .get("publishedFileId")
                        .map(value_string)
                        .unwrap_or_default();
                    let remote = item.get("timeUpdated").cloned().unwrap_or(Value::Null);
                    let mut d = Map::new();
                    d.insert("workshopId".into(), json!(id));
                    d.insert("remoteTimestamp".into(), remote.clone());
                    if let Ok(num) = id.parse::<u64>() {
                        match client.install_info(num) {
                            Ok(Some(info)) => {
                                if let Some(value) = info.get("timestamp") {
                                    d.insert("installedTimestamp".into(), value.clone());
                                }
                                match client.state(num) {
                                    Ok(state) => {
                                        d.insert("state".into(), json!(state));
                                        if let Some(value) = info.get("folder") {
                                            d.insert("installFolder".into(), value.clone());
                                        }
                                        if let Some(value) = info.get("sizeOnDisk") {
                                            d.insert(
                                                "sizeOnDisk".into(),
                                                json!(value_string(value)),
                                            );
                                        }
                                    }
                                    Err(error) => {
                                        d.clear();
                                        d.insert("workshopId".into(), json!(id));
                                        d.insert("remoteTimestamp".into(), remote);
                                        d.insert("error".into(), json!(error));
                                    }
                                }
                            }
                            Ok(None) => match client.state(num) {
                                Ok(state) => {
                                    d.insert("state".into(), json!(state));
                                }
                                Err(error) => {
                                    d.insert("error".into(), json!(error));
                                }
                            },
                            Err(error) => {
                                d.insert("error".into(), json!(error));
                            }
                        }
                    }
                    Value::Object(d)
                })
                .collect::<Vec<_>>();
            push(
                send,
                json!({"mods": items, "dependencies": dependencies, "authors": authors, "installInfoDiagnostics": diagnostics}),
            );
            result.delay_ms = 200;
        }
        "checkState" => {
            let ids = parse_ids(argv.get(4));
            let expected = argv
                .get(5)
                .map(String::as_str)
                .unwrap_or("")
                .split(';')
                .filter_map(|pair| {
                    let (id, ts) = pair.split_once(':')?;
                    if !id.bytes().all(|b| b.is_ascii_digit())
                        || !ts.bytes().all(|b| b.is_ascii_digit())
                    {
                        return None;
                    }
                    Some((id.to_owned(), ts.parse::<u64>().ok()?))
                })
                .collect::<HashMap<_, _>>();
            let force = argv.get(6).map(String::as_str) == Some("force");
            let started = timer.now_ms();
            let mut last_activity = started;
            let mut retried = HashSet::new();
            let mut items: Vec<Value> = ids.iter().filter_map(|id| {
                let state = match client.state(*id) { Ok(s) => s, Err(e) => return Some(json!({"workshopId":id.to_string(),"initialState":0,"finalState":0,"status":"request-failed","requestAccepted":false,"error":e})) };
                let install = match client.install_info(*id) {
                    Ok(value) => value,
                    Err(error) => return Some(json!({"workshopId":id.to_string(),"initialState":state,"finalState":state,"status":"request-failed","requestAccepted":false,"error":error})),
                };
                let installed = install.as_ref().and_then(|v| v.get("timestamp")).and_then(Value::as_u64);
                let target = expected.get(&id.to_string()).copied();
                if !force && state & NEEDS_UPDATE == 0 { return None; }
                if force && target.zip(installed).is_some_and(|(t, i)| i >= t) {
                    let mut done=json!({"workshopId":id.to_string(),"initialState":state,"finalState":state,"status":"updated","requestAccepted":true});
                    if let Some(ts)=installed {done["installTimestampBefore"]=json!(ts);done["installTimestampAfter"]=json!(ts);}
                    return Some(done);
                }
                let active = state & (DOWNLOADING | DOWNLOAD_PENDING) != 0;
                let request = if active { Ok(true) } else { client.download(*id, true) };
                let accepted = request.as_ref().copied().unwrap_or(false);
                let mut initial=json!({"workshopId":id.to_string(),"initialState":state,"finalState":state,"status":if active {"already-downloading"} else if accepted {"requested"} else {"request-failed"},"requestAccepted":accepted});
                if let Err(error)=request {initial["error"]=json!(error);}
                if let Some(ts)=installed {initial["installTimestampBefore"]=json!(ts);}
                Some(initial)
            }).collect();
            if try_push(
                send,
                json!({"type":"started","checkedCount":ids.len(),"items":items}),
            )
            .is_err()
            {
                append_sublog("ERROR checkState.send: IPC send rejected");
                push(
                    send,
                    json!({"type":"finished","checkedCount":ids.len(),"items":[{"workshopId":"unknown","initialState":0,"finalState":0,"status":"request-failed","requestAccepted":false,"error":"IPC send rejected"}]}),
                );
                result.exit_code = 1;
                return result;
            }
            loop {
                let pending = items.iter().any(|i| {
                    matches!(
                        i["status"].as_str(),
                        Some("requested" | "already-downloading" | "downloading")
                    )
                });
                if !pending {
                    break;
                }
                timer.sleep_ms(1000);
                let elapsed = timer.now_ms().saturating_sub(started);
                let mut changed = false;
                for item in &mut items {
                    if !matches!(
                        item["status"].as_str(),
                        Some("requested" | "already-downloading" | "downloading")
                    ) {
                        continue;
                    }
                    let id = item["workshopId"]
                        .as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or_default();
                    let state = match client.state(id) {
                        Ok(v) => v,
                        Err(e) => {
                            item["status"] = json!("request-failed");
                            item["error"] = json!(e);
                            changed = true;
                            continue;
                        }
                    };
                    let info = match client.download_info(id) {
                        Ok(value) => value,
                        Err(error) => {
                            item["status"] = json!("request-failed");
                            item["error"] = json!(error);
                            changed = true;
                            continue;
                        }
                    };
                    let install = match client.install_info(id) {
                        Ok(value) => value,
                        Err(error) => {
                            item["status"] = json!("request-failed");
                            item["error"] = json!(error);
                            changed = true;
                            continue;
                        }
                    };
                    let ts = install
                        .as_ref()
                        .and_then(|v| v.get("timestamp"))
                        .and_then(Value::as_u64);
                    let target = expected.get(&id.to_string()).copied();
                    if item["finalState"] != json!(state) {
                        changed = true;
                        last_activity = timer.now_ms();
                    }
                    item["finalState"] = json!(state);
                    if let Some((cur, total)) = info.filter(|(c, t)| *c > 0 || *t > 0) {
                        if item["downloadedBytes"] != json!(cur.to_string())
                            || item["totalBytes"] != json!(total.to_string())
                        {
                            changed = true;
                            last_activity = timer.now_ms();
                        }
                        item["downloadedBytes"] = json!(cur.to_string());
                        item["totalBytes"] = json!(total.to_string());
                    }
                    if state & NEEDS_UPDATE == 0
                        && state & INSTALLED != 0
                        && target.is_none_or(|t| ts.is_some_and(|v| v >= t))
                    {
                        item["status"] = json!("updated");
                        if let Some(ts) = ts {
                            item["installTimestampAfter"] = json!(ts);
                        }
                        changed = true;
                        last_activity = timer.now_ms();
                        continue;
                    }
                    let active = state & (DOWNLOADING | DOWNLOAD_PENDING) != 0;
                    if active && item["status"] != "downloading" {
                        item["status"] = json!("downloading");
                        changed = true;
                        last_activity = timer.now_ms();
                    } else if !active && item["status"] == "downloading" {
                        item["status"] = json!("requested");
                        changed = true;
                    }
                    if elapsed >= 30_000 && info.is_none() && retried.insert(id) {
                        let accepted = client.download(id, true).unwrap_or(false);
                        item["retryAccepted"] = json!(accepted);
                        changed = true;
                        if accepted {
                            last_activity = timer.now_ms();
                        }
                    }
                }
                if timer.now_ms().saturating_sub(last_activity) >= 300_000 {
                    for item in &mut items {
                        if matches!(
                            item["status"].as_str(),
                            Some("requested" | "already-downloading" | "downloading")
                        ) {
                            item["status"] = json!("timed-out");
                            changed = true;
                        }
                    }
                }
                if changed {
                    push(
                        send,
                        json!({"type":"progress","checkedCount":ids.len(),"items":items}),
                    );
                }
            }
            push(
                send,
                json!({"type":"finished","checkedCount":ids.len(),"items":items}),
            );
        }
        "upload" => {
            match client.create_item(argv.get(2).and_then(|s| s.parse().ok()).unwrap_or_default()) {
                Ok((id, needs)) => push(
                    send,
                    json!({"type":"success","workshopId":id.to_string(),"needsToAcceptAgreement":needs}),
                ),
                Err(CreateItemError::Synchronous) => push(send, json!({"type":"error"})),
                Err(CreateItemError::Rejected(error)) => {
                    append_sublog(&format!("ERROR createItem: {error}"));
                    result.exit_code = 1;
                    return result;
                }
            }
            result.delay_ms = 300;
        }
        "update" => {
            let Some(id) = argv.get(4).and_then(|s| s.parse::<u64>().ok()) else {
                result.exit_code = 1;
                return result;
            };
            let tags = match argv.get(7).map(String::as_str) {
                Some(value) if !value.is_empty() => {
                    value.split(';').map(str::to_owned).collect::<Vec<_>>()
                }
                _ => vec!["mod".into()],
            };
            let title = argv.get(8).filter(|s| !s.is_empty()).map(String::as_str);
            let path = argv.get(5).map(String::as_str).unwrap_or("");
            let preview = argv.get(6).map(String::as_str).unwrap_or("");
            let mut progress = |message| push(send, message);
            match client.update_item(
                id,
                argv.get(2).and_then(|s| s.parse().ok()).unwrap_or_default(),
                path,
                preview,
                &tags,
                title,
                &mut progress,
            ) {
                Ok((updated_id, needs)) => {
                    push(
                        send,
                        json!({"type":"success","itemId":updated_id,"needsToAcceptAgreement":needs}),
                    );
                    let _ = client.download(id, false);
                }
                Err(err) => push(send, json!({"type":"error","err":err})),
            }
            result.delay_ms = 300;
        }
        "sub" => {
            for id in argv.get(4).map(String::as_str).unwrap_or("").split(';') {
                let Ok(id) = id.parse() else {
                    result.exit_code = 1;
                    return result;
                };
                let _ = client.subscribe(id);
            }
            client.finish_subscriptions();
            timer.sleep_ms(200);
            push(send, json!("done"));
            result.delay_ms = 0;
        }
        _ => {}
    }
    result
}

#[cfg(feature = "test-fake")]
pub mod fake {
    use super::*;
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    };
    pub struct FakeTimer {
        pub clock: Arc<AtomicU64>,
    }
    impl FakeTimer {
        pub fn new() -> Self {
            Self {
                clock: Arc::new(AtomicU64::new(0)),
            }
        }
    }
    impl Default for FakeTimer {
        fn default() -> Self {
            Self::new()
        }
    }
    impl Timer for FakeTimer {
        fn now_ms(&self) -> u64 {
            self.clock.load(Ordering::SeqCst)
        }
        fn sleep_ms(&mut self, ms: u64) {
            self.clock.fetch_add(ms, Ordering::SeqCst);
        }
    }

    /// Fixture fake deliberately has no Steam initialization path.
    pub struct FakeSteamClient {
        pub case: String,
        state_calls: usize,
        download_calls: usize,
    }
    impl FakeSteamClient {
        pub fn new(case: &str) -> Self {
            Self {
                case: case.into(),
                state_calls: 0,
                download_calls: 0,
            }
        }
    }
    fn fake_item(id: u64) -> Value {
        json!({
            "publishedFileId":id.to_string(),"creatorAppId":1,"consumerAppId":1,"title":format!("Synthetic item {id}"),
            "description":"Synthetic description","owner":{"steamId64":"9007199254740993","steamId32":"123","accountId":123},
            "timeCreated":10,"timeUpdated":20,"timeAddedToUserList":30,"visibility":0,"banned":false,"acceptedForUse":true,
            "tags":["synthetic"],"tagsTruncated":false,"url":"https://example.invalid/item","numUpvotes":1,"numDownvotes":0,"numChildren":0,
            "statistics":{"numSubscriptions":"123456789012345","numFavorites":"2","numFollowers":"3","numUniqueSubscriptions":"4","numUniqueFavorites":"5","numUniqueFollowers":"6","numUniqueWebsiteViews":"7","reportScore":"8","numSecondsPlayed":"9","numPlaytimeSessions":"10","numComments":"11","numSecondsPlayedDuringTimePeriod":"12","numPlaytimeSessionsDuringTimePeriod":"13"}
        })
    }
    impl SteamClient for FakeSteamClient {
        fn subscribed_items(&mut self) -> Result<Vec<u64>, String> {
            Ok(vec![123, 456])
        }
        fn download(&mut self, id: u64, _: bool) -> Result<bool, String> {
            self.download_calls += 1;
            Ok(!(self.case == "checkState-timeout" && self.download_calls > 1) && id != 0)
        }
        fn unsubscribe(&mut self, _: u64) -> Result<(), String> {
            Ok(())
        }
        fn subscribe(&mut self, _: u64) -> Result<(), String> {
            Ok(())
        }
        fn get_items(&mut self, ids: &[u64]) -> Result<Vec<Value>, String> {
            if self.case == "getItems-bulk-recovery" && ids.len() > 1 {
                return Err("batch failed".into());
            }
            if self.case == "getItems-bulk-recovery" && ids.first() == Some(&202) {
                return Err("single failed".into());
            }
            Ok(ids.iter().map(|id| fake_item(*id)).collect())
        }
        fn dependencies(&mut self, _: u64) -> Result<Vec<u64>, String> {
            if self.case == "getModsData-dependency-error" {
                Err("dependencies unavailable".into())
            } else {
                Ok(vec![301, 302])
            }
        }
        fn author_name(&mut self, _: u64, retry: bool) -> Result<String, String> {
            Ok(if retry || self.case == "getModsData-known-author" {
                "Synthetic author"
            } else {
                "[unknown]"
            }
            .into())
        }
        fn state(&mut self, _id: u64) -> Result<u32, String> {
            self.state_calls += 1;
            match self.case.as_str() {
                "checkState-request-error" => Err("state unavailable".into()),
                "checkState-progress-success" => Ok(match self.state_calls {
                    1 => 8,
                    2 => 24,
                    _ => 4,
                }),
                "checkState-retry" => Ok(if self.state_calls <= 31 { 8 } else { 4 }),
                "checkState-timeout" => Ok(8),
                "checkState-force" => Ok(4),
                _ => Ok(4),
            }
        }
        fn install_info(&mut self, _: u64) -> Result<Option<Value>, String> {
            Ok(Some(
                json!({"timestamp":if self.case=="checkState-retry"&&self.state_calls<=31{1}else{30},"state":4,"folder":"synthetic/101","sizeOnDisk":"9876543210"}),
            ))
        }
        fn download_info(&mut self, _: u64) -> Result<Option<(u64, u64)>, String> {
            Ok(if self.case == "checkState-progress-success" {
                Some(if self.state_calls == 2 {
                    (12, 100)
                } else {
                    (100, 100)
                })
            } else {
                None
            })
        }
        fn create_item(&mut self, _: u32) -> Result<(u64, bool), CreateItemError> {
            if self.case == "upload-sync-error" {
                Err(CreateItemError::Synchronous)
            } else {
                Ok((777, true))
            }
        }
        fn update_item(
            &mut self,
            id: u64,
            _: u32,
            _: &str,
            _: &str,
            _: &[String],
            _: Option<&str>,
            progress: &mut dyn FnMut(Value),
        ) -> Result<(u64, bool), Value> {
            progress(json!({"type":"progress","status":3,"progress":5,"total":10}));
            if self.case == "update-progress-error" {
                Err(json!({}))
            } else {
                Ok((id, false))
            }
        }
    }
}

#[cfg(all(test, feature = "test-fake"))]
mod tests {
    use super::*;
    use crate::fake::{FakeSteamClient, FakeTimer};

    fn fixture() -> Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../test/fixtures/steamWorker/protocol.json"
        );
        serde_json::from_slice(&std::fs::read(path).expect("S6-1 protocol fixture"))
            .expect("valid fixture JSON")
    }

    fn check(case: &str, mode: &str, tail: &[&str]) {
        let mut argv = vec!["node".into(), "sub.js".into(), "1".into(), mode.into()];
        argv.extend(tail.iter().map(|value| (*value).to_owned()));
        let mut client = FakeSteamClient::new(case);
        let mut timer = FakeTimer::new();
        let clock = timer.clock.clone();
        let mut actual = Vec::new();
        let result = run_mode(&mut client, &argv, &mut timer, &mut |value| {
            if case == "checkState-rejection"
                && value.pointer("/msg/type").and_then(Value::as_str) == Some("started")
            {
                Err("IPC send rejected".into())
            } else {
                actual.push((
                    clock.load(std::sync::atomic::Ordering::SeqCst),
                    value["msg"].clone(),
                ));
                Ok(())
            }
        });
        let expected = fixture()[case]["sent"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry["at"].as_u64().unwrap(), entry["message"].clone()))
            .collect::<Vec<_>>();
        let expected_exit = fixture()[case]["exits"][0]["at"].as_u64().unwrap();
        assert_eq!(actual, expected, "protocol messages for {case}");
        assert_eq!(
            result.exit_code,
            fixture()[case]["exits"][0]["code"].as_i64().unwrap() as i32
        );
        assert_eq!(
            timer.now_ms() + result.delay_ms,
            expected_exit,
            "exit time for {case}"
        );
    }

    #[test]
    fn matches_s6_1_protocol_goldens() {
        check("justRun", "justRun", &[]);
        check("getSubscribedIds", "getSubscribedIds", &[]);
        check("download", "download", &["11;22"]);
        check("unsubscribe", "unsubscribe", &["11;22"]);
        check("getModsData", "getModsData", &["101"]);
        check("getModsData-dependency-error", "getModsData", &["101"]);
        check("checkState-progress-success", "checkState", &["101"]);
        check("checkState-request-error", "checkState", &["101"]);
        check("checkState-rejection", "checkState", &["101"]);
        check("checkState-retry", "checkState", &["101"]);
        check("checkState-timeout", "checkState", &["101"]);
        check(
            "checkState-force",
            "checkState",
            &["101;202", "101:30", "force"],
        );
        check("getItems-bulk-recovery", "getItems", &["101,202"]);
        check("upload-success", "upload", &[]);
        check("upload-sync-error", "upload", &[]);
        check(
            "update-progress-success",
            "update",
            &["101", "content", "preview", "tagA;tagB", "Title"],
        );
        check(
            "update-progress-error",
            "update",
            &["101", "content", "preview", "tagA"],
        );
        check("sub", "sub", &["11;22"]);
    }

    #[test]
    fn get_mods_data_keeps_the_unconditional_author_delay() {
        let mut client = FakeSteamClient::new("getModsData-known-author");
        let mut timer = FakeTimer::new();
        let clock = timer.clock.clone();
        let mut times = Vec::new();
        let argv = vec![
            "node".into(),
            "sub.js".into(),
            "1".into(),
            "getModsData".into(),
            "101".into(),
        ];
        let result = run_mode(&mut client, &argv, &mut timer, &mut |message| {
            times.push(clock.load(std::sync::atomic::Ordering::SeqCst));
            let _ = message;
            Ok(())
        });
        assert_eq!(times, [1500]);
        assert_eq!(timer.now_ms() + result.delay_ms, 1700);
    }
}
