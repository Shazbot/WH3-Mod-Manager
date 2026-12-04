//! `ChangedColumnSelection` (S7-1 step 3): column selections whose cells were rewritten by Numeric Adjustment, Math Max
//! and Math Ceil, and merged by Merge Changes.
//!
//! **Cell overrides, and what Save Changes (S7-2) must do with them.** TypeScript writes `cell.resolvedKeyValue =
//! result.toString()` and `cell.fields[0].val = result` into a cell and leaves its `type` alone, so an `I32` cell can hold
//! `2.5` (or `-0`, or a number from a text column). An `Adjusted { resolved, val }` keeps exactly that: the JS number
//! as an `f64` and the string TS holds. S7-2 must encode `val` the way TS `typeToBuffer` does with a JS number in a
//! cell of that type (audit B7/B8: `DataView` wrap and truncation for the integer types, `ToInt32` wrap, the
//! big-endian `ColourRGB`, `Number(v)` for booleans, the `BigInt` `RangeError` for a non-integer in an `I64`), not
//! from the table's typed `CellValue`.
//!
//! Observed in TS (the `alias-*` fixtures): a node that adjusts and merges never changes a table another node reads;
//! `structuredClone` isolates every adjusted copy, so the Rust values here are plain clones.
use std::sync::Arc;

use serde::{Serialize, Serializer};
use whmm_core::db::cell_view::CellSer;

use crate::data::ColumnSelectionData;
use crate::tables::{PackedTable, RowCell};

/// A cell value TS replaced: the JS number and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Adjusted {
    pub resolved: String,
    pub val: f64,
}

#[derive(Clone, Debug)]
pub struct AdjCell {
    pub cell: RowCell,
    pub adjusted: Option<Adjusted>,
}

/// A table whose `schemaFields` may hold adjusted cells. `base` supplies everything else (name, schema, payload, ...).
#[derive(Clone, Debug)]
pub struct AdjTable {
    pub base: Arc<PackedTable>,
    pub rows: Vec<Vec<AdjCell>>,
}

impl AdjTable {
    /// The cells of a plain table, none adjusted (`structuredClone` of the table).
    pub fn from_plain(table: &Arc<PackedTable>) -> AdjTable {
        let rows = table
            .rows
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|row| row.iter().map(|cell| AdjCell { cell: cell.clone(), adjusted: None }).collect())
            .collect();
        AdjTable { base: Arc::clone(table), rows }
    }

    /// `resolvedKeyValue` of a cell as the node sees it.
    pub fn resolved(&self, cell: &AdjCell) -> String {
        match &cell.adjusted {
            Some(adjusted) => adjusted.resolved.clone(),
            None => self.base.resolved(&cell.cell),
        }
    }

    pub fn cell_name<'a>(&'a self, index: usize, cell: &'a AdjCell) -> &'a str {
        self.base.cell_name(index, &cell.cell)
    }

    /// `tableSchema && schemaFields`.
    pub fn has_schema_rows(&self) -> bool {
        self.base.table_schema.is_some() && self.base.rows.is_some()
    }

    /// Every cell as the JS object `serializeSchemaFieldToBuffer` reads (adjusted cells carry their number and text).
    pub fn cells_json(&self) -> Vec<crate::json::Json> {
        use crate::json::Json;
        let columns = self.base.columns();
        let mut out = Vec::new();
        for row in &self.rows {
            for (index, adj) in row.iter().enumerate() {
                let mut cell = match &adj.cell {
                    RowCell::Typed(_) => self.base.cell_synth(&columns, index, &adj.cell).0,
                    RowCell::Synth(synth) => synth.0.clone(),
                };
                if let (Some(adjusted), Json::Obj(object)) = (&adj.adjusted, &mut cell) {
                    object.insert("resolvedKeyValue", Json::Str(adjusted.resolved.clone()));
                    if let Some(Json::Arr(fields)) = object.get_mut("fields") {
                        if let Some(Json::Obj(first)) = fields.get_mut(0) {
                            first.insert("val", Json::Num(adjusted.val));
                        }
                    }
                }
                out.push(cell);
            }
        }
        out
    }

    fn to_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        // The header fields come from the base table without its rows; `schemaFields` is rebuilt from `rows`.
        let header = Arc::new(self.base.with_rows(None));
        let mut value = serde_json::to_value(&*header)?;
        let columns = self.base.columns();
        let mut fields = Vec::new();
        for row in &self.rows {
            for (index, adj) in row.iter().enumerate() {
                let mut cell = match &adj.cell {
                    RowCell::Typed(typed) => {
                        let Some(column) = columns.get(index) else { continue };
                        let raw = self.base.payload.as_ref().map(|payload| (payload.as_slice(), typed.range.start));
                        serde_json::to_value(CellSer { col: column, value: &typed.value, raw, tsv_export: false })?
                    }
                    RowCell::Synth(synth) => serde_json::to_value(&synth.0)?,
                };
                if let Some(adjusted) = &adj.adjusted {
                    cell["resolvedKeyValue"] = serde_json::Value::String(adjusted.resolved.clone());
                    if let Some(first) = cell["fields"].get_mut(0) {
                        first["val"] = serde_json::Number::from_f64(adjusted.val).map_or(serde_json::Value::Null, serde_json::Value::Number);
                    }
                }
                fields.push(cell);
            }
        }
        value["schemaFields"] = serde_json::Value::Array(fields);
        Ok(value)
    }
}

impl Serialize for AdjTable {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_value().map_err(serde::ser::Error::custom)?.serialize(s)
    }
}

/// The `sourceTable` of a column: the table as read, or an adjusted copy.
#[derive(Clone, Debug)]
pub enum SourceTable {
    Plain(Arc<PackedTable>),
    Adjusted(Arc<AdjTable>),
}

impl SourceTable {
    /// The table as adjustable rows (a fresh copy, as `structuredClone` makes).
    pub fn to_adjustable(&self) -> AdjTable {
        match self {
            SourceTable::Plain(table) => AdjTable::from_plain(table),
            SourceTable::Adjusted(table) => (**table).clone(),
        }
    }

    pub fn base(&self) -> &Arc<PackedTable> {
        match self {
            SourceTable::Plain(table) => table,
            SourceTable::Adjusted(table) => &table.base,
        }
    }
}

impl Serialize for SourceTable {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            SourceTable::Plain(table) => table.serialize(s),
            SourceTable::Adjusted(table) => table.serialize(s),
        }
    }
}

/// `DBNumericAdjustmentNodeData`.
#[derive(Debug)]
pub struct ChangedData {
    pub adjusted: Arc<ColumnSelectionData>,
    pub applied_formula: String,
    pub original: Arc<ColumnSelectionData>,
}
