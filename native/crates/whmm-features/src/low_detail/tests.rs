use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::model::{self, Skip as ModelSkip};
use super::texture::{self, Skip};
use super::*;

/// A DXT1 texture with a full mip chain; level `k` is filled with the byte `k`.
fn dds(width: u32, height: u32) -> Vec<u8> {
    let mips = 32 - width.max(height).leading_zeros();
    let mut out = vec![0; 128];
    out[..4].copy_from_slice(b"DDS ");
    for (at, value) in [(4, 124), (12, height), (16, width), (28, mips)] {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    out[84..88].copy_from_slice(b"DXT1");
    for level in 0..mips {
        let blocks = |v: u32| (v >> level).max(1).div_ceil(4) as usize;
        out.extend(std::iter::repeat(level as u8).take(blocks(width) * blocks(height) * 8));
    }
    out
}

#[test]
fn textures_drop_the_top_levels() {
    let source = dds(256, 128);
    let low = texture::shrink(&source, "a/b.dds", None).unwrap();
    // 64 x 32, 7 levels, level 2 first
    let header = |at: usize| u32::from_le_bytes(low[at..at + 4].try_into().unwrap());
    assert_eq!((header(16), header(12), header(28), header(20)), (64, 32, 7, 16 * 8 * 8));
    assert_eq!(low[128], 2);
    assert_eq!(low.len(), 128 + source.len() - 128 - (64 * 32 + 32 * 16) * 8);
    // a fixed drop stops at the multiple-of-4 rule
    let fixed = texture::shrink(&source, "a/b.dds", Some(5)).unwrap();
    assert_eq!(u32::from_le_bytes(fixed[16..20].try_into().unwrap()), 8);
}

#[test]
fn textures_that_are_left_alone() {
    let source = dds(256, 256);
    assert_eq!(texture::shrink(&source, "a/alpha/b.dds", None), Err(Skip::Format));
    assert_eq!(texture::shrink(&source, "a/UI_x.dds", None), Err(Skip::Format));
    assert_eq!(texture::shrink(&dds(64, 64), "a/b.dds", None), Err(Skip::AlreadySmall));
    assert_eq!(texture::shrink(&dds(20, 512), "a/b.dds", None), Err(Skip::AlreadySmall));
    // uncompressed: only large pictures that do not look like data
    let mut plain = vec![0; 128];
    plain[..4].copy_from_slice(b"DDS ");
    for (at, value) in [(12, 512u32), (16, 512), (28, 2), (88, 32)] {
        plain[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    plain.resize(128 + (512 * 512 + 256 * 256) * 4, 7);
    assert_eq!(texture::shrink(&plain, "a/picture.dds", None).unwrap().len(), 128 + 256 * 256 * 4);
    assert_eq!(texture::shrink(&plain, "a/water_noise.dds", None), Err(Skip::Format));
}

#[test]
fn malformed_textures_are_refused_without_panicking() {
    let source = dds(256, 256);
    assert_eq!(texture::shrink(&source[..100], "a.dds", None), Err(Skip::Unreadable));
    assert_eq!(texture::shrink(&source[..source.len() - 1], "a.dds", None), Err(Skip::BadLength));
    for (at, value) in [(12, u32::MAX), (16, 1 << 31), (28, u32::MAX), (112, 0xfe00), (88, u32::MAX)] {
        let mut bad = source.clone();
        bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let _ = texture::shrink(&bad, "a.dds", None);
        let _ = texture::shrink(&bad, "a.dds", Some(4));
    }
    let mut dx10 = source[..128].to_vec();
    dx10[84..88].copy_from_slice(b"DX10");
    assert_eq!(texture::shrink(&dx10, "a.dds", None), Err(Skip::Unreadable));
    // every header field set to the maximum, and every truncation of the header
    for length in 0..148 {
        let _ = texture::shrink(&source[..length], "a.dds", None);
    }
    for at in (4..148).step_by(4) {
        let mut bad = source.clone();
        bad[at..at + 4].fill(0xff);
        let _ = texture::shrink(&bad, "a.dds", None);
    }
}

/// A version 7 model of one LOD and one part: a grid of `side` x `side` vertices with 32 byte records.
fn rmv2(side: u16) -> Vec<u8> {
    let half = |v: u16| -> u16 {
        // the half float of a small whole number
        if v == 0 {
            return 0;
        }
        let exponent = 15 - v.leading_zeros() as u16;
        ((exponent + 15) << 10) | ((v << (10 - exponent)) & 0x3ff)
    };
    let mut vertices = Vec::new();
    for y in 0..side {
        for x in 0..side {
            let mut record = [0u8; 32];
            record[..2].copy_from_slice(&half(x).to_le_bytes());
            record[2..4].copy_from_slice(&half(y).to_le_bytes());
            vertices.extend(record);
        }
    }
    let mut indices = Vec::new();
    for y in 0..side - 1 {
        for x in 0..side - 1 {
            let v = y * side + x;
            for i in [v, v + 1, v + side, v + 1, v + side + 1, v + side] {
                indices.extend(i.to_le_bytes());
            }
        }
    }
    let (nv, ni) = (u32::from(side) * u32::from(side), indices.len() as u32 / 2);
    let vertex_offset = 100u32;
    let index_offset = vertex_offset + vertices.len() as u32;
    let size = index_offset + indices.len() as u32;
    let mut part = vec![0u8; vertex_offset as usize];
    part[..2].copy_from_slice(&65u16.to_le_bytes());
    for (at, value) in [(4, size), (8, vertex_offset), (12, nv), (16, index_offset), (20, ni)] {
        part[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    part.extend(&vertices);
    part.extend(&indices);
    let mut out = vec![0u8; 168];
    out[..4].copy_from_slice(b"RMV2");
    for (at, value) in [(4, 7), (8, 1), (140, 1), (144, vertices.len() as u32), (148, indices.len() as u32), (152, 168)] {
        out[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
    }
    out.extend(part);
    out
}

#[test]
fn models_keep_their_parts_and_lose_vertices() {
    let source = rmv2(64);
    let low = model::simplify(&source).unwrap();
    assert!(low.len() * 5 < source.len() * 4);
    let u32_at = |at: usize| u32::from_le_bytes(low[at..at + 4].try_into().unwrap());
    let (part_size, nv, ni) = (u32_at(172) as usize, u32_at(180), u32_at(188));
    assert_eq!(low.len(), 168 + part_size);
    assert!(nv <= 100 && ni % 3 == 0 && nv >= 3);
    assert_eq!((u32_at(144), u32_at(148), u32_at(152)), (nv * 32, ni * 2, 168));
    // a model that cannot shrink enough
    assert_eq!(model::simplify(&rmv2(4)), Err(ModelSkip::SmallGain));
}

#[test]
fn models_that_are_left_alone() {
    let mut cloth = rmv2(64);
    cloth[168..170].copy_from_slice(&58u16.to_le_bytes());
    assert_eq!(model::simplify(&cloth), Err(ModelSkip::Cloth));
    let mut version = rmv2(64);
    version[4] = 6;
    assert!(model::simplify(&version).is_err());
    let mut trailing = rmv2(64);
    trailing.push(0);
    assert_eq!(model::simplify(&trailing), Err(ModelSkip::Trailing));
}

#[test]
fn malformed_models_are_refused_without_panicking() {
    let source = rmv2(16);
    for length in 0..source.len() {
        let _ = model::simplify(&source[..length]);
    }
    for at in (0..268).step_by(2) {
        for value in [0u32, 1, 2, 23, 100, 65535, 65536, 0x7fff_ffff, u32::MAX] {
            let mut bad = source.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            let _ = model::simplify(&bad);
        }
    }
}

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whmm-low-detail-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn pack(path: &Path, files: &[(&str, Vec<u8>)]) {
    let entries: Vec<PackWriteEntry> =
        files.iter().map(|(name, data)| PackWriteEntry::buffer(*name, data.clone(), false)).collect();
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 1,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    write_raw_pack(path.to_str().unwrap(), &entries, &metadata).unwrap();
}

#[test]
fn the_build_writes_one_pack_and_leaves_nothing_on_cancel_or_failure() {
    let dir = temp_dir("build");
    let (textures, units) = (dir.join("skyboxes.pack"), dir.join("variants.pack"));
    pack(&textures, &[("skyboxes\\a.dds", dds(256, 256)), ("skyboxes\\b.xml", vec![1])]);
    pack(
        &units,
        &[
            ("m\\a.rigid_model_v2", rmv2(64)),
            ("cape\\a.rigid_model_v2", rmv2(64)),
            ("cape\\a.cloth", vec![0]),
            ("m\\broken.rigid_model_v2", vec![1, 2, 3]),
        ],
    );
    let sources = [(Group::Sky, textures.clone()), (Group::Units, units)];
    let (out, spool) = (dir.join("out.tmp"), dir.join("spool.tmp"));
    let run = |canceled: &(dyn Fn() -> bool + Sync)| build(&sources, &out, &spool, 2, canceled, &|_| {});
    assert_eq!(run(&|| true), Err(BuildError::Canceled));
    // canceled part of the way
    let calls = AtomicUsize::new(0);
    assert_eq!(run(&|| calls.fetch_add(1, Ordering::Relaxed) > 3), Err(BuildError::Canceled));
    assert!(!out.exists() && !spool.exists());
    let stats = run(&|| false).unwrap();
    assert_eq!(stats.written, BTreeMap::from([(Group::Sky, 1), (Group::Units, 1)]));
    assert_eq!(stats.skipped, BTreeMap::from([("cloth folder", 1), ("unreadable", 1)]));
    assert!(!spool.exists());
    let reader = PackReader::open(out.to_str().unwrap(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
    let names: Vec<&str> = reader.index().entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["m\\a.rigid_model_v2", "skyboxes\\a.dds"]);
    assert_eq!(reader.index().header.byte_mask, 3);
    drop(reader);
    // an unreadable source pack fails the build and leaves no output
    fs::write(&textures, b"not a pack").unwrap();
    assert!(matches!(run(&|| false), Err(BuildError::Failed(_))));
    assert!(!out.exists() && !spool.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn source_packs_by_name() {
    for (name, group) in [
        ("tcamp.pack", Some(Group::Terrain)),
        ("terrain.pack", Some(Group::Battle)),
        ("terrain_textures6.pack", Some(Group::Battle)),
        ("terrain2.pack", None),
        ("models_dds.pack", Some(Group::Models)),
        ("models2a_dds.pack", Some(Group::Models)),
        ("models4.pack", Some(Group::CampaignModels)),
        ("models2.pack", None),
        ("variants_dds12_bl.pack", Some(Group::Models)),
        ("variants_bl.pack", Some(Group::Units)),
        ("variants2_bl.pack", Some(Group::Units)),
        ("Variants5.pack", Some(Group::Units)),
        ("warmachines.pack", Some(Group::Units)),
        ("warmachines_dds2.pack", Some(Group::Models)),
        ("vfx.pack", Some(Group::Models)),
        ("vfx_desc.pack", None),
        ("skyboxes.pack", Some(Group::Sky)),
        ("data.pack", None),
        ("variants_x.pack", None),
    ] {
        assert_eq!(Group::of_pack(name), group, "{name}");
    }
}

/// Builds from a real data folder: `WHMM_LOW_DETAIL_DATA` (read only) into `WHMM_LOW_DETAIL_OUT` (a scratch folder).
#[test]
#[ignore = "needs the game"]
fn build_from_game_data() {
    let data = PathBuf::from(std::env::var("WHMM_LOW_DETAIL_DATA").unwrap());
    let out = PathBuf::from(std::env::var("WHMM_LOW_DETAIL_OUT").unwrap());
    let manifest = fs::read_to_string(data.join("manifest.txt")).unwrap();
    let sources: Vec<(Group, PathBuf)> = manifest
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter_map(|name| Group::of_pack(name).map(|group| (group, data.join(name))))
        .collect();
    let started = std::time::Instant::now();
    let stats = build(
        &sources,
        &out.join("zzzz_whmm_low_detail.pack"),
        &out.join("spool.tmp"),
        4,
        &|| false,
        &|_| {},
    )
    .unwrap();
    println!("{} source packs, {:?}, {stats:#?}", sources.len(), started.elapsed());
}

#[test]
fn a_mod_pack_holds_the_winning_copies_by_the_games_rules() {
    let dir = temp_dir("mods");
    let game = dir.join("terrain.pack");
    pack(&game, &[("terrain\\a.dds", dds(256, 256)), ("a\\b.dds", dds(256, 256))]);
    let (first, second) = (dir.join("first.pack"), dir.join("second.pack"));
    pack(&first, &[
        ("terrain\\a.dds", dds(256, 256)),
        ("terrain\\new.dds", dds(256, 256)),
        ("ui\\skins\\new.dds", dds(256, 256)),
        ("new\\one.dds", dds(256, 256)),
        ("new\\sharp.dds", dds(256, 256)),
        ("cloth\\m.rigid_model_v2", rmv2(20)),
        ("skipped\\s.dds", dds(256, 256)),
    ]);
    pack(&second, &[
        ("New\\One.dds", dds(128, 128)),
        ("new\\m.rigid_model_v2", rmv2(20)),
        ("cloth\\m.cloth", vec![0]),
        ("skipped\\s.dds", dds(256, 256)),
        ("other\\two.dds", dds(256, 256)),
    ]);
    let sources = [(Group::Terrain, game)];
    let protected = std::iter::once("new\\sharp.dds".to_owned()).collect();
    let plan = plan_mods(&sources, &[(first.clone(), true), (second.clone(), true)], &protected).unwrap();
    let found: Vec<(&str, Group, &Path)> = plan.entries().collect();
    assert_eq!(found, [
        ("terrain\\a.dds", Group::Terrain, first.as_path()),
        ("new\\one.dds", Group::Models, first.as_path()),
        ("skipped\\s.dds", Group::Models, first.as_path()),
        ("new\\m.rigid_model_v2", Group::Units, second.as_path()),
        ("other\\two.dds", Group::Models, second.as_path()),
    ]);
    // a pack that is not to be shrunk still wins its paths
    let kept = plan_mods(&sources, &[(first.clone(), false), (second.clone(), true)], &protected).unwrap();
    let names: Vec<&str> = kept.entries().map(|(name, ..)| name).collect();
    assert_eq!(names, ["new\\m.rigid_model_v2", "other\\two.dds"]);

    let (output, spool) = (dir.join("out.pack"), dir.join("spool.tmp"));
    let stats = build_mods(&plan, &output, &spool, 2, &|| false, &|_| {}).unwrap();
    assert_eq!(stats.pack_bytes, fs::metadata(&output).unwrap().len());

    let copy = dir.join("copy.pack");
    let without = std::iter::once("new\\one.dds".to_owned()).collect();
    let (removed, others) = entries_in(&output, &without).unwrap();
    assert_eq!((removed.len(), others > 0), (1, true));
    copy_without(&output, &copy, &without, &|| false).unwrap();
    assert_eq!(entries_in(&copy, &without).unwrap(), (Vec::new(), others));
    fs::remove_dir_all(dir).unwrap();
}
