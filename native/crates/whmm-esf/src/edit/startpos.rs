//! `removeFactionsFromStartpos.ts`: the whole Mixer edit on a (possibly compressed) startpos file.

use std::collections::HashSet;

use crate::bail;
use crate::cancel::{checkpoint, with_cancel, CancelCheck};
use crate::caab::{parse_tables_for, read_caab_header, walk_nodes, StringTables, Value, Visitor};
use crate::compressed::open_esf_buffer;
use crate::edit::remove_factions::{region_referenced_faction_key, remove_factions, RemoveFactionsReport};
use crate::edit::verify::verify;
use crate::error::Result;
use crate::recompress::repack_and_verify;
use crate::tree::build_tree;
use crate::writer::write_caab_buffer;

struct Collector {
    keys: HashSet<String>,
}

impl Visitor for Collector {
    fn value(&mut self, v: &Value, stack: &[&str]) -> Result<()> {
        if let Some(key) = region_referenced_faction_key(v, stack) {
            self.keys.insert(key.to_string());
        }
        Ok(())
    }
}

/// `collectRegionReferencedFactionKeys`: keys that own a region or appear in preview region ownerships.
pub fn collect_region_referenced_faction_keys(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
) -> Result<HashSet<String>> {
    let mut collector = Collector { keys: HashSet::new() };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    Ok(collector.keys)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartposReport {
    pub report: RemoveFactionsReport,
    pub kept_region_owners: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct StartposOptions {
    pub keep_region_owners: bool,
    pub transfers: Vec<(String, String)>,
}

/// `removeFactionsFromStartpos`: returns the re-packed bytes and the report. Test-only since S22-2 (the backend uses
/// [`remove_factions_from_startpos_with`]).
#[cfg(test)]
pub fn remove_factions_from_startpos(
    outer: &[u8],
    keys: &[String],
    options: &StartposOptions,
    log: &mut dyn FnMut(&str),
) -> Result<(Vec<u8>, StartposReport)> {
    remove_factions_from_startpos_with(outer, keys, options, log, crate::cancel::never())
}

/// [`remove_factions_from_startpos`] that stops with the cancelled error (`EsfError::is_cancelled`) once `cancel`
/// says so. Checked after each phase (decompress, parse, key walk, tree, removal passes, write, verify, recompress)
/// and inside the long walks, the writer and the LZMA loops. It returns bytes only; the caller owns any file.
pub fn remove_factions_from_startpos_with(
    outer: &[u8],
    keys: &[String],
    options: &StartposOptions,
    log: &mut dyn FnMut(&str),
    cancel: CancelCheck,
) -> Result<(Vec<u8>, StartposReport)> {
    with_cancel(cancel, || remove_factions_checked(outer, keys, options, log))
}

fn remove_factions_checked(
    outer: &[u8],
    keys: &[String],
    options: &StartposOptions,
    log: &mut dyn FnMut(&str),
) -> Result<(Vec<u8>, StartposReport)> {
    let opened = open_esf_buffer(outer)?;
    checkpoint()?;
    let was_compressed = opened.is_some();
    // The original tree and bytes are dropped before `verify` rebuilds a tree from the output.
    let (inner, mut report, requested, kept_region_owners) = {
        let source: &[u8] = opened.as_deref().unwrap_or(outer);
        let header = read_caab_header(source)?;
        let offset = header.record_names_offset as usize;
        let tables = parse_tables_for(source, header.codec_id, offset)?;
        checkpoint()?;
        let mut requested: Vec<String> = keys.to_vec();
        let mut kept_region_owners: Vec<String> = Vec::new();
        if options.keep_region_owners {
            let referenced = collect_region_referenced_faction_keys(source, offset, &tables)?;
            kept_region_owners = requested.iter().filter(|k| referenced.contains(*k)).cloned().collect();
            requested.retain(|k| !referenced.contains(k));
            checkpoint()?;
        }
        if requested.is_empty() {
            bail!("No removable factions remain after keeping region owners.");
        }
        log("Building editable tree.");
        let mut tree = build_tree(source, offset, &tables)?;
        checkpoint()?;
        log("Removing faction batch and remapping surviving IDs.");
        let report = remove_factions(source, offset, &tables, &mut tree, &requested, &options.transfers)?;
        checkpoint()?;
        log(&format!("Writing and validating {} -> {} factions.", report.factions_before, report.factions_after));
        let inner = write_caab_buffer(&header, &tables, &mut tree, source)?;
        checkpoint()?;
        (inner, report, requested, kept_region_owners)
    };
    drop(opened);
    verify(&inner, &requested, report.factions_after)?;
    checkpoint()?;
    log("Structural validation passed; recompressing and checking stream equality.");
    let buffer = if was_compressed { repack_and_verify(outer, &inner)?.buffer } else { inner };
    checkpoint()?;
    report.transfers = options.transfers.clone();
    Ok((buffer, StartposReport { report, kept_region_owners }))
}
