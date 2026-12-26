//! Simplified copies of RMV2 rigid models. Port of `build_models.py` and `decimate.c`: every LOD, part, material, bone
//! weight and attachment record is kept, only the vertex and index data shrink. The arithmetic is f32, as in the C
//! code, so the output is the same byte for byte.

/// Why a model is left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Unreadable,
    Version,
    Gaps,
    Trailing,
    Cloth,
    SmallGain,
}

/// Flat leaf cards: thin them out, merging points would collapse them.
const LEAVES: [u16; 2] = [75, 103];
const CLOTH: [u16; 2] = [58, 60];
const SIMPLIFIED: [u16; 8] = [64, 65, 68, 86, 74, 102, 75, 103];
/// The grid of each LOD: coarser further away.
const GRIDS: [usize; 4] = [10, 7, 5, 4];
/// Far-view tree vertices after the last LOD (a fixed table of 12, no offsets).
const TREE_TABLE: usize = 144;

fn u16_at(d: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(offset..offset.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(d: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}

fn put(d: &mut [u8], offset: usize, values: &[u32]) -> Option<()> {
    for (i, value) in values.iter().enumerate() {
        d.get_mut(offset + i * 4..offset + i * 4 + 4)?.copy_from_slice(&value.to_le_bytes());
    }
    Some(())
}

struct Part {
    kind: u16,
    format: u16,
    size: usize,
    vertices: u32,
    indices: u32,
}

struct Lod {
    vertex_length: u32,
    index_length: u32,
    offset: usize,
    end: usize,
    parts: Vec<Part>,
}

struct Model {
    version: u32,
    header_size: usize,
    lods: Vec<Lod>,
}

/// The LOD table and part headers, every part inside the file.
fn parse(d: &[u8]) -> Option<Model> {
    if d.get(..4)? != b"RMV2" {
        return None;
    }
    let (version, count) = (u32_at(d, 4)?, u32_at(d, 8)? as usize);
    let header_size = if version == 6 { 20 } else { 28 };
    if count.checked_mul(header_size)?.checked_add(140)? > d.len() {
        return None;
    }
    let mut lods = Vec::with_capacity(count);
    for i in 0..count {
        let o = 140 + i * header_size;
        let (meshes, vertex_length, index_length, offset) =
            (u32_at(d, o)?, u32_at(d, o + 4)?, u32_at(d, o + 8)?, u32_at(d, o + 12)? as usize);
        let mut parts = Vec::new();
        let mut at = offset;
        for _ in 0..meshes {
            let size = u32_at(d, at.checked_add(4)?)? as usize;
            let part = Part {
                kind: u16_at(d, at)?,
                format: u16_at(d, at.checked_add(80)?)?,
                size,
                vertices: u32_at(d, at + 12)?,
                indices: u32_at(d, at + 20)?,
            };
            at = at.checked_add(size)?;
            if size == 0 || at > d.len() {
                return None;
            }
            parts.push(part);
        }
        lods.push(Lod { vertex_length, index_length, offset, end: at, parts });
    }
    Some(Model { version, header_size, lods })
}

fn stride(format: u16, version: u32) -> Option<usize> {
    let eight = version == 8;
    match format {
        0 => Some(32),
        3 => Some(if eight { 32 } else { 28 }),
        4 => Some(if eight { 36 } else { 32 }),
        6 => Some(60),
        _ => None,
    }
}

fn pow2(exponent: i32) -> f32 {
    f32::from_bits(((127 + exponent) as u32) << 23)
}

fn half(bits: u16) -> f32 {
    let (exponent, fraction) = (i32::from((bits >> 10) & 31), bits & 1023);
    let value = match exponent {
        0 => f32::from(fraction) * pow2(-24),
        31 if fraction != 0 => f32::NAN,
        31 => f32::INFINITY,
        _ => f32::from(fraction + 1024) * pow2(exponent - 25),
    };
    if bits & 0x8000 != 0 {
        -value
    } else {
        value
    }
}

/// A new, smaller vertex and index buffer.
struct Simplified {
    vertices: Vec<u8>,
    indices: Vec<u16>,
}

/// Copies the vertices in the order the indices first use them.
struct Remapper<'a> {
    source: &'a [u8],
    stride: usize,
    remap: Vec<u32>,
    out: Simplified,
    count: u32,
}

impl<'a> Remapper<'a> {
    fn new(source: &'a [u8], stride: usize) -> Self {
        Self {
            source,
            stride,
            remap: vec![u32::MAX; source.len() / stride],
            out: Simplified { vertices: Vec::new(), indices: Vec::new() },
            count: 0,
        }
    }

    fn push(&mut self, vertex: usize) {
        if self.remap[vertex] == u32::MAX {
            self.remap[vertex] = self.count;
            self.out.vertices.extend_from_slice(&self.source[vertex * self.stride..(vertex + 1) * self.stride]);
            self.count += 1;
        }
        // at most 65535 vertices
        self.out.indices.push(self.remap[vertex] as u16);
    }
}

/// Vertex clustering that keeps original vertex records byte for byte. `None`: unusable.
fn decimate(vertices: &[u8], stride: usize, indices: &[u16], grid: usize) -> Option<Simplified> {
    let count = vertices.len() / stride;
    if count < 3 || indices.len() < 3 {
        return None;
    }
    let mut points = vec![[0f32; 3]; count];
    let (mut low, mut high) = ([1e30f32; 3], [-1e30f32; 3]);
    for (point, record) in points.iter_mut().zip(vertices.chunks_exact(stride)) {
        let at = |i: usize| half(u16::from_le_bytes([record[i], record[i + 1]]));
        let mut w = at(6);
        if w == 0.0 || !w.is_finite() {
            w = 1.0;
        }
        for k in 0..3 {
            let x = at(2 * k) * w;
            if !x.is_finite() {
                return None;
            }
            point[k] = x;
            low[k] = low[k].min(x);
            high[k] = high[k].max(x);
        }
    }
    let extent = (high[0] - low[0]).max((high[1] - low[1]).max(high[2] - low[2]));
    if !(extent > 0.0) {
        return None;
    }
    let mut cells = vec![usize::MAX; grid * grid * grid];
    let representative: Vec<usize> = points
        .iter()
        .enumerate()
        .map(|(i, point)| {
            let q: [usize; 3] =
                std::array::from_fn(|k| (((point[k] - low[k]) / extent * grid as f32) as usize).min(grid - 1));
            let cell = &mut cells[(q[0] * grid + q[1]) * grid + q[2]];
            if *cell == usize::MAX {
                *cell = i;
            }
            *cell
        })
        .collect();
    let mut remapper = Remapper::new(vertices, stride);
    for triangle in indices.chunks_exact(3) {
        if triangle.iter().any(|&i| usize::from(i) >= count) {
            return None;
        }
        let a: [usize; 3] = std::array::from_fn(|k| representative[usize::from(triangle[k])]);
        if a[0] == a[1] || a[1] == a[2] || a[0] == a[2] {
            continue;
        }
        a.into_iter().for_each(|vertex| remapper.push(vertex));
    }
    let mut out = remapper.out;
    if out.indices.is_empty() {
        // everything collapsed: keep the first triangle so the part is never empty
        for (k, &i) in indices[..3].iter().enumerate() {
            let at = usize::from(i) * stride;
            out.vertices.extend_from_slice(vertices.get(at..at + stride)?);
            out.indices.push(k as u16);
        }
    }
    Some(out)
}

/// Keeps two consecutive triangles (one card) out of every 2*`step`; vertices are copied unchanged.
fn thin(vertices: &[u8], stride: usize, indices: &[u16], step: usize) -> Option<Simplified> {
    let count = vertices.len() / stride;
    if count < 3 || indices.len() < 3 {
        return None;
    }
    let mut remapper = Remapper::new(vertices, stride);
    for (t, triangle) in indices.chunks_exact(3).enumerate() {
        // `(t / 6) % step` with `t` counting indices
        if (t / 2) % step != 0 {
            continue;
        }
        for &i in triangle {
            if usize::from(i) >= count {
                return None;
            }
            remapper.push(usize::from(i));
        }
    }
    (!remapper.out.indices.is_empty()).then_some(remapper.out)
}

/// The smaller part section, or `None` to keep the original.
fn simplify_part(section: &[u8], part: &Part, version: u32, lod: usize) -> Option<Option<Vec<u8>>> {
    let (vertex_offset, index_offset) = (u32_at(section, 8)? as usize, u32_at(section, 16)? as usize);
    let (nv, ni) = (part.vertices as usize, part.indices as usize);
    let Some(stride) = stride(part.format, version) else { return Some(None) };
    let fits = SIMPLIFIED.contains(&part.kind)
        && index_offset.checked_sub(vertex_offset) == nv.checked_mul(stride)
        && ni.checked_mul(2).and_then(|bytes| bytes.checked_add(index_offset)) == Some(part.size)
        && nv <= 65535;
    if !fits {
        return Some(None);
    }
    let vertices = section.get(vertex_offset..index_offset)?;
    let indices: Vec<u16> =
        section.get(index_offset..)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    let smaller = if LEAVES.contains(&part.kind) {
        thin(vertices, stride, &indices, 5)
    } else {
        decimate(vertices, stride, &indices, GRIDS[lod.min(3)])
    };
    let Some(smaller) = smaller.filter(|s| s.vertices.len() < vertices.len()) else { return Some(None) };
    // the header is rewritten up to offset 24
    if vertex_offset < 24 {
        return None;
    }
    let index_at = vertex_offset + smaller.vertices.len();
    let size = index_at + smaller.indices.len() * 2;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(section.get(..vertex_offset)?);
    out.extend_from_slice(&smaller.vertices);
    smaller.indices.iter().for_each(|i| out.extend_from_slice(&i.to_le_bytes()));
    let as_u32 = |v: usize| u32::try_from(v).ok();
    put(
        &mut out,
        4,
        &[
            as_u32(size)?,
            as_u32(vertex_offset)?,
            as_u32(smaller.vertices.len() / stride)?,
            as_u32(index_at)?,
            as_u32(smaller.indices.len())?,
        ],
    )?;
    Some(Some(out))
}

/// The simplified copy of the model `d`.
pub fn simplify(d: &[u8]) -> Result<Vec<u8>, Skip> {
    let model = parse(d).ok_or(Skip::Unreadable)?;
    if model.version != 7 && model.version != 8 {
        return Err(Skip::Version);
    }
    let head = 140 + model.header_size * model.lods.len();
    let mut pos = head;
    for lod in model.lods.iter().filter(|lod| !lod.parts.is_empty()) {
        if lod.offset != pos {
            return Err(Skip::Gaps);
        }
        pos = lod.end;
    }
    let tail = d.get(pos..).ok_or(Skip::Unreadable)?;
    if !tail.is_empty() && tail.len() != TREE_TABLE {
        return Err(Skip::Trailing);
    }
    let mut out = d[..head].to_vec();
    for (n, lod) in model.lods.iter().enumerate().filter(|(_, lod)| !lod.parts.is_empty()) {
        let start = out.len();
        let mut at = lod.offset;
        let (mut vertex_length, mut index_length) = (i64::from(lod.vertex_length), i64::from(lod.index_length));
        for part in &lod.parts {
            if CLOTH.contains(&part.kind) {
                return Err(Skip::Cloth);
            }
            let section = &d[at..at + part.size];
            at += part.size;
            match simplify_part(section, part, model.version, n).ok_or(Skip::Unreadable)? {
                Some(smaller) => {
                    let stride = stride(part.format, model.version).ok_or(Skip::Unreadable)? as i64;
                    let new_vertices = i64::from(u32_at(&smaller, 12).ok_or(Skip::Unreadable)?);
                    let new_indices = i64::from(u32_at(&smaller, 20).ok_or(Skip::Unreadable)?);
                    vertex_length += (new_vertices - i64::from(part.vertices)) * stride;
                    index_length += (new_indices - i64::from(part.indices)) * 2;
                    out.extend_from_slice(&smaller);
                }
                None => out.extend_from_slice(section),
            }
        }
        let fields = [vertex_length, index_length, start as i64]
            .map(|v| u32::try_from(v).map_err(|_| Skip::Unreadable));
        let fields = [fields[0]?, fields[1]?, fields[2]?];
        put(&mut out, 140 + n * model.header_size + 4, &fields).ok_or(Skip::Unreadable)?;
    }
    out.extend_from_slice(tail);
    // the result must still be the same model
    let shape = |m: &Model| -> Vec<Vec<(u16, u16)>> {
        m.lods.iter().map(|lod| lod.parts.iter().map(|p| (p.kind, p.format)).collect()).collect()
    };
    let again = parse(&out).ok_or(Skip::Unreadable)?;
    if again.version != model.version || shape(&again) != shape(&model) {
        return Err(Skip::Unreadable);
    }
    // smaller than 80 % of the original
    if (out.len() as u64) * 5 < (d.len() as u64) * 4 {
        Ok(out)
    } else {
        Err(Skip::SmallGain)
    }
}
