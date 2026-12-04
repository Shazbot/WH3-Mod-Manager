//! The viewer shape of a parsed cell (moved out of `whmm-backend/src/pack_view.rs`, S7-1 step 2b, unchanged): the
//! TypeScript `AmendedSchemaField` object (`name`, `resolvedKeyValue`, `type`, `fields`, `isKey`) serialised straight
//! from a `CellValue`, `resolveKeyValue` (`resolved_key_value`, `cell_text`) and the JS string text (`JsText`) that keeps
//! lone surrogates. The pack viewer and the flow engine both serialise cells through it.
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::value::RawValue;

use super::{CellValue, FieldType};
use crate::js::to_fixed;

/// `resolveKeyValue` of one parsed cell: integers `toFixed(0)`, floats `toFixed(3)`, strings as they are, everything
/// else its own text. A present but empty optional string falls through `fields[2] || fields[1] || fields[0]` to the
/// length cell, `"0"` (the vanilla typed route says `"0"` too).
pub fn cell_text(cell: &CellValue) -> String {
    match cell {
        CellValue::I16(v) => to_fixed(f64::from(*v), 0),
        CellValue::I32(v) => to_fixed(f64::from(*v), 0),
        CellValue::I64(v) => to_fixed(*v as f64, 0),
        CellValue::F32(v) => to_fixed(f64::from(*v), 3),
        CellValue::F64(v) => to_fixed(*v, 3),
        CellValue::StringU8(s) => s.clone(),
        CellValue::OptionalStringU8(None) => String::new(),
        CellValue::OptionalStringU8(Some(s)) => {
            if s.is_empty() {
                "0".to_string()
            } else {
                s.clone()
            }
        }
        CellValue::StringU16(units) => String::from_utf16_lossy(units),
        CellValue::Boolean(v) => v.to_string(),
    }
}

/// A column of the table as shown: the schema field (`name`, `field_type`, `is_key`).
pub struct Column {
    pub name: String,
    pub ty: FieldType,
    pub is_key: bool,
}

/// `Serialize` for a JS string that may hold lone surrogates: those become `\udXXX` escapes like `JSON.stringify`.
pub struct JsText<'a>(pub &'a [u16]);

impl Serialize for JsText<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match String::from_utf16(self.0) {
            Ok(text) => s.serialize_str(&text),
            Err(_) => {
                let mut out = String::with_capacity(self.0.len() + 2);
                out.push('"');
                for unit in char::decode_utf16(self.0.iter().copied()) {
                    match unit {
                        Ok(c) => {
                            let quoted = serde_json::to_string(&c.to_string()).expect("char");
                            out.push_str(&quoted[1..quoted.len() - 1]);
                        }
                        Err(e) => out.push_str(&format!("\\u{:04x}", e.unpaired_surrogate())),
                    }
                }
                out.push('"');
                match RawValue::from_string(out) {
                    Ok(raw) => raw.serialize(s),
                    Err(e) => Err(serde::ser::Error::custom(e)),
                }
            }
        }
    }
}


pub struct TypedVal<'a> {
    pub ty: &'static str,
    pub val: Val<'a>,
}

pub enum Val<'a> {
    Int(i64),
    Float(f64),
    Text(&'a str),
    Units(&'a [u16]),
}

impl Serialize for TypedVal<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("type", self.ty)?;
        match &self.val {
            Val::Int(v) => map.serialize_entry("val", v)?,
            Val::Float(v) => map.serialize_entry("val", v)?,
            Val::Text(v) => map.serialize_entry("val", v)?,
            Val::Units(v) => map.serialize_entry("val", &JsText(v))?,
        }
        map.end()
    }
}

/// The `Field[]` of one cell, as `parseTypeBuffer` (GUI mode) or `buildStringCellFields` / `buildNumericCellFields`
/// make it. `raw` is the source buffer and the cell's start in it, when there is one: it holds the string length and
/// the optional flag exactly as stored.
pub struct FieldsSer<'a> {
    pub value: &'a CellValue,
    pub raw: Option<(&'a [u8], usize)>,
    pub tsv_export: bool,
}

pub fn float_val<'a>(value: f64, tsv_export: bool) -> Val<'a> {
    if tsv_export && !value.is_finite() {
        Val::Text(if value.is_nan() { "NaN".into() } else if value.is_sign_negative() { "-Infinity".into() } else { "Infinity".into() })
    } else {
        Val::Float(value)
    }
}

impl FieldsSer<'_> {
    fn u8_length(&self, at: usize, text: &str) -> i64 {
        match self.raw {
            Some((buf, _)) => i64::from(u16::from_le_bytes([buf[at], buf[at + 1]])),
            None => text.len() as i64,
        }
    }
}

impl Serialize for FieldsSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let one = |s: S, ty: &'static str, val: Val| -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(1))?;
            seq.serialize_element(&TypedVal { ty, val })?;
            seq.end()
        };
        match self.value {
            CellValue::Boolean(v) => one(s, "UInt8", Val::Int(i64::from(*v))),
            CellValue::I16(v) => one(s, "I16", Val::Int(i64::from(*v))),
            CellValue::I32(v) => one(s, "I32", Val::Int(i64::from(*v))),
            CellValue::I64(v) => one(s, "I64", Val::Int(*v)),
            CellValue::F32(v) => one(s, "F32", float_val(f64::from(*v), self.tsv_export)),
            CellValue::F64(v) => one(s, "F64", float_val(*v, self.tsv_export)),
            CellValue::StringU16(units) => one(s, "String", Val::Units(units)),
            CellValue::StringU8(text) => {
                let length = self.u8_length(self.raw.map_or(0, |(_, at)| at), text);
                let mut seq = s.serialize_seq(Some(2))?;
                seq.serialize_element(&TypedVal { ty: "Int16", val: Val::Int(length) })?;
                seq.serialize_element(&TypedVal { ty: "String", val: Val::Text(text) })?;
                seq.end()
            }
            CellValue::OptionalStringU8(None) => {
                let flag = self.raw.map_or(0, |(buf, at)| i64::from(buf[at]));
                one(s, "Int8", Val::Int(flag))
            }
            CellValue::OptionalStringU8(Some(text)) => {
                let length = self.u8_length(self.raw.map_or(0, |(_, at)| at + 1), text);
                let mut seq = s.serialize_seq(Some(3))?;
                seq.serialize_element(&TypedVal { ty: "Int8", val: Val::Int(1) })?;
                seq.serialize_element(&TypedVal { ty: "Int16", val: Val::Int(length) })?;
                seq.serialize_element(&TypedVal { ty: "String", val: Val::Text(text) })?;
                seq.end()
            }
        }
    }
}

/// `resolveKeyValue` of a cell.
pub enum Resolved<'a> {
    Text(String),
    Units(&'a [u16]),
}

pub fn resolved_key_value<'a>(value: &'a CellValue, raw: Option<(&[u8], usize)>) -> Resolved<'a> {
    match value {
        CellValue::StringU16(units) => Resolved::Units(units),
        // A flag above 1 (kept raw by the GUI parse) resolves to the flag itself.
        CellValue::OptionalStringU8(None) => match raw {
            Some((buf, at)) if buf[at] > 1 => Resolved::Text(buf[at].to_string()),
            _ => Resolved::Text(String::new()),
        },
        other => Resolved::Text(cell_text(other)),
    }
}

pub struct CellSer<'a> {
    pub col: &'a Column,
    pub value: &'a CellValue,
    pub raw: Option<(&'a [u8], usize)>,
    pub tsv_export: bool,
}

impl Serialize for CellSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(if self.col.is_key { 5 } else { 4 }))?;
        map.serialize_entry("name", &self.col.name)?;
        match resolved_key_value(self.value, self.raw) {
            Resolved::Text(text) => map.serialize_entry("resolvedKeyValue", &text)?,
            Resolved::Units(units) => map.serialize_entry("resolvedKeyValue", &JsText(units))?,
        }
        map.serialize_entry("type", self.col.ty.name())?;
        map.serialize_entry("fields", &FieldsSer { value: self.value, raw: self.raw, tsv_export: self.tsv_export })?;
        if self.col.is_key {
            map.serialize_entry("isKey", &true)?;
        }
        map.end()
    }
}

