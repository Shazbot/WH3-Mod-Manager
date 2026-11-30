//! DB Clone localisation: key planning, vanilla text lookup and loc table encoding.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use whmm_core::db::CellValue;
use whmm_core::pack::PackGame;

use crate::backend::Shared;
use crate::error::CommandError;
use crate::pack_view::JsTextOwned;
use crate::packs::{read_loc_table, OpenPack};
use crate::vanilla_cache::loc_reader;

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneLocalizationKeysArgs {
    pub files: Vec<DbCloneLocalizationFile>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneLocalizationFile {
    pub table_name: String,
    pub fields: Vec<String>,
    /// Ordered original/replacement pairs per key column, if the column has rewrites.
    #[specta(type = Vec<Option<Vec<[String; 2]>>>)]
    pub key_column_rewrites: Vec<Option<Vec<[JsTextOwned; 2]>>>,
    #[specta(type = Vec<Vec<String>>)]
    pub rows: Vec<Vec<JsTextOwned>>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct DbCloneLocalizationKey {
    #[specta(type = String)]
    pub output: JsTextOwned,
    #[specta(type = String)]
    pub source: JsTextOwned,
}

/// Plans every output localisation key and the source key its text comes from.
pub(crate) fn plan_db_clone_localization(
    args: DbCloneLocalizationKeysArgs,
) -> Result<Vec<DbCloneLocalizationKey>, CommandError> {
    let mut output_keys = Vec::new();
    let mut source_keys = HashMap::new();
    for file in args.files {
        let table = file
            .table_name
            .rsplit_once("_tables")
            .map_or(file.table_name.as_str(), |(prefix, _)| prefix);
        let reverse_columns: Vec<_> = file
            .key_column_rewrites
            .iter()
            .map(|column| {
                column.as_ref().map(|rewrites| {
                    let mut originals = HashMap::new();
                    for [original, replacement] in rewrites {
                        originals
                            .entry(replacement.0.as_slice())
                            .or_insert(original.0.as_slice());
                    }
                    originals
                })
            })
            .collect();
        if file
            .rows
            .iter()
            .any(|row| row.len() != reverse_columns.len())
        {
            return Err(CommandError::invalid_args(
                "DB Clone localization rows must match the key columns",
            ));
        }
        for field in file.fields {
            let prefix: Vec<_> = format!("{table}_{field}_").encode_utf16().collect();
            for row in &file.rows {
                let mut output = prefix.clone();
                let mut source = prefix.clone();
                for (value, originals) in row.iter().zip(&reverse_columns) {
                    output.extend_from_slice(&value.0);
                    match originals {
                        None => source.extend_from_slice(&value.0),
                        Some(originals) => {
                            if let Some(original) = originals.get(value.0.as_slice()) {
                                source.extend_from_slice(original);
                            }
                        }
                    }
                }
                source_keys.insert(output.clone(), source);
                output_keys.push(output);
            }
        }
    }
    // Preserve output order and repeats. The last source mapped to a repeated output key wins.
    Ok(output_keys
        .into_iter()
        .map(|output| DbCloneLocalizationKey {
            source: JsTextOwned(source_keys[&output].clone()),
            output: JsTextOwned(output),
        })
        .collect())
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneLocalizationSources {
    pub game: String,
    pub vanilla_pack_path: String,
    pub vanilla_cache_path: Option<String>,
    pub selected_pack_path: Option<String>,
}

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneLocalizationTextsArgs {
    #[serde(flatten)]
    pub sources: DbCloneLocalizationSources,
    #[specta(type = Vec<String>)]
    pub keys: Vec<JsTextOwned>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct DbCloneLocalizationTexts {
    /// Null when the vanilla localization source is unavailable.
    #[specta(type = Option<Vec<String>>)]
    pub texts: Option<Vec<JsTextOwned>>,
}

fn fill_db_clone_localization(
    pack: &OpenPack,
    wanted: &mut HashSet<&[u16]>,
    values: &mut HashMap<Vec<u16>, Vec<u16>>,
) {
    let mut visited = HashSet::new();
    // The last file of each name is visible, and the last matching row in file order wins.
    for (index, entry) in pack.sorted().rev() {
        if wanted.is_empty() {
            break;
        }
        if !entry.name.ends_with(".loc") || !visited.insert(entry.name.as_str()) {
            continue;
        }
        let Some(table) = read_loc_table(pack, index).table else {
            continue;
        };
        for row in table.rows.into_iter().rev() {
            let mut cells = row.into_iter();
            let (Some(key), Some(text)) = (cells.next(), cells.next()) else {
                continue;
            };
            if let (CellValue::StringU16(key), CellValue::StringU16(text)) = (key.value, text.value)
            {
                if wanted.remove(key.as_slice()) {
                    values.insert(key, text);
                }
            }
        }
    }
}

/// The texts of `keys`, from the selected pack, then the vanilla cache or pack. None when the vanilla source is
/// unavailable.
pub(crate) fn lookup_db_clone_localization<'a>(
    shared: &Shared,
    game: PackGame,
    sources: &DbCloneLocalizationSources,
    keys: impl Iterator<Item = &'a [u16]> + Clone,
) -> Result<Option<Vec<JsTextOwned>>, CommandError> {
    let cache = sources
        .vanilla_cache_path
        .as_deref()
        .and_then(|path| loc_reader(&shared.caches, path).ok());
    let open_vanilla = || shared.packs.open(&sources.vanilla_pack_path, game).ok();
    let vanilla = if cache.is_none() {
        let Some(pack) = open_vanilla() else {
            return Ok(None);
        };
        Some(pack)
    } else {
        None
    };
    let mut wanted: HashSet<_> = keys.clone().filter(|key| !key.is_empty()).collect();
    let mut values = HashMap::new();
    if let Some(path) = sources.selected_pack_path.as_deref() {
        let pack = shared.packs.open(path, game)?;
        fill_db_clone_localization(&pack, &mut wanted, &mut values);
    }
    let mut fallback = cache.is_none();
    if let Some(cache) = cache {
        wanted.retain(|key| match cache.get_utf16(key) {
            Ok(Some(text)) => {
                values.insert(key.to_vec(), text.encode_utf16().collect());
                false
            }
            Ok(None) => true,
            Err(_) => {
                fallback = true;
                true
            }
        });
    }
    if fallback {
        let Some(pack) = vanilla.or_else(open_vanilla) else {
            return Ok(None);
        };
        fill_db_clone_localization(&pack, &mut wanted, &mut values);
    }
    Ok(Some(
        keys.map(|key| JsTextOwned(values.get(key).cloned().unwrap_or_default()))
            .collect(),
    ))
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneEncodeLocalizationArgs {
    #[specta(type = Vec<[String; 2]>)]
    pub rows: Vec<[JsTextOwned; 2]>,
    pub include_cell_offsets: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneEncodedLocalization {
    pub bytes_base64: String,
    /// Byte offsets of the key, text, tooltip, and end of each row.
    #[specta(type = Vec<[u32; 4]>)]
    pub row_cell_offsets: Vec<[usize; 4]>,
}

/// An encoded loc table with its optional per-row cell offsets (key, text, tooltip, end).
pub(crate) struct EncodedLocalization {
    pub bytes: Vec<u8>,
    pub row_cell_offsets: Vec<[usize; 4]>,
}

/// Encodes `(key, text)` rows as a loc table.
pub(crate) fn encode_db_clone_localization(
    rows: Vec<[JsTextOwned; 2]>,
    include_cell_offsets: bool,
) -> Result<EncodedLocalization, CommandError> {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|[key, text]| {
            vec![
                CellValue::StringU16(key.0),
                CellValue::StringU16(text.0),
                CellValue::Boolean(0),
            ]
        })
        .collect();
    let bytes = whmm_core::db::encode_loc_table(&rows)
        .map_err(|error| CommandError::invalid_args(error.to_string()))?;
    let mut row_cell_offsets = Vec::new();
    if include_cell_offsets {
        let table = whmm_core::db::parse_loc_table_gui(&bytes)
            .map_err(|error| CommandError::internal(error.to_string()))?;
        row_cell_offsets = table
            .rows
            .iter()
            .map(|row| {
                [
                    row[0].range.start,
                    row[1].range.start,
                    row[2].range.start,
                    row[2].range.end,
                ]
            })
            .collect();
    }
    Ok(EncodedLocalization {
        bytes,
        row_cell_offsets,
    })
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneBuildLocalizationArgs {
    pub files: Vec<DbCloneLocalizationFile>,
    pub sources: DbCloneLocalizationSources,
    pub include_preview_rows: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneBuiltLocalization {
    /// Null when the vanilla localization source is unavailable.
    pub encoded: Option<DbCloneEncodedLocalization>,
    #[specta(type = Vec<[String; 2]>)]
    pub preview_rows: Vec<[JsTextOwned; 2]>,
}

/// A built localisation table: the encoded loc file (None when the vanilla source is unavailable) and, when asked,
/// the `(key, text)` rows it was built from.
pub(crate) struct BuiltLocalization {
    pub encoded: Option<EncodedLocalization>,
    pub preview_rows: Vec<[JsTextOwned; 2]>,
}

/// Plans the keys, looks up the texts and encodes the loc table.
pub(crate) fn build_localization(
    shared: &Shared,
    game: PackGame,
    files: Vec<DbCloneLocalizationFile>,
    sources: &DbCloneLocalizationSources,
    include_preview_rows: bool,
) -> Result<BuiltLocalization, CommandError> {
    let keys = plan_db_clone_localization(DbCloneLocalizationKeysArgs { files })?;
    let Some(texts) = lookup_db_clone_localization(
        shared,
        game,
        sources,
        keys.iter().map(|key| key.source.0.as_slice()),
    )?
    else {
        return Ok(BuiltLocalization {
            encoded: None,
            preview_rows: Vec::new(),
        });
    };
    let rows: Vec<_> = keys
        .into_iter()
        .zip(texts)
        .map(|(key, text)| [key.output, text])
        .collect();
    let preview_rows = if include_preview_rows {
        rows.clone()
    } else {
        Vec::new()
    };
    let encoded = encode_db_clone_localization(rows, include_preview_rows)?;
    Ok(BuiltLocalization {
        encoded: Some(encoded),
        preview_rows,
    })
}
