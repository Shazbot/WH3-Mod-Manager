//! `rigid_patch` (`rigidPatch.ts`): texture slots, material types and alpha modes of one model, written to a new mod
//! pack that holds only that model. Geometry, padding and every byte the edits do not name are kept.
use std::collections::HashMap;

use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
use whmm_core::rmv2::{
    material_layout, parse_rmv2, resolve_material_type, resolve_texture_type, MaterialLayout,
    Model, ParseOptions, Part, Rmv2Error, TypeInput, WEIGHTED_FIXED_SIZE,
};

use super::write::publish_pack;
use super::{flag, optional_text, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{open_source_pack, read_payload};
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::value::Value;

const TREE_BILLBOARD: u16 = 89;

struct TextureEdit {
    /// `None` is the terrain texture path.
    type_id: Option<i32>,
    type_name: &'static str,
    path: Option<String>,
}

struct Edit {
    lod_index: Option<f64>,
    part_index: Option<f64>,
    textures: Option<Vec<TextureEdit>>,
    material_type: Option<(u16, &'static str, Option<MaterialLayout>)>,
    alpha_mode: Option<&'static str>,
}

/// The edits of each part that has any, in the order the parts were first selected.
#[derive(Default)]
struct Plans<'a> {
    keys: Vec<String>,
    edits: HashMap<String, Vec<&'a Edit>>,
}

fn key(part: &Part) -> String {
    format!("{}:{}", part.lod_index, part.part_index)
}

fn validation(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Validation, message)
}

fn unsupported(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Unsupported, message)
}

fn conflict(message: impl Into<String>) -> AutomationError {
    AutomationError::new(Code::Conflict, message)
}

fn internal(error: impl std::fmt::Display) -> AutomationError {
    AutomationError::new(Code::Internal, error.to_string())
}

fn type_input(value: Option<&Json>) -> Option<TypeInput<'_>> {
    match value? {
        Json::Num(number) => Some(TypeInput::Number(*number as i64)),
        Json::Str(name) => Some(TypeInput::Name(name)),
        _ => None,
    }
}

fn displayed(value: Option<&Json>) -> String {
    value.map(Json::to_js_string).unwrap_or_default()
}

fn objects(value: Option<&Json>) -> impl Iterator<Item = &JsonObject> {
    value
        .and_then(Json::as_arr)
        .into_iter()
        .flatten()
        .filter_map(Json::as_obj)
}

/// `normalizedEdits`.
fn normalized_edits(request: &JsonObject) -> Result<Vec<Edit>> {
    objects(request.get("edits"))
        .map(|edit| {
            let textures = edit
                .contains_key("textures")
                .then(|| {
                    objects(edit.get("textures"))
                        .map(texture_edit)
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?;
            let mut seen = Vec::new();
            for texture in textures.iter().flatten() {
                if seen.contains(&texture.type_id) {
                    let slot = slot_name(texture.type_id);
                    return Err(conflict(format!(
                        "A rigid edit targets texture slot {slot} more than once"
                    )));
                }
                seen.push(texture.type_id);
            }
            let material_type = match edit.get("materialType") {
                None => None,
                value => Some(
                    type_input(value)
                        .and_then(resolve_material_type)
                        .ok_or_else(|| {
                            AutomationError::invalid(format!(
                                "Unknown RMV2 material type: {}",
                                displayed(value)
                            ))
                        })?,
                ),
            };
            let number = |name| match edit.get(name) {
                Some(Json::Num(value)) => Some(*value),
                _ => None,
            };
            Ok(Edit {
                lod_index: number("lodIndex"),
                part_index: number("partIndex"),
                textures,
                material_type,
                alpha_mode: match edit.get("alphaMode").and_then(Json::as_str) {
                    Some("opaque") => Some("opaque"),
                    Some("transparent") => Some("transparent"),
                    _ => None,
                },
            })
        })
        .collect()
}

fn texture_edit(texture: &JsonObject) -> Result<TextureEdit> {
    let path = texture.get("path").and_then(Json::as_str);
    if let Some(path) = path {
        if path.contains('\0') {
            return Err(AutomationError::invalid(
                "Texture paths cannot contain NUL characters",
            ));
        }
        if path.is_empty() {
            return Err(AutomationError::invalid(
                "Use path:null to remove or clear a texture slot",
            ));
        }
        if path.len() > 255 {
            return Err(AutomationError::invalid(format!(
                "Texture path exceeds the 255-byte RMV2 fixed-string capacity: {}",
                path.len()
            )));
        }
    }
    let value = texture.get("type");
    let (type_id, type_name) = type_input(value)
        .and_then(resolve_texture_type)
        .ok_or_else(|| {
            AutomationError::invalid(format!(
                "Unknown RMV2 texture slot name: {}",
                displayed(value)
            ))
        })?;
    Ok(TextureEdit {
        type_id,
        type_name,
        path: path.map(str::to_string),
    })
}

fn slot_name(type_id: Option<i32>) -> String {
    type_id.map_or_else(|| "TerrainTexturePath".to_string(), |id| id.to_string())
}

fn selected<'a>(model: &'a Model, edit: &'a Edit) -> impl Iterator<Item = &'a Part> {
    let matches = |wanted: Option<f64>, index: usize| wanted.is_none_or(|w| w == index as f64);
    model
        .lods
        .iter()
        .filter(move |lod| matches(edit.lod_index, lod.lod_index))
        .flat_map(|lod| &lod.parts)
        .filter(move |part| matches(edit.part_index, part.part_index))
}

fn check_part(part: &Part, edit: &Edit) -> Result<()> {
    let at = format!("LOD {} part {}", part.lod_index, part.part_index);
    if !part.complete() {
        let reason = part
            .unsupported_reason
            .as_deref()
            .unwrap_or("unsupported layout");
        return Err(unsupported(format!(
            "Cannot patch unsupported RMV2 material at {at}: {reason}"
        )));
    }
    // Its indices come before its vertices, which the rebuild of an edited part does not write.
    let billboard = |type_id: u16| type_id == TREE_BILLBOARD;
    if billboard(part.material_type_id)
        || edit.material_type.is_some_and(|(id, _, _)| billboard(id))
    {
        return Err(unsupported(format!(
            "Cannot patch a tree_billboard_material part, or change a part to that type, at {at}"
        )));
    }
    let Some(layout) = material_layout(part.material_type_id) else {
        return Err(unsupported(format!(
            "Cannot patch unsupported material type {} at {at}",
            part.material_type_id
        )));
    };
    if let Some((_, type_name, wanted)) = edit.material_type {
        if wanted != Some(layout) {
            return Err(unsupported(format!(
                "Material type conversion from {} to {type_name} changes the registered layout",
                part.material_type_name()
            )));
        }
    }
    if edit.alpha_mode.is_some() {
        if layout != MaterialLayout::Weighted {
            return Err(unsupported(format!(
                "Alpha mode is not encoded for {}",
                part.material_type_name()
            )));
        }
        let duplicate = part
            .alpha_mode
            .as_ref()
            .is_some_and(|alpha| alpha.reason == Some("duplicate"));
        if duplicate {
            return Err(unsupported(format!(
                "Cannot change duplicate alpha parameter records at {at}"
            )));
        }
    }
    for texture in edit.textures.iter().flatten() {
        match layout {
            MaterialLayout::CustomTerrain => {
                if texture.type_name != "TerrainTexturePath" || texture.type_id.is_some() {
                    return Err(unsupported(
                        "Custom terrain exposes only its TerrainTexturePath field",
                    ));
                }
            }
            MaterialLayout::TerrainTiles => {
                return Err(unsupported(
                    "Terrain tile materials do not encode texture slots",
                ))
            }
            MaterialLayout::Weighted if texture.type_id.is_none() => {
                return Err(unsupported(
                    "TerrainTexturePath is valid only for custom terrain materials",
                ))
            }
            MaterialLayout::Weighted => {}
        }
    }
    Ok(())
}

/// `buildPartPlans`.
fn part_plans<'a>(context: &Context, model: &Model, edits: &'a [Edit]) -> Result<Plans<'a>> {
    let mut plans = Plans::default();
    let mut seen: HashMap<String, Vec<String>> = HashMap::new();
    for edit in edits {
        context.cancel.check()?;
        let mut targets = selected(model, edit).peekable();
        if targets.peek().is_none() {
            let number = whmm_core::js::number_to_string;
            let lod = edit
                .lod_index
                .map_or_else(String::new, |i| format!(" in LOD {}", number(i)));
            let part = edit
                .part_index
                .map_or_else(String::new, |i| format!(" at part {}", number(i)));
            return Err(validation(format!(
                "Rigid edit selector matched no parts{lod}{part}"
            )));
        }
        let mut properties: Vec<String> = Vec::new();
        if edit.material_type.is_some() {
            properties.push("materialType".into());
        }
        if edit.alpha_mode.is_some() {
            properties.push("alphaMode".into());
        }
        for texture in edit.textures.iter().flatten() {
            properties.push(format!("texture:{}", slot_name(texture.type_id)));
        }
        for part in targets {
            check_part(part, edit)?;
            let key = key(part);
            let taken = seen.entry(key.clone()).or_default();
            for property in &properties {
                if taken.contains(property) {
                    return Err(conflict(format!(
                        "Overlapping rigid edits target {property} at LOD {} part {}",
                        part.lod_index, part.part_index
                    )));
                }
                taken.push(property.clone());
            }
            if !plans.edits.contains_key(&key) {
                plans.keys.push(key.clone());
            }
            plans.edits.entry(key).or_default().push(edit);
        }
    }
    Ok(plans)
}

/// `writePath`: a NUL-padded field; `None` clears it.
fn write_path(field: &mut [u8], value: Option<&str>) -> Result<()> {
    let capacity = field.len() - 1;
    field.fill(0);
    if let Some(value) = value {
        if value.len() > capacity {
            return Err(AutomationError::invalid(format!(
                "Texture path exceeds the {capacity}-byte RMV2 fixed-string capacity"
            )));
        }
        field[..value.len()].copy_from_slice(value.as_bytes());
    }
    Ok(())
}

fn i32_of(record: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
}

/// The next `length` bytes of a material.
fn take<'a>(material: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8]> {
    let taken = cursor
        .checked_add(length)
        .and_then(|end| material.get(*cursor..end))
        .ok_or_else(|| validation("Weighted material parameter span is truncated"))?;
    *cursor += length;
    Ok(taken)
}

/// `buildWeightedMaterial`.
fn weighted_material(
    original: &[u8],
    textures: &[&TextureEdit],
    alpha_mode: Option<&str>,
) -> Result<Vec<u8>> {
    if original.len() < WEIGHTED_FIXED_SIZE {
        return Err(validation("Weighted material span is truncated"));
    }
    let mut cursor = 0;
    let mut fixed = take(original, &mut cursor, WEIGHTED_FIXED_SIZE)?.to_vec();
    let count = |at: usize| i32_of(original, at) as u32 as usize;
    let attachments = take(original, &mut cursor, count(712) * 84)?;
    let mut records: Vec<Vec<u8>> = take(original, &mut cursor, count(716) * 260)?
        .chunks(260)
        .map(<[u8]>::to_vec)
        .collect();
    let strings_start = cursor;
    for _ in 0..count(720) {
        let header = take(original, &mut cursor, 6)?;
        let length = i16::from_le_bytes([header[4], header[5]]);
        let length = usize::try_from(length)
            .map_err(|_| validation("Weighted string parameter has an invalid size"))?;
        take(original, &mut cursor, length)?;
    }
    let strings = &original[strings_start..cursor];
    let floats = take(original, &mut cursor, count(724) * 8)?;
    let mut ints: Vec<Vec<u8>> = take(original, &mut cursor, count(728) * 8)?
        .chunks(8)
        .map(<[u8]>::to_vec)
        .collect();
    let vec4s = take(original, &mut cursor, count(732) * 20)?;
    let tail = &original[cursor..];

    for edit in textures {
        let Some(type_id) = edit.type_id else {
            continue;
        };
        let matches: Vec<usize> = (0..records.len())
            .filter(|&i| i32_of(&records[i], 0) == type_id)
            .collect();
        if matches.len() > 1 {
            return Err(conflict(format!(
                "Texture type {type_id} is duplicated; refusing an ambiguous patch"
            )));
        }
        match (&edit.path, matches.first()) {
            (None, None) => {
                return Err(validation(format!(
                    "Texture type {type_id} is not present and cannot be removed"
                )))
            }
            (None, Some(&found)) => {
                records.remove(found);
            }
            (Some(path), Some(&found)) => write_path(&mut records[found][4..260], Some(path))?,
            (Some(path), None) => {
                let mut record = vec![0; 260];
                record[..4].copy_from_slice(&type_id.to_le_bytes());
                write_path(&mut record[4..], Some(path))?;
                records.push(record);
            }
        }
    }
    if let Some(mode) = alpha_mode {
        let found: Vec<usize> = (0..ints.len())
            .filter(|&i| i32_of(&ints[i], 0) == 0)
            .collect();
        if found.len() > 1 {
            return Err(unsupported(
                "Duplicate alpha parameter records cannot be rewritten safely",
            ));
        }
        let encoded = i32::from(mode == "transparent").to_le_bytes();
        match found.first() {
            Some(&record) => ints[record][4..8].copy_from_slice(&encoded),
            None => ints.push([[0; 4], encoded].concat()),
        }
    }
    fixed[716..720].copy_from_slice(&(records.len() as u32).to_le_bytes());
    fixed[728..732].copy_from_slice(&(ints.len() as u32).to_le_bytes());
    let mut out = fixed;
    out.extend_from_slice(attachments);
    records
        .iter()
        .for_each(|record| out.extend_from_slice(record));
    out.extend_from_slice(strings);
    out.extend_from_slice(floats);
    ints.iter().for_each(|record| out.extend_from_slice(record));
    out.extend_from_slice(vec4s);
    out.extend_from_slice(tail);
    Ok(out)
}

/// `buildMaterial`: the material type and bytes of a part with its edits.
fn material(part: &Part, original: &[u8], edits: &[&Edit]) -> Result<(u16, Vec<u8>)> {
    let mut type_id = part.material_type_id;
    let mut alpha_mode = None;
    let mut textures = Vec::new();
    for edit in edits {
        if let Some((id, _, _)) = edit.material_type {
            type_id = id;
        }
        alpha_mode = edit.alpha_mode.or(alpha_mode);
        textures.extend(edit.textures.iter().flatten());
    }
    let bytes = match material_layout(part.material_type_id) {
        Some(MaterialLayout::Weighted) => weighted_material(original, &textures, alpha_mode)?,
        Some(MaterialLayout::CustomTerrain) => {
            let mut out = original.to_vec();
            for edit in textures {
                let field = out
                    .get_mut(..256)
                    .ok_or_else(|| validation("Weighted material span is truncated"))?;
                write_path(field, edit.path.as_deref())?;
            }
            out
        }
        _ => original.to_vec(),
    };
    Ok((type_id, bytes))
}

fn codec(error: Rmv2Error) -> AutomationError {
    internal(error)
}

/// Appends the rebuilt section of a part to `out`.
fn rebuild_part(out: &mut Vec<u8>, bytes: &[u8], part: &Part, edits: &[&Edit]) -> Result<()> {
    if edits.is_empty() {
        let whole = bytes.get(part.common.offset..part.common.offset + part.extent());
        out.extend_from_slice(whole.ok_or_else(|| validation("RMV2 part is out of range"))?);
        return Ok(());
    }
    let mut common = part.common.of(bytes).map_err(codec)?.to_vec();
    let original = part.material.of(bytes).map_err(codec)?;
    let (type_id, material) = material(part, original, edits)?;
    let vertices = part.vertices.of(bytes).map_err(codec)?;
    let indices = part.indices.of(bytes).map_err(codec)?;
    let padding = part.padding.of(bytes).map_err(codec)?;
    let vertex_offset = common.len() + material.len();
    let index_offset = vertex_offset + vertices.len();
    let section_size = index_offset + indices.len() + padding.len();
    if u32::try_from(section_size).is_err() {
        return Err(validation(format!(
            "Rebuilt section exceeds the RMV2 32-bit offset limit at LOD {} part {}",
            part.lod_index, part.part_index
        )));
    }
    common[0..2].copy_from_slice(&type_id.to_le_bytes());
    common[4..8].copy_from_slice(&(section_size as u32).to_le_bytes());
    common[8..12].copy_from_slice(&(vertex_offset as u32).to_le_bytes());
    common[16..20].copy_from_slice(&(index_offset as u32).to_le_bytes());
    for chunk in [&common[..], &material, vertices, indices, padding] {
        out.extend_from_slice(chunk);
    }
    Ok(())
}

fn too_long() -> AutomationError {
    validation("Rebuilt RMV2 offsets exceed the 32-bit format limit")
}

/// `rebuildModel`.
fn rebuild_model(context: &Context, bytes: &[u8], model: &Model, plans: &Plans) -> Result<Vec<u8>> {
    let headers_end = model.header.length + model.lod_headers.length;
    let mut ranges: Vec<_> = model
        .lods
        .iter()
        .filter(|lod| lod.mesh_count > 0)
        .map(|lod| {
            let start = lod.first_mesh_offset as usize;
            let length: usize = lod.parts.iter().map(Part::extent).sum();
            (start, start + length, lod)
        })
        .collect();
    ranges.sort_by_key(|(start, _, lod)| (*start, lod.lod_index));
    let mut out = bytes
        .get(..headers_end)
        .ok_or_else(|| validation("RMV2 physical LOD range is invalid during rebuild"))?
        .to_vec();
    let mut input = headers_end;
    let mut rebased: HashMap<usize, usize> = HashMap::from([(headers_end, headers_end)]);
    for (start, end, lod) in ranges {
        context.cancel.check()?;
        if start < input || end > bytes.len() {
            return Err(validation(
                "RMV2 physical LOD range is invalid during rebuild",
            ));
        }
        rebased.insert(input, out.len());
        out.extend_from_slice(&bytes[input..start]);
        rebased.insert(start, out.len());
        let offset = u32::try_from(out.len()).map_err(|_| too_long())?;
        let at = lod.header.offset + 12;
        out[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        for part in &lod.parts {
            let edits = plans.edits.get(&key(part));
            rebuild_part(&mut out, bytes, part, edits.map_or(&[], Vec::as_slice))?;
        }
        u32::try_from(out.len()).map_err(|_| too_long())?;
        input = end;
        rebased.insert(end, out.len());
    }
    out.extend_from_slice(&bytes[input..]);
    u32::try_from(out.len()).map_err(|_| too_long())?;
    rebased.insert(bytes.len(), out.len());
    for lod in &model.lods {
        if lod.mesh_count > 0 || lod.first_mesh_offset == 0 {
            continue;
        }
        if let Some(&offset) = rebased.get(&(lod.first_mesh_offset as usize)) {
            let at = lod.header.offset + 12;
            out[at..at + 4].copy_from_slice(&(offset as u32).to_le_bytes());
        }
    }
    Ok(out)
}

/// `verifyPatchedModel`: only what the edits name changed, and they are all there.
fn verify(
    (before, before_bytes): (&Model, &[u8]),
    (after, after_bytes): (&Model, &[u8]),
    edits: &[Edit],
    plans: &Plans,
) -> Result<()> {
    if after.version != before.version
        || after.skeleton_name != before.skeleton_name
        || after.lods.len() != before.lods.len()
    {
        return Err(validation(
            "Rebuilt RMV2 changed its version, skeleton, or LOD count",
        ));
    }
    let same = |a: whmm_core::rmv2::Span, b: whmm_core::rmv2::Span| -> Result<bool> {
        Ok(a.of(before_bytes).map_err(codec)? == b.of(after_bytes).map_err(codec)?)
    };
    for (before_lod, after_lod) in before.lods.iter().zip(&after.lods) {
        if before_lod.parts.len() != after_lod.parts.len() {
            return Err(validation(format!(
                "Rebuilt RMV2 changed LOD {} part count",
                before_lod.lod_index
            )));
        }
        for (a, b) in before_lod.parts.iter().zip(&after_lod.parts) {
            let at = format!("LOD {} part {}", a.lod_index, a.part_index);
            if !same(a.vertices, b.vertices)?
                || !same(a.indices, b.indices)?
                || !same(a.padding, b.padding)?
            {
                return Err(validation(format!(
                    "Rebuilt RMV2 changed geometry or section padding at {at}"
                )));
            }
            if !plans.edits.contains_key(&key(a)) && !same(a.material, b.material)? {
                return Err(validation(format!(
                    "Rebuilt RMV2 changed an untouched material at {at}"
                )));
            }
        }
    }
    let mut kept = same(before.trailing, after.trailing)?
        && before.interstitial.len() == after.interstitial.len();
    for (&a, &b) in before.interstitial.iter().zip(&after.interstitial) {
        kept = kept && same(a, b)?;
    }
    if !kept {
        return Err(validation(
            "Rebuilt RMV2 changed interstitial or trailing bytes",
        ));
    }
    for edit in edits {
        for part in selected(after, edit) {
            let lost = |what: &str| {
                Err(validation(format!(
                    "{what} was not preserved at LOD {} part {}",
                    part.lod_index, part.part_index
                )))
            };
            if edit
                .material_type
                .is_some_and(|(id, _, _)| id != part.material_type_id)
            {
                return lost("Material type edit");
            }
            let alpha = part.alpha_mode.as_ref().and_then(|alpha| alpha.value);
            if edit.alpha_mode.is_some() && alpha != edit.alpha_mode {
                return lost("Alpha mode edit");
            }
            for texture in edit.textures.iter().flatten() {
                let matches: Vec<_> = part
                    .textures
                    .iter()
                    .flatten()
                    .filter(|candidate| candidate.type_id == texture.type_id)
                    .collect();
                match &texture.path {
                    None if texture.type_id.is_some() && !matches.is_empty() => {
                        return lost("Texture removal")
                    }
                    None if texture.type_id.is_none()
                        && matches.iter().any(|m| !m.path.is_empty()) =>
                    {
                        return lost("Terrain texture clearing")
                    }
                    Some(path) if matches.len() != 1 || matches[0].path != *path => {
                        return lost("Texture edit")
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// A parse failure of the source model: the Node tools give the error object itself as the details.
fn source_error(error: Rmv2Error) -> AutomationError {
    let code = match error.unsupported {
        true => Code::Unsupported,
        false => Code::Validation,
    };
    let details = object!(
        "name" => "Rmv2CodecError",
        "code" => error.code(),
        "details" => Value::from(&error.details),
    );
    AutomationError::with(code, error.message, details)
}

pub(super) fn patch(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_source_pack(context, text(request, "packPath"))?;
    let index = pack.find_entry(text(request, "filePath"))?;
    let name = &pack.entry(index).name;
    if !name.to_lowercase().ends_with(".rigid_model_v2") {
        return Err(AutomationError::invalid(format!(
            "rigid_patch requires a .rigid_model_v2 entry: {name}"
        )));
    }
    let bytes = pack.read_payload(context, index)?;
    let parse = |bytes: &[u8]| parse_rmv2(bytes, ParseOptions::default());
    let original = parse(&bytes).map_err(source_error)?;
    let edits = normalized_edits(request)?;
    let plans = part_plans(context, &original, &edits)?;
    let edited = rebuild_model(context, &bytes, &original, &plans)?;
    let preflight = parse(&edited).map_err(codec)?;
    verify((&original, &bytes), (&preflight, &edited), &edits, &plans)?;
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [0xff, 0xff, 0xff, 0x7f],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let model_path = normalize_internal_pack_path(name)?;
    let entries = [PackWriteEntry::buffer(model_path.clone(), edited, false)];
    let sources = [pack.path().to_string()];
    let published = publish_pack(
        context,
        text(request, "outputPath"),
        flag(request, "overwrite"),
        &sources,
        |path| write_raw_pack(path, &entries, &metadata),
        |path| {
            context.cancel.check()?;
            let written =
                PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).map_err(internal)?;
            let output = written.index();
            if (output.header.byte_mask & 0x7) != 3
                || !output.dependencies.is_empty()
                || output.entries.len() != 1
            {
                return Err(validation(
                    "Rigid patch output is not a single-model MOD pack",
                ));
            }
            if pack_file_path_key(&output.entries[0].name) != pack_file_path_key(&model_path) {
                return Err(validation(
                    "Rigid patch output changed the internal model path",
                ));
            }
            let read = read_payload(context, &written, 0)?;
            let verified = parse(&read).map_err(codec)?;
            verify((&original, &bytes), (&verified, &read), &edits, &plans)?;
            pack.check_unchanged("Pack changed since its index was read")
        },
    )?;
    let mut data = object!(
        "inputPath" => pack.path(),
        "outputPath" => &published,
        "filePath" => &model_path,
        "fileCount" => 1,
        "version" => u32::from(original.version),
        "editedParts" => Value::strings(&plans.keys),
        "editCount" => edits.len(),
        "validationComplete" => preflight.validation_complete,
    );
    if optional_text(request, "reportPath").is_some() {
        let sources = [pack.path().to_string()];
        if let Some(path) = report(context, request, &sources, &data)? {
            data.set("reportPath", path);
        }
    }
    Ok(Outcome {
        data,
        diagnostics: Vec::new(),
    })
}
