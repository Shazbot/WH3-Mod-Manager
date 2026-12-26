//! Vertex layouts, the UV ranges of a part and the differences between two parts' geometry.
use super::material::BILLBOARD_MATERIAL;
use super::model::Part;
use super::read::{float_at, half_at, raw_half_at, u16_at};
use super::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Position {
    Half4,
    Float4,
    Float3,
}

impl Position {
    fn components(self) -> usize {
        match self {
            Position::Float3 => 3,
            _ => 4,
        }
    }

    fn read(self, bytes: &[u8], base: usize, component: usize) -> Result<f64> {
        match self {
            Position::Half4 => half_at(bytes, base + component * 2, "vertex position"),
            _ => float_at(bytes, base + component * 4, "vertex position"),
        }
    }
}

#[derive(Debug)]
pub(super) struct VertexLayout {
    pub name: &'static str,
    stride: usize,
    stride_v8: usize,
    position: Position,
    /// Where the three or four normal floats that are checked start.
    normal: Option<(usize, usize)>,
    uv_offsets: &'static [usize],
}

impl VertexLayout {
    pub fn stride(&self, version: u8) -> usize {
        match version {
            8 => self.stride_v8,
            _ => self.stride,
        }
    }
}

const fn layout(
    name: &'static str,
    stride: usize,
    stride_v8: usize,
    position: Position,
    normal: Option<(usize, usize)>,
    uv_offsets: &'static [usize],
) -> VertexLayout {
    VertexLayout {
        name,
        stride,
        stride_v8,
        position,
        normal,
        uv_offsets,
    }
}

const LAYOUTS: [(u16, VertexLayout); 7] = [
    (0, layout("Static", 32, 32, Position::Half4, None, &[8, 12])),
    (
        1,
        layout(
            "Collision_Format",
            24,
            24,
            Position::Float3,
            Some((12, 3)),
            &[],
        ),
    ),
    (3, layout("Weighted", 28, 32, Position::Half4, None, &[16])),
    (4, layout("Cinematic", 32, 36, Position::Half4, None, &[20])),
    (
        5,
        layout("Position16_bit", 16, 16, Position::Float4, None, &[]),
    ),
    // Bytes 16..28 are three packed `u8` unit vectors, which have no value to check, and 32..36 are zero.
    (
        6,
        layout("CustomTerrain", 36, 36, Position::Float4, None, &[28]),
    ),
    (
        13,
        layout(
            "CustomTerrain2",
            48,
            48,
            Position::Float4,
            Some((16, 4)),
            &[32],
        ),
    ),
];

/// Tree billboards: a position, then one UV pair. Format 7 means this for material 89 only.
const BILLBOARD: VertexLayout = layout("Billboard", 12, 12, Position::Half4, None, &[8]);

pub(super) fn part_layout(material_type_id: u16, format: u16) -> Option<&'static VertexLayout> {
    match (material_type_id, format) {
        (BILLBOARD_MATERIAL, 7) => Some(&BILLBOARD),
        (BILLBOARD_MATERIAL, _) => None,
        _ => vertex_layout(format),
    }
}

fn vertex_layout(format: u16) -> Option<&'static VertexLayout> {
    LAYOUTS
        .iter()
        .find(|(id, _)| *id == format)
        .map(|(_, layout)| layout)
}

#[derive(Debug, Clone, PartialEq)]
pub struct UvRange {
    pub channel: usize,
    pub min: [f64; 2],
    pub max: [f64; 2],
}

/// `Math.min`, which orders -0 below 0.
fn js_min(a: f64, b: f64) -> f64 {
    if b < a || (a == b && b.is_sign_negative()) {
        b
    } else {
        a
    }
}

fn js_max(a: f64, b: f64) -> f64 {
    if b > a || (a == b && a.is_sign_negative()) {
        b
    } else {
        a
    }
}

/// `scanGeometry`: checks every vertex and returns the UV ranges, with the number of vertex/channel pairs whose UV
/// is not finite. Those values are left out of the ranges, and so is a channel without a finite value on an axis.
/// The vertices start at `start` in `bytes` and the caller has checked that `count` of them fit.
pub(super) fn scan_geometry(
    bytes: &[u8],
    start: usize,
    layout: &VertexLayout,
    stride: usize,
    count: usize,
) -> Result<(Vec<UvRange>, usize)> {
    let mut ranges: Vec<UvRange> = (0..layout.uv_offsets.len())
        .map(|channel| UvRange {
            channel,
            min: [f64::INFINITY; 2],
            max: [f64::NEG_INFINITY; 2],
        })
        .collect();
    let mut non_finite = 0;
    for vertex in 0..count {
        let base = start + vertex * stride;
        if let Some((offset, components)) = layout.normal {
            for component in 0..components {
                float_at(bytes, base + offset + component * 4, "vertex normal")?;
            }
        }
        for component in 0..layout.position.components() {
            layout.position.read(bytes, base, component)?;
        }
        for (range, offset) in ranges.iter_mut().zip(layout.uv_offsets) {
            let uv = [
                raw_half_at(bytes, base + offset, "vertex UV")?,
                raw_half_at(bytes, base + offset + 2, "vertex UV")?,
            ];
            non_finite += usize::from(!uv.iter().all(|value| value.is_finite()));
            for (axis, value) in uv.into_iter().enumerate() {
                if value.is_finite() {
                    range.min[axis] = js_min(range.min[axis], value);
                    range.max[axis] = js_max(range.max[axis], value);
                }
            }
        }
    }
    // A channel with no finite value on an axis (or no vertex at all) still holds its starting infinities.
    ranges.retain(|range| range.min.iter().all(|value| value.is_finite()));
    Ok((ranges, non_finite))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeometryChanges {
    pub vertex_changed: usize,
    pub position_changed: usize,
    pub uv_changed: usize,
    pub index_changed: usize,
    pub layout_comparable: bool,
}

/// `compareRmv2PartGeometry`. `before_bytes` and `after_bytes` are the models the parts were parsed from.
pub fn compare_part_geometry(
    (before_version, before, before_bytes): (u8, &Part, &[u8]),
    (after_version, after, after_bytes): (u8, &Part, &[u8]),
) -> Result<GeometryChanges> {
    let layout_of = |part: &Part| {
        part.vertex_format_id
            .and_then(|format| part_layout(part.material_type_id, format))
    };
    let (before_layout, after_layout) = (layout_of(before), layout_of(after));
    let comparable = match (before_layout, after_layout) {
        (Some(a), Some(b))
            if before.vertex_format_id == after.vertex_format_id
                && a.stride(before_version) == b.stride(after_version) =>
        {
            Some((a, a.stride(before_version)))
        }
        _ => None,
    };
    let vertex_count = before.vertex_count.max(after.vertex_count);
    let uv_channels = [before_layout, after_layout]
        .iter()
        .map(|layout| layout.map_or(0, |l| l.uv_offsets.len()))
        .max()
        .unwrap_or(0);
    let mut changes = GeometryChanges {
        vertex_changed: 0,
        position_changed: 0,
        uv_changed: 0,
        index_changed: 0,
        layout_comparable: comparable.is_some(),
    };
    let before_vertices = before.vertices.of(before_bytes)?;
    let after_vertices = after.vertices.of(after_bytes)?;
    if let Some((layout, stride)) = comparable {
        for index in 0..vertex_count {
            if index >= before.vertex_count || index >= after.vertex_count {
                changes.vertex_changed += 1;
                changes.position_changed += 1;
                changes.uv_changed += uv_channels;
                continue;
            }
            let base = index * stride;
            let left = super::read::slice(before_vertices, base, stride, "vertex buffer")?;
            let right = super::read::slice(after_vertices, base, stride, "vertex buffer")?;
            if left != right {
                changes.vertex_changed += 1;
            }
            let positions = |bytes: &[u8]| -> Result<Vec<f64>> {
                (0..layout.position.components())
                    .map(|component| layout.position.read(bytes, 0, component))
                    .collect()
            };
            if positions(left)? != positions(right)? {
                changes.position_changed += 1;
            }
            for &offset in layout.uv_offsets {
                if left[offset..offset + 4] != right[offset..offset + 4] {
                    changes.uv_changed += 1;
                }
            }
        }
    } else {
        changes.vertex_changed = vertex_count;
        changes.position_changed = vertex_count;
        changes.uv_changed = uv_channels * vertex_count;
    }
    let before_indices = before.indices.of(before_bytes)?;
    let after_indices = after.indices.of(after_bytes)?;
    for index in 0..before.index_count.max(after.index_count) {
        if index >= before.index_count
            || index >= after.index_count
            || u16_at(before_indices, index * 2, "index buffer")?
                != u16_at(after_indices, index * 2, "index buffer")?
        {
            changes.index_changed += 1;
        }
    }
    Ok(changes)
}
