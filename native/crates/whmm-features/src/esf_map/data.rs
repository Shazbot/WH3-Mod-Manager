//! `buildEsfMapData` (src/esfMap/data.ts): map_data.esf + startpos + lookup TGA + pathfinding into the map payload
//! (the part `loadEsfMapData` returns before the images and the campaign fields are added). Field order is the order of
//! the TypeScript object literals; every number in it is an integer.
use std::collections::HashMap;

use serde::Serialize;
use whmm_esf::compressed::open_esf_buffer;
use whmm_esf::map_extract::{self, Doc, MapPoint, StartposRegion, TheatreBounds};

use super::geometry::{
    build_neighbour_aware_colours, colour_from_component, extract_lookup_grid_from_tga, extract_region_polygons,
    js_round, parse_pathfinding_character_grid, project_logical, Bounds, Colour, PathfindingGrid, Polygons,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapArea {
    pub component_id: u32,
    pub area_id: u32,
    pub pixel_count: u32,
    pub loops: Vec<Vec<u32>>,
    pub colour: Colour,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_key: Option<String>,
    pub owner_faction: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapMarker {
    pub id: i64,
    pub region_index: i64,
    pub key: String,
    pub gx: usize,
    pub gy: usize,
    pub area_id: u32,
    pub component_id: u32,
    pub owner_faction: Option<String>,
    pub subculture: Option<String>,
    pub settlement_key: Option<String>,
    pub settlement_type: Option<String>,
    pub primary_building: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterGrid {
    pub width: usize,
    pub height: usize,
    pub display_flip_y: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterPathfinding {
    pub width: usize,
    pub height: usize,
    pub usable_cells: String,
    pub sea_cells: String,
    pub river_cells: String,
    pub beach_cells: String,
}

/// `EsfMapBasePayload`. The fields the handler fills later (settlement types, climates, provinces, factions) are the
/// empty values `buildEsfMapData` gives; the images are `null` here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapBase {
    pub map_data_path: String,
    pub startpos_path: String,
    pub lookup_path: Option<String>,
    pub settlement_types: Vec<String>,
    pub settlement_site_types_by_region: serde_json::Map<String, serde_json::Value>,
    pub building_slot_counts_by_region: serde_json::Map<String, serde_json::Value>,
    pub climates: Vec<String>,
    pub climates_by_region: serde_json::Map<String, serde_json::Value>,
    pub provinces: Vec<String>,
    pub provinces_by_region: serde_json::Map<String, serde_json::Value>,
    pub background_image: Option<String>,
    pub background_text_image: Option<String>,
    pub startpos_was_compressed: bool,
    pub grid_source: &'static str,
    pub display_flip_y: bool,
    pub character_coordinate_grid: CharacterGrid,
    pub character_pathfinding: Option<CharacterPathfinding>,
    pub width: usize,
    pub height: usize,
    pub areas: Vec<MapArea>,
    pub markers: Vec<MapMarker>,
    pub factions: Vec<String>,
    pub component_count: u32,
    pub total_loops: usize,
    pub total_vertices: usize,
    pub region_count: usize,
    pub owned_region_count: usize,
}

pub struct MapPaths<'a> {
    pub map_data_path: &'a str,
    pub startpos_path: &'a str,
    pub lookup_path: Option<&'a str>,
}

struct BaseMarker {
    id: i64,
    region_index: i64,
    key: String,
    gx: usize,
    gy: usize,
    component_id: u32,
    ownership: Option<usize>,
}

const UNASSIGNED: u16 = 0xffff;

fn clamp_grid_coordinate(value: f64, limit: usize) -> usize {
    js_round(value).min(limit as f64 - 1.0).max(0.0) as usize
}

fn is_region_key(key: &str) -> bool {
    key.to_ascii_lowercase().contains("_region_")
}

/// `buildMarkerPartitionGrid`: area ids = marker indices, a flood fill inside each component from its markers.
fn marker_partition_grid(width: usize, height: usize, component_ids: &[u32], component_count: usize, markers: &[BaseMarker]) -> Result<Vec<u16>, String> {
    if markers.len() >= UNASSIGNED as usize {
        return Err(format!("Too many map regions to render ({}).", markers.len()));
    }
    let total = width * height;
    let mut area_ids = vec![UNASSIGNED; total];
    // markers per component in marker order; components in order of their first marker
    let mut marker_indices: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut component_order: Vec<u32> = Vec::new();
    for (index, marker) in markers.iter().enumerate() {
        if marker.component_id == 0xffff_ffff {
            continue;
        }
        marker_indices.entry(marker.component_id).or_insert_with(|| {
            component_order.push(marker.component_id);
            Vec::new()
        }).push(index);
    }
    let mut cells: Vec<Vec<u32>> = vec![Vec::new(); component_count];
    let mut active = vec![false; component_count];
    for &component in &component_order {
        if (component as usize) < component_count {
            active[component as usize] = true;
        }
    }
    for (index, &component) in component_ids.iter().enumerate() {
        if (component as usize) < component_count && active[component as usize] {
            cells[component as usize].push(index as u32);
        }
    }
    for &component in &component_order {
        let markers_here = &marker_indices[&component];
        if (component as usize) >= component_count {
            continue;
        }
        let component_cells = &cells[component as usize];
        if component_cells.is_empty() {
            continue;
        }
        if markers_here.len() == 1 {
            for &cell in component_cells {
                area_ids[cell as usize] = markers_here[0] as u16;
            }
            continue;
        }
        let mut queue: Vec<u32> = Vec::with_capacity(component_cells.len());
        let mut head = 0usize;
        let fallback = markers_here[0] as u16;
        for &marker_index in markers_here {
            let marker = &markers[marker_index];
            let seed = marker.gy * width + marker.gx;
            if component_ids[seed] != component || area_ids[seed] != UNASSIGNED {
                continue;
            }
            area_ids[seed] = marker_index as u16;
            queue.push(seed as u32);
        }
        if queue.is_empty() {
            let seed = component_cells[0];
            area_ids[seed as usize] = fallback;
            queue.push(seed);
        }
        while head < queue.len() {
            let index = queue[head] as usize;
            head += 1;
            let owner = area_ids[index];
            let (x, y) = (index % width, index / width);
            let mut try_assign = |next: usize| {
                if component_ids[next] != component || area_ids[next] != UNASSIGNED {
                    return;
                }
                area_ids[next] = owner;
                queue.push(next as u32);
            };
            if x > 0 {
                try_assign(index - 1);
            }
            if x < width - 1 {
                try_assign(index + 1);
            }
            if y > 0 {
                try_assign(index - width);
            }
            if y < height - 1 {
                try_assign(index + width);
            }
        }
        for &cell in component_cells {
            if area_ids[cell as usize] == UNASSIGNED {
                area_ids[cell as usize] = fallback;
            }
        }
    }
    Ok(area_ids)
}

/// `buildLookupMarkersFromTheatrePoints`.
fn markers_from_theatre_points(
    points: &[MapPoint],
    bounds: TheatreBounds,
    width: usize,
    height: usize,
    component_ids: &[u32],
    ownership_by_key: &HashMap<String, usize>,
) -> Vec<BaseMarker> {
    let span_x = bounds.max_x - bounds.min_x;
    let span_y = bounds.max_y - bounds.min_y;
    if span_x <= 0.0 || span_y <= 0.0 {
        return Vec::new();
    }
    let frame = Bounds { min_x: bounds.min_x, min_y: bounds.min_y, max_x: bounds.max_x, max_y: bounds.max_y };
    let mut markers: Vec<BaseMarker> = points
        .iter()
        .filter_map(|point| {
            let (gx, gy) = project_logical(width, height, frame, point.x, point.y, true)?;
            let (gx, gy) = (gx as usize, gy as usize);
            Some(BaseMarker {
                id: i64::from(point.id),
                region_index: i64::from(point.id),
                key: point.key.clone(),
                gx,
                gy,
                component_id: component_ids[gy * width + gx],
                ownership: ownership_by_key.get(&point.key.to_lowercase()).copied(),
            })
        })
        .collect();
    markers.sort_by_key(|m| m.id);
    markers
}

/// `buildLookupAreaPoints`: the cell nearest to each area's centroid, for the areas the pathfinding names a region.
fn lookup_area_points(
    width: usize,
    area_ids: &[u16],
    area_count: usize,
    component_ids: &[u32],
    region_keys: Option<&[String]>,
    ownership_by_key: &HashMap<String, usize>,
) -> Vec<BaseMarker> {
    let mut sum_x = vec![0f64; area_count];
    let mut sum_y = vec![0f64; area_count];
    let mut counts = vec![0u32; area_count];
    for (index, &area) in area_ids.iter().enumerate() {
        let area = area as usize;
        if area >= area_count {
            continue;
        }
        sum_x[area] += (index % width) as f64;
        sum_y[area] += (index / width) as f64;
        counts[area] += 1;
    }
    let mut centroid_x = vec![0f64; area_count];
    let mut centroid_y = vec![0f64; area_count];
    for area in 0..area_count {
        if counts[area] == 0 {
            continue;
        }
        centroid_x[area] = sum_x[area] / f64::from(counts[area]);
        centroid_y[area] = sum_y[area] / f64::from(counts[area]);
    }
    let mut best_index = vec![-1i64; area_count];
    let mut best_distance = vec![f64::INFINITY; area_count];
    for (index, &area) in area_ids.iter().enumerate() {
        let area = area as usize;
        if area >= area_count || counts[area] == 0 {
            continue;
        }
        let dx = (index % width) as f64 - centroid_x[area];
        let dy = (index / width) as f64 - centroid_y[area];
        let distance = dx * dx + dy * dy;
        if distance < best_distance[area] {
            best_distance[area] = distance;
            best_index[area] = index as i64;
        }
    }
    let mut markers = Vec::new();
    for area in 0..area_count {
        if counts[area] == 0 || best_index[area] < 0 {
            continue;
        }
        let at = best_index[area] as usize;
        let key = region_keys.and_then(|keys| keys.get(area)).cloned().unwrap_or_else(|| format!("area_{area}"));
        if !is_region_key(&key) {
            continue;
        }
        markers.push(BaseMarker {
            id: area as i64,
            region_index: area as i64,
            ownership: ownership_by_key.get(&key.to_lowercase()).copied(),
            key,
            gx: at % width,
            gy: at / width,
            component_id: component_ids[at],
        });
    }
    markers
}

fn map_area(
    area: &super::geometry::PolygonArea,
    markers: &[BaseMarker],
    regions: &[StartposRegion],
    marker_by_area: Option<&HashMap<u16, usize>>,
    colours: &[Colour],
) -> MapArea {
    let marker = match marker_by_area {
        Some(map) => map.get(&area.area_id).map(|&i| &markers[i]),
        None => markers.get(area.area_id as usize),
    };
    MapArea {
        component_id: area.component_id,
        area_id: u32::from(area.area_id),
        pixel_count: area.pixel_count,
        loops: area.loops.clone(),
        colour: colours.get(area.component_id as usize).copied().unwrap_or_else(|| colour_from_component(area.component_id)),
        region_key: marker.map(|m| m.key.clone()),
        owner_faction: marker.and_then(|m| m.ownership).and_then(|o| regions[o].owner_faction.clone()),
    }
}

/// `parseOwnership`: a startpos this reader cannot decode only drops the ownership overlay.
fn parse_ownership(startpos: Option<&[u8]>) -> (Vec<StartposRegion>, bool) {
    let Some(buffer) = startpos else { return (Vec::new(), false) };
    let result = (|| -> Result<(Vec<StartposRegion>, bool), String> {
        let opened = open_esf_buffer(buffer).map_err(|e| e.0)?;
        let was_compressed = opened.is_some();
        let inner: &[u8] = opened.as_deref().unwrap_or(buffer);
        let doc = Doc::parse(inner).map_err(|e| e.0)?;
        Ok((map_extract::startpos_regions(inner, &doc).map_err(|e| e.0)?, was_compressed))
    })();
    match result {
        Ok(ok) => ok,
        Err(message) => {
            log::warn!("Could not decode startpos ownership data; rendering without ownership: {message}");
            (Vec::new(), false)
        }
    }
}

fn parse_pathfinding(buffer: Option<&[u8]>, grid: &CharacterGrid) -> Option<(PathfindingGrid, CharacterPathfinding)> {
    let buffer = buffer?;
    match parse_pathfinding_character_grid(buffer) {
        Ok(parsed) => {
            if parsed.width != grid.width || parsed.height != grid.height {
                log::warn!(
                    "Pathfinding grid {}x{} differs from character grid {}x{}.",
                    parsed.width,
                    parsed.height,
                    grid.width,
                    grid.height
                );
            }
            let encode = base64;
            let map = CharacterPathfinding {
                width: parsed.width,
                height: parsed.height,
                usable_cells: encode(&parsed.usable),
                sea_cells: encode(&parsed.sea),
                river_cells: encode(&parsed.river),
                beach_cells: encode(&parsed.beach),
            };
            Some((parsed, map))
        }
        Err(message) => {
            log::warn!("Could not decode character pathfinding data: {message}");
            None
        }
    }
}

/// `buildEsfMapData`.
pub fn build_esf_map_data(
    map_data: &[u8],
    startpos: Option<&[u8]>,
    lookup: Option<&[u8]>,
    pathfinding: Option<&[u8]>,
    paths: &MapPaths,
) -> Result<MapBase, String> {
    let opened = open_esf_buffer(map_data).map_err(|e| e.0)?;
    let map_buffer: &[u8] = opened.as_deref().unwrap_or(map_data);
    let doc = Doc::parse(map_buffer).map_err(|e| e.0)?;

    let (regions, startpos_was_compressed) = parse_ownership(startpos);
    let mut ownership_by_key: HashMap<String, usize> = HashMap::new();
    for (index, region) in regions.iter().enumerate() {
        ownership_by_key.insert(region.key.to_lowercase(), index);
    }

    let region_grid = map_extract::region_areas_grid(map_buffer, &doc).map_err(|e| e.0)?;
    let character_grid = CharacterGrid { width: region_grid.width, height: region_grid.height, display_flip_y: true };
    let parsed_pathfinding = parse_pathfinding(pathfinding, &character_grid);
    let point_data = match lookup {
        Some(_) => Some(map_extract::map_points_with_theatre_bounds(map_buffer, &doc).map_err(|e| e.0)?),
        None => None,
    };

    let (render_width, render_height, polygons, base_markers, grid_source, display_flip_y, marker_by_area, render_area_ids): (
        usize,
        usize,
        Polygons,
        Vec<BaseMarker>,
        &'static str,
        bool,
        Option<HashMap<u16, usize>>,
        Vec<u16>,
    );
    if let Some(lookup) = lookup {
        let grid = extract_lookup_grid_from_tga(lookup)?;
        let source_polygons = extract_region_polygons(grid.width, grid.height, &grid.area_ids, 1.0);
        let theatre_markers = match &point_data {
            Some(data) if !data.points.is_empty() && data.theatre_bounds.is_some() => markers_from_theatre_points(
                &data.points,
                data.theatre_bounds.expect("bounds"),
                grid.width,
                grid.height,
                &source_polygons.component_ids,
                &ownership_by_key,
            ),
            _ => Vec::new(),
        };
        let markers = if !theatre_markers.is_empty() {
            theatre_markers
        } else {
            lookup_area_points(
                grid.width,
                &grid.area_ids,
                grid.area_class_counts.len(),
                &source_polygons.component_ids,
                parsed_pathfinding.as_ref().map(|(p, _)| p.region_keys.as_slice()),
                &ownership_by_key,
            )
        };
        let mut by_area: HashMap<u16, usize> = HashMap::new();
        for (index, marker) in markers.iter().enumerate() {
            let area = grid.area_ids[marker.gy * grid.width + marker.gx];
            by_area.entry(area).or_insert(index);
        }
        render_width = grid.width;
        render_height = grid.height;
        polygons = source_polygons;
        base_markers = markers;
        grid_source = "lookup";
        display_flip_y = false;
        marker_by_area = Some(by_area);
        render_area_ids = grid.area_ids;
    } else {
        let centers = map_extract::region_centers(map_buffer, &doc).map_err(|e| e.0)?;
        if centers.is_empty() {
            return Err("The campaign map has no REGION_DATA region centres.".to_string());
        }
        let source_polygons = extract_region_polygons(region_grid.width, region_grid.height, &region_grid.area_ids, 1.0);
        let markers: Vec<BaseMarker> = centers
            .iter()
            .map(|center| {
                let gx = clamp_grid_coordinate(center.x, region_grid.width);
                let gy = clamp_grid_coordinate(center.y, region_grid.height);
                BaseMarker {
                    id: center.id,
                    region_index: center.id,
                    key: center.key.clone(),
                    gx,
                    gy,
                    component_id: source_polygons.component_ids[gy * region_grid.width + gx],
                    ownership: ownership_by_key.get(&center.key.to_lowercase()).copied(),
                }
            })
            .collect();
        let area_ids = marker_partition_grid(
            region_grid.width,
            region_grid.height,
            &source_polygons.component_ids,
            source_polygons.component_count as usize,
            &markers,
        )?;
        render_width = region_grid.width;
        render_height = region_grid.height;
        polygons = extract_region_polygons(render_width, render_height, &area_ids, 1.0);
        base_markers = markers;
        grid_source = "region-areas";
        display_flip_y = true;
        marker_by_area = None;
        render_area_ids = area_ids;
    }

    let markers: Vec<MapMarker> = base_markers
        .iter()
        .map(|marker| {
            let index = marker.gy * render_width + marker.gx;
            let ownership = marker.ownership.map(|o| &regions[o]);
            MapMarker {
                id: marker.id,
                region_index: marker.region_index,
                key: marker.key.clone(),
                gx: marker.gx,
                gy: marker.gy,
                area_id: u32::from(render_area_ids[index]),
                component_id: polygons.component_ids[index],
                owner_faction: ownership.and_then(|r| r.owner_faction.clone()),
                subculture: ownership.and_then(|r| r.subculture.clone()),
                settlement_key: ownership.and_then(|r| r.settlement_key.clone()),
                settlement_type: ownership.and_then(|r| r.settlement_type.clone()),
                primary_building: ownership.and_then(|r| r.primary_building.clone()),
            }
        })
        .collect();
    let colours = build_neighbour_aware_colours(&polygons.component_ids, render_width, render_height, polygons.component_count as usize);
    let areas: Vec<MapArea> =
        polygons.areas.iter().map(|area| map_area(area, &base_markers, &regions, marker_by_area.as_ref(), &colours)).collect();
    let owned = markers.iter().filter(|m| m.owner_faction.is_some()).count();
    Ok(MapBase {
        map_data_path: paths.map_data_path.to_string(),
        startpos_path: paths.startpos_path.to_string(),
        lookup_path: paths.lookup_path.map(str::to_string),
        settlement_types: Vec::new(),
        settlement_site_types_by_region: Default::default(),
        building_slot_counts_by_region: Default::default(),
        climates: Vec::new(),
        climates_by_region: Default::default(),
        provinces: Vec::new(),
        provinces_by_region: Default::default(),
        background_image: None,
        background_text_image: None,
        startpos_was_compressed,
        grid_source,
        display_flip_y,
        character_coordinate_grid: character_grid,
        character_pathfinding: parsed_pathfinding.map(|(_, map)| map),
        width: render_width,
        height: render_height,
        region_count: markers.len(),
        owned_region_count: owned,
        areas,
        markers,
        factions: Vec::new(),
        component_count: polygons.component_count,
        total_loops: polygons.total_loops,
        total_vertices: polygons.total_vertices,
    })
}

/// Standard base64 with padding (`Buffer#toString("base64")`).
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}
