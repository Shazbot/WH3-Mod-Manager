//! `factionIdSpans.ts`: explicit faction-id spans in FACTION_ARRAY and the faction-indexed records.

use std::collections::HashMap;

use crate::bail;
use crate::caab::{read_cauleb128_unchecked, walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::edit::ids::{
    extra_row_order, ExtraRowOrder, EXPLICIT_FACTION_ID_INDEXED_RECORDS, FACTION_ID_BASE,
};
use crate::error::Result;

#[derive(Debug, Clone, Copy)]
pub struct ExplicitFactionIdSpan {
    pub value: u32,
    pub start: usize,
    pub end: usize,
}

pub type GroupRange = (usize, usize);

/// `groupRanges`: each group's byte range (excluding the size prefix). Records without nested blocks have one.
pub fn group_ranges(record: &RecordInfo, source: &[u8]) -> Result<Vec<GroupRange>> {
    if record.flags & 0x40 == 0 {
        return Ok(vec![(record.block_start_offset, record.block_end_offset)]);
    }
    let mut ranges = Vec::new();
    let mut cursor = record.block_start_offset;
    let mut index = 0u64;
    while index < record.group_count {
        let (size, next) =
            read_cauleb128_unchecked(source, cursor, || format!("Invalid CAULEB128 group size at offset {cursor}."))?;
        let end = next + size as usize;
        if end > record.block_end_offset {
            bail!("{} group {index} exceeds its record block.", record.name);
        }
        ranges.push((next, end));
        cursor = end;
        index += 1;
    }
    if cursor != record.block_end_offset {
        bail!("{} group boundaries do not fill its record block.", record.name);
    }
    Ok(ranges)
}

/// `groupIndexForOffset`: binary search, -1 when the offset is in no group.
pub fn group_index_for_offset(ranges: &[GroupRange], offset: usize) -> i64 {
    let (mut low, mut high) = (0usize, ranges.len());
    while low < high {
        let middle = low + (high - low) / 2;
        let (start, end) = ranges[middle];
        if offset < start {
            high = middle;
        } else if offset >= end {
            low = middle + 1;
        } else {
            return middle as i64;
        }
    }
    -1
}

struct FactionArrayCollector {
    rows: Vec<ExplicitFactionIdSpan>,
    current: Option<(usize, Option<ExplicitFactionIdSpan>)>, // (startOffset, span)
}

impl Visitor for FactionArrayCollector {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if record.name != "FACTION" || stack.last().copied() != Some("FACTION_ARRAY") {
            return Ok(());
        }
        if self.current.is_some() {
            bail!("Nested FACTION records inside FACTION_ARRAY are not supported.");
        }
        self.current = Some((record.start_offset, None));
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(current) = self.current.as_mut() else { return Ok(()) };
        if stack.last().copied() != Some("FACTION") || value.kind != ValueKind::U32 {
            return Ok(());
        }
        if current.1.is_none() {
            current.1 = Some(ExplicitFactionIdSpan { value: value.num, start: value.start, end: value.end });
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if record.name != "FACTION" || stack.last().copied() != Some("FACTION_ARRAY") {
            return Ok(());
        }
        match self.current.take() {
            Some((start, Some(span))) if start == record.start_offset => self.rows.push(span),
            _ => bail!("FACTION_ARRAY row {} has no readable faction ID.", self.rows.len()),
        }
        Ok(())
    }
}

/// `collectFactionArrayIdSpans`: reads and validates the explicit id at the start of every FACTION record.
pub fn collect_faction_array_id_spans(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    factions_before: usize,
) -> Result<Vec<ExplicitFactionIdSpan>> {
    let mut collector = FactionArrayCollector { rows: Vec::new(), current: None };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    let rows = collector.rows;
    if rows.len() != factions_before {
        bail!("Found {} FACTION records for {factions_before} faction rows.", rows.len());
    }
    for (row_index, row) in rows.iter().enumerate() {
        let expected = row_index as u32 + FACTION_ID_BASE;
        if row.value != expected {
            bail!("FACTION_ARRAY row {row_index} has id {}; expected {expected}.", row.value);
        }
    }
    Ok(rows)
}

fn expected_indexed_faction_id(
    record_name: &str,
    row_index: usize,
    row_count: usize,
    factions_before: usize,
) -> Result<u32> {
    if row_count == factions_before {
        return Ok(row_index as u32 + FACTION_ID_BASE);
    }
    if row_count != factions_before + 1 {
        bail!("{record_name} has {row_count} rows for {factions_before} factions.");
    }
    match extra_row_order(record_name) {
        Some(ExtraRowOrder::Leading) => Ok(if row_index == 0 { 1 } else { row_index as u32 - 1 + FACTION_ID_BASE }),
        Some(ExtraRowOrder::Trailing) => {
            Ok(if row_index == factions_before { 1 } else { row_index as u32 + FACTION_ID_BASE })
        }
        None => bail!("{record_name} has an unclassified extra faction row."),
    }
}

struct IndexedFrame {
    record_name: String,
    start_offset: usize,
    row_count: usize,
    ranges: Vec<GroupRange>,
    spans: Vec<Option<ExplicitFactionIdSpan>>,
}

struct IndexedCollector<'a> {
    source: &'a [u8],
    factions_before: usize,
    counts: HashMap<String, usize>,
    output: Vec<ExplicitFactionIdSpan>,
    active: Vec<IndexedFrame>,
}

impl Visitor for IndexedCollector<'_> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if !EXPLICIT_FACTION_ID_INDEXED_RECORDS.contains(&record.name)
            || (record.group_count != self.factions_before as u64 && record.group_count != self.factions_before as u64 + 1)
        {
            return Ok(());
        }
        self.active.push(IndexedFrame {
            record_name: record.name.to_string(),
            start_offset: record.start_offset,
            row_count: record.group_count as usize,
            ranges: group_ranges(record, self.source)?,
            spans: vec![None; record.group_count as usize],
        });
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(current) = self.active.last_mut() else { return Ok(()) };
        if stack.last().copied() != Some(current.record_name.as_str()) || value.kind != ValueKind::U32 {
            return Ok(());
        }
        let row_index = group_index_for_offset(&current.ranges, value.start);
        if row_index >= 0 && current.spans[row_index as usize].is_none() {
            current.spans[row_index as usize] =
                Some(ExplicitFactionIdSpan { value: value.num, start: value.start, end: value.end });
        }
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        match self.active.last() {
            Some(current) if current.start_offset == record.start_offset => {}
            _ => return Ok(()),
        }
        let current = self.active.pop().unwrap();
        for (row_index, span) in current.spans.iter().enumerate() {
            let Some(span) = span else {
                bail!("{} row {row_index} has no readable faction ID.", current.record_name);
            };
            let expected =
                expected_indexed_faction_id(&current.record_name, row_index, current.row_count, self.factions_before)?;
            if span.value != expected {
                bail!("{} row {row_index} has id {}; expected {expected}.", current.record_name, span.value);
            }
            self.output.push(*span);
        }
        *self.counts.entry(current.record_name).or_insert(0) += 1;
        Ok(())
    }
}

/// `collectIndexedFactionIdSpans`: the first u32 of each faction-indexed group, validated as the id sequence.
pub fn collect_indexed_faction_id_spans(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    factions_before: usize,
) -> Result<Vec<ExplicitFactionIdSpan>> {
    let mut collector =
        IndexedCollector { source, factions_before, counts: HashMap::new(), output: Vec::new(), active: Vec::new() };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    for name in EXPLICIT_FACTION_ID_INDEXED_RECORDS {
        if !collector.counts.contains_key(name) {
            bail!("No explicit faction-ID rows found for {name}.");
        }
    }
    Ok(collector.output)
}
