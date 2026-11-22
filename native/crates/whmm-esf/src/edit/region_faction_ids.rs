//! `regionFactionIds.ts`: the numeric owner of every REGION in REGIONS_ARRAY.

use std::collections::HashMap;

use crate::bail;
use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::edit::ids::encode_u32;
use crate::error::Result;
use crate::tree::Tree;

#[derive(Debug, Clone)]
pub struct RegionFactionOwnerSpan {
    pub region_id: u32,
    pub region_key: Option<String>,
    pub owner_id: u32,
    pub start: usize,
    pub end: usize,
}

struct Region {
    scalar: usize,
    id: Option<u32>,
    key: Option<String>,
    owner: Option<RegionFactionOwnerSpan>,
}

struct Collector {
    rows: Vec<RegionFactionOwnerSpan>,
    region: Option<Region>,
}

impl Visitor for Collector {
    fn record_start(&mut self, r: &RecordInfo, parent: &[&str]) -> Result<()> {
        if r.name != "REGION" || parent.last().copied() != Some("REGIONS_ARRAY") {
            return Ok(());
        }
        if r.version != 3 {
            bail!("Unsupported REGION version {} for numeric-owner remapping.", r.version);
        }
        self.region = Some(Region { scalar: 0, id: None, key: None, owner: None });
        Ok(())
    }

    fn value(&mut self, v: &Value, stack: &[&str]) -> Result<()> {
        let Some(region) = self.region.as_mut() else { return Ok(()) };
        if stack.last().copied() != Some("REGION") || v.kind == ValueKind::Array {
            return Ok(());
        }
        if region.scalar == 0 {
            if v.kind != ValueKind::U32 {
                bail!("REGION ID missing.");
            }
            region.id = Some(v.num);
        }
        if region.scalar == 1 {
            if v.kind != ValueKind::Ascii {
                bail!("REGION key missing.");
            }
            region.key = v.text.map(str::to_string);
        }
        if region.scalar == 4 {
            let (true, Some(region_id)) = (v.kind == ValueKind::U32, region.id) else {
                bail!("REGION numeric owner missing.");
            };
            region.owner = Some(RegionFactionOwnerSpan {
                region_id,
                region_key: region.key.clone(),
                owner_id: v.num,
                start: v.start,
                end: v.end,
            });
        }
        region.scalar += 1;
        Ok(())
    }

    fn record_end(&mut self, r: &RecordInfo, parent: &[&str]) -> Result<()> {
        if r.name != "REGION" || parent.last().copied() != Some("REGIONS_ARRAY") || self.region.is_none() {
            return Ok(());
        }
        let region = self.region.take().unwrap();
        match region.owner {
            Some(owner) => self.rows.push(owner),
            None => bail!("REGION has no numeric owner field."),
        }
        Ok(())
    }
}

/// `collectRegionFactionOwners`: REGION v3 stores its numeric owner as direct scalar 4 (after id, key, 0, 0).
pub fn collect_region_faction_owners(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
) -> Result<Vec<RegionFactionOwnerSpan>> {
    let mut collector = Collector { rows: Vec::new(), region: None };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    Ok(collector.rows)
}

/// `remapRegionFactionOwners`.
pub fn remap_region_faction_owners(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    remapping: &HashMap<u32, u32>,
    transfers: &HashMap<u32, u32>,
) -> Result<usize> {
    let mut edits: Vec<(usize, usize, Box<[u8]>)> = Vec::new();
    for row in collect_region_faction_owners(source, record_names_offset, tables)? {
        if row.owner_id == 0 {
            continue;
        }
        let recipient = transfers.get(&row.owner_id).copied().unwrap_or(row.owner_id);
        let Some(&next) = remapping.get(&recipient) else {
            let label = row.region_key.clone().unwrap_or_else(|| row.region_id.to_string());
            bail!("REGION {label} needs a surviving recipient for owner faction ID {}.", row.owner_id);
        };
        if next != row.owner_id {
            edits.push((row.start, row.end, encode_u32(next)));
        }
    }
    tree.replace_byte_ranges(edits)
}
