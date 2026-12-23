//! Tests of the campaign map load: the rules of the pickers and filters, the geometry and DDS ports, and (ignored,
//! `WHMM_REAL_GAME` = the game folder) a load of the real vanilla map.
use super::dds::*;
use super::geometry::*;
use super::loader::*;
use super::test_world::*;

fn candidate(name: &str, mod_index: i32) -> Candidate {
    Candidate { pack_path: Some("p".into()), file_path: None, file_name: name.into(), mod_index }
}

#[test]
fn file_name_filters() {
    assert!(is_lookup_file_named("campaign_maps/wh3_main_combi/wh3_main_combi_lookup.tga"));
    assert!(is_lookup_file_named("campaign_maps\\x\\a_lookup_minimap.tga"));
    assert!(!is_lookup_file_named("campaign_maps\\x\\small_lookup.tga"));
    assert!(!is_lookup_file_named("campaign_maps\\x\\a_small_lookup_lookup.tga"));
    assert!(is_pathfinding_file_named("Campaign_Maps\\X\\PathFinding.PPD"));
    assert!(is_pathfinding_file_named("pathfinding.ppd"));
    assert!(!is_pathfinding_file_named("x_pathfinding.ppd"));
    assert!(is_campaign_map_background_file_named("a\\b_map.dds", false));
    assert!(!is_campaign_map_background_file_named("a\\b_map_text.dds", false));
    assert!(is_campaign_map_background_file_named("a\\b_map_text.dds", true));
    assert!(is_campaign_map_asset("x/MAP_DATA.ESF"));
    assert!(!is_campaign_map_asset("x/other.esf"));
    assert!(!is_campaign_map_asset("x/thing_map_data.esf"));
    assert!(is_ignored_startpos_path("campaigns\\wh3_main_prologue\\startpos.esf"));
    assert!(is_ignored_startpos_path("Campaigns/WH3_Main_Prologue /startpos.esf"));
    assert!(!is_ignored_startpos_path("campaigns\\wh3_main_combi\\startpos.esf"));
    assert!(!is_ignored_startpos_path("x\\campaigns\\wh3_main_prologue\\sub\\startpos.esf"));
    assert!(is_ignored_campaign_type(Some(" WH3_main_Prologue ")));
    assert!(!is_ignored_campaign_type(None));
}

#[test]
fn map_folder_and_labels() {
    assert_eq!(map_folder_from_path("campaign_maps/wh3_main_combi/map_data.esf").as_deref(), Some("wh3_main_combi"));
    assert_eq!(map_folder_from_path("x\\Campaign_Maps\\A_map_2\\f").as_deref(), Some("a_map_2"));
    assert_eq!(map_folder_from_path("xcampaign_maps\\a\\f"), None);
    assert_eq!(map_folder_from_path("campaign_maps\\\\a\\f").as_deref(), None);
    assert_eq!(format_campaign_label("wh3_main_combi"), "Combi");
    assert_eq!(format_campaign_label("wh3_main_chaos"), "Chaos");
    assert_eq!(format_campaign_label("my_cool_mod_2"), "My Cool Mod 2");
}

#[test]
fn picking() {
    // the hint wins over the combi bonus, then the map folder and variant, then the name
    let list = vec![
        candidate("campaign_maps\\wh3_main_combi\\map_data.esf", -1),
        candidate("campaign_maps\\custom_map_2\\map_data.esf", -1),
        candidate("campaign_maps\\custom_map_1\\map_data.esf", -1),
    ];
    let refs: Vec<&Candidate> = list.iter().collect();
    assert_eq!(pick_best_candidate(&refs, "custom_map_1", AssetKind::Map).unwrap().file_name, list[2].file_name);
    assert_eq!(pick_best_candidate(&refs, "", AssetKind::Map).unwrap().file_name, list[0].file_name);
    // an equal score falls back to the name
    let tie = vec![candidate("campaign_maps\\b\\map_data.esf", -1), candidate("campaign_maps\\a\\map_data.esf", -1)];
    let refs: Vec<&Candidate> = tie.iter().collect();
    assert_eq!(pick_best_candidate(&refs, "zzz", AssetKind::Map).unwrap().file_name, tie[1].file_name);
    // the highest mod index wins, the vanilla is only the fallback
    let mods = vec![candidate("campaign_maps\\m\\map_data.esf", 0), candidate("campaign_maps\\m\\map_data.esf", 2), candidate("campaign_maps\\n\\map_data.esf", 1)];
    let vanilla = vec![candidate("campaign_maps\\m\\map_data.esf", -1)];
    let picked = pick_candidate_for_map_folder(&mods, &vanilla, "m", AssetKind::Map).unwrap();
    assert_eq!(picked.mod_index, 2);
    let picked = pick_candidate_for_map_folder(&mods, &vanilla, "M", AssetKind::Map).unwrap();
    assert_eq!(picked.mod_index, 2);
    assert_eq!(pick_candidate_for_map_folder(&[], &vanilla, "m", AssetKind::Map).unwrap().mod_index, -1);
    assert!(pick_candidate_for_map_folder(&mods, &vanilla, "zzz", AssetKind::Map).is_none());
    // lookup: the file named after the folder beats another lookup
    let lookups = vec![candidate("campaign_maps\\f\\other_lookup.tga", -1), candidate("campaign_maps\\f\\f_lookup.tga", -1)];
    let refs: Vec<&Candidate> = lookups.iter().collect();
    assert_eq!(pick_best_candidate(&refs, "f", AssetKind::Lookup).unwrap().file_name, lookups[1].file_name);
}

#[test]
fn hypot_matches_v8_for_exact_cases() {
    // (48, 64, 0): the scaled sum is exact, the distance is exactly 80
    assert_eq!(colour_distance_for_test([48, 64, 0]), 80.0);
    assert_eq!(colour_distance_for_test([0, 0, 0]), 0.0);
}

fn colour_distance_for_test(delta: [i32; 3]) -> f64 {
    let a = [delta[0], delta[1], delta[2]];
    // distance between `a` and the origin through the public colour helper
    super::geometry::distance_for_test(a)
}

#[test]
fn colours_are_stable_and_distinct_for_neighbours() {
    // three components in a row: 0 | 1 | 2
    let ids = [0u32, 1, 2];
    let colours = build_neighbour_aware_colours(&ids, 3, 1, 3);
    assert_eq!(colours.len(), 3);
    assert_ne!(colours[0], colours[1]);
    assert_ne!(colours[1], colours[2]);
    assert_eq!(colour_from_component(0), colour_from_component(0));
    assert!(build_neighbour_aware_colours(&[], 0, 0, 0).is_empty());
}

#[test]
fn projection_rules() {
    let b = Bounds { min_x: 0.0, min_y: 0.0, max_x: 100.0, max_y: 100.0 };
    assert_eq!(project_logical(11, 11, b, 50.0, 50.0, false), Some((5, 5)));
    assert_eq!(project_logical(11, 11, b, 0.0, 0.0, false), Some((0, 10)));
    assert_eq!(project_logical(11, 11, b, 150.0, 50.0, false), None);
    assert_eq!(project_logical(11, 11, b, 150.0, 50.0, true), Some((10, 5)));
    assert_eq!(project_logical(11, 11, b, f64::NAN, 1.0, true), None);
    let flat = Bounds { min_x: 1.0, min_y: 0.0, max_x: 1.0, max_y: 1.0 };
    assert_eq!(project_logical(11, 11, flat, 1.0, 0.5, true), None);
}

#[test]
fn polygons_of_a_small_grid() {
    // 4x2: left half area 0, right half area 1; two components with one loop each
    let ids = [0u16, 0, 1, 1, 0, 0, 1, 1];
    let polygons = extract_region_polygons(4, 2, &ids, 1.0);
    assert_eq!(polygons.component_count, 2);
    assert_eq!(polygons.areas.len(), 2);
    assert_eq!(polygons.total_loops, 2);
    assert_eq!(polygons.total_vertices, 8);
    assert_eq!(polygons.component_ids, vec![0, 0, 1, 1, 0, 0, 1, 1]);
    // a clockwise rectangle of the component 0, simplified to its four corners
    assert_eq!(polygons.areas[0].loops[0], vec![0, 0, 2, 0, 2, 2, 0, 2]);
}

#[test]
fn tga_lookup_grid() {
    let mut tga = vec![0u8; 18];
    tga[1] = 1; // colour mapped
    tga[2] = 1;
    tga[5] = 2; // two palette entries of 3 bytes
    tga[7] = 24;
    tga[12] = 2; // width 2
    tga[14] = 2; // height 2
    tga[16] = 8;
    tga[17] = 0x20; // origin at the top
    tga.extend_from_slice(&[0u8; 6]);
    tga.extend_from_slice(&[1, 2, 3, 4]);
    let grid = extract_lookup_grid_from_tga(&tga).unwrap();
    assert_eq!((grid.width, grid.height), (2, 2));
    // origin top: the first row is the last row of the grid
    assert_eq!(grid.area_ids, vec![3, 4, 1, 2]);
    assert_eq!(grid.area_class_counts.len(), 5);
    assert_eq!(extract_lookup_grid_from_tga(&tga[..10]).unwrap_err(), "Invalid TGA file: missing header.");
    let mut bad = tga.clone();
    bad[1] = 0;
    assert_eq!(extract_lookup_grid_from_tga(&bad).unwrap_err(), "Unsupported TGA color map type 0; expected 1.");
    let short = &tga[..tga.len() - 1];
    assert!(extract_lookup_grid_from_tga(short).unwrap_err().starts_with("Truncated TGA indexed data: need 4 bytes at 24"));
}

#[test]
fn dxt1_block_and_png() {
    // one 4x4 block: colour0 = pure red (565 0xf800), colour1 = pure blue (0x001f), indices 0,1,2,3 repeating
    let mut dds = dds_header(4, 4, b"DXT1", 1);
    dds.extend_from_slice(&0xf800u16.to_le_bytes());
    dds.extend_from_slice(&0x001fu16.to_le_bytes());
    dds.extend_from_slice(&0b11_10_01_00_11_10_01_00_11_10_01_00_11_10_01_00u32.to_le_bytes());
    let image = decode_dds(&dds).unwrap();
    assert_eq!((image.width, image.height), (4, 4));
    assert_eq!(&image.pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&image.pixels[4..8], &[0, 0, 255, 255]);
    // 2/3 red + 1/3 blue, then 1/3 red + 2/3 blue (rounded)
    assert_eq!(&image.pixels[8..12], &[170, 0, 85, 255]);
    assert_eq!(&image.pixels[12..16], &[85, 0, 170, 255]);
    let png = encode_dds_as_png(&dds, Some(8), Some(2)).unwrap();
    assert_eq!((png.width, png.height), (8, 2));
    assert_eq!(&png.png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    // nearest neighbour: target pixel (2,0) comes from source (1,0)
    let mut inflated = Vec::new();
    {
        use std::io::Read;
        // IHDR (25 bytes) then the IDAT chunk
        let idat_len = u32::from_be_bytes([png.png[33], png.png[34], png.png[35], png.png[36]]) as usize;
        flate2::read::ZlibDecoder::new(&png.png[41..41 + idat_len]).read_to_end(&mut inflated).unwrap();
    }
    assert_eq!(inflated.len(), (8 * 4 + 1) * 2);
    assert_eq!(&inflated[1 + 2 * 4..1 + 2 * 4 + 4], &[0, 0, 255, 255]);
}

#[test]
fn dxt1_three_colour_mode_and_dxt5_alpha() {
    let mut dds = dds_header(4, 4, b"DXT1", 1);
    dds.extend_from_slice(&0x001fu16.to_le_bytes()); // colour0 <= colour1: three colours and transparent black
    dds.extend_from_slice(&0xf800u16.to_le_bytes());
    dds.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    let image = decode_dds(&dds).unwrap();
    assert_eq!(&image.pixels[0..4], &[0, 0, 0, 0]);

    let mut dxt5 = dds_header(4, 4, b"DXT5", 1);
    dxt5.extend_from_slice(&[255, 0, 0, 0, 0, 0, 0, 0]); // alpha0 = 255 > alpha1 = 0, indices 0 -> alpha0
    dxt5.extend_from_slice(&0xf800u16.to_le_bytes());
    dxt5.extend_from_slice(&0xf800u16.to_le_bytes());
    dxt5.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(&decode_dds(&dxt5).unwrap().pixels[0..4], &[255, 0, 0, 255]);
}

#[test]
fn dds_errors_use_the_typescript_messages() {
    assert_eq!(decode_dds(&[0u8; 10]).err().unwrap(), "Invalid DDS file: missing or truncated header");
    let mut bad = dds_header(4, 4, b"DXT1", 1);
    bad[4] = 1;
    assert_eq!(decode_dds(&bad).err().unwrap(), "Invalid DDS header or pixel-format size");
    let truncated = dds_header(4, 4, b"DXT1", 1);
    assert_eq!(decode_dds(&truncated).err().unwrap(), "Truncated DDS data for mip 0, surface 0");
    let ati = dds_header(4, 4, b"ATI2", 1);
    assert_eq!(decode_dds(&ati).err().unwrap(), "PNG decoding is not supported for BC5_UNORM");
    let unknown = dds_header(4, 4, b"ABCD", 1);
    assert_eq!(decode_dds(&unknown).err().unwrap(), "Mip layout is unsupported (unknown format or padded RGB rows)");
    assert_eq!(decode_dds(&dds_header(0, 4, b"DXT1", 1)).err().unwrap(), "Invalid DDS dimensions 0x4");
    assert_eq!(decode_dds(&dds_header(4, 4, b"DXT1", 9)).err().unwrap(), "DDS mip count exceeds the dimensions' full mip chain");
    let mut dx10 = dds_header(4, 4, b"DX10", 1);
    dx10.truncate(140);
    assert_eq!(decode_dds(&dx10).err().unwrap(), "Truncated DDS DX10 header");
}

#[test]
fn bc7_mode6_solid_block() {
    // mode 6 (bit 6 set): 7 bit colour + alpha endpoints, p-bits; all indices 0 gives endpoint 0
    let mut dds = dds_header(4, 4, b"DX10", 1);
    dds.resize(148, 0);
    dds[128..132].copy_from_slice(&98u32.to_le_bytes()); // BC7_UNORM
    dds[132..136].copy_from_slice(&3u32.to_le_bytes()); // 2D
    dds[140..144].copy_from_slice(&1u32.to_le_bytes());
    let mut block = [0u8; 16];
    block[0] = 0b0100_0000; // modes 0..5 are zero bits, bit 6 set: mode 6
    // endpoint 0: r=g=b=a=127 (7 bits each) from bit 7: 28 bits of ones then the rest zero
    let mut bits = 7usize;
    for _ in 0..8 * 7 {
        // r0 r1 g0 g1 b0 b1 a0 a1 all 127
        block[bits / 8] |= 1 << (bits % 8);
        bits += 1;
    }
    dds.extend_from_slice(&block);
    let image = decode_dds(&dds).unwrap();
    // 127 << 1 (p-bit 0) = 254, then the 8 bit expansion (254 << 0) | (254 >> 8) = 254
    assert_eq!(&image.pixels[0..4], &[254, 254, 254, 254]);
}



const COMBI_REGIONS: [Region<'static>; 2] = [
    Region { index: 1, key: "wh3_main_combi_region_a", owner: "f_a", slots: &[("tmpl_main", "primary"), ("tmpl_main", "primary"), ("tmpl_sec", "secondary")], building: "b_main" },
    Region { index: 2, key: "wh3_main_combi_region_b", owner: "f_b", slots: &[("tmpl_b", "primary")], building: "b_b" },
];

fn vanilla_world(tag: &str) -> World {
    let w = World::new(tag);
    w.write("data/campaigns/wh3_main_combi/startpos.esf", &startpos("wh3_main_combi", "wh3_main_combi", &COMBI_REGIONS));
    w.write(
        "data/campaigns/wh3_main_chaos/StartPos.ESF",
        &startpos("wh3_main_chaos", "wh3_main_chaos", &[Region { index: 1, key: "wh3_main_chaos_region_x", owner: "f_c", slots: &[("tmpl_c", "primary")], building: "b_c" }]),
    );
    // never listed: the prologue and a loose file
    w.write("data/campaigns/wh3_main_prologue/startpos.esf", &startpos("wh3_main_prologue", "wh3_main_prologue", &COMBI_REGIONS));
    w.write("data/campaigns/readme.txt", b"x");
    w.write(
        "data/data_maps.pack",
        &pack(&[
            ("campaign_maps\\wh3_main_combi\\map_data.esf", map_data_region_areas("wh3_main_combi_region_a", "wh3_main_combi_region_b")),
            ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", dds(0xf800)),
            ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map_text.dds", dds(0x07e0)),
            ("campaign_maps\\wh3_main_chaos\\map_data.esf", map_data_region_areas("wh3_main_chaos_region_x", "wh3_main_chaos_region_y")),
            ("db\\other\\table", vec![1, 2, 3]),
        ]),
    );
    // another language's text layer is the vanilla winner, the English pack must replace it
    w.write("data/local_fr.pack", &pack(&[("campaign_maps\\wh3_main_combi\\wh3_main_combi_map_text.dds", dds(0x001f))]));
    w.write("data/local_en.pack", &pack(&[("campaign_maps\\wh3_main_combi\\wh3_main_combi_map_text.dds", dds(0xffe0))]));
    w
}

fn vanilla_args<'a>(w: &'a World, vanilla: &'a [String], english: &'a [String], mods: &'a [String], campaign: &'a str) -> LoadArgs<'a> {
    LoadArgs {
        game_id: "wh3",
        game: game(),
        data_folder: &w.data,
        vanilla_pack_paths: vanilla,
        english_loc_pack_paths: english,
        index: None,
        mods,
        campaign,
    }
}

fn packs(w: &World) -> (Vec<String>, Vec<String>) {
    (vec![w.path("data/data_maps.pack"), w.path("data/local_fr.pack"), w.path("data/local_en.pack")], vec![w.path("data/local_en.pack")])
}

fn payload(loaded: &LoadedMap) -> serde_json::Value {
    serde_json::from_str(&loaded.payload_json).unwrap()
}

#[test]
fn vanilla_load_of_the_default_campaign() {
    let w = vanilla_world("vanilla");
    let (vanilla, english) = packs(&w);
    let loaded = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &[], "wh3_main_combi")).unwrap();
    let p = payload(&loaded);
    assert_eq!(p["campaignKey"], "wh3_main_combi");
    // the default first, the prologue never; the label drops the prefix
    assert_eq!(p["availableCampaigns"], serde_json::json!([{"key": "wh3_main_combi", "label": "Combi"}, {"key": "wh3_main_chaos", "label": "Chaos"}]));
    assert_eq!(p["mapDataPath"], "campaign_maps\\wh3_main_combi\\map_data.esf");
    assert_eq!(p["startposPath"], "campaigns\\wh3_main_combi\\startpos.esf");
    assert_eq!(p["lookupPath"], serde_json::Value::Null);
    assert_eq!(p["gridSource"], "region-areas");
    assert_eq!(p["displayFlipY"], true);
    assert_eq!((p["width"].as_u64(), p["height"].as_u64()), (Some(4), Some(2)));
    assert_eq!(p["regionCount"], 2);
    assert_eq!(p["ownedRegionCount"], 2);
    assert_eq!(p["startposWasCompressed"], false);
    assert_eq!(p["characterPathfinding"], serde_json::Value::Null);
    assert_eq!(p["characterCoordinateGrid"], serde_json::json!({"width": 4, "height": 2, "displayFlipY": true}));
    let markers = p["markers"].as_array().unwrap();
    assert_eq!(markers[0]["key"], "wh3_main_combi_region_a");
    assert_eq!((markers[0]["gx"].as_u64(), markers[0]["gy"].as_u64()), (Some(1), Some(0)));
    assert_eq!(markers[0]["ownerFaction"], "f_a");
    assert_eq!(markers[0]["subculture"], "sc_x");
    assert_eq!(markers[0]["settlementKey"], "settlement_major_1");
    assert_eq!(markers[0]["settlementType"], serde_json::Value::Null);
    assert_eq!(markers[0]["primaryBuilding"], "b_main");
    assert_eq!(markers[1]["ownerFaction"], "f_b");
    let areas = p["areas"].as_array().unwrap();
    assert_eq!(areas.len(), 2);
    assert_eq!(areas[0]["pixelCount"], 4);
    assert!(areas.iter().all(|a| a["regionKey"].is_string() && a["colour"].as_array().unwrap().len() == 3));
    assert_eq!(p["componentCount"], 2);
    // the images: the background is scaled to the map grid, the text layer keeps its size and is the English one
    let background = loaded.background.as_ref().unwrap();
    assert_eq!((background.width, background.height), (4, 2));
    let text = loaded.background_text.as_ref().unwrap();
    assert_eq!((text.width, text.height), (4, 4));
    let pixel = |png: &MapPng| {
        use std::io::Read;
        let idat_len = u32::from_be_bytes([png.png[33], png.png[34], png.png[35], png.png[36]]) as usize;
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(&png.png[41..41 + idat_len]).read_to_end(&mut raw).unwrap();
        [raw[1], raw[2], raw[3], raw[4]]
    };
    assert_eq!(pixel(background), [255, 0, 0, 255]);
    assert_eq!(pixel(text), [255, 255, 0, 255]);
    // key order of the payload follows the TypeScript object literals
    let order: Vec<usize> = ["mapDataPath", "startposPath", "lookupPath", "settlementTypes", "backgroundImage", "gridSource", "areas", "markers", "ownedRegionCount", "campaignKey", "availableCampaigns"]
        .iter()
        .map(|k| loaded.payload_json.find(&format!("\"{k}\":")).unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    // the inputs: the loose startpos files, the vanilla packs the winners came from
    let kinds: Vec<(&str, bool)> = loaded.inputs.iter().map(|i| (i.kind, i.size.is_some())).collect();
    assert!(kinds.iter().all(|(_, known)| *known));
    assert_eq!(loaded.inputs.iter().filter(|i| i.kind == "startpos").count(), 2);
    assert!(loaded.inputs.iter().any(|i| i.kind == "vanilla" && i.path.ends_with("data_maps.pack")));
    assert!(loaded.inputs.iter().any(|i| i.kind == "vanilla" && i.path.ends_with("local_en.pack")));
    assert!(!loaded.inputs.iter().any(|i| i.path.ends_with("local_fr.pack")));
}

#[test]
fn campaign_selection_and_errors() {
    let w = vanilla_world("select");
    let (vanilla, english) = packs(&w);
    let chaos = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &[], "WH3_MAIN_CHAOS")).unwrap();
    assert_eq!(payload(&chaos)["campaignKey"], "wh3_main_chaos");
    assert_eq!(payload(&chaos)["regionCount"], 2);
    // no background files: both images absent
    assert!(chaos.background.is_none() && chaos.background_text.is_none());
    // an unknown campaign falls back to the default
    let unknown = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &[], "nope")).unwrap();
    assert_eq!(payload(&unknown)["campaignKey"], "wh3_main_combi");
    let not_wh3 = LoadArgs { game_id: "wh2", ..vanilla_args(&w, &vanilla, &english, &[], "x") };
    assert_eq!(load_esf_map_data(&not_wh3).err().unwrap(), "The campaign map is available only for Warhammer 3.");
    let no_folder = LoadArgs { data_folder: "", ..vanilla_args(&w, &vanilla, &english, &[], "x") };
    assert_eq!(load_esf_map_data(&no_folder).err().unwrap(), "The Warhammer 3 data folder is not configured.");
    // no startpos anywhere
    let empty = World::new("empty");
    assert_eq!(
        load_esf_map_data(&vanilla_args(&empty, &[], &[], &[], "x")).err().unwrap(),
        "No campaign startpos.esf was found in the enabled mods or Warhammer 3's data/campaigns folders."
    );
    // a startpos whose map has no map_data.esf
    let orphan = World::new("orphan");
    orphan.write("data/campaigns/wh3_main_combi/startpos.esf", &startpos("wh3_main_combi", "lost_map", &COMBI_REGIONS));
    assert_eq!(
        load_esf_map_data(&vanilla_args(&orphan, &[], &[], &[], "x")).err().unwrap(),
        "No campaign map_data.esf was found for map lost_map in the enabled mods or Warhammer 3's vanilla packs."
    );
    // an undecodable background fails the load with the file name
    let broken = vanilla_world("broken");
    broken.write("data/data_maps.pack", &pack(&[
        ("campaign_maps\\wh3_main_combi\\map_data.esf", map_data_region_areas("wh3_main_combi_region_a", "wh3_main_combi_region_b")),
        ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", vec![1, 2, 3]),
    ]));
    let (vanilla, english) = packs(&broken);
    assert_eq!(
        load_esf_map_data(&vanilla_args(&broken, &vanilla, &english, &[], "wh3_main_combi")).err().unwrap(),
        "Could not decode campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds: Invalid DDS file: missing or truncated header"
    );
}

#[test]
fn mods_override_startpos_and_bring_their_own_campaigns() {
    let w = vanilla_world("mods");
    let (vanilla, english) = packs(&w);
    // mod A: another owner for region a (the later mod wins)
    let a = w.write(
        "mods/a.pack",
        &pack(&[("campaigns\\wh3_main_combi\\startpos.esf", startpos("wh3_main_combi", "wh3_main_combi", &[Region { index: 1, key: "wh3_main_combi_region_a", owner: "f_mod_a", slots: &[], building: "" }]))]),
    );
    // mod B: its own campaign and map, with a lookup texture and settlement points
    let b = w.write(
        "mods/b.pack",
        &pack(&[
            ("campaigns\\mod_camp\\startpos.esf", startpos("mod_camp", "mod_map", &[Region { index: 1, key: "mod_region_1", owner: "f_m", slots: &[], building: "" }, Region { index: 2, key: "mod_region_2", owner: "f_n", slots: &[], building: "" }])),
            ("campaign_maps\\mod_map\\map_data.esf", map_data_theatre(&[("mod_region_1", 10.0, 90.0), ("mod_region_2", 90.0, 10.0), ("not_a_key", 1.0, 1.0)])),
            ("campaign_maps\\mod_map\\mod_map_lookup.tga", lookup_tga(4, 2, &[18, 18, 19, 19, 18, 18, 19, 19])),
        ]),
    );
    // mod C: nothing the map reads
    let c = w.write("mods/c.pack", &pack(&[("db\\x\\y", vec![1])]));
    let mods = vec![a.clone(), b.clone(), c.clone()];
    let combi = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &mods, "wh3_main_combi")).unwrap();
    let p = payload(&combi);
    assert_eq!(p["startposPath"], "campaigns\\wh3_main_combi\\startpos.esf");
    assert_eq!(p["markers"][0]["ownerFaction"], "f_mod_a");
    assert_eq!(p["markers"][1]["ownerFaction"], serde_json::Value::Null, "region b is not in the mod's startpos");
    assert_eq!(p["ownedRegionCount"], 1);
    let labels: Vec<&str> = p["availableCampaigns"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert_eq!(labels, ["wh3_main_combi", "mod_camp", "wh3_main_chaos"], "default first, then the collation order");
    // the packs that hold a startpos or map asset are inputs, the empty one is not
    assert!(combi.inputs.iter().any(|i| i.kind == "mod" && i.path == a));
    assert!(combi.inputs.iter().any(|i| i.kind == "mod" && i.path == b));
    assert!(!combi.inputs.iter().any(|i| i.path == c));

    let modded = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &mods, "mod_camp")).unwrap();
    let m = payload(&modded);
    assert_eq!(m["campaignKey"], "mod_camp");
    assert_eq!(m["gridSource"], "lookup");
    assert_eq!(m["displayFlipY"], false);
    assert_eq!(m["lookupPath"], "campaign_maps\\mod_map\\mod_map_lookup.tga");
    assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(4), Some(2)));
    let markers = m["markers"].as_array().unwrap();
    assert_eq!(markers.len(), 2);
    // x 10 of 100 over 3 cells = 0.3 -> 0, y 90 -> row (1 - 0.9) * 1 = 0.1 -> 0; x 90 -> 2.7 -> 3, y 10 -> 0.9 -> 1
    assert_eq!((markers[0]["gx"].as_u64(), markers[0]["gy"].as_u64()), (Some(0), Some(0)));
    assert_eq!((markers[1]["gx"].as_u64(), markers[1]["gy"].as_u64()), (Some(3), Some(1)));
    assert_eq!(markers[0]["ownerFaction"], "f_m");
    // palette ids 18 and 19 are the two areas
    assert_eq!(m["areas"].as_array().unwrap().len(), 2);

    // the same order reversed: the last mod holding the folder wins; here only B has it
    let reversed = vec![c, b, a];
    let again = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &reversed, "mod_camp")).unwrap();
    assert_eq!(payload(&again)["campaignKey"], "mod_camp");
    // and for the vanilla campaign the last listed mod's startpos wins either way a startpos exists
    let again = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &reversed, "wh3_main_combi")).unwrap();
    assert_eq!(payload(&again)["markers"][0]["ownerFaction"], "f_mod_a");
}

#[test]
fn an_unreadable_mod_does_not_stop_the_map() {
    let w = vanilla_world("badmod");
    let (vanilla, english) = packs(&w);
    let junk = w.write("mods/junk.pack", b"not a pack");
    let missing = w.path("mods/missing.pack");
    let loaded = load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &[junk, missing], "wh3_main_combi")).unwrap();
    assert_eq!(payload(&loaded)["campaignKey"], "wh3_main_combi");
}

#[test]
fn pathfinding_is_decoded_into_bitsets() {
    let w = vanilla_world("ppd");
    let mut ppd = vec![0x89, 0x50, 0x50, 0x44, 0x0d, 0x0a, 0x1a, 0x0a];
    ppd.extend_from_slice(&1u32.to_le_bytes());
    ppd.extend_from_slice(&1u32.to_le_bytes());
    ppd.extend_from_slice(&4u32.to_le_bytes());
    ppd.extend_from_slice(b"key1");
    ppd.extend_from_slice(&2u16.to_le_bytes());
    ppd.extend_from_slice(&1u16.to_le_bytes());
    // cell 0: a navigable edge on land (type 0); cell 1: sea (type 1), no navigable edge
    ppd.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 0x00]);
    ppd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0x10]);
    w.write(
        "data/data_maps.pack",
        &pack(&[
            ("campaign_maps\\wh3_main_combi\\map_data.esf", map_data_region_areas("wh3_main_combi_region_a", "wh3_main_combi_region_b")),
            ("campaign_maps\\wh3_main_combi\\pathfinding.ppd", ppd),
        ]),
    );
    let (vanilla, english) = packs(&w);
    let p = payload(&load_esf_map_data(&vanilla_args(&w, &vanilla, &english, &[], "wh3_main_combi")).unwrap());
    // the pathfinding grid (2x1) differs from the character grid (4x2): a warning only
    let pf = &p["characterPathfinding"];
    assert_eq!((pf["width"].as_u64(), pf["height"].as_u64()), (Some(2), Some(1)));
    assert_eq!(pf["usableCells"], "AQ==");
    assert_eq!(pf["seaCells"], "Ag==");
    assert_eq!(pf["riverCells"], "AA==");
}

#[test]
fn slot_templates_and_their_cache() {
    let w = vanilla_world("slots");
    let cache = w.path("cache/slots.bin");
    let a = w.write(
        "mods/a.pack",
        &pack(&[("campaigns/wh3_main_combi/startpos.esf", startpos("wh3_main_combi", "wh3_main_combi", &[Region { index: 1, key: "wh3_main_combi_region_a", owner: "f", slots: &[("tmpl_mod", "primary")], building: "" }]))]),
    );
    let c = w.write("mods/c.pack", &pack(&[("db\\x\\y", vec![1])]));
    let run = |mods: &[String]| {
        load_startpos_region_slot_templates(&SlotArgs { game_id: "wh3", game: game(), data_folder: &w.data, mods, cache_path: Some(&cache) })
    };
    clear_slot_template_memory_cache(&cache);
    let vanilla = run(&[]);
    assert_eq!(vanilla.source, SlotSource::Built);
    let rows: Vec<(&str, &str, &str, &str)> =
        vanilla.rows.iter().map(|r| (r.campaign.as_str(), r.region.as_str(), r.slot_template.as_str(), r.slot_type.as_str())).collect();
    // sorted campaigns (collation: chaos before combi), the repeated primary template once, the prologue never
    assert_eq!(
        rows,
        [
            ("wh3_main_chaos", "wh3_main_chaos_region_x", "tmpl_c", "primary"),
            ("wh3_main_combi", "wh3_main_combi_region_a", "tmpl_main", "primary"),
            ("wh3_main_combi", "wh3_main_combi_region_a", "tmpl_sec", "secondary"),
            ("wh3_main_combi", "wh3_main_combi_region_b", "tmpl_b", "primary"),
        ]
    );
    let db = vanilla.rows[1].to_db_row();
    assert_eq!(db.keys().map(String::as_str).collect::<Vec<_>>(), ["campaign", "region", "slot_template", "slot_type"]);
    assert_eq!(run(&[]).source, SlotSource::Memory);
    clear_slot_template_memory_cache(&cache);
    let disk = run(&[]);
    assert_eq!(disk.source, SlotSource::Disk);
    assert_eq!(*disk.rows, *vanilla.rows);
    assert_eq!(disk.signature, vanilla.signature);

    // a mod without a startpos does not change the key
    assert_eq!(run(&[c.clone()]).signature, vanilla.signature);
    assert_eq!(run(&[c.clone()]).source, SlotSource::Memory);
    // a mod with one does, and its rows replace the vanilla rows of that campaign
    let with_a = run(&[a.clone(), c.clone()]);
    assert_eq!(with_a.source, SlotSource::Built);
    assert_ne!(with_a.signature, vanilla.signature);
    assert!(with_a.rows.iter().any(|r| r.slot_template == "tmpl_mod"));
    assert!(!with_a.rows.iter().any(|r| r.slot_template == "tmpl_main"));
    assert!(with_a.rows.iter().any(|r| r.campaign == "wh3_main_chaos"));
    // the key does not depend on the mods without a startpos, nor on where they sit
    assert_eq!(run(&[c.clone(), a.clone()]).signature, with_a.signature);
    // a changed file is a different key
    std::thread::sleep(std::time::Duration::from_millis(20));
    let bytes = std::fs::read(&a).unwrap();
    let mut grown = bytes.clone();
    grown.extend_from_slice(&[0, 0]);
    std::fs::write(&a, grown).unwrap();
    assert_ne!(run(&[a.clone()]).signature, with_a.signature);
    // another game or no data folder: nothing
    let none = load_startpos_region_slot_templates(&SlotArgs { game_id: "wh2", game: game(), data_folder: &w.data, mods: &[], cache_path: None });
    assert!(none.rows.is_empty() && none.source == SlotSource::None);
    // a corrupt cache is a miss
    std::fs::write(&cache, b"garbage").unwrap();
    clear_slot_template_memory_cache(&cache);
    assert_eq!(run(&[]).source, SlotSource::Built);
}

#[test]
fn slot_templates_are_not_cached_when_an_input_is_unreadable() {
    let w = vanilla_world("slots-incomplete");
    let cache = w.path("cache/slots.bin");
    let junk = w.write("mods/junk.pack", b"not a pack");
    clear_slot_template_memory_cache(&cache);
    let loaded = load_startpos_region_slot_templates(&SlotArgs { game_id: "wh3", game: game(), data_folder: &w.data, mods: &[junk], cache_path: Some(&cache) });
    assert_eq!(loaded.source, SlotSource::Built);
    assert!(!loaded.rows.is_empty());
    assert!(!std::path::Path::new(&cache).exists(), "an incomplete read must not be persisted");
}

#[test]
fn startpos_discovery_reports_a_missing_folder_as_complete_and_other_failures_as_incomplete() {
    let w = World::new("discovery");
    let incomplete = unused();
    assert!(vanilla_startpos(&w.path("data"), &incomplete).is_empty());
    assert!(!incomplete.load(std::sync::atomic::Ordering::Relaxed));
    assert!(vanilla_startpos(&w.path("nowhere"), &incomplete).is_empty());
    assert!(!incomplete.load(std::sync::atomic::Ordering::Relaxed), "a missing folder is not an incomplete read");
    // a file where the campaigns folder should be
    let bad = World::new("discovery-bad");
    std::fs::remove_dir_all(bad.dir.join("data/campaigns")).unwrap();
    bad.write("data/campaigns", b"file");
    assert!(vanilla_startpos(&bad.path("data"), &incomplete).is_empty());
    assert!(incomplete.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
#[ignore]
fn real_vanilla_map() {
    let Ok(game) = std::env::var("WHMM_REAL_GAME") else { return };
    let data = format!("{game}/data");
    let args = LoadArgs {
        game_id: "wh3",
        game: whmm_core::pack::PackGame::Wh3,
        data_folder: &data,
        vanilla_pack_paths: &[format!("{data}/data_maps.pack")],
        english_loc_pack_paths: &[],
        index: None,
        mods: &[],
        campaign: "wh3_main_combi",
    };
    let started = std::time::Instant::now();
    let loaded = load_esf_map_data(&args).expect("loads");
    println!("loaded in {:?}: {} bytes, timings {:?}", started.elapsed(), loaded.payload_json.len(), loaded.timings_ms);
    println!("campaigns {:?}", loaded.available_campaigns);
    println!("background {:?}", loaded.background.as_ref().map(|b| (b.width, b.height, b.png.len())));
}

// ---- the ESF extractors (whmm-esf::map_extract) on hand-made files ----

mod extractors {
    use super::super::test_world::*;
    use whmm_esf::map_extract::*;

    fn doc(bytes: &[u8]) -> Doc {
        Doc::parse(bytes).unwrap()
    }

    #[test]
    fn campaign_identity_needs_both_names() {
        let mut e = Esf::default();
        let full = {
            let (c, m) = (e.ascii("camp"), e.ascii("map"));
            let info = e.record("CAMPAIGN_PREOPEN_MAP_INFO", &[c, m]);
            let root = e.record("CAMPAIGN_STARTPOS", &[info]);
            e.file(&root)
        };
        assert_eq!(campaign_table_identity(&full, &doc(&full)).unwrap(), Some(("camp".to_string(), "map".to_string())));
        let mut e = Esf::default();
        let one = {
            let c = e.ascii("camp");
            let info = e.record("CAMPAIGN_PREOPEN_MAP_INFO", &[c]);
            let root = e.record("CAMPAIGN_STARTPOS", &[info]);
            e.file(&root)
        };
        assert_eq!(campaign_table_identity(&one, &doc(&one)).unwrap(), None);
        let mut e = Esf::default();
        let empty_name = {
            let (c, m) = (e.ascii(""), e.ascii("map"));
            let info = e.record("CAMPAIGN_PREOPEN_MAP_INFO", &[c, m]);
            let root = e.record("CAMPAIGN_STARTPOS", &[info]);
            e.file(&root)
        };
        assert_eq!(campaign_table_identity(&empty_name, &doc(&empty_name)).unwrap(), None);
        // the record must sit directly under CAMPAIGN_STARTPOS
        let mut e = Esf::default();
        let nested = {
            let (c, m) = (e.ascii("camp"), e.ascii("map"));
            let info = e.record("CAMPAIGN_PREOPEN_MAP_INFO", &[c, m]);
            let wrapper = e.record("OTHER", &[info]);
            let root = e.record("CAMPAIGN_STARTPOS", &[wrapper]);
            e.file(&root)
        };
        assert_eq!(campaign_table_identity(&nested, &doc(&nested)).unwrap(), None);
    }

    #[test]
    fn startpos_regions_keep_region_keys_sorted_by_index_with_the_first_primary_building() {
        let regions = [
            Region { index: 5, key: "x_region_five", owner: "own5", slots: &[("t1", "secondary"), ("t2", "Primary")], building: "bld" },
            Region { index: 2, key: "x_region_two", owner: "", slots: &[], building: "" },
            Region { index: 9, key: "not_a_match", owner: "o", slots: &[], building: "" },
        ];
        let bytes = startpos("c", "m", &regions);
        let found = startpos_regions(&bytes, &doc(&bytes)).unwrap();
        assert_eq!(found.iter().map(|r| r.region_index).collect::<Vec<_>>(), [2, 5], "sorted by index, non region keys dropped");
        assert_eq!(found[0].owner_faction, None, "an empty owner is none");
        assert_eq!(found[1].owner_faction.as_deref(), Some("own5"));
        assert_eq!(found[1].subculture.as_deref(), Some("sc_x"));
        assert_eq!(found[1].settlement_key.as_deref(), Some("settlement_major_1"));
        assert_eq!(found[1].settlement_type, None);
        // the slot kind compares lower case; the first primary slot's building
        assert_eq!(found[1].primary_building.as_deref(), Some("bld"));
        assert_eq!(found[0].primary_building, None);
    }

    #[test]
    fn slot_templates_are_distinct_per_region_and_need_both_texts() {
        let regions = [Region {
            index: 1,
            key: "r",
            owner: "o",
            slots: &[("t", "primary"), ("t", "primary"), ("t", "secondary"), ("", "primary"), ("u", "")],
            building: "",
        }];
        let bytes = startpos("c", "m", &regions);
        let rows = startpos_region_slot_templates(&bytes, &doc(&bytes), "camp").unwrap();
        let got: Vec<(&str, &str, &str, &str)> = rows.iter().map(|r| (r.campaign.as_str(), r.region.as_str(), r.slot_template.as_str(), r.slot_type.as_str())).collect();
        assert_eq!(got, [("camp", "r", "t", "primary"), ("camp", "r", "t", "secondary")]);
        assert!(startpos_region_slot_templates(&bytes, &doc(&bytes), "").unwrap().is_empty());
    }

    #[test]
    fn the_theatre_with_most_points_gives_the_bounds() {
        let mut e = Esf::default();
        let keys_small = {
            let (k, c) = (e.ascii("a_region_1"), Esf::coord(1.0, 1.0));
            e.record("REGION_KEYS", &[k, c])
        };
        let small = e.record("THEATRE", &[Esf::coord(0.0, 0.0), Esf::coord(10.0, 10.0), keys_small]);
        let keys_big = {
            let mut parts = Vec::new();
            for (key, x) in [("a_region_2", 2.0f32), ("a_region_3", 3.0), ("skipped", 4.0)] {
                parts.push(e.ascii(key));
                parts.push(Esf::coord(x, x));
            }
            e.record("REGION_KEYS", &parts)
        };
        let big = e.record("THEATRE", &[Esf::coord(-5.0, -6.0), Esf::coord(50.0, 60.0), keys_big]);
        // a theatre without a second corner never counts
        let lonely = e.record("THEATRE", &[Esf::coord(0.0, 0.0)]);
        let root = e.record("MAP", &[small, big, lonely]);
        let bytes = e.file(&root);
        let found = map_points_with_theatre_bounds(&bytes, &doc(&bytes)).unwrap();
        assert_eq!(found.points.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["a_region_1", "a_region_2", "a_region_3"].map(|s| s));
        let bounds = found.theatre_bounds.unwrap();
        assert_eq!((bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y), (-5.0, -6.0, 50.0, 60.0));
        // the point ids are the string ids, in table order
        assert!(found.points.windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn region_centres_prefer_the_type_zero_area_with_the_largest_weight() {
        let mut e = Esf::default();
        let area = |e: &mut Esf, kind: u8, weight: u32, cx: u16, cy: u16| {
            e.record("REGION_AREA_DATA", &[Esf::u8(kind), Esf::u16(1), Esf::u16(0), Esf::u16(0), Esf::u16(0), Esf::u16(0), Esf::u16(cx), Esf::u16(cy), Esf::u32(weight)])
        };
        let a0 = area(&mut e, 3, 100, 1, 1); // first candidate, type 3
        let a1 = area(&mut e, 0, 5, 2, 2); // type 0 beats a non-zero type whatever the weight
        let a2 = area(&mut e, 0, 9, 3, 3); // a heavier type 0 replaces it
        let a3 = area(&mut e, 0, 9, 4, 4); // an equal weight does not
        let a4 = area(&mut e, 1, 1000, 5, 5); // a non-zero type never replaces a type 0
        let index = e.record("REGION_INDEX", &[Esf::u32(7)]);
        let key = e.ascii("a_region_x");
        let data = e.record("REGION_DATA", &[index, key, a0, a1, a2, a3, a4]);
        let index2 = e.record("REGION_INDEX", &[Esf::u32(3)]);
        let key2 = e.ascii("plain_key");
        let other = e.record("REGION_DATA", &[index2, key2]);
        let root = e.record("MAP", &[data, other]);
        let bytes = e.file(&root);
        let centres = region_centers(&bytes, &doc(&bytes)).unwrap();
        assert_eq!(centres.len(), 1, "a key without _region_ and a region without an area are dropped");
        assert_eq!((centres[0].id, centres[0].key.as_str(), centres[0].x, centres[0].y), (7, "a_region_x", 3.0, 3.0));
    }

    #[test]
    fn region_areas_grid_errors_and_class_ids() {
        let bytes = map_data_region_areas("a_region_1", "a_region_2");
        let grid = region_areas_grid(&bytes, &doc(&bytes)).unwrap();
        assert_eq!((grid.width, grid.height, grid.unique_areas), (4, 2, 2));
        assert_eq!(grid.area_ids, [0, 0, 1, 1, 0, 0, 1, 1]);
        assert_eq!(grid.area_class_counts, [4, 4]);
        let mut e = Esf::default();
        let none = e.record("OTHER", &[Esf::u32(1)]);
        let file = e.file(&none);
        assert_eq!(region_areas_grid(&file, &doc(&file)).unwrap_err().0, "Unable to locate HEX_MAP_DATA payload in CAAB ESF.");
        let mut e = Esf::default();
        let hex = e.record("HEX_MAP_DATA", &[Esf::u16(2), Esf::u16(2), Esf::array(&[1, 2, 3])]);
        let file = e.file(&hex);
        assert_eq!(
            region_areas_grid(&file, &doc(&file)).unwrap_err().0,
            "Unexpected HEX_MAP_DATA payload size 3; expected 24 for 2x2x6."
        );
    }

    #[test]
    fn codec_errors_use_the_typescript_text() {
        assert_eq!(Doc::parse(&[1, 2]).err().unwrap().0, "Invalid ESF file: missing codec id.");
        assert_eq!(
            Doc::parse(&[1, 2, 3, 4, 0, 0, 0, 0]).err().unwrap().0,
            "Unsupported ESF codec id 0x04030201. Supported: 0x0000abca (CAAB), 0x0000abcb (CBAB)."
        );
    }
}

#[test]
fn a_large_png_is_written_in_several_idat_chunks() {
    // Noise, so that the compressed data stays larger than one chunk.
    let (width, height) = (800, 600);
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let pixels: Vec<u8> = (0..width * height * 4)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        })
        .collect();
    let png = encode_png(&pixels, width, height);
    let (mut at, mut chunks) = (8, Vec::new());
    while at < png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            chunks.push(length);
        }
        at += 12 + length;
    }
    assert!(chunks.len() > 1 && chunks.iter().all(|&length| length <= 1 << 20), "{chunks:?}");
    assert_eq!(decode_png_rgba(&png).unwrap(), (width, height, pixels));
}
