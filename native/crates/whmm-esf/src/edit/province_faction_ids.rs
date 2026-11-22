//! `provinceFactionIds.ts`: faction owners stored in province and sea-region managers.

use std::collections::{HashMap, HashSet};

use crate::bail;
use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::edit::faction_id_spans::{group_index_for_offset, group_ranges, GroupRange};
use crate::edit::ids::encode_u32;
use crate::error::Result;
use crate::tree::Tree;

#[derive(Debug, Clone)]
pub struct ProvinceFactionOwnerSpan {
    pub province_id: u32,
    pub province_start: usize,
    pub record_name: String,
    pub owner_id: u32,
    pub start: usize,
    pub end: usize,
}

struct Province {
    id: Option<u32>,
    start: usize,
    kind: String,
}

struct Frame {
    name: String,
    start_offset: usize,
    manager: bool,
    depth: usize,
    province_id: u32,
    province_start: usize,
    scalar: usize,
    seen: HashSet<usize>,
    ranges: Vec<GroupRange>,
}

struct Collector<'a> {
    source: &'a [u8],
    rows: Vec<ProvinceFactionOwnerSpan>,
    province: Option<Province>,
    frames: Vec<Frame>,
}

impl Visitor for Collector<'_> {
    fn record_start(&mut self, r: &RecordInfo, parent: &[&str]) -> Result<()> {
        if r.name == "PROVINCE" || r.name == "SEA_REGION" {
            self.province = Some(Province { id: None, start: r.start_offset, kind: r.name.to_string() });
        }
        let last = parent.last().copied();
        let land_manager = r.name == "FACTION_PROVINCE_MANAGER" && last == Some("FACTION_PROVINCE_MANAGER_ARRAY");
        let sea_manager = r.name == "FACTION_SEA_REGION_MANAGER" && last == Some("FACTION_SEA_REGION_MANAGER_BLOCK");
        let manager = land_manager || sea_manager;
        let keyed = (r.name == "RECRUITMENT_MANAGER" || r.name == "FACTION_PROVINCE_PERSISTENT_POOLED_RESOURCE_MANAGER")
            && last == Some("PROVINCE");
        if !manager && !keyed {
            return Ok(());
        }
        if r.version != if land_manager { 1 } else { 0 } {
            bail!("Unsupported {} version {} for owner remapping.", r.name, r.version);
        }
        let Some(province) = self.province.as_ref().filter(|p| p.id.is_some()) else {
            bail!("Province ID missing before its faction managers.");
        };
        self.frames.push(Frame {
            name: r.name.to_string(),
            start_offset: r.start_offset,
            manager,
            depth: parent.len() + 1,
            province_id: province.id.unwrap(),
            province_start: province.start,
            scalar: 0,
            seen: HashSet::new(),
            ranges: group_ranges(r, self.source)?,
        });
        Ok(())
    }

    fn value(&mut self, v: &Value, stack: &[&str]) -> Result<()> {
        if v.kind == ValueKind::Array {
            return Ok(());
        }
        if let Some(province) = self.province.as_mut() {
            if province.id.is_none() && stack.last().copied() == Some(province.kind.as_str()) {
                if v.kind != ValueKind::U32 {
                    bail!("PROVINCE ID must be a u32.");
                }
                province.id = Some(v.num);
            }
        }
        let Some(f) = self.frames.last_mut() else { return Ok(()) };
        if stack.len() != f.depth || stack.last().copied() != Some(f.name.as_str()) {
            return Ok(());
        }
        let row_index: usize;
        if f.manager {
            let scalar = f.scalar;
            f.scalar += 1;
            if scalar != 1 {
                return Ok(());
            }
            row_index = 0;
        } else {
            let index = group_index_for_offset(&f.ranges, v.start);
            if index < 0 || f.seen.contains(&(index as usize)) {
                return Ok(());
            }
            row_index = index as usize;
        }
        if v.kind != ValueKind::U32 {
            bail!("{} faction owner must be a u32.", f.name);
        }
        f.seen.insert(row_index);
        self.rows.push(ProvinceFactionOwnerSpan {
            province_id: f.province_id,
            province_start: f.province_start,
            record_name: f.name.clone(),
            owner_id: v.num,
            start: v.start,
            end: v.end,
        });
        Ok(())
    }

    fn record_end(&mut self, r: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if let Some(f) = self.frames.last() {
            if f.start_offset == r.start_offset {
                let expected = if f.manager { 1 } else { f.ranges.len() };
                if f.seen.len() != expected {
                    bail!("{} is missing a faction owner field.", f.name);
                }
                self.frames.pop();
            }
        }
        if self.province.as_ref().map(|p| p.start) == Some(r.start_offset) {
            self.province = None;
        }
        Ok(())
    }
}

/// `collectProvinceFactionOwners`.
pub fn collect_province_faction_owners(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
) -> Result<Vec<ProvinceFactionOwnerSpan>> {
    let mut collector = Collector { source, rows: Vec::new(), province: None, frames: Vec::new() };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    Ok(collector.rows)
}

/// `remapProvinceFactionOwners`.
pub fn remap_province_faction_owners(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    mapping: &HashMap<u32, u32>,
    transfers: &HashMap<u32, u32>,
) -> Result<usize> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut edits: Vec<(usize, usize, Box<[u8]>)> = Vec::new();
    for row in collect_province_faction_owners(source, record_names_offset, tables)? {
        if row.owner_id == 0 {
            continue;
        }
        let recipient = transfers.get(&row.owner_id).copied().unwrap_or(row.owner_id);
        let Some(&next) = mapping.get(&recipient) else {
            bail!(
                "{} in province {} needs a surviving recipient for faction {}.",
                row.record_name,
                row.province_id,
                row.owner_id
            );
        };
        let key = format!("{}/{}/{}", row.province_start, row.record_name, next);
        if !seen.insert(key) {
            bail!("Province {} would have duplicate {} entries for faction {next}.", row.province_id, row.record_name);
        }
        if next != row.owner_id {
            edits.push((row.start, row.end, encode_u32(next)));
        }
    }
    tree.replace_byte_ranges(edits)
}
