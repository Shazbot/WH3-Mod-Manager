use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{
    json,
    value::{RawValue, to_raw_value},
};
use whmm_core::collation;
use whmm_core::json::Json;

use super::feature::{ModArg, inputs::RealOps};
use super::folders::node_join;
use super::{AppApi, games};
use crate::backend::CancelToken;
use crate::compat::{CompatCheckArgs, CompatCheckOptions, run_compat_check};
use crate::error::CommandError;

#[derive(PartialEq)]
struct Signature {
    game: String,
    checking_vanilla: bool,
    mods: Vec<(ModArg, (u64, SystemTime))>,
    vanilla: Vec<(String, Option<(u64, SystemTime)>)>,
}

#[derive(Default)]
struct Current {
    generation: u64,
    active: Option<CancelToken>,
    cached: Option<(Signature, Box<RawValue>)>,
}

#[derive(Default)]
pub(crate) struct CompatibilityOwner(Mutex<Current>);

impl CompatibilityOwner {
    pub(crate) fn clear(&self) {
        let mut current = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(token) = current.active.take() {
            token.cancel();
        }
        current.generation += 1;
        current.cached = None;
    }
}

fn stamp(path: &str) -> Option<(u64, SystemTime)> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()?))
}

fn empty_collisions() -> Box<RawValue> {
    to_raw_value(&json!({"packFileCollisions": [], "packTableCollisions": [], "missingTableReferences": {},
        "uniqueIdsCollisions": {}, "scriptListenerCollisions": {}, "packFileAnalysisErrors": {}, "missingFileRefs": {}})).expect("serialize empty collisions")
}

impl AppApi<'_> {
    pub async fn check_compatibility(&self, mods: Vec<ModArg>) {
        let state = self.state();
        let ctx = self.backend.standalone_context();
        let token = ctx.cancel_token();
        let generation = {
            let mut current = state
                .compatibility
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(previous) = current.active.replace(token.clone()) {
                previous.cancel();
            }
            current.generation += 1;
            current.generation
        };
        let run = async {
            let (index, schema_path, checking_vanilla) = state.read(|inner| {
                let index = state
                    .index_request_of(inner)
                    .map_err(CommandError::internal)?;
                let schema_name = games::schema_file_name(&index.game)
                    .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
                let facts = inner
                    .facts
                    .as_ref()
                    .ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
                let checking_vanilla = inner
                    .fields
                    .get("isCompatCheckingVanillaPacks")
                    .is_some_and(Json::is_truthy);
                Ok::<_, CommandError>((
                    index,
                    node_join(&[&facts.schema_dir, schema_name]),
                    checking_vanilla,
                ))
            })?;
            let Some(data_folder) = index.data_folder else {
                return Ok((None, empty_collisions(), Vec::new()));
            };
            let mut vanilla_paths: Vec<_> = index
                .pack_names
                .iter()
                .filter(|name| {
                    name.starts_with("local_en")
                        || (!name.starts_with("audio_") && !name.starts_with("local_"))
                })
                .map(|name| node_join(&[&data_folder, name]))
                .collect();
            vanilla_paths.sort_by(|first, second| collation::compare(first, second));
            let paths = vanilla_paths.clone();
            let game = index.game.clone();
            let snapshots = mods.clone();
            let signature = self
                .backend
                .spawn_cpu(move || {
                    let mods = snapshots
                        .into_iter()
                        .map(|item| {
                            let data = stamp(&item.path)?;
                            Some((item, data))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let vanilla = paths
                        .into_iter()
                        .map(|path| {
                            let data = stamp(&path);
                            (path, data)
                        })
                        .collect();
                    Some(Signature {
                        game,
                        checking_vanilla,
                        mods,
                        vanilla,
                    })
                })
                .await?;
            if let Some(signature) = signature.as_ref() {
                let current = state
                    .compatibility
                    .0
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if let Some((_, cached)) = current
                    .cached
                    .as_ref()
                    .filter(|(stamp, _)| stamp == signature)
                {
                    return Ok((None, cached.clone(), Vec::new()));
                }
            }
            let ops = RealOps {
                backend: self.backend.clone(),
                token: Some(token.clone()),
            };
            let (cache, _) = state
                .ensure_db_cache(
                    &ops,
                    &index.game,
                    &data_folder,
                    &schema_path,
                    &index.user_data_path,
                )
                .await?;
            if token.is_cancelled() {
                return Err(CommandError::cancelled());
            }
            let analysis_cache_path = node_join(&[
                &index.user_data_path,
                &format!("compat-analysis-cache-{}.bin", index.game),
            ]);
            let args = CompatCheckArgs {
                mod_pack_paths: mods.into_iter().map(|item| item.path).collect(),
                vanilla_pack_paths: vanilla_paths,
                game: index.game,
                schema_path: Some(schema_path),
                vanilla_db_cache_path: cache,
                options: CompatCheckOptions {
                    is_compat_checking_vanilla_packs: checking_vanilla,
                    all_vanilla_pack_names: Some(index.pack_names),
                },
                analysis_cache_path: Some(analysis_cache_path),
                app_version: Some(self.backend.version().to_owned()),
            };
            let result = run_compat_check(ctx, args, true).await?;
            let warnings = result.load_warnings.clone();
            let raw = serde_json::to_string(&result)
                .map_err(|error| CommandError::internal(error.to_string()))?;
            let mut members: std::collections::BTreeMap<&str, &RawValue> =
                serde_json::from_str(&raw)
                    .map_err(|error| CommandError::internal(error.to_string()))?;
            members.remove("loadWarnings");
            let value = to_raw_value(&members)
                .map_err(|error| CommandError::internal(error.to_string()))?;
            Ok((signature, value, warnings))
        }
        .await;
        let mut current = state
            .compatibility
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if generation != current.generation {
            return;
        }
        current.active = None;
        match run {
            Ok((signature, result, warnings)) => {
                if let Some(signature) = signature {
                    current.cached = Some((signature, result.clone()));
                }
                for warning in warnings {
                    log::warn!("getCompatData: {warning}");
                    state.send_to_main("handleLog", &warning);
                }
                state.send_to_main("setPackCollisions", &result);
            }
            Err(error) => {
                let message = format!("Compatibility check failed: {}", error.message);
                log::error!("{message}");
                state.report_config_problem(&[message]);
                state.send_to_main("setPackCollisions", &empty_collisions());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::app::state::test_support::{Recorder, temp_dir};
    use crate::backend::Backend;

    #[tokio::test]
    async fn without_a_data_folder_the_check_answers_every_section_empty() {
        let dir = temp_dir("compat-empty");
        let recorder = Arc::new(Recorder::default());
        let backend = Backend::new("t", recorder.clone());
        backend.shared.app.init_for_test(&dir, false, false);
        backend.shared.app.txn(|tx| tx.inner.main_ready = true);
        backend.app().check_compatibility(Vec::new()).await;
        let events = recorder.0.lock().unwrap();
        let sent = events.iter().find(|(_, channel, _)| channel == "setPackCollisions").expect("an answer");
        let value: serde_json::Value = serde_json::from_str(&sent.2).unwrap();
        let sections = value.as_array().map_or(&value, |args| &args[0]);
        assert_eq!(
            *sections,
            serde_json::json!({"packFileCollisions": [], "packTableCollisions": [], "missingTableReferences": {},
                "uniqueIdsCollisions": {}, "scriptListenerCollisions": {}, "packFileAnalysisErrors": {}, "missingFileRefs": {}})
        );
        drop(events);
        let _ = std::fs::remove_dir_all(dir);
    }
}
