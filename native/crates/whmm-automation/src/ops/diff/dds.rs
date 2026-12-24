//! `semanticDdsDiff`: the header fields of two textures and the error between their decoded mips.
use whmm_features::esf_map::dds::{decode_dds_mip, inspect_dds_layout, DdsLayout, DDS_MAX_PIXELS};

use crate::context::Context;
use crate::error::Result;
use crate::object;
use crate::references::rows::diagnostic;
use crate::references::store::is_fatal;
use crate::value::Value;

fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn changed(before: Value, after: Value) -> Value {
    let differs = before.to_json() != after.to_json();
    object!("before" => before, "after" => after, "changed" => differs)
}

fn header(before_bytes: &[u8], before: &DdsLayout, after_bytes: &[u8], after: &DdsLayout) -> Value {
    let both = |value: &dyn Fn(&[u8], &DdsLayout) -> Value| {
        changed(value(before_bytes, before), value(after_bytes, after))
    };
    let dx10 = |bytes: &[u8], layout: &DdsLayout| match layout.four_cc.as_deref() {
        Some("DX10") => object!(
            "dxgiFormat" => optional(layout.dxgi_format),
            "resourceDimension" => layout.resource_dimension,
            "arraySize" => layout.array_size,
            "cube" => layout.is_cubemap,
            "miscFlags2" => optional(
                bytes
                    .get(144..148)
                    .and_then(|b| b.try_into().ok())
                    .map(u32::from_le_bytes),
            ),
        ),
        _ => Value::Null,
    };
    let srgb = |_: &[u8], layout: &DdsLayout| {
        let format = layout.format.to_uppercase();
        Value::from(format.ends_with("_SRGB") || format.contains("_SRGB_"))
    };
    object!(
        "format" => both(&|_, l| object!(
            "format" => &l.format,
            "fourCc" => optional(l.four_cc.as_ref()),
            "dxgiFormat" => optional(l.dxgi_format),
        )),
        "sRGB" => both(&srgb),
        "dx10Header" => both(&dx10),
        "width" => both(&|_, l| l.width.into()),
        "height" => both(&|_, l| l.height.into()),
        "declaredMipCount" => both(&|_, l| l.declared_mip_count.into()),
        "effectiveMipCount" => both(&|_, l| l.mip_count.into()),
        "arraySize" => both(&|_, l| l.array_size.into()),
        "cubemap" => both(&|_, l| l.is_cubemap.into()),
        "volume" => both(&|_, l| object!(
            "isVolume" => l.resource_dimension == "3D",
            "depth" => l.depth,
        )),
    )
}

fn pixel_error(before: &[u8], after: &[u8], pixels: usize, value: &mut Value) {
    let mut sums = [0u64; 4];
    let mut maxima = [0u8; 4];
    let mut differing = 0usize;
    for (a, b) in before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .take(pixels)
    {
        if a != b {
            differing += 1;
        }
        for channel in 0..4 {
            let error = a[channel].abs_diff(b[channel]);
            maxima[channel] = maxima[channel].max(error);
            sums[channel] += u64::from(error) * u64::from(error);
        }
    }
    let rmse = |sum: u64, count: usize| Value::Num((sum as f64 / count as f64).sqrt());
    let stats = |channel: usize| object!("maxError" => u32::from(maxima[channel]), "rmse" => rmse(sums[channel], pixels));
    value.set(
        "channels",
        object!("r" => stats(0), "g" => stats(1), "b" => stats(2), "a" => stats(3)),
    );
    value.set(
        "overall",
        object!(
            "maxError" => u32::from(maxima.iter().copied().max().unwrap_or(0)),
            "rmse" => rmse(sums.iter().sum(), pixels * 4),
        ),
    );
    value.set("differingTexels", differing);
}

/// The number of equal blocks of one surface of one mip, and the number of blocks.
fn identical_blocks(
    (before_bytes, before): (&[u8], &DdsLayout),
    (after_bytes, after): (&[u8], &DdsLayout),
    level: usize,
    surface: usize,
) -> Option<(usize, usize)> {
    let (old, new) = (before.mips.get(level)?, after.mips.get(level)?);
    let size = before.block_bytes.filter(|&size| size > 0)?;
    if after.block_bytes != Some(size) || before.chain_bytes == 0 || after.chain_bytes == 0 {
        return None;
    }
    let blocks = old.width.div_ceil(4) * old.height.div_ceil(4);
    let range = |bytes, offset: u128, chain: u128, length: u128| -> Option<(usize, &[u8])> {
        let start = offset.checked_add(chain.checked_mul(surface as u128)?)?;
        let end = start.checked_add(length)?;
        let bytes: &[u8] = bytes;
        let start = usize::try_from(start).ok()?;
        Some((start, bytes.get(start..usize::try_from(end).ok()?)?))
    };
    let (old_start, _) = range(
        before_bytes,
        old.offset,
        before.chain_bytes,
        old.byte_length,
    )?;
    let (new_start, _) = range(after_bytes, new.offset, after.chain_bytes, new.byte_length)?;
    let size = size as usize;
    let block = |bytes: &[u8], start: usize, at: usize| -> Vec<u8> {
        let from = (start + at * size).min(bytes.len());
        let to = (from + size).min(bytes.len());
        bytes[from..to].to_vec()
    };
    let identical = (0..blocks)
        .filter(|&at| block(before_bytes, old_start, at) == block(after_bytes, new_start, at))
        .count();
    Some((identical, blocks))
}

pub(super) fn compare(
    context: &Context,
    read: Result<(Vec<u8>, Vec<u8>)>,
    name: &str,
    diagnostics: &mut Vec<Value>,
) -> Result<Value> {
    let failed = |message: String, diagnostics: &mut Vec<Value>| {
        diagnostics.push(diagnostic("DDS_PARSE_FAILED", message.clone(), Some(name)));
        object!(
            "type" => "dds",
            "available" => false,
            "complete" => false,
            "pixelComparison" => "skipped",
            "reason" => message,
        )
    };
    let (old, new) = match read {
        Ok(read) => read,
        Err(error) if is_fatal(&error) => return Err(error),
        Err(error) => return Ok(failed(error.message, diagnostics)),
    };
    let layouts = inspect_dds_layout(&old).and_then(|a| Ok((a, inspect_dds_layout(&new)?)));
    let (before, after) = match layouts {
        Ok(layouts) => layouts,
        Err(message) => return Ok(failed(message, diagnostics)),
    };
    let header = header(&old, &before, &new, &after);
    let skip = |reason: String, code: Option<&str>, diagnostics: &mut Vec<Value>| {
        if let Some(code) = code {
            diagnostics.push(diagnostic(code, reason.clone(), Some(name)));
        }
        object!(
            "type" => "dds",
            "available" => true,
            "complete" => false,
            "header" => header.clone(),
            "pixelComparison" => "skipped",
            "reason" => reason,
            "mipComparisons" => Value::Arr(Vec::new()),
            "mipComparisonCount" => 0,
        )
    };
    if before.width != after.width || before.height != after.height {
        return Ok(skip(
            "Pixel comparison requires equal width and height".to_string(),
            None,
            diagnostics,
        ));
    }
    if before.surface_count != after.surface_count {
        return Ok(skip(
            "Pixel comparison requires the same number of array/cubemap surfaces".to_string(),
            Some("DDS_PIXEL_COMPARISON_SKIPPED"),
            diagnostics,
        ));
    }
    if before.resource_dimension != after.resource_dimension
        || before.is_cubemap != after.is_cubemap
        || before.array_size != after.array_size
    {
        return Ok(skip(
            "Pixel comparison requires compatible array, cubemap, and resource dimensions"
                .to_string(),
            Some("DDS_PIXEL_COMPARISON_SKIPPED"),
            diagnostics,
        ));
    }
    if before.resource_dimension == "3D" || after.resource_dimension == "3D" {
        return Ok(skip(
            "Pixel comparison of volume textures is unsupported".to_string(),
            Some("UNSUPPORTED_DDS_PIXEL_COMPARISON"),
            diagnostics,
        ));
    }
    if !before.preview_supported
        || !after.preview_supported
        || !before.layout_supported
        || !after.layout_supported
    {
        let format = match before.preview_supported {
            false => &before.format,
            true => &after.format,
        };
        return Ok(skip(
            format!("Pixel comparison is unsupported for {format}"),
            Some("UNSUPPORTED_DDS_PIXEL_COMPARISON"),
            diagnostics,
        ));
    }
    let truncated = |layout: &DdsLayout| super::super::textures::complete(layout) == Some(false);
    let mut complete = !truncated(&before) && !truncated(&after);
    if !complete {
        diagnostics.push(diagnostic(
            "TRUNCATED_DDS_PIXEL_COMPARISON",
            "One or both DDS mip/surface chains are truncated",
            Some(name),
        ));
    }
    let mut comparisons = Vec::new();
    let mut skipped = Vec::new();
    let mips = before.mip_count.min(after.mip_count);
    if before.mip_count != after.mip_count {
        complete = false;
        for level in mips..before.mip_count.max(after.mip_count) {
            skipped.push(
                object!("mipLevel" => level, "reason" => "Mip is present in only one texture"),
            );
        }
    }
    let same_blocks = before.format == after.format
        && before.block_bytes.is_some()
        && after.block_bytes.is_some();
    for level in 0..mips {
        context.cancel.check()?;
        let found = before.mips.get(level).zip(after.mips.get(level));
        let Some((a, b)) = found.filter(|(a, b)| a.present && b.present) else {
            complete = false;
            skipped.push(
                object!("mipLevel" => level, "reason" => "Mip payload is truncated or unavailable"),
            );
            continue;
        };
        if a.width * a.height > DDS_MAX_PIXELS || b.width * b.height > DDS_MAX_PIXELS {
            complete = false;
            skipped.push(object!(
                "mipLevel" => level,
                "reason" => "Mip exceeds the 16,777,216 pixel limit",
            ));
            continue;
        }
        for surface in 0..before.surface_count {
            context.cancel.check()?;
            let images = decode_dds_mip(&old, level, surface, DDS_MAX_PIXELS)
                .and_then(|x| Ok((x, decode_dds_mip(&new, level, surface, DDS_MAX_PIXELS)?)));
            match images {
                Ok((x, y)) => {
                    let mut record = object!(
                        "mipLevel" => level,
                        "surface" => surface,
                        "width" => a.width,
                        "height" => a.height,
                    );
                    pixel_error(&x.pixels, &y.pixels, a.width * a.height, &mut record);
                    let blocks = same_blocks
                        .then(|| identical_blocks((&old, &before), (&new, &after), level, surface))
                        .flatten();
                    if let Some((identical, total)) = blocks {
                        record.set("identicalBlocks", identical);
                        record.set("totalBlocks", total);
                    }
                    comparisons.push(record);
                }
                Err(message) => {
                    complete = false;
                    skipped.push(object!(
                        "mipLevel" => level,
                        "surface" => surface,
                        "reason" => message.clone(),
                    ));
                    diagnostics.push(diagnostic(
                        "DDS_PIXEL_COMPARISON_FAILED",
                        message,
                        Some(name),
                    ));
                }
            }
        }
    }
    if before.mip_count != after.mip_count {
        diagnostics.push(diagnostic(
            "DDS_MIP_COUNT_MISMATCH",
            "Only mip levels present on both textures were compared",
            Some(name),
        ));
    }
    let mut value = object!(
        "type" => "dds",
        "available" => true,
        "complete" => complete,
        "header" => header,
        "pixelComparison" => match (comparisons.is_empty(), complete) {
            (true, _) => "skipped",
            (false, true) => "complete",
            (false, false) => "partial",
        },
    );
    if comparisons.is_empty() {
        value.set("reason", "No common mip payloads could be decoded");
    }
    value.set("mipComparisonCount", comparisons.len());
    value.set("mipComparisons", comparisons);
    value.set("skippedMips", skipped);
    Ok(value)
}
