//! Which existing units the mods draw differently from vanilla, and the models each side of the "Visualize by mod" view
//! shows. A unit counts when its model parts differ (DB rows), or when a mod holds a file its models use (variant mesh
//! definition, wsmodel, material, model or texture) with bytes vanilla's don't have. A mod is responsible for a unit
//! when it holds such a file, even one another mod shadows, or when its rows alone change the parts.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_automation::references::store::{is_fatal, Store};
use whmm_automation::references::{self, winner_of, Candidate, Inputs};
use whmm_core::pack::PackGame;
use whmm_features::low_detail::BuildError;
use whmm_features::unit_viewer::variants::{Look, VariantSource};

use super::{model_for, variant_source_for, UnitViewerBuildArgs};
use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::visual_graph::{context, failed, is_visual, Graph};

/// Per unit key, the mods (by pack path) responsible for its changed look.
pub(crate) type LookChanges = BTreeMap<String, Vec<String>>;

/// The visual files the mods hold with other bytes than vanilla's, and the mods (indexes into `mod_paths`) holding
/// them so.
fn differing_files(
    store: &Store,
    vanilla: u32,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<HashMap<String, Vec<usize>>, BuildError> {
    let wanted: Vec<(&str, &[Candidate])> = store
        .env
        .assets
        .iter()
        .filter(|(key, candidates)| {
            is_visual(key) && candidates.iter().any(|c| c.provider >= vanilla)
        })
        .collect();
    let mut found = HashMap::new();
    for chunk in wanted.chunks(256) {
        if canceled() {
            return Err(BuildError::Canceled);
        }
        let read: Vec<Result<(String, Vec<usize>), BuildError>> = chunk
            .par_iter()
            .map(|&(key, candidates)| {
                let base: Vec<Candidate> = candidates
                    .iter()
                    .filter(|c| c.provider < vanilla)
                    .copied()
                    .collect();
                let base = match winner_of(&base) {
                    Some(candidate) => payload(store, candidate)?,
                    None => None,
                };
                let mut mods = Vec::new();
                let mut previous = None;
                for &candidate in candidates.iter().filter(|c| c.provider >= vanilla) {
                    // only the first entry of a path in a pack is read
                    if previous.replace(candidate.provider) == Some(candidate.provider) {
                        continue;
                    }
                    // a file that cannot be read is taken as changed
                    let same = base.as_ref().is_some_and(|base| {
                        payload(store, candidate)
                            .ok()
                            .flatten()
                            .is_some_and(|bytes| bytes == *base)
                    });
                    if !same {
                        mods.push((candidate.provider - vanilla) as usize);
                    }
                }
                Ok((key.to_owned(), mods))
            })
            .collect();
        for entry in read {
            let (key, mods) = entry?;
            if !mods.is_empty() {
                found.insert(key, mods);
            }
        }
    }
    Ok(found)
}

fn payload(store: &Store, candidate: Candidate) -> Result<Option<Vec<u8>>, BuildError> {
    match store.payload(candidate) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if is_fatal(&error) => Err(failed(error)),
        Err(_) => Ok(None),
    }
}

pub(super) struct ScanInput<'a> {
    pub game: PackGame,
    pub user_data: &'a Path,
    pub game_data: &'a str,
    /// Lowest priority first.
    pub mod_paths: &'a [String],
}

/// The existing units whose look the mods change.
pub(super) fn scan(
    source: &VariantSource,
    input: &ScanInput,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<LookChanges, BuildError> {
    let (vanilla_looks, looks) = source.looks();
    if canceled() {
        return Err(BuildError::Canceled);
    }
    let context = context(input.game, input.user_data);
    let env = references::prepare(
        &context,
        &Inputs {
            mod_packs: input.mod_paths.iter().map(String::as_str).collect(),
            game_data: Some(input.game_data),
            with_vanilla: true,
            visuals_only: true,
            ..Default::default()
        },
    )
    .map_err(failed)?;
    let Some(vanilla) = env.providers.len().checked_sub(input.mod_paths.len()) else {
        return Err(BuildError::Failed(
            "The mod list names a pack twice".to_owned(),
        ));
    };
    let store = Store::new(&context, env);

    // the units both have: mods' own units have no vanilla model to compare with
    let units: Vec<(&String, &Look, &Look)> = looks
        .iter()
        .filter_map(|(key, look)| vanilla_looks.get(key).map(|base| (key, base, look)))
        .collect();

    let differing = differing_files(&store, vanilla as u32, canceled)?;
    let mut by_unit: HashMap<&String, HashSet<usize>> = HashMap::new();
    if !differing.is_empty() {
        let mut graph = Graph::default();
        let roots: Vec<(&String, Vec<String>)> = units
            .iter()
            .map(|&(key, _, look)| {
                (
                    key,
                    look.roots()
                        .filter_map(|path| graph.key(&store, path, true))
                        .collect(),
                )
            })
            .collect();
        let starts = roots
            .iter()
            .flat_map(|(_, keys)| keys.iter().cloned())
            .collect();
        graph.walk(&store, starts, canceled)?;
        let targets: Vec<String> = differing.keys().cloned().collect();
        let reaching = graph.reaching(&targets);
        for (unit, keys) in roots {
            if !keys.iter().any(|key| reaching.contains(key)) {
                continue;
            }
            let mods = graph
                .closure(keys)
                .iter()
                .filter_map(|key| differing.get(key))
                .flatten()
                .copied()
                .collect();
            by_unit.insert(unit, mods);
        }
    }

    let mod_at: HashMap<&str, usize> = input
        .mod_paths
        .iter()
        .enumerate()
        .map(|(at, path)| (path.as_str(), at))
        .collect();
    // what each changed unit's rows alone add: building a unit per mod is the slow part, so units go in parallel
    let from_rows: Vec<Option<Vec<usize>>> = units
        .par_iter()
        .map(|&(key, base, look)| {
            if canceled() || !base.differs(look) {
                return None;
            }
            let alone = source.looks_alone(key);
            let at = |path: &str| mod_at.get(path).copied();
            let mut mods: Vec<usize> = alone
                .iter()
                .filter(|(_, alone)| alone.as_ref().is_some_and(|alone| base.differs(alone)))
                .filter_map(|(path, _)| at(path))
                .collect();
            // no mod does it alone: it takes a combination of them
            if mods.is_empty() {
                mods = alone.iter().filter_map(|(path, _)| at(path)).collect();
            }
            Some(mods)
        })
        .collect();
    if canceled() {
        return Err(BuildError::Canceled);
    }
    let mut changes = LookChanges::new();
    for ((key, _, _), rows) in units.into_iter().zip(from_rows) {
        let parts_changed = rows.is_some();
        let mut mods = by_unit.remove(key).unwrap_or_default();
        mods.extend(rows.into_iter().flatten());
        if !parts_changed && mods.is_empty() {
            continue;
        }
        let mut mods: Vec<usize> = mods.into_iter().collect();
        mods.sort_unstable();
        changes.insert(
            key.clone(),
            mods.into_iter()
                .map(|at| input.mod_paths[at].clone())
                .collect(),
        );
    }
    if let Err(error) = context.disk.flush(&context) {
        log::warn!("Could not keep the reference files: {}", error.message);
    }
    log::info!(
        "Unit viewer: {} units look different with the mods",
        changes.len()
    );
    Ok(changes)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerLookChangesArgs {
    pub signature: String,
    pub game: String,
    /// The Warhammer 3 data folder.
    pub game_data: String,
    pub user_data: String,
    /// The enabled mods, lowest priority first.
    pub mod_paths: Vec<String>,
    /// As for the mod variants: needed once, to load the tables.
    #[serde(default)]
    #[specta(optional)]
    pub build: Option<UnitViewerBuildArgs>,
}

/// `getUnitViewerLookChanges`: the scan, kept in memory for the model's mods.
pub async fn unit_viewer_look_changes(
    ctx: CommandContext,
    args: UnitViewerLookChangesArgs,
) -> Result<LookChanges, CommandError> {
    model_for(&ctx, &args.signature)?;
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let source = variant_source_for(&ctx, &args.signature, args.build.clone()).await?;
    let backend = ctx.backend().clone();
    let state = &backend.shared.unit_viewer;
    let _scanning = state.looks_scanning.lock().await;
    ctx.check_cancelled()?;
    let generation = {
        let slot = state.variants.lock().expect("variants lock");
        match &slot.looks {
            Some((signature, changes)) if *signature == args.signature => {
                return Ok(changes.as_ref().clone())
            }
            _ => slot.generation,
        }
    };
    let scan_ctx = ctx.clone();
    let signature = args.signature.clone();
    let changes = backend
        .spawn_heavy(move || {
            let ctx = scan_ctx;
            // dropping the tables (other mods, another game) ends the scan
            let canceled = || {
                ctx.is_cancelled()
                    || ctx
                        .backend()
                        .shared
                        .unit_viewer
                        .variants
                        .lock()
                        .expect("variants lock")
                        .generation
                        != generation
            };
            let input = ScanInput {
                game,
                user_data: Path::new(&args.user_data),
                game_data: &args.game_data,
                mod_paths: &args.mod_paths,
            };
            scan(&source, &input, &canceled)
                .map(Arc::new)
                .map_err(|error| match error {
                    BuildError::Canceled => CommandError::cancelled(),
                    BuildError::Failed(message) => CommandError::internal(message),
                })
        })
        .await??;
    let mut slot = state.variants.lock().expect("variants lock");
    if slot.generation == generation {
        slot.looks = Some((signature, changes.clone()));
    }
    Ok(changes.as_ref().clone())
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerLookSidesArgs {
    pub signature: String,
    pub unit_key: String,
    /// The mods to show on their own, by pack path.
    pub mod_paths: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub build: Option<UnitViewerBuildArgs>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerModLook {
    pub path: String,
    /// Absent when the unit does not exist with this mod alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub look: Option<Look>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerLookSides {
    pub vanilla: Look,
    /// With all enabled mods.
    pub last: Look,
    pub mods: Vec<UnitViewerModLook>,
}

/// `getUnitViewerLookSides` without the sessions; `None` for a unit vanilla or the enabled mods don't have.
pub async fn unit_viewer_look_sides(
    ctx: CommandContext,
    args: UnitViewerLookSidesArgs,
) -> Result<Option<UnitViewerLookSides>, CommandError> {
    model_for(&ctx, &args.signature)?;
    let source = variant_source_for(&ctx, &args.signature, args.build).await?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let all = source.row_mods(&args.unit_key);
            let (Some(vanilla), Some(last)) = (
                source.look_with(&args.unit_key, &[]),
                source.look_with(&args.unit_key, &all),
            ) else {
                return Ok(None);
            };
            let mods = args
                .mod_paths
                .into_iter()
                .map(|path| {
                    let look = source.look_with(&args.unit_key, &[&path]);
                    UnitViewerModLook { path, look }
                })
                .collect();
            Ok(Some(UnitViewerLookSides {
                vanilla,
                last,
                mods,
            }))
        })
        .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
    use whmm_features::unit_viewer::extract::{table_index, Chunk, RawUnits};

    type Files = Vec<(String, Vec<u8>)>;

    fn pack(path: &Path, files: &Files) -> String {
        let entries: Vec<PackWriteEntry> = files
            .iter()
            .map(|(name, data)| PackWriteEntry::buffer(name.clone(), data.clone(), false))
            .collect();
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0; 4],
            dependencies: Vec::new(),
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(path.to_str().unwrap(), &entries, &metadata).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn texture(name: &str, fill: u8) -> (String, Vec<u8>) {
        (format!("tex\\{name}.dds"), vec![fill; 64])
    }

    /// Mesh definition, wsmodel, material and texture of one name.
    fn model(name: &str) -> Files {
        vec![
            (
                format!("variantmeshes\\variantmeshdefinitions\\{name}.variantmeshdefinition"),
                format!("<VARIANT_MESH model=\"m/{name}.wsmodel\"/>").into_bytes(),
            ),
            (
                format!("m\\{name}.wsmodel"),
                format!("<model><materials><material>m/{name}.xml.material</material></materials></model>").into_bytes(),
            ),
            (
                format!("m\\{name}.xml.material"),
                format!("<material><textures><texture><source>tex/{name}.dds</source></texture></textures></material>")
                    .into_bytes(),
            ),
            texture(name, 1),
        ]
    }

    fn add(raw: &mut RawUnits, table: &str, cols: &[&str], rows: &[&[&str]], origin: Option<&str>) {
        raw.tables[table_index(table)].push(Chunk {
            cols: cols.iter().map(|c| c.to_string()).collect(),
            data: (0..cols.len())
                .map(|c| rows.iter().map(|r| r[c].to_string()).collect())
                .collect(),
            rows: rows.len(),
            origin: origin.map(str::to_string),
        });
    }

    fn units(raw: &mut RawUnits, names: &[&str], origin: Option<&str>) {
        let main: Vec<[&str; 2]> = names.iter().map(|n| [*n, *n]).collect();
        let main: Vec<&[&str]> = main.iter().map(|r| r.as_slice()).collect();
        add(
            raw,
            "main_units_tables",
            &["unit", "land_unit"],
            &main,
            origin,
        );
        let land: Vec<[&str; 2]> = names.iter().map(|n| [*n, "e_man"]).collect();
        let land: Vec<&[&str]> = land.iter().map(|r| r.as_slice()).collect();
        add(
            raw,
            "land_units_tables",
            &["key", "man_entity"],
            &land,
            origin,
        );
        add(
            raw,
            "battle_entities_tables",
            &["key"],
            &[&["e_man"]],
            origin,
        );
        let variants: Vec<[&str; 2]> = names.iter().map(|n| [*n, *n]).collect();
        let variants: Vec<&[&str]> = variants.iter().map(|r| r.as_slice()).collect();
        add(
            raw,
            "unit_variants_tables",
            &["unit", "variant"],
            &variants,
            origin,
        );
        add(
            raw,
            "variants_tables",
            &["variant_name", "variant_filename"],
            &variants,
            origin,
        );
    }

    #[test]
    fn finds_the_units_whose_look_the_mods_change() {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("whmm-unit-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["u_db", "u_tex", "u_same", "u_two", "u_plain"];
        let vanilla: Files = names
            .iter()
            .chain(&["u_other"])
            .flat_map(|name| model(name))
            .collect();
        pack(&dir.join("data.pack"), &vanilla);
        std::fs::write(dir.join("manifest.txt"), "data.pack\t1\t1\n").unwrap();

        // rows: u_db's variant shows another mesh definition, and u_new is added
        let db_mod = pack(
            &dir.join("db.pack_mod.pack"),
            &vec![("readme.txt".to_owned(), vec![0])],
        );
        // files only: a new texture, a byte-identical copy, and u_two's material
        let tex_mod = pack(
            &dir.join("tex.pack"),
            &vec![
                texture("u_tex", 2),
                texture("u_same", 1),
                texture("u_two", 3),
            ],
        );
        let other_mod = pack(&dir.join("other.pack"), &vec![texture("u_two", 4)]);

        let mut raw = RawUnits::default();
        units(&mut raw, &names, None);
        add(
            &mut raw,
            "variants_tables",
            &["variant_name", "variant_filename"],
            &[&["u_db", "u_other"]],
            Some(&db_mod),
        );
        units(&mut raw, &["u_new"], Some(&db_mod));
        let source = VariantSource::new(raw, vec![(db_mod.clone(), HashMap::new())]);

        let mod_paths = vec![db_mod.clone(), tex_mod.clone(), other_mod.clone()];
        let game_data = dir.to_string_lossy().into_owned();
        let input = ScanInput {
            game: PackGame::Wh3,
            user_data: &dir,
            game_data: &game_data,
            mod_paths: &mod_paths,
        };
        let changes = scan(&source, &input, &|| false).unwrap();

        let expected: LookChanges = [
            ("u_db", vec![db_mod.clone()]),
            ("u_tex", vec![tex_mod.clone()]),
            ("u_two", vec![tex_mod.clone(), other_mod.clone()]),
        ]
        .into_iter()
        .map(|(unit, mods)| (unit.to_owned(), mods))
        .collect();
        assert_eq!(changes, expected);
        assert!(matches!(
            scan(&source, &input, &|| true),
            Err(BuildError::Canceled)
        ));

        let sides = source.look_with("u_db", &[]).unwrap();
        assert!(sides.differs(&source.look_with("u_db", &[&db_mod]).unwrap()));
        assert!(source.look_with("u_new", &[]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
