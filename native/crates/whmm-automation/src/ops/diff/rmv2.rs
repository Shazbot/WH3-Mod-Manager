//! `semanticRmv2Diff`: the LODs, parts, materials, texture slots, parameters and geometry that differ between two
//! models.
use std::collections::BTreeMap;

use whmm_core::rmv2::{compare_part_geometry, parse_rmv2, Lod, Model, ParseOptions, Part, Texture};

use crate::error::Result;
use crate::object;
use crate::ops::rigid::{part_value, texture_value};
use crate::references::rows::diagnostic;
use crate::references::store::is_fatal;
use crate::value::Value;

struct Records {
    details: bool,
    added: Vec<Value>,
    deleted: Vec<Value>,
    modified: Vec<Value>,
    modified_count: usize,
}

impl Records {
    fn add(&mut self, record: Value) {
        if self.details {
            self.added.push(record);
        }
    }
    fn delete(&mut self, record: Value) {
        if self.details {
            self.deleted.push(record);
        }
    }
    fn modify(&mut self, record: Value) {
        self.modified_count += 1;
        if self.details {
            self.modified.push(record);
        }
    }
}

#[derive(Default)]
struct Counts {
    lod_added: usize,
    lod_removed: usize,
    part_added: usize,
    part_removed: usize,
    vertex: usize,
    position: usize,
    uv: usize,
    index: usize,
    material: usize,
    texture_changed: usize,
    texture_added: usize,
    texture_removed: usize,
    parameter: usize,
}

/// The values of two maps by key, in key order.
fn joined<'v, T>(
    before: &BTreeMap<usize, &'v T>,
    after: &BTreeMap<usize, &'v T>,
) -> Vec<(usize, Option<&'v T>, Option<&'v T>)> {
    let mut keys: Vec<usize> = before.keys().chain(after.keys()).copied().collect();
    keys.sort_unstable();
    keys.dedup();
    keys.into_iter()
        .map(|key| (key, before.get(&key).copied(), after.get(&key).copied()))
        .collect()
}

fn number_or_absent<T: Into<Value>>(value: &mut Value, key: &str, number: Option<T>) {
    if let Some(number) = number {
        value.set(key, number.into());
    }
}

fn lod_state(lod: &Lod) -> Value {
    let mut value = object!("distance" => lod.distance);
    number_or_absent(&mut value, "authoredLodIndex", lod.authored_lod_index);
    number_or_absent(&mut value, "qualityLevel", lod.quality_level.map(u32::from));
    value
}

fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn part_record(lod: usize, index: usize, part: &Part) -> Value {
    object!(
        "kind" => "part",
        "lodIndex" => lod,
        "partIndex" => index,
        "name" => optional(part.name.as_ref()),
        "materialTypeId" => u32::from(part.material_type_id),
        "materialTypeName" => part.material_type_name(),
        "vertexCount" => part.vertex_count,
        "indexCount" => part.index_count,
    )
}

/// The texture slots of a part by their type, each with its position in the part.
fn occurrences(textures: Option<&[Texture]>) -> BTreeMap<String, Vec<(&Texture, usize)>> {
    let mut by_type: BTreeMap<String, Vec<(&Texture, usize)>> = BTreeMap::new();
    for (index, texture) in textures.unwrap_or_default().iter().enumerate() {
        let key = match texture.source() {
            "terrainTexturePath" => "terrain-path".to_string(),
            _ => match texture.type_id {
                Some(id) => format!("texture:{id}"),
                None => "texture:null".to_string(),
            },
        };
        by_type.entry(key).or_default().push((texture, index));
    }
    by_type
}

/// The parameters of one kind, as `rigid inspect` shows them.
fn parameters(part: &Value, key: &str) -> Vec<Value> {
    match part.get(key) {
        Some(Value::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn compare_parts(
    lod: usize,
    index: usize,
    (before_version, before, before_bytes): (u8, &Part, &[u8]),
    (after_version, after, after_bytes): (u8, &Part, &[u8]),
    records: &mut Records,
    counts: &mut Counts,
) -> std::result::Result<(), whmm_core::rmv2::Rmv2Error> {
    let material = before.material_type_id != after.material_type_id
        || before.vertex_format_id != after.vertex_format_id
        || before.render_flags != after.render_flags;
    let name = || object!("before" => optional(before.name.as_ref()), "after" => optional(after.name.as_ref()));
    if material {
        counts.material += 1;
        let material_type = |part: &Part| {
            object!(
                "id" => u32::from(part.material_type_id),
                "name" => part.material_type_name(),
            )
        };
        let format = |part: &Part| {
            object!(
                "id" => optional(part.vertex_format_id.map(u32::from)),
                "name" => optional(part.vertex_format_name),
            )
        };
        records.modify(object!(
            "kind" => "material",
            "lodIndex" => lod,
            "partIndex" => index,
            "name" => name(),
            "materialType" => object!("before" => material_type(before), "after" => material_type(after)),
            "vertexFormat" => object!("before" => format(before), "after" => format(after)),
            "renderFlags" => object!(
                "before" => u32::from(before.render_flags),
                "after" => u32::from(after.render_flags),
            ),
        ));
    } else if before.name != after.name {
        records.modify(object!(
            "kind" => "part",
            "lodIndex" => lod,
            "partIndex" => index,
            "name" => name(),
        ));
    }

    let old = occurrences(before.textures.as_deref());
    let new = occurrences(after.textures.as_deref());
    let mut types: Vec<&String> = old.keys().chain(new.keys()).collect();
    types.sort_by(|a, b| whmm_core::js::cmp_utf16(a, b));
    types.dedup();
    for key in types {
        let old = old.get(key).map_or(&[][..], Vec::as_slice);
        let new = new.get(key).map_or(&[][..], Vec::as_slice);
        for occurrence in 0..old.len().max(new.len()) {
            let (a, b) = (old.get(occurrence), new.get(occurrence));
            let value = |item: Option<&(&Texture, usize)>| {
                item.map_or(Value::Null, |(texture, _)| texture_value(texture))
            };
            let (before_value, after_value) = (value(a), value(b));
            if before_value.to_json() == after_value.to_json() {
                continue;
            }
            counts.texture_changed += 1;
            let type_id = a
                .and_then(|(t, _)| t.type_id)
                .or_else(|| b.and_then(|(t, _)| t.type_id));
            let type_name = a
                .and_then(|(t, _)| t.type_name)
                .or_else(|| b.and_then(|(t, _)| t.type_name))
                .unwrap_or("TerrainTexturePath");
            let record = object!(
                "kind" => "textureSlot",
                "lodIndex" => lod,
                "partIndex" => index,
                "typeId" => optional(type_id),
                "typeName" => type_name,
                "occurrence" => occurrence,
                "beforeIndex" => optional(a.map(|(_, at)| *at)),
                "afterIndex" => optional(b.map(|(_, at)| *at)),
                "before" => before_value,
                "after" => after_value,
            );
            if a.is_none() {
                counts.texture_added += 1;
                records.add(record);
            } else if b.is_none() {
                counts.texture_removed += 1;
                records.delete(record);
            } else {
                records.modify(record);
            }
        }
    }

    let (old, new) = (part_value(before), part_value(after));
    for (kind, key) in [
        ("string", "stringParams"),
        ("float", "floatParams"),
        ("int", "intParams"),
        ("vec4", "vec4Params"),
    ] {
        let (old, new) = (parameters(&old, key), parameters(&new, key));
        for parameter in 0..old.len().max(new.len()) {
            let value = |list: &[Value]| list.get(parameter).cloned().unwrap_or(Value::Null);
            let (a, b) = (value(&old), value(&new));
            if a.to_json() == b.to_json() {
                continue;
            }
            counts.parameter += 1;
            records.modify(object!(
                "kind" => "parameter",
                "parameterType" => kind,
                "lodIndex" => lod,
                "partIndex" => index,
                "parameterIndex" => parameter,
                "before" => a,
                "after" => b,
            ));
        }
    }

    let geometry = compare_part_geometry(
        (before_version, before, before_bytes),
        (after_version, after, after_bytes),
    )?;
    counts.vertex += geometry.vertex_changed;
    counts.position += geometry.position_changed;
    counts.uv += geometry.uv_changed;
    counts.index += geometry.index_changed;
    if geometry.vertex_changed > 0
        || geometry.position_changed > 0
        || geometry.uv_changed > 0
        || geometry.index_changed > 0
        || !geometry.layout_comparable
    {
        records.modify(object!(
            "kind" => "geometry",
            "lodIndex" => lod,
            "partIndex" => index,
            "vertexChangedCount" => geometry.vertex_changed,
            "positionChangedCount" => geometry.position_changed,
            "uvChangedCount" => geometry.uv_changed,
            "indexChangedCount" => geometry.index_changed,
            "layoutComparable" => geometry.layout_comparable,
        ));
    }
    Ok(())
}

fn models(
    (before, before_bytes): (&Model, &[u8]),
    (after, after_bytes): (&Model, &[u8]),
    name: &str,
    details: bool,
    diagnostics: &mut Vec<Value>,
) -> std::result::Result<Value, whmm_core::rmv2::Rmv2Error> {
    let mut records = Records {
        details,
        added: Vec::new(),
        deleted: Vec::new(),
        modified: Vec::new(),
        modified_count: 0,
    };
    let mut counts = Counts::default();
    let mut complete = before.validation_complete && after.validation_complete;
    if before.version != after.version || before.skeleton_name != after.skeleton_name {
        records.modify(object!(
            "kind" => "model",
            "version" => object!("before" => u32::from(before.version), "after" => u32::from(after.version)),
            "skeletonName" => object!("before" => &before.skeleton_name, "after" => &after.skeleton_name),
        ));
    }
    let before_lods: BTreeMap<usize, &Lod> = before.lods.iter().map(|l| (l.lod_index, l)).collect();
    let after_lods: BTreeMap<usize, &Lod> = after.lods.iter().map(|l| (l.lod_index, l)).collect();
    for (lod_index, old, new) in joined(&before_lods, &after_lods) {
        let lod_record = |lod: &Lod| {
            object!(
                "kind" => "lod",
                "lodIndex" => lod_index,
                "distance" => lod.distance,
                "partCount" => lod.mesh_count,
            )
        };
        let (old, new) = match (old, new) {
            (Some(old), Some(new)) => (old, new),
            (None, Some(new)) => {
                counts.lod_added += 1;
                records.add(lod_record(new));
                continue;
            }
            (Some(old), None) => {
                counts.lod_removed += 1;
                records.delete(lod_record(old));
                continue;
            }
            (None, None) => continue,
        };
        if old.distance != new.distance
            || old.authored_lod_index != new.authored_lod_index
            || old.quality_level != new.quality_level
        {
            records.modify(object!(
                "kind" => "lod",
                "lodIndex" => lod_index,
                "before" => lod_state(old),
                "after" => lod_state(new),
            ));
        }
        let old_parts: BTreeMap<usize, &Part> =
            old.parts.iter().map(|p| (p.part_index, p)).collect();
        let new_parts: BTreeMap<usize, &Part> =
            new.parts.iter().map(|p| (p.part_index, p)).collect();
        for (part_index, a, b) in joined(&old_parts, &new_parts) {
            match (a, b) {
                (None, Some(b)) => {
                    counts.part_added += 1;
                    records.add(part_record(lod_index, part_index, b));
                }
                (Some(a), None) => {
                    counts.part_removed += 1;
                    records.delete(part_record(lod_index, part_index, a));
                }
                (Some(a), Some(b)) => {
                    if !a.complete() || !b.complete() {
                        complete = false;
                        diagnostics.push(diagnostic(
                            "UNSUPPORTED_RMV2_DIFF_PART",
                            format!("LOD {lod_index} part {part_index} has an unsupported material or vertex layout; semantic comparison is incomplete"),
                            Some(name),
                        ));
                        continue;
                    }
                    compare_parts(
                        lod_index,
                        part_index,
                        (before.version, a, before_bytes),
                        (after.version, b, after_bytes),
                        &mut records,
                        &mut counts,
                    )?;
                }
                (None, None) => {}
            }
        }
    }
    let mut value = object!(
        "type" => "rmv2",
        "semanticScope" => "registeredRmv2Layouts",
        "available" => true,
        "complete" => complete,
        "addedCount" => counts.lod_added + counts.part_added + counts.texture_added,
        "deletedCount" => counts.lod_removed + counts.part_removed + counts.texture_removed,
        "modifiedCount" => records.modified_count,
        "lodAddedCount" => counts.lod_added,
        "lodRemovedCount" => counts.lod_removed,
        "partAddedCount" => counts.part_added,
        "partRemovedCount" => counts.part_removed,
        "vertexChangedCount" => counts.vertex,
        "positionChangedCount" => counts.position,
        "uvChangedCount" => counts.uv,
        "indexChangedCount" => counts.index,
        "materialChangedCount" => counts.material,
        "textureSlotChangedCount" => counts.texture_changed,
        "textureSlotAddedCount" => counts.texture_added,
        "textureSlotRemovedCount" => counts.texture_removed,
        "parameterChangedCount" => counts.parameter,
    );
    if details {
        value.set("added", records.added);
        value.set("deleted", records.deleted);
        value.set("modified", records.modified);
    }
    Ok(value)
}

pub(super) fn compare(
    read: Result<(Vec<u8>, Vec<u8>)>,
    name: &str,
    details: bool,
    diagnostics: &mut Vec<Value>,
) -> Result<Value> {
    let unavailable = object!("type" => "rmv2", "available" => false, "complete" => false);
    let (old, new) = match read {
        Ok(read) => read,
        Err(error) if is_fatal(&error) => return Err(error),
        Err(error) => {
            diagnostics.push(diagnostic("INVALID_RMV2_DIFF", error.message, Some(name)));
            return Ok(unavailable);
        }
    };
    let failed = |error: whmm_core::rmv2::Rmv2Error, parsing: bool| {
        let code = match parsing && error.unsupported {
            true => "UNSUPPORTED_RMV2_DIFF",
            false => "INVALID_RMV2_DIFF",
        };
        diagnostic(code, error.message, Some(name))
    };
    let parse = |bytes: &[u8]| parse_rmv2(bytes, ParseOptions::default());
    let parsed = parse(&old).and_then(|a| Ok((a, parse(&new)?)));
    let (before, after) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            diagnostics.push(failed(error, true));
            return Ok(unavailable);
        }
    };
    match models((&before, &old), (&after, &new), name, details, diagnostics) {
        Ok(value) => Ok(value),
        Err(error) => {
            diagnostics.push(failed(error, false));
            Ok(unavailable)
        }
    }
}
