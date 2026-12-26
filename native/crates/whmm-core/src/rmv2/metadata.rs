//! `parseRmv2TextureMetadata`: the texture slots of a model, reading only what names them. Geometry, index buffers and
//! section padding are skipped using validated lengths.
use super::material::{
    self, material_layout, weighted_header, MaterialLayout, Texture, BLEND_MATERIAL,
    SHORT_BLEND_SIZE, WEIGHTED_FIXED_SIZE,
};
use super::model::{
    check_lod, check_lod_totals, check_ranges, check_signature, common_header, lod_header_size,
    lod_headers, material_and_geometry, version_and_lod_count, Totals, COMMON_HEADER_SIZE,
    FILE_HEADER_SIZE,
};
use super::read::{details, fixed_string, malformed, range_bounds, slice, unsupported};
use super::Rmv2Error;
use crate::json::{obj, Json, JsonObject};

const MAX_BLOCK_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const FAST_PATH_BYTES: usize = 64 * 1024;
const MAX_STRING_RECORDS: usize = 4096;

/// A logical, uncompressed payload with random access.
pub trait RangeSource {
    type Error;
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The `length` bytes at `offset`, which the caller has checked to lie within the payload.
    fn read(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, Self::Error>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetadataError<E> {
    Model(Rmv2Error),
    Source(E),
}

impl<E> From<Rmv2Error> for MetadataError<E> {
    fn from(error: Rmv2Error) -> Self {
        MetadataError::Model(error)
    }
}

/// Lower limits for tests or constrained callers; values above the hard caps are clamped to them.
#[derive(Debug, Clone, Copy)]
pub struct MetadataLimits {
    pub block_bytes: u64,
    pub total_bytes: u64,
}

impl Default for MetadataLimits {
    fn default() -> Self {
        Self {
            block_bytes: MAX_BLOCK_BYTES,
            total_bytes: MAX_TOTAL_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetadataPart {
    pub lod_index: usize,
    pub part_index: usize,
    pub unsupported_reason: Option<String>,
    pub material_type_id: u16,
    pub textures: Option<Vec<Texture>>,
}

impl MetadataPart {
    pub fn complete(&self) -> bool {
        self.unsupported_reason.is_none()
    }

    pub fn material_type_name(&self) -> &'static str {
        super::material_name(self.material_type_id).unwrap_or("unknown")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetadataFile {
    pub version: u8,
    pub skeleton_name: String,
    /// The parts of each LOD, by LOD index.
    pub lods: Vec<Vec<MetadataPart>>,
    pub validation_complete: bool,
    pub metadata_bytes_read: u64,
}

struct Reader<'a, S: RangeSource> {
    source: &'a mut S,
    limits: MetadataLimits,
    total: u64,
    /// The bytes read for the current part.
    block: Option<u64>,
}

impl<S: RangeSource> Reader<'_, S> {
    fn read(
        &mut self,
        offset: u64,
        length: usize,
        label: &str,
    ) -> Result<Vec<u8>, MetadataError<S::Error>> {
        range_bounds(offset, length as u64, self.source.len(), label)?;
        let total = self.total + length as u64;
        let block = self.block.map(|block| block + length as u64);
        if total > self.limits.total_bytes {
            return Ok(unsupported(
                "RMV2 texture metadata exceeds its cumulative read budget",
                details([
                    ("requestedBytes", total),
                    ("maximumBytes", self.limits.total_bytes),
                ]),
            )?);
        }
        if let Some(block) = block.filter(|b| *b > self.limits.block_bytes) {
            return Ok(unsupported(
                "RMV2 part metadata exceeds its per-block read budget",
                details([
                    ("partBytes", block),
                    ("maximumBytes", self.limits.block_bytes),
                ]),
            )?);
        }
        let bytes = self
            .source
            .read(offset, length)
            .map_err(MetadataError::Source)?;
        if bytes.len() != length {
            return Ok(malformed(
                format!("Short read for {label}"),
                details([
                    ("offset", offset),
                    ("requestedBytes", length as u64),
                    ("actualBytes", bytes.len() as u64),
                ]),
            )?);
        }
        self.total = total;
        self.block = block;
        Ok(bytes)
    }

    /// `readRangeMaterialBytes`: the material records, without any padding after them.
    fn material(
        &mut self,
        part_offset: u64,
        available: usize,
        type_id: u16,
    ) -> Result<Vec<u8>, MetadataError<S::Error>> {
        let start = part_offset + COMMON_HEADER_SIZE as u64;
        let too_small = |what: &str| {
            malformed::<Vec<u8>>(
                format!("{what} exceeds the material span"),
                details([
                    ("partOffset", part_offset),
                    ("availableLength", available as u64),
                ]),
            )
        };
        match material_layout(type_id) {
            Some(MaterialLayout::CustomTerrain) if available < 256 => {
                return Ok(too_small("custom terrain material")?)
            }
            Some(MaterialLayout::CustomTerrain) => {
                return self.read(start, 256, "custom terrain material")
            }
            Some(MaterialLayout::TerrainTiles) if available < 88 => {
                return Ok(too_small("terrain tile material")?)
            }
            Some(MaterialLayout::TerrainTiles) => {
                return self.read(start, 88, "terrain tile material")
            }
            // Refused by `read_material` without looking at its bytes.
            Some(MaterialLayout::Weighted)
                if type_id == BLEND_MATERIAL && available == SHORT_BLEND_SIZE =>
            {
                return Ok(Vec::new())
            }
            Some(MaterialLayout::Weighted) => {}
            None => return Ok(Vec::new()),
        }
        let fixed = WEIGHTED_FIXED_SIZE;
        if available < fixed {
            return Ok(too_small("weighted material header")?);
        }
        // Typical materials fit in a small span; one bounded read avoids many tiny ones. Unusually large spans are
        // read record by record, skipping padding.
        if available <= FAST_PATH_BYTES {
            return self.read(start, available, "weighted material span");
        }
        let mut chunks = self.read(start, fixed, "weighted material header")?;
        let span = material::Span {
            bytes: &chunks,
            offset: 0,
            limit: available,
        };
        let (_, _, counts) = weighted_header(&span)?;
        let records = counts.attachments as u64 * 84 + counts.textures as u64 * 260;
        let numeric = counts.floats as u64 * 8 + counts.ints as u64 * 8 + counts.vec4s as u64 * 20;
        let minimum = fixed as u64 + records + counts.strings as u64 * 6 + numeric;
        if minimum > available as u64 {
            return Ok(malformed(
                "Material records exceed the material span",
                details([
                    ("partOffset", part_offset),
                    ("minimumLength", minimum),
                    ("availableLength", available as u64),
                ]),
            )?);
        }
        let mut cursor = fixed;
        if records > 0 {
            chunks.extend(self.read(
                start + cursor as u64,
                records as usize,
                "material records",
            )?);
            cursor += records as usize;
        }
        if counts.strings > MAX_STRING_RECORDS {
            return Ok(unsupported(
                "RMV2 material has too many progressive string records",
                details([
                    ("count", counts.strings as u64),
                    ("maximum", MAX_STRING_RECORDS as u64),
                ]),
            )?);
        }
        for _ in 0..counts.strings {
            range_bounds(
                cursor as u64,
                6,
                available as u64,
                "string parameter header",
            )?;
            let header = self.read(start + cursor as u64, 6, "string parameter header")?;
            let length = i16::from_le_bytes([header[4], header[5]]);
            if length < 0 {
                let mut object = JsonObject::new();
                object.insert("offset", Json::Num((cursor + 4) as f64));
                object.insert("length", Json::Num(f64::from(length)));
                return Ok(malformed(
                    "String parameter has a negative byte length",
                    Json::Obj(object),
                )?);
            }
            let length = length as usize;
            let end = cursor + 6 + length;
            if end > available {
                return Ok(malformed(
                    "String parameter value exceeds the material span",
                    details([("offset", (cursor + 6) as u64), ("length", length as u64)]),
                )?);
            }
            chunks.extend(header);
            if length > 0 {
                chunks.extend(self.read(
                    start + (cursor + 6) as u64,
                    length,
                    "string parameter value",
                )?);
            }
            cursor = end;
        }
        if numeric > 0 {
            range_bounds(
                cursor as u64,
                numeric,
                available as u64,
                "numeric material parameters",
            )?;
            chunks.extend(self.read(
                start + cursor as u64,
                numeric as usize,
                "numeric material parameters",
            )?);
        }
        Ok(chunks)
    }
}

/// `parseRmv2TextureMetadata`.
pub fn parse_rmv2_texture_metadata<S: RangeSource>(
    source: &mut S,
    limits: MetadataLimits,
) -> Result<MetadataFile, MetadataError<S::Error>> {
    let length = source.len();
    let mut reader = Reader {
        source,
        limits: MetadataLimits {
            block_bytes: limits.block_bytes.min(MAX_BLOCK_BYTES),
            total_bytes: limits.total_bytes.min(MAX_TOTAL_BYTES),
        },
        total: 0,
        block: None,
    };
    if length < 4 {
        return Ok(malformed(
            "Invalid RMV2 file signature",
            obj([("payloadLength", Json::Num(length as f64))]),
        )?);
    }
    let file_header = reader.read(0, FILE_HEADER_SIZE, "RMV2 file header")?;
    check_signature(&file_header)?;
    let (version, lod_count) = version_and_lod_count(&file_header)?;
    let lod_bytes = lod_count * lod_header_size(version);
    let headers_end = (FILE_HEADER_SIZE + lod_bytes) as u64;
    let headers = reader.read(FILE_HEADER_SIZE as u64, lod_bytes, "LOD headers")?;
    let lods = lod_headers(&headers, version, lod_count)?;

    let mut ranges = Vec::new();
    let mut parts: Vec<Vec<MetadataPart>> = lods.iter().map(|_| Vec::new()).collect();
    let mut section_bytes = 0u64;
    for lod in &lods {
        if !check_lod(lod, headers_end)? {
            continue;
        }
        let first = u64::from(lod.first_mesh_offset);
        let mut cursor = first;
        let mut totals = Totals::default();
        for part_index in 0..lod.mesh_count as usize {
            reader.block = Some(0);
            let common = reader.read(cursor, COMMON_HEADER_SIZE, "common part header")?;
            let header = common_header(&common, cursor)?;
            let end = cursor + u64::from(header.section_size);
            if end > length {
                return Ok(malformed(
                    "Mesh section is outside the RMV2 payload",
                    details([
                        ("offset", cursor),
                        ("length", u64::from(header.section_size)),
                        ("payloadLength", length),
                    ]),
                )?);
            }
            if (header.vertex_offset as usize) < COMMON_HEADER_SIZE
                || header.vertex_offset > header.section_size
            {
                return Ok(malformed(
                    "Vertex offset is outside the mesh section",
                    details([
                        ("partOffset", cursor),
                        ("vertexOffset", u64::from(header.vertex_offset)),
                        ("sectionSize", u64::from(header.section_size)),
                    ]),
                )?);
            }
            let available = header.material_end() as usize - COMMON_HEADER_SIZE;
            let bytes = reader.material(cursor, available, header.material_type_id)?;
            let span = material::Span {
                bytes: &bytes,
                offset: 0,
                limit: available,
            };
            let geometry = material_and_geometry(
                &span,
                cursor,
                &header,
                (lod.lod_index, part_index),
                version,
                true,
            )?;
            if geometry.extent > length - cursor {
                return Ok(malformed(
                    "Mesh section is outside the RMV2 payload",
                    details([
                        ("offset", cursor),
                        ("length", geometry.extent),
                        ("payloadLength", length),
                    ]),
                )?);
            }
            section_bytes += geometry.extent;
            // As in `parse_rmv2`: a model this long is refused below, so its parts need not be kept.
            if section_bytes <= length {
                parts[lod.lod_index].push(MetadataPart {
                    lod_index: lod.lod_index,
                    part_index,
                    unsupported_reason: geometry.unsupported_reason,
                    material_type_id: header.material_type_id,
                    textures: geometry.material.map(|m| m.textures),
                });
            }
            totals.add(
                header.material_type_id,
                (geometry.vertex_bytes, geometry.index_bytes),
                (
                    u64::from(header.vertex_count),
                    u64::from(header.index_count),
                ),
            );
            cursor += geometry.extent;
        }
        check_lod_totals(lod, &totals)?;
        ranges.push((first, cursor));
    }
    reader.block = None;
    check_ranges(&mut ranges, headers_end)?;
    let skeleton_name = fixed_string(
        slice(&file_header, 0, FILE_HEADER_SIZE, "RMV2 file header")?,
        12,
        128,
        "skeleton name",
    )?;
    let validation_complete = parts.iter().flatten().all(MetadataPart::complete);
    Ok(MetadataFile {
        version,
        skeleton_name,
        lods: parts,
        validation_complete,
        metadata_bytes_read: reader.total,
    })
}
