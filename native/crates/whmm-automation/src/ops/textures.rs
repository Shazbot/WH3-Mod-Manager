//! `pack_textures` and `pack_texture_inspect` (`textures.ts`).
use std::collections::HashMap;

use rayon::prelude::*;
use whmm_core::json::{Json, JsonObject};
use whmm_features::esf_map::dds::{
    decode_dds_mip, encode_png, inspect_dds_header, inspect_dds_layout, DdsLayout, DdsMip,
    DDS_MAX_PIXELS,
};

use super::{count, flag, optional_text, publish, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::glob::Glob;
use crate::object;
use crate::pack_access::{open_pack, ClosedPack};
use crate::policy::{pack_file_path_key, resolve};
use crate::references::files::FilePool;
use crate::references::{is_ambiguous, prepare, winner_of, Environment, Inputs};
use crate::value::Value;

/// A DDS header with the DX10 extension.
const HEADER_BYTES: u64 = 148;

fn validation(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Validation, message)
}

fn warning(code: &str, message: impl Into<String>, path: &str) -> Value {
    object!("code" => code, "message" => message.into(), "severity" => "warning", "path" => path)
}

fn wide(value: u128) -> Value {
    Value::Num(value as f64)
}

fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn complete(layout: &DdsLayout) -> Option<bool> {
    layout
        .expected_bytes
        .map(|expected| expected <= u128::from(layout.actual_bytes))
}

fn mip_value(mip: &DdsMip) -> Value {
    object!(
        "level" => mip.level,
        "width" => mip.width,
        "height" => mip.height,
        "depth" => mip.depth,
        "offset" => wide(mip.offset),
        "byteLength" => wide(mip.byte_length),
        "rowPitch" => wide(mip.row_pitch),
        "present" => mip.present,
    )
}

/// The `DdsLayout` object.
fn layout_value(layout: &DdsLayout) -> Value {
    let trailing = layout
        .expected_bytes
        .and_then(|expected| u128::from(layout.actual_bytes).checked_sub(expected));
    object!(
        "width" => layout.width,
        "height" => layout.height,
        "depth" => layout.depth,
        "mipCount" => layout.mip_count,
        "declaredMipCount" => layout.declared_mip_count,
        "fourCc" => optional(layout.four_cc.as_ref()),
        "dxgiFormat" => optional(layout.dxgi_format),
        "format" => &layout.format,
        "resourceDimension" => layout.resource_dimension,
        "arraySize" => layout.array_size,
        "surfaceCount" => layout.surface_count,
        "isCubemap" => layout.is_cubemap,
        "dataOffset" => layout.data_offset,
        "blockBytes" => optional(layout.block_bytes),
        "bitsPerPixel" => optional(layout.bits_per_pixel),
        "layoutSupported" => layout.layout_supported,
        "previewSupported" => layout.preview_supported,
        "previewUnsupportedReason" => optional(layout.preview_unsupported_reason.as_ref()),
        "chainBytes" => optional(layout.layout_supported.then(|| wide(layout.chain_bytes))),
        "expectedBytes" => optional(layout.expected_bytes.map(wide)),
        "actualBytes" => layout.actual_bytes,
        "complete" => optional(complete(layout)),
        "trailingBytes" => optional(trailing.map(wide)),
        "mips" => Value::Arr(layout.mips.iter().map(mip_value).collect()),
    )
}

pub(super) fn inspect(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let index = pack.find_entry(text(request, "filePath"))?;
    let name = pack.entry(index).name.clone();
    let bytes = pack.read_payload(context, index)?;
    pack.check_unchanged("Pack changed since its index was read")?;
    let texture = inspect_dds_layout(&bytes).map_err(validation)?;
    let number = |key| match request.get(key) {
        Some(Json::Num(value)) => *value,
        _ => 0.0,
    };
    let text_of = whmm_core::js::number_to_string;
    let (level, surface) = (number("mipLevel"), number("surface"));
    if level >= texture.mip_count as f64 {
        return Err(AutomationError::invalid(format!(
            "Mip {} is outside the texture's {} levels (zero-based)",
            text_of(level),
            texture.mip_count
        )));
    }
    if surface >= texture.surface_count as f64 {
        return Err(AutomationError::invalid(format!(
            "Surface {} is outside the texture's {} surfaces",
            text_of(surface),
            texture.surface_count
        )));
    }
    let (level, surface) = (level as usize, surface as usize);
    let mut diagnostics = Vec::new();
    if !texture.layout_supported {
        diagnostics.push(warning(
            "UNSUPPORTED_DDS_LAYOUT",
            "Header metadata is available, but mip byte ranges cannot be verified for this layout",
            &name,
        ));
    }
    if complete(&texture) == Some(false) {
        diagnostics.push(warning(
            "TRUNCATED_DDS_CHAIN",
            "DDS payload is shorter than its declared mip/surface chain",
            &name,
        ));
    }
    // The selected mip of the selected surface: its values, and whether its bytes are all there.
    let selected = texture.mips.get(level).map(|mip| {
        let offset = mip.offset + surface as u128 * texture.chain_bytes;
        DdsMip {
            offset,
            present: offset + mip.byte_length <= bytes.len() as u128,
            ..mip.clone()
        }
    });
    let selected_value = selected.as_ref().map_or(Value::Null, |mip| {
        let mut value = mip_value(mip);
        value.set("surface", surface);
        value
    });
    let source = [pack.path().to_string()];
    let output = optional_text(request, "outputPath");
    for path in [output, optional_text(request, "reportPath")]
        .into_iter()
        .flatten()
    {
        context
            .policy
            .assert_output_distinct_from_sources(path, &source)?;
    }
    let mut preview = None;
    if let Some(output) = output {
        if !texture.preview_supported {
            return Err(AutomationError::new(
                Code::Unsupported,
                texture
                    .preview_unsupported_reason
                    .clone()
                    .unwrap_or_else(|| "Unsupported DDS preview format".into()),
            ));
        }
        let Some(mip) = selected.as_ref().filter(|mip| mip.present) else {
            return Err(validation("Selected DDS mip/surface payload is truncated"));
        };
        if mip.width as u128 * mip.height as u128 > DDS_MAX_PIXELS as u128 {
            return Err(validation(
                "Preview exceeds the 16,777,216-pixel limit; select a smaller mip",
            ));
        }
        let image = decode_dds_mip(&bytes, level, surface, DDS_MAX_PIXELS).map_err(validation)?;
        context.cancel.check()?;
        let png = encode_png(&image.pixels, image.width, image.height);
        let written = publish(context, output, flag(request, "overwrite"), &source, &png)?;
        preview = Some((image.width, image.height, written));
    }
    let mut data = object!(
        "packPath" => pack.path(),
        "filePath" => &name,
        "texture" => layout_value(&texture),
        "selectedMip" => selected_value,
    );
    let mut sources = source.to_vec();
    if let Some((width, height, written)) = preview {
        data.set("outputPath", &written);
        data.set(
            "preview",
            object!(
                "width" => width,
                "height" => height,
                "outputPath" => &written,
                "mipLevel" => level,
                "surface" => surface,
            ),
        );
        sources.push(written);
    }
    if optional_text(request, "reportPath").is_some() {
        let mut full = data.clone();
        full.set("diagnostics", diagnostics.clone());
        if let Some(path) = report(context, request, &sources, &full)? {
            data.set("reportPath", path);
        }
    }
    Ok(Outcome { data, diagnostics })
}

fn strings<'a>(request: &'a JsonObject, key: &str) -> impl Iterator<Item = &'a str> {
    request
        .get(key)
        .and_then(Json::as_arr)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
}

/// `samePhysicalPath`.
fn same_path(left: &str, right: &str) -> bool {
    let (left, right) = (resolve(left), resolve(right));
    if cfg!(windows) {
        left.to_lowercase() == right.to_lowercase()
    } else {
        left == right
    }
}

/// An entry to report.
struct Selected<'a> {
    pack: &'a ClosedPack,
    entry: usize,
    role: &'static str,
    kind: &'static str,
    ambiguous: bool,
}

struct Selection<'a> {
    items: Vec<Selected<'a>>,
    complete: bool,
}

/// Whether the packed path is a DDS file the request's glob keeps.
fn wanted(name: &str, glob: Option<&Glob>) -> bool {
    name.to_lowercase().ends_with(".dds")
        && glob.is_none_or(|glob| glob.matches(&name.replace('\\', "/").to_lowercase()))
}

/// The DDS entries of the target pack alone.
fn target_selection<'a>(
    target: &'a ClosedPack,
    glob: Option<&Glob>,
    diagnostics: &mut Vec<Value>,
) -> Selection<'a> {
    let mut items: Vec<Selected> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut complete = true;
    for (entry, found) in target.index().entries.iter().enumerate() {
        if !wanted(&found.name, glob) {
            continue;
        }
        let key = pack_file_path_key(&found.name);
        if let Some(&position) = positions.get(&key) {
            items[position].ambiguous = true;
            complete = false;
            diagnostics.push(warning(
                "AMBIGUOUS_TEXTURE_PROVIDER",
                "Target pack contains duplicate normalized DDS paths",
                &found.name,
            ));
        } else {
            positions.insert(key, items.len());
            items.push(Selected {
                pack: target,
                entry,
                role: "target",
                kind: "mod",
                ambiguous: false,
            });
        }
    }
    Selection { items, complete }
}

/// The DDS entries that win in the load order.
fn effective_selection<'a>(
    context: &Context,
    environment: &'a Environment,
    target: &str,
    glob: Option<&Glob>,
) -> Result<Selection<'a>> {
    let mut items = Vec::new();
    for (_, candidates) in environment.assets.iter() {
        context.cancel.check()?;
        let Some(first) = candidates.first() else {
            continue;
        };
        let provider = |index: u32| &environment.providers[index as usize];
        let name = &provider(first.provider).pack.index().entries[first.entry as usize].name;
        if !wanted(name, glob) {
            continue;
        }
        let Some(winner) = winner_of(candidates) else {
            continue;
        };
        let source = provider(winner.provider);
        items.push(Selected {
            pack: &source.pack,
            entry: winner.entry as usize,
            role: match same_path(source.pack.path(), target) {
                true => "target",
                false => "support",
            },
            kind: source.kind.as_str(),
            ambiguous: is_ambiguous(candidates),
        });
    }
    Ok(Selection {
        items,
        complete: true,
    })
}

/// The start of a texture and its logical length, or the error that stopped the read.
type Header = std::result::Result<(Vec<u8>, u64), AutomationError>;

fn read_header(context: &Context, files: &FilePool, item: &Selected) -> Header {
    context.cancel.check()?;
    let entry = &item.pack.index().entries[item.entry];
    if !entry.is_compressed {
        let header = files.prefix(item.pack, item.entry, HEADER_BYTES)?;
        return Ok((header, u64::from(entry.file_size)));
    }
    let mut payload = files.payload(context, item.pack, item.entry)?;
    let length = payload.len() as u64;
    payload.truncate(HEADER_BYTES as usize);
    payload.shrink_to_fit();
    Ok((payload, length))
}

#[derive(Default)]
struct Totals {
    files: usize,
    logical_bytes: u64,
    estimated_bytes: u128,
    unknown_estimates: usize,
}

pub(super) fn textures(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let target = open_pack(context, text(request, "packPath"))?.close();
    let vanilla: Vec<&str> = strings(request, "vanillaPackPaths").collect();
    let support: Vec<&str> = strings(request, "packPaths").collect();
    let game_data = optional_text(request, "gameDataPath");
    let effective = flag(request, "effective")
        || flag(request, "withVanilla")
        || game_data.is_some()
        || !vanilla.is_empty()
        || !support.is_empty();
    let environment = effective
        .then(|| {
            let requested = text(request, "packPath");
            let mut mods: Vec<&str> = support
                .iter()
                .copied()
                .filter(|path| !same_path(path, requested))
                .collect();
            mods.push(requested);
            prepare(
                context,
                &Inputs {
                    mod_packs: mods,
                    vanilla_packs: vanilla,
                    game_data,
                    with_vanilla: flag(request, "withVanilla"),
                    visuals_only: false,
                },
            )
        })
        .transpose()?;
    let glob = optional_text(request, "glob")
        .filter(|glob| !glob.is_empty())
        .map(|glob| Glob::new(&glob.replace('\\', "/").to_lowercase()))
        .transpose()?;
    let mut diagnostics: Vec<Value> = environment
        .as_ref()
        .map(|e| e.diagnostics.clone())
        .unwrap_or_default();
    let selection = match &environment {
        None => target_selection(&target, glob.as_ref(), &mut diagnostics),
        Some(environment) => {
            effective_selection(context, environment, target.path(), glob.as_ref())?
        }
    };

    let own_files = FilePool::default();
    let files = environment.as_ref().map_or(&own_files, |e| &e.files);
    let headers: Vec<Header> = selection
        .items
        .par_iter()
        .map(|item| read_header(context, files, item))
        .collect();

    let mut records: Vec<(String, Value)> = Vec::with_capacity(headers.len());
    let mut formats: Vec<(String, Totals)> = Vec::new();
    let mut dimensions: HashMap<String, usize> = HashMap::new();
    let (mut stored, mut logical, mut estimated) = (0u64, 0u64, 0u128);
    let (mut unknown_estimates, mut unknown_sizes) = (0usize, 0usize);
    let (mut power_of_two, mut other_sizes) = (0usize, 0usize);
    for (item, header) in selection.items.iter().zip(headers) {
        context.cancel.check()?;
        let entry = &item.pack.index().entries[item.entry];
        stored += u64::from(entry.file_size);
        let mut length = (!entry.is_compressed).then(|| u64::from(entry.file_size));
        let layout = header.and_then(|(bytes, logical_length)| {
            length = Some(logical_length);
            inspect_dds_header(&bytes, logical_length).map_err(validation)
        });
        let mut record = object!(
            "filePath" => &entry.name,
            "packPath" => item.pack.path(),
            "providerKind" => item.kind,
            "role" => item.role,
            "status" => if item.ambiguous { "ambiguous" } else { "effective" },
            "storedSize" => entry.file_size,
        );
        let layout = match layout {
            Ok(layout) => layout,
            Err(error) if matches!(error.code, Code::Cancelled | Code::IoAccess) => {
                return Err(error)
            }
            Err(error) => {
                unknown_estimates += 1;
                match length {
                    Some(length) => logical += length,
                    None => unknown_sizes += 1,
                }
                diagnostics.push(warning("INVALID_DDS", error.message, &entry.name));
                record.set("status", "invalid");
                record.set("logicalSize", optional(length));
                record.set("compressed", entry.is_compressed);
                record.set("estimatedDdsPayloadBytes", Value::Null);
                records.push((entry.name.clone(), record));
                continue;
            }
        };
        let length = layout.actual_bytes;
        logical += length;
        let estimate = layout
            .expected_bytes
            .map(|expected| expected.saturating_sub(layout.data_offset as u128));
        match estimate {
            Some(estimate) => estimated += estimate,
            None => unknown_estimates += 1,
        }
        let position = match formats.iter().position(|(f, _)| *f == layout.format) {
            Some(position) => position,
            None => {
                formats.push((layout.format.clone(), Totals::default()));
                formats.len() - 1
            }
        };
        let totals = &mut formats[position].1;
        totals.files += 1;
        totals.logical_bytes += length;
        match estimate {
            Some(estimate) => totals.estimated_bytes += estimate,
            None => totals.unknown_estimates += 1,
        }
        let mut size = format!("{}x{}", layout.width, layout.height);
        if layout.resource_dimension == "3D" {
            size.push_str(&format!("x{}", layout.depth));
        }
        let is_power_of_two = [layout.width, layout.height, layout.depth]
            .iter()
            .all(|side| side.is_power_of_two());
        *dimensions.entry(size.clone()).or_default() += 1;
        match is_power_of_two {
            true => power_of_two += 1,
            false => other_sizes += 1,
        }
        if item.ambiguous {
            diagnostics.push(warning(
                "AMBIGUOUS_TEXTURE_PROVIDER",
                "Multiple entries share the highest provider priority",
                &entry.name,
            ));
        }
        record.set("logicalSize", length);
        record.set("compressed", entry.is_compressed);
        record.set("width", layout.width);
        record.set("height", layout.height);
        record.set("dimensions", size);
        record.set("format", &layout.format);
        record.set("declaredMipCount", layout.declared_mip_count);
        record.set("effectiveMipCount", layout.mip_count);
        record.set("surfaces", layout.surface_count);
        record.set("depth", layout.depth);
        record.set("resourceDimension", layout.resource_dimension);
        record.set("arraySize", layout.array_size);
        record.set("isCubemap", layout.is_cubemap);
        record.set("isPowerOfTwo", is_power_of_two);
        record.set("estimatedDdsPayloadBytes", optional(estimate.map(wide)));
        record.set("complete", optional(complete(&layout)));
        record.set("layoutSupported", layout.layout_supported);
        records.push((entry.name.clone(), record));
        let truncated = complete(&layout) == Some(false);
        if truncated || !layout.layout_supported {
            let (code, message) = match truncated {
                true => (
                    "TRUNCATED_DDS_CHAIN",
                    "DDS payload is shorter than its declared mip/surface chain",
                ),
                false => (
                    "UNSUPPORTED_DDS_LAYOUT",
                    "DDS format has no supported payload size estimate",
                ),
            };
            diagnostics.push(warning(code, message, &entry.name));
        }
    }
    target.check_unchanged("Pack changed since its index was read")?;
    for provider in environment.iter().flat_map(|e| &e.providers) {
        provider
            .pack
            .check_unchanged("Pack changed since its index was read")?;
    }

    records.sort_by(|a, b| whmm_core::collation::compare(&a.0, &b.0));
    let records: Vec<Value> = records.into_iter().map(|(_, record)| record).collect();
    let mut dimensions: Vec<(String, usize)> = dimensions.into_iter().collect();
    dimensions.sort_by(|a, b| whmm_core::collation::compare(&a.0, &b.0));
    let formats = formats.into_iter().map(|(format, totals)| {
        let value = object!(
            "files" => totals.files,
            "logicalBytes" => totals.logical_bytes,
            "estimatedPayloadBytes" => wide(totals.estimated_bytes),
            "unknownEstimates" => totals.unknown_estimates,
        );
        (format, value)
    });
    let dimensions = dimensions
        .into_iter()
        .map(|(size, files)| (size, Value::from(files)));
    let total = records.len();
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let end = offset.saturating_add(limit);
    let complete = selection.complete
        && environment.as_ref().is_none_or(|e| e.complete)
        && !diagnostics
            .iter()
            .any(|d| d.get("severity") == Some(&Value::from("warning")));
    let mut data = object!(
        "packPath" => target.path(),
        "scope" => if effective { "effective" } else { "target" },
        "complete" => complete,
        "total" => total,
        "totals" => object!(
            "files" => total,
            "storedBytes" => stored,
            "logicalBytes" => logical,
            "estimatedDdsPayloadBytes" => wide(estimated),
            "unknownEstimates" => unknown_estimates,
            "unknownLogicalSizes" => unknown_sizes,
            "powerOfTwo" => power_of_two,
            "nonPowerOfTwo" => other_sizes,
            "formats" => Value::Obj(formats.collect()),
            "dimensions" => Value::Obj(dimensions.collect()),
        ),
        "offset" => offset,
        "limit" => limit,
        "nextOffset" => if end < total { Value::from(end) } else { Value::Null },
        "hasMore" => end < total,
        "files" => records[offset.min(total)..end.min(total)].to_vec(),
    );
    if let Some(path) = optional_text(request, "reportPath") {
        let mut full = data.clone();
        full.set("files", records);
        let body = format!("{}\n", full.to_json_pretty());
        let sources = environment.as_ref().map_or_else(
            || vec![target.path().to_string()],
            |e| e.source_paths.clone(),
        );
        let written = publish(context, path, false, &sources, body.as_bytes())?;
        data.set("reportPath", written);
    }
    Ok(Outcome { data, diagnostics })
}
