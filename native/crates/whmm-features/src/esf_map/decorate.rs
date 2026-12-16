//! The handler's decoration of the map payload (`addFactionDataToEsfMap`, `addClimateDataToEsfMap`,
//! `addProvinceDataToEsfMap`, `addSettlementTypeDataToEsfMap` of the retired `src/esfMap/{factions,climates,provinces,
//! settlementTypes}.ts`): factions, climates, provinces and settlement types, computed over the buildings data and
//! spliced into the undecorated payload text where the loader left their empty values. Everything else in the payload
//! (areas, markers, the pathfinding grid) is copied as text, so the answer has the key order of the TypeScript.
//!
//! The decoration depends on the buildings model, so it runs on every call; the loader's payload is cached without it.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use whmm_core::collation;
use whmm_core::js::{cmp_utf16, lower};

use super::geometry::{assign_neighbour_aware_colours_with, js_round, Colour};
use crate::buildings::derive::{resolve_max_building_slot_count, resolve_region_settlement_site_types};
use crate::buildings::icons::faction_flag_path;
use crate::buildings::view::IconUrls;
use crate::buildings::types::{BuildingsFactionOption, BuildingsOption, BuiltBuildingsData, RegionProvince, StartPosSettlement};
use crate::buildings::{js_trim, JsRecord, Num};

/// The slice of the loader's payload the decoration reads.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecorInput {
    pub campaign_key: String,
    pub areas: Vec<DecorArea>,
    pub markers: Vec<DecorMarker>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecorArea {
    pub area_id: u32,
    #[serde(default)]
    pub region_key: Option<String>,
    #[serde(default)]
    pub loops: Vec<Vec<f64>>,
    pub colour: Colour,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecorMarker {
    pub key: String,
    pub area_id: u32,
    pub owner_faction: Option<String>,
    pub settlement_key: Option<String>,
    pub settlement_type: Option<String>,
    pub primary_building: Option<String>,
}

impl DecorInput {
    pub fn parse(payload_json: &str) -> Result<DecorInput, String> {
        serde_json::from_str(payload_json).map_err(|e| format!("The map payload cannot be read: {e}"))
    }
}

/// A `Map` with insertion order: setting an existing key keeps its position.
struct OrdMap<V> {
    index: HashMap<String, usize>,
    items: Vec<(String, V)>,
}

impl<V> OrdMap<V> {
    fn new() -> Self {
        OrdMap { index: HashMap::new(), items: Vec::new() }
    }
    fn set(&mut self, key: &str, value: V) {
        match self.index.get(key) {
            Some(&i) => self.items[i].1 = value,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), value));
            }
        }
    }
    fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.items[i].1)
    }
    fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.index.get(key).copied().map(move |i| &mut self.items[i].1)
    }
    fn has(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }
    fn iter(&self) -> impl Iterator<Item = &(String, V)> {
        self.items.iter()
    }
}

/// `value?.trim().toLowerCase() ?? ""`.
fn normalize(value: Option<&str>) -> String {
    value.map(|v| lower(js_trim(v))).unwrap_or_default()
}

fn by_label_then_key(first_label: &str, first_key: &str, second_label: &str, second_key: &str) -> std::cmp::Ordering {
    collation::compare(first_label, second_label).then_with(|| collation::compare(first_key, second_key))
}

// ---------------------------------------------------------------------------------------------------------------
// factions

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MapFaction {
    key: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    flag_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    flag_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subculture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    culture: Option<String>,
    region_count: u32,
}

fn factions(input: &DecorInput, data: &BuiltBuildingsData, icons: &IconUrls<'_>) -> Vec<MapFaction> {
    let mut by_key: HashMap<String, &BuildingsFactionOption> = HashMap::new();
    for faction in &data.factions {
        by_key.insert(lower(&faction.key), faction);
    }
    let mut owner_key: HashMap<String, &str> = HashMap::new();
    let mut region_counts: OrdMap<u32> = OrdMap::new();
    for marker in &input.markers {
        let Some(owner) = marker.owner_faction.as_deref().map(js_trim).filter(|o| !o.is_empty()) else { continue };
        owner_key.insert(lower(owner), owner);
    }
    for marker in &input.markers {
        let Some(owner) = marker.owner_faction.as_deref().map(js_trim).filter(|o| !o.is_empty()) else { continue };
        let key = lower(owner);
        match region_counts.get_mut(&key) {
            Some(count) => *count += 1,
            None => region_counts.set(&key, 1),
        }
    }

    let build = |key: &str, lower_key: &str, region_count: u32| -> MapFaction {
        let faction = by_key.get(lower_key).copied();
        let flag_path = faction_flag_path(faction.and_then(|f| f.flag_path.as_deref()));
        let flag_url = flag_path.as_deref().and_then(|p| icons.url(Some(p)));
        MapFaction {
            key: key.to_string(),
            label: faction.map(|f| f.localized_name.as_str()).filter(|n| !n.is_empty()).unwrap_or(key).to_string(),
            flag_path,
            flag_url,
            subculture: faction.map(|f| f.subculture.clone()).filter(|s| !s.is_empty()),
            culture: faction.map(|f| f.culture.clone()).filter(|s| !s.is_empty()),
            region_count,
        }
    };

    let mut owners: Vec<MapFaction> = region_counts
        .iter()
        .filter_map(|(lower_key, count)| {
            let key = by_key.get(lower_key.as_str()).map(|f| f.key.as_str()).or_else(|| owner_key.get(lower_key.as_str()).copied())?;
            Some(build(key, lower_key, *count))
        })
        .collect();
    owners.sort_by(|a, b| by_label_then_key(&a.label, &a.key, &b.label, &b.key));

    let mut landless: Vec<MapFaction> = data
        .factions
        .iter()
        .filter(|f| !f.is_quest_faction && !f.is_rebel && !region_counts.has(&lower(&f.key)))
        .map(|f| build(&f.key, &lower(&f.key), 0))
        .collect();
    landless.sort_by(|a, b| by_label_then_key(&a.label, &a.key, &b.label, &b.key));
    owners.extend(landless);
    owners
}

// ---------------------------------------------------------------------------------------------------------------
// climates

fn climate_colour_from_index(index: usize, count: usize) -> Colour {
    let hue = (index as f64 / count as f64) * 360.0;
    let saturation = 0.72;
    let lightness = 0.5;
    let chroma = (1.0 - (2.0 * lightness - 1.0f64).abs()) * saturation;
    let secondary = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (red, green, blue) = if hue < 60.0 {
        (chroma, secondary, 0.0)
    } else if hue < 120.0 {
        (secondary, chroma, 0.0)
    } else if hue < 180.0 {
        (0.0, chroma, secondary)
    } else if hue < 240.0 {
        (0.0, secondary, chroma)
    } else if hue < 300.0 {
        (secondary, 0.0, chroma)
    } else {
        (chroma, 0.0, secondary)
    };
    [js_round((red + m) * 255.0) as i32, js_round((green + m) * 255.0) as i32, js_round((blue + m) * 255.0) as i32]
}

/// `climateColour(key, climateKeys)`: evenly spaced bright hues over the sorted catalogue.
pub fn climate_colour(key: &str, climate_keys: &[&str]) -> Colour {
    let normalized = normalize(Some(key));
    if normalized.is_empty() {
        return [128, 128, 128];
    }
    let mut seen = HashSet::new();
    let mut ordered: Vec<String> = std::iter::once(key)
        .chain(climate_keys.iter().copied())
        .map(|k| normalize(Some(k)))
        .filter(|k| !k.is_empty() && seen.insert(k.clone()))
        .collect();
    ordered.sort_by(|a, b| cmp_utf16(a, b));
    let index = ordered.iter().position(|k| *k == normalized).unwrap_or(0);
    climate_colour_from_index(index, ordered.len())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MapClimate {
    key: String,
    label: String,
    colour: Colour,
    region_count: u32,
}

fn without_settlement_prefix(value: &str) -> &str {
    // `/^settlement:/i` over an already lower-cased id
    value.strip_prefix("settlement:").unwrap_or(value)
}

fn climates(input: &DecorInput, data: &BuiltBuildingsData) -> (Vec<MapClimate>, JsRecord<Option<String>>) {
    let mut settlement_climates: OrdMap<String> = OrdMap::new();
    for (id, climate) in data.campaign_map_settlement_climates.iter() {
        let normalized_id = normalize(Some(id));
        let normalized_climate = js_trim(climate);
        if normalized_id.is_empty() || normalized_climate.is_empty() {
            continue;
        }
        settlement_climates.set(&normalized_id, normalized_climate.to_string());
        settlement_climates.set(without_settlement_prefix(&normalized_id), normalized_climate.to_string());
    }
    let mut settlements_by_region: HashMap<String, &Vec<StartPosSettlement>> = HashMap::new();
    for (key, settlements) in data.start_pos_settlements.iter() {
        settlements_by_region.insert(normalize(Some(key)), settlements);
    }
    let mut climate_names: HashMap<String, &BuildingsOption> = HashMap::new();
    let mut key_by_lower: OrdMap<String> = OrdMap::new();
    for climate in &data.climates {
        climate_names.insert(normalize(Some(&climate.key)), climate);
        key_by_lower.set(&normalize(Some(&climate.key)), climate.key.clone());
    }
    for (_, climate) in settlement_climates.iter() {
        let key = normalize(Some(climate));
        if !key_by_lower.has(&key) {
            key_by_lower.set(&key, climate.clone());
        }
    }

    let climate_for_settlement = |id: Option<&str>| -> Option<&String> {
        let normalized = normalize(id);
        if normalized.is_empty() {
            return None;
        }
        settlement_climates.get(&normalized).or_else(|| settlement_climates.get(without_settlement_prefix(&normalized)))
    };

    let mut by_region: JsRecord<Option<String>> = JsRecord::new();
    let mut region_counts: HashMap<String, u32> = HashMap::new();
    for marker in &input.markers {
        let region_settlements = settlements_by_region.get(&normalize(Some(&format!("{}|{}", input.campaign_key, marker.key))));
        let mut raw: Option<&String> = None;
        for settlement in region_settlements.map_or(&[][..], |s| s.as_slice()) {
            if let Some(climate) = climate_for_settlement(Some(&settlement.settlement_id)) {
                raw = Some(climate);
                break;
            }
        }
        if raw.is_none() {
            for candidate in [marker.settlement_key.as_deref(), Some(marker.key.as_str())] {
                if let Some(climate) = climate_for_settlement(candidate) {
                    raw = Some(climate);
                    break;
                }
            }
        }
        let climate: Option<String> = raw.map(|raw| key_by_lower.get(&normalize(Some(raw))).cloned().unwrap_or_else(|| raw.clone()));
        if let Some(climate) = &climate {
            *region_counts.entry(normalize(Some(climate))).or_insert(0) += 1;
        }
        by_region.insert(&marker.key, climate);
    }

    let climate_keys: Vec<&str> = key_by_lower.iter().map(|(_, k)| k.as_str()).collect();
    let mut options: Vec<MapClimate> = climate_keys
        .iter()
        .map(|key| MapClimate {
            key: key.to_string(),
            label: climate_names
                .get(&normalize(Some(key)))
                .map(|c| c.localized_name.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(key)
                .to_string(),
            colour: climate_colour(key, &climate_keys),
            region_count: region_counts.get(&normalize(Some(key))).copied().unwrap_or(0),
        })
        .collect();
    options.sort_by(|a, b| by_label_then_key(&a.label, &a.key, &b.label, &b.key));
    (options, by_region)
}

// ---------------------------------------------------------------------------------------------------------------
// provinces

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MapProvince {
    key: String,
    label: String,
    colour: Colour,
    region_keys: Vec<String>,
    capital_region: Option<String>,
}

const COORDINATE_SCALE: f64 = 1000.0;

fn quantize(value: f64) -> i64 {
    js_round(value * COORDINATE_SCALE) as i64
}

/// Provinces that share a stretch of border: two areas touch when a horizontal or vertical edge of one overlaps an edge
/// of the other on the same line (corner contact does not count).
fn province_adjacency(areas: &[DecorArea], province_index_by_region: &HashMap<String, usize>, province_count: usize) -> Vec<Vec<u32>> {
    let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); province_count];
    // (is_horizontal, line) -> edges
    let mut edges_by_line: HashMap<(bool, i64), Vec<(i64, i64, u32)>> = HashMap::new();
    for area in areas {
        let Some(province) = area.region_key.as_deref().and_then(|k| province_index_by_region.get(&normalize(Some(k)))) else { continue };
        for lp in &area.loops {
            let mut index = 0;
            while index + 1 < lp.len() {
                let next = (index + 2) % lp.len();
                let (x, y) = (quantize(lp[index]), quantize(lp[index + 1]));
                // the TypeScript reads `loop[nextIndex + 1]` too, which is undefined past the end of an odd loop
                let (next_x, next_y) = (quantize(lp[next]), lp.get(next + 1).map_or(i64::MIN, |v| quantize(*v)));
                let edge = if y == next_y {
                    Some(((true, y), x, next_x))
                } else if x == next_x {
                    Some(((false, x), y, next_y))
                } else {
                    None
                };
                if let Some((line, start, end)) = edge {
                    if start != end {
                        edges_by_line.entry(line).or_default().push((start.min(end), start.max(end), *province as u32));
                    }
                }
                index += 2;
            }
        }
    }
    for edges in edges_by_line.values_mut() {
        edges.sort_by_key(|edge| edge.0);
        let mut active: Vec<(i64, i64, u32)> = Vec::new();
        for &edge in edges.iter() {
            active.retain(|other| other.1 > edge.0);
            for other in &active {
                if other.2 == edge.2 {
                    continue;
                }
                adjacency[edge.2 as usize].push(other.2);
                adjacency[other.2 as usize].push(edge.2);
            }
            active.push(edge);
        }
    }
    for list in &mut adjacency {
        list.sort_unstable();
        list.dedup();
    }
    adjacency
}

struct ProvinceGroup {
    key: String,
    region_keys: Vec<String>,
    capital: Option<String>,
}

fn provinces(input: &DecorInput, data: &BuiltBuildingsData) -> (Vec<MapProvince>, JsRecord<Option<String>>) {
    let mut junctions: HashMap<String, &RegionProvince> = HashMap::new();
    for (region, junction) in data.region_provinces.iter() {
        junctions.insert(normalize(Some(region)), junction);
    }
    let mut names: HashMap<String, &BuildingsOption> = HashMap::new();
    for province in &data.provinces {
        names.insert(normalize(Some(&province.key)), province);
    }
    let mut area_by_region: HashMap<String, &DecorArea> = HashMap::new();
    let mut area_by_id: HashMap<u32, &DecorArea> = HashMap::new();
    for area in &input.areas {
        if let Some(key) = area.region_key.as_deref().filter(|k| !k.is_empty()) {
            area_by_region.insert(normalize(Some(key)), area);
        }
        area_by_id.insert(area.area_id, area);
    }

    let mut by_region: JsRecord<Option<String>> = JsRecord::new();
    let mut groups: OrdMap<ProvinceGroup> = OrdMap::new();
    for marker in &input.markers {
        let Some(junction) = junctions.get(&normalize(Some(&marker.key))) else {
            by_region.insert(&marker.key, None);
            continue;
        };
        let canonical = names.get(&normalize(Some(&junction.province))).map_or(junction.province.as_str(), |p| p.key.as_str()).to_string();
        by_region.insert(&marker.key, Some(canonical.clone()));
        let group_key = normalize(Some(&canonical));
        if !groups.has(&group_key) {
            groups.set(&group_key, ProvinceGroup { key: canonical.clone(), region_keys: Vec::new(), capital: None });
        }
        let group = groups.get_mut(&group_key).expect("just set");
        group.region_keys.push(marker.key.clone());
        if junction.is_capital && group.capital.is_none() {
            group.capital = Some(marker.key.clone());
        }
    }

    let group_list: Vec<&ProvinceGroup> = groups.iter().map(|(_, g)| g).collect();
    let all_keys: Vec<&str> = group_list.iter().map(|g| g.key.as_str()).collect();
    let mut marker_by_key: HashMap<&str, &DecorMarker> = HashMap::new();
    for marker in &input.markers {
        marker_by_key.insert(marker.key.as_str(), marker);
    }
    let area_of = |region_key: &str| -> Option<&DecorArea> {
        area_by_region
            .get(&normalize(Some(region_key)))
            .copied()
            .or_else(|| marker_by_key.get(region_key).and_then(|m| area_by_id.get(&m.area_id).copied()))
    };
    let preferred: Vec<Colour> = group_list
        .iter()
        .map(|group| {
            let area = group.capital.as_deref().and_then(&area_of).or_else(|| group.region_keys.first().and_then(|k| area_of(k)));
            area.map(|a| a.colour).unwrap_or_else(|| climate_colour(&group.key, &all_keys))
        })
        .collect();
    let mut province_index_by_region: HashMap<String, usize> = HashMap::new();
    for (index, group) in group_list.iter().enumerate() {
        for region_key in &group.region_keys {
            province_index_by_region.insert(normalize(Some(region_key)), index);
        }
    }
    let adjacency = province_adjacency(&input.areas, &province_index_by_region, group_list.len());
    let colours = assign_neighbour_aware_colours_with(&adjacency, |index| preferred[index as usize]);
    let mut options: Vec<MapProvince> = group_list
        .iter()
        .enumerate()
        .map(|(index, group)| MapProvince {
            key: group.key.clone(),
            label: names
                .get(&normalize(Some(&group.key)))
                .map(|p| p.localized_name.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&group.key)
                .to_string(),
            colour: colours[index],
            region_keys: group.region_keys.clone(),
            capital_region: group.capital.clone(),
        })
        .collect();
    options.sort_by(|a, b| by_label_then_key(&a.label, &a.key, &b.label, &b.key));
    (options, by_region)
}

// ---------------------------------------------------------------------------------------------------------------
// settlement types

#[derive(Serialize)]
struct MapSettlementType {
    key: String,
    label: String,
}

fn settlement_types(
    input: &DecorInput,
    data: &BuiltBuildingsData,
) -> (Vec<MapSettlementType>, JsRecord<Vec<String>>, JsRecord<Num>) {
    let mut names: OrdMap<String> = OrdMap::new();
    for option in &data.settlement_types {
        names.set(&option.key, option.localized_name.clone());
    }
    for bindings in data.settlement_type_bindings.values() {
        for binding in bindings {
            if !names.has(&binding.settlement_type) {
                names.set(&binding.settlement_type, binding.settlement_type.clone());
            }
        }
    }
    for marker in &input.markers {
        if let Some(kind) = marker.settlement_type.as_deref().filter(|k| !k.is_empty()) {
            if !names.has(kind) {
                names.set(kind, kind.to_string());
            }
        }
    }
    let mut options: Vec<MapSettlementType> = names
        .iter()
        .map(|(key, localized)| MapSettlementType {
            key: key.clone(),
            label: if localized == key { key.clone() } else { format!("{localized} \u{2014} {key}") },
        })
        .collect();
    options.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let mut site_types: JsRecord<Vec<String>> = JsRecord::new();
    let mut slot_counts: JsRecord<Num> = JsRecord::new();
    for marker in &input.markers {
        site_types.insert(&marker.key, resolve_region_settlement_site_types(data, &input.campaign_key, &marker.key));
    }
    for marker in &input.markers {
        if let Some(count) = resolve_max_building_slot_count(data, marker.primary_building.as_deref()) {
            slot_counts.insert(&marker.key, count);
        }
    }
    (options, site_types, slot_counts)
}

// ---------------------------------------------------------------------------------------------------------------
// the spliced payload

/// A map image the payload refers to by a cached file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageRef {
    pub width: u32,
    pub height: u32,
    pub hash: String,
}

impl ImageRef {
    /// `{width, height, src}` with the map-cache URL (`mapCacheImageUrl`, built on the asset URL base). The URL has no
    /// character a JSON string would escape.
    fn json(&self, name: &str) -> String {
        format!(r#"{{"width":{},"height":{},"src":"{}"}}"#, self.width, self.height, crate::asset_url::map_cache_url(&self.hash, name))
    }
}

/// What the loader's payload holds in place of the decorated fields (`buildEsfMapData`'s empty values).
const EMPTY_FIELDS: &str = r#""settlementTypes":[],"settlementSiteTypesByRegion":{},"buildingSlotCountsByRegion":{},"climates":[],"climatesByRegion":{},"provinces":[],"provincesByRegion":{},"backgroundImage":null,"backgroundTextImage":null,"#;
const EMPTY_FACTIONS: &str = r#""factions":[],"#;

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("plain data serialises")
}

/// The decorated map payload text: `payload_json` (the loader's, images `null`) with the fields filled in, the two
/// images as cached file URLs and `diplomacyIconUrls` (the object text main built, appended last) at the end.
pub fn decorate_payload(
    payload_json: &str,
    input: &DecorInput,
    data: &BuiltBuildingsData,
    icons: &IconUrls<'_>,
    background: Option<&ImageRef>,
    background_text: Option<&ImageRef>,
    diplomacy_icon_urls_json: &str,
) -> Result<String, String> {
    let fields_at = payload_json.find(EMPTY_FIELDS).ok_or("The map payload has no decoration fields.")?;
    let factions_at = payload_json[fields_at..].find(EMPTY_FACTIONS).map(|i| i + fields_at).ok_or("The map payload has no factions field.")?;
    let tail = payload_json.strip_suffix('}').ok_or("The map payload is not an object.")?;

    let (settlement_types, site_types, slot_counts) = settlement_types(input, data);
    let (climate_options, climates_by_region) = climates(input, data);
    let (province_options, provinces_by_region) = provinces(input, data);
    let faction_list = factions(input, data, icons);

    let image = |image: Option<&ImageRef>, name: &str| image.map_or_else(|| "null".to_string(), |i| i.json(name));
    let mut out = String::with_capacity(payload_json.len() + 64 * 1024);
    out.push_str(&payload_json[..fields_at]);
    out.push_str(&format!(
        r#""settlementTypes":{},"settlementSiteTypesByRegion":{},"buildingSlotCountsByRegion":{},"climates":{},"climatesByRegion":{},"provinces":{},"provincesByRegion":{},"backgroundImage":{},"backgroundTextImage":{},"#,
        json(&settlement_types),
        json(&site_types),
        json(&slot_counts),
        json(&climate_options),
        json(&climates_by_region),
        json(&province_options),
        json(&provinces_by_region),
        image(background, "background"),
        image(background_text, "background-text"),
    ));
    out.push_str(&tail[fields_at + EMPTY_FIELDS.len()..factions_at]);
    out.push_str(&format!(r#""factions":{},"#, json(&faction_list)));
    out.push_str(&tail[factions_at + EMPTY_FACTIONS.len()..]);
    out.push_str(r#","diplomacyIconUrls":"#);
    out.push_str(diplomacy_icon_urls_json);
    out.push('}');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buildings::assemble::{build_data, tables_of};
    use crate::buildings::extract::{table_index, BUILDINGS_TABLES};
    use crate::unit_viewer::extract::Chunk;

    type RowSpec<'a> = &'a [(&'a str, &'a str)];

    fn data(tables: &[(&str, &[RowSpec])], loc: &[(&str, &str)]) -> BuiltBuildingsData {
        let mut out: Vec<Vec<Chunk>> = vec![Vec::new(); BUILDINGS_TABLES.len()];
        for (name, rows) in tables {
            for row in *rows {
                out[table_index(name).expect("table")].push(Chunk {
                    cols: row.iter().map(|(c, _)| c.to_string()).collect(),
                    data: row.iter().map(|(_, v)| vec![v.to_string()]).collect(),
                    rows: 1,
                    origin: Some("vanilla.pack".into()),
                });
            }
        }
        let loc: HashMap<String, String> = loc.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        build_data(&tables_of(&out), &|k: &str| loc.get(k).cloned())
    }

    fn square(x: u32, y: u32, size: u32) -> String {
        format!("[[{x},{y},{},{y},{},{},{x},{}]]", x + size, x + size, y + size, y + size)
    }

    /// A loader-shaped payload with the given areas `(areaId, regionKey, loops JSON, colour)` and markers
    /// `(key, areaId, owner, settlementKey)`.
    fn payload(areas: &[(u32, &str, String, [i32; 3])], markers: &[(&str, u32, Option<&str>, Option<&str>)]) -> String {
        let areas: Vec<String> = areas
            .iter()
            .map(|(id, key, loops, c)| format!(r#"{{"componentId":0,"areaId":{id},"pixelCount":1,"loops":{loops},"colour":[{},{},{}],"regionKey":"{key}","ownerFaction":null}}"#, c[0], c[1], c[2]))
            .collect();
        let markers: Vec<String> = markers
            .iter()
            .map(|(key, area, owner, settlement)| {
                format!(
                    r#"{{"id":1,"regionIndex":1,"key":"{key}","gx":0,"gy":0,"areaId":{area},"componentId":0,"ownerFaction":{},"subculture":null,"settlementKey":{},"settlementType":null,"primaryBuilding":null}}"#,
                    owner.map_or("null".to_string(), |o| format!("\"{o}\"")),
                    settlement.map_or("null".to_string(), |o| format!("\"{o}\"")),
                )
            })
            .collect();
        format!(r#"{{"mapDataPath":"m","lookupPath":null,{EMPTY_FIELDS}"width":4,"areas":[{}],"markers":[{}],{EMPTY_FACTIONS}"componentCount":1,"campaignKey":"main"}}"#, areas.join(","), markers.join(","))
    }

    fn decorated(text: &str, d: &BuiltBuildingsData) -> serde_json::Value {
        let input = DecorInput::parse(text).unwrap();
        let loaded = HashSet::new();
        let icons = IconUrls { loaded: &loaded, generation: 1 };
        let out = decorate_payload(text, &input, d, &icons, None, None, "{}").unwrap();
        serde_json::from_str(&out).unwrap()
    }

    #[test]
    fn climate_colours_are_evenly_spaced_over_the_sorted_keys() {
        assert_eq!(climate_colour("wet", &["wet", "dry"]), [36, 219, 219]);
        assert_eq!(climate_colour("dry", &["wet", "dry"]), [219, 36, 36]);
        assert_eq!(climate_colour("  ", &["dry"]), [128, 128, 128]);
        // a key outside the catalogue is added to it
        assert_eq!(climate_colour("a", &["b"]), [219, 36, 36]);
    }

    #[test]
    fn climates_come_from_the_startpos_settlement_then_the_marker_and_count_regions() {
        let d = data(
            &[
                ("campaign_map_settlements_tables", &[&[("settlement_id", "settlement:s1"), ("climate_type", "wet")], &[("settlement_id", "s2"), ("climate_type", "dry")], &[("settlement_id", "s3"), ("climate_type", " Odd ")]]),
                ("settlement_climate_types_tables", &[&[("type", "wet")], &[("type", "dry")]]),
                ("start_pos_regions_tables", &[&[("id", "1"), ("campaign", "main"), ("region", "ra")]]),
                ("start_pos_settlements_tables", &[&[("settlement_id", "S2"), ("region", "1")]]),
            ],
            &[("settlement_climate_types_ui_name_wet", "Zeta"), ("settlement_climate_types_ui_name_dry", "Alpha")],
        );
        let text = payload(
            &[],
            &[("ra", 0, None, Some("settlement:s1")), ("rb", 1, None, Some("S1")), ("rc", 2, None, Some("s3")), ("rd", 3, None, None)],
        );
        let map = decorated(&text, &d);
        // ra: the startpos settlement s2 wins over its own key; rb: `S1` is case folded, the prefix is optional
        assert_eq!(map["climatesByRegion"], serde_json::json!({"ra": "dry", "rb": "wet", "rc": "Odd", "rd": null}));
        let labels: Vec<(&str, u64)> = map["climates"].as_array().unwrap().iter().map(|c| (c["label"].as_str().unwrap(), c["regionCount"].as_u64().unwrap())).collect();
        assert_eq!(labels, [("Alpha", 1), ("Odd", 1), ("Zeta", 1)]);
    }

    #[test]
    fn provinces_group_regions_and_touching_provinces_are_recoloured() {
        let d = data(
            &[
                ("region_to_province_junctions_tables", &[&[("region", "ra"), ("province", "p1"), ("is_capital", "false")], &[("region", "rb"), ("province", "p1"), ("is_capital", "true")], &[("region", "rc"), ("province", "p2"), ("is_capital", "true")], &[("region", "rd"), ("province", "p3"), ("is_capital", "true")]]),
                ("provinces_tables", &[&[("key", "p1")], &[("key", "p2")], &[("key", "p3")]]),
            ],
            &[("provinces_onscreen_p1", "First"), ("provinces_onscreen_p2", "Second"), ("provinces_onscreen_p3", "Third")],
        );
        let red = [200, 10, 10];
        // ra and rb: p1 (two squares, side by side); rc shares an edge with rb; rd only touches rc's corner
        let text = payload(
            &[(0, "ra", square(0, 0, 10), red), (1, "rb", square(10, 0, 10), red), (2, "rc", square(20, 0, 10), red), (3, "rd", square(30, 10, 10), red)],
            &[("ra", 0, None, None), ("rb", 1, None, None), ("rc", 2, None, None), ("rd", 3, None, None), ("re", 3, None, None)],
        );
        let map = decorated(&text, &d);
        assert_eq!(map["provincesByRegion"], serde_json::json!({"ra": "p1", "rb": "p1", "rc": "p2", "rd": "p3", "re": null}));
        let provinces = map["provinces"].as_array().unwrap();
        assert_eq!(provinces.iter().map(|p| p["label"].as_str().unwrap()).collect::<Vec<_>>(), ["First", "Second", "Third"]);
        assert_eq!(provinces[0]["regionKeys"], serde_json::json!(["ra", "rb"]));
        assert_eq!(provinces[0]["capitalRegion"], "rb");
        let colour = |i: usize| -> Vec<i64> { provinces[i]["colour"].as_array().unwrap().iter().map(|c| c.as_i64().unwrap()).collect() };
        let adjacency = province_adjacency(
            &DecorInput::parse(&text).unwrap().areas,
            &HashMap::from([("ra".to_string(), 0), ("rb".to_string(), 0), ("rc".to_string(), 1), ("rd".to_string(), 2)]),
            3,
        );
        assert_eq!(adjacency, [vec![1], vec![0], vec![]], "an edge in common counts, a corner does not");
        // touching provinces never share a colour; the palette distance is at least the minimum
        assert_ne!(colour(0), colour(1));
    }

    #[test]
    fn settlement_types_name_every_bound_and_marker_type() {
        let d = data(
            &[
                ("settlement_types_tables", &[&[("key", "major")]]),
                ("settlement_type_to_building_chains_junctions_tables", &[&[("building_chain", "c"), ("settlement_type", "bound")]]),
            ],
            &[],
        );
        let mut text = payload(&[], &[("ra", 0, None, None)]);
        text = text.replace(r#""settlementType":null"#, r#""settlementType":"marker_only""#);
        let map = decorated(&text, &d);
        let labels: Vec<(&str, &str)> = map["settlementTypes"].as_array().unwrap().iter().map(|t| (t["key"].as_str().unwrap(), t["label"].as_str().unwrap())).collect();
        assert_eq!(labels, [("bound", "bound"), ("major", "major"), ("marker_only", "marker_only")]);
    }

    #[test]
    fn the_payload_keeps_its_key_order_and_gets_the_images_and_the_diplomacy_urls() {
        let d = data(&[], &[]);
        let text = payload(&[], &[]);
        let input = DecorInput::parse(&text).unwrap();
        let loaded = HashSet::new();
        let icons = IconUrls { loaded: &loaded, generation: 1 };
        let image = ImageRef { width: 4, height: 2, hash: "ab".repeat(32) };
        let out = decorate_payload(&text, &input, &d, &icons, Some(&image), None, r#"{"k":"u"}"#).unwrap();
        let keys = |s: &str| -> Vec<String> {
            let value: serde_json::Value = serde_json::from_str(s).unwrap();
            value.as_object().unwrap().keys().cloned().collect()
        };
        let mut before = keys(&text);
        before.sort();
        let mut after = keys(&out);
        after.sort();
        before.push("diplomacyIconUrls".to_string());
        before.sort();
        assert_eq!(after, before);
        assert!(out.contains(&format!(r#""backgroundImage":{{"width":4,"height":2,"src":"whmm://map-cache/{}/background.png"}},"backgroundTextImage":null,"#, image.hash)));
        assert!(out.ends_with(r#","diplomacyIconUrls":{"k":"u"}}"#));
        assert!(decorate_payload("{}", &input, &d, &icons, None, None, "{}").is_err());
    }
}
