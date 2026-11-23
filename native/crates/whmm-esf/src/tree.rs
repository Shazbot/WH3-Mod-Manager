//! Port of `tools/esf/src/esf/codecs/caabTree.ts`: an editable tree of the node section.
//!
//! Only records become nodes (kept in an arena and referenced by [`RecId`]); every other byte stays an opaque
//! `Raw` span into the source buffer, so the tree is proportional to the record count, not the value count.

use std::collections::{HashMap, HashSet};

use crate::bail;
use crate::caab::{
    read_cauleb128_unchecked, walk_nodes, RecordInfo, StringTables, Visitor, RECORD_FLAG_HAS_NESTED_BLOCKS,
    RECORD_FLAG_HAS_NON_OPTIMIZED_INFO,
};
use crate::error::{EsfError, Result};

pub type RecId = u32;

#[derive(Debug, Clone)]
pub enum Item {
    /// Bytes `start..end` of the source buffer, copied verbatim when writing.
    Raw { start: usize, end: usize },
    /// Literal bytes substituted for part of the original buffer.
    Bytes(Box<[u8]>),
    Record(RecId),
}

#[derive(Debug, Clone)]
pub struct RecordNode {
    /// Index of the first record-name table entry with this record's name (what the TS tree stores as `nameIndex`).
    pub name_index: usize,
    pub version: u8,
    /// The original marker byte, reused verbatim when writing.
    pub flags: u8,
    pub is_root: bool,
    pub has_nested_blocks: bool,
    pub groups: Vec<Vec<Item>>,
    /// Byte widths the file used for each CAULEB128 field; treated as a floor by the writer.
    pub block_size_width: usize,
    pub group_count_width: usize,
    pub group_size_widths: Vec<usize>,
    /// Filled in by the writer's measure pass.
    pub block_size: usize,
    pub total_size: usize,
}

impl RecordNode {
    pub fn uses_non_optimized_header(&self) -> bool {
        self.is_root || self.flags & RECORD_FLAG_HAS_NON_OPTIMIZED_INFO != 0
    }
}

#[derive(Debug, Clone)]
pub struct Tree {
    pub nodes: Vec<RecordNode>,
    /// The record-name table (index = file name index).
    pub names: Vec<String>,
    pub root: RecId,
}

impl Tree {
    pub fn node(&self, id: RecId) -> &RecordNode {
        &self.nodes[id as usize]
    }

    pub fn node_mut(&mut self, id: RecId) -> &mut RecordNode {
        &mut self.nodes[id as usize]
    }

    pub fn name(&self, id: RecId) -> &str {
        &self.names[self.nodes[id as usize].name_index]
    }

    pub fn is_named(&self, id: RecId, name: &str) -> bool {
        self.name(id) == name
    }

    /// `item.kind === "record" && item.name === name` -> the record id.
    pub fn record_named(&self, item: &Item, name: &str) -> Option<RecId> {
        match item {
            Item::Record(id) if self.is_named(*id, name) => Some(*id),
            _ => None,
        }
    }

    /// The first record item in a group.
    pub fn first_record(&self, group: &[Item]) -> Option<RecId> {
        group.iter().find_map(|item| match item {
            Item::Record(id) => Some(*id),
            _ => None,
        })
    }

    /// `group.find(n => n.kind === "record" && n.name === name)`.
    pub fn body(&self, group: &[Item], name: &str) -> Option<RecId> {
        group.iter().find_map(|item| self.record_named(item, name))
    }

    /// `findRecords`: descendants (not the node itself) called `name`, in pre-order.
    pub fn find_records(&self, node: RecId, name: &str) -> Vec<RecId> {
        let mut found = Vec::new();
        self.find_records_into(node, name, &mut found);
        found
    }

    fn find_records_into(&self, node: RecId, name: &str, found: &mut Vec<RecId>) {
        for group in &self.nodes[node as usize].groups {
            for item in group {
                if let Item::Record(id) = item {
                    if self.name(*id) == name {
                        found.push(*id);
                    }
                    self.find_records_into(*id, name, found);
                }
            }
        }
    }

    /// `findRecordsByName`: one traversal, a (possibly empty) list for every wanted name.
    pub fn find_records_by_name(&self, node: RecId, names: &HashSet<&str>) -> HashMap<String, Vec<RecId>> {
        let mut found: HashMap<String, Vec<RecId>> = names.iter().map(|n| (n.to_string(), Vec::new())).collect();
        self.collect_by_name(node, &mut found);
        found
    }

    fn collect_by_name(&self, parent: RecId, found: &mut HashMap<String, Vec<RecId>>) {
        for group in &self.nodes[parent as usize].groups {
            for item in group {
                if let Item::Record(id) = item {
                    if let Some(list) = found.get_mut(self.name(*id)) {
                        list.push(*id);
                    }
                    self.collect_by_name(*id, found);
                }
            }
        }
    }

    /// `findFirstRecord`: depth-first, first descendant called `name`.
    pub fn find_first_record(&self, node: RecId, name: &str) -> Option<RecId> {
        for group in &self.nodes[node as usize].groups {
            for item in group {
                if let Item::Record(id) = item {
                    if self.name(*id) == name {
                        return Some(*id);
                    }
                    if let Some(nested) = self.find_first_record(*id, name) {
                        return Some(nested);
                    }
                }
            }
        }
        None
    }

    /// The `index(root)` of `removeFactions`: every record including the root, grouped by name, in pre-order.
    pub fn index_by_name(&self) -> HashMap<String, Vec<RecId>> {
        let mut all: HashMap<String, Vec<RecId>> = HashMap::new();
        self.index_into(self.root, &mut all);
        all
    }

    fn index_into(&self, node: RecId, all: &mut HashMap<String, Vec<RecId>>) {
        all.entry(self.name(node).to_string()).or_default().push(node);
        for group in &self.nodes[node as usize].groups {
            for item in group {
                if let Item::Record(id) = item {
                    self.index_into(*id, all);
                }
            }
        }
    }

    /// Every surviving raw span in tree order (the `visit(root)` helper of the CAI reference rewriters).
    pub fn raw_spans(&self, node: RecId) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        self.raw_spans_into(node, &mut spans);
        spans
    }

    fn raw_spans_into(&self, node: RecId, spans: &mut Vec<(usize, usize)>) {
        for group in &self.nodes[node as usize].groups {
            for item in group {
                match item {
                    Item::Record(id) => self.raw_spans_into(*id, spans),
                    Item::Raw { start, end } => spans.push((*start, *end)),
                    Item::Bytes(_) => {}
                }
            }
        }
    }

    /// `filterFactionGroups`: drops the groups `remove` accepts, together with their size widths, and returns how
    /// many went. The closure sees the tree (other records) and the group; it must not touch this node's groups.
    pub fn filter_groups<F>(&mut self, node: RecId, mut remove: F) -> Result<usize>
    where
        F: FnMut(&Tree, &[Item], usize) -> Result<bool>,
    {
        let (groups, widths) = {
            let n = &mut self.nodes[node as usize];
            (std::mem::take(&mut n.groups), std::mem::take(&mut n.group_size_widths))
        };
        let mut kept_groups = Vec::with_capacity(groups.len());
        let mut kept_widths = Vec::with_capacity(groups.len());
        let mut removed = 0;
        for (index, group) in groups.into_iter().enumerate() {
            if remove(self, &group, index)? {
                removed += 1;
            } else {
                kept_groups.push(group);
                // `groupSizeWidths[index]` is undefined for a record without nested blocks; the writer reads it as 0.
                kept_widths.push(widths.get(index).copied().unwrap_or(0));
            }
        }
        let n = &mut self.nodes[node as usize];
        n.groups = kept_groups;
        n.group_size_widths = kept_widths;
        Ok(removed)
    }

    /// `replaceByteRange`: substitutes `data` for `start..end`, which must lie inside one raw span. Returns false
    /// when no span covered it.
    pub fn replace_byte_range(&mut self, start: usize, end: usize, data: &[u8]) -> Result<bool> {
        if end <= start {
            bail!("Invalid replacement range [{start}, {end}).");
        }
        let mut stack = vec![self.root];
        while let Some(node) = stack.pop() {
            let group_count = self.nodes[node as usize].groups.len();
            for g in 0..group_count {
                let mut index = 0;
                while index < self.nodes[node as usize].groups[g].len() {
                    match &self.nodes[node as usize].groups[g][index] {
                        Item::Record(id) => {
                            stack.push(*id);
                        }
                        Item::Raw { start: s, end: e } if start >= *s && end <= *e => {
                            let (s, e) = (*s, *e);
                            let mut replacement = Vec::with_capacity(3);
                            if start > s {
                                replacement.push(Item::Raw { start: s, end: start });
                            }
                            replacement.push(Item::Bytes(data.into()));
                            if end < e {
                                replacement.push(Item::Raw { start: end, end: e });
                            }
                            self.nodes[node as usize].groups[g].splice(index..index + 1, replacement);
                            return Ok(true);
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
        }
        Ok(false)
    }

    /// `replaceByteRanges`: ordered, non-overlapping replacements applied in one traversal. `ranges` need not be
    /// sorted. Returns the number applied.
    pub fn replace_byte_ranges(&mut self, replacements: Vec<(usize, usize, Box<[u8]>)>) -> Result<usize> {
        let root = self.root;
        self.replace_byte_ranges_in(root, replacements)
    }

    /// Same, rooted at `node` (the TS passes `manager` for the influence-map rewrites).
    pub fn replace_byte_ranges_in(
        &mut self,
        node: RecId,
        mut replacements: Vec<(usize, usize, Box<[u8]>)>,
    ) -> Result<usize> {
        if replacements.is_empty() {
            return Ok(0);
        }
        replacements.sort_by_key(|r| r.0);
        for index in 0..replacements.len() {
            let (start, end, _) = &replacements[index];
            if end <= start {
                bail!("Invalid replacement range [{start}, {end}).");
            }
            if index > 0 && *start < replacements[index - 1].1 {
                bail!("Overlapping replacement ranges at {start}.");
            }
        }
        let total = replacements.len();
        let mut next = 0usize;
        let mut replacements: Vec<Option<(usize, usize, Box<[u8]>)>> = replacements.into_iter().map(Some).collect();
        self.visit_replace(node, &mut replacements, &mut next)?;
        if next != total {
            let (start, end, _) = replacements[next].as_ref().unwrap();
            bail!("No raw span covered replacement range [{start}, {end}).");
        }
        Ok(next)
    }

    fn visit_replace(
        &mut self,
        record: RecId,
        replacements: &mut [Option<(usize, usize, Box<[u8]>)>],
        next: &mut usize,
    ) -> Result<()> {
        let group_count = self.nodes[record as usize].groups.len();
        for g in 0..group_count {
            let mut index = 0;
            while index < self.nodes[record as usize].groups[g].len() {
                let (span_start, span_end) = match &self.nodes[record as usize].groups[g][index] {
                    Item::Record(id) => {
                        let id = *id;
                        self.visit_replace(id, replacements, next)?;
                        index += 1;
                        continue;
                    }
                    Item::Raw { start, end } => (*start, *end),
                    Item::Bytes(_) => {
                        index += 1;
                        continue;
                    }
                };
                let mut parts: Vec<Item> = Vec::new();
                let mut cursor = span_start;
                while *next < replacements.len() {
                    let (r_start, r_end, _) = replacements[*next].as_ref().unwrap();
                    if *r_start >= span_end {
                        break;
                    }
                    if *r_start < span_start || *r_end > span_end || *r_start < cursor {
                        bail!("Replacement range [{r_start}, {r_end}) is not covered by one raw span.");
                    }
                    let (r_start, r_end) = (*r_start, *r_end);
                    if r_start > cursor {
                        parts.push(Item::Raw { start: cursor, end: r_start });
                    }
                    let (_, _, data) = replacements[*next].take().unwrap();
                    parts.push(Item::Bytes(data));
                    cursor = r_end;
                    *next += 1;
                }
                if parts.is_empty() {
                    index += 1;
                    continue;
                }
                if cursor < span_end {
                    parts.push(Item::Raw { start: cursor, end: span_end });
                }
                let added = parts.len();
                self.nodes[record as usize].groups[g].splice(index..index + 1, parts);
                index += added;
            }
        }
        Ok(())
    }
}

struct ChildEntry {
    id: RecId,
    start: usize,
    end: usize,
}

struct OpenRecord {
    id: RecId,
    group_ranges: Vec<(usize, usize)>,
    group_children: Vec<Vec<ChildEntry>>,
    group_cursor: usize,
}

fn read_group_ranges(
    buf: &[u8],
    block_start: usize,
    block_end: usize,
    group_count: u64,
    has_nested: bool,
) -> Result<(Vec<(usize, usize)>, Vec<usize>)> {
    if !has_nested {
        return Ok((vec![(block_start, block_end)], Vec::new()));
    }
    let mut ranges = Vec::new();
    let mut widths = Vec::new();
    let mut offset = block_start;
    let mut index = 0u64;
    while index < group_count {
        let (size, next) = read_cauleb128_unchecked(buf, offset, || format!("Invalid CAULEB128 integer at offset {offset}."))?;
        let start = next;
        let end = start + size as usize;
        if end > block_end {
            bail!("CAAB group {index} at {offset} exceeds its block ({end} > {block_end}).");
        }
        ranges.push((start, end));
        widths.push(next - offset);
        offset = end;
        index += 1;
    }
    if offset != block_end {
        bail!("CAAB group list ended at {offset}, expected {block_end}.");
    }
    Ok((ranges, widths))
}

fn build_group_items(range: (usize, usize), children: &[ChildEntry]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut cursor = range.0;
    for child in children {
        if child.start > cursor {
            items.push(Item::Raw { start: cursor, end: child.start });
        }
        items.push(Item::Record(child.id));
        cursor = child.end;
    }
    if cursor < range.1 {
        items.push(Item::Raw { start: cursor, end: range.1 });
    }
    items
}

struct Builder<'a> {
    buf: &'a [u8],
    nodes: Vec<RecordNode>,
    stack: Vec<OpenRecord>,
    name_index: HashMap<&'a str, usize>,
    root: Option<RecId>,
    /// Sorted byte offsets a sparse tree must keep reachable (see [`build_sparse_tree`]); None keeps every record.
    keep: Option<&'a [usize]>,
    /// Depth inside a record that is left as raw bytes.
    skip_depth: usize,
}

impl<'a> Visitor for Builder<'a> {
    fn record_start(&mut self, record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if self.skip_depth > 0 {
            self.skip_depth += 1;
            return Ok(());
        }
        let buf = self.buf;
        let is_root = self.stack.is_empty();
        if let (Some(keep), false) = (self.keep, is_root) {
            // A record stays a node only when it contains a kept offset; otherwise (with everything below it) it is
            // part of its parent's raw bytes, which the writer reproduces verbatim.
            let first = keep.partition_point(|offset| *offset < record.start_offset);
            if first >= keep.len() || keep[first] >= record.block_end_offset {
                self.skip_depth = 1;
                return Ok(());
            }
        }
        let has_nested = record.flags & RECORD_FLAG_HAS_NESTED_BLOCKS != 0;
        let size_field_offset = record.start_offset
            + 1
            + if is_root || record.flags & RECORD_FLAG_HAS_NON_OPTIMIZED_INFO != 0 { 3 } else { 1 };
        let (_, after_block) = read_cauleb128_unchecked(buf, size_field_offset, || {
            format!("Invalid CAULEB128 integer at offset {size_field_offset}.")
        })?;
        let block_size_width = after_block - size_field_offset;
        let mut group_count_width = 0;
        if has_nested {
            let (_, after_count) = read_cauleb128_unchecked(buf, after_block, || {
                format!("Invalid CAULEB128 integer at offset {after_block}.")
            })?;
            group_count_width = after_count - after_block;
        }
        let Some(&name_index) = self.name_index.get(record.name) else {
            bail!("Record name {} is not in the record-name table.", record.name);
        };
        let (ranges, widths) = read_group_ranges(
            buf,
            record.block_start_offset,
            record.block_end_offset,
            record.group_count,
            has_nested,
        )?;
        let id = self.nodes.len() as RecId;
        self.nodes.push(RecordNode {
            name_index,
            version: record.version,
            flags: record.flags,
            is_root,
            has_nested_blocks: has_nested,
            groups: Vec::new(),
            block_size_width,
            group_count_width,
            group_size_widths: widths,
            block_size: 0,
            total_size: 0,
        });
        let group_children = ranges.iter().map(|_| Vec::new()).collect();
        self.stack.push(OpenRecord { id, group_ranges: ranges, group_children, group_cursor: 0 });

        if is_root {
            self.root = Some(id);
            return Ok(());
        }
        let parent = self.stack.len() - 2;
        let parent = &mut self.stack[parent];
        while parent.group_cursor < parent.group_ranges.len()
            && record.start_offset >= parent.group_ranges[parent.group_cursor].1
        {
            parent.group_cursor += 1;
        }
        let group_index = parent.group_cursor;
        if group_index >= parent.group_ranges.len()
            || record.start_offset < parent.group_ranges[group_index].0
            || record.block_end_offset > parent.group_ranges[group_index].1
        {
            bail!("Record {} at {} fell outside every parent group.", record.name, record.start_offset);
        }
        parent.group_children[group_index].push(ChildEntry {
            id,
            start: record.start_offset,
            end: record.block_end_offset,
        });
        Ok(())
    }

    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if self.skip_depth > 0 {
            self.skip_depth -= 1;
            return Ok(());
        }
        let Some(open) = self.stack.pop() else {
            bail!("CAAB record end without a matching start.");
        };
        let groups = open
            .group_ranges
            .iter()
            .zip(open.group_children.iter())
            .map(|(range, children)| build_group_items(*range, children))
            .collect();
        self.nodes[open.id as usize].groups = groups;
        Ok(())
    }
}

/// `buildCaabTree`.
pub fn build_tree(buf: &[u8], record_names_offset: usize, tables: &StringTables) -> Result<Tree> {
    build_tree_keeping(buf, record_names_offset, tables, None)
}

/// A tree that only materialises the records containing one of `keep` (sorted byte offsets) and the root; every other
/// record is left inside its parent's raw bytes. Writing such a tree gives the same bytes as writing the full tree
/// whenever an untouched record re-encodes to its own bytes, which holds unless the record-name table repeats a name
/// (the tree maps a name to its first index): callers check [`record_names_are_unique`] first.
pub fn build_sparse_tree(buf: &[u8], record_names_offset: usize, tables: &StringTables, keep: &[usize]) -> Result<Tree> {
    build_tree_keeping(buf, record_names_offset, tables, Some(keep))
}

/// True when no record name appears twice in the table.
pub fn record_names_are_unique(tables: &StringTables) -> bool {
    let mut seen: HashSet<&str> = HashSet::new();
    tables.record_names.iter().all(|name| seen.insert(name.as_str()))
}

fn build_tree_keeping(
    buf: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    keep: Option<&[usize]>,
) -> Result<Tree> {
    let mut name_index: HashMap<&str, usize> = HashMap::new();
    for (index, name) in tables.record_names.iter().enumerate() {
        name_index.entry(name.as_str()).or_insert(index);
    }
    let mut builder =
        Builder { buf, nodes: Vec::new(), stack: Vec::new(), name_index, root: None, keep, skip_depth: 0 };
    walk_nodes(buf, record_names_offset, tables, &mut builder)?;
    let Some(root) = builder.root else {
        return Err(EsfError("CAAB node section contained no root record.".to_string()));
    };
    if !builder.stack.is_empty() {
        bail!("CAAB tree ended with {} unclosed records.", builder.stack.len());
    }
    let nodes = builder.nodes;
    Ok(Tree { nodes, names: tables.record_names.clone(), root })
}
