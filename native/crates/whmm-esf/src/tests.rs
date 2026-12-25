// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Unit tests: ports of the colocated `tools/esf/src/**/*.test.ts` cases (which no script runs) plus codec checks.

use std::collections::{HashMap, HashSet};

use crate::caab::{
    parse_string_tables, parse_tables_for, read_caab_header, read_cauleb128, walk_nodes, StringTableFormat,
    StringTables, Value, ValueKind, Visitor,
};
use crate::edit::cai_faction_ids::read_leading_values;
use crate::edit::cai_military_force_slots::{remove_cai_military_force_slots, validate_cai_military_force_slots};
use crate::edit::cai_mobile_dependents::{remove_cai_mobile_dependents, MobileDependents};
use crate::edit::cai_technologies::{remove_orphan_cai_technologies, validate_cai_technology_trees};
use crate::edit::ids::{decode_u32, encode_u32};
use crate::edit::remove_factions::{faction_id_remapping, region_referenced_faction_key};
use crate::error::Result;
use crate::tree::{build_tree, Item, RecId, RecordNode, Tree};
use crate::writer::{cauleb128_length, write_caab_buffer, write_cauleb128};

/// Hand-built trees: `raw` appends encoded values to a shared source buffer and returns the span.
struct Fx {
    source: Vec<u8>,
    tree: Tree,
}

impl Fx {
    fn new() -> Self {
        Fx { source: Vec::new(), tree: Tree { nodes: Vec::new(), names: Vec::new(), root: 0 } }
    }

    fn raw(&mut self, values: &[u32]) -> Item {
        let start = self.source.len();
        for v in values {
            self.source.extend_from_slice(&encode_u32(*v));
        }
        Item::Raw { start, end: self.source.len() }
    }

    fn rec(&mut self, name: &str, groups: Vec<Vec<Item>>) -> RecId {
        let name_index = match self.tree.names.iter().position(|n| n == name) {
            Some(i) => i,
            None => {
                self.tree.names.push(name.to_string());
                self.tree.names.len() - 1
            }
        };
        let widths = (0..groups.len()).map(|i| i + 1).collect();
        self.tree.nodes.push(RecordNode {
            name_index,
            version: 0,
            flags: 0xe0,
            is_root: false,
            has_nested_blocks: true,
            groups,
            block_size_width: 1,
            group_count_width: 1,
            group_size_widths: widths,
            block_size: 0,
            total_size: 0,
        });
        (self.tree.nodes.len() - 1) as RecId
    }

    fn finish(mut self, root: RecId) -> Self {
        self.tree.root = root;
        self
    }
}

#[test]
fn batch_id_mapping_preserves_id1_and_compacts_nonadjacent_deletions() {
    let map = faction_id_remapping(6, &HashSet::from([0, 2, 5]));
    let mut entries: Vec<_> = map.into_iter().collect();
    entries.sort();
    assert_eq!(entries, vec![(1, 1), (3, 2), (5, 3), (6, 4)]);
}

#[test]
fn adjacent_deletions_match_the_verified_layout() {
    let map = faction_id_remapping(808, &HashSet::from([559, 560]));
    assert_eq!(map.len(), 807);
    assert!(!map.contains_key(&561));
    assert!(!map.contains_key(&562));
    assert_eq!(map[&560], 560);
    assert_eq!(map[&563], 561);
    assert_eq!(map[&809], 807);
}

#[test]
fn filter_groups_keeps_each_surviving_row_with_its_size_width() {
    let mut fx = Fx::new();
    let groups = (1..=4u32).map(|n| vec![Item::Bytes(vec![n as u8].into())]).collect();
    let node = fx.rec("TEST", groups);
    fx.tree.node_mut(node).group_size_widths = vec![1, 3, 2, 4];
    let removed = fx.tree.filter_groups(node, |_, _, i| Ok(i == 0 || i == 2)).unwrap();
    assert_eq!(removed, 2);
    let n = fx.tree.node(node);
    assert!(matches!(&n.groups[0][0], Item::Bytes(b) if **b == [2]));
    assert!(matches!(&n.groups[1][0], Item::Bytes(b) if **b == [4]));
    assert_eq!(n.group_size_widths, vec![3, 4]);
}

fn ascii_value(text: &str) -> Value<'_> {
    Value { marker: 0x0f, kind: ValueKind::Ascii, num: 1, text: Some(text), payload: (0, 0), start: 0, end: 5 }
}

#[test]
fn region_and_building_owners_inside_regions_array_are_region_references() {
    let stack = ["ROOT", "REGIONS_ARRAY", "REGION"];
    assert_eq!(region_referenced_faction_key(&ascii_value("a"), &stack), Some("a"));
    let stack = ["ROOT", "REGIONS_ARRAY", "BUILDING_BASE"];
    assert_eq!(region_referenced_faction_key(&ascii_value("b"), &stack), Some("b"));
}

#[test]
fn preview_ownerships_by_theatre_are_region_references() {
    let stack = ["REGION_OWNERSHIPS_BY_THEATRE", "REGION_OWNERSHIPS"];
    assert_eq!(region_referenced_faction_key(&ascii_value("c"), &stack), Some("c"));
}

#[test]
fn other_values_and_empty_text_are_not_region_references() {
    assert_eq!(region_referenced_faction_key(&ascii_value("d"), &["ROOT", "FACTION_ARRAY", "REGION"]), None);
    assert_eq!(region_referenced_faction_key(&ascii_value("e"), &["REGIONS_ARRAY", "OTHER"]), None);
    let number = Value { marker: 0x08, kind: ValueKind::U32, num: 1, text: None, payload: (0, 0), start: 0, end: 5 };
    assert_eq!(region_referenced_faction_key(&number, &["REGIONS_ARRAY", "REGION"]), None);
    assert_eq!(region_referenced_faction_key(&ascii_value(""), &["REGIONS_ARRAY", "REGION"]), None);
}

#[test]
fn native_24_bit_ids_decode_big_endian() {
    let sample = [0x18, 0x01, 0x03, 0x7a]; // Native dump ID66426.
    let d = decode_u32(&sample, 0).unwrap();
    assert_eq!((d.value, d.width), (66426, 4));
    assert_eq!(*encode_u32(66426), sample);
    assert_eq!(decode_u32(&[0x17, 1, 1], 0).unwrap().value, 257);
    assert_eq!(decode_u32(&[0x18, 1, 1, 0], 0).unwrap().value, 65792);
    for id in [0, 1, 255, 256, 65535, 65536, 65792, 0xffffff, 0x1000000] {
        assert_eq!(decode_u32(&encode_u32(id), 0).unwrap().value, id);
    }
    assert_eq!(*encode_u32(65536), [0x18, 1, 0, 0]);
}

#[test]
fn decode_u32_rejects_other_markers_with_the_typescript_text() {
    let err = decode_u32(&[0x06, 1], 0).unwrap_err();
    assert_eq!(err.0, "Expected a u32 value at offset 0, found marker 0x6.");
}

#[test]
fn leading_values_decode_the_native_24_bit_id() {
    let mut fx = Fx::new();
    fx.source.extend_from_slice(&[0x18, 0x01, 0x03, 0x7a]);
    let node = fx.rec("ROOT", vec![vec![Item::Raw { start: 0, end: 4 }]]);
    assert_eq!(read_leading_values(&fx.tree, node, &fx.source, 1).unwrap()[0].value, 66426);
}

#[test]
fn leading_values_mix_signed_and_unsigned_families() {
    let mut fx = Fx::new();
    // u32 zero, i32 zero, i32 byte -2, i32 24-bit (little endian) -3, then a marker that is not an integer.
    fx.source.extend_from_slice(&[0x14, 0x19, 0x1a, 0xfe, 0x1c, 0xfd, 0xff, 0xff, 0x0f]);
    let node = fx.rec("R", vec![vec![Item::Raw { start: 0, end: 9 }]]);
    let values = read_leading_values(&fx.tree, node, &fx.source, 8).unwrap();
    let got: Vec<(i64, bool)> = values.iter().map(|v| (v.value, v.signed)).collect();
    assert_eq!(got, vec![(0, false), (0, true), (-2, true), (-3, true)]);
}

// ---- caiMilitaryForceSlots.test.ts ----

fn military_fixture() -> (Fx, RecId, Vec<Vec<Item>>) {
    let mut fx = Fx::new();
    let mut rows = Vec::new();
    for ids in [[595, 0, 0], [0, 595, 0], [0, 596, 0], [0, 0, 595]] {
        let raw = fx.raw(&ids);
        let slot = fx.rec("CAI_BUILDING_SLOT", vec![vec![raw]]);
        rows.push(vec![Item::Record(slot)]);
    }
    let world = fx.rec("CAI_WORLD_BUILDING_SLOTS", rows.clone());
    let live_raw = fx.raw(&[596]);
    let live = fx.rec("MILITARY_FORCE_SLOT", vec![vec![live_raw]]);
    let root = fx.rec("ROOT", vec![vec![Item::Record(world), Item::Record(live)]]);
    (fx.finish(root), world, rows)
}

fn group_ids(tree: &Tree, node: RecId) -> Vec<RecId> {
    tree.node(node).groups.iter().map(|g| tree.first_record(g).unwrap()).collect()
}

#[test]
fn military_force_slot_deletion_preserves_colliding_ids_in_other_domains() {
    let (mut fx, world, rows) = military_fixture();
    let before: Vec<RecId> = rows.iter().map(|g| match g[0] { Item::Record(id) => id, _ => unreachable!() }).collect();
    let removed = remove_cai_military_force_slots(&mut fx.tree, &fx.source, &HashSet::from([595])).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(group_ids(&fx.tree, world), vec![before[0], before[2], before[3]]);
    assert_eq!(fx.tree.node(world).group_size_widths, vec![1, 3, 4]);
    validate_cai_military_force_slots(&fx.tree, &fx.source).unwrap();
}

#[test]
fn missing_military_force_slot_references_fail_validation() {
    let (fx, _, _) = military_fixture();
    let err = validate_cai_military_force_slots(&fx.tree, &fx.source).unwrap_err();
    assert!(err.0.contains("missing military-force slot 595"), "{err}");
}

#[test]
fn no_removed_military_force_slots_keeps_every_row() {
    let (mut fx, world, _) = military_fixture();
    assert_eq!(remove_cai_military_force_slots(&mut fx.tree, &fx.source, &HashSet::new()).unwrap(), 0);
    assert_eq!(fx.tree.node(world).groups.len(), 4);
    assert_eq!(fx.tree.node(world).group_size_widths, vec![1, 2, 3, 4]);
}

#[test]
fn unknown_building_slot_versions_are_rejected() {
    let (mut fx, world, _) = military_fixture();
    let first = group_ids(&fx.tree, world)[0];
    fx.tree.node_mut(first).version = 1;
    let err = remove_cai_military_force_slots(&mut fx.tree, &fx.source, &HashSet::new()).unwrap_err();
    assert_eq!(err.0, "Unsupported AI building-slot row.");
}

// ---- caiTechnologies.test.ts ----

fn technology_fixture(all_live: bool) -> (Fx, RecId, Vec<RecId>) {
    let mut fx = Fx::new();
    let mut rows = Vec::new();
    for id in [100, 200, 100] {
        let raw = fx.raw(&[id]);
        let tech = fx.rec("CAI_TECHNOLOGY", vec![vec![raw]]);
        rows.push(tech);
    }
    let world = fx.rec("CAI_WORLD_TECHNOLOGIES", rows.iter().map(|r| vec![Item::Record(*r)]).collect());
    let raw100 = fx.raw(&[100]);
    let c100 = fx.rec("CAI_BDI_COMPONENT", vec![vec![raw100]]);
    let trees = fx.rec("CAI_WORLD_TECHNOLOGY_TREES", vec![vec![Item::Record(c100)]]);
    if all_live {
        let raw200 = fx.raw(&[200]);
        let c200 = fx.rec("CAI_BDI_COMPONENT", vec![vec![raw200]]);
        fx.tree.node_mut(trees).groups.push(vec![Item::Record(c200)]);
    }
    let root = fx.rec("ROOT", vec![vec![Item::Record(world), Item::Record(trees)]]);
    (fx.finish(root), world, rows)
}

#[test]
fn orphan_research_rows_are_removed_with_matching_group_metadata() {
    let (mut fx, world, rows) = technology_fixture(false);
    assert_eq!(remove_orphan_cai_technologies(&mut fx.tree, &fx.source).unwrap(), 1);
    assert_eq!(group_ids(&fx.tree, world), vec![rows[0], rows[2]]);
    assert_eq!(fx.tree.node(world).group_size_widths, vec![1, 3]);
    validate_cai_technology_trees(&fx.tree, &fx.source).unwrap();
}

#[test]
fn remaining_technologies_cannot_reference_missing_research_trees() {
    let (fx, _, _) = technology_fixture(false);
    let err = validate_cai_technology_trees(&fx.tree, &fx.source).unwrap_err();
    assert!(err.0.contains("missing research tree 200"), "{err}");
}

#[test]
fn live_research_rows_stay_unchanged() {
    let (mut fx, world, _) = technology_fixture(true);
    assert_eq!(remove_orphan_cai_technologies(&mut fx.tree, &fx.source).unwrap(), 0);
    assert_eq!(fx.tree.node(world).groups.len(), 3);
    assert_eq!(fx.tree.node(world).group_size_widths, vec![1, 2, 3]);
}

#[test]
fn unknown_technology_layouts_are_rejected() {
    let (mut fx, _, rows) = technology_fixture(false);
    fx.tree.node_mut(rows[0]).version = 1;
    let err = remove_orphan_cai_technologies(&mut fx.tree, &fx.source).unwrap_err();
    assert_eq!(err.0, "Unsupported AI technology row.");
}

// ---- caiMobileDependents.test.ts ----

struct MobileFx {
    fx: Fx,
    maps: RecId,
    beliefs: RecId,
    records: [RecId; 4],
}

fn mobile_fixture(count: u32) -> MobileFx {
    let mut fx = Fx::new();
    let first_basic = fx.rec("CAI_RESOURCE_INFLUENCE_MAP", vec![vec![]]);
    let first_extended = fx.rec("CAI_EXTENDED_RESOURCE_INFLUENCE_MAP", vec![vec![]]);
    let second_basic = fx.rec("CAI_RESOURCE_INFLUENCE_MAP", vec![vec![]]);
    let second_extended = fx.rec("CAI_EXTENDED_RESOURCE_INFLUENCE_MAP", vec![vec![]]);
    let head = fx.raw(&[count, 10]);
    let second_key = fx.raw(&[20]);
    let maps = fx.rec(
        "CAI_INFLUENCE_MAP_MANAGER",
        vec![vec![
            head,
            Item::Record(first_basic),
            Item::Record(first_extended),
            second_key,
            Item::Record(second_basic),
            Item::Record(second_extended),
        ]],
    );
    let r10 = fx.raw(&[10]);
    let r20 = fx.raw(&[20]);
    let a10 = fx.rec("CAI_RESOURCE_MOBILE_MILITARY_STRENGTH_ANALYSIS", vec![vec![r10]]);
    let a20 = fx.rec("CAI_RESOURCE_MOBILE_MILITARY_STRENGTH_ANALYSIS", vec![vec![r20]]);
    let beliefs = fx.rec("CAI_BDI_POOL_BELIEFS", vec![vec![Item::Record(a10)], vec![Item::Record(a20)]]);
    let root = fx.rec("ROOT", vec![vec![Item::Record(maps), Item::Record(beliefs)]]);
    MobileFx { fx: fx.finish(root), maps, beliefs, records: [first_basic, first_extended, second_basic, second_extended] }
}

fn scalars(fx: &Fx, group: &[Item]) -> Vec<u32> {
    let mut out = Vec::new();
    for item in group {
        let (buf, start, end): (&[u8], usize, usize) = match item {
            Item::Record(_) => continue,
            Item::Raw { start, end } => (&fx.source, *start, *end),
            Item::Bytes(b) => (b, 0, b.len()),
        };
        let mut at = start;
        while at < end {
            let v = decode_u32(buf, at).unwrap();
            out.push(v.value);
            at += v.width;
        }
    }
    out
}

fn record_ids(group: &[Item]) -> Vec<RecId> {
    group.iter().filter_map(|i| if let Item::Record(id) = i { Some(*id) } else { None }).collect()
}

#[test]
fn first_resource_deletion_preserves_the_shared_counter_and_deletes_both_maps() {
    let mut f = mobile_fixture(2);
    let out = remove_cai_mobile_dependents(&mut f.fx.tree, &f.fx.source, &HashSet::from([10])).unwrap();
    assert_eq!(out, MobileDependents { beliefs_removed: 1, maps_removed: 1 });
    let group = &f.fx.tree.node(f.maps).groups[0];
    assert_eq!(scalars(&f.fx, group), vec![1, 20]);
    assert_eq!(record_ids(group), vec![f.records[2], f.records[3]]);
    assert_eq!(f.fx.tree.node(f.beliefs).groups.len(), 1);
    assert_eq!(f.fx.tree.node(f.beliefs).group_size_widths, vec![2]);
}

#[test]
fn last_resource_deletion_preserves_the_preceding_key_and_first_pair() {
    let mut f = mobile_fixture(2);
    let out = remove_cai_mobile_dependents(&mut f.fx.tree, &f.fx.source, &HashSet::from([20])).unwrap();
    assert_eq!(out, MobileDependents { beliefs_removed: 1, maps_removed: 1 });
    let group = &f.fx.tree.node(f.maps).groups[0];
    assert_eq!(scalars(&f.fx, group), vec![1, 10]);
    assert_eq!(record_ids(group), vec![f.records[0], f.records[1]]);
}

#[test]
fn inconsistent_resource_map_count_is_rejected() {
    let mut f = mobile_fixture(3);
    let err = remove_cai_mobile_dependents(&mut f.fx.tree, &f.fx.source, &HashSet::from([10])).unwrap_err();
    assert!(err.0.contains("count does not match"), "{err}");
}

// ---- tree edits ----

#[test]
fn replace_byte_range_splits_the_covering_raw_span() {
    let mut fx = Fx::new();
    let raw = fx.raw(&[1, 2, 3]);
    let node = fx.rec("ROOT", vec![vec![raw]]);
    let mut fx = fx.finish(node);
    assert!(fx.tree.replace_byte_range(1, 2, &[0xaa, 0xbb]).unwrap());
    let items = &fx.tree.node(node).groups[0];
    assert!(matches!(items[0], Item::Raw { start: 0, end: 1 }));
    assert!(matches!(&items[1], Item::Bytes(b) if **b == [0xaa, 0xbb]));
    assert!(matches!(items[2], Item::Raw { start: 2, end: 5 }));
    assert!(!fx.tree.replace_byte_range(10, 11, &[1]).unwrap());
    assert_eq!(fx.tree.replace_byte_range(3, 3, &[1]).unwrap_err().0, "Invalid replacement range [3, 3).");
}

#[test]
fn replace_byte_ranges_sorts_validates_and_reports_uncovered_ranges() {
    let mut fx = Fx::new();
    let raw = fx.raw(&[1, 2, 3, 4]);
    let node = fx.rec("ROOT", vec![vec![raw]]);
    let mut fx = fx.finish(node);
    let applied = fx
        .tree
        .replace_byte_ranges(vec![(2, 3, Box::new([9])), (0, 1, Box::new([7, 7]))])
        .unwrap();
    assert_eq!(applied, 2);
    let sizes: Vec<usize> = fx
        .tree
        .node(node)
        .groups[0]
        .iter()
        .map(|i| match i {
            Item::Raw { start, end } => end - start,
            Item::Bytes(b) => b.len(),
            Item::Record(_) => 0,
        })
        .collect();
    assert_eq!(sizes, vec![2, 1, 1, 4]);
    let err = fx.tree.replace_byte_ranges(vec![(1, 3, Box::new([1])), (2, 4, Box::new([1]))]).unwrap_err();
    assert_eq!(err.0, "Overlapping replacement ranges at 2.");
    let err = fx.tree.replace_byte_ranges(vec![(50, 51, Box::new([1]))]).unwrap_err();
    assert_eq!(err.0, "No raw span covered replacement range [50, 51).");
}

// ---- codec ----

#[test]
fn cauleb128_widths_padding_and_reading() {
    for (value, minimal) in [(0usize, 1), (127, 1), (128, 2), (16383, 2), (16384, 3), (1 << 28, 5)] {
        assert_eq!(cauleb128_length(value), minimal, "{value}");
        let mut out = Vec::new();
        write_cauleb128(&mut out, value, 0);
        assert_eq!(out.len(), minimal);
        assert_eq!(read_cauleb128(&out, 0).unwrap(), (value as u64, minimal));
        let mut padded = Vec::new();
        write_cauleb128(&mut padded, value, 5);
        assert_eq!(padded.len(), 5);
        assert_eq!(read_cauleb128(&padded, 0).unwrap(), (value as u64, 5));
    }
    let mut zero = Vec::new();
    write_cauleb128(&mut zero, 0, 3);
    assert_eq!(zero, vec![0x80, 0x80, 0x00]);
}

#[test]
fn cauleb128_errors_use_the_typescript_text() {
    assert_eq!(read_cauleb128(&[0x80, 0x80], 0).unwrap_err().0, "Invalid CAULEB128 integer at offset 0.");
    assert_eq!(read_cauleb128(&[1, 0x80, 0x80, 0x80, 0x80, 0x80], 1).unwrap_err().0, "Invalid CAULEB128 integer at offset 1.");
    assert_eq!(
        read_cauleb128(&[0xff, 0xff, 0xff, 0xff, 0x7f], 0).unwrap_err().0,
        "CAULEB128 integer at offset 0 exceeds u32 range (34359738367)."
    );
}

fn tail(format: StringTableFormat, names: &[&str], utf16: &[(u32, &[u16])], utf8: &[(u32, &[u8])]) -> Vec<u8> {
    let mut out = (names.len() as u16).to_le_bytes().to_vec();
    for name in names {
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
    }
    out.extend_from_slice(&(utf16.len() as u32).to_le_bytes());
    for (id, units) in utf16 {
        if format == StringTableFormat::Caab {
            out.extend_from_slice(&(units.len() as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        }
        for u in *units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&id.to_le_bytes());
    }
    out.extend_from_slice(&(utf8.len() as u32).to_le_bytes());
    for (id, bytes) in utf8 {
        if format == StringTableFormat::Caab {
            out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(bytes);
        out.extend_from_slice(&id.to_le_bytes());
    }
    out
}

fn file_with_tail(tail: &[u8]) -> Vec<u8> {
    let mut file = vec![0u8; 16];
    file.extend_from_slice(tail);
    file
}

#[test]
fn string_tables_decode_like_node_buffers() {
    // Invalid UTF-8 becomes U+FFFD; a lone UTF-16 surrogate survives; a later duplicate id replaces the earlier text.
    for format in [StringTableFormat::Caab, StringTableFormat::Cbab] {
        let bytes = tail(format, &["A", "B"], &[(9, &[0xd800, 0x41])], &[(1, b"ok"), (2, &[0x61, 0xff, 0x62]), (1, b"later")]);
        let mut file = file_with_tail(&bytes);
        let t = parse_string_tables(&file, 16, format).unwrap();
        assert_eq!(t.record_names, vec!["A", "B"]);
        assert_eq!(t.utf16, vec![(9, vec![0xd800, 0x41])]);
        assert_eq!(t.utf8_by_id[&2], "a\u{fffd}b");
        assert_eq!(t.utf8_by_id[&1], "later");
        assert_eq!(t.utf8.len(), 3);
        assert_eq!(t.first_utf8_id_for_text("later"), Some(1));
        assert_eq!(t.first_utf8_id_for_text("ok"), None);
        file.push(0);
        let err = parse_string_tables(&file, 16, format).unwrap_err();
        assert_eq!(err.0, format!("Invalid CAAB file tail: expected EOF at {}, got {}.", file.len(), file.len() - 1));
    }
}

#[test]
fn string_table_errors_use_the_typescript_text() {
    let file = file_with_tail(&tail(StringTableFormat::Cbab, &["A"], &[], &[]));
    assert_eq!(parse_string_tables(&file, 8, StringTableFormat::Cbab).unwrap_err().0, "Invalid CAAB string table offset 8.");
    assert_eq!(
        parse_string_tables(&file, file.len() + 1, StringTableFormat::Cbab).unwrap_err().0,
        format!("Invalid CAAB string table offset {}.", file.len() + 1)
    );
    assert_eq!(parse_string_tables(&file, file.len(), StringTableFormat::Cbab).unwrap_err().0, "Invalid CAAB record-names header.");
    let cut = &file[..file.len() - 3];
    assert_eq!(parse_string_tables(cut, 16, StringTableFormat::Cbab).unwrap_err().0, "Invalid CAAB UTF-8 string-table header.");
    assert_eq!(read_caab_header(&file[..15]).unwrap_err().0, "Invalid ESF file: expected at least 16 bytes.");
}

/// Writes a file for `fx` (two names, utf8 id 5) and returns it with its header offset.
fn written(fx: Fx, codec: u32) -> (Vec<u8>, Fx) {
    let mut fx = fx;
    let tables = StringTables {
        record_names: fx.tree.names.clone(),
        utf16: vec![(3, vec![0xdc00])],
        utf8: vec![(5, "héllo".to_string())],
        utf8_by_id: HashMap::from([(5, "héllo".to_string())]),
    };
    let header = crate::caab::CaabHeader { codec_id: codec, unknown1: 1, creation_date: 2, record_names_offset: 0 };
    let source = fx.source.clone();
    let bytes = write_caab_buffer(&header, &tables, &mut fx.tree, &source).unwrap();
    (bytes, fx)
}

#[test]
fn walker_reports_the_native_24_bit_id_and_round_trips_through_the_tree() {
    for codec in [0xabca_u32, 0xabcb] {
        let mut fx = Fx::new();
        fx.source.extend_from_slice(&[0x18, 0x01, 0x03, 0x7a]);
        let root = fx.rec("ROOT", vec![vec![Item::Bytes(vec![0x18, 0x01, 0x03, 0x7a].into())]]);
        fx.tree.node_mut(root).flags = 0xa0;
        fx.tree.node_mut(root).is_root = true;
        fx.tree.node_mut(root).has_nested_blocks = false;
        fx.tree.node_mut(root).group_size_widths = vec![];
        let (bytes, fx) = written(fx.finish(root), codec);
        let header = read_caab_header(&bytes).unwrap();
        let tables = parse_tables_for(&bytes, header.codec_id, header.record_names_offset as usize).unwrap();
        assert_eq!(tables.utf16, vec![(3, vec![0xdc00])]);
        assert_eq!(tables.utf8_by_id[&5], "héllo");

        struct Values(Vec<u32>);
        impl Visitor for Values {
            fn value(&mut self, v: &Value, _: &[&str]) -> Result<()> {
                if v.kind == ValueKind::U32 {
                    self.0.push(v.num);
                }
                Ok(())
            }
        }
        let mut values = Values(Vec::new());
        walk_nodes(&bytes, header.record_names_offset as usize, &tables, &mut values).unwrap();
        assert_eq!(values.0, vec![66426]);

        // Tree -> bytes -> tree -> bytes is stable.
        let mut tree = build_tree(&bytes, header.record_names_offset as usize, &tables).unwrap();
        let again = write_caab_buffer(&header, &tables, &mut tree, &bytes).unwrap();
        assert_eq!(again, bytes);
        let _ = fx;
    }
}

#[test]
fn padded_size_fields_survive_a_round_trip() {
    let mut fx = Fx::new();
    let raw = fx.raw(&[7, 8]);
    let child = fx.rec("CHILD", vec![vec![raw.clone()], vec![]]);
    fx.tree.node_mut(child).group_size_widths = vec![3, 2]; // padded: values need one byte each
    fx.tree.node_mut(child).block_size_width = 2;
    fx.tree.node_mut(child).group_count_width = 2;
    let root = fx.rec("ROOT", vec![vec![Item::Record(child)]]);
    fx.tree.node_mut(root).flags = 0xe0;
    fx.tree.node_mut(root).is_root = true;
    let (bytes, _) = written(fx.finish(root), 0xabcb);
    let header = read_caab_header(&bytes).unwrap();
    let tables = parse_tables_for(&bytes, header.codec_id, header.record_names_offset as usize).unwrap();
    let mut tree = build_tree(&bytes, header.record_names_offset as usize, &tables).unwrap();
    let child = tree.find_first_record(tree.root, "CHILD").unwrap();
    assert_eq!(tree.node(child).group_size_widths, vec![3, 2]);
    assert_eq!(tree.node(child).block_size_width, 2);
    assert_eq!(tree.node(child).group_count_width, 2);
    assert_eq!(write_caab_buffer(&header, &tables, &mut tree, &bytes).unwrap(), bytes);
}

#[test]
fn walker_errors_use_the_typescript_text() {
    let mut fx = Fx::new();
    let root = fx.rec("ROOT", vec![vec![Item::Bytes(vec![0x30].into())]]);
    fx.tree.node_mut(root).flags = 0xa0;
    fx.tree.node_mut(root).is_root = true;
    fx.tree.node_mut(root).has_nested_blocks = false;
    fx.tree.node_mut(root).group_size_widths = vec![];
    let (bytes, _) = written(fx.finish(root), 0xabcb);
    let header = read_caab_header(&bytes).unwrap();
    let tables = parse_tables_for(&bytes, header.codec_id, header.record_names_offset as usize).unwrap();
    struct Nothing;
    impl Visitor for Nothing {}
    let err = walk_nodes(&bytes, header.record_names_offset as usize, &tables, &mut Nothing).unwrap_err();
    assert_eq!(err.0, "Unsupported CAAB node marker 0x30 at offset 21.");
    let err = walk_nodes(&bytes, 16, &tables, &mut Nothing).unwrap_err();
    assert_eq!(err.0, "Invalid CAAB node offset 16 (nodes end 16).");
}

// ---- golden files produced by the TypeScript implementation ----
// Regenerate with `WHMM_WRITE_ESF_FIXTURES=1 yarn vitest ... test/esfNative.node.test.ts`.

use crate::edit::startpos::{remove_factions_from_startpos, StartposOptions};

const MINI: &[u8] = include_bytes!("../tests/fixtures/mini_startpos.esf");
const MINI_COMPRESSED: &[u8] = include_bytes!("../tests/fixtures/mini_startpos.compressed.esf");
const MINI_REMOVED: &[u8] = include_bytes!("../tests/fixtures/mini_removed.esf");
const MINI_COMPRESSED_REMOVED: &[u8] = include_bytes!("../tests/fixtures/mini_removed.compressed.esf");
const MINI_TRANSFER_REMOVED: &[u8] = include_bytes!("../tests/fixtures/mini_transfer_removed.esf");

fn keys(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn mini_startpos_removal_is_byte_identical_to_typescript() {
    let options = StartposOptions { keep_region_owners: true, transfers: Vec::new() };
    let request = keys(&["faction_00", "faction_06", "faction_07", "faction_09"]);
    let (out, report) = remove_factions_from_startpos(MINI, &request, &options, &mut |_| {}).unwrap();
    assert_eq!(out, MINI_REMOVED);
    assert_eq!(report.kept_region_owners, keys(&["faction_00"]));
    assert_eq!(report.report.removed_keys, keys(&["faction_06", "faction_07", "faction_09"]));
    assert_eq!((report.report.factions_before, report.report.factions_after), (12, 9));
    assert_eq!(report.report.historical_maps_removed, 3);
    assert_eq!(report.report.family_removed, 2);
    assert_eq!(report.report.names_removed, 2);
    assert_eq!(report.report.pairs_removed, 78 - 45);
}

#[test]
fn compressed_mini_startpos_repacks_byte_identically() {
    let options = StartposOptions { keep_region_owners: true, transfers: Vec::new() };
    let request = keys(&["faction_06", "faction_07", "faction_09"]);
    let (out, _) = remove_factions_from_startpos(MINI_COMPRESSED, &request, &options, &mut |_| {}).unwrap();
    assert_eq!(out, MINI_COMPRESSED_REMOVED);
}

#[test]
fn mini_startpos_transfer_is_byte_identical_to_typescript() {
    let options = StartposOptions {
        keep_region_owners: false,
        transfers: vec![("faction_00".to_string(), "faction_01".to_string())],
    };
    let (out, report) = remove_factions_from_startpos(MINI, &keys(&["faction_00", "faction_05"]), &options, &mut |_| {}).unwrap();
    assert_eq!(out, MINI_TRANSFER_REMOVED);
    assert!(report.report.region_references_transferred > 0);
}

#[test]
fn mini_startpos_errors_match_typescript() {
    let options = StartposOptions { keep_region_owners: true, transfers: Vec::new() };
    let run = |input: &[u8], list: &[&str], options: &StartposOptions| {
        remove_factions_from_startpos(input, &keys(list), options, &mut |_| {}).unwrap_err().0
    };
    assert_eq!(run(MINI, &["faction_00"], &options), "No removable factions remain after keeping region owners.");
    assert_eq!(run(MINI, &["nobody"], &options), "None of the requested factions are present.");
    let no_keep = StartposOptions { keep_region_owners: false, transfers: Vec::new() };
    assert_eq!(run(MINI, &["faction_01"], &no_keep), "Region of faction_01 requires a surviving transfer recipient.");
    let bad = StartposOptions { keep_region_owners: true, transfers: vec![("faction_05".into(), "nobody".into())] };
    assert_eq!(run(MINI, &["faction_05"], &bad), "Invalid AI owner transfer faction_05 -> nobody.");
    assert_eq!(run(&[1, 2, 3], &["a"], &options), "Invalid ESF file: expected at least 16 bytes.");
}

// ---- LZMA block ----

use crate::compressed::{compress_esf_block, decompress_esf_block, CompressedEsfBlock};

/// `data` compressed, laid out as `props + stream`, with a block that declares `size` bytes.
fn lzma_block(data: &[u8], size: u32) -> (Vec<u8>, CompressedEsfBlock) {
    let pieces = compress_esf_block(data).unwrap();
    let mut outer = pieces.props.to_vec();
    outer.extend_from_slice(&pieces.stream);
    let block = CompressedEsfBlock { stream: (5, outer.len()), uncompressed_size: size, props: (0, 5) };
    (outer, block)
}

#[test]
fn lzma_output_longer_or_shorter_than_declared_is_refused_at_the_sentinel() {
    // Longer than one decode chunk, all one match run, so the declared end falls inside a match.
    let data = vec![0u8; 9 * 1024 * 1024];
    let len = data.len() as u32;
    let (outer, block) = lzma_block(&data, len);
    assert_eq!(decompress_esf_block(&outer, &block).unwrap(), data);

    for size in [1000, len - 10] {
        let (outer, block) = lzma_block(&data, size);
        let err = decompress_esf_block(&outer, &block).unwrap_err();
        assert_eq!(err.0, format!("LZMA output size mismatch: got {} bytes, expected {size}.", size + 1));
    }

    // A huge declared size over a tiny stream: nothing of that size is allocated.
    let (outer, block) = lzma_block(b"tiny", u32::MAX);
    let err = decompress_esf_block(&outer, &block).unwrap_err();
    assert_eq!(err.0, format!("LZMA output size mismatch: got 4 bytes, expected {}.", u32::MAX));
}

#[test]
fn lzma_dictionary_is_limited_and_a_limit_failure_is_not_retried() {
    let data = b"dictionary".repeat(100);
    let (mut outer, block) = lzma_block(&data, data.len() as u32);
    outer[1..5].copy_from_slice(&(3u32 << 29).to_le_bytes());
    assert_eq!(decompress_esf_block(&outer, &block).unwrap(), data);
    outer[1..5].copy_from_slice(&(1u32 << 31).to_le_bytes());
    let err = decompress_esf_block(&outer, &block).unwrap_err();
    assert!(err.0.starts_with("LZMA decompression needs more memory than is available or allowed: "), "{err}");
}

#[test]
fn lzma_decompression_can_be_cancelled_before_and_during_the_decode_and_the_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let data = b"cancel".repeat(1000);
    // Declared too large, so the decode fails once and is retried with an unknown size.
    let (outer, block) = lzma_block(&data, data.len() as u32 + 10);
    let run = |allowed: usize| {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let check: crate::cancel::CancelCheck =
            std::sync::Arc::new(move || seen.fetch_add(1, Ordering::SeqCst) >= allowed);
        let result = crate::cancel::with_cancel(check, || decompress_esf_block(&outer, &block));
        (result.unwrap_err(), calls.load(Ordering::SeqCst))
    };
    let (uncancelled, checks) = run(usize::MAX);
    assert!(!uncancelled.is_cancelled(), "{uncancelled}");
    // `with_cancel` asks once itself; every later check is inside the decoder.
    for allowed in 1..checks {
        assert!(run(allowed).0.is_cancelled(), "cancel at check {allowed} of {checks}");
    }
}

#[test]
fn lzma_block_uses_the_vanilla_256k_dictionary_and_round_trips() {
    let data: Vec<u8> = (0..5000u32).flat_map(|i| (i % 97).to_le_bytes()).collect();
    let pieces = compress_esf_block(&data).unwrap();
    assert_eq!(pieces.props, [0x5d, 0x00, 0x00, 0x04, 0x00]);
    assert_eq!(pieces.uncompressed_size, data.len());
    let mut outer = pieces.props.to_vec();
    outer.extend_from_slice(&pieces.stream);
    let block = CompressedEsfBlock { stream: (5, outer.len()), uncompressed_size: data.len() as u32, props: (0, 5) };
    assert_eq!(decompress_esf_block(&outer, &block).unwrap(), data);

    // A declared size the stream does not reach: retried with the unknown-size marker, then the size check fails.
    let too_big = CompressedEsfBlock { uncompressed_size: data.len() as u32 + 10, ..block };
    let err = decompress_esf_block(&outer, &too_big).unwrap_err();
    assert!(
        err.0.starts_with("LZMA output size mismatch: got 20000 bytes, expected 20010.")
            || err.0.starts_with("LZMA decompression failed with both the declared size (20010) and an unknown size: "),
        "{err}"
    );

    let mut bad_props = outer.clone();
    bad_props[0] = 0x01;
    let err = decompress_esf_block(&bad_props, &block).unwrap_err();
    assert_eq!(err.0, "Unrecognised compression format (properties 0100000400).");
}
