//! The app side of the viewer's table tools: which packs, schema and caches a request reads.
use std::collections::HashSet;

use whmm_core::json::Json;

use super::feature::inputs::RealOps;
use super::folders::node_join;
use super::global_search::{basename, catalog_pack, key, CatalogPack};
use super::{games, AppApi};
use crate::db_tools::sources::{PackOrigin, ToolPack};
use crate::db_tools::{run_tool, DbToolRequest, ToolEnv};
use crate::error::CommandError;
use crate::packs::{game_of, view_schema};
use crate::vanilla_loc_store::{localisation_pack_names, LocFileOrder};

impl AppApi<'_> {
    /// Runs one table tool (`runDbTableTool`) and answers its result as JSON.
    pub async fn db_table_tool(&self, request_json: &str) -> Result<String, CommandError> {
        let request: DbToolRequest =
            serde_json::from_str(request_json).map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let state = self.state();
        let (index, schema_path, language, english, enabled) = state.read(|inner| {
            let index = state.index_request_of(inner).map_err(CommandError::internal)?;
            let facts =
                inner.facts.as_ref().ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
            let schema = games::schema_file_name(&index.game)
                .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
            let enabled: Vec<CatalogPack> = inner
                .fields
                .get("enabledMods")
                .and_then(Json::as_arr)
                .into_iter()
                .flatten()
                .filter_map(catalog_pack)
                .filter(|pack| !pack.deleted)
                .collect();
            Ok::<_, CommandError>((
                index,
                node_join(&[&facts.schema_dir, schema]),
                inner.fields.get("currentLanguage").and_then(Json::as_str).map(str::to_owned),
                inner.fields.get("isUsingEnglishLocalizations").is_some_and(Json::is_truthy),
                enabled,
            ))
        })?;
        let open = state.viewer.lock().unwrap_or_else(|error| error.into_inner()).0.open_pack_paths.clone();
        let data_folder = index.data_folder.clone().filter(|folder| !folder.is_empty());

        // An open vanilla pack is vanilla, not another mod: `Sources` adds the vanilla packs of a table itself.
        let mut seen: HashSet<String> = match &data_folder {
            Some(folder) => index.pack_names.iter().map(|name| key(&node_join(&[folder, name]))).collect(),
            None => HashSet::new(),
        };
        seen.insert(key(&request.pack_path));
        let mut packs = vec![ToolPack {
            path: request.pack_path.clone(),
            label: basename(&request.pack_path).to_owned(),
            origin: PackOrigin::Current,
        }];
        let open = open.into_iter().map(|path| (PackOrigin::Open, basename(&path).to_owned(), path));
        let enabled = enabled.into_iter().map(|pack| {
            let label = if pack.human_name.trim().is_empty() { pack.name } else { pack.human_name };
            (PackOrigin::EnabledMod, label, pack.path)
        });
        for (origin, label, path) in open.chain(enabled) {
            if seen.insert(key(&path)) {
                packs.push(ToolPack { path, label, origin });
            }
        }

        let ops = RealOps { backend: self.backend.clone(), token: None };
        let loc_cache_path = match &data_folder {
            Some(folder) if request.request.needs_localisation() => {
                let paths = localisation_pack_names(&index.pack_names, language.as_deref(), english)
                    .iter()
                    .map(|name| node_join(&[folder, name]))
                    .collect();
                // The tools still answer without names, so a cache that cannot be built is not an error.
                state
                    .ensure_loc_cache(&ops, &index.game, paths, LocFileOrder::Gui, &index.user_data_path)
                    .await
                    .ok()
                    .and_then(|result| result.path)
            }
            _ => None,
        };
        let vanilla_index = state.resolve_index(&ops, &index, true).await.arg;
        let game = game_of(&index.game)?;
        let db_pack_name = games::db_pack_name(&index.game).unwrap_or("db.pack").to_owned();
        let backend = self.backend.clone();
        backend
            .clone()
            .spawn_heavy(move || {
                let env = ToolEnv {
                    shared: backend.shared.clone(),
                    game,
                    schema: view_schema(&schema_path)?,
                    data_folder,
                    db_pack_name,
                    vanilla_index,
                    packs,
                    loc_cache_path,
                };
                run_tool(&env, &request.request)
            })
            .await?
    }
}
