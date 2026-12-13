//! Port of `tools/esf/src/extract/campaignState.ts`: region owners and building slots, characters with their armies
//! and the decodable diplomacy of a decompressed CAMPAIGN_STARTPOS / CAMPAIGN_SAVE_GAME ESF.

use std::collections::{HashMap, HashSet};
use std::io;

use crate::caab::{
    parse_tables_for, read_caab_header, walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor,
};
use crate::error::Result;
use crate::scalar::{self, Ty};

/// `io::Write` over a `String`; `serde_json` only writes whole UTF-8 fragments.
struct StrWriter<'a>(&'a mut String);

impl io::Write for StrWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = std::str::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        self.0.push_str(text);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Appends a JSON string literal.
fn write_str(out: &mut String, text: &str) {
    // Serialising a `str` cannot fail.
    let _ = serde_json::to_writer(StrWriter(out), text);
}

/// Appends a number as `JSON.stringify` does: `Number::toString` text (so `-0` is "0" and large or tiny magnitudes use
/// the exponent form), non-finite values as `null`.
fn write_num(out: &mut String, value: f64) {
    if value.is_finite() {
        out.push_str(&crate::js::js_num_str(value));
    } else {
        out.push_str("null");
    }
}

fn write_str_array(out: &mut String, items: &[String]) {
    let _ = serde_json::to_writer(StrWriter(out), items);
}

const SCALING_SKILL: &str = "wh3_main_skill_agent_action_success_scaling";
const MAX_UNITS: usize = 20;
const OLD_GROUP_SIZE: usize = 15;
/// Off-map position used by the in-game exporter for hidden characters.
pub const OFF_MAP: u32 = 65535;
const DIPLO_CODE_NON_AGGRESSION: u32 = 1659;
const DIPLO_CODE_TRADE: u32 = 4051;
const HIDDEN_FORCE_TYPES: [&str; 1] = ["CHAOTIC_PLAN_SCHEMERS"];

#[derive(Debug, Clone, PartialEq)]
pub struct BuildingSlot {
    pub building: String,
    pub r#type: String,
    pub template: String,
    pub resource_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateRegion {
    pub faction: Option<String>,
    pub buildings: Option<Vec<BuildingSlot>>,
    pub region: String,
    pub settlement_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateUnit {
    pub id: u32,
    pub xp: u8,
    pub health: f64,
    pub unit_key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateCharacter {
    pub y: u32,
    pub x: u32,
    pub subtype: String,
    pub id: u32,
    pub rank: u32,
    pub units: Option<Vec<StateUnit>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StateDiplomacy {
    pub mil_ally: Vec<String>,
    pub non_aggression: Vec<String>,
    pub trade: Vec<String>,
    pub war: Vec<String>,
    pub vassals: Vec<String>,
    pub mil_access: Vec<String>,
    pub def_ally: Vec<String>,
}

impl StateDiplomacy {
    /// The seven lists in the order `Object.entries` yields them.
    pub fn entries(&self) -> [(&'static str, &Vec<String>); 7] {
        [
            ("mil_ally", &self.mil_ally),
            ("non_aggression", &self.non_aggression),
            ("trade", &self.trade),
            ("war", &self.war),
            ("vassals", &self.vassals),
            ("mil_access", &self.mil_access),
            ("def_ally", &self.def_ally),
        ]
    }

    pub fn list_mut(&mut self, field: &str) -> &mut Vec<String> {
        match field {
            "mil_ally" => &mut self.mil_ally,
            "non_aggression" => &mut self.non_aggression,
            "trade" => &mut self.trade,
            "war" => &mut self.war,
            "vassals" => &mut self.vassals,
            "mil_access" => &mut self.mil_access,
            _ => &mut self.def_ally,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateFaction {
    pub faction: String,
    pub chars: Vec<StateCharacter>,
    pub diplo: StateDiplomacy,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CampaignState {
    pub campaign_key: Option<String>,
    pub regions: Vec<StateRegion>,
    pub faction_to_chars: Vec<StateFaction>,
    pub warnings: Vec<String>,
}

impl CampaignState {
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(1 << 20);
        out.push_str("{\"campaignKey\":");
        match &self.campaign_key {
            Some(key) => write_str(&mut out, key),
            None => out.push_str("null"),
        }
        out.push(',');
        self.write_regions_and_chars(&mut out);
        out.push_str(",\"warnings\":");
        write_str_array(&mut out, &self.warnings);
        out.push('}');
        out
    }

    /// `JSON.stringify({ regions, faction_to_chars })`, the text `readSaveForMap` returns: no `campaignKey`, no
    /// `warnings`, numbers as JavaScript prints them.
    pub fn to_map_json(&self) -> String {
        let mut out = String::with_capacity(1 << 20);
        out.push('{');
        self.write_regions_and_chars(&mut out);
        out.push('}');
        out
    }

    fn write_regions_and_chars(&self, out: &mut String) {
        out.push_str("\"regions\":[");
        for (index, region) in self.regions.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"faction\":");
            match &region.faction {
                Some(faction) => write_str(out, faction),
                None => out.push_str("null"),
            }
            out.push_str(",\"buildings\":");
            match &region.buildings {
                None => out.push_str("null"),
                Some(buildings) => {
                    out.push('[');
                    for (i, slot) in buildings.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        out.push_str("{\"building\":");
                        write_str(out, &slot.building);
                        out.push_str(",\"type\":");
                        write_str(out, &slot.r#type);
                        out.push_str(",\"template\":");
                        write_str(out, &slot.template);
                        if let Some(resource) = &slot.resource_key {
                            out.push_str(",\"resource_key\":");
                            write_str(out, resource);
                        }
                        out.push('}');
                    }
                    out.push(']');
                }
            }
            out.push_str(",\"region\":");
            write_str(out, &region.region);
            out.push_str(",\"settlement_type\":");
            write_str(out, &region.settlement_type);
            out.push('}');
        }
        out.push_str("],\"faction_to_chars\":[");
        for (index, faction) in self.faction_to_chars.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"faction\":");
            write_str(out, &faction.faction);
            out.push_str(",\"chars\":[");
            for (i, c) in faction.chars.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&format!(
                    "{{\"y\":{},\"x\":{},\"subtype\":",
                    c.y, c.x
                ));
                write_str(out, &c.subtype);
                out.push_str(&format!(",\"id\":{},\"rank\":{}", c.id, c.rank));
                if let Some(units) = &c.units {
                    out.push_str(",\"units\":[");
                    for (u, unit) in units.iter().enumerate() {
                        if u > 0 {
                            out.push(',');
                        }
                        out.push_str(&format!("{{\"id\":{},\"xp\":{},\"health\":", unit.id, unit.xp));
                        write_num(out, unit.health);
                        out.push_str(",\"unit_key\":");
                        write_str(out, &unit.unit_key);
                        out.push('}');
                    }
                    out.push(']');
                }
                out.push('}');
            }
            out.push_str("],\"diplo\":{");
            for (i, (name, list)) in faction.diplo.entries().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_str(out, name);
                out.push(':');
                write_str_array(out, list);
            }
            out.push_str("}}");
        }
        out.push(']');
    }
}

/// `OLD_DIPLOMACY_RELATIONSHIP` direct value, reduced to what the grouping reads.
#[derive(Clone, Copy)]
enum OldVal {
    U32(u32),
    Ascii(Option<u32>),
    I32(i32),
    /// Array payload range.
    Array(usize, usize),
    Other,
}

#[derive(Default)]
struct FactionAcc {
    id: Option<u32>,
    key: String,
    chars: Vec<CharAcc>,
    forces: Vec<ForceAcc>,
    old_vals: Vec<OldVal>,
}

#[derive(Default)]
struct CharAcc {
    u32s: Vec<u32>,
    r#type: String,
    x: Option<u32>,
    y: Option<u32>,
    u16s: u32,
    direct_u16s: Vec<u32>,
}

#[derive(Default)]
struct ForceAcc {
    u32s: Vec<u32>,
    r#type: String,
    units: Vec<UnitAcc>,
}

#[derive(Default)]
struct UnitAcc {
    key: String,
    u32s: Vec<u32>,
    rank: Option<u8>,
}

#[derive(Default)]
struct FamilyAcc {
    family_id: Option<u32>,
    detail_u32: Option<u32>,
    detail_ascii: Vec<String>,
    scaling: Option<u32>,
}

#[derive(Default)]
struct SlotAcc {
    strings: Vec<String>,
    building: Option<String>,
}

#[derive(Default)]
struct RegionAcc {
    u32s: Vec<u32>,
    strings: Vec<String>,
    bools: Vec<bool>,
    slots: Vec<SlotAcc>,
    settlement_strings: Vec<String>,
}

struct FamilyInfo {
    char_id: u32,
    r#type: String,
    subtype: String,
    scaling: Option<u32>,
}

#[derive(Default)]
struct Extractor<'b> {
    buf: &'b [u8],
    preopen_key: Option<String>,
    setup_key: Option<String>,
    factions: Vec<FactionAcc>,
    faction: Option<FactionAcc>,
    character: Option<CharAcc>,
    force: Option<ForceAcc>,
    unit: Option<UnitAcc>,
    family: Option<FamilyAcc>,
    families: HashMap<u32, FamilyInfo>,
    region: Option<RegionAcc>,
    slot: Option<SlotAcc>,
    region_accs: Vec<RegionAcc>,
    skill_name: String,
}

/// `stack[stack.length - back]` (back = 1 is the parent).
fn up<'s>(stack: &[&'s str], back: usize) -> Option<&'s str> {
    stack.len().checked_sub(back).map(|i| stack[i])
}

impl Visitor for Extractor<'_> {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = up(stack, 1);
        match record.name {
            "FACTION" => {
                if parent == Some("FACTION_ARRAY") && up(stack, 2) == Some("WORLD") {
                    self.faction = Some(FactionAcc::default());
                }
            }
            "CHARACTER" => {
                if self.faction.is_some() && parent == Some("CHARACTER_ARRAY") {
                    self.character = Some(CharAcc::default());
                }
            }
            "MILITARY_FORCE" => {
                if self.faction.is_some() && parent == Some("ARMY_ARRAY") {
                    self.force = Some(ForceAcc::default());
                }
            }
            "UNIT" => {
                if self.force.is_some() && parent == Some("UNITS_ARRAY") && up(stack, 2) == Some("UNIT_CONTAINER") {
                    self.unit = Some(UnitAcc::default());
                }
            }
            "FAMILY_MEMBER" => {
                if parent == Some("FAMILY_TREE") {
                    self.family = Some(FamilyAcc::default());
                }
            }
            "REGION" => {
                if parent == Some("REGIONS_ARRAY") {
                    self.region = Some(RegionAcc::default());
                }
            }
            "REGION_SLOT" => {
                if self.region.is_some() && parent == Some("REGION_SLOT_ARRAY") {
                    self.slot = Some(SlotAcc::default());
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        let parent = up(stack, 1);
        match record.name {
            "FACTION" => {
                if self.faction.is_some() && parent == Some("FACTION_ARRAY") {
                    self.factions.push(self.faction.take().unwrap());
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
                    let family = self.family.take().unwrap();
                    let r#type = family.detail_ascii.get(2).cloned().unwrap_or_default();
                    let subtype = family.detail_ascii.get(3).cloned().unwrap_or_default();
                    if let (Some(family_id), Some(detail), false, false) =
                        (family.family_id, family.detail_u32, r#type.is_empty(), subtype.is_empty())
                    {
                        self.families.insert(
                            family_id,
                            FamilyInfo { char_id: detail, r#type, subtype, scaling: family.scaling },
                        );
                    }
                }
            }
            "REGION" => {
                if self.region.is_some() && parent == Some("REGIONS_ARRAY") {
                    self.region_accs.push(self.region.take().unwrap());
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
        let ty = scalar::ty(value);
        let text = || scalar::ascii_text(value).to_string();

        if ty == Ty::Ascii {
            if parent == Some("CAMPAIGN_PREOPEN_MAP_INFO") && up(stack, 2) == Some("CAMPAIGN_STARTPOS") {
                if self.preopen_key.is_none() {
                    self.preopen_key = Some(text());
                }
            } else if parent == Some("CAMPAIGN_SETUP")
                && up(stack, 2) == Some("CAMPAIGN_ENV")
                && (stack.len() == 2 || stack.len() == 3)
                && self.setup_key.is_none()
            {
                self.setup_key = Some(text());
            }
        }

        if parent == Some("OLD_DIPLOMACY_RELATIONSHIP")
            && up(stack, 2) == Some("OLD_DIPLOMACY_MANAGER")
            && self.faction.is_some()
        {
            let old = match ty {
                Ty::U32 => OldVal::U32(value.num),
                Ty::Ascii => OldVal::Ascii(Some(value.num)),
                Ty::I32 => OldVal::I32(scalar::number(self.buf, value).unwrap_or(0.0) as i32),
                Ty::Array => OldVal::Array(value.payload.0, value.payload.1),
                _ => OldVal::Other,
            };
            self.faction.as_mut().unwrap().old_vals.push(old);
            return Ok(());
        }

        if value.kind == ValueKind::Array {
            return Ok(());
        }
        let number = || scalar::number(self.buf, value).unwrap_or(f64::NAN);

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
                        character.direct_u16s.push(number() as u32);
                    } else if ty == Ty::Ascii && character.r#type.is_empty() {
                        character.r#type = text();
                    }
                }
            }
            Some("LOCOMOTABLE") => {
                if let Some(character) = self.character.as_mut() {
                    if ty == Ty::U16 && character.u16s < 2 {
                        let v = number() as u32;
                        if character.u16s == 0 {
                            character.x = Some(v);
                        } else {
                            character.y = Some(v);
                        }
                        character.u16s += 1;
                    }
                }
            }
            Some("MILITARY_FORCE") => {
                if let Some(force) = self.force.as_mut() {
                    if ty == Ty::U32 && force.u32s.len() < 2 {
                        force.u32s.push(value.num);
                    } else if ty == Ty::Ascii && force.r#type.is_empty() {
                        force.r#type = text();
                    }
                }
            }
            Some("UNIT") => {
                if let Some(unit) = self.unit.as_mut() {
                    if ty == Ty::U32 && unit.u32s.len() < 5 {
                        unit.u32s.push(value.num);
                    } else if ty == Ty::U8 && unit.rank.is_none() {
                        unit.rank = Some(number() as u8);
                    }
                }
            }
            Some("UNIT_RECORD_KEY") => {
                if let Some(unit) = self.unit.as_mut() {
                    if ty == Ty::Ascii && unit.key.is_empty() {
                        unit.key = text();
                    }
                }
            }
            Some("FAMILY_MEMBER") => {
                if let Some(family) = self.family.as_mut() {
                    if ty == Ty::U32 && family.family_id.is_none() {
                        family.family_id = Some(value.num);
                    }
                }
            }
            Some("CHARACTER_DETAILS") => {
                if let Some(family) = self.family.as_mut() {
                    if ty == Ty::U32 && family.detail_u32.is_none() {
                        family.detail_u32 = Some(value.num);
                    } else if ty == Ty::Ascii {
                        family.detail_ascii.push(text());
                    }
                }
            }
            Some("CAMPAIGN_SKILLS_BLOCK") => {
                if let Some(family) = self.family.as_mut() {
                    if ty == Ty::Ascii {
                        self.skill_name = text();
                    } else if ty == Ty::U32 && self.skill_name == SCALING_SKILL {
                        family.scaling = Some(value.num);
                        self.skill_name.clear();
                    }
                }
            }
            Some("REGION") => {
                if let Some(region) = self.region.as_mut() {
                    if ty == Ty::U32 {
                        region.u32s.push(value.num);
                    } else if ty == Ty::Ascii {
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
            Some("SETTLEMENT") => {
                if let Some(region) = self.region.as_mut() {
                    if ty == Ty::Ascii && up(stack, 2) == Some("REGION") {
                        region.settlement_strings.push(text());
                    }
                }
            }
            Some("BUILDING_BASE") => {
                if let Some(slot) = self.slot.as_mut() {
                    if slot.building.is_none() && ty == Ty::Ascii {
                        slot.building = Some(text());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// `/_region_/i.test(key)`.
pub fn is_region_key(key: &str) -> bool {
    key.to_lowercase().contains("_region_")
}

/// `extractCampaignState` over a decompressed buffer whose header and tables are already parsed.
pub fn extract_campaign_state(
    buf: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    resource_by_slot_template: Option<&HashMap<String, String>>,
) -> Result<CampaignState> {
    let mut extractor = Extractor { buf, ..Default::default() };
    walk_nodes(buf, record_names_offset, tables, &mut extractor)?;
    let Extractor { preopen_key, setup_key, factions, families, region_accs, .. } = extractor;

    let mut warnings: Vec<String> = Vec::new();
    let campaign_key = preopen_key.filter(|k| !k.is_empty()).or(setup_key.filter(|k| !k.is_empty()));

    let mut id_to_key: HashMap<u32, &str> = HashMap::new();
    for f in &factions {
        if let Some(id) = f.id {
            if !f.key.is_empty() {
                id_to_key.insert(id, f.key.as_str());
            }
        }
    }

    let mut regions: Vec<StateRegion> = Vec::new();
    let mut seen_regions: HashSet<String> = HashSet::new();
    for acc in &region_accs {
        let Some(key) = acc.strings.first() else { continue };
        if key.is_empty() || !is_region_key(key) || seen_regions.contains(&key.to_lowercase()) {
            continue;
        }
        seen_regions.insert(key.to_lowercase());
        let mut buildings: Vec<BuildingSlot> = Vec::new();
        for s in &acc.slots {
            let template = s.strings.get(1).map(String::as_str).unwrap_or("");
            let r#type = s.strings.get(2).map(String::as_str).unwrap_or("");
            if template.is_empty() || r#type.is_empty() {
                continue;
            }
            let resource = resource_by_slot_template
                .and_then(|map| map.get(&template.to_lowercase()))
                .filter(|resource| !resource.is_empty())
                .cloned();
            buildings.push(BuildingSlot {
                building: s.building.clone().unwrap_or_default(),
                r#type: r#type.to_string(),
                template: template.to_string(),
                resource_key: resource,
            });
        }
        let abandoned = acc.bools.get(1) == Some(&true);
        let owner_id = acc.u32s.get(3).copied();
        let owner: Option<String> = if abandoned {
            None
        } else {
            let by_id = owner_id.and_then(|id| id_to_key.get(&id)).filter(|k| !k.is_empty()).map(|k| k.to_string());
            by_id
                .or_else(|| acc.strings.get(4).filter(|s| !s.is_empty()).cloned())
                .or_else(|| acc.strings.get(1).filter(|s| !s.is_empty()).cloned())
        };
        regions.push(StateRegion {
            faction: owner,
            buildings: if !abandoned && !buildings.is_empty() { Some(buildings) } else { None },
            region: key.clone(),
            settlement_type: acc.settlement_strings.get(1).cloned().unwrap_or_default(),
        });
    }

    let mut character_ids: HashSet<u32> = HashSet::new();
    let mut unit_ids: HashSet<u32> = HashSet::new();
    let mut faction_keys: HashSet<String> = HashSet::new();
    let mut out: Vec<StateFaction> = Vec::new();
    let mut units_truncated = false;
    let mut diplo_malformed = false;

    for f in &factions {
        if f.key.is_empty() || faction_keys.contains(&f.key.to_lowercase()) {
            continue;
        }
        let mut forces_by_id: HashMap<u32, usize> = HashMap::new();
        let mut force_by_commander: HashMap<u32, usize> = HashMap::new();
        for (index, force) in f.forces.iter().enumerate() {
            if force.u32s.len() < 2 {
                continue;
            }
            forces_by_id.insert(force.u32s[0], index);
            force_by_commander.insert(force.u32s[1], index);
        }

        let mut chars: Vec<StateCharacter> = Vec::new();
        for c in &f.chars {
            let char_id = c.u32s.first().copied();
            let family_id = c.u32s.get(1).copied();
            let force_id = c.u32s.get(2).copied();
            let member = family_id.and_then(|id| families.get(&id));
            let (Some(char_id), Some(member), Some(cx), Some(cy)) = (char_id, member, c.x, c.y) else {
                continue;
            };
            if member.char_id != char_id || member.r#type != c.r#type || character_ids.contains(&char_id) {
                continue;
            }
            if c.r#type == "colonel" || c.u32s.last().copied() != Some(0) {
                continue;
            }
            character_ids.insert(char_id);
            let army_index = force_id
                .filter(|id| *id != 0)
                .and_then(|id| forces_by_id.get(&id))
                .or_else(|| force_by_commander.get(&char_id))
                .copied();
            let army = army_index.map(|i| &f.forces[i]);
            let rank = match member.scaling {
                Some(scaling) => (scaling as u64 + 1).clamp(1, 50) as u32,
                None => 1,
            };
            let hidden = c.direct_u16s.iter().any(|v| *v != OFF_MAP)
                || (c.r#type == "general"
                    && match army {
                        None => true,
                        Some(a) => HIDDEN_FORCE_TYPES.contains(&a.r#type.as_str()),
                    });
            let mut entry = StateCharacter {
                y: if hidden { OFF_MAP } else { cy },
                x: if hidden { OFF_MAP } else { cx },
                subtype: member.subtype.clone(),
                id: char_id,
                rank,
                units: None,
            };
            if let Some(army) = army {
                let mut units: Vec<StateUnit> = Vec::new();
                for u in &army.units {
                    if u.key.is_empty() || u.u32s.len() < 3 || unit_ids.contains(&u.u32s[0]) {
                        continue;
                    }
                    if units.len() >= MAX_UNITS {
                        units_truncated = true;
                        break;
                    }
                    unit_ids.insert(u.u32s[0]);
                    let (id, current, max) = (u.u32s[0], u.u32s[1], u.u32s[2]);
                    units.push(StateUnit {
                        id,
                        xp: u.rank.unwrap_or(0).min(9),
                        health: health_percent(current, max),
                        unit_key: u.key.clone(),
                    });
                }
                if !units.is_empty() {
                    entry.units = Some(units);
                }
            }
            chars.push(entry);
        }

        let mut diplo = StateDiplomacy::default();
        if f.old_vals.len() % OLD_GROUP_SIZE != 0 {
            diplo_malformed = true;
        } else {
            for group in f.old_vals.chunks(OLD_GROUP_SIZE) {
                let (OldVal::U32(other_id), OldVal::Ascii(stance_id), OldVal::I32(access), OldVal::Array(start, end)) =
                    (group[0], group[2], group[12], group[14])
                else {
                    diplo_malformed = true;
                    break;
                };
                let Some(other) = id_to_key.get(&other_id) else { continue };
                let other = other.to_string();
                let stance = stance_id.and_then(|id| tables.utf8_by_id.get(&id)).map(String::as_str).unwrap_or("");
                match stance {
                    "war" => diplo.war.push(other.clone()),
                    "military_allies" => diplo.mil_ally.push(other.clone()),
                    "defensive_allies" => diplo.def_ally.push(other.clone()),
                    "master" => diplo.vassals.push(other.clone()),
                    _ => {}
                }
                if access == -1 {
                    diplo.mil_access.push(other.clone());
                }
                let codes = &buf[start..end];
                let mut offset = 0;
                while offset + 4 <= codes.len() {
                    let code = u32::from_le_bytes([codes[offset], codes[offset + 1], codes[offset + 2], codes[offset + 3]]);
                    if code == DIPLO_CODE_NON_AGGRESSION {
                        diplo.non_aggression.push(other.clone());
                    } else if code == DIPLO_CODE_TRADE {
                        diplo.trade.push(other.clone());
                    }
                    offset += 4;
                }
            }
        }

        if chars.is_empty() {
            continue;
        }
        faction_keys.insert(f.key.to_lowercase());
        out.push(StateFaction { faction: f.key.clone(), chars, diplo });
    }

    if resource_by_slot_template.is_none() {
        warnings.push(
            "Building resource keys could not be resolved without the slot template table and were left out."
                .to_string(),
        );
    }
    if units_truncated {
        warnings.push("Armies with more than 20 units were truncated to 20.".to_string());
    }
    if diplo_malformed {
        warnings.push("Some diplomacy records had an unexpected layout and were skipped.".to_string());
    }

    Ok(CampaignState { campaign_key, regions, faction_to_chars: out, warnings })
}

/// `Math.min(100, Math.max(0, (current / max) * 100))`, or 100 without soldiers.
pub fn health_percent(current: u32, max: u32) -> f64 {
    if max > 0 {
        ((current as f64 / max as f64) * 100.0).max(0.0).min(100.0)
    } else {
        100.0
    }
}

/// `parseEsfDocument` + `extractCampaignState` on a decompressed buffer.
pub fn extract_from_buffer(
    buf: &[u8],
    resource_by_slot_template: Option<&HashMap<String, String>>,
) -> Result<CampaignState> {
    let (header, tables) = parse_esf_document(buf)?;
    extract_campaign_state(buf, header.record_names_offset as usize, &tables, resource_by_slot_template)
}

/// The header and string tables `parseEsfDocument` reads, with its error messages for other codecs.
pub fn parse_esf_document(buf: &[u8]) -> Result<(crate::caab::CaabHeader, StringTables)> {
    if buf.len() < 4 {
        return Err(crate::error::EsfError("Invalid ESF file: missing codec id.".to_string()));
    }
    let codec = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if codec != 0xabca && codec != 0xabcb {
        return Err(crate::error::EsfError(format!(
            "Unsupported ESF codec id 0x{codec:08x}. Supported: 0x0000abca (CAAB), 0x0000abcb (CBAB)."
        )));
    }
    let header = read_caab_header(buf)?;
    let tables = parse_tables_for(buf, header.codec_id, header.record_names_offset as usize)?;
    Ok((header, tables))
}
