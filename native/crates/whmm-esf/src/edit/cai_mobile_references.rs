//! `caiMobileReferences.ts`: mobile references in CAI arrays (native resolvers require them to resolve).

use std::collections::HashSet;

use crate::bail;
use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::error::Result;
use crate::tree::Tree;
use crate::writer::{cauleb128_length, write_cauleb128};

pub fn array_width(marker: u8) -> Option<usize> {
    match marker {
        0x56 => Some(1),
        0x57 => Some(2),
        0x58 => Some(3),
        0x48 => Some(4),
        _ => None,
    }
}

/// `payload.readUIntBE(at, 3)` for width 3, `readUIntLE` otherwise.
pub fn read_array_id(payload: &[u8], at: usize, width: usize) -> i64 {
    let bytes = &payload[at..at + width];
    if width == 3 {
        ((bytes[0] as i64) << 16) | ((bytes[1] as i64) << 8) | bytes[2] as i64
    } else {
        bytes.iter().enumerate().fold(0i64, |acc, (i, b)| acc | ((*b as i64) << (8 * i)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Mobile,
    Dependent,
}

struct Edit {
    start: usize,
    end: usize,
    data: Box<[u8]>,
    matches: usize,
}

struct Rewriter<'a> {
    source: &'a [u8],
    removed: &'a HashSet<i64>,
    mode: Mode,
    frames: Vec<(String, usize)>,
    edits: Vec<Edit>,
}

impl Visitor for Rewriter<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.push((record.name.to_string(), 0));
        Ok(())
    }

    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.pop();
        Ok(())
    }

    fn value(&mut self, value: &Value, _stack: &[&str]) -> Result<()> {
        if value.kind != ValueKind::Array {
            return Ok(());
        }
        let frame = self.frames.last_mut().unwrap();
        let index = frame.1;
        frame.1 += 1;
        let name = frame.0.as_str();
        let mobile = (name == "CAI_THEATRE" && index == 0)
            || (name == "CAI_REGION" && index == 4)
            || name == "CAI_GARRISONABLE";
        let paired = index == 0 && (name == "CAI_ANALYSER" || name == "CAI_FACTION_MANAGER_MANAGER");
        let diplomatic = name == "CAI_DIPLOMATIC_ANALYSIS";
        let wanted = if self.mode == Mode::Mobile { mobile } else { paired || diplomatic };
        if !wanted {
            return Ok(());
        }
        let Some(width) = array_width(value.marker) else {
            bail!("Unsupported mobile-reference array marker 0x{:x}.", value.marker);
        };
        let payload = &self.source[value.payload.0..value.payload.1];
        let stride = width * if self.mode == Mode::Dependent && paired { 2 } else { 1 };
        if payload.len() % stride != 0 {
            bail!("Malformed CAI mobile-reference array length.");
        }
        let mut next: Vec<u8> = Vec::with_capacity(payload.len());
        let mut matches = 0;
        let mut at = 0;
        while at < payload.len() {
            if self.removed.contains(&read_array_id(payload, at, width))
                || (stride == width * 2 && self.removed.contains(&read_array_id(payload, at + width, width)))
            {
                matches += 1;
            } else {
                next.extend_from_slice(&payload[at..at + stride]);
            }
            at += stride;
        }
        if matches == 0 {
            return Ok(());
        }
        let prefix = cauleb128_length(next.len());
        let mut encoded = Vec::with_capacity(1 + prefix + next.len());
        encoded.push(value.marker);
        write_cauleb128(&mut encoded, next.len(), 0);
        encoded.extend_from_slice(&next);
        self.edits.push(Edit { start: value.start, end: value.end, data: encoded.into(), matches });
        Ok(())
    }
}

/// Keeps the edits fully covered by one surviving raw span (spans are sorted; so are the edits).
pub fn live_edits<T>(spans: &[(usize, usize)], edits: Vec<T>, range: impl Fn(&T) -> (usize, usize)) -> Vec<T> {
    let mut cursor = 0;
    edits
        .into_iter()
        .filter(|edit| {
            let (start, end) = range(edit);
            while cursor < spans.len() && spans[cursor].1 <= start {
                cursor += 1;
            }
            match spans.get(cursor) {
                Some(span) => span.0 <= start && span.1 >= end,
                None => false,
            }
        })
        .collect()
}

fn rewrite_cai_reference_arrays(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    removed: &HashSet<i64>,
    mode: Mode,
) -> Result<usize> {
    let mut rewriter = Rewriter { source, removed, mode, frames: Vec::new(), edits: Vec::new() };
    walk_nodes(source, record_names_offset, tables, &mut rewriter)?;
    // Deleted records still exist in the source walk: keep only edits covered by surviving raw spans.
    let spans = tree.raw_spans(tree.root);
    let live = live_edits(&spans, rewriter.edits, |e| (e.start, e.end));
    let total = live.iter().map(|e| e.matches).sum();
    tree.replace_byte_ranges(live.into_iter().map(|e| (e.start, e.end, e.data)).collect())?;
    Ok(total)
}

pub fn remove_cai_mobile_references(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    removed: &HashSet<i64>,
) -> Result<usize> {
    rewrite_cai_reference_arrays(tree, source, record_names_offset, tables, removed, Mode::Mobile)
}

/// CAI_ANALYSER and manager arrays hold pairs; delete complete pairs only.
pub fn remove_cai_dependent_reference_arrays(
    tree: &mut Tree,
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    removed: &HashSet<i64>,
) -> Result<usize> {
    rewrite_cai_reference_arrays(tree, source, record_names_offset, tables, removed, Mode::Dependent)
}

struct Validator<'a> {
    source: &'a [u8],
    ids: HashSet<i64>,
    references: Vec<(&'static str, i64)>,
    // (name, arrayIndex, componentIdRead, scalarIndex)
    frames: Vec<(String, usize, bool, usize)>,
}

impl Visitor for Validator<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.push((record.name.to_string(), 0, false, 0));
        Ok(())
    }

    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        self.frames.pop();
        Ok(())
    }

    fn value(&mut self, value: &Value, _stack: &[&str]) -> Result<()> {
        let frame = self.frames.last_mut().unwrap();
        if frame.0 == "CAI_BDI_COMPONENT" && !frame.2 && value.kind == ValueKind::U32 {
            self.ids.insert(value.num as i64);
            frame.2 = true;
        }
        if frame.0 == "CAI_GARRISONABLE" && value.kind == ValueKind::U32 {
            let index = frame.3;
            frame.3 += 1;
            if index < 4 && value.num != 0 {
                self.references.push(("CAI_GARRISONABLE", value.num as i64));
            }
        }
        if value.kind != ValueKind::Array {
            return Ok(());
        }
        let index = frame.1;
        frame.1 += 1;
        let label: &'static str = match frame.0.as_str() {
            "CAI_THEATRE" if index == 0 => "CAI_THEATRE",
            "CAI_REGION" if index == 4 => "CAI_REGION",
            "CAI_GARRISONABLE" => "CAI_GARRISONABLE",
            "CAI_BASIC_REGION_GROUP_ANALYSIS" if index < 3 => "CAI_BASIC_REGION_GROUP_ANALYSIS",
            _ => return Ok(()),
        };
        let payload = &self.source[value.payload.0..value.payload.1];
        let width = match array_width(value.marker) {
            Some(width) if payload.len() % width == 0 => width,
            _ => bail!("Invalid mobile-reference array in {}.", frame.0),
        };
        let mut at = 0;
        while at < payload.len() {
            self.references.push((label, read_array_id(payload, at, width)));
            at += width;
        }
        Ok(())
    }
}

/// `validateCaiMobileReferences`: rejects references the native theatre/region resolvers must resolve.
pub fn validate_cai_mobile_references(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
) -> Result<usize> {
    let mut validator = Validator { source, ids: HashSet::new(), references: Vec::new(), frames: Vec::new() };
    walk_nodes(source, record_names_offset, tables, &mut validator)?;
    for (name, id) in &validator.references {
        if !validator.ids.contains(id) {
            bail!("{name} references missing AI component {id}.");
        }
    }
    Ok(validator.references.len())
}
