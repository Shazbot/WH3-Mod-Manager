//! `parseRmv2`: the whole model.
use super::geometry::{part_layout, scan_geometry, UvRange, VertexLayout};
use super::material::{
    self, material_name, read_material, AlphaMode, Material, Texture, BILLBOARD_MATERIAL,
};
use super::read::{
    details, finite, fixed_string, float_at, malformed, range_bounds, signature, slice, u16_at,
    u32_at, unsupported,
};
use super::Result;
use crate::json::{obj, Json};

pub(super) const FILE_HEADER_SIZE: usize = 140;
pub(super) const COMMON_HEADER_SIZE: usize = 80;
const MAX_LOD_COUNT: u32 = 256;
const MAX_PART_COUNT: u64 = 100_000;

/// A range of the model's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub offset: usize,
    pub length: usize,
}

impl Span {
    /// The bytes of the range in the model it was parsed from.
    pub fn of<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8]> {
        slice(bytes, self.offset, self.length, "span")
    }
}

#[derive(Debug, Clone)]
pub struct Part {
    pub lod_index: usize,
    pub part_index: usize,
    pub name: Option<String>,
    pub material_type_id: u16,
    pub unsupported_reason: Option<String>,
    pub render_flags: u16,
    pub section_size: u32,
    pub vertex_offset: u32,
    pub index_offset: u32,
    pub vertex_format_id: Option<u16>,
    pub vertex_format_name: Option<&'static str>,
    pub vertex_count: usize,
    pub index_count: usize,
    pub bounds_min: [f64; 3],
    pub bounds_max: [f64; 3],
    pub textures: Option<Vec<Texture>>,
    pub string_params: Option<Vec<(i32, String)>>,
    pub float_params: Option<Vec<(i32, f64)>>,
    pub int_params: Option<Vec<(i32, i32)>>,
    pub vec4_params: Option<Vec<(i32, [f64; 4])>>,
    pub alpha_mode: Option<AlphaMode>,
    pub uv_ranges: Option<Vec<UvRange>>,
    /// Vertex/channel pairs whose UV is not finite, which `uv_ranges` leaves out.
    pub non_finite_uvs: usize,
    pub common: Span,
    pub material: Span,
    pub vertices: Span,
    pub indices: Span,
    pub padding: Span,
}

impl Part {
    pub fn complete(&self) -> bool {
        self.unsupported_reason.is_none()
    }

    pub fn material_type_name(&self) -> &'static str {
        material_name(self.material_type_id).unwrap_or("unknown")
    }

    /// The bytes the part takes in the file. A tree billboard's vertices run past its section.
    pub fn extent(&self) -> usize {
        let vertices_end = self.vertices.offset + self.vertices.length - self.common.offset;
        vertices_end.max(self.section_size as usize)
    }
}

#[derive(Debug, Clone)]
pub struct Lod {
    pub lod_index: usize,
    pub mesh_count: u32,
    pub total_vertex_bytes: u32,
    pub total_index_bytes: u32,
    pub first_mesh_offset: u32,
    pub distance: f64,
    /// Versions 7 and 8 only, as is `quality_level`.
    pub authored_lod_index: Option<u32>,
    pub quality_level: Option<u8>,
    pub header: Span,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub version: u8,
    pub skeleton_name: String,
    pub lods: Vec<Lod>,
    /// Bytes between the LOD mesh ranges.
    pub interstitial: Vec<Span>,
    pub trailing: Span,
    pub validation_complete: bool,
    pub header: Span,
    pub lod_headers: Span,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ParseOptions {
    /// Do not decode UV coordinates, geometry values, indices or material parameters.
    pub texture_slots_only: bool,
}

pub(super) struct CommonHeader {
    pub material_type_id: u16,
    pub render_flags: u16,
    pub section_size: u32,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    pub index_offset: u32,
    pub index_count: u32,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// `readCommonPartHeader`: `common` is the 80 bytes at `part_offset`.
pub(super) fn common_header(common: &[u8], part_offset: u64) -> Result<CommonHeader> {
    let label = "common part header";
    let at = |offset| u32_at(common, offset, label);
    let header = (
        u16_at(common, 0, label)?,
        u16_at(common, 2, label)?,
        at(4)?,
        at(8)?,
        at(12)?,
        at(16)?,
        at(20)?,
    );
    let (material_type_id, render_flags, section_size, vertex_offset) =
        (header.0, header.1, header.2, header.3);
    if (section_size as usize) < COMMON_HEADER_SIZE {
        return malformed(
            "Mesh section is shorter than its common header",
            details([
                ("partOffset", part_offset),
                ("sectionSize", u64::from(section_size)),
            ]),
        );
    }
    let bounds = |offset: usize| float_at(common, offset, "bounding box");
    Ok(CommonHeader {
        material_type_id,
        render_flags,
        section_size,
        vertex_offset,
        vertex_count: header.4,
        index_offset: header.5,
        index_count: header.6,
        min: [bounds(24)?, bounds(28)?, bounds(32)?],
        max: [bounds(36)?, bounds(40)?, bounds(44)?],
    })
}

impl CommonHeader {
    /// A tree billboard stores its indices first, and its vertices right after them.
    fn indices_first(&self) -> bool {
        self.material_type_id == BILLBOARD_MATERIAL
            && self.index_offset as usize >= COMMON_HEADER_SIZE
            && u64::from(self.index_offset) + u64::from(self.index_count) * 2
                == u64::from(self.vertex_offset)
    }

    /// Where the material ends, from the start of the part.
    pub(super) fn material_end(&self) -> u32 {
        match self.indices_first() {
            true => self.index_offset,
            false => self.vertex_offset,
        }
    }
}

pub(super) struct PartGeometry {
    pub material: Option<Material>,
    pub unsupported_reason: Option<String>,
    pub layout: Option<&'static VertexLayout>,
    pub stride: Option<usize>,
    pub vertex_bytes: usize,
    pub index_bytes: usize,
    /// The bytes the part takes in the file.
    pub extent: u64,
}

/// `readPartMaterialAndValidateGeometry`.
pub(super) fn material_and_geometry(
    span: &material::Span,
    part_offset: u64,
    header: &CommonHeader,
    (lod_index, part_index): (usize, usize),
    version: u8,
    slots_only: bool,
) -> Result<PartGeometry> {
    let vertex_offset = u64::from(header.vertex_offset);
    let index_offset = u64::from(header.index_offset);
    let section_size = u64::from(header.section_size);
    if vertex_offset < COMMON_HEADER_SIZE as u64 || vertex_offset > section_size {
        return malformed(
            "Vertex offset is outside the mesh section",
            details([
                ("partOffset", part_offset),
                ("vertexOffset", vertex_offset),
                ("sectionSize", section_size),
            ]),
        );
    }
    let mut unsupported_reason = None;
    let material = match read_material(span, header.material_type_id, slots_only) {
        Ok(material) => Some(material),
        Err(error) if error.unsupported => {
            unsupported_reason = Some(error.message);
            None
        }
        Err(error) => return Err(error),
    };
    if let Some(material) = material.as_ref().filter(|m| m.end > span.limit) {
        return malformed(
            "Material records overlap the vertex buffer",
            details([
                ("materialEnd", material.end as u64),
                ("vertexStart", span.limit as u64),
            ]),
        );
    }
    let layout = material
        .as_ref()
        .and_then(|m| part_layout(header.material_type_id, m.vertex_format_id));
    if let (Some(material), None) = (&material, layout) {
        unsupported_reason = Some(format!(
            "Unsupported RMV2 vertex format {}",
            material.vertex_format_id
        ));
    }
    let stride = layout.map(|layout| layout.stride(version));
    let known_bytes = stride.map(|stride| u64::from(header.vertex_count) * stride as u64);
    // Only a billboard with a known stride may keep its vertices after its indices.
    let billboard_bytes = known_bytes.filter(|_| header.indices_first());
    if billboard_bytes.is_none() && (index_offset < vertex_offset || index_offset > section_size) {
        return malformed(
            "Index offset is outside the mesh section",
            details([
                ("partOffset", part_offset),
                ("vertexOffset", vertex_offset),
                ("indexOffset", index_offset),
                ("sectionSize", section_size),
            ]),
        );
    }
    if billboard_bytes.is_none()
        && known_bytes.is_some_and(|bytes| vertex_offset + bytes != index_offset)
    {
        return malformed(
            "Vertex and index offsets do not match the registered vertex stride",
            details([
                ("partOffset", part_offset),
                ("vertexOffset", vertex_offset),
                ("vertexCount", u64::from(header.vertex_count)),
                ("stride", stride.unwrap_or_default() as u64),
                ("indexOffset", index_offset),
            ]),
        );
    }
    let index_count = u64::from(header.index_count);
    if !index_count.is_multiple_of(3) {
        return malformed(
            "Index count is not a complete triangle list",
            details([
                ("lodIndex", lod_index as u64),
                ("partIndex", part_index as u64),
                ("indexCount", index_count),
            ]),
        );
    }
    if index_offset + index_count * 2 > section_size {
        return malformed(
            "Index buffer is outside the mesh section",
            details([
                ("partOffset", part_offset),
                ("indexOffset", index_offset),
                ("indexCount", index_count),
                ("sectionSize", section_size),
            ]),
        );
    }
    Ok(PartGeometry {
        material,
        unsupported_reason,
        layout,
        stride,
        vertex_bytes: billboard_bytes.unwrap_or_else(|| index_offset - vertex_offset) as usize,
        index_bytes: (index_count * 2) as usize,
        extent: billboard_bytes.map_or(section_size, |bytes| {
            section_size.max(vertex_offset + bytes)
        }),
    })
}

fn parse_part(
    bytes: &[u8],
    offset: usize,
    lod_index: usize,
    part_index: usize,
    version: u8,
    slots_only: bool,
) -> Result<Part> {
    let common = slice(bytes, offset, COMMON_HEADER_SIZE, "common part header")?;
    let header = common_header(common, offset as u64)?;
    let section_size = header.section_size as usize;
    range_bounds(
        offset as u64,
        section_size as u64,
        bytes.len() as u64,
        "mesh section",
    )?;
    let material_start = offset + COMMON_HEADER_SIZE;
    let span = material::Span {
        bytes,
        offset: material_start,
        limit: offset + header.material_end() as usize,
    };
    let geometry = material_and_geometry(
        &span,
        offset as u64,
        &header,
        (lod_index, part_index),
        version,
        slots_only,
    )?;
    range_bounds(
        offset as u64,
        geometry.extent,
        bytes.len() as u64,
        "mesh section",
    )?;
    let extent = geometry.extent as usize;
    let vertex_offset = header.vertex_offset as usize;
    let index_offset = header.index_offset as usize;
    let vertices = Span {
        offset: offset + vertex_offset,
        length: geometry.vertex_bytes,
    };
    let indices = Span {
        offset: offset + index_offset,
        length: geometry.index_bytes,
    };
    let vertex_count = header.vertex_count as usize;
    let index_count = header.index_count as usize;
    let mut uv_ranges = None;
    let mut non_finite_uvs = 0;
    if !slots_only {
        if let (Some(layout), Some(stride)) = (geometry.layout, geometry.stride) {
            let (ranges, non_finite) =
                scan_geometry(bytes, vertices.offset, layout, stride, vertex_count)?;
            uv_ranges = Some(ranges);
            non_finite_uvs = non_finite;
        }
        for index in 0..index_count {
            let value = usize::from(u16_at(bytes, indices.offset + index * 2, "index buffer")?);
            if value >= vertex_count {
                return malformed(
                    "Index buffer references a vertex outside the part",
                    details([
                        ("lodIndex", lod_index as u64),
                        ("partIndex", part_index as u64),
                        ("index", index as u64),
                        ("value", value as u64),
                        ("vertexCount", vertex_count as u64),
                    ]),
                );
            }
        }
    }
    // After whichever of the two buffers is stored last, so that it never overlaps either.
    let data_end = (vertices.offset + vertices.length).max(indices.offset + indices.length);
    let material_length = header.material_end() as usize - COMMON_HEADER_SIZE;
    let format_name = geometry.layout.map(|layout| layout.name);
    let (name, format_id, textures, params) = match geometry.material {
        Some(m) => (
            Some(m.name),
            Some(m.vertex_format_id),
            Some(m.textures),
            m.params,
        ),
        None => (None, None, None, None),
    };
    let (string_params, float_params, int_params, vec4_params, alpha_mode) = match params {
        Some(p) => (
            Some(p.strings),
            Some(p.floats),
            Some(p.ints),
            Some(p.vec4s),
            Some(p.alpha),
        ),
        None => (None, None, None, None, None),
    };
    Ok(Part {
        lod_index,
        part_index,
        name,
        material_type_id: header.material_type_id,
        unsupported_reason: geometry.unsupported_reason,
        render_flags: header.render_flags,
        section_size: header.section_size,
        vertex_offset: header.vertex_offset,
        index_offset: header.index_offset,
        vertex_format_id: format_id,
        vertex_format_name: format_name,
        vertex_count,
        index_count,
        bounds_min: header.min,
        bounds_max: header.max,
        textures,
        string_params,
        float_params,
        int_params,
        vec4_params,
        alpha_mode,
        uv_ranges,
        non_finite_uvs,
        common: Span {
            offset,
            length: COMMON_HEADER_SIZE,
        },
        material: Span {
            offset: material_start,
            length: material_length,
        },
        vertices,
        indices,
        padding: Span {
            offset: data_end,
            length: offset + extent - data_end,
        },
    })
}

/// The version and LOD count of a file header of [`FILE_HEADER_SIZE`] bytes.
pub(super) fn version_and_lod_count(header: &[u8]) -> Result<(u8, usize)> {
    let version = u32_at(header, 4, "RMV2 file header")?;
    if !(6..=8).contains(&version) {
        return unsupported(
            format!("Unsupported RMV2 version {version}"),
            details([("version", u64::from(version))]),
        );
    }
    let count = u32_at(header, 8, "RMV2 file header")?;
    if count > MAX_LOD_COUNT {
        return malformed(
            "LOD count exceeds the safe limit",
            details([
                ("lodCount", u64::from(count)),
                ("maximum", u64::from(MAX_LOD_COUNT)),
            ]),
        );
    }
    Ok((version as u8, count as usize))
}

pub(super) fn check_signature(bytes: &[u8]) -> Result<()> {
    let found = signature(bytes);
    if found != "RMV2" {
        return malformed(
            "Invalid RMV2 file signature",
            obj([("signature", Json::Str(found))]),
        );
    }
    Ok(())
}

pub(super) fn lod_header_size(version: u8) -> usize {
    if version == 6 {
        20
    } else {
        28
    }
}

/// The LOD headers, without their parts. `headers` holds them all; `base` is its offset in the file.
pub(super) fn lod_headers(headers: &[u8], version: u8, count: usize) -> Result<Vec<Lod>> {
    let size = lod_header_size(version);
    let mut lods = Vec::with_capacity(count);
    let mut total_parts = 0u64;
    for lod_index in 0..count {
        let offset = lod_index * size;
        let at = |field| u32_at(headers, offset + field, "LOD headers");
        let (mesh_count, total_vertex_bytes, total_index_bytes, first_mesh_offset) =
            (at(0)?, at(4)?, at(8)?, at(12)?);
        let distance = f32::from_bits(at(16)?);
        let distance = finite(
            f64::from(distance),
            (FILE_HEADER_SIZE + offset + 16) as u64,
            "LOD distance",
        )?;
        let (authored_lod_index, quality_level) = match version {
            6 => (None, None),
            _ => (
                Some(at(20)?),
                Some(slice(headers, offset + 24, 1, "LOD headers")?[0]),
            ),
        };
        total_parts += u64::from(mesh_count);
        if total_parts > MAX_PART_COUNT {
            return malformed(
                "RMV2 mesh count exceeds the safe limit",
                details([("totalParts", total_parts), ("maximum", MAX_PART_COUNT)]),
            );
        }
        lods.push(Lod {
            lod_index,
            mesh_count,
            total_vertex_bytes,
            total_index_bytes,
            first_mesh_offset,
            distance,
            authored_lod_index,
            quality_level,
            header: Span {
                offset: FILE_HEADER_SIZE + offset,
                length: size,
            },
            parts: Vec::new(),
        });
    }
    Ok(lods)
}

/// Checks a LOD without meshes, and returns whether it has any.
pub(super) fn check_lod(lod: &Lod, headers_end: u64) -> Result<bool> {
    let index = lod.lod_index as u64;
    if lod.mesh_count == 0 {
        if lod.total_vertex_bytes != 0 || lod.total_index_bytes != 0 {
            return malformed(
                "Empty LOD has nonzero geometry byte totals",
                details([
                    ("lodIndex", index),
                    ("totalVertexBytes", u64::from(lod.total_vertex_bytes)),
                    ("totalIndexBytes", u64::from(lod.total_index_bytes)),
                ]),
            );
        }
        return Ok(false);
    }
    if u64::from(lod.first_mesh_offset) < headers_end {
        return malformed(
            "LOD mesh data overlaps the RMV2 headers",
            details([
                ("lodIndex", index),
                ("firstMeshOffset", u64::from(lod.first_mesh_offset)),
                ("headersEnd", headers_end),
            ]),
        );
    }
    Ok(true)
}

/// The geometry of a LOD's meshes, added up.
#[derive(Default)]
pub(super) struct Totals {
    vertex_bytes: u64,
    index_bytes: u64,
    vertex_count: u64,
    index_count: u64,
    other_materials: bool,
}

impl Totals {
    pub(super) fn add(
        &mut self,
        material_type_id: u16,
        (vertex_bytes, index_bytes): (usize, usize),
        (vertex_count, index_count): (u64, u64),
    ) {
        self.vertex_bytes += vertex_bytes as u64;
        self.index_bytes += index_bytes as u64;
        self.vertex_count += vertex_count;
        self.index_count += index_count;
        self.other_materials |= material_type_id != BILLBOARD_MATERIAL;
    }
}

/// Checks the byte totals of a LOD's meshes against its header. A LOD of tree billboards may hold counts instead.
pub(super) fn check_lod_totals(lod: &Lod, totals: &Totals) -> Result<()> {
    let counted = (
        u64::from(lod.total_vertex_bytes),
        u64::from(lod.total_index_bytes),
    );
    if !totals.other_materials && counted == (totals.vertex_count, totals.index_count) {
        return Ok(());
    }
    let (vertex_bytes, index_bytes) = (totals.vertex_bytes, totals.index_bytes);
    let mismatch = |what: &str, header: u32, actual: u64| {
        malformed(
            format!("LOD {what} byte total does not match its mesh records"),
            details([
                ("lodIndex", lod.lod_index as u64),
                ("header", u64::from(header)),
                ("actual", actual),
            ]),
        )
    };
    if vertex_bytes != u64::from(lod.total_vertex_bytes) {
        return mismatch("vertex", lod.total_vertex_bytes, vertex_bytes);
    }
    if index_bytes != u64::from(lod.total_index_bytes) {
        return mismatch("index", lod.total_index_bytes, index_bytes);
    }
    Ok(())
}

/// Sorts the LOD mesh ranges by start, rejects overlaps and returns the gaps between them and the end of the last one.
pub(super) fn check_ranges(
    ranges: &mut [(u64, u64)],
    headers_end: u64,
) -> Result<(Vec<(u64, u64)>, u64)> {
    ranges.sort_by_key(|range| range.0);
    let mut gaps = Vec::new();
    let mut previous = headers_end;
    for &(start, end) in ranges.iter() {
        if start < previous {
            let range = obj([
                ("start", Json::Num(start as f64)),
                ("end", Json::Num(end as f64)),
            ]);
            return malformed(
                "LOD mesh ranges overlap",
                obj([
                    ("range", range),
                    ("previousEnd", Json::Num(previous as f64)),
                ]),
            );
        }
        if start > previous {
            gaps.push((previous, start - previous));
        }
        previous = end;
    }
    Ok((gaps, previous))
}

/// `parseRmv2`.
pub fn parse_rmv2(bytes: &[u8], options: ParseOptions) -> Result<Model> {
    check_signature(bytes)?;
    let header = slice(bytes, 0, FILE_HEADER_SIZE, "RMV2 file header")?;
    let (version, lod_count) = version_and_lod_count(header)?;
    let lod_bytes = lod_count * lod_header_size(version);
    let headers = slice(bytes, FILE_HEADER_SIZE, lod_bytes, "LOD headers")?;
    let headers_end = FILE_HEADER_SIZE + lod_bytes;
    let mut lods = lod_headers(headers, version, lod_count)?;

    let mut ranges = Vec::new();
    // LODs may name the same bytes. Once the sections add up to more than the file, the model is sure to be refused
    // for overlapping ranges, so later parts are only checked, not kept: memory stays bounded by the file's size.
    let mut section_bytes = 0u64;
    for lod in &mut lods {
        if !check_lod(lod, headers_end as u64)? {
            continue;
        }
        let first = lod.first_mesh_offset as usize;
        slice(bytes, first, COMMON_HEADER_SIZE, "first mesh header")?;
        let mut cursor = first;
        let mut totals = Totals::default();
        for part_index in 0..lod.mesh_count as usize {
            let part = parse_part(
                bytes,
                cursor,
                lod.lod_index,
                part_index,
                version,
                options.texture_slots_only,
            )?;
            cursor += part.extent();
            section_bytes += part.extent() as u64;
            totals.add(
                part.material_type_id,
                (part.vertices.length, part.indices.length),
                (part.vertex_count as u64, part.index_count as u64),
            );
            if section_bytes <= bytes.len() as u64 {
                lod.parts.push(part);
            }
        }
        check_lod_totals(lod, &totals)?;
        ranges.push((first as u64, cursor as u64));
    }

    let (gaps, end) = check_ranges(&mut ranges, headers_end as u64)?;
    let skeleton_name = fixed_string(bytes, 12, 128, "skeleton name")?;
    let validation_complete = lods.iter().all(|lod| lod.parts.iter().all(Part::complete));
    let end = end as usize;
    Ok(Model {
        version,
        skeleton_name,
        lods,
        interstitial: gaps
            .into_iter()
            .map(|(offset, length)| Span {
                offset: offset as usize,
                length: length as usize,
            })
            .collect(),
        trailing: Span {
            offset: end,
            length: bytes.len() - end,
        },
        validation_complete,
        header: Span {
            offset: 0,
            length: FILE_HEADER_SIZE,
        },
        lod_headers: Span {
            offset: FILE_HEADER_SIZE,
            length: lod_bytes,
        },
    })
}
