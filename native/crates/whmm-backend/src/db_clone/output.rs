//! Output side of DB Clone: cell encoding, output grouping and writing the generated pack.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use whmm_core::db::{CellValue, DbError, FieldType};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{compare_packed_file_names, PackSaveError, PackWriteEntry, RewriteOptions, write_pack_gui_as};

use crate::backend::Shared;
use crate::error::CommandError;
use crate::pack_view::JsTextOwned;
use crate::packs::{stamp_of, writer_error, OpenPack};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneFile {
    pub name: String,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneDbFile {
    pub name: String,
    pub version: Option<i32>,
    pub row_count: u32,
    /// Encoded cell bytes in row order, without a table header.
    pub cells_base64: String,
}

impl DbCloneDbFile {
    /// The wire form to bytes: header first, then the base64 cells, so a bad header is reported before bad cells.
    pub(super) fn into_payload(self) -> Result<(String, Vec<u8>), CommandError> {
        let invalid = |error: DbError| CommandError::invalid_args(error.to_string());
        let mut bytes = db_header_bytes(self.version, self.row_count as usize)?;
        bytes.extend(whmm_core::db::base64_decode(&self.cells_base64).map_err(invalid)?);
        Ok((self.name, bytes))
    }
}

/// The table header of an output DB file with `row_count` rows.
pub(crate) fn db_header_bytes(version: Option<i32>, row_count: usize) -> Result<Vec<u8>, CommandError> {
    let header = whmm_core::db::DbHeader {
        version,
        ..Default::default()
    };
    whmm_core::db::encode_db_table_header(&header, row_count)
        .map_err(|error| CommandError::invalid_args(error.to_string()))
}

/// A complete DB file: the header for `row_count` rows followed by the encoded cells.
pub(crate) fn db_file_payload<'a>(
    name: String,
    version: Option<i32>,
    row_count: usize,
    cells: impl IntoIterator<Item = &'a [u8]>,
) -> Result<(String, Vec<u8>), CommandError> {
    let mut bytes = db_header_bytes(version, row_count)?;
    for cell in cells {
        bytes.extend_from_slice(cell);
    }
    Ok((name, bytes))
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneOutputBatch {
    pub name: String,
    pub version: Option<i32>,
    pub column_count: u32,
    #[specta(type = u32)]
    pub cell_count: usize,
    #[specta(type = u32)]
    pub cell_bytes: usize,
}

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneGroupOutputArgs {
    pub batches: Vec<DbCloneOutputBatch>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneOutputGroup {
    #[specta(type = Vec<u32>)]
    pub batch_indexes: Vec<usize>,
    #[specta(type = u32)]
    pub file_size: usize,
    #[specta(type = u32)]
    pub row_count: usize,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneCellEdit {
    pub field_type: String,
    /// Numeric strings have already undergone the GUI's JavaScript coercion and wrapping.
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct DbCloneEncodeCellsArgs {
    pub cells: Vec<DbCloneCellEdit>,
}

/// The encoded bytes of one cell.
pub(crate) fn encode_cell(cell: DbCloneCellEdit) -> Result<Vec<u8>, CommandError> {
    encode_cell_text(&FieldType::from_name(&cell.field_type), &cell.value.0)
}

/// The encoded bytes of a cell of type `field` holding `value`.
pub(crate) fn encode_cell_text(field: &FieldType, value: &[u16]) -> Result<Vec<u8>, CommandError> {
    let text = || String::from_utf16_lossy(value);
    let invalid = || CommandError::invalid_args(format!("Invalid DB Clone {} value", field.name()));
    let value = match field {
        FieldType::StringU8 => CellValue::StringU8(text()),
        FieldType::StringU16 => CellValue::StringU16(value.to_vec()),
        FieldType::OptionalStringU8 => CellValue::OptionalStringU8((!value.is_empty()).then(text)),
        FieldType::Boolean => CellValue::Boolean(text().parse().map_err(|_| invalid())?),
        FieldType::I16 => CellValue::I16(text().parse().map_err(|_| invalid())?),
        FieldType::I32 => CellValue::I32(text().parse().map_err(|_| invalid())?),
        FieldType::I64 => CellValue::I64(text().parse().map_err(|_| invalid())?),
        FieldType::F32 => CellValue::F32(text().parse::<f64>().map_err(|_| invalid())? as f32),
        FieldType::F64 => CellValue::F64(text().parse().map_err(|_| invalid())?),
        // Preserve the byte order of the original DB Clone typeToBuffer path.
        FieldType::ColourRGB => {
            let colour: i32 = text().parse().map_err(|_| invalid())?;
            return Ok(colour.to_be_bytes().to_vec());
        }
        FieldType::Unknown(_) => return Err(invalid()),
    };
    let mut bytes = Vec::new();
    whmm_core::db::serialize_cell(field, &value, &mut bytes)
        .map_err(|error| CommandError::invalid_args(error.to_string()))?;
    Ok(bytes)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneWriteArgs {
    pub path: String,
    pub game: String,
    pub append: bool,
    #[serde(default)]
    #[specta(optional)]
    pub db_files: Vec<DbCloneDbFile>,
    pub files: Vec<DbCloneFile>,
}

/// Groups output batches by table name in first-seen order; batches without cells are skipped.
pub(crate) fn group_output(batches: &[DbCloneOutputBatch]) -> Result<Vec<DbCloneOutputGroup>, CommandError> {
    let mut groups = Vec::<Vec<usize>>::new();
    let mut group_indexes = HashMap::new();
    for (index, batch) in batches.iter().enumerate() {
        if batch.cell_bytes == 0 || batch.cell_count == 0 {
            continue;
        }
        if batch.column_count == 0 {
            return Err(CommandError::invalid_args(
                "A DB Clone output batch must have columns",
            ));
        }
        let group_index = *group_indexes.entry(batch.name.as_str()).or_insert_with(|| {
            let next = groups.len();
            groups.push(Vec::new());
            next
        });
        groups[group_index].push(index);
    }
    groups
        .into_iter()
        .map(|batch_indexes| {
            let first = &batches[batch_indexes[0]];
            let header_bytes = db_header_bytes(first.version, 0)?.len();
            let invalid_size = || {
                CommandError::invalid_args(
                    "DB Clone output size exceeds the supported range",
                )
            };
            let (cell_count, file_size) = batch_indexes.iter().try_fold(
                (0usize, header_bytes),
                |(count, size), index| {
                    let batch = &batches[*index];
                    Ok((
                        count
                            .checked_add(batch.cell_count)
                            .ok_or_else(invalid_size)?,
                        size.checked_add(batch.cell_bytes)
                            .ok_or_else(invalid_size)?,
                    ))
                },
            )?;
            Ok(DbCloneOutputGroup {
                batch_indexes,
                file_size,
                row_count: cell_count / first.column_count as usize,
            })
        })
        .collect()
}

/// Writes generated clone output without changing staged viewer edits. Append retains the source pack bytes and
/// chooses an unused name for every incoming entry. `payloads` is read after the save gate is held and the
/// destination is inspected, so a wire-side decode error keeps its place in the error order.
pub(crate) fn write_output(
    shared: &Shared,
    game: PackGame,
    path: &str,
    append: bool,
    payloads: impl Iterator<Item = Result<(String, Vec<u8>), CommandError>>,
) -> Result<(), CommandError> {
    let _saving = shared.packs.save_gate.lock().map_err(|_| CommandError::internal("pack save gate poisoned"))?;
    let exists = Path::new(path).try_exists().map_err(|e| CommandError::internal(format!("Cannot inspect clone destination {}: {e}", path)))?;
    let existing = if append && exists { Some(shared.packs.open(path, game)?) } else { None };
    let mut names: HashSet<_> = existing.iter().flat_map(|pack| pack.entries()).map(|file| file.name.clone()).collect();
    let mut additions = Vec::new();
    for payload in payloads {
        let (mut name, bytes) = payload?;
        while !names.insert(name.clone()) {
            let at = name.rfind('.').unwrap_or(name.len());
            name.insert(at, '_');
        }
        additions.push(PackWriteEntry::buffer(name, bytes, false));
    }
    additions.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
    let expected = existing.as_ref().map(|pack| pack.stamp);
    write_pack_gui_as(
        path,
        game,
        additions,
        existing.as_deref().map(OpenPack::reader),
        &RewriteOptions::default(),
        !append || existing.is_some(),
        || {
            if expected.is_some_and(|stamp| stamp_of(path).ok() != Some(stamp)) {
                return Err(PackSaveError::SourceChanged);
            }
            Ok(())
        },
    ).map_err(writer_error)?;
    shared.packs.invalidate(path);
    Ok(())
}
