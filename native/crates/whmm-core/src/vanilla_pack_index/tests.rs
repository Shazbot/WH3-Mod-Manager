use std::collections::HashSet;

use super::block::build_block;
use super::*;

const IDENTITY: &str = r#"{"game":"wh3","dataFolder":"C:\\data","manifestSize":10,"manifestMtimeMs":1.5,"packCount":2}"#;

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Assembles a WVPI the way `encodeVanillaPackIndex` does; `entries` are `(path, pack id)` and get sorted by code unit.
fn assemble(identity: &str, entries: &[(&str, u16)], names: &[&str]) -> Vec<u8> {
    let mut sorted: Vec<(Vec<u16>, u16)> = entries.iter().map(|(p, id)| (units(p), *id)).collect();
    sorted.sort();
    let block = build_block(&sorted.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
    let names = names.join("\n");
    let mut out = Vec::new();
    for word in [0x5756_5049u32, 2, identity.len() as u32, block.count as u32, block.bytes.len() as u32, block.checkpoints.len() as u32 * 4, sorted.len() as u32 * 2, names.len() as u32] {
        out.extend(word.to_le_bytes());
    }
    out.extend(identity.as_bytes());
    out.extend(&block.bytes);
    for c in &block.checkpoints {
        out.extend(c.to_le_bytes());
    }
    for (_, id) in &sorted {
        out.extend(id.to_le_bytes());
    }
    out.extend(names.as_bytes());
    out
}

fn sample() -> VanillaPackIndex {
    VanillaPackIndex::open_bytes(&assemble(
        IDENTITY,
        &[
            ("db\\a_tables\\one", 0),
            ("db\\a_tables\\two", 1),
            ("db\\b_tables\\one", 1),
            ("ui\\icons\\x.png", 0),
            ("ui\\icons\\y.png", 2),
            ("ui\\readme.txt", 1),
            ("zzz.txt", 0),
        ],
        &["data.pack", "data_2.pack", "local_en.pack"],
    ))
    .expect("opens")
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn all(f: &dyn Fn(&[u16]) -> bool) -> &dyn Fn(&[u16]) -> bool {
    f
}

#[test]
fn hand_computed_three_entry_index() {
    // ranks: "a", "ab", "b" -> (shared 0, len 1, 'a') (shared 1, len 1, 'b') (shared 0, len 1, 'b'), one checkpoint at 0.
    let mut bytes = Vec::new();
    for word in [0x5756_5049u32, 2, 2, 3, 9, 4, 6, 13] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(b"{}");
    bytes.extend([0, 1, 0x61, 1, 1, 0x62, 0, 1, 0x62]);
    bytes.extend(0u32.to_le_bytes());
    bytes.extend([0, 0, 1, 0, 0, 0]);
    bytes.extend(b"p.pack\nq.pack");
    let index = VanillaPackIndex::open_bytes(&bytes).expect("opens");
    assert_eq!(index.file_count(), 3);
    assert_eq!(index.pack_names(), ["p.pack", "q.pack"]);
    assert_eq!(text(&index.block().entry(1).unwrap()), "ab");
    assert_eq!(find_pack_containing(&index, "AB"), Some("q.pack"));
    assert_eq!(find_pack_containing(&index, "b"), Some("p.pack"));
    assert_eq!(find_pack_containing(&index, "a"), Some("p.pack"));
    assert_eq!(find_pack_containing(&index, "c"), None);
}

#[test]
fn open_rules_match_decode_vanilla_pack_index() {
    let good = assemble(IDENTITY, &[("a", 0)], &["x"]);
    assert!(VanillaPackIndex::open_bytes(&good).is_ok());
    assert!(VanillaPackIndex::open_bytes(&good[..31]).is_err());
    let mut wrong_magic = good.clone();
    wrong_magic[0] ^= 1;
    assert!(VanillaPackIndex::open_bytes(&wrong_magic).is_err());
    let mut wrong_version = good.clone();
    wrong_version[4] = 3;
    assert!(VanillaPackIndex::open_bytes(&wrong_version).is_err());
    // truncated by one byte: the last region comes up short
    assert!(VanillaPackIndex::open_bytes(&good[..good.len() - 1]).is_err());
    // trailing bytes are accepted
    let mut longer = good.clone();
    longer.extend([1, 2, 3]);
    assert!(VanillaPackIndex::open_bytes(&longer).is_ok());
    // identity that is not JSON
    assert!(VanillaPackIndex::open_bytes(&assemble("{nope", &[("a", 0)], &["x"])).is_err());
    // any JSON value is accepted
    assert!(VanillaPackIndex::open_bytes(&assemble("null", &[("a", 0)], &["x"])).is_ok());
    // count disagrees with the pack id array
    let mut bad_count = good.clone();
    bad_count[12] = 2;
    assert!(VanillaPackIndex::open_bytes(&bad_count).is_err());
    // an odd pack id region cannot be a Uint16Array
    let mut odd = good.clone();
    odd[24] = 1;
    assert!(VanillaPackIndex::open_bytes(&odd).is_err());
    // no pack names at all
    assert_eq!(VanillaPackIndex::open_bytes(&assemble(IDENTITY, &[("a", 0)], &[])).unwrap().pack_names().len(), 0);
}

#[test]
fn identity_check_is_strict() {
    let index = sample();
    let wanted = PackIndexIdentity { game: "wh3".into(), data_folder: "C:\\data".into(), manifest_size: 10.0, manifest_mtime_ms: 1.5, pack_count: 2.0 };
    assert!(index.is_current(&wanted));
    assert!(!index.is_current(&PackIndexIdentity { manifest_mtime_ms: 1.6, ..wanted.clone() }));
    assert!(!index.is_current(&PackIndexIdentity { game: "wh2".into(), ..wanted.clone() }));
    let not_object = VanillaPackIndex::open_bytes(&assemble("null", &[("a", 0)], &["x"])).unwrap();
    assert!(!not_object.is_current(&wanted));
}

#[test]
fn find_normalises_and_folds_case() {
    let index = sample();
    assert_eq!(find_pack_containing(&index, "UI/Icons/X.PNG"), Some("data.pack"));
    assert_eq!(find_pack_containing(&index, "ui\\icons\\y.png"), Some("local_en.pack"));
    assert_eq!(find_pack_containing(&index, "ui\\icons"), None);
    assert_eq!(find_pack_containing(&index, ""), None);
}

#[test]
fn files_under_prefix_in_rank_order() {
    let index = sample();
    let under: Vec<(String, &str)> = files_under_prefix(&index, "UI/icons\\").into_iter().map(|(p, n)| (text(&p), n)).collect();
    assert_eq!(under, [("ui\\icons\\x.png".to_string(), "data.pack"), ("ui\\icons\\y.png".to_string(), "local_en.pack")]);
    assert_eq!(files_under_prefix(&index, "").len(), 7);
    assert!(files_under_prefix(&index, "nothing").is_empty());
    assert_eq!(packs_under_prefix(&index, "db\\"), ["data.pack", "data_2.pack"]);
    assert_eq!(packs_under_prefix(&index, "ui"), ["data.pack", "data_2.pack", "local_en.pack"]);
}

#[test]
fn tree_children_paged_and_filtered() {
    let index = sample();
    let page = tree_children_page(&index, "", 0.0, 2.0, &|_| true, &|_| true);
    assert_eq!(page.children.iter().map(|c| (text(&c.path), c.is_branch)).collect::<Vec<_>>(), [("db".into(), true), ("ui".into(), true)]);
    assert!(page.has_more);
    assert_eq!(page.next_offset, Some(2));
    let rest = tree_children_page(&index, "", 2.0, 5.0, &|_| true, &|_| true);
    assert_eq!(rest.children.iter().map(|c| (text(&c.path), c.is_branch)).collect::<Vec<_>>(), [("zzz.txt".into(), false)]);
    assert!(!rest.has_more && rest.next_offset.is_none());
    let ui = tree_children_page(&index, "ui\\", 0.0, 10.0, &|_| true, &|_| true);
    assert_eq!(ui.children.iter().map(|c| (text(&c.path), c.is_branch)).collect::<Vec<_>>(), [("ui\\icons".into(), true), ("ui\\readme.txt".into(), false)]);
    // branch filter and a file filter that rejects a whole branch
    let no_db = tree_children_page(&index, "", 0.0, 10.0, &|_| true, &|b| b != units("db"));
    assert_eq!(no_db.children.len(), 2);
    let no_png = tree_children_page(&index, "ui", 0.0, 10.0, &|f| !text(f).ends_with(".png"), &|_| true);
    assert_eq!(no_png.children.iter().map(|c| text(&c.path)).collect::<Vec<_>>(), ["ui\\readme.txt"]);
    // the non-paged variant agrees
    let flat = tree_children(&index, "ui", &|_| true, &|_| true);
    assert_eq!(flat, ui.children);
    // NaN / negative windows behave like the JS clamp
    assert!(tree_children_page(&index, "", f64::NAN, -3.0, &|_| true, &|_| true).children.is_empty());
}

#[test]
fn search_matches_file_names_and_segment_names() {
    let index = sample();
    let r = search_file_tree(&index, "  ICONS ", 1000.0, all(&|_| true));
    assert_eq!(r.folder_paths.iter().map(|p| text(p)).collect::<Vec<_>>(), ["ui\\icons"]);
    assert!(r.file_paths.is_empty() && !r.truncated);
    let r = search_file_tree(&index, "one", 1000.0, all(&|_| true));
    assert_eq!(r.file_paths.len(), 2);
    let r = search_file_tree(&index, "tables", 1.0, all(&|_| true));
    assert!(r.truncated && r.folder_paths.len() == 1);
    assert_eq!(search_file_tree(&index, "   ", 5.0, all(&|_| true)), FileSearchResult::default());
    let r = search_file_tree(&index, "txt", 1000.0, all(&|f| !text(f).starts_with("zzz")));
    assert_eq!(r.file_paths.iter().map(|p| text(p)).collect::<Vec<_>>(), ["ui\\readme.txt"]);
}

#[test]
fn files_matching_walks_every_path() {
    let index = sample();
    let m = files_matching(&index, |p| text(p).ends_with(".png"));
    assert_eq!(m.iter().map(|(p, n)| (text(p), *n)).collect::<Vec<_>>(), [("ui\\icons\\x.png".to_string(), "data.pack"), ("ui\\icons\\y.png".to_string(), "local_en.pack")]);
}

#[test]
fn selection_helpers() {
    let index = sample();
    let loads: Vec<String> = ["C:\\g\\data\\data.pack", "C:\\g\\data\\data_2.pack", "C:/g/data/local_en.pack", "C:\\mods\\mod.pack"].map(String::from).to_vec();
    assert_eq!(select_packs_holding_files(&index, &["ui\\icons\\y.png".into(), "nothing".into()], &loads), [loads[2].clone()]);
    // the batch lookup answers what the one-path selection lists first (also with a duplicate pack name)
    let mut dup = loads.clone();
    dup.insert(0, "D:\\other\\LOCAL_EN.PACK".into());
    for path in ["ui\\icons\\y.png", "ui\\icons\\x.png", "nothing"] {
        for packs in [&loads, &dup] {
            let by_name = FirstPackPathByName::new(packs);
            assert_eq!(by_name.first_pack_holding(&index, path), select_packs_holding_files(&index, &[path.to_string()], packs).into_iter().next());
        }
    }
    assert_eq!(select_packs_holding_tables(&index, &["db\\".into()], &loads), [loads[0].clone(), loads[1].clone()]);
    let vanilla: HashSet<String> = ["data.pack", "data_2.pack", "local_en.pack"].map(String::from).into_iter().collect();
    // only the winning vanilla pack is kept; the mod is always kept
    assert_eq!(select_pack_paths_to_search(&index, &["ui\\icons\\y.png".into()], &loads, &vanilla), [loads[2].clone(), loads[3].clone()]);
    // a winner outside the searchable list returns everything
    assert_eq!(select_pack_paths_to_search(&index, &["ui\\icons\\y.png".into()], &loads[..2], &vanilla), loads[..2].to_vec());
    // a file no vanilla pack holds opens no vanilla pack
    assert_eq!(select_pack_paths_to_search(&index, &["nope".into()], &loads, &vanilla), [loads[3].clone()]);
}

#[test]
fn block_lookups_agree_with_utf16_order() {
    // astral characters sort before U+FF61 in UTF-16 order, after it in code point order
    let mut paths: Vec<Vec<u16>> = (0..300).map(|i| units(&format!("dir{:03}\\f{}", i / 7, i))).collect();
    paths.extend(["\u{ff61}x", "\u{1f600}x", "\u{e9}", "z"].map(units));
    paths.sort();
    let block = build_block(&paths);
    for (rank, path) in paths.iter().enumerate() {
        assert_eq!(block.entry(rank).as_ref(), Some(path));
        assert_eq!(block.find_rank(path), Some(rank));
        assert_eq!(block.lower_bound(path), rank);
    }
    assert_eq!(block.entry(paths.len()), None);
    assert_eq!(block.find_rank(&units("dir000\\nope")), None);
    let (start, end) = block.prefix_range(&units("dir00"));
    assert_eq!(end - start, paths.iter().filter(|p| p.starts_with(&units("dir00"))).count());
    let mut seen = 0;
    block.for_each_in_range(70, 140, |rank, value| {
        assert_eq!(value, paths[rank].as_slice());
        seen += 1;
        true
    });
    assert_eq!(seen, 70);
}

#[test]
fn lower_casing_matches_js() {
    assert_eq!(text(&normalize_path("A/B\\C")), "a\\b\\c");
    // U+0130 lower-cases to i + combining dot above (two code units)
    assert_eq!(text(&normalize_path("\u{130}")), "i\u{307}");
    // final sigma
    assert_eq!(text(&normalize_path("\u{391}\u{3a3}")), "\u{3b1}\u{3c2}");
    assert_eq!(text(&normalize_path("\u{3a3}\u{391}")), "\u{3c3}\u{3b1}");
    // a lone surrogate stays and breaks the sigma context
    assert_eq!(lower_units(&[0xd800, 0x41]), [0xd800, 0x61]);
}

/// Port of `test/vanillaPackIndex/deepCloneArtLookup.node.test.ts`: Deep Clone finds art by folder, with no table of
/// folders to packs.
#[test]
fn deep_clone_art_folders_resolve_without_a_declared_pack_table() {
    let index = VanillaPackIndex::open_bytes(&assemble(
        IDENTITY,
        &[
            ("ui\\skins\\default.twui.xml", 0),
            ("ui\\units\\icons\\emp_spearmen.png", 1),
            ("ui\\units\\mask\\emp_spearmen.png", 1),
            ("ui\\units\\minspec_portholes\\emp_spearmen.png", 1),
            ("ui\\battle ui\\ability_icons\\spell.png", 1),
            ("variantmeshes\\variantmeshdefinitions\\emp_spearmen.variantmeshdefinition", 2),
        ],
        &["data.pack", "ui.pack", "variants.pack"],
    ))
    .expect("opens");
    let found = |folder: &str| files_under_prefix(&index, folder).into_iter().map(|(path, pack)| (text(&path), pack)).collect::<Vec<_>>();
    for folder in ["ui\\units\\icons\\", "ui\\units\\mask\\", "ui\\units\\minspec_portholes\\"] {
        assert_eq!(packs_under_prefix(&index, folder), ["ui.pack"], "{folder}");
    }
    assert_eq!(packs_under_prefix(&index, "variantmeshes\\variantmeshdefinitions\\"), ["variants.pack"]);
    assert_eq!(found("ui\\battle ui\\ability_icons\\"), [("ui\\battle ui\\ability_icons\\spell.png".to_string(), "ui.pack")]);
    assert_eq!(found("ui\\units\\icons\\"), [("ui\\units\\icons\\emp_spearmen.png".to_string(), "ui.pack")]);
    assert_eq!(found("ui\\units\\").len(), 3);
    assert!(found("ui\\units\\nonexistent\\").is_empty());
}
