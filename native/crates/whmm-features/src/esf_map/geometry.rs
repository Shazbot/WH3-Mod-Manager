//! The map's geometry: the lookup TGA grid, the pathfinding grid, the region polygons, the neighbour-aware colours and
//! the coordinate projection. Ports of `tools/esf/src/extract/{tgaLookup,pathfindingRegions,regionPolygons}.ts`,
//! `esfMap/coordinates.ts` and the colour half of `esfMap/data.ts`, with the same JS number semantics.
use std::collections::BinaryHeap;
use std::cmp::Reverse;

pub fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

// ---- coordinates.ts ----

#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

/// `projectLogicalCoordinateToMap`.
pub fn project_logical(width: usize, height: usize, bounds: Bounds, x: f64, y: f64, clamp_to_map: bool) -> Option<(i64, i64)> {
    if !x.is_finite() || !y.is_finite() || width == 0 || height == 0 {
        return None;
    }
    let span_x = bounds.max_x - bounds.min_x;
    let span_y = bounds.max_y - bounds.min_y;
    if !(span_x > 0.0) || !(span_y > 0.0) {
        return None;
    }
    let nx = (x - bounds.min_x) / span_x;
    let ny = (y - bounds.min_y) / span_y;
    if !clamp_to_map && (nx < 0.0 || nx > 1.0 || ny < 0.0 || ny > 1.0) {
        return None;
    }
    let map_x = js_round(nx * (width as f64 - 1.0));
    let map_y = js_round((1.0 - ny) * (height as f64 - 1.0));
    if clamp_to_map {
        let clamp = |v: f64, limit: usize| v.min(limit as f64 - 1.0).max(0.0) as i64;
        return Some((clamp(map_x, width), clamp(map_y, height)));
    }
    if map_x < 0.0 || map_y < 0.0 || map_x >= width as f64 || map_y >= height as f64 {
        return None;
    }
    Some((map_x as i64, map_y as i64))
}

// ---- tgaLookup.ts ----

#[derive(Debug)]
pub struct LookupGrid {
    pub width: usize,
    pub height: usize,
    pub area_ids: Vec<u16>,
    /// One count per palette slot up to the highest id used.
    pub area_class_counts: Vec<u32>,
}

fn tga_u16(buf: &[u8], offset: usize) -> Result<u16, String> {
    if offset + 2 > buf.len() {
        return Err(format!("Unexpected EOF while reading u16 at {offset}."));
    }
    Ok(u16::from_le_bytes([buf[offset], buf[offset + 1]]))
}

/// `extractLookupGridFromTga`.
pub fn extract_lookup_grid_from_tga(buf: &[u8]) -> Result<LookupGrid, String> {
    if buf.len() < 18 {
        return Err("Invalid TGA file: missing header.".to_string());
    }
    let id_length = buf[0] as usize;
    let color_map_type = buf[1];
    let image_type = buf[2];
    let color_map_length = tga_u16(buf, 5)? as usize;
    let color_map_entry_size = buf[7] as usize;
    let width = tga_u16(buf, 12)? as usize;
    let height = tga_u16(buf, 14)? as usize;
    let pixel_depth = buf[16];
    let origin_is_top = (buf[17] >> 5) & 1 == 1;
    if color_map_type != 1 {
        return Err(format!("Unsupported TGA color map type {color_map_type}; expected 1."));
    }
    if image_type != 1 {
        return Err(format!("Unsupported TGA image type {image_type}; expected 1."));
    }
    if width == 0 || height == 0 {
        return Err(format!("Invalid TGA dimensions {width}x{height}."));
    }
    if pixel_depth != 8 && pixel_depth != 16 {
        return Err(format!("Unsupported TGA indexed pixel depth {pixel_depth}; expected 8 or 16."));
    }
    let entry_bytes = color_map_entry_size.div_ceil(8);
    let pixel_bytes = pixel_depth as usize / 8;
    let data_offset = 18 + id_length + color_map_length * entry_bytes;
    let total = width * height;
    let expected = total * pixel_bytes;
    if data_offset + expected > buf.len() {
        return Err(format!(
            "Truncated TGA indexed data: need {expected} bytes at {data_offset}, file has {}.",
            buf.len() as i64 - data_offset as i64
        ));
    }
    let mut area_ids = vec![0u16; total];
    let mut max_id = 0u16;
    for row in 0..height {
        let source_row = data_offset + row * width * pixel_bytes;
        let target_row = if origin_is_top { height - 1 - row } else { row };
        let target = target_row * width;
        for col in 0..width {
            let at = source_row + col * pixel_bytes;
            let id = if pixel_depth == 8 { u16::from(buf[at]) } else { tga_u16(buf, at)? };
            area_ids[target + col] = id;
            max_id = max_id.max(id);
        }
    }
    let mut counts = vec![0u32; max_id as usize + 1];
    for &id in &area_ids {
        counts[id as usize] += 1;
    }
    Ok(LookupGrid { width, height, area_ids, area_class_counts: counts })
}

// ---- pathfindingRegions.ts ----

pub struct PathfindingGrid {
    pub region_keys: Vec<String>,
    pub width: usize,
    pub height: usize,
    pub usable: Vec<u8>,
    pub sea: Vec<u8>,
    pub river: Vec<u8>,
    pub beach: Vec<u8>,
}

fn ppd_u32(buf: &[u8], offset: usize) -> Result<u32, String> {
    if offset + 4 > buf.len() {
        return Err(format!("Unexpected EOF while reading u32 at {offset}."));
    }
    Ok(u32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]))
}

/// `parsePathfindingCharacterGrid`.
pub fn parse_pathfinding_character_grid(buf: &[u8]) -> Result<PathfindingGrid, String> {
    const MAGIC: [u8; 8] = [0x89, 0x50, 0x50, 0x44, 0x0d, 0x0a, 0x1a, 0x0a];
    if buf.len() < 16 {
        return Err("Invalid pathfinding.ppd file: too small.".to_string());
    }
    if buf[..8] != MAGIC {
        return Err("Invalid pathfinding.ppd file: unexpected magic header.".to_string());
    }
    let mut offset = 8usize;
    let _version = ppd_u32(buf, offset)?;
    offset += 4;
    let region_count = ppd_u32(buf, offset)?;
    offset += 4;
    let mut region_keys = Vec::new();
    for index in 0..region_count {
        let length = ppd_u32(buf, offset)? as usize;
        offset += 4;
        let end = offset + length;
        if end > buf.len() {
            return Err(format!("Invalid pathfinding.ppd file: region key {index} length {length} exceeds file bounds."));
        }
        region_keys.push(String::from_utf8_lossy(&buf[offset..end]).into_owned());
        offset = end;
    }
    if offset + 2 > buf.len() {
        return Err(format!("Unexpected EOF while reading u16 at {offset}."));
    }
    let width = u16::from_le_bytes([buf[offset], buf[offset + 1]]) as usize;
    offset += 2;
    if offset + 2 > buf.len() {
        return Err(format!("Unexpected EOF while reading u16 at {offset}."));
    }
    let height = u16::from_le_bytes([buf[offset], buf[offset + 1]]) as usize;
    offset += 2;
    if width == 0 || height == 0 {
        return Err("Invalid pathfinding.ppd file: empty cell grid.".to_string());
    }
    let cell_count = width * height;
    if offset + cell_count * 8 > buf.len() {
        return Err("Invalid pathfinding.ppd file: cell grid exceeds file bounds.".to_string());
    }
    let bytes = cell_count.div_ceil(8);
    let (mut usable, mut sea, mut river, mut beach) = (vec![0u8; bytes], vec![0u8; bytes], vec![0u8; bytes], vec![0u8; bytes]);
    for cell in 0..cell_count {
        let edges = &buf[offset..offset + 6];
        let navigable = edges.iter().any(|b| b & 0x80 != 0);
        let hex_type = u16::from_le_bytes([buf[offset + 6], buf[offset + 7]]) >> 12;
        let (byte, bit) = (cell >> 3, 1u8 << (cell & 7));
        if hex_type == 1 || hex_type == 8 {
            sea[byte] |= bit;
        }
        if hex_type == 6 || hex_type == 9 {
            river[byte] |= bit;
        }
        if hex_type == 3 || hex_type == 7 {
            beach[byte] |= bit;
        }
        if matches!(hex_type, 0 | 1 | 3 | 4 | 5 | 6 | 7 | 8 | 9) && navigable {
            usable[byte] |= bit;
        }
        offset += 8;
    }
    Ok(PathfindingGrid { region_keys, width, height, usable, sea, river, beach })
}

// ---- regionPolygons.ts ----

pub struct PolygonArea {
    pub component_id: u32,
    pub area_id: u16,
    pub pixel_count: u32,
    /// Flattened `x, y` pairs per loop.
    pub loops: Vec<Vec<u32>>,
}

pub struct Polygons {
    pub component_ids: Vec<u32>,
    pub component_count: u32,
    pub areas: Vec<PolygonArea>,
    pub total_loops: usize,
    pub total_vertices: usize,
}

struct TracedLoop {
    vertices: Vec<u32>,
    signed_area: f64,
}

const TURN_PRIORITY: [i32; 4] = [1, 0, 3, 2];

fn edge_direction(start: u32, end: u32, stride: u32) -> i32 {
    let delta = i64::from(end) - i64::from(start);
    if delta == 1 {
        0
    } else if delta == i64::from(stride) {
        1
    } else if delta == -1 {
        2
    } else if delta == -i64::from(stride) {
        3
    } else {
        -1
    }
}

fn is_collinear(prev: u32, current: u32, next: u32, stride: u32) -> bool {
    let (px, py, cx, cy, nx, ny) = (prev % stride, prev / stride, current % stride, current / stride, next % stride, next / stride);
    (px == cx && cx == nx) || (py == cy && cy == ny)
}

fn simplify_loop(vertices: Vec<u32>, stride: u32) -> Vec<u32> {
    if vertices.len() < 3 {
        return vertices;
    }
    let mut simplified: Vec<u32> = Vec::with_capacity(vertices.len());
    for (index, &v) in vertices.iter().enumerate() {
        if index == 0 || v != vertices[index - 1] {
            simplified.push(v);
        }
    }
    let mut changed = true;
    while changed && simplified.len() >= 3 {
        changed = false;
        let length = simplified.len();
        let mut next_vertices = Vec::with_capacity(length);
        for index in 0..length {
            let prev = simplified[(index + length - 1) % length];
            let current = simplified[index];
            let next = simplified[(index + 1) % length];
            if is_collinear(prev, current, next, stride) {
                changed = true;
                continue;
            }
            next_vertices.push(current);
        }
        simplified = next_vertices;
    }
    simplified
}

fn signed_area(vertices: &[u32], stride: u32) -> f64 {
    let length = vertices.len();
    let mut twice = 0.0f64;
    for index in 0..length {
        let (c, n) = (vertices[index], vertices[(index + 1) % length]);
        let (cx, cy, nx, ny) = (f64::from(c % stride), f64::from(c / stride), f64::from(n % stride), f64::from(n / stride));
        twice += cx * ny - nx * cy;
    }
    twice / 2.0
}

fn trace_loops(edges: &[u32], stride: u32, min_loop_area: f64) -> Vec<TracedLoop> {
    let edge_count = edges.len() / 2;
    if edge_count == 0 {
        return Vec::new();
    }
    // Edge indices by start vertex, in edge order: the outgoing list of a vertex is a slice of `by_start`.
    let mut by_start: Vec<u32> = (0..edge_count as u32).collect();
    by_start.sort_by_key(|&e| edges[e as usize * 2]);
    let starts: Vec<u32> = by_start.iter().map(|&e| edges[e as usize * 2]).collect();
    let outgoing = |vertex: u32| -> &[u32] {
        let lo = starts.partition_point(|&s| s < vertex);
        let hi = starts.partition_point(|&s| s <= vertex);
        &by_start[lo..hi]
    };
    let mut loops = Vec::new();
    let mut used = vec![false; edge_count];
    for seed in 0..edge_count {
        if used[seed] {
            continue;
        }
        let first_start = edges[seed * 2];
        let mut vertices: Vec<u32> = Vec::new();
        let mut current = seed;
        let mut closed = false;
        for _guard in 0..=edge_count + 2 {
            if used[current] {
                break;
            }
            used[current] = true;
            let (start, end) = (edges[current * 2], edges[current * 2 + 1]);
            vertices.push(start);
            let current_dir = edge_direction(start, end, stride);
            if end == first_start {
                closed = true;
                break;
            }
            // findUnusedOutgoing
            let mut best_edge: i64 = -1;
            let mut best_rank = usize::MAX;
            for &edge in outgoing(end) {
                if used[edge as usize] {
                    continue;
                }
                if current_dir < 0 {
                    best_edge = i64::from(edge);
                    break;
                }
                let candidate_dir = edge_direction(edges[edge as usize * 2], edges[edge as usize * 2 + 1], stride);
                if candidate_dir < 0 {
                    continue;
                }
                let turn = (candidate_dir - current_dir + 4) % 4;
                let rank = TURN_PRIORITY.iter().position(|&t| t == turn).unwrap_or(TURN_PRIORITY.len());
                if rank < best_rank {
                    best_rank = rank;
                    best_edge = i64::from(edge);
                }
            }
            if best_edge < 0 {
                break;
            }
            current = best_edge as usize;
        }
        if !closed {
            continue;
        }
        let simplified = simplify_loop(vertices, stride);
        if simplified.len() < 3 {
            continue;
        }
        let area = signed_area(&simplified, stride);
        if area.abs() < min_loop_area {
            continue;
        }
        loops.push(TracedLoop { vertices: simplified, signed_area: area });
    }
    loops
}

/// `extractRegionPolygons(grid, { minLoopArea: 1 })`.
pub fn extract_region_polygons(width: usize, height: usize, area_ids: &[u16], min_loop_area: f64) -> Polygons {
    let stride = (width + 1) as u32;
    let cells = area_ids.len();
    let mut visited = vec![false; cells];
    let mut component_ids = vec![0xffff_ffffu32; cells];
    let mut queue = vec![0u32; cells];
    let mut areas = Vec::new();
    let mut component_count = 0u32;
    let mut total_loops = 0usize;
    let mut total_vertices = 0usize;
    let vertex = |x: usize, y: usize| (y as u32) * stride + x as u32;

    for seed in 0..cells {
        if visited[seed] {
            continue;
        }
        let area_id = area_ids[seed];
        let component_id = component_count;
        component_count += 1;
        let mut edges: Vec<u32> = Vec::new();
        let mut pixel_count = 0u32;
        visited[seed] = true;
        let (mut head, mut tail) = (0usize, 0usize);
        queue[tail] = seed as u32;
        tail += 1;
        while head < tail {
            let index = queue[head] as usize;
            head += 1;
            component_ids[index] = component_id;
            pixel_count += 1;
            let (x, y) = (index % width, index / width);
            let left_same = x > 0 && area_ids[index - 1] == area_id;
            let right_same = x < width - 1 && area_ids[index + 1] == area_id;
            let top_same = y > 0 && area_ids[index - width] == area_id;
            let bottom_same = y < height - 1 && area_ids[index + width] == area_id;
            if top_same {
                let next = index - width;
                if !visited[next] {
                    visited[next] = true;
                    queue[tail] = next as u32;
                    tail += 1;
                }
            } else {
                edges.extend_from_slice(&[vertex(x, y), vertex(x + 1, y)]);
            }
            if right_same {
                let next = index + 1;
                if !visited[next] {
                    visited[next] = true;
                    queue[tail] = next as u32;
                    tail += 1;
                }
            } else {
                edges.extend_from_slice(&[vertex(x + 1, y), vertex(x + 1, y + 1)]);
            }
            if bottom_same {
                let next = index + width;
                if !visited[next] {
                    visited[next] = true;
                    queue[tail] = next as u32;
                    tail += 1;
                }
            } else {
                edges.extend_from_slice(&[vertex(x + 1, y + 1), vertex(x, y + 1)]);
            }
            if left_same {
                let next = index - 1;
                if !visited[next] {
                    visited[next] = true;
                    queue[tail] = next as u32;
                    tail += 1;
                }
            } else {
                edges.extend_from_slice(&[vertex(x, y + 1), vertex(x, y)]);
            }
        }
        let mut traced = trace_loops(&edges, stride, min_loop_area);
        // stable, largest area first
        traced.sort_by(|l, r| r.signed_area.abs().partial_cmp(&l.signed_area.abs()).unwrap_or(std::cmp::Ordering::Equal));
        if traced.is_empty() {
            continue;
        }
        let mut loops = Vec::with_capacity(traced.len());
        for lp in &traced {
            total_vertices += lp.vertices.len();
            let mut flat = Vec::with_capacity(lp.vertices.len() * 2);
            for &v in &lp.vertices {
                flat.push(v % stride);
                flat.push(v / stride);
            }
            loops.push(flat);
        }
        total_loops += loops.len();
        areas.push(PolygonArea { component_id, area_id, pixel_count, loops });
    }
    areas.sort_by(|l, r| r.pixel_count.cmp(&l.pixel_count));
    Polygons { component_ids, component_count, areas, total_loops, total_vertices }
}

// ---- colours (data.ts) ----

pub type Colour = [i32; 3];

fn hsl_to_colour(hue_degrees: f64, saturation: f64, lightness: f64) -> Colour {
    let hue = (((hue_degrees % 360.0) + 360.0) % 360.0) / 360.0;
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let secondary = chroma * (1.0 - (((hue * 360.0) / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (red, green, blue) = if hue < 1.0 / 6.0 {
        (chroma, secondary, 0.0)
    } else if hue < 2.0 / 6.0 {
        (secondary, chroma, 0.0)
    } else if hue < 3.0 / 6.0 {
        (0.0, chroma, secondary)
    } else if hue < 4.0 / 6.0 {
        (0.0, secondary, chroma)
    } else if hue < 5.0 / 6.0 {
        (secondary, 0.0, chroma)
    } else {
        (chroma, 0.0, secondary)
    };
    [js_round((red + m) * 255.0) as i32, js_round((green + m) * 255.0) as i32, js_round((blue + m) * 255.0) as i32]
}

/// `colourFromComponent` (the hash is `ToInt32(index * 2654435761)` xor its high half).
pub fn colour_from_component(index: u32) -> Colour {
    let product = (u64::from(index) * 2_654_435_761u64) as u32;
    let hash = (product ^ (product >> 16)) as i32;
    let abs = i64::from(hash).abs();
    let hue = (abs % 360) as f64;
    let unsigned = hash as u32;
    let saturation = 0.5 + ((unsigned >> 8) % 30) as f64 / 100.0;
    let lightness = 0.36 + ((unsigned >> 16) % 16) as f64 / 100.0;
    hsl_to_colour(hue, saturation, lightness)
}

pub const MIN_NEIGHBOUR_DISTANCE: f64 = 80.0;

fn palette() -> [Colour; 12] {
    let mut out = [[0; 3]; 12];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = hsl_to_colour(index as f64 * 30.0, 0.72, 0.5);
    }
    out
}

/// `Math.hypot(a, b, c)` as V8 computes it (scaled Kahan sum), which differs from `sqrt(a*a+b*b+c*c)` in the last
/// bit for some inputs, and the colour choice compares distances with `>= 80`.
fn hypot3(values: [f64; 3]) -> f64 {
    let abs = values.map(f64::abs);
    let max = abs.iter().copied().fold(0.0, f64::max);
    if max == 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut compensation = 0.0f64;
    for value in abs {
        let n = value / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

fn colour_distance(first: Colour, second: Colour) -> f64 {
    hypot3([f64::from(first[0] - second[0]), f64::from(first[1] - second[1]), f64::from(first[2] - second[2])])
}

/// Sorted neighbour lists of the components of a grid (an edge between touching cells of different components).
pub fn component_adjacency(component_ids: &[u32], width: usize, height: usize, component_count: usize) -> Vec<Vec<u32>> {
    let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); component_count];
    let mut add = |first: u32, second: u32| {
        if first as usize >= component_count || second as usize >= component_count || first == second {
            return;
        }
        adjacency[first as usize].push(second);
        adjacency[second as usize].push(first);
    };
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let component = component_ids[index];
            if component as usize >= component_count {
                continue;
            }
            if x + 1 < width {
                add(component, component_ids[index + 1]);
            }
            if y + 1 < height {
                add(component, component_ids[index + width]);
            }
        }
    }
    for list in &mut adjacency {
        list.sort_unstable();
        list.dedup();
    }
    adjacency
}

fn smallest_last_order(adjacency: &[Vec<u32>]) -> Vec<u32> {
    let mut degrees: Vec<u32> = adjacency.iter().map(|n| n.len() as u32).collect();
    let mut removed = vec![false; adjacency.len()];
    // the heap pops the smallest (degree, component); a stale entry has an outdated degree
    let mut heap: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::new();
    for component in 0..adjacency.len() {
        heap.push(Reverse((degrees[component], component as u32)));
    }
    let mut order = Vec::with_capacity(adjacency.len());
    while order.len() < adjacency.len() {
        let Some(Reverse((degree, component))) = heap.pop() else { break };
        if removed[component as usize] || degree != degrees[component as usize] {
            continue;
        }
        removed[component as usize] = true;
        order.push(component);
        for &neighbour in &adjacency[component as usize] {
            if removed[neighbour as usize] {
                continue;
            }
            degrees[neighbour as usize] -= 1;
            heap.push(Reverse((degrees[neighbour as usize], neighbour)));
        }
    }
    order
}

/// `assignNeighbourAwareColours` with `colourFromComponent` as the preferred colour.
pub fn assign_neighbour_aware_colours(adjacency: &[Vec<u32>]) -> Vec<Colour> {
    assign_neighbour_aware_colours_with(adjacency, colour_from_component)
}

/// `assignNeighbourAwareColours(adjacency, preferredColourOf)`.
pub fn assign_neighbour_aware_colours_with(adjacency: &[Vec<u32>], preferred_of: impl Fn(u32) -> Colour) -> Vec<Colour> {
    let palette = palette();
    let mut colours: Vec<Option<Colour>> = vec![None; adjacency.len()];
    let order = smallest_last_order(adjacency);
    for &component in order.iter().rev() {
        let preferred = preferred_of(component);
        let mut best_index = 0usize;
        let mut best_distance = f64::NEG_INFINITY;
        let mut best_preferred = f64::INFINITY;
        let mut best_meets = false;
        for (candidate_index, &candidate) in palette.iter().enumerate() {
            let mut nearest = f64::INFINITY;
            for &neighbour in &adjacency[component as usize] {
                if let Some(colour) = colours[neighbour as usize] {
                    nearest = nearest.min(colour_distance(candidate, colour));
                }
            }
            let meets = nearest >= MIN_NEIGHBOUR_DISTANCE;
            let preferred_distance = colour_distance(candidate, preferred);
            let should_use = (meets && !best_meets)
                || (meets == best_meets
                    && if meets {
                        preferred_distance < best_preferred
                    } else {
                        nearest > best_distance || (nearest == best_distance && preferred_distance < best_preferred)
                    });
            if !should_use {
                continue;
            }
            best_index = candidate_index;
            best_distance = nearest;
            best_preferred = preferred_distance;
            best_meets = meets;
        }
        colours[component as usize] = Some(palette[best_index]);
    }
    colours.into_iter().enumerate().map(|(component, colour)| colour.unwrap_or_else(|| colour_from_component(component as u32))).collect()
}

/// `buildNeighbourAwareColours`.
pub fn build_neighbour_aware_colours(component_ids: &[u32], width: usize, height: usize, component_count: usize) -> Vec<Colour> {
    if component_count == 0 {
        return Vec::new();
    }
    assign_neighbour_aware_colours(&component_adjacency(component_ids, width, height, component_count))
}

#[cfg(test)]
pub fn distance_for_test(delta: [i32; 3]) -> f64 {
    colour_distance([0, 0, 0], delta)
}
