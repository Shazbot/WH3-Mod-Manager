//! Models built in memory, for the tests here and in `whmm-automation`.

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
