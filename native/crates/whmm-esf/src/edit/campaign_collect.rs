//! Port of `collect` and `collectGarrisonReferences` of `tools/esf/src/edit/applyCampaignEdits.ts`: one streaming
//! pass that records every value the campaign edits touch together with its byte span.

use std::collections::{HashMap, HashSet};

use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::error::Result;
use crate::scalar::{self, Ty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

fn span(value: &Value) -> Span {
    Span { start: value.start, end: value.end }
}

#[derive(Debug, Clone, Copy)]
pub struct Sv<T> {
    pub span: Span,
    pub value: T,
}

#[derive(Debug, Default)]
pub struct CharInfo {
    pub u32s: Vec<u32>,
    pub ty: String,
    pub direct_u16s: Vec<u32>,
    pub loco_coord: Option<(Span, f64, f64)>,
    pub loco_u16s: Vec<Sv<u32>>,
    pub los: Vec<(Span, f64, f64)>,
}

#[derive(Debug, Default)]
pub struct UnitInfo {
    pub u32s: Vec<u32>,
    pub u32_spans: Vec<Span>,
    pub rank: Option<Sv<u8>>,
}

#[derive(Debug, Default)]
pub struct ForceInfo {
    pub u32s: Vec<u32>,
    pub ty: String,
    pub units: Vec<UnitInfo>,
}

#[derive(Debug)]
pub struct DiploBlock {
    pub other: f64,
    pub stance: Option<(Span, String)>,
    pub access: Option<Sv<i32>>,
    /// [6]: turn this faction became the other's vassal; [7]: turn it became the other's master.
    pub vassal_since: Option<Sv<i32>>,
    pub master_since: Option<Sv<i32>>,
    pub codes: Option<(Span, Vec<u32>)>,
}

#[derive(Debug, Default)]
pub struct FactionInfo {
    pub id: Option<u32>,
    pub key: String,
    /// Start offsets of the first CHARACTER_ARRAY / ARMY_ARRAY records directly under this FACTION (garrison moves).
    pub char_array_start: Option<usize>,
    pub army_array_start: Option<usize>,
    pub chars: Vec<CharInfo>,
    pub forces: Vec<ForceInfo>,
    pub diplo: Vec<DiploBlock>,
}

#[derive(Debug, Default)]
pub struct SlotInfo {
    pub strings: Vec<String>,
    pub building: Option<(Span, String)>,
    pub base_id: Option<Sv<u32>>,
    pub base_floats: Vec<Sv<f64>>,
}

#[derive(Debug, Default)]
pub struct RegionInfo {
    pub strings: Vec<String>,
    pub bools: Vec<bool>,
    pub slots: Vec<SlotInfo>,
    /// Direct u32 values (first five): [0] region id, [3] owner faction id.
    pub u32s: Vec<Sv<u32>>,
    /// GARRISON_RESIDENCE direct value [6]: id of the garrison MILITARY_FORCE (0 when absent).
    pub garrison_force: f64,
}

/// Index into [`Collected::lists`]; the TypeScript code mutates and compares these by object identity.
pub type ListId = usize;

/// A sorted-or-appended id list stored as an array value (width by marker).
#[derive(Debug, Clone)]
pub struct IdList {
    pub span: Span,
    pub marker: u8,
    pub values: Vec<u32>,
}

#[derive(Debug)]
pub struct ProvinceManager {
    pub province: i64,
    pub id: f64,
    pub faction: f64,
    pub regions: Option<ListId>,
}

#[derive(Debug, Default)]
pub struct CaiInfo {
    pub faction_owners: Vec<f64>,
    pub settlement_regions: Vec<f64>,
    pub settlement_owners: Vec<Sv<f64>>,
    /// (id, force)
    pub mobiles: Vec<(f64, f64)>,
    pub mobile_bdi: Vec<f64>,
    pub mobile_owners: Vec<Span>,
    pub character_ids: Vec<f64>,
    pub character_owners: Vec<Span>,
    pub faction_lists: HashMap<i64, HashMap<u32, ListId>>,
    pub region_bdi: Vec<f64>,
    pub region_of_region: Vec<f64>,
    /// (fpm, regions)
    pub faction_provinces: Vec<(f64, Option<ListId>)>,
}

#[derive(Debug, Clone)]
pub struct FamilyEntry {
    pub char_id: u32,
    pub ty: String,
}

#[derive(Default)]
pub struct Collected {
    pub factions: Vec<FactionInfo>,
    pub families: HashMap<u32, FamilyEntry>,
    pub regions: Vec<RegionInfo>,
    pub queue_building_counter: Option<Sv<u32>>,
    pub province_managers: Vec<ProvinceManager>,
    pub cai: CaiInfo,
    pub lists: Vec<IdList>,
}

/// Bytes per element of the id-list array markers (the 3-byte form is big-endian, the others little-endian).
pub fn id_list_width(marker: u8) -> Option<usize> {
    match marker {
        0x56 => Some(1),
        0x57 => Some(2),
        0x58 => Some(3),
        0x48 => Some(4),
        _ => None,
    }
}

/// Array marker of the u32 code list closing each OLD_DIPLOMACY_RELATIONSHIP block.
pub const DIPLO_CODES_MARKER: u8 = 0x4f;
const DIPLO_GROUP_SIZE: usize = 15;
/// Index of the next-building-id counter among the direct values of CAMPAIGN_COMMAND_QUEUE_INDEX_TABLES.
const QUEUE_BUILDING_ID_INDEX: usize = 5;

fn up<'s>(stack: &[&'s str], back: usize) -> Option<&'s str> {
    stack.len().checked_sub(back).map(|i| stack[i])
}

struct Collector<'b> {
    buf: &'b [u8],
    out: Collected,
    faction: Option<FactionInfo>,
    character: Option<CharInfo>,
    force: Option<ForceInfo>,
    unit: Option<UnitInfo>,
    family: Option<(Option<u32>, Option<u32>, Vec<String>)>,
    region: Option<RegionInfo>,
    slot: Option<SlotInfo>,
    counters: Vec<u32>,
    province_index: i64,
    cai_faction_index: i64,
    diplo_index: usize,
    queue_index: usize,
}

impl Collector<'_> {
    /// `list()` of the TypeScript collector: the id list an array value holds, when its marker and size fit.
    fn list(&mut self, value: &Value) -> Option<ListId> {
        if value.kind != ValueKind::Array {
            return None;
        }
        let width = id_list_width(value.marker)?;
        let (start, end) = value.payload;
        if (end - start) % width != 0 {
            return None;
        }
        let payload = &self.buf[start..end];
        let values = payload
            .chunks(width)
            .map(|c| match width {
                3 => ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32,
                1 => c[0] as u32,
                2 => u16::from_le_bytes([c[0], c[1]]) as u32,
                _ => u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
            })
            .collect();
        self.out.lists.push(IdList { span: span(value), marker: value.marker, values });
        Some(self.out.lists.len() - 1)
    }
}

impl Visitor for Collector<'_> {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = up(stack, 1);
        self.counters.push(0);
        if record.name == "PROVINCE" && parent == Some("PROVINCE_ARRAY") {
            self.province_index += 1;
        }
        if record.name == "FACTION_PROVINCE_MANAGER" && parent == Some("FACTION_PROVINCE_MANAGER_ARRAY") {
            self.out.province_managers.push(ProvinceManager {
                province: self.province_index,
                id: -1.0,
                faction: -1.0,
                regions: None,
            });
        }
        if record.name == "CAI_FACTION" && parent == Some("CAI_WORLD_FACTIONS") {
            self.cai_faction_index += 1;
        }
        if record.name == "CAI_FACTION_PROVINCE" && parent == Some("CAI_FACTION_PROVINCES") {
            self.out.cai.faction_provinces.push((-1.0, None));
        }
        if record.name == "CAI_RESOURCE_MOBILE" && parent == Some("CAI_WORLD_RESOURCE_MOBILES") {
            self.out.cai.mobiles.push((-1.0, -1.0));
        }
        match record.name {
            "FACTION" => {
                if parent == Some("FACTION_ARRAY") && up(stack, 2) == Some("WORLD") {
                    self.faction = Some(FactionInfo::default());
                    self.diplo_index = 0;
                }
            }
            "CHARACTER_ARRAY" | "ARMY_ARRAY" => {
                if parent == Some("FACTION") {
                    if let Some(faction) = self.faction.as_mut() {
                        let slot =
                            if record.name == "CHARACTER_ARRAY" { &mut faction.char_array_start } else { &mut faction.army_array_start };
                        slot.get_or_insert(record.start_offset);
                    }
                }
            }
            "CHARACTER" => {
                if self.faction.is_some() && parent == Some("CHARACTER_ARRAY") {
                    self.character = Some(CharInfo::default());
                }
            }
            "MILITARY_FORCE" => {
                if self.faction.is_some() && parent == Some("ARMY_ARRAY") {
                    self.force = Some(ForceInfo::default());
                }
            }
            "UNIT" => {
                if self.force.is_some() && parent == Some("UNITS_ARRAY") && up(stack, 2) == Some("UNIT_CONTAINER") {
                    self.unit = Some(UnitInfo::default());
                }
            }
            "FAMILY_MEMBER" => {
                if parent == Some("FAMILY_TREE") {
                    self.family = Some((None, None, Vec::new()));
                }
            }
            "REGION" => {
                if parent == Some("REGIONS_ARRAY") {
                    self.region = Some(RegionInfo::default());
                }
            }
            "CAMPAIGN_COMMAND_QUEUE_INDEX_TABLES" => self.queue_index = 0,
            "REGION_SLOT" => {
                if self.region.is_some() && parent == Some("REGION_SLOT_ARRAY") {
                    self.slot = Some(SlotInfo::default());
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = up(stack, 1);
        self.counters.pop();
        match record.name {
            "FACTION" => {
                if self.faction.is_some() && parent == Some("FACTION_ARRAY") {
                    self.out.factions.push(self.faction.take().unwrap());
                }
            }
            "CHARACTER" => {
                if let (Some(faction), Some(_)) = (self.faction.as_mut(), self.character.as_ref()) {
                    if parent == Some("CHARACTER_ARRAY") {
                        faction.chars.push(self.character.take().unwrap());
                    }
                }
            }
            "MILITARY_FORCE" => {
                if let (Some(faction), Some(_)) = (self.faction.as_mut(), self.force.as_ref()) {
                    if parent == Some("ARMY_ARRAY") {
                        faction.forces.push(self.force.take().unwrap());
                    }
                }
            }
            "UNIT" => {
                if let (Some(force), Some(_)) = (self.force.as_mut(), self.unit.as_ref()) {
                    if parent == Some("UNITS_ARRAY") {
                        force.units.push(self.unit.take().unwrap());
                    }
                }
            }
            "FAMILY_MEMBER" => {
                if self.family.is_some() && parent == Some("FAMILY_TREE") {
                    let (id, char_id, ascii) = self.family.take().unwrap();
                    if let (Some(id), Some(char_id)) = (id, char_id) {
                        if let Some(ty) = ascii.get(2).filter(|s| !s.is_empty()) {
                            self.out.families.insert(id, FamilyEntry { char_id, ty: ty.clone() });
                        }
                    }
                }
            }
            "REGION" => {
                if self.region.is_some() && parent == Some("REGIONS_ARRAY") {
                    self.out.regions.push(self.region.take().unwrap());
                }
            }
            "REGION_SLOT" => {
                if let (Some(region), Some(_)) = (self.region.as_mut(), self.slot.as_ref()) {
                    if parent == Some("REGION_SLOT_ARRAY") {
                        region.slots.push(self.slot.take().unwrap());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let parent = up(stack, 1);
        let grand = up(stack, 2);
        let k = match self.counters.last_mut() {
            Some(counter) => {
                let k = *counter;
                *counter += 1;
                k
            }
            None => 0,
        };
        let ty = scalar::ty(value);
        let num: Option<f64> = if value.kind == ValueKind::Array { None } else { scalar::number(self.buf, value) };
        let text = || scalar::ascii_text(value).to_string();

        if parent == Some("FACTION_PROVINCE_MANAGER") && grand == Some("FACTION_PROVINCE_MANAGER_ARRAY") {
            if let Some(last) = self.out.province_managers.len().checked_sub(1) {
                if k == 0 && num.is_some() {
                    self.out.province_managers[last].id = num.unwrap();
                } else if k == 1 && num.is_some() {
                    self.out.province_managers[last].faction = num.unwrap();
                } else if k == 2 {
                    let list = self.list(value);
                    self.out.province_managers[last].regions = list;
                }
            }
        } else if parent == Some("OWNED_DIRECT") && k == 0 && num.is_some() {
            let n = num.unwrap();
            match grand {
                Some("CAI_WORLD_FACTIONS") => self.out.cai.faction_owners.push(n),
                Some("CAI_WORLD_SETTLEMENTS") => self.out.cai.settlement_owners.push(Sv { span: span(value), value: n }),
                Some("CAI_WORLD_RESOURCE_MOBILES") => self.out.cai.mobile_owners.push(span(value)),
                _ => {}
            }
        } else if parent == Some("OWNED_INDIRECT") && grand == Some("CAI_WORLD_CHARACTERS") && k == 0 {
            self.out.cai.character_owners.push(span(value));
        } else if parent == Some("CAI_SETTLEMENT") && grand == Some("CAI_WORLD_SETTLEMENTS") && k == 2 && num.is_some() {
            self.out.cai.settlement_regions.push(num.unwrap());
        } else if parent == Some("CAI_RESOURCE_MOBILE") && grand == Some("CAI_WORLD_RESOURCE_MOBILES") && num.is_some() {
            if let Some(m) = self.out.cai.mobiles.last_mut() {
                if k == 0 {
                    m.0 = num.unwrap();
                } else if k == 11 {
                    m.1 = num.unwrap();
                }
            }
        } else if parent == Some("CAI_BDI_COMPONENT") && k == 0 && num.is_some() {
            match grand {
                Some("CAI_WORLD_RESOURCE_MOBILES") => self.out.cai.mobile_bdi.push(num.unwrap()),
                Some("CAI_WORLD_REGIONS") => self.out.cai.region_bdi.push(num.unwrap()),
                _ => {}
            }
        } else if parent == Some("CAI_CHARACTER") && grand == Some("CAI_WORLD_CHARACTERS") && k == 3 && num.is_some() {
            self.out.cai.character_ids.push(num.unwrap());
        } else if parent == Some("CAI_REGION") && grand == Some("CAI_WORLD_REGIONS") && k == 10 && num.is_some() {
            self.out.cai.region_of_region.push(num.unwrap());
        } else if parent == Some("CAI_FACTION") && grand == Some("CAI_WORLD_FACTIONS") && (k == 0 || k == 3 || k == 4) {
            if let Some(list) = self.list(value) {
                self.out.cai.faction_lists.entry(self.cai_faction_index).or_default().insert(k, list);
            }
        } else if parent == Some("CAI_FACTION_PROVINCE") && grand == Some("CAI_FACTION_PROVINCES") {
            if self.out.cai.faction_provinces.is_empty() {
                // `fp.fpm = ...` on undefined would throw in JavaScript; the record start always pushes one first.
            } else {
                let last = self.out.cai.faction_provinces.len() - 1;
                if k == 0 && num.is_some() {
                    self.out.cai.faction_provinces[last].0 = num.unwrap();
                } else if k == 2 {
                    let list = self.list(value);
                    self.out.cai.faction_provinces[last].1 = list;
                }
            }
        } else if parent == Some("GARRISON_RESIDENCE") && k == 6 && num.is_some() {
            if let Some(region) = self.region.as_mut() {
                region.garrison_force = num.unwrap();
            }
        }

        if parent == Some("OLD_DIPLOMACY_RELATIONSHIP")
            && up(stack, 2) == Some("OLD_DIPLOMACY_MANAGER")
            && self.faction.is_some()
        {
            let at = self.diplo_index % DIPLO_GROUP_SIZE;
            self.diplo_index += 1;
            let faction = self.faction.as_mut().unwrap();
            if at == 0 {
                let other = if value.kind != ValueKind::Array {
                    num.unwrap_or_else(|| match ty {
                        Ty::Bool => {
                            if scalar::boolean(value) {
                                1.0
                            } else {
                                0.0
                            }
                        }
                        _ => f64::NAN,
                    })
                } else {
                    -1.0
                };
                faction.diplo.push(DiploBlock {
                    other,
                    stance: None,
                    access: None,
                    vassal_since: None,
                    master_since: None,
                    codes: None,
                });
            }
            if let Some(block) = faction.diplo.last_mut() {
                if at == 2 && ty == Ty::Ascii {
                    block.stance = Some((span(value), text()));
                } else if (at == 6 || at == 7) && ty == Ty::I32 {
                    let entry = Sv { span: span(value), value: num.unwrap_or(0.0) as i32 };
                    if at == 6 {
                        block.vassal_since = Some(entry);
                    } else {
                        block.master_since = Some(entry);
                    }
                } else if at == 12 && ty == Ty::I32 {
                    block.access = Some(Sv { span: span(value), value: num.unwrap_or(0.0) as i32 });
                } else if at == 14 && value.kind == ValueKind::Array {
                    let (start, end) = value.payload;
                    if (end - start) % 4 == 0 && value.marker == DIPLO_CODES_MARKER {
                        let values = self.buf[start..end]
                            .chunks(4)
                            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                            .collect();
                        block.codes = Some((span(value), values));
                    }
                }
            }
            return Ok(());
        }
        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let n = || num.unwrap_or(f64::NAN);
        match parent {
            Some("FACTION") => {
                if let Some(faction) = self.faction.as_mut() {
                    if up(stack, 2) == Some("FACTION_ARRAY") {
                        if ty == Ty::U32 && faction.id.is_none() {
                            faction.id = Some(value.num);
                        } else if ty == Ty::Ascii && faction.key.is_empty() {
                            faction.key = text();
                        }
                    }
                }
            }
            Some("CHARACTER") => {
                if let (Some(character), Some(_)) = (self.character.as_mut(), self.faction.as_ref()) {
                    if ty == Ty::U32 {
                        character.u32s.push(value.num);
                    } else if ty == Ty::U16 {
                        character.direct_u16s.push(n() as u32);
                    } else if ty == Ty::Ascii && character.ty.is_empty() {
                        character.ty = text();
                    }
                }
            }
            Some("LOCOMOTABLE") => {
                if let Some(character) = self.character.as_mut() {
                    if up(stack, 2) == Some("CHARACTER") {
                        if ty == Ty::Coord2d && character.loco_coord.is_none() {
                            let (x, y) = scalar::coord2d(self.buf, value).unwrap_or((0.0, 0.0));
                            character.loco_coord = Some((span(value), x, y));
                        } else if ty == Ty::U16 && character.loco_u16s.len() < 2 {
                            character.loco_u16s.push(Sv { span: span(value), value: n() as u32 });
                        }
                    }
                }
            }
            Some("LINE_OF_SIGHT") => {
                if let Some(character) = self.character.as_mut() {
                    if up(stack, 2) == Some("CHARACTER") && ty == Ty::Coord2d && character.los.len() < 2 {
                        let (x, y) = scalar::coord2d(self.buf, value).unwrap_or((0.0, 0.0));
                        character.los.push((span(value), x, y));
                    }
                }
            }
            Some("MILITARY_FORCE") => {
                if let Some(force) = self.force.as_mut() {
                    if ty == Ty::U32 && force.u32s.len() < 2 {
                        force.u32s.push(value.num);
                    } else if ty == Ty::Ascii && force.ty.is_empty() {
                        force.ty = text();
                    }
                }
            }
            Some("UNIT") => {
                if let Some(unit) = self.unit.as_mut() {
                    if ty == Ty::U32 && unit.u32s.len() < 5 {
                        unit.u32s.push(value.num);
                        unit.u32_spans.push(span(value));
                    } else if ty == Ty::U8 && unit.rank.is_none() {
                        unit.rank = Some(Sv { span: span(value), value: n() as u8 });
                    }
                }
            }
            Some("FAMILY_MEMBER") => {
                if let Some(family) = self.family.as_mut() {
                    if ty == Ty::U32 && family.0.is_none() {
                        family.0 = Some(value.num);
                    }
                }
            }
            Some("CHARACTER_DETAILS") => {
                if let Some(family) = self.family.as_mut() {
                    if ty == Ty::U32 && family.1.is_none() {
                        family.1 = Some(value.num);
                    } else if ty == Ty::Ascii {
                        family.2.push(text());
                    }
                }
            }
            Some("REGION") => {
                if let Some(region) = self.region.as_mut() {
                    if ty == Ty::U32 && region.u32s.len() < 5 {
                        region.u32s.push(Sv { span: span(value), value: value.num });
                    }
                    if ty == Ty::Ascii {
                        region.strings.push(text());
                    } else if ty == Ty::Bool {
                        region.bools.push(scalar::boolean(value));
                    }
                }
            }
            Some("REGION_SLOT") => {
                if let Some(slot) = self.slot.as_mut() {
                    if ty == Ty::Ascii {
                        slot.strings.push(text());
                    }
                }
            }
            Some("BUILDING_BASE") => {
                if let Some(slot) = self.slot.as_mut() {
                    if slot.building.is_none() {
                        if ty == Ty::Ascii {
                            slot.building = Some((span(value), text()));
                        } else if ty == Ty::U32 && slot.base_id.is_none() {
                            slot.base_id = Some(Sv { span: span(value), value: value.num });
                        }
                    } else if ty == Ty::F32 && slot.base_floats.len() < 2 {
                        slot.base_floats.push(Sv { span: span(value), value: n() });
                    }
                }
            }
            Some("CAMPAIGN_COMMAND_QUEUE_INDEX_TABLES") => {
                if up(stack, 2) == Some("CAMPAIGN_MODEL") {
                    if self.queue_index == QUEUE_BUILDING_ID_INDEX && ty == Ty::U32 {
                        self.out.queue_building_counter = Some(Sv { span: span(value), value: value.num });
                    }
                    self.queue_index += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// `collect`.
pub fn collect(buf: &[u8], record_names_offset: usize, tables: &StringTables) -> Result<Collected> {
    let mut collector = Collector {
        buf,
        out: Collected::default(),
        faction: None,
        character: None,
        force: None,
        unit: None,
        family: None,
        region: None,
        slot: None,
        counters: Vec::new(),
        province_index: -1,
        cai_faction_index: -1,
        diplo_index: 0,
        queue_index: 0,
    };
    walk_nodes(buf, record_names_offset, tables, &mut collector)?;
    Ok(collector.out)
}

/// An ascii value inside a garrison's records; `owner` is the force id, or minus the family-member id.
#[derive(Debug, Clone)]
pub struct GarrisonAscii {
    pub span: Span,
    pub text: String,
    pub owner: i64,
}

#[derive(Debug, Clone)]
pub struct GarrisonHistory {
    pub span: Span,
    pub value: u32,
    pub owner: i64,
}

struct Frame {
    direct: u32,
}

struct GarrisonCollector<'a> {
    force_ids: &'a HashSet<u32>,
    family_ids: &'a HashSet<u32>,
    frames: Vec<Frame>,
    force_depth: isize,
    family_depth: isize,
    current_force: i64,
    current_family: i64,
    ascii: Vec<GarrisonAscii>,
    history: Vec<GarrisonHistory>,
}

impl Visitor for GarrisonCollector<'_> {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        self.frames.push(Frame { direct: 0 });
        let parent = up(stack, 1);
        if record.name == "MILITARY_FORCE" && parent == Some("ARMY_ARRAY") {
            self.force_depth = self.frames.len() as isize - 1;
        }
        if record.name == "FAMILY_MEMBER" && parent == Some("FAMILY_TREE") {
            self.family_depth = self.frames.len() as isize - 1;
        }
        Ok(())
    }

    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.pop();
        if self.force_depth == self.frames.len() as isize {
            self.force_depth = -1;
            self.current_force = -1;
        }
        if self.family_depth == self.frames.len() as isize {
            self.family_depth = -1;
            self.current_family = -1;
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(frame) = self.frames.last_mut() else { return Ok(()) };
        let k = frame.direct;
        frame.direct += 1;
        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let ty = scalar::ty(value);
        let at_depth = self.frames.len() as isize - 1;
        if self.force_depth >= 0 && at_depth == self.force_depth && k == 0 && ty == Ty::U32 {
            self.current_force = if self.force_ids.contains(&value.num) { value.num as i64 } else { -1 };
        }
        if self.family_depth >= 0 && at_depth == self.family_depth && k == 0 && ty == Ty::U32 {
            self.current_family = if self.family_ids.contains(&value.num) { value.num as i64 } else { -1 };
        }
        if self.force_depth >= 0 && self.current_force >= 0 {
            if ty == Ty::Ascii {
                self.ascii.push(GarrisonAscii {
                    span: span(value),
                    text: scalar::ascii_text(value).to_string(),
                    owner: self.current_force,
                });
            } else if ty == Ty::U32 && up(stack, 1) == Some("UNIT_HISTORY") && k == 0 {
                self.history.push(GarrisonHistory { span: span(value), value: value.num, owner: self.current_force });
            }
        }
        if self.family_depth >= 0 && self.current_family >= 0 && ty == Ty::Ascii {
            self.ascii.push(GarrisonAscii {
                span: span(value),
                text: scalar::ascii_text(value).to_string(),
                owner: -self.current_family,
            });
        }
        Ok(())
    }
}

/// `collectGarrisonReferences`.
pub fn collect_garrison_references(
    buf: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    force_ids: &HashSet<u32>,
    family_ids: &HashSet<u32>,
) -> Result<(Vec<GarrisonAscii>, Vec<GarrisonHistory>)> {
    let mut collector = GarrisonCollector {
        force_ids,
        family_ids,
        frames: Vec::new(),
        force_depth: -1,
        family_depth: -1,
        current_force: -1,
        current_family: -1,
        ascii: Vec::new(),
        history: Vec::new(),
    };
    walk_nodes(buf, record_names_offset, tables, &mut collector)?;
    Ok((collector.ascii, collector.history))
}
