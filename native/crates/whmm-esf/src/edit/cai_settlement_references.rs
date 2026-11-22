//! `caiSettlementReferences.ts`: territory ownership uses stable AI faction keys; garrison slots use BDI ids.

use std::collections::{HashMap, HashSet};

use crate::bail;
use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::edit::cai_mobile_references::{array_width, live_edits, read_array_id};
use crate::edit::ids::encode_u32;
use crate::error::Result;
use crate::tree::Tree;
use crate::writer::{cauleb128_length, write_cauleb128};

struct Reference {
    name: String,
    value: u32,
    start: usize,
    end: usize,
}

struct RegionGroupOwner {
    start: usize,
    end: usize,
    marker: u8,
    width: usize,
    ids: Vec<i64>,
}

#[derive(Default)]
struct Refs {
    region_group_owners: Vec<RegionGroupOwner>,
    owners: Vec<Reference>,
    garrisons: Vec<Reference>,
    faction_owners: HashSet<u32>,
}

struct Collector<'a> {
    source: &'a [u8],
    refs: Refs,
    // (name, version, scalars, arrays)
    frames: Vec<(String, u8, usize, usize)>,
}

impl Visitor for Collector<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.push((record.name.to_string(), record.version, 0, 0));
        Ok(())
    }

    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.pop();
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let frame = self.frames.last_mut().unwrap();
        if value.kind == ValueKind::Array {
            let index = frame.3;
            frame.3 += 1;
            if frame.0 == "CAI_BASIC_REGION_GROUP_ANALYSIS" && index == 2 {
                if frame.1 != 0 {
                    bail!("Unsupported basic region-group version.");
                }
                let payload = &self.source[value.payload.0..value.payload.1];
                let width = match array_width(value.marker) {
                    Some(width) if payload.len() % width == 0 => width,
                    _ => bail!("Invalid basic region-group faction array."),
                };
                let mut ids = Vec::new();
                let mut at = 0;
                while at < payload.len() {
                    ids.push(read_array_id(payload, at, width));
                    at += width;
                }
                self.refs.region_group_owners.push(RegionGroupOwner {
                    start: value.start,
                    end: value.end,
                    marker: value.marker,
                    width,
                    ids,
                });
            }
            return Ok(());
        }
        if value.kind != ValueKind::U32 {
            return Ok(());
        }
        let index = frame.2;
        frame.2 += 1;
        if frame.0 == "OWNED_DIRECT" && stack.contains(&"CAI_WORLD_FACTIONS") && index == 0 {
            self.refs.faction_owners.insert(value.num);
        }
        let owner = index == 0
            && ((stack.contains(&"CAI_WORLD_SETTLEMENTS") && (frame.0 == "OWNED_DIRECT" || frame.0 == "CAI_SETTLEMENT"))
                || (stack.contains(&"CAI_FACTION_PROVINCES") && frame.0 == "OWNED_DIRECT"));
        let garrison = frame.0 == "CAI_GARRISONABLE" && index < 4;
        if !owner && !garrison {
            return Ok(());
        }
        if frame.1 != 0 {
            bail!("Unsupported {} version {}.", frame.0, frame.1);
        }
        let reference = Reference { name: frame.0.clone(), value: value.num, start: value.start, end: value.end };
        if owner {
            self.refs.owners.push(reference);
        } else {
            self.refs.garrisons.push(reference);
        }
        Ok(())
    }
}

fn collect(source: &[u8], record_names_offset: usize, tables: &StringTables) -> Result<Refs> {
    let mut collector = Collector { source, refs: Refs::default(), frames: Vec::new() };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    Ok(collector.refs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaiSettlementReport {
    pub owners_remapped: usize,
    pub garrison_references_cleared: usize,
    pub region_group_arrays_remapped: usize,
}

/// `remapCaiSettlementReferences`.
pub fn remap_cai_settlement_references(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    transfers: &HashMap<i64, i64>,
    removed_components: &HashSet<i64>,
) -> Result<CaiSettlementReport> {
    let refs = collect(source, record_names_offset, tables)?;
    let owners: Vec<(usize, usize, Box<[u8]>)> = refs
        .owners
        .iter()
        .filter_map(|r| transfers.get(&(r.value as i64)).map(|to| (r.start, r.end, encode_u32(*to as u32))))
        .collect();
    let expected = owners.len();
    let owners_remapped = tree.replace_byte_ranges(owners)?;
    if owners_remapped != expected {
        bail!("Could not rewrite all AI settlement owner references.");
    }
    let garrisons: Vec<(usize, usize, Box<[u8]>)> = refs
        .garrisons
        .iter()
        .filter(|r| removed_components.contains(&(r.value as i64)))
        .map(|r| (r.start, r.end, encode_u32(0)))
        .collect();
    // Removed mobile parents are absent from the tree; replace_byte_ranges fails on those, as in TypeScript.
    let garrison_references_cleared = tree.replace_byte_ranges(garrisons)?;

    // The third region-group array is parallel to neighbouring regions/weights: transfer owners in place.
    let arrays: Vec<(usize, usize, Box<[u8]>)> = refs
        .region_group_owners
        .iter()
        .filter(|r| r.ids.iter().any(|id| transfers.contains_key(id)))
        .map(|r| {
            let ids: Vec<i64> = r.ids.iter().map(|id| transfers.get(id).copied().unwrap_or(*id)).collect();
            let wide = ids.iter().any(|id| *id >= 1i64 << (8 * r.width));
            let width = if wide { 4 } else { r.width };
            let marker = if width == r.width { r.marker } else { 0x48 };
            let length = ids.len() * width;
            let mut data = Vec::with_capacity(1 + cauleb128_length(length) + length);
            data.push(marker);
            write_cauleb128(&mut data, length, 0);
            for id in ids {
                let bytes = (id as u64).to_le_bytes();
                if width == 3 {
                    data.extend_from_slice(&[bytes[2], bytes[1], bytes[0]]);
                } else {
                    data.extend_from_slice(&bytes[..width]);
                }
            }
            (r.start, r.end, data.into_boxed_slice())
        })
        .collect();
    let spans = tree.raw_spans(tree.root);
    let live_arrays = live_edits(&spans, arrays, |e| (e.0, e.1));
    let region_group_arrays_remapped = tree.replace_byte_ranges(live_arrays)?;
    Ok(CaiSettlementReport { owners_remapped, garrison_references_cleared, region_group_arrays_remapped })
}

/// `validateCaiSettlementOwners`.
pub fn validate_cai_settlement_owners(source: &[u8], record_names_offset: usize, tables: &StringTables) -> Result<()> {
    let refs = collect(source, record_names_offset, tables)?;
    for reference in &refs.region_group_owners {
        for id in &reference.ids {
            if !refs.faction_owners.contains(&(*id as u32)) || *id > u32::MAX as i64 {
                bail!("Basic region-group references missing AI faction owner {id}.");
            }
        }
    }
    for reference in &refs.owners {
        if reference.value != 0 && !refs.faction_owners.contains(&reference.value) {
            bail!("{} references missing AI faction owner {}.", reference.name, reference.value);
        }
    }
    Ok(())
}
