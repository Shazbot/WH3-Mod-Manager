//! Which custom mod folders a launch stages (`workshopModOptimizer.customFolders`): temporary folders only.
use super::*;
use std::path::PathBuf;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};

fn pack(folder: &Path, name: &str, entry: &str) -> SelectionMod {
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    write_pack_sorted(
        &path.to_string_lossy(),
        PackGame::Wh3,
        vec![PackWriteEntry::buffer(entry, b"x".to_vec(), false)],
        &[],
        PackType::Mod,
    )
    .unwrap();
    SelectionMod {
        name: name.to_owned(),
        human_name: None,
        path: path.to_string_lossy().into_owned(),
        mod_directory: folder.to_string_lossy().into_owned(),
        source_kind: "custom".to_owned(),
        is_in_modding: false,
        is_in_data: false,
        workshop_id: None,
        req_mod_id_to_name: None,
        dependency_packs: None,
    }
}

fn root() -> PathBuf {
    crate::app::state::test_support::temp_dir("selection")
}

fn run(mods: &[SelectionMod], data: &[&str]) -> (Vec<String>, Vec<String>, Vec<(String, String)>) {
    let result = select(SelectionArgs {
        mods: mods.to_vec(),
        data_pack_names: data.iter().map(|name| (*name).to_owned()).collect(),
    })
    .unwrap();
    (
        result.mods.into_iter().map(|m| m.name).collect(),
        result.staged_directories,
        result.folder_reasons,
    )
}

const VISUAL: &str = "variantmeshes\\unit.variantmeshdefinition";
const SCRIPT: &str = "script\\a.lua";

#[test]
fn a_folder_with_an_optimizable_mod_is_staged_whole_and_others_keep_their_lines() {
    let root = root();
    let (one, two) = (root.join("One"), root.join("Two"));
    let mut mods = vec![
        pack(&one, "unit.pack", VISUAL),
        pack(&one, "readme.pack", SCRIPT),
        pack(&two, "scripts.pack", SCRIPT),
    ];
    let mut workshop = pack(&root.join("w"), "w.pack", SCRIPT);
    workshop.source_kind = "workshop".to_owned();
    mods.push(workshop);
    let (staged, folders, _) = run(&mods, &[]);
    assert_eq!(staged, ["unit.pack", "readme.pack"]);
    assert_eq!(folders, [comparable(&one.to_string_lossy())]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_custom_mod_that_is_also_in_data_is_never_staged() {
    let root = root();
    let one = root.join("one");
    let mods = vec![
        pack(&one, "unit.pack", VISUAL),
        pack(&one, "readme.pack", SCRIPT),
    ];
    assert_eq!(run(&mods, &["Readme.pack"]).0, ["unit.pack"]);
    let (staged, folders, _) = run(&mods[..1], &["unit.pack"]);
    assert!(staged.is_empty() && folders.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

/// Windows only: folders are compared lowercased (as in Electron), so on Linux a folder with a capital letter in its
/// path is never listed here and the clash goes unnoticed.
#[cfg(windows)]
#[test]
fn a_kept_folder_that_holds_a_staged_name_is_staged_too() {
    let root = root();
    let two = root.join("two");
    let mods_two = pack(&two, "scripts.pack", SCRIPT);
    // A pack of the same name as the workshop mod, lying in the custom folder.
    pack(&two, "W.pack", SCRIPT);
    let mut workshop = pack(&root.join("w"), "w.pack", SCRIPT);
    workshop.source_kind = "workshop".to_owned();
    let (staged, folders, reasons) = run(&[workshop, mods_two], &[]);
    assert_eq!(staged, ["scripts.pack"]);
    assert_eq!(folders, [comparable(&two.to_string_lossy())]);
    assert!(reasons[0].1.contains("w.pack"), "{reasons:?}");
    std::fs::remove_dir_all(root).unwrap();
}
