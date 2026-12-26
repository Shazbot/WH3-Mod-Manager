//! Material type names and layouts, texture slot names, and the material records of a part.
use super::read::{
    details, fixed_string, float_at, i16_at, i32_at, malformed, slice, u16_at, u32_at, unsupported,
};
use super::Result;
use crate::json::{obj, Json};

const MATERIAL_NAMES: &[(u16, &str)] = &[
    (22, "bow_wave"),
    (26, "non_renderable"),
    (29, "texture_combo_vertex_wind"),
    (30, "texture_combo"),
    (31, "decal_waterfall"),
    (32, "standard_simple"),
    (34, "campaign_trees"),
    (38, "point_light"),
    (45, "static_point_light"),
    (46, "debug_geometry"),
    (49, "custom_terrain"),
    (58, "weighted_cloth"),
    (60, "cloth"),
    (61, "collision"),
    (62, "collision_shape"),
    (63, "tiled_dirtmap"),
    (64, "ship_ambientmap"),
    (65, "weighted"),
    (67, "projected_decal"),
    (68, "default_type"),
    (69, "grass"),
    (70, "weighted_skin"),
    (71, "decal"),
    (72, "decal_dirtmap"),
    (73, "dirtmap"),
    (74, "tree"),
    (75, "tree_leaf"),
    (77, "weighted_decal"),
    (78, "weighted_decal_dirtmap"),
    (79, "weighted_dirtmap"),
    (80, "weighted_skin_decal"),
    (81, "weighted_skin_decal_dirtmap"),
    (82, "weighted_skin_dirtmap"),
    (83, "water"),
    (84, "unlit"),
    (85, "weighted_unlit"),
    (86, "terrain_blend"),
    (87, "projected_decal_v2"),
    (88, "ignore"),
    (89, "tree_billboard_material"),
    (91, "water_displace_volume"),
    (93, "rope"),
    (94, "campaign_vegetation"),
    (95, "projected_decal_v3"),
    (96, "weighted_texture_blend"),
    (97, "projected_decal_v4"),
    (98, "global_terrain"),
    (99, "decal_overlay"),
    (100, "alpha_blend"),
    (101, "TerrainTiles"),
];

const WEIGHTED: &[&str] = &[
    "weighted_cloth",
    "weighted",
    "weighted_skin",
    "weighted_decal",
    "weighted_decal_dirtmap",
    "weighted_dirtmap",
    "weighted_skin_decal",
    "weighted_skin_decal_dirtmap",
    "weighted_skin_dirtmap",
    "weighted_unlit",
    "weighted_texture_blend",
    "default_type",
    "decal",
    "dirtmap",
    "decal_dirtmap",
    "tree_billboard_material",
];

const TEXTURE_NAMES: &[(i32, &str)] = &[
    (0, "Diffuse"),
    (1, "Normal"),
    (3, "Mask"),
    (5, "Ambient_occlusion"),
    (7, "Tiling_dirt_uv2"),
    (10, "Skin_mask"),
    (11, "Specular"),
    (12, "Gloss"),
    (13, "Decal_dirtmap"),
    (14, "Decal_dirtmask"),
    (15, "Decal_mask"),
    (17, "Diffuse_damage"),
    (27, "BaseColour"),
    (29, "MaterialMap"),
];

/// `tree_billboard_material`: a weighted material whose part stores indices before vertices.
pub(super) const BILLBOARD_MATERIAL: u16 = 89;
/// `weighted_texture_blend`, which terrain packs also store as a short material of [`SHORT_BLEND_SIZE`] bytes.
pub(super) const BLEND_MATERIAL: u16 = 96;
/// A 64-byte name and 24 more bytes. Not the weighted layout, and not read.
pub(super) const SHORT_BLEND_SIZE: usize = 88;

/// The bytes of a weighted material before its record lists.
pub const WEIGHTED_FIXED_SIZE: usize = 860;

pub fn material_name(type_id: u16) -> Option<&'static str> {
    MATERIAL_NAMES
        .iter()
        .find(|(id, _)| *id == type_id)
        .map(|(_, name)| *name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialLayout {
    Weighted,
    CustomTerrain,
    TerrainTiles,
}

/// `getRmv2MaterialLayout`.
pub fn material_layout(type_id: u16) -> Option<MaterialLayout> {
    match material_name(type_id)? {
        "custom_terrain" => Some(MaterialLayout::CustomTerrain),
        "TerrainTiles" => Some(MaterialLayout::TerrainTiles),
        name if WEIGHTED.contains(&name) => Some(MaterialLayout::Weighted),
        _ => None,
    }
}

/// A material type or texture slot as a request names it: by number or by name.
#[derive(Debug, Clone, Copy)]
pub enum TypeInput<'a> {
    Number(i64),
    Name(&'a str),
}

/// `resolveRmv2MaterialType`: the id, its name and its layout.
pub fn resolve_material_type(
    input: TypeInput,
) -> Option<(u16, &'static str, Option<MaterialLayout>)> {
    let type_id = match input {
        TypeInput::Number(value) => u16::try_from(value).ok()?,
        TypeInput::Name(value) => {
            let lower = value.to_lowercase();
            MATERIAL_NAMES
                .iter()
                .find(|(_, name)| name.to_lowercase() == lower)?
                .0
        }
    };
    Some(match material_name(type_id) {
        Some(name) => (type_id, name, material_layout(type_id)),
        None => (type_id, "unknown", None),
    })
}

pub fn texture_name(type_id: i32) -> Option<&'static str> {
    TEXTURE_NAMES
        .iter()
        .find(|(id, _)| *id == type_id)
        .map(|(_, name)| *name)
}

/// `resolveRmv2TextureType`: the id (`None` is the terrain texture path) and the name.
pub fn resolve_texture_type(input: TypeInput) -> Option<(Option<i32>, &'static str)> {
    match input {
        TypeInput::Number(value) => {
            let id = i32::try_from(value).ok()?;
            Some((Some(id), texture_name(id).unwrap_or("unknown")))
        }
        TypeInput::Name(value) => {
            let lower = value.to_lowercase();
            if lower == "terraintexturepath" {
                return Some((None, "TerrainTexturePath"));
            }
            TEXTURE_NAMES
                .iter()
                .find(|(_, name)| name.to_lowercase() == lower)
                .map(|(id, name)| (Some(*id), *name))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Float,
    Int,
    Vec4,
}

/// The name of a numeric parameter id, where it has one.
pub fn param_name(kind: ParamKind, id: i32) -> Option<&'static str> {
    match (kind, id) {
        (ParamKind::Float, 0) => Some("UvScaleX"),
        (ParamKind::Float, 1) => Some("UvScaleY"),
        (ParamKind::Int, 0) => Some("Alpha"),
        (ParamKind::Int, 1) => Some("Decal"),
        (ParamKind::Int, 2) => Some("Dirt"),
        (ParamKind::Vec4, 0) => Some("TextureDecalTransform"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    /// `None` is the terrain texture path.
    pub type_id: Option<i32>,
    pub type_name: Option<&'static str>,
    pub path: String,
}

impl Texture {
    /// Diffuse, Specular and Gloss are legacy slots by convention.
    pub fn legacy(&self) -> bool {
        matches!(self.type_id, Some(0 | 11 | 12))
    }

    pub fn source(&self) -> &'static str {
        match self.type_id {
            Some(_) => "weightedTexture",
            None => "terrainTexturePath",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlphaMode {
    pub raw_value: Option<i32>,
    pub value: Option<&'static str>,
    pub supported: bool,
    pub reason: Option<&'static str>,
}

fn alpha_mode(values: &[i32], count: usize) -> AlphaMode {
    let (raw_value, value, supported, reason) = match (count, values.first().copied()) {
        (0, _) => (None, Some("opaque"), true, Some("missing")),
        (1, Some(0)) => (Some(0), Some("opaque"), true, None),
        (1, Some(1)) => (Some(1), Some("transparent"), true, None),
        (1, other) => (other, None, false, Some("unsupportedValue")),
        _ => (None, None, false, Some("duplicate")),
    };
    AlphaMode {
        raw_value,
        value,
        supported,
        reason,
    }
}

#[derive(Debug, Clone)]
pub(super) struct Material {
    pub vertex_format_id: u16,
    pub name: String,
    pub textures: Vec<Texture>,
    pub end: usize,
    /// Absent when only the texture slots were read.
    pub params: Option<Params>,
}

#[derive(Debug, Clone)]
pub(super) struct Params {
    pub strings: Vec<(i32, String)>,
    pub floats: Vec<(i32, f64)>,
    pub ints: Vec<(i32, i32)>,
    pub vec4s: Vec<(i32, [f64; 4])>,
    pub alpha: AlphaMode,
}

pub(super) struct Counts {
    pub attachments: usize,
    pub textures: usize,
    pub strings: usize,
    pub floats: usize,
    pub ints: usize,
    pub vec4s: usize,
}

/// The material bytes `[offset, limit)` of a part, within `bytes`.
#[derive(Clone, Copy)]
pub(super) struct Span<'a> {
    pub bytes: &'a [u8],
    pub offset: usize,
    pub limit: usize,
}

impl Span<'_> {
    /// `requireMaterialBytes`.
    fn require(&self, offset: usize, length: usize, label: &str) -> Result<()> {
        if offset < self.offset
            || offset
                .checked_add(length)
                .is_none_or(|end| end > self.limit)
        {
            return malformed(
                format!("{label} exceeds the material span"),
                details([
                    ("offset", offset as u64),
                    ("length", length as u64),
                    ("materialOffset", self.offset as u64),
                    ("materialLimit", self.limit as u64),
                ]),
            );
        }
        slice(self.bytes, offset, length, label).map(|_| ())
    }
}

/// `readWeightedMaterialHeader`.
pub(super) fn weighted_header(span: &Span) -> Result<(u16, String, Counts)> {
    span.require(span.offset, WEIGHTED_FIXED_SIZE, "weighted material header")?;
    let (bytes, at) = (span.bytes, span.offset);
    let format = u16_at(bytes, at, "weighted material header")?;
    let name = fixed_string(bytes, at + 2, 32, "material part name")?;
    let count = |field: usize| -> Result<usize> {
        Ok(u32_at(bytes, at + field, "weighted material header")? as usize)
    };
    let counts = Counts {
        attachments: count(712)?,
        textures: count(716)?,
        strings: count(720)?,
        floats: count(724)?,
        ints: count(728)?,
        vec4s: count(732)?,
    };
    let room = span.limit.saturating_sub(at + WEIGHTED_FIXED_SIZE);
    for (label, value, minimum) in [
        ("Attachment", counts.attachments, 84),
        ("Texture", counts.textures, 260),
        ("String parameter", counts.strings, 6),
        ("Float parameter", counts.floats, 8),
        ("Int parameter", counts.ints, 8),
        ("Vec4 parameter", counts.vec4s, 20),
    ] {
        if value > room / minimum + 1 {
            return malformed(
                format!("{label} count cannot fit in the material span"),
                details([
                    ("count", value as u64),
                    ("materialOffset", at as u64),
                    ("materialLimit", span.limit as u64),
                ]),
            );
        }
        if value > 1_000_000 {
            return malformed(
                format!("{label} count exceeds the safe limit"),
                details([("count", value as u64)]),
            );
        }
    }
    Ok((format, name, counts))
}

/// `readMaterial`.
pub(super) fn read_material(span: &Span, type_id: u16, slots_only: bool) -> Result<Material> {
    let layout = material_layout(type_id);
    let (bytes, start) = (span.bytes, span.offset);
    if type_id == BLEND_MATERIAL && span.limit.saturating_sub(start) == SHORT_BLEND_SIZE {
        return unsupported(
            "Unsupported short RMV2 weighted_texture_blend terrain material",
            details([
                ("materialTypeId", u64::from(type_id)),
                ("materialLength", SHORT_BLEND_SIZE as u64),
            ]),
        );
    }
    let terrain = |format: u16, name: String, textures: Vec<Texture>, size: usize| Material {
        vertex_format_id: format,
        name,
        textures,
        end: start + size,
        params: None,
    };
    match layout {
        Some(MaterialLayout::CustomTerrain) => {
            span.require(start, 256, "custom terrain material")?;
            let texture = Texture {
                type_id: None,
                type_name: Some("TerrainTexturePath"),
                path: fixed_string(bytes, start, 256, "terrain texture path")?,
            };
            return Ok(terrain(6, "TerrainTile".into(), vec![texture], 256));
        }
        Some(MaterialLayout::TerrainTiles) => {
            span.require(start, 88, "terrain tile material")?;
            let name = fixed_string(bytes, start, 64, "terrain tile name")?;
            return Ok(terrain(5, name, Vec::new(), 88));
        }
        Some(MaterialLayout::Weighted) => {}
        None => {
            let name = material_name(type_id);
            return unsupported(
                format!(
                    "Unsupported RMV2 material layout {type_id} ({})",
                    name.unwrap_or("unknown")
                ),
                obj([
                    ("materialTypeId", Json::Num(f64::from(type_id))),
                    (
                        "materialTypeName",
                        name.map_or(Json::Null, |name| Json::Str(name.into())),
                    ),
                ]),
            );
        }
    }

    let (format, name, counts) = weighted_header(span)?;
    let mut cursor = start + WEIGHTED_FIXED_SIZE;
    let mut records = |count: usize, size: usize, label: &str| -> Result<usize> {
        let length = count * size;
        span.require(cursor, length, label)?;
        let at = cursor;
        cursor += length;
        Ok(at)
    };
    let attachments = records(counts.attachments, 84, "attachment points")?;
    for item in 0..counts.attachments {
        let base = attachments + item * 84 + 32;
        for field in 0..12 {
            float_at(bytes, base + field * 4, "attachment transform")?;
        }
    }

    let texture_start = records(counts.textures, 260, "texture records")?;
    let mut textures = Vec::with_capacity(counts.textures);
    for item in 0..counts.textures {
        let base = texture_start + item * 260;
        let type_id = i32_at(bytes, base, "texture records")?;
        textures.push(Texture {
            type_id: Some(type_id),
            type_name: texture_name(type_id),
            path: fixed_string(bytes, base + 4, 256, "texture path")?,
        });
    }

    let mut strings = Vec::new();
    for _ in 0..counts.strings {
        span.require(cursor, 6, "string parameter header")?;
        let id = i32_at(bytes, cursor, "string parameter header")?;
        let length = i16_at(bytes, cursor + 4, "string parameter header")?;
        if length < 0 {
            let mut object = crate::json::JsonObject::new();
            object.insert("offset", Json::Num((cursor + 4) as f64));
            object.insert("length", Json::Num(f64::from(length)));
            return malformed(
                "String parameter has a negative byte length",
                Json::Obj(object),
            );
        }
        let length = length as usize;
        span.require(cursor + 6, length, "string parameter value")?;
        if !slots_only {
            let value = slice(bytes, cursor + 6, length, "string parameter value")?;
            // `TextDecoder` drops a byte order mark.
            let value = value.strip_prefix(b"\xef\xbb\xbf").unwrap_or(value);
            let Ok(value) = std::str::from_utf8(value) else {
                let mut object = crate::json::JsonObject::new();
                object.insert("id", Json::Num(f64::from(id)));
                object.insert("offset", Json::Num((cursor + 6) as f64));
                object.insert("length", Json::Num(length as f64));
                return malformed("String parameter is not valid UTF-8", Json::Obj(object));
            };
            strings.push((id, value.to_string()));
        }
        cursor += 6 + length;
    }

    let mut floats = Vec::new();
    for _ in 0..counts.floats {
        span.require(cursor, 8, "float parameter")?;
        let id = i32_at(bytes, cursor, "float parameter")?;
        if !slots_only {
            floats.push((id, float_at(bytes, cursor + 4, "float parameter")?));
        }
        cursor += 8;
    }

    let mut ints = Vec::new();
    let mut alpha_values = Vec::new();
    let mut alpha_count = 0;
    for _ in 0..counts.ints {
        span.require(cursor, 8, "integer parameter")?;
        let id = i32_at(bytes, cursor, "integer parameter")?;
        let value = i32_at(bytes, cursor + 4, "integer parameter")?;
        if id == 0 {
            alpha_count += 1;
            alpha_values.truncate(1);
            alpha_values.push(value);
        }
        if !slots_only {
            ints.push((id, value));
        }
        cursor += 8;
    }

    let mut vec4s = Vec::new();
    for _ in 0..counts.vec4s {
        span.require(cursor, 20, "vec4 parameter")?;
        let id = i32_at(bytes, cursor, "vec4 parameter")?;
        if !slots_only {
            let mut value = [0.0; 4];
            for (index, slot) in value.iter_mut().enumerate() {
                *slot = float_at(bytes, cursor + 4 + index * 4, "vec4 parameter")?;
            }
            vec4s.push((id, value));
        }
        cursor += 20;
    }

    for field in 0..3 {
        float_at(bytes, start + 548 + field * 4, "material pivot")?;
    }
    for field in 0..36 {
        float_at(bytes, start + 560 + field * 4, "material transform")?;
    }

    Ok(Material {
        vertex_format_id: format,
        name,
        textures,
        end: cursor,
        params: (!slots_only).then(|| Params {
            strings,
            floats,
            ints,
            vec4s,
            alpha: alpha_mode(&alpha_values, alpha_count),
        }),
    })
}
