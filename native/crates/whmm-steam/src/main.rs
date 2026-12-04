use serde_json::{json, Map, Value};
use std::io::{self, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use steamworks::{AppId, Client, FileType, PublishedFileId, SteamId, UGCStatisticType};
use whmm_steam::{CreateItemError, SteamClient, SystemTimer};

struct RealSteamClient {
    client: Client,
    pending_subscriptions: Vec<mpsc::Receiver<Result<(), String>>>,
}

impl RealSteamClient {
    fn wait<T>(&self, rx: mpsc::Receiver<T>) -> Result<T, String> {
        rx.recv().map_err(|e| e.to_string())
    }

    fn map_item(q: &steamworks::QueryResults<'_>, index: u32) -> Option<Value> {
        let item = q.get(index)?;
        let mut owner = Map::new();
        owner.insert("steamId64".into(), json!(item.owner.raw().to_string()));
        owner.insert("steamId32".into(), json!(item.owner.steamid32()));
        owner.insert("accountId".into(), json!(item.owner.account_id().raw()));
        let stats = [
            ("numSubscriptions", UGCStatisticType::Subscriptions),
            ("numFavorites", UGCStatisticType::Favorites),
            ("numFollowers", UGCStatisticType::Followers),
            (
                "numUniqueSubscriptions",
                UGCStatisticType::UniqueSubscriptions,
            ),
            ("numUniqueFavorites", UGCStatisticType::UniqueFavorites),
            ("numUniqueFollowers", UGCStatisticType::UniqueFollowers),
            (
                "numUniqueWebsiteViews",
                UGCStatisticType::UniqueWebsiteViews,
            ),
            ("reportScore", UGCStatisticType::Reports),
            ("numSecondsPlayed", UGCStatisticType::SecondsPlayed),
            ("numPlaytimeSessions", UGCStatisticType::PlaytimeSessions),
            ("numComments", UGCStatisticType::Comments),
            (
                "numSecondsPlayedDuringTimePeriod",
                UGCStatisticType::SecondsPlayedDuringTimePeriod,
            ),
            (
                "numPlaytimeSessionsDuringTimePeriod",
                UGCStatisticType::PlaytimeSessionsDuringTimePeriod,
            ),
        ];
        let mut statistics = Map::new();
        for (key, kind) in stats {
            statistics.insert(
                key.into(),
                json!(q
                    .statistic(index, kind)
                    .filter(|v| *v != 0)
                    .map(|v| v.to_string())
                    .unwrap_or_default()),
            );
        }
        let mut value = Map::new();
        value.insert(
            "publishedFileId".into(),
            json!(item.published_file_id.0.to_string()),
        );
        if let Some(id) = item.creator_app_id {
            value.insert("creatorAppId".into(), json!(id.0));
        }
        if let Some(id) = item.consumer_app_id {
            value.insert("consumerAppId".into(), json!(id.0));
        }
        value.insert("title".into(), json!(item.title));
        value.insert("description".into(), json!(item.description));
        value.insert("owner".into(), Value::Object(owner));
        value.insert("timeCreated".into(), json!(item.time_created));
        value.insert("timeUpdated".into(), json!(item.time_updated));
        value.insert(
            "timeAddedToUserList".into(),
            json!(item.time_added_to_user_list),
        );
        value.insert("visibility".into(), json!(item.visibility as u32));
        value.insert("banned".into(), json!(item.banned));
        value.insert("acceptedForUse".into(), json!(item.accepted_for_use));
        value.insert("tags".into(), json!(item.tags));
        value.insert("tagsTruncated".into(), json!(item.tags_truncated));
        value.insert("url".into(), json!(item.url));
        value.insert("numUpvotes".into(), json!(item.num_upvotes));
        value.insert("numDownvotes".into(), json!(item.num_downvotes));
        value.insert("numChildren".into(), json!(item.num_children));
        if let Some(url) = q.preview_url(index) {
            value.insert("previewUrl".into(), json!(url));
        }
        value.insert("statistics".into(), Value::Object(statistics));
        Some(Value::Object(value))
    }

    fn queue_items(&self, ids: &[u64]) -> mpsc::Receiver<Result<Vec<Value>, String>> {
        let (tx, rx) = mpsc::channel();
        let query = match self
            .client
            .ugc()
            .query_items(ids.iter().copied().map(PublishedFileId).collect())
        {
            Ok(query) => query,
            Err(error) => {
                let _ = tx.send(Err(error.to_string()));
                return rx;
            }
        };
        query.fetch(move |result| {
            let values = result
                .map(|q| {
                    (0..q.returned_results())
                        .filter_map(|i| Self::map_item(&q, i))
                        .collect::<Vec<_>>()
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(values);
        });
        rx
    }

    fn queue_dependencies(&self, id: u64) -> mpsc::Receiver<Result<Vec<u64>, String>> {
        let (tx, rx) = mpsc::channel();
        let query = match self.client.ugc().query_item(PublishedFileId(id)) {
            Ok(query) => query.set_return_children(true),
            Err(error) => {
                let _ = tx.send(Err(error.to_string()));
                return rx;
            }
        };
        query.fetch(move |result| {
            let values = result
                .map(|q| {
                    q.get_children(0)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|v| v.0)
                        .collect()
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(values);
        });
        rx
    }
}

impl SteamClient for RealSteamClient {
    fn subscribed_items(&mut self) -> Result<Vec<u64>, String> {
        Ok(self
            .client
            .ugc()
            .subscribed_items(true)
            .into_iter()
            .map(|id| id.0)
            .collect())
    }
    fn download(&mut self, id: u64, high: bool) -> Result<bool, String> {
        Ok(self.client.ugc().download_item(PublishedFileId(id), high))
    }
    fn unsubscribe(&mut self, id: u64) -> Result<(), String> {
        let (tx, _rx) = mpsc::channel();
        self.client
            .ugc()
            .unsubscribe_item(PublishedFileId(id), move |_| {
                let _ = tx.send(());
            });
        Ok(())
    }
    fn subscribe(&mut self, id: u64) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.client
            .ugc()
            .subscribe_item(PublishedFileId(id), move |result| {
                let _ = tx.send(result.map_err(|e| e.to_string()));
            });
        self.pending_subscriptions.push(rx);
        Ok(())
    }
    fn finish_subscriptions(&mut self) {
        for rx in self.pending_subscriptions.drain(..) {
            let _ = rx.recv();
        }
    }
    fn get_items(&mut self, ids: &[u64]) -> Result<Vec<Value>, String> {
        self.wait(self.queue_items(ids))?
    }
    fn get_items_each(&mut self, ids: &[u64]) -> Vec<Result<Vec<Value>, String>> {
        let pending = ids
            .iter()
            .map(|id| self.queue_items(&[*id]))
            .collect::<Vec<_>>();
        pending
            .into_iter()
            .map(|rx| self.wait(rx).unwrap_or_else(Err))
            .collect()
    }
    fn dependencies(&mut self, id: u64) -> Result<Vec<u64>, String> {
        self.wait(self.queue_dependencies(id))?
    }
    fn dependencies_many(&mut self, ids: &[u64]) -> Vec<Result<Vec<u64>, String>> {
        let pending = ids
            .iter()
            .map(|id| self.queue_dependencies(*id))
            .collect::<Vec<_>>();
        pending
            .into_iter()
            .map(|rx| self.wait(rx).unwrap_or_else(Err))
            .collect()
    }
    fn author_name(&mut self, id: u64, retry: bool) -> Result<String, String> {
        let steam_id = SteamId::from_raw(id);
        if !retry {
            self.client
                .friends()
                .request_user_information(steam_id, true);
        }
        Ok(self.client.friends().get_friend(steam_id).name())
    }
    fn state(&mut self, id: u64) -> Result<u32, String> {
        Ok(self.client.ugc().item_state(PublishedFileId(id)).bits())
    }
    fn install_info(&mut self, id: u64) -> Result<Option<Value>, String> {
        Ok(self.client.ugc().item_install_info(PublishedFileId(id)).map(|info|json!({"timestamp":info.timestamp,"folder":info.folder,"sizeOnDisk":info.size_on_disk.to_string()})))
    }
    fn download_info(&mut self, id: u64) -> Result<Option<(u64, u64)>, String> {
        Ok(self.client.ugc().item_download_info(PublishedFileId(id)))
    }
    fn create_item(&mut self, app_id: u32) -> Result<(u64, bool), CreateItemError> {
        let (tx, rx) = mpsc::channel();
        self.client
            .ugc()
            .create_item(AppId(app_id), FileType::Community, move |r| {
                let _ = tx.send(
                    r.map(|(id, needs)| (id.0, needs))
                        .map_err(|e| e.to_string()),
                );
            });
        self.wait(rx)
            .map_err(CreateItemError::Rejected)?
            .map_err(CreateItemError::Rejected)
    }
    fn update_item(
        &mut self,
        id: u64,
        app_id: u32,
        path: &str,
        preview: &str,
        tags: &[String],
        title: Option<&str>,
        progress: &mut dyn FnMut(Value),
    ) -> Result<(u64, bool), Value> {
        let (tx, rx) = mpsc::channel();
        let mut update = self
            .client
            .ugc()
            .start_item_update(AppId(app_id), PublishedFileId(id))
            .content_path(std::path::Path::new(path))
            .preview_path(std::path::Path::new(preview))
            .tags(tags.to_vec(), false);
        if let Some(title) = title {
            update = update.title(title);
        }
        let watch = update.submit(None, move |result| {
            let value = result
                .map(|(id, needs)| (id.0, needs))
                .map_err(|e| e.to_string());
            let _ = tx.send(value);
        });
        loop {
            let (status, current, total) = watch.progress();
            if status == steamworks::UpdateStatus::UploadingContent {
                progress(json!({"type":"progress","status":3,"progress":current,"total":total}));
            }
            match rx.try_recv() {
                Ok(Ok((id, needs))) => return Ok((id, needs)),
                Ok(Err(_)) => return Err(json!({ "code": "GenericFailure" })),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(json!({ "code": "GenericFailure" }))
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn emit(message: Value) -> io::Result<()> {
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    serde_json::to_writer(&mut out, &message)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn main() {
    let raw_argv = std::env::args().collect::<Vec<_>>();
    let mut argv = Vec::with_capacity(raw_argv.len() + 1);
    argv.push(raw_argv.first().cloned().unwrap_or_default());
    argv.push("sub.js".into());
    argv.extend(raw_argv.iter().skip(1).cloned());
    let mode = argv.get(3).map(String::as_str).unwrap_or("");
    if ![
        "justRun",
        "getSubscribedIds",
        "download",
        "unsubscribe",
        "getModsData",
        "checkState",
        "getItems",
        "upload",
        "update",
        "sub",
    ]
    .contains(&mode)
    {
        return;
    }
    if ["download", "unsubscribe", "sub"].contains(&mode) && argv.get(4).is_none() {
        eprintln!("Steam worker mode {mode} requires its item id argument");
        std::process::exit(1);
    }
    match mode {
        "getModsData" | "getItems" => {
            let _ = whmm_steam::parse_mode_item_ids(&argv);
        }
        "checkState" => {
            let _ = whmm_steam::parse_mode_item_ids(&argv);
            let _ = argv
                .get(5)
                .map(String::as_str)
                .unwrap_or("")
                .split(';')
                .filter_map(|pair| pair.split_once(':'))
                .filter(|(id, ts)| {
                    id.bytes().all(|b| b.is_ascii_digit()) && ts.bytes().all(|b| b.is_ascii_digit())
                })
                .map(|(_, ts)| ts.parse::<u64>())
                .collect::<Result<Vec<_>, _>>();
            let _ = argv.get(6).map(String::as_str) == Some("force");
        }
        _ => {}
    }
    let app_id = argv
        .get(2)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or_default();
    let client = match Client::init_app(AppId(app_id)) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("Steam initialization failed: {error}");
            whmm_steam::append_sublog(&format!("ERROR init: {error}"));
            std::process::exit(1)
        }
    };
    let callbacks = client.clone();
    thread::spawn(move || loop {
        callbacks.run_callbacks();
        thread::sleep(Duration::from_millis(33));
    });
    let mut steam = RealSteamClient {
        client,
        pending_subscriptions: Vec::new(),
    };
    let mut timer = SystemTimer::default();
    let mut output_error = None;
    let result = whmm_steam::run_mode(&mut steam, &argv, &mut timer, &mut |message| {
        emit(message).map_err(|error| {
            let error = error.to_string();
            output_error = Some(error.clone());
            error
        })
    });
    if let Some(error) = output_error {
        eprintln!("Steam sidecar stdout error: {error}");
        std::process::exit(1)
    }
    if result.exit_code != 0 {
        std::process::exit(result.exit_code)
    }
    if result.delay_ms > 0 {
        thread::sleep(Duration::from_millis(result.delay_ms));
    }
}
