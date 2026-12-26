//! Checked byte reads and the error constructors.
use super::{Result, Rmv2Error};
use crate::json::{Json, JsonObject};

pub(super) fn details<const N: usize>(pairs: [(&str, u64); N]) -> Json {
    let mut object = JsonObject::new();
    for (key, value) in pairs {
        object.insert(key, Json::Num(value as f64));
    }
    Json::Obj(object)
}

pub(super) fn malformed<T>(message: impl Into<String>, details: Json) -> Result<T> {
    Err(Rmv2Error {
        unsupported: false,
        message: message.into(),
        details,
    })
}

pub(super) fn unsupported<T>(message: impl Into<String>, details: Json) -> Result<T> {
    Err(Rmv2Error {
        unsupported: true,
        message: message.into(),
        details,
    })
}

/// `rangeBounds`: `[offset, offset + length)` lies within `total` bytes.
pub(super) fn range_bounds(offset: u64, length: u64, total: u64, label: &str) -> Result<()> {
    if offset > total || length > total - offset {
        return malformed(
            format!("{label} is outside the RMV2 payload"),
            details([
                ("offset", offset),
                ("length", length),
                ("payloadLength", total),
            ]),
        );
    }
    Ok(())
}

/// The bytes of a range, checked.
pub(super) fn slice<'a>(
    bytes: &'a [u8],
    offset: usize,
    length: usize,
    label: &str,
) -> Result<&'a [u8]> {
    range_bounds(offset as u64, length as u64, bytes.len() as u64, label)?;
    Ok(&bytes[offset..offset + length])
}

fn array<const N: usize>(bytes: &[u8], offset: usize, label: &str) -> Result<[u8; N]> {
    let mut out = [0; N];
    out.copy_from_slice(slice(bytes, offset, N, label)?);
    Ok(out)
}

pub(super) fn u16_at(bytes: &[u8], offset: usize, label: &str) -> Result<u16> {
    array(bytes, offset, label).map(u16::from_le_bytes)
}

pub(super) fn i16_at(bytes: &[u8], offset: usize, label: &str) -> Result<i16> {
    array(bytes, offset, label).map(i16::from_le_bytes)
}

pub(super) fn u32_at(bytes: &[u8], offset: usize, label: &str) -> Result<u32> {
    array(bytes, offset, label).map(u32::from_le_bytes)
}

pub(super) fn i32_at(bytes: &[u8], offset: usize, label: &str) -> Result<i32> {
    array(bytes, offset, label).map(i32::from_le_bytes)
}

/// `finite`.
pub(super) fn finite(value: f64, offset: u64, label: &str) -> Result<f64> {
    if value.is_finite() {
        return Ok(value);
    }
    let mut object = JsonObject::new();
    object.insert("offset", Json::Num(offset as f64));
    object.insert("value", Json::Num(value));
    malformed(
        format!("{label} contains a non-finite number"),
        Json::Obj(object),
    )
}

pub(super) fn float_at(bytes: &[u8], offset: usize, label: &str) -> Result<f64> {
    let value = f32::from_le_bytes(array(bytes, offset, label)?);
    finite(f64::from(value), offset as u64, label)
}

fn half_to_float(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f64::from(bits & 0x3ff);
    match exponent {
        0 => sign * (fraction / 1024.0) * 2f64.powi(-14),
        0x1f if fraction == 0.0 => sign * f64::INFINITY,
        0x1f => f64::NAN,
        _ => sign * 2f64.powi(exponent - 15) * (1.0 + fraction / 1024.0),
    }
}

/// A half float that may be infinite or NaN.
pub(super) fn raw_half_at(bytes: &[u8], offset: usize, label: &str) -> Result<f64> {
    u16_at(bytes, offset, label).map(half_to_float)
}

pub(super) fn half_at(bytes: &[u8], offset: usize, label: &str) -> Result<f64> {
    finite(raw_half_at(bytes, offset, label)?, offset as u64, label)
}

/// A NUL-terminated field of a fixed size, as `Buffer.toString("utf8")` reads it.
pub(super) fn fixed_string(
    bytes: &[u8],
    offset: usize,
    length: usize,
    label: &str,
) -> Result<String> {
    let field = slice(bytes, offset, length, label)?;
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    Ok(String::from_utf8_lossy(&field[..end]).into_owned())
}

/// `bytes.toString("ascii", 0, 4)`: Node drops the high bit.
pub(super) fn signature(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(4)
        .map(|&b| char::from(b & 0x7f))
        .collect()
}
