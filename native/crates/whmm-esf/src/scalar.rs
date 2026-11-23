//! The typed view of a CAAB scalar that the TypeScript walker hands its visitors (`CaabValue.type` / `.value`),
//! decoded on demand from the marker and the source buffer.

use crate::caab::{Value, ValueKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Coord2d,
    Coord3d,
    Utf16,
    Ascii,
    Angle,
    Bool,
    /// markers 0x21, 0x23, 0x24, 0x25, 0x26
    Unknown,
    /// `kind === "array"`: no `type`.
    Array,
}

pub fn ty(value: &Value) -> Ty {
    if value.kind == ValueKind::Array {
        return Ty::Array;
    }
    match value.marker {
        0x02 => Ty::I8,
        0x03 => Ty::I16,
        0x04 | 0x19 | 0x1a | 0x1b | 0x1c => Ty::I32,
        0x05 => Ty::I64,
        0x06 => Ty::U8,
        0x07 => Ty::U16,
        0x08 | 0x14..=0x18 => Ty::U32,
        0x09 => Ty::U64,
        0x0a | 0x1d => Ty::F32,
        0x0b => Ty::F64,
        0x0c => Ty::Coord2d,
        0x0d => Ty::Coord3d,
        0x0e => Ty::Utf16,
        0x0f => Ty::Ascii,
        0x10 => Ty::Angle,
        0x12 | 0x13 => Ty::Bool,
        _ => Ty::Unknown,
    }
}

fn le<const N: usize>(buf: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(slice) = buf.get(at..at + N) {
        out.copy_from_slice(slice);
    }
    out
}

/// `typeof value.value === "number"` and its value as a JavaScript number (f32 widened, 64-bit integers rounded).
pub fn number(buf: &[u8], value: &Value) -> Option<f64> {
    let at = value.start + 1;
    Some(match value.marker {
        0x02 | 0x1a => i8::from_le_bytes(le(buf, at)) as f64,
        0x03 | 0x10 | 0x1b => i16::from_le_bytes(le(buf, at)) as f64,
        0x04 => i32::from_le_bytes(le(buf, at)) as f64,
        0x05 => i64::from_le_bytes(le(buf, at)) as f64,
        0x06 | 0x23 | 0x16 => buf.get(at).copied().unwrap_or(0) as f64,
        0x07 | 0x24 | 0x17 => u16::from_le_bytes(le(buf, at)) as f64,
        0x08 | 0x21 | 0x25 => u32::from_le_bytes(le(buf, at)) as f64,
        0x09 => u64::from_le_bytes(le(buf, at)) as f64,
        0x0a => f32::from_le_bytes(le(buf, at)) as f64,
        0x0b => f64::from_le_bytes(le(buf, at)),
        0x14 | 0x19 | 0x1d => 0.0,
        0x15 => 1.0,
        0x18 => {
            let b = le::<3>(buf, at);
            (((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32) as f64
        }
        0x1c => {
            let b = le::<3>(buf, at);
            let mut v = (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i32) << 16);
            if v & 0x80_0000 != 0 {
                v |= -0x100_0000;
            }
            v as f64
        }
        0x26 => buf.get(at).copied().unwrap_or(0) as f64,
        _ => return None,
    })
}

/// A `coord2d` value's two f32 components, widened.
pub fn coord2d(buf: &[u8], value: &Value) -> Option<(f64, f64)> {
    if value.marker != 0x0c {
        return None;
    }
    let at = value.start + 1;
    Some((f32::from_le_bytes(le(buf, at)) as f64, f32::from_le_bytes(le(buf, at + 4)) as f64))
}

/// `bool`'s value.
pub fn boolean(value: &Value) -> bool {
    value.marker == 0x12
}

/// `text(value)` of the TypeScript extractors for an ascii value.
pub fn ascii_text<'a>(value: &Value<'a>) -> &'a str {
    value.text.unwrap_or("")
}
