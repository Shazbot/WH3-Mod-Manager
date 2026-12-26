//! Models built in memory, for the tests here and in `whmm-automation`.
#![allow(dead_code)]

/// One weighted part with format 3 vertices (version 8 stride).
#[derive(Clone, Default)]
pub struct TestPart {
    pub textures: Vec<(i32, String)>,
    pub attachments: usize,
    pub alpha: Vec<i32>,
    /// Bytes between the material records and the vertices, and after the indices.
    pub material_padding: usize,
    pub section_padding: usize,
    pub vertices: usize,
}

impl TestPart {
    pub fn new() -> Self {
        TestPart {
            textures: vec![(0, "diffuse.dds".into()), (12, "gloss.dds".into())],
            vertices: 3,
            ..TestPart::default()
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let mut material = vec![0u8; 860];
        material[0..2].copy_from_slice(&3u16.to_le_bytes());
        material[2..6].copy_from_slice(b"body");
        let put = |material: &mut Vec<u8>, at: usize, value: usize| {
            material[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        };
        put(&mut material, 712, self.attachments);
        put(&mut material, 716, self.textures.len());
        put(&mut material, 728, self.alpha.len());
        material.extend((0..self.attachments).flat_map(|i| {
            let mut record = vec![0u8; 84];
            record[0] = b'a' + (i % 20) as u8;
            record
        }));
        for (id, path) in &self.textures {
            let mut record = vec![0u8; 260];
            record[..4].copy_from_slice(&id.to_le_bytes());
            record[4..4 + path.len()].copy_from_slice(path.as_bytes());
            material.extend(record);
        }
        for value in &self.alpha {
            material.extend(0i32.to_le_bytes());
            material.extend(value.to_le_bytes());
        }
        material.extend(std::iter::repeat_n(0xAB, self.material_padding));

        let vertex_offset = 80 + material.len();
        let index_offset = vertex_offset + self.vertices * 32;
        let size = index_offset + 6 + self.section_padding;
        let mut common = vec![0u8; 80];
        common[0..2].copy_from_slice(&65u16.to_le_bytes());
        for (at, value) in [
            (4, size),
            (8, vertex_offset),
            (12, self.vertices),
            (16, index_offset),
            (20, 3),
        ] {
            common[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
        common.extend(material);
        common.extend((0..self.vertices * 32).map(|i| (i % 7) as u8));
        common.extend([0; 6]);
        common.extend(std::iter::repeat_n(0xCD, self.section_padding));
        common
    }
}

/// A version 8 model. `lods` holds each LOD's parts, `order` the order their meshes are stored in, with `gap` bytes
/// before each and `trailing` after the last. A LOD without parts points at `empty_offset` (`None`: the file's end).
pub fn model(
    lods: &[Vec<TestPart>],
    order: &[usize],
    gap: usize,
    trailing: &[u8],
    empty_offset: Option<usize>,
) -> Vec<u8> {
    let headers = 140 + lods.len() * 28;
    let mut bytes = vec![0u8; headers];
    bytes[..4].copy_from_slice(b"RMV2");
    bytes[4..8].copy_from_slice(&8u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&(lods.len() as u32).to_le_bytes());
    let mut offsets = vec![0; lods.len()];
    for &lod in order {
        bytes.extend(std::iter::repeat_n(0xEE, gap));
        offsets[lod] = bytes.len();
        for part in &lods[lod] {
            bytes.extend(part.build());
        }
    }
    bytes.extend_from_slice(trailing);
    for (index, parts) in lods.iter().enumerate() {
        let at = 140 + index * 28;
        let offset = match parts.is_empty() {
            true => empty_offset.unwrap_or(bytes.len()),
            false => offsets[index],
        };
        let vertex_bytes: usize = parts.iter().map(|p| p.vertices * 32).sum();
        for (field, value) in [
            (0, parts.len()),
            (4, vertex_bytes),
            (8, parts.len() * 6),
            (12, offset),
        ] {
            bytes[at + field..at + field + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
    }
    bytes
}

/// A part from its pieces: vertices before indices, as every material but the tree billboard has them.
pub fn raw_part(
    type_id: u16,
    material: &[u8],
    vertices: &[u8],
    count: usize,
    indices: &[u16],
) -> Vec<u8> {
    let vertex_offset = 80 + material.len();
    let index_offset = vertex_offset + vertices.len();
    let size = index_offset + indices.len() * 2;
    let mut part = common(
        type_id,
        [size, vertex_offset, count, index_offset, indices.len()],
    );
    part.extend_from_slice(material);
    part.extend_from_slice(vertices);
    part.extend(indices.iter().flat_map(|i| i.to_le_bytes()));
    part
}

fn common(type_id: u16, fields: [usize; 5]) -> Vec<u8> {
    let mut common = vec![0u8; 80];
    common[0..2].copy_from_slice(&type_id.to_le_bytes());
    for (at, value) in [4, 8, 12, 16, 20].into_iter().zip(fields) {
        common[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
    common
}

pub const BILLBOARD_VERTICES: usize = 4;
pub const BILLBOARD_INDICES: [u16; 6] = [0, 1, 2, 2, 1, 3];

/// A tree billboard part: indices, then 12-byte vertices of which all but the first `below` bytes run past the
/// section. `format` is 7 in real files.
pub fn billboard(below: usize, format: u16) -> Vec<u8> {
    let mut material = vec![0u8; 860];
    material[0..2].copy_from_slice(&format.to_le_bytes());
    material[2..21].copy_from_slice(b"generated_billboard");
    material[716..720].copy_from_slice(&3u32.to_le_bytes());
    for (id, path) in [
        (27i32, "colour.dds"),
        (1, "normal.dds"),
        (29, "material.dds"),
    ] {
        let mut record = vec![0u8; 260];
        record[..4].copy_from_slice(&id.to_le_bytes());
        record[4..4 + path.len()].copy_from_slice(path.as_bytes());
        material.extend(record);
    }
    let index_offset = 80 + material.len();
    let vertex_offset = index_offset + BILLBOARD_INDICES.len() * 2;
    let fields = [
        vertex_offset + below,
        vertex_offset,
        BILLBOARD_VERTICES,
        index_offset,
        BILLBOARD_INDICES.len(),
    ];
    let mut part = common(89, fields);
    part.extend(material);
    part.extend(BILLBOARD_INDICES.iter().flat_map(|i| i.to_le_bytes()));
    for vertex in 0..BILLBOARD_VERTICES {
        // Position (x, 0, 0, 1) and UV (0.5 or 1, 0) as half floats.
        let x = [0u16, 0x3c00][vertex % 2];
        let u = [0x3800u16, 0x3c00][vertex / 2];
        for half in [x, 0, 0, 0x3c00, u, 0] {
            part.extend(half.to_le_bytes());
        }
    }
    part
}

/// A version 8 model of ready-made parts, each LOD with its vertex and index totals.
pub fn raw_model(lods: &[(Vec<Vec<u8>>, usize, usize)]) -> Vec<u8> {
    let mut bytes = vec![0u8; 140 + lods.len() * 28];
    bytes[..4].copy_from_slice(b"RMV2");
    bytes[4..8].copy_from_slice(&8u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&(lods.len() as u32).to_le_bytes());
    for (index, (parts, vertices, indices)) in lods.iter().enumerate() {
        let at = 140 + index * 28;
        let fields = [parts.len(), *vertices, *indices, bytes.len()];
        for (field, value) in [0, 4, 8, 12].into_iter().zip(fields) {
            bytes[at + field..at + field + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
        parts.iter().for_each(|part| bytes.extend_from_slice(part));
    }
    bytes
}

/// A tree of one ordinary LOD and one billboard LOD with count-style totals.
pub fn billboard_model(below: usize) -> Vec<u8> {
    let tree = TestPart::new().build();
    raw_model(&[
        (vec![tree], 96, 6),
        (
            vec![billboard(below, 7)],
            BILLBOARD_VERTICES,
            BILLBOARD_INDICES.len(),
        ),
    ])
}

/// A one-part model with an infinite U on its first vertex and a V that is not a number on its second.
pub fn non_finite_uv_model() -> Vec<u8> {
    let mut bytes = model(&[vec![TestPart::new()]], &[0], 0, &[], None);
    let vertices = 168 + u32::from_le_bytes(bytes[176..180].try_into().unwrap()) as usize;
    bytes[vertices + 16..vertices + 18].copy_from_slice(&0x7c00u16.to_le_bytes());
    bytes[vertices + 32 + 18..vertices + 32 + 20].copy_from_slice(&0x7e00u16.to_le_bytes());
    bytes
}

/// A terrain `weighted_texture_blend` part: an 88-byte material and 8-byte vertices.
pub fn short_material_model(type_id: u16) -> Vec<u8> {
    let mut material = vec![0u8; 88];
    material[..12].copy_from_slice(b"TerrainBase0");
    let part = raw_part(type_id, &material, &[0; 24], 3, &[0, 1, 2]);
    raw_model(&[(vec![part], 24, 6)])
}

/// A custom terrain part: float positions, packed normals whose bytes are not a number as floats, and UVs at 28.
pub fn custom_terrain_model() -> Vec<u8> {
    let mut material = vec![0u8; 256];
    material[..11].copy_from_slice(b"terrain.dds");
    let mut vertices = Vec::new();
    for vertex in 0..3u16 {
        for value in [f32::from(vertex), 0.0, 0.0, 1.0] {
            vertices.extend(value.to_le_bytes());
        }
        vertices.extend([0x55, 0x97, 0xf5, 0xff].repeat(3));
        // U is 0.5, 1 or 2 and V is -0.5.
        for half in [0x3800 + vertex * 0x400, 0xb800, 0, 0] {
            vertices.extend(half.to_le_bytes());
        }
    }
    let part = raw_part(49, &material, &vertices, 3, &[0, 1, 2]);
    raw_model(&[(vec![part], 108, 6)])
}
