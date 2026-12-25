//! The Visuals tab's unit list as a backend command (S3a). The builders live in `whmm-features`; this module is the
//! adapter: argument mapping, the bundled schema, the vanilla cache readers from the F2 registry, the persistent
//! contribution cache and cancellation. `getVisualsUnitsData` calls it (`src/backend/visualsUnits.ts`).
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_features::cache::{now_ms, schema_hash, PackIdentity, VisualsCache};
use whmm_features::input::{read_pack_locs, read_tables, LocEntries, SortedPack};
use whmm_features::visuals::{
    build_units, extract_contribution, ModInput, TableContribution, UnitsInput, VisualsUnit, TABLES,
};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, loc_reader};

/// One enabled mod.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsModArg {
    pub path: String,
    /// The label shown as the unit's origin (`humanName`, else the file name without `.pack`).
    pub label: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsUnitsArgs {
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The game's `db.pack` (the data folder's pack that holds the DB tables).
    pub db_pack_path: String,
    /// The vanilla DB cache (`WDBC`); `db.pack` is parsed when it is absent or does not hold a table.
    #[serde(default)]
    pub vanilla_db_cache_path: Option<String>,
    /// The vanilla loc cache (`WLCC`) of the localisation packs; required.
    pub vanilla_loc_cache_path: String,
    /// Enabled mods in `sortByNameAndLoadOrder` order.
    pub mods: Vec<VisualsModArg>,
    /// The persistent contribution cache file.
    pub cache_path: String,
    /// Stored in the cache header; a cache of another app version is ignored.
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsUnitsResult {
    pub units: Vec<VisualsUnit>,
}

/// What one mod contributes: from the cache, or freshly read.
enum ModSource<'a> {
    Cached(&'a TableContribution, &'a LocEntries),
    Fresh(Box<(TableContribution, LocEntries)>),
}

impl ModSource<'_> {
    fn parts(&self) -> (&TableContribution, &LocEntries) {
        match self {
            ModSource::Cached(tables, locs) => (tables, locs),
            ModSource::Fresh(parts) => (&parts.0, &parts.1),
        }
    }
}

/// The table and loc build of `getVisualsUnitsData`, sorted. Cancellable between packs.
#[specta::specta]
pub async fn visuals_units(ctx: CommandContext, args: VisualsUnitsArgs) -> Result<VisualsUnitsResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let schema = load_schema(&args.schema_path)?;
            let schema_bytes = std::fs::read(&args.schema_path)
                .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {}: {e}", args.schema_path)))?;
            let vanilla_loc = loc_reader(registry, &args.vanilla_loc_cache_path)?;
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let mut cache =
                VisualsCache::load(&args.cache_path, &args.game, Some(&args.app_version), &schema_hash(&schema_bytes));
            let now = now_ms();

            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal("Failed to build vanilla table data for visuals tab"))?;
            ctx.check_cancelled()?;
            let db_cached = cache.vanilla(&db_identity).map(|entry| entry.tables.clone());
            let db_tables = match db_cached {
                Some(tables) => tables,
                None => {
                    let pack = SortedPack::open(&args.db_pack_path, game)
                        .map_err(|e| CommandError::internal(format!("Failed to build vanilla table data for visuals tab: {e}")))?;
                    let tables = extract_contribution(&read_tables(&pack, TABLES, &schema, vanilla_db.as_deref()));
                    cache.store_vanilla(&db_identity, tables.clone(), now);
                    tables
                }
            };

            let identities: Vec<Option<PackIdentity>> = args.mods.iter().map(|m| PackIdentity::of(&m.path)).collect();
            let cached: Vec<Option<(&TableContribution, &LocEntries)>> = identities
                .iter()
                .map(|id| {
                    let entry = cache.mod_entry(id.as_ref()?)?;
                    Some((&entry.tables, entry.locs.as_ref()?))
                })
                .collect();
            let fresh: Vec<Option<Result<(TableContribution, LocEntries), CommandError>>> = args
                .mods
                .par_iter()
                .zip(cached.par_iter())
                .map(|(m, hit)| {
                    if hit.is_some() {
                        return None;
                    }
                    if ctx.is_cancelled() {
                        return Some(Err(CommandError::cancelled()));
                    }
                    Some(Ok(match SortedPack::open(&m.path, game) {
                        Ok(pack) => (
                            extract_contribution(&read_tables(&pack, TABLES, &schema, None)),
                            read_pack_locs(&pack),
                        ),
                        Err(message) => {
                            // like `readPack`: an unreadable pack is an empty one
                            log::warn!("visuals: {message}");
                            (TableContribution::default(), LocEntries::new())
                        }
                    }))
                })
                .collect();
            ctx.check_cancelled()?;
            let mut sources: Vec<ModSource> = Vec::with_capacity(args.mods.len());
            let mut stored: Vec<(usize, TableContribution, LocEntries)> = Vec::new();
            for (index, (hit, fresh)) in cached.iter().zip(fresh).enumerate() {
                match (hit, fresh) {
                    (Some((tables, locs)), _) => sources.push(ModSource::Cached(tables, locs)),
                    (None, Some(Ok(parts))) => {
                        if identities[index].is_some() {
                            stored.push((index, parts.0.clone(), parts.1.clone()));
                        }
                        sources.push(ModSource::Fresh(Box::new(parts)));
                    }
                    (None, Some(Err(e))) => return Err(e),
                    (None, None) => return Err(CommandError::internal("visuals: a mod produced no contribution")),
                }
            }

            let mods: Vec<ModInput> = args.mods.iter().map(|m| ModInput { path: m.path.clone(), label: m.label.clone() }).collect();
            let mod_tables: Vec<&TableContribution> = sources.iter().map(|s| s.parts().0).collect();
            let mod_locs: Vec<&LocEntries> = sources.iter().map(|s| s.parts().1).collect();
            let vanilla_lookup = |key: &str| vanilla_loc.get(key).ok().flatten();
            let units = build_units(&UnitsInput {
                db_pack_path: &args.db_pack_path,
                mods: &mods,
                db: &db_tables,
                mod_tables: &mod_tables,
                mod_locs: &mod_locs,
                vanilla_loc: &vanilla_lookup,
            });
            ctx.check_cancelled()?;

            drop(sources);
            drop(cached);
            for (index, tables, locs) in stored {
                if let Some(id) = &identities[index] {
                    cache.store_mod(id, tables, locs, now);
                }
            }
            for id in identities.iter().flatten() {
                cache.touch_mod(id, now);
            }
            if let Err(e) = cache.save() {
                log::warn!("visuals: cannot write {}: {e}", args.cache_path);
            }
            Ok::<_, CommandError>(VisualsUnitsResult { units })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![visuals_units]
}
