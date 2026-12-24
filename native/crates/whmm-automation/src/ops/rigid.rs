//! `rigid_inspect` (`rigid.ts`).
use whmm_core::json::JsonObject;
use whmm_core::rmv2::{
    param_name, parse_rmv2, AlphaMode, Model, ParamKind, ParseOptions, Part, Rmv2Error, Texture,
    UvRange,
};

use super::{count, flag, publish, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::ops::optional_text;
use crate::pack_access::open_pack;
use crate::value::Value;

fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

pub(crate) fn texture_value(texture: &Texture) -> Value {
    object!(
        "typeId" => optional(texture.type_id),
        "typeName" => optional(texture.type_name),
        "path" => &texture.path,
        "legacy" => texture.legacy(),
        "source" => texture.source(),
    )
}

fn alpha_value(alpha: &AlphaMode) -> Value {
    let mut value = object!(
        "rawValue" => optional(alpha.raw_value),
        "value" => optional(alpha.value),
        "supported" => alpha.supported,
    );
    if let Some(reason) = alpha.reason {
        value.set("reason", reason);
    }
    value
}

fn param(kind: ParamKind, id: i32, value: Value) -> Value {
    let name = param_name(kind, id).map_or(Value::Undefined, Value::from);
    object!("id" => id, "name" => name, "value" => value)
}

fn numbers(values: &[f64]) -> Value {
    Value::Arr(values.iter().map(|&v| Value::Num(v)).collect())
}

fn uv_value(range: &UvRange) -> Value {
    object!("channel" => range.channel, "min" => numbers(&range.min), "max" => numbers(&range.max))
}

/// `partSummary`: one part of the result, with its keys in the order of the TypeScript object.
pub fn part_value(part: &Part) -> Value {
    let mut value = object!(
        "lodIndex" => part.lod_index,
        "partIndex" => part.part_index,
        "name" => optional(part.name.as_ref()),
        "complete" => part.complete(),
    );
    if let Some(reason) = part.unsupported_reason.as_ref().filter(|r| !r.is_empty()) {
        value.set("unsupportedReason", reason);
    }
    value.set("materialTypeId", u32::from(part.material_type_id));
    value.set("materialTypeName", part.material_type_name());
    value.set("renderFlags", u32::from(part.render_flags));
    value.set("meshSectionSize", part.section_size);
    value.set("vertexOffset", part.vertex_offset);
    value.set("indexOffset", part.index_offset);
    value.set("vertexCount", part.vertex_count);
    value.set("indexCount", part.index_count);
    value.set("triangleCount", part.index_count / 3);
    value.set(
        "vertexFormatId",
        optional(part.vertex_format_id.map(u32::from)),
    );
    value.set("vertexFormatName", optional(part.vertex_format_name));
    value.set(
        "boundingBox",
        object!("min" => numbers(&part.bounds_min), "max" => numbers(&part.bounds_max)),
    );
    let list = |items: Vec<Value>| Value::Arr(items);
    if let Some(textures) = &part.textures {
        value.set(
            "textures",
            list(textures.iter().map(texture_value).collect()),
        );
    }
    if let Some(alpha) = &part.alpha_mode {
        value.set("alphaMode", alpha_value(alpha));
    }
    if let Some(params) = &part.string_params {
        let items = params
            .iter()
            .map(|(id, v)| object!("id" => *id, "value" => v));
        value.set("stringParams", list(items.collect()));
    }
    if let Some(params) = &part.float_params {
        let items = params
            .iter()
            .map(|(id, v)| param(ParamKind::Float, *id, Value::Num(*v)));
        value.set("floatParams", list(items.collect()));
    }
    if let Some(params) = &part.int_params {
        let items = params
            .iter()
            .map(|(id, v)| param(ParamKind::Int, *id, Value::from(*v)));
        value.set("intParams", list(items.collect()));
    }
    if let Some(params) = &part.vec4_params {
        let items = params
            .iter()
            .map(|(id, v)| param(ParamKind::Vec4, *id, numbers(v)));
        value.set("vec4Params", list(items.collect()));
    }
    if let Some(ranges) = &part.uv_ranges {
        value.set("uvRanges", list(ranges.iter().map(uv_value).collect()));
    }
    value
}

/// The LOD summaries of the result.
pub fn lod_values(model: &Model) -> Value {
    let lods = model.lods.iter().map(|lod| {
        let mut value = object!(
            "lodIndex" => lod.lod_index,
            "meshCount" => lod.mesh_count,
            "distance" => lod.distance,
        );
        if let Some(index) = lod.authored_lod_index {
            value.set("authoredLodIndex", index);
        }
        if let Some(level) = lod.quality_level {
            value.set("qualityLevel", u32::from(level));
        }
        value
    });
    Value::Arr(lods.collect())
}

fn codec_error(error: Rmv2Error) -> AutomationError {
    let code = match error.unsupported {
        true => Code::Unsupported,
        false => Code::Validation,
    };
    AutomationError::with(code, error.message, Value::from(&error.details))
}

pub(super) fn inspect(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let index = pack.find_entry(text(request, "filePath"))?;
    let name = pack.entry(index).name.clone();
    let bytes = pack.read_payload(context, index)?;
    pack.check_unchanged("Pack changed since its index was read")?;
    let slots_only = flag(request, "textureSlotsOnly");
    let options = ParseOptions {
        texture_slots_only: slots_only,
    };
    let model = parse_rmv2(&bytes, options).map_err(codec_error)?;
    let parts = || model.lods.iter().flat_map(|lod| &lod.parts);
    let items: Vec<Value> = parts().map(part_value).collect();
    let total = items.len();
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let end = offset.saturating_add(limit);
    let page = items[offset.min(total)..end.min(total)].to_vec();
    let mut data = object!(
        "packPath" => pack.path(),
        "filePath" => &name,
        "version" => u32::from(model.version),
        "skeletonName" => &model.skeleton_name,
        "lods" => lod_values(&model),
        "validationComplete" => model.validation_complete,
        "total" => total,
        "offset" => offset,
        "limit" => limit,
        "items" => page,
        "nextOffset" => if end < total { Value::from(end) } else { Value::Null },
        "hasMore" => end < total,
        "textureSlotsOnly" => slots_only,
    );
    let diagnostics: Vec<Value> = parts()
        .filter(|part| !part.complete())
        .map(|part| {
            let reason = part
                .unsupported_reason
                .as_deref()
                .unwrap_or("unsupported layout");
            object!(
                "code" => "UNSUPPORTED_RMV2_PART",
                "message" => format!("LOD {} part {}: {reason}", part.lod_index, part.part_index),
                "severity" => "warning",
                "path" => &name,
            )
        })
        .collect();
    if let Some(path) = optional_text(request, "reportPath") {
        let mut report = data.clone();
        report.set("offset", 0usize);
        report.set("limit", total);
        report.set("items", items);
        report.set("nextOffset", Value::Null);
        report.set("hasMore", false);
        report.set("diagnostics", diagnostics.clone());
        let body = format!("{}\n", report.to_json_pretty());
        let sources = [pack.path().to_string()];
        let written = publish(context, path, false, &sources, body.as_bytes())?;
        data.set("reportPath", written);
    }
    Ok(Outcome { data, diagnostics })
}
