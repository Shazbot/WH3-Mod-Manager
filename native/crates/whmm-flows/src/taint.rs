//! Provenance of partly read tables inside a flow run: a port of `src/nodeGraph/partialFlowTaint.ts`.
//!
//! A DB or LOC file whose parser stopped partway keeps its complete rows and carries a parse error. Flows may read and
//! use those rows, but nothing derived from them may be saved. The taint is tracked next to the node results:
//! every node runs with a `TaintScope` (the AsyncLocalStorage store of the TypeScript); the finished result gets a
//! `ResultTaint`; the executor feeds a node the `InputTaint` of the live edges that built its input. A node that does
//! nothing special outputs (input taint + taint it read), so unknown node types over-block.
use std::collections::HashMap;

use serde::Serialize;
use whmm_core::js::lower;

/// A partly read file a result depends on.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartialSource {
    /// Packed file name of the partly read file.
    pub file: String,
    /// Pack that carried it, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    pub reason: String,
    /// The input's provenance could not be established (single-node run, missing result record).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified: Option<bool>,
}

pub type TaintSet = Vec<PartialSource>;

/// Taint of one payload. An entry's effective taint is `base` plus its own `tables[i]` (when `tables` is aligned with
/// the payload's table list). `ghost` is taint of entries that no longer exist but whose absence may matter.
#[derive(Clone, Debug, PartialEq, Default, Serialize)]
pub struct DataTaint {
    pub base: TaintSet,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tables: Option<Vec<TaintSet>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ghost: Option<TaintSet>,
}

impl DataTaint {
    pub fn clean() -> Self {
        Self::default()
    }
    pub fn base(base: TaintSet) -> Self {
        Self { base, tables: None, ghost: None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResultTaint {
    pub data: DataTaint,
    /// Multi-output nodes (Generate Rows, Multi-Filter): taint of `data[handle]`.
    #[serde(rename = "byHandle", skip_serializing_if = "Option::is_none", serialize_with = "serialize_by_handle")]
    pub by_handle: Option<Vec<(String, DataTaint)>>,
    /// Taint of `elseData`.
    #[serde(rename = "else", skip_serializing_if = "Option::is_none")]
    pub else_data: Option<DataTaint>,
}

fn serialize_by_handle<S: serde::Serializer>(value: &Option<Vec<(String, DataTaint)>>, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let entries = value.as_deref().unwrap_or(&[]);
    let mut map = serializer.serialize_map(Some(entries.len()))?;
    for (key, taint) in entries {
        map.serialize_entry(key, taint)?;
    }
    map.end()
}

impl ResultTaint {
    pub fn data(data: DataTaint) -> Self {
        Self { data, by_handle: None, else_data: None }
    }
    pub fn by_handle_get(&self, handle: &str) -> Option<&DataTaint> {
        self.by_handle.as_ref().and_then(|entries| entries.iter().find(|(key, _)| key == handle).map(|(_, v)| v))
    }
}

/// Taint of what a node received, shaped like the input it was given.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct InputTaint {
    /// The caller could not supply provenance (single-node IPC). Sinks refuse, everything else over-blocks.
    pub untrusted: bool,
    pub single: Option<DataTaint>,
    pub list: Option<Vec<DataTaint>>,
    /// Handle name (after `input-table:`) to taint, in insertion order.
    pub handles: Option<Vec<(String, DataTaint)>>,
}

impl InputTaint {
    pub fn single(taint: DataTaint) -> Self {
        Self { single: Some(taint), ..Self::default() }
    }
    pub fn list(taints: Vec<DataTaint>) -> Self {
        Self { list: Some(taints), ..Self::default() }
    }
}

/// Single-node IPC: the renderer chose the input and nothing can vouch for it.
pub fn untrusted_input() -> InputTaint {
    InputTaint { untrusted: true, ..InputTaint::default() }
}

fn unverified_source() -> PartialSource {
    PartialSource {
        file: "<unverified input>".into(),
        pack: None,
        reason: "the provenance of this data is unknown".into(),
        unverified: Some(true),
    }
}

pub fn unverified() -> TaintSet {
    vec![unverified_source()]
}

/// What a result with no taint record counts as: fail closed.
pub fn unverified_result() -> ResultTaint {
    ResultTaint::data(DataTaint::base(unverified()))
}

fn same_file(left: &PartialSource, right: &PartialSource) -> bool {
    lower(&left.file) == lower(&right.file)
}

fn pack_eq(left: &Option<String>, right: &Option<String>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => lower(a) == lower(b),
        (None, None) => true,
        _ => false,
    }
}

/// Adds `source` to `list` unless an equal or more specific entry exists. Returns whether `list` changed.
fn add_source(list: &mut Vec<PartialSource>, source: &PartialSource) -> bool {
    for existing in list.iter_mut() {
        if !same_file(existing, source) {
            continue;
        }
        if pack_eq(&existing.pack, &source.pack) {
            return false;
        }
        if source.pack.is_none() {
            return false;
        }
        if existing.pack.is_none() {
            *existing = source.clone();
            return true;
        }
    }
    list.push(source.clone());
    true
}

/// `unionTaint`: with one non-empty set the set itself, with several a de-duplicated merge in order.
pub fn union_taint(sets: &[&[PartialSource]]) -> TaintSet {
    let non_empty: Vec<&[PartialSource]> = sets.iter().copied().filter(|set| !set.is_empty()).collect();
    match non_empty.len() {
        0 => Vec::new(),
        1 => non_empty[0].to_vec(),
        _ => {
            let mut merged = Vec::new();
            for set in non_empty {
                for source in set {
                    add_source(&mut merged, source);
                }
            }
            merged
        }
    }
}

pub fn data_whole(data: Option<&DataTaint>) -> TaintSet {
    let Some(data) = data else { return Vec::new() };
    if data.tables.is_none() && data.ghost.is_none() {
        return data.base.clone();
    }
    let mut sets: Vec<&[PartialSource]> = vec![&data.base];
    for table in data.tables.iter().flatten() {
        sets.push(table);
    }
    if let Some(ghost) = &data.ghost {
        sets.push(ghost);
    }
    union_taint(&sets)
}

/// Effective taint of entry `index` of a payload with `count` entries. Misaligned data counts as the whole.
pub fn entry_taint(data: Option<&DataTaint>, index: usize, count: usize) -> TaintSet {
    let Some(data) = data else { return Vec::new() };
    let Some(tables) = &data.tables else { return data.base.clone() };
    if tables.len() != count {
        return data_whole(Some(data));
    }
    // `unionTaint(base, tables[index])`; an index past the end is `undefined`, which is skipped.
    let own: &[PartialSource] = tables.get(index).map(Vec::as_slice).unwrap_or(&[]);
    union_taint(&[&data.base, own])
}

pub fn input_whole_taint(input: &InputTaint) -> TaintSet {
    let mut parts: Vec<TaintSet> = Vec::new();
    if input.untrusted {
        parts.push(unverified());
    }
    if let Some(single) = &input.single {
        parts.push(data_whole(Some(single)));
    }
    for item in input.list.iter().flatten() {
        parts.push(data_whole(Some(item)));
    }
    for (_, item) in input.handles.iter().flatten() {
        parts.push(data_whole(Some(item)));
    }
    let refs: Vec<&[PartialSource]> = parts.iter().map(Vec::as_slice).collect();
    union_taint(&refs)
}

/// Taint of an output made of `groups` of an input with `count` entries (one source per output entry; an entry made
/// from several inputs lists them all). Inputs not used move to `ghost` unless `keep_dropped_as_ghost` is false.
pub fn select_entries(
    input: Option<&DataTaint>,
    count: usize,
    groups: &[Vec<usize>],
    keep_dropped_as_ghost: bool,
) -> DataTaint {
    let Some(input) = input else { return DataTaint::clean() };
    let aligned = input.tables.as_ref().filter(|tables| tables.len() == count);
    let Some(input_tables) = aligned else { return DataTaint::base(data_whole(Some(input))) };
    let mut used = vec![false; count];
    let mut tables: Vec<TaintSet> = Vec::new();
    for group in groups {
        let mut sets: Vec<&[PartialSource]> = Vec::new();
        for &index in group {
            if index < count {
                used[index] = true;
            }
            if let Some(set) = input_tables.get(index) {
                sets.push(set);
            }
        }
        tables.push(union_taint(&sets));
    }
    let mut ghost = input.ghost.clone();
    if keep_dropped_as_ghost {
        let dropped: Vec<&[PartialSource]> =
            (0..count).filter(|index| !used[*index]).map(|index| input_tables[index].as_slice()).collect();
        let mut sets: Vec<&[PartialSource]> = Vec::new();
        if let Some(existing) = &ghost {
            sets.push(existing);
        }
        sets.extend(dropped);
        ghost = Some(union_taint(&sets));
    }
    DataTaint {
        base: input.base.clone(),
        tables: Some(tables),
        ghost: ghost.filter(|set| !set.is_empty()),
    }
}

/// Taint of several payloads whose table lists were concatenated in order.
pub fn concat_entries(parts: &[(DataTaint, usize)]) -> DataTaint {
    let mut tables: Vec<TaintSet> = Vec::new();
    let mut ghosts: Vec<TaintSet> = Vec::new();
    for (taint, count) in parts {
        if let Some(ghost) = &taint.ghost {
            ghosts.push(ghost.clone());
        }
        if *count == 0 {
            ghosts.push(data_whole(Some(taint)));
            continue;
        }
        for index in 0..*count {
            tables.push(entry_taint(Some(taint), index, *count));
        }
    }
    let refs: Vec<&[PartialSource]> = ghosts.iter().map(Vec::as_slice).collect();
    let ghost = union_taint(&refs);
    DataTaint { base: Vec::new(), tables: Some(tables), ghost: if ghost.is_empty() { None } else { Some(ghost) } }
}

/// A save refused because its data derives from a partly read table.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialSaveRefusal {
    pub message: String,
    pub sources: TaintSet,
}

pub fn describe_partial_sources(sources: &[PartialSource]) -> String {
    let first = &sources[0];
    if first.unverified == Some(true) {
        return "the provenance of its input is unknown (a single node was run on its own); run the whole flow instead"
            .into();
    }
    let more = if sources.len() > 1 {
        format!(" (and {} more partial file{})", sources.len() - 1, if sources.len() > 2 { "s" } else { "" })
    } else {
        String::new()
    };
    let pack = first.pack.as_ref().map(|pack| format!(" from {pack}")).unwrap_or_default();
    format!("it is derived from partial table '{}'{}: {}{}", first.file, pack, first.reason, more)
}

fn refuse(label: &str, sources: &[PartialSource]) -> PartialSaveRefusal {
    PartialSaveRefusal {
        message: format!("Cannot save from {label}: {}", describe_partial_sources(sources)),
        sources: sources.to_vec(),
    }
}

/// An entry of a Save Changes table selection, as the sink check sees it.
#[derive(Clone, Debug, Default)]
pub struct SinkTableEntry {
    pub name: Option<String>,
    pub file_name: Option<String>,
    pub output_file_name: Option<String>,
    /// The entry is an explicit raw-byte copy (outputFileName with a buffer).
    pub raw: bool,
    pub source_pack: Option<String>,
    pub packed_file_name: Option<String>,
}

fn is_own_marker(source: &PartialSource, entry: &SinkTableEntry) -> bool {
    let names: Vec<String> = [&entry.packed_file_name, &entry.name, &entry.file_name, &entry.output_file_name]
        .into_iter()
        .filter_map(|value| value.as_ref().filter(|text| !text.is_empty()).map(|text| lower(text)))
        .collect();
    if !names.contains(&lower(&source.file)) {
        return false;
    }
    if let (Some(pack), Some(entry_pack)) = (&source.pack, &entry.source_pack) {
        if lower(pack) != lower(entry_pack) {
            return false;
        }
    }
    true
}

/// Proof that a sink checked its data.
#[derive(Clone, Debug, PartialEq)]
pub struct SinkClearance {
    pub label: String,
}

/// The per-node store: what the node was given and what it touched.
#[derive(Clone, Debug, Default)]
pub struct TaintScope {
    pub input: InputTaint,
    /// Partial files this node touched (cache hits included).
    pub reads: Vec<PartialSource>,
    /// Set by nodes that narrow; `None` means the safe default (input + reads on every output).
    pub output: Option<ResultTaint>,
    /// The narrowing node already accounted for every read (Table Selection analyses them itself).
    pub reads_reviewed: bool,
}

impl TaintScope {
    pub fn new(input: InputTaint) -> Self {
        Self { input, reads: Vec::new(), output: None, reads_reviewed: false }
    }

    /// Records a partial file the running node used.
    pub fn record_partial_file(&mut self, source: PartialSource) {
        add_source(&mut self.reads, &source);
    }

    pub fn record_taint(&mut self, taint: &[PartialSource]) {
        for source in taint {
            add_source(&mut self.reads, source);
        }
    }

    /// What the running node has been exposed to so far: its inputs plus everything it read.
    pub fn current_exposure(&self) -> TaintSet {
        union_taint(&[&input_whole_taint(&self.input), &self.reads])
    }

    pub fn set_narrowed_output(&mut self, output: ResultTaint, reads_reviewed: bool) {
        self.output = Some(output);
        if reads_reviewed {
            self.reads_reviewed = true;
        }
    }

    /// The taint of the running node's single input payload.
    pub fn current_single_input(&self) -> Option<&DataTaint> {
        self.input.single.as_ref()
    }

    /// Taint of all outputs when a node did nothing special, or the narrowed one with unreviewed reads folded in.
    pub fn finalize_result_taint(&self) -> ResultTaint {
        let exposure = union_taint(&[&input_whole_taint(&self.input), &self.reads]);
        let Some(narrowed) = &self.output else {
            return ResultTaint {
                data: DataTaint::base(exposure.clone()),
                by_handle: None,
                else_data: Some(DataTaint::base(exposure)),
            };
        };
        if self.reads_reviewed || self.reads.is_empty() {
            return self.with_untrusted_base(narrowed.clone());
        }
        let mut covered_sets: Vec<TaintSet> = vec![data_whole(Some(&narrowed.data)), data_whole(narrowed.else_data.as_ref())];
        for (_, value) in narrowed.by_handle.iter().flatten() {
            covered_sets.push(data_whole(Some(value)));
        }
        let refs: Vec<&[PartialSource]> = covered_sets.iter().map(Vec::as_slice).collect();
        let covered = union_taint(&refs);
        // Mods share table file names, so a read that knows its pack is only covered by the same pack.
        let missing: Vec<PartialSource> = self
            .reads
            .iter()
            .filter(|read| {
                !covered.iter().any(|source| {
                    same_file(source, read)
                        && (read.pack.is_none()
                            || source.pack.as_ref().map(|pack| lower(pack)) == read.pack.as_ref().map(|pack| lower(pack)))
                })
            })
            .cloned()
            .collect();
        if missing.is_empty() {
            return self.with_untrusted_base(narrowed.clone());
        }
        let extra = union_taint(&[&missing]);
        let widen = |data: &DataTaint| DataTaint { base: union_taint(&[&data.base, &extra]), ..data.clone() };
        self.with_untrusted_base(ResultTaint {
            data: widen(&narrowed.data),
            else_data: narrowed.else_data.as_ref().map(&widen),
            by_handle: narrowed
                .by_handle
                .as_ref()
                .map(|entries| entries.iter().map(|(key, value)| (key.clone(), widen(value))).collect()),
        })
    }

    /// An untrusted input must stay visible on every output, narrowed or not.
    fn with_untrusted_base(&self, output: ResultTaint) -> ResultTaint {
        if !self.input.untrusted {
            return output;
        }
        let unverified_set = unverified();
        let widen = |data: &DataTaint| DataTaint { base: union_taint(&[&data.base, &unverified_set]), ..data.clone() };
        ResultTaint {
            data: widen(&output.data),
            else_data: output.else_data.as_ref().map(&widen),
            by_handle: output
                .by_handle
                .as_ref()
                .map(|entries| entries.iter().map(|(key, value)| (key.clone(), widen(value))).collect()),
        }
    }

    /// Save Changes with a TableSelection. Each entry is checked on its own; one tainted entry refuses the whole node.
    /// A raw entry ignores only its own file's marker. A selection with no entries at all is refused when it is
    /// derived from partial data, because the save would be empty because of it.
    pub fn clear_table_selection_sink(
        &self,
        label: &str,
        entries: &[SinkTableEntry],
    ) -> Result<SinkClearance, PartialSaveRefusal> {
        if self.input.untrusted {
            return Err(refuse(label, &unverified()));
        }
        let data = self.input.single.as_ref();
        for (index, entry) in entries.iter().enumerate() {
            let mut taint = entry_taint(data, index, entries.len());
            if !taint.is_empty() && entry.raw {
                taint.retain(|source| !is_own_marker(source, entry));
            }
            if !taint.is_empty() {
                return Err(refuse(label, &taint));
            }
        }
        if entries.is_empty() {
            let whole = union_taint(&[&data_whole(data), &self.reads]);
            if !whole.is_empty() {
                return Err(refuse(label, &whole));
            }
        }
        Ok(SinkClearance { label: label.to_string() })
    }

    /// A save that found nothing to write although partial data was involved is refused, not reported as a no-op.
    pub fn assert_empty_save_is_not_partial(&self, label: &str) -> Result<(), PartialSaveRefusal> {
        let whole = self.current_exposure();
        if whole.is_empty() {
            Ok(())
        } else {
            Err(refuse(label, &whole))
        }
    }

    /// Sinks that take the whole payload: ChangedColumnSelection, Text, Dump to TSV, Native Patch.
    pub fn clear_whole_sink(&self, label: &str) -> Result<SinkClearance, PartialSaveRefusal> {
        let exposure = self.current_exposure();
        if exposure.is_empty() {
            Ok(SinkClearance { label: label.to_string() })
        } else {
            Err(refuse(label, &exposure))
        }
    }
}

/// Counter output depends on the numbers already used for a source column, whichever flow used them, so its taint
/// spans flows too (`counterTaintByColumn`).
#[derive(Clone, Debug, Default)]
pub struct CounterTaint {
    by_column: HashMap<String, TaintSet>,
}

impl CounterTaint {
    pub fn read_and_merge(&mut self, scope: &mut TaintScope, source_column: &str) {
        let prior = self.by_column.get(source_column).cloned().unwrap_or_default();
        scope.record_taint(&prior);
        let exposure = scope.current_exposure();
        if !exposure.is_empty() || !prior.is_empty() {
            self.by_column.insert(source_column.to_string(), union_taint(&[&prior, &exposure]));
        }
    }
    pub fn reset(&mut self) {
        self.by_column.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(file: &str, pack: Option<&str>) -> PartialSource {
        PartialSource { file: file.into(), pack: pack.map(str::to_string), reason: "cut off".into(), unverified: None }
    }

    #[test]
    fn union_dedupes_and_prefers_the_more_specific_entry() {
        let a = vec![src("db\\a_tables\\x", None)];
        let b = vec![src("DB\\A_TABLES\\X", Some("m.pack"))];
        assert_eq!(union_taint(&[&a, &b]), b);
        assert_eq!(union_taint(&[&b, &a]), b);
        // One non-empty set comes back as it is.
        assert_eq!(union_taint(&[&[], &a]), a);
        assert!(union_taint(&[&[], &[]]).is_empty());
        // Different packs keep both.
        let c = vec![src("db\\a_tables\\x", Some("n.pack"))];
        assert_eq!(union_taint(&[&b, &c]).len(), 2);
    }

    #[test]
    fn entry_taint_is_base_plus_own_entry_and_whole_when_misaligned() {
        let data = DataTaint {
            base: vec![src("base", None)],
            tables: Some(vec![vec![], vec![src("t1", None)]]),
            ghost: Some(vec![src("gone", None)]),
        };
        assert_eq!(entry_taint(Some(&data), 0, 2), vec![src("base", None)]);
        assert_eq!(entry_taint(Some(&data), 1, 2).len(), 2);
        // Misaligned: the whole (base, every entry and the ghost).
        assert_eq!(entry_taint(Some(&data), 0, 3).len(), 3);
        assert!(entry_taint(None, 0, 1).is_empty());
    }

    #[test]
    fn select_entries_moves_dropped_inputs_to_the_ghost() {
        let input = DataTaint {
            base: vec![],
            tables: Some(vec![vec![src("a", None)], vec![src("b", None)], vec![src("c", None)]]),
            ghost: None,
        };
        let out = select_entries(Some(&input), 3, &[vec![2]], true);
        assert_eq!(out.tables, Some(vec![vec![src("c", None)]]));
        assert_eq!(out.ghost, Some(vec![src("a", None), src("b", None)]));
        let kept = select_entries(Some(&input), 3, &[vec![0, 1]], false);
        assert_eq!(kept.tables, Some(vec![vec![src("a", None), src("b", None)]]));
        assert_eq!(kept.ghost, None);
        // A misaligned input collapses to its whole.
        assert_eq!(select_entries(Some(&input), 2, &[vec![0]], true).tables, None);
    }

    #[test]
    fn concat_entries_records_empty_parts_as_ghost() {
        let part = DataTaint::base(vec![src("a", None)]);
        let out = concat_entries(&[(part.clone(), 2), (part, 0)]);
        assert_eq!(out.tables.as_ref().unwrap().len(), 2);
        assert_eq!(out.ghost, Some(vec![src("a", None)]));
    }

    #[test]
    fn default_result_taint_is_input_plus_reads_on_data_and_else() {
        let mut scope = TaintScope::new(InputTaint::single(DataTaint::base(vec![src("in", None)])));
        scope.record_partial_file(src("read", None));
        let result = scope.finalize_result_taint();
        assert_eq!(result.data.base.len(), 2);
        assert_eq!(result.else_data.as_ref().unwrap().base.len(), 2);
        assert!(result.by_handle.is_none());
    }

    #[test]
    fn narrowed_output_is_widened_by_unreviewed_reads_only() {
        let mut scope = TaintScope::new(InputTaint::default());
        scope.record_partial_file(src("read", Some("m.pack")));
        scope.set_narrowed_output(ResultTaint::data(DataTaint::clean()), false);
        assert_eq!(scope.finalize_result_taint().data.base, vec![src("read", Some("m.pack"))]);
        scope.set_narrowed_output(ResultTaint::data(DataTaint::base(vec![src("read", Some("m.pack"))])), false);
        assert_eq!(scope.finalize_result_taint().data.base.len(), 1);
        // Reviewed reads are not folded in again.
        scope.set_narrowed_output(ResultTaint::data(DataTaint::clean()), true);
        assert!(scope.finalize_result_taint().data.base.is_empty());
    }

    #[test]
    fn an_untrusted_input_stays_visible_on_a_narrowed_output() {
        let mut scope = TaintScope::new(untrusted_input());
        scope.set_narrowed_output(ResultTaint::data(DataTaint::clean()), true);
        assert_eq!(scope.finalize_result_taint().data.base[0].unverified, Some(true));
    }

    #[test]
    fn table_selection_sink_checks_each_entry_and_ignores_a_raw_entrys_own_marker() {
        let input = DataTaint { base: vec![], tables: Some(vec![vec![], vec![src("db\\x_tables\\f", Some("m.pack"))]]), ghost: None };
        let scope = TaintScope::new(InputTaint::single(input));
        let clean = SinkTableEntry { name: Some("a".into()), ..SinkTableEntry::default() };
        let tainted =
            SinkTableEntry { name: Some("db\\x_tables\\f".into()), source_pack: Some("m.pack".into()), ..Default::default() };
        let refusal = scope.clear_table_selection_sink("Save Changes", &[clean.clone(), tainted.clone()]).unwrap_err();
        assert!(refusal.message.starts_with("Cannot save from Save Changes: it is derived from partial table 'db\\x_tables\\f' from m.pack: cut off"));
        let raw = SinkTableEntry { raw: true, ..tainted };
        assert!(scope.clear_table_selection_sink("Save Changes", &[clean, raw]).is_ok());
    }

    #[test]
    fn sinks_refuse_untrusted_input_and_empty_selections_derived_from_partial_data() {
        let untrusted = TaintScope::new(untrusted_input());
        let refusal = untrusted.clear_table_selection_sink("Save Changes", &[]).unwrap_err();
        assert!(refusal.message.contains("run the whole flow instead"));
        let partial = TaintScope::new(InputTaint::single(DataTaint::base(vec![src("f", None)])));
        assert!(partial.clear_table_selection_sink("Save Changes", &[]).is_err());
        assert!(partial.clear_whole_sink("Dump").is_err());
        assert!(partial.assert_empty_save_is_not_partial("Save Changes").is_err());
        let clean = TaintScope::new(InputTaint::default());
        assert!(clean.clear_table_selection_sink("Save Changes", &[]).is_ok());
        assert!(clean.clear_whole_sink("Dump").is_ok());
    }

    #[test]
    fn describes_more_than_one_partial_file() {
        let sources = vec![src("a", None), src("b", None), src("c", Some("p.pack"))];
        assert_eq!(
            describe_partial_sources(&sources),
            "it is derived from partial table 'a': cut off (and 2 more partial files)"
        );
        assert!(describe_partial_sources(&sources[..2]).ends_with("(and 1 more partial file)"));
    }

    #[test]
    fn counter_taint_spans_scopes_until_reset() {
        let mut counters = CounterTaint::default();
        let mut first = TaintScope::new(InputTaint::single(DataTaint::base(vec![src("in", None)])));
        counters.read_and_merge(&mut first, "col");
        let mut second = TaintScope::new(InputTaint::default());
        counters.read_and_merge(&mut second, "col");
        assert_eq!(second.reads, vec![src("in", None)]);
        counters.reset();
        let mut third = TaintScope::new(InputTaint::default());
        counters.read_and_merge(&mut third, "col");
        assert!(third.reads.is_empty());
    }
}
