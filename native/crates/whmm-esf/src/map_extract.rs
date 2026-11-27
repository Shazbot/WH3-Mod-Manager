//! Read-only extractors the campaign map (S3e) and the Buildings startpos rows need: ports of
//! `tools/esf/src/extract/{campaignTable,startposRegions,startposSlotTemplates,mapPoints,regionCenters,regionAreas}.ts`.
//! Every walker streams over the nodes with [`walk_nodes`], like the TypeScript `walkCaabNodes` users.
use std::collections::HashMap;

use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::campaign_state::parse_esf_document;
use crate::error::{EsfError, Result};
use crate::scalar::{self, Ty};

/// `parseEsfDocument`'s result as far as the walkers need it.
pub struct Doc {
    pub record_names_offset: usize,
    pub tables: StringTables,
}

impl Doc {
    /// `parseEsfDocument` (the codec check and its messages included).
    pub fn parse(buf: &[u8]) -> Result<Doc> {
        let (header, tables) = parse_esf_document(buf)?;
        Ok(Doc { record_names_offset: header.record_names_offset as usize, tables })
    }

    fn walk(&self, buf: &[u8], visitor: &mut dyn Visitor) -> Result<()> {
        walk_nodes(buf, self.record_names_offset, &self.tables, visitor)
    }
}

fn text_of<'a>(value: &Value<'a>) -> &'a str {
    value.text.unwrap_or("")
}

fn is_ascii(value: &Value) -> bool {
    value.kind != ValueKind::Array && scalar::ty(value) == Ty::Ascii
}

fn is_region_key(key: &str) -> bool {
    key.to_ascii_lowercase().contains("_region_")
}

fn last<'a>(stack: &[&'a str]) -> Option<&'a str> {
    stack.last().copied()
}

// ---- campaignTable.ts: extractCampaignTableIdentity ----

struct IdentityVisitor {
    strings: Vec<String>,
}

impl Visitor for IdentityVisitor {
    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        if stack == ["CAMPAIGN_STARTPOS", "CAMPAIGN_PREOPEN_MAP_INFO"] && is_ascii(value) {
            self.strings.push(text_of(value).to_string());
        }
        Ok(())
    }
}

/// `extractCampaignTableIdentity`: `(campaign name, map name)` of the outer (or decompressed) startpos, when both exist.
pub fn campaign_table_identity(buf: &[u8], doc: &Doc) -> Result<Option<(String, String)>> {
    let mut visitor = IdentityVisitor { strings: Vec::new() };
    doc.walk(buf, &mut visitor)?;
    let mut strings = visitor.strings.into_iter();
    let campaign = strings.next().filter(|s| !s.is_empty());
    let map = strings.next().filter(|s| !s.is_empty());
    Ok(campaign.zip(map))
}

// ---- startposRegions.ts ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartposRegion {
    pub region_index: u32,
    pub key: String,
    pub owner_faction: Option<String>,
    pub subculture: Option<String>,
    pub settlement_key: Option<String>,
    pub settlement_type: Option<String>,
    pub primary_building: Option<String>,
}

#[derive(Default)]
struct RegionWalk {
    region_index: Option<u32>,
    region_strings: Vec<String>,
    settlement_strings: Vec<String>,
    slot: Option<SlotWalk>,
    primary_building: Option<String>,
}

#[derive(Default)]
struct SlotWalk {
    strings: Vec<String>,
    building: Option<String>,
}

struct RegionsVisitor {
    current: Option<RegionWalk>,
    regions: Vec<StartposRegion>,
}

fn non_empty(text: Option<&String>) -> Option<String> {
    text.filter(|s| !s.is_empty()).cloned()
}

impl Visitor for RegionsVisitor {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if record.name == "REGION" && last(stack) == Some("REGIONS_ARRAY") {
            self.current = Some(RegionWalk::default());
        } else if let Some(current) = self.current.as_mut() {
            if record.name == "REGION_SLOT"
                && last(stack) == Some("REGION_SLOT_ARRAY")
                && stack.len() >= 3
                && stack[stack.len() - 3] == "REGION"
            {
                current.slot = Some(SlotWalk::default());
            }
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if let Some(current) = self.current.as_mut() {
            if current.slot.is_some() && record.name == "REGION_SLOT" && last(stack) == Some("REGION_SLOT_ARRAY") {
                let slot = current.slot.take().expect("slot");
                if slot.strings.get(2).is_some_and(|s| s.to_lowercase() == "primary") && current.primary_building.is_none() {
                    current.primary_building = slot.building.filter(|b| !b.is_empty());
                }
                return Ok(());
            }
        }
        if record.name != "REGION" || last(stack) != Some("REGIONS_ARRAY") {
            return Ok(());
        }
        let Some(state) = self.current.take() else { return Ok(()) };
        let Some(key) = state.region_strings.first().filter(|k| !k.is_empty()).cloned() else { return Ok(()) };
        let Some(region_index) = state.region_index else { return Ok(()) };
        if !is_region_key(&key) {
            return Ok(());
        }
        self.regions.push(StartposRegion {
            region_index,
            key,
            owner_faction: non_empty(state.region_strings.get(1)),
            subculture: non_empty(state.region_strings.get(2)),
            settlement_key: non_empty(state.settlement_strings.get(2)),
            settlement_type: non_empty(state.settlement_strings.get(1)),
            primary_building: state.primary_building,
        });
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(current) = self.current.as_mut() else { return Ok(()) };
        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let parent = last(stack);
        if parent == Some("REGION") {
            if is_ascii(value) {
                current.region_strings.push(text_of(value).to_string());
                return Ok(());
            }
            if scalar::ty(value) == Ty::U32 && current.region_index.is_none() {
                current.region_index = Some(value.num);
            }
            return Ok(());
        }
        if let Some(slot) = current.slot.as_mut() {
            if is_ascii(value) {
                if parent == Some("REGION_SLOT") {
                    slot.strings.push(text_of(value).to_string());
                } else if parent == Some("BUILDING_BASE") && slot.building.is_none() {
                    slot.building = Some(text_of(value).to_string());
                }
                return Ok(());
            }
        }
        if parent == Some("SETTLEMENT") && is_ascii(value) {
            current.settlement_strings.push(text_of(value).to_string());
        }
        Ok(())
    }
}

/// `extractStartposRegions` (region keys only), sorted by region index.
pub fn startpos_regions(buf: &[u8], doc: &Doc) -> Result<Vec<StartposRegion>> {
    let mut visitor = RegionsVisitor { current: None, regions: Vec::new() };
    doc.walk(buf, &mut visitor)?;
    let mut regions = visitor.regions;
    regions.sort_by_key(|r| r.region_index);
    Ok(regions)
}

// ---- startposSlotTemplates.ts ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotTemplate {
    pub campaign: String,
    pub region: String,
    pub slot_template: String,
    pub slot_type: String,
}

struct SlotsVisitor<'c> {
    campaign: &'c str,
    rows: Vec<SlotTemplate>,
    seen: std::collections::HashSet<(String, String, String)>,
    region: Option<String>,
    slot: Option<Vec<String>>,
}

impl Visitor for SlotsVisitor<'_> {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = last(stack);
        if record.name == "REGION" && parent == Some("REGIONS_ARRAY") {
            self.region = Some(String::new());
        } else if record.name == "REGION_SLOT" && parent == Some("REGION_SLOT_ARRAY") {
            self.slot = Some(Vec::new());
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = last(stack);
        if record.name == "REGION_SLOT" && parent == Some("REGION_SLOT_ARRAY") {
            if let (Some(region), Some(slot)) = (self.region.as_ref().filter(|r| !r.is_empty()), self.slot.as_ref()) {
                let template = slot.get(1).cloned().unwrap_or_default();
                let slot_type = slot.get(2).cloned().unwrap_or_default();
                if !template.is_empty() && !slot_type.is_empty() {
                    let key = (region.clone(), template.clone(), slot_type.clone());
                    if self.seen.insert(key) {
                        self.rows.push(SlotTemplate {
                            campaign: self.campaign.to_string(),
                            region: region.clone(),
                            slot_template: template,
                            slot_type,
                        });
                    }
                }
            }
            self.slot = None;
            return Ok(());
        }
        if record.name == "REGION" && parent == Some("REGIONS_ARRAY") {
            self.region = None;
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(region) = self.region.as_mut() else { return Ok(()) };
        if !is_ascii(value) {
            return Ok(());
        }
        let text = text_of(value);
        let parent = last(stack);
        if parent == Some("REGION") && region.is_empty() {
            *region = text.to_string();
            return Ok(());
        }
        if parent == Some("REGION_SLOT") {
            if let Some(slot) = self.slot.as_mut() {
                slot.push(text.to_string());
            }
        }
        Ok(())
    }
}

/// `extractStartposRegionSlotTemplates`: one row per distinct (region, template, type) of a decompressed startpos.
pub fn startpos_region_slot_templates(buf: &[u8], doc: &Doc, campaign: &str) -> Result<Vec<SlotTemplate>> {
    if campaign.is_empty() {
        return Ok(Vec::new());
    }
    let mut visitor = SlotsVisitor { campaign, rows: Vec::new(), seen: Default::default(), region: None, slot: None };
    doc.walk(buf, &mut visitor)?;
    Ok(visitor.rows)
}

// ---- mapPoints.ts ----

#[derive(Debug, Clone, PartialEq)]
pub struct MapPoint {
    pub id: u32,
    pub key: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TheatreBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

#[derive(Debug, Clone, Default)]
pub struct MapPoints {
    pub points: Vec<MapPoint>,
    pub theatre_bounds: Option<TheatreBounds>,
}

#[derive(Default)]
struct Theatre {
    min: Option<(f64, f64)>,
    max: Option<(f64, f64)>,
    point_ids: std::collections::HashSet<u32>,
}

struct PointsVisitor<'b> {
    buf: &'b [u8],
    points_by_id: HashMap<u32, MapPoint>,
    pending: Option<(u32, String)>,
    current: Option<Theatre>,
    best: Option<Theatre>,
}

impl Visitor for PointsVisitor<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if record.name == "THEATRE" {
            self.current = Some(Theatre::default());
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if record.name != "THEATRE" {
            return Ok(());
        }
        let Some(theatre) = self.current.take() else { return Ok(()) };
        if theatre.min.is_none() || theatre.max.is_none() {
            return Ok(());
        }
        if self.best.as_ref().is_none_or(|best| theatre.point_ids.len() > best.point_ids.len()) {
            self.best = Some(theatre);
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(record) = last(stack) else { return Ok(()) };
        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let ty = scalar::ty(value);
        if record == "THEATRE" && ty == Ty::Coord2d {
            if let Some(theatre) = self.current.as_mut() {
                let coord = scalar::coord2d(self.buf, value).unwrap_or((0.0, 0.0));
                if theatre.min.is_none() {
                    theatre.min = Some(coord);
                } else if theatre.max.is_none() {
                    theatre.max = Some(coord);
                }
                return Ok(());
            }
        }
        if record != "REGION_KEYS" {
            return Ok(());
        }
        if ty == Ty::Ascii {
            let text = text_of(value);
            if text.is_empty() || !is_region_key(text) {
                self.pending = None;
                return Ok(());
            }
            self.pending = Some((value.num, text.to_string()));
            return Ok(());
        }
        if ty == Ty::Coord2d {
            if let Some((id, key)) = self.pending.take() {
                let (x, y) = scalar::coord2d(self.buf, value).unwrap_or((0.0, 0.0));
                self.points_by_id.entry(id).or_insert(MapPoint { id, key, x, y });
                if let Some(theatre) = self.current.as_mut() {
                    theatre.point_ids.insert(id);
                }
            }
        }
        Ok(())
    }
}

/// `extractMapPointsWithTheatreBounds` (region keys only): the settlement points of REGION_KEYS sorted by id and the
/// bounds of the THEATRE that holds the most of them.
pub fn map_points_with_theatre_bounds(buf: &[u8], doc: &Doc) -> Result<MapPoints> {
    let mut visitor = PointsVisitor { buf, points_by_id: HashMap::new(), pending: None, current: None, best: None };
    doc.walk(buf, &mut visitor)?;
    let theatre_bounds = visitor.best.as_ref().and_then(|t| match (t.min, t.max) {
        (Some(min), Some(max)) => Some(TheatreBounds { min_x: min.0, min_y: min.1, max_x: max.0, max_y: max.1 }),
        _ => None,
    });
    let mut points: Vec<MapPoint> = visitor.points_by_id.into_values().collect();
    points.sort_by_key(|p| p.id);
    Ok(MapPoints { points, theatre_bounds })
}

// ---- regionCenters.ts ----

#[derive(Debug, Clone, PartialEq)]
pub struct RegionCenter {
    pub id: i64,
    pub key: String,
    pub x: f64,
    pub y: f64,
}

struct CenterWalk {
    region_index: Option<i64>,
    key: Option<String>,
    center: Option<(f64, f64)>,
    best_type: Option<f64>,
    best_weight: f64,
    area_type: Option<f64>,
    area_u16: Vec<f64>,
    area_weight: f64,
}

struct CentersVisitor<'b> {
    buf: &'b [u8],
    current: Option<CenterWalk>,
    points: Vec<RegionCenter>,
}

fn should_replace(best_type: Option<f64>, best_weight: f64, next_type: Option<f64>, next_weight: f64) -> bool {
    let Some(best) = best_type else { return true };
    if best == 0.0 {
        return next_type == Some(0.0) && next_weight > best_weight;
    }
    if next_type == Some(0.0) {
        return true;
    }
    next_weight > best_weight
}

impl Visitor for CentersVisitor<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if record.name == "REGION_DATA" {
            self.current = Some(CenterWalk {
                region_index: None,
                key: None,
                center: None,
                best_type: None,
                best_weight: f64::NEG_INFINITY,
                area_type: None,
                area_u16: Vec::new(),
                area_weight: f64::NEG_INFINITY,
            });
            return Ok(());
        }
        if record.name == "REGION_AREA_DATA" {
            if let Some(region) = self.current.as_mut() {
                region.area_type = None;
                region.area_u16.clear();
                region.area_weight = f64::NEG_INFINITY;
            }
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        let Some(region) = self.current.as_mut() else { return Ok(()) };
        if record.name == "REGION_AREA_DATA" {
            let values = &region.area_u16;
            if values.len() >= 7 {
                let center = (values[values.len() - 2], values[values.len() - 1]);
                let weight = if region.area_weight.is_finite() { region.area_weight } else { values[0] };
                if should_replace(region.best_type, region.best_weight, region.area_type, weight) {
                    region.best_type = region.area_type;
                    region.best_weight = weight;
                    region.center = Some(center);
                }
            }
            return Ok(());
        }
        if record.name == "REGION_DATA" {
            let region = self.current.take().expect("region");
            if let (Some(id), Some(key), Some(center)) = (region.region_index, region.key.as_ref(), region.center) {
                if !key.is_empty() && is_region_key(key) {
                    self.points.push(RegionCenter { id, key: key.clone(), x: center.0, y: center.1 });
                }
            }
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(region) = self.current.as_mut() else { return Ok(()) };
        let Some(record) = last(stack) else { return Ok(()) };
        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let ty = scalar::ty(value);
        let numeric = matches!(ty, Ty::U8 | Ty::U16 | Ty::U32 | Ty::I8 | Ty::I16 | Ty::I32)
            .then(|| scalar::number(self.buf, value))
            .flatten();
        if record == "REGION_INDEX" {
            if let Some(n) = numeric {
                region.region_index = Some(n as i64);
                return Ok(());
            }
        }
        if record == "REGION_DATA" && ty == Ty::Ascii && region.key.is_none() {
            region.key = value.text.map(str::to_string);
            return Ok(());
        }
        if record == "REGION_AREA_DATA" && ty == Ty::U8 && region.area_type.is_none() {
            region.area_type = numeric;
            return Ok(());
        }
        if record == "REGION_AREA_DATA" && ty == Ty::U16 {
            region.area_u16.push(numeric.unwrap_or(0.0));
            return Ok(());
        }
        if record == "REGION_AREA_DATA" && ty == Ty::U32 && !region.area_weight.is_finite() {
            region.area_weight = numeric.unwrap_or(0.0);
        }
        Ok(())
    }
}

/// `extractRegionCenters` (region keys only), sorted by id.
pub fn region_centers(buf: &[u8], doc: &Doc) -> Result<Vec<RegionCenter>> {
    let mut visitor = CentersVisitor { buf, current: None, points: Vec::new() };
    doc.walk(buf, &mut visitor)?;
    let mut points = visitor.points;
    points.sort_by_key(|p| p.id);
    Ok(points)
}

// ---- regionAreas.ts ----

/// `RegionAreasGrid`: the HEX_MAP_DATA cells as area ids (one per distinct 6 byte token, in first appearance order).
#[derive(Debug, Clone)]
pub struct AreasGrid {
    pub width: usize,
    pub height: usize,
    pub area_ids: Vec<u16>,
    pub unique_areas: usize,
    pub area_class_counts: Vec<u32>,
}

struct HexVisitor<'b> {
    buf: &'b [u8],
    width: Option<u32>,
    height: Option<u32>,
    payload: Option<(usize, usize)>,
}

impl Visitor for HexVisitor<'_> {
    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        if last(stack) != Some("HEX_MAP_DATA") {
            return Ok(());
        }
        if value.kind != ValueKind::Array && matches!(scalar::ty(value), Ty::U16 | Ty::U32) {
            let number = scalar::number(self.buf, value).unwrap_or(0.0) as u32;
            if self.width.is_none() {
                self.width = Some(number);
                return Ok(());
            }
            if self.height.is_none() {
                self.height = Some(number);
                return Ok(());
            }
        }
        if value.kind == ValueKind::Array && value.marker == 0x46 && self.payload.is_none() {
            self.payload = Some(value.payload);
        }
        Ok(())
    }
}

/// `extractRegionAreasGrid` over the already parsed document.
pub fn region_areas_grid(buf: &[u8], doc: &Doc) -> Result<AreasGrid> {
    let mut visitor = HexVisitor { buf, width: None, height: None, payload: None };
    doc.walk(buf, &mut visitor)?;
    let (Some(width), Some(height), Some((start, end))) = (visitor.width, visitor.height, visitor.payload) else {
        return Err(EsfError("Unable to locate HEX_MAP_DATA payload in CAAB ESF.".to_string()));
    };
    let payload = &buf[start..end];
    let expected = (width as u64) * (height as u64) * 6;
    if payload.len() as u64 != expected {
        return Err(EsfError(format!(
            "Unexpected HEX_MAP_DATA payload size {}; expected {expected} for {width}x{height}x6.",
            payload.len()
        )));
    }
    let cells = (width as usize) * (height as usize);
    let mut class_to_area: HashMap<[u8; 6], u16> = HashMap::new();
    let mut counts: Vec<u32> = Vec::new();
    let mut area_ids = vec![0u16; cells];
    for (index, token) in payload.chunks_exact(6).enumerate() {
        let token: [u8; 6] = token.try_into().expect("six bytes");
        let area = match class_to_area.get(&token) {
            Some(&area) => area,
            None => {
                if class_to_area.len() > 65535 {
                    return Err(EsfError("HEX_MAP_DATA contains too many unique token classes for Uint16 area IDs.".to_string()));
                }
                let area = class_to_area.len() as u16;
                class_to_area.insert(token, area);
                counts.push(0);
                area
            }
        };
        area_ids[index] = area;
        counts[area as usize] += 1;
    }
    Ok(AreasGrid { width: width as usize, height: height as usize, area_ids, unique_areas: class_to_area.len(), area_class_counts: counts })
}
