use std::sync::atomic::{AtomicUsize, Ordering};

use whmm_automation::tables::bundled_schema;
use whmm_core::db::{encode_db_table, CellValue, DbHeader, FieldType, Schema};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

use super::super::{pass, sources, CACHE_DIR, META_NAME};
use super::*;

type Files = Vec<(String, Vec<u8>)>;

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whmm-low-detail-mods-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn pack(path: &Path, files: &Files) {
    let entries: Vec<PackWriteEntry> =
        files.iter().map(|(name, data)| PackWriteEntry::buffer(name.clone(), data.clone(), false)).collect();
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    write_raw_pack(path.to_str().unwrap(), &entries, &metadata).unwrap();
}

/// A DB table file of the newest schema version: every column empty but those given.
fn table(table: &str, file: &str, rows: &[&[(&str, &str)]]) -> (String, Vec<u8>) {
    table_for(bundled_schema(), table, file, rows)
}

fn table_for(schema: &Schema, table: &str, file: &str, rows: &[&[(&str, &str)]]) -> (String, Vec<u8>) {
    let folder = format!("{table}_tables");
    let version = &schema.versions(&folder).unwrap()[0];
    let rows: Vec<Vec<CellValue>> = rows
        .iter()
        .map(|row| {
            for (name, _) in row.iter() {
                assert!(version.fields.iter().any(|f| f.name == *name), "{table} has no {name}");
            }
            version
                .fields
                .iter()
                .map(|field| {
                    let text = row.iter().find(|(name, _)| *name == field.name).map_or("", |(_, value)| value);
                    match field.field_type {
                        FieldType::Boolean => CellValue::Boolean(0),
                        FieldType::I16 => CellValue::I16(0),
                        FieldType::I32 | FieldType::ColourRGB => CellValue::I32(0),
                        FieldType::I64 => CellValue::I64(0),
                        FieldType::F32 => CellValue::F32(0.0),
                        FieldType::F64 => CellValue::F64(0.0),
                        FieldType::StringU8 => CellValue::StringU8(text.to_owned()),
                        FieldType::OptionalStringU8 => {
                            CellValue::OptionalStringU8((!text.is_empty()).then(|| text.to_owned()))
                        }
                        _ => CellValue::StringU16(text.encode_utf16().collect()),
                    }
                })
                .collect()
        })
        .collect();
    let header = DbHeader { version: Some(version.version), ..Default::default() };
    (format!("db\\{folder}\\{file}"), encode_db_table(&header, version, &rows).unwrap())
}

fn dds(side: u32) -> Vec<u8> {
    let mips = 32 - side.leading_zeros();
    let mut out = vec![0; 128];
    out[..4].copy_from_slice(b"DDS ");
    for (at, value) in [(4, 124), (12, side), (16, side), (28, mips)] {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    out[84..88].copy_from_slice(b"DXT1");
    for level in 0..mips {
        let blocks = (side >> level).max(1).div_ceil(4) as usize;
        out.extend(std::iter::repeat(level as u8).take(blocks * blocks * 8));
    }
    out
}

fn texture(name: &str) -> (String, Vec<u8>) {
    (format!("tex\\{name}.dds"), dds(256))
}

/// A wsmodel at `path` with a material that uses the textures.
fn wsmodel(name: &str, textures: &[&str]) -> Files {
    let material = format!("m\\{name}.xml.material");
    let sources: String =
        textures.iter().map(|t| format!("<texture><source>tex/{t}.dds</source></texture>")).collect();
    vec![
        (
            format!("m\\{name}.wsmodel"),
            format!("<model><materials><material>{material}</material></materials></model>").into_bytes(),
        ),
        (material, format!("<material><textures>{sources}</textures></material>").into_bytes()),
    ]
}

/// A variant mesh definition showing the wsmodel of the same name.
fn vmd(name: &str) -> (String, Vec<u8>) {
    (
        format!("variantmeshes\\variantmeshdefinitions\\{name}.variantmeshdefinition"),
        format!("<VARIANT_MESH model=\"m/{name}.wsmodel\"/>").into_bytes(),
    )
}

/// Units drawn with a variant of their own name, which shows the mesh definition of the same name.
fn units(file: &str, names: &[&str]) -> Files {
    let rows = |f: &dyn Fn(&str) -> Vec<(&'static str, String)>| -> Vec<Vec<(&'static str, String)>> {
        names.iter().map(|n| f(n)).collect()
    };
    let make = |name: &str, rows: Vec<Vec<(&'static str, String)>>| {
        let borrowed: Vec<Vec<(&str, &str)>> =
            rows.iter().map(|row| row.iter().map(|(k, v)| (*k, v.as_str())).collect()).collect();
        let slices: Vec<&[(&str, &str)]> = borrowed.iter().map(Vec::as_slice).collect();
        table(name, file, &slices)
    };
    vec![
        make("main_units", rows(&|n| vec![("unit", n.to_owned()), ("land_unit", n.to_owned())])),
        make("land_units", rows(&|n| vec![("key", n.to_owned())])),
        make("unit_variants", rows(&|n| vec![("name", n.to_owned()), ("unit", n.to_owned()), ("variant", n.to_owned())])),
        make("variants", rows(&|n| vec![("variant_name", n.to_owned()), ("variant_filename", n.to_owned())])),
    ]
}

struct Fixture {
    root: PathBuf,
    data: PathBuf,
    dir: PathBuf,
    input: ModsInput,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = temp_dir(name);
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        // "stat" only gets a stats row from the data mod, "chg" a mesh
        let mut db = units("data__", &["stat", "chg"]);
        for (unit, textures) in [("stat", ["stat"]), ("chg", ["chg"])] {
            db.push(vmd(unit));
            db.extend(wsmodel(unit, &textures));
        }
        pack(&data.join("db.pack"), &db);
        let textures: Files = ["stat", "chg", "shared", "prop"].map(texture).into();
        pack(&data.join("variants_dds.pack"), &textures);
        fs::write(data.join("manifest.txt"), "db.pack\nvariants_dds.pack\n").unwrap();

        let mods = root.join("mods");
        fs::create_dir_all(&mods).unwrap();
        // the data mod: a new unit using a game texture and a Workshop texture, a changed mesh of "chg", a stats row
        // of "stat", and a mesh of no unit
        let mut own = units("!data_mod", &["new"]);
        own.push(table("main_units", "!stats", &[&[("unit", "stat"), ("land_unit", "stat")]]));
        own.push(vmd("new"));
        own.extend(wsmodel("new", &["shared", "ws", "own"]));
        own.push(wsmodel("chg", &["chg"]).remove(0));
        own.extend(wsmodel("loose", &["prop"]));
        own.push(texture("own"));
        pack(&mods.join("data_mod.pack"), &own);
        pack(&mods.join("workshop.pack"), &["ws", "free", "stat"].map(texture).into());
        let listed = [("data_mod.pack", true), ("workshop.pack", false)]
            .map(|(name, sharp)| ListedMod { path: mods.join(name), sharp, generated: false })
            .into();
        let input = ModsInput { listed, shrink_mods: true, ..Default::default() };
        let dir = root.join("userdata").join(CACHE_DIR);
        Self { root, data, dir, input }
    }

    fn run_with(&self, may_build: bool, free: u64) -> Step {
        let (packs, key) = sources(PackGame::Wh3, &self.data).unwrap();
        let user_data = self.root.join("userdata");
        let work = Work {
            game: PackGame::Wh3,
            dir: &self.dir,
            user_data: &user_data,
            data_folder: &self.data,
            sources: &packs,
            key: &key,
            input: &self.input,
            free_space: &|_| Ok(free),
        };
        // the game's pack is built with all the room it wants
        if may_build {
            let base = Work { free_space: &|_| Ok(u64::MAX), input: &ModsInput::default(), ..work };
            pass(&base, true, &|| false, &|_| {}).unwrap();
        }
        pass(&work, may_build, &|| false, &|_| {}).unwrap().step
    }

    fn run(&self) -> Listing {
        match self.run_with(true, u64::MAX) {
            Step::Done(listing) => listing,
            step => panic!("{step:?}"),
        }
    }

    fn mod_path(&self, name: &str) -> PathBuf {
        self.root.join("mods").join(name)
    }

    /// The textures of a pack of the cache.
    fn textures(&self, name: &str) -> Vec<String> {
        let path = self.dir.join(name);
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        let mut names: Vec<String> = reader
            .index()
            .entries
            .iter()
            .map(|e| e.name.trim_start_matches("tex\\").trim_end_matches(".dds").to_owned())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn what_data_mods_use_stays_sharp() {
    let fixture = Fixture::new("sharp");
    // without building, a scan is asked for
    assert!(matches!(fixture.run_with(false, u64::MAX), Step::NeedsBuild));
    let listing = fixture.run();
    let wanted = Listing { mods: Some(MODS_PACK_NAME), base: Some(FILTERED_PACK_NAME), warnings: Vec::new() };
    assert_eq!(listing, wanted);
    // "shared" (new unit), "chg" (changed mesh) and "prop" (mesh of no unit) are left out; "stat" only changed stats
    assert_eq!(fixture.textures(FILTERED_PACK_NAME), ["stat"]);
    // "ws" is used by the new unit, "own" is the data mod's
    assert_eq!(fixture.textures(MODS_PACK_NAME), ["free", "stat"]);
    assert_eq!(fixture.textures(PACK_NAME), ["chg", "prop", "shared", "stat"]);
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn troy_protects_sharp_mod_dependencies_and_keeps_a_separate_cache() {
    let root = temp_dir("troy-sharp");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    // The real manifest can name packs for DLC that is absent.
    fs::write(data.join("manifest.txt"), "data.pack 0 1\nmissing_dlc.pack 0 0\n").unwrap();
    let schema = Schema::from_zst_bytes(include_bytes!("../../../../../schema/schema_troy.json.zst")).unwrap();
    let mut vanilla: Files = ["shared", "vanilla"].map(texture).into();
    vanilla.push(table_for(&schema, "land_units", "data__", &[&[("key", "hero")]]));
    vanilla.push(table_for(&schema, "unit_variants", "data__", &[&[("unit", "hero"), ("variant", "hero")]]));
    vanilla.push(table_for(&schema, "variants", "data__", &[&[("variant_name", "hero"), ("variant_filename", "hero")]]));
    vanilla.push(vmd("hero"));
    vanilla.extend(wsmodel("hero", &["shared"]));
    pack(&data.join("data.pack"), &vanilla);
    let excluded = root.join("excluded.pack");
    let workshop = root.join("workshop.pack");
    let mut sharp = wsmodel("prop", &["mod_shared"]);
    sharp.push(table_for(&schema, "main_units", "hero", &[&[("unit", "hero"), ("land_unit", "hero")]]));
    pack(&excluded, &sharp);
    pack(&workshop, &["mod_shared", "mod_free"].map(texture).into());

    let user_data = root.join("userdata");
    let game = PackGame::Troy;
    let dir = super::super::cache_dir(&user_data, game);
    let wh3 = super::super::cache_dir(&user_data, PackGame::Wh3);
    fs::create_dir_all(&wh3).unwrap();
    fs::write(wh3.join(PACK_NAME), b"WH3").unwrap();
    let (packs, key) = sources(game, &data).unwrap();
    let input = ModsInput {
        shrink_mods: true,
        listed: vec![
            ListedMod { path: excluded, sharp: true, generated: false },
            ListedMod { path: workshop, sharp: false, generated: false },
        ],
        ..Default::default()
    };
    let work = Work {
        game,
        dir: &dir,
        user_data: &user_data,
        data_folder: &data,
        sources: &packs,
        key: &key,
        input: &input,
        free_space: &|_| Ok(u64::MAX),
    };
    let want = Listing { mods: Some(MODS_PACK_NAME), base: Some(FILTERED_PACK_NAME), warnings: Vec::new() };
    for may_build in [true, false] {
        let Step::Done(listing) = pass(&work, may_build, &|| false, &|_| {}).unwrap().step else {
            panic!("Troy low-detail build was not ready");
        };
        assert_eq!(listing, want);
    }
    for (pack, texture) in [(FILTERED_PACK_NAME, "vanilla"), (MODS_PACK_NAME, "mod_free")] {
        let reader = PackReader::open(&dir.join(pack).to_string_lossy(), game, DEFAULT_MAX_INDEX_BYTES).unwrap();
        let names: Vec<_> = reader.index().entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, [format!("tex\\{texture}.dds")]);
    }
    super::super::clean(&dir, Some(&key), u64::MAX, true).unwrap();
    assert!(!dir.exists());
    assert_eq!(fs::read(wh3.join(PACK_NAME)).unwrap(), b"WH3");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_sub_options() {
    let mut fixture = Fixture::new("options");
    fixture.input.listed[0].sharp = false;
    assert_eq!(fixture.run(), Listing { mods: Some(MODS_PACK_NAME), base: Some(PACK_NAME), warnings: Vec::new() });
    assert_eq!(fixture.textures(MODS_PACK_NAME), ["free", "own", "stat", "ws"]);

    fixture.input.listed[0].sharp = true;
    fixture.input.shrink_mods = false;
    assert_eq!(fixture.run(), Listing { mods: None, base: Some(FILTERED_PACK_NAME), warnings: Vec::new() });
    assert_eq!(fixture.textures(FILTERED_PACK_NAME), ["stat"]);
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn what_is_cached_is_used_until_a_pack_changes() {
    let fixture = Fixture::new("cache");
    let first = fixture.run();
    assert_eq!(fixture.run_with(false, u64::MAX), Step::Done(first));
    let protected = fs::read(fixture.dir.join(PROTECTED_NAME)).unwrap();

    // another texture in a Workshop mod: both the scan and the mods' pack are stale
    pack(&fixture.mod_path("workshop.pack"), &["ws", "free", "more"].map(texture).into());
    assert_eq!(fixture.run_with(false, u64::MAX), Step::NeedsBuild);
    fixture.run();
    assert_eq!(fixture.textures(MODS_PACK_NAME), ["free", "more"]);
    assert_ne!(fs::read(fixture.dir.join(PROTECTED_NAME)).unwrap(), protected);

    // a generated pack is told by its contents, not its date
    let path = fixture.mod_path("workshop.pack");
    let before = identity(&path, true).unwrap();
    fs::write(&path, fs::read(&path).unwrap()).unwrap();
    assert_eq!(identity(&path, true).unwrap(), before);
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn matching_mod_inputs_skip_planning_and_legacy_metadata_can_be_refreshed() {
    let mut fixture = Fixture::new("fast-key");
    fixture.input.listed.iter_mut().for_each(|m| m.sharp = false);
    fixture.input.listed[1].generated = true;
    assert_eq!(fixture.run().mods, Some(MODS_PACK_NAME));
    let mut metadata: serde_json::Value = serde_json::from_slice(&fixture.read(META_NAME)).unwrap();
    assert!(metadata.as_object_mut().unwrap().remove("modsInputs").is_some());
    write_cache_file(&fixture.dir, META_NAME, &metadata).unwrap();
    assert!(read_meta(&fixture.dir).unwrap().mods_inputs.is_none());

    // The slow key still matches and the existing pack and record are reused.
    let record = fixture.read(MODS_RECORD_NAME);
    let part = read_meta(&fixture.dir).unwrap().mods;
    assert!(matches!(fixture.run_with(false, 0), Step::Done(Listing { mods: Some(MODS_PACK_NAME), .. })));
    assert_eq!(fixture.read(MODS_RECORD_NAME), record);
    assert_eq!(read_meta(&fixture.dir).unwrap().mods, part);

    // Use a source that would fail if planning ran.
    let (_, key) = sources(PackGame::Wh3, &fixture.data).unwrap();
    let unavailable = [(Group::Models, fixture.root.join("unavailable.pack"))];
    let work = Work {
        game: PackGame::Wh3,
        dir: &fixture.dir,
        user_data: &fixture.root,
        data_folder: &fixture.data,
        sources: &unavailable,
        key: &key,
        input: &fixture.input,
        free_space: &|_| Ok(0),
    };
    let lookup = |mods: &[ListedMod], protected: &HashSet<String>| {
        let ids = mods.iter().map(|m| identity(&m.path, m.generated).unwrap()).collect();
        mods_pack(&work, mods, ids, protected, false, &|| false, &|_| {})
    };
    let mods = &fixture.input.listed;
    let empty = HashSet::new();
    assert_eq!(lookup(mods, &empty).unwrap(), Some(Some(MODS_PACK_NAME)));
    let generated = &mods[1].path;
    fs::write(generated, fs::read(generated).unwrap()).unwrap();
    assert_eq!(lookup(mods, &empty).unwrap(), Some(Some(MODS_PACK_NAME)));

    let mut changed = mods.clone();
    changed.reverse();
    assert!(matches!(lookup(&changed, &empty), Err(BuildError::Failed(_))));
    changed = mods.clone();
    changed[0].sharp = true;
    assert!(matches!(lookup(&changed, &empty), Err(BuildError::Failed(_))));
    assert!(matches!(lookup(mods, &HashSet::from(["tex\\free.dds".to_owned()])), Err(BuildError::Failed(_))));

    let bytes = fs::read(generated).unwrap();
    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(generated, changed).unwrap();
    assert!(matches!(lookup(mods, &empty), Err(BuildError::Failed(_))));
    fs::write(generated, bytes).unwrap();
    fs::remove_file(fixture.dir.join(MODS_PACK_NAME)).unwrap();
    assert!(matches!(lookup(mods, &empty), Err(BuildError::Failed(_))));
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn an_empty_plan_is_cached_and_preserves_the_previous_pack_and_record() {
    let mut fixture = Fixture::new("fast-empty");
    fixture.input.listed.iter_mut().for_each(|m| m.sharp = false);
    assert_eq!(fixture.run().mods, Some(MODS_PACK_NAME));
    let (pack_bytes, record) = (fixture.read(MODS_PACK_NAME), fixture.read(MODS_RECORD_NAME));
    let (_, key) = sources(PackGame::Wh3, &fixture.data).unwrap();
    let unavailable = [(Group::Models, fixture.root.join("unavailable.pack"))];
    let work = Work {
        game: PackGame::Wh3,
        dir: &fixture.dir,
        user_data: &fixture.root,
        data_folder: &fixture.data,
        sources: &unavailable,
        key: &key,
        input: &fixture.input,
        free_space: &|_| Ok(0),
    };
    let script = fixture.mod_path("script.pack");
    pack(&script, &vec![("script\\only.lua".to_owned(), b"return true".to_vec())]);
    let mods = [ListedMod { path: script.clone(), generated: false, sharp: false }];
    let lookup = |work: &Work<'_>| {
        let ids = vec![identity(&script, false).unwrap()];
        mods_pack(work, &mods, ids, &HashSet::new(), false, &|| false, &|_| {})
    };
    assert_eq!(lookup(&Work { sources: &[], ..work }).unwrap(), Some(None));
    assert_eq!(lookup(&work).unwrap(), Some(None));
    assert_eq!(fixture.read(MODS_PACK_NAME), pack_bytes);
    assert_eq!(fixture.read(MODS_RECORD_NAME), record);
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn failures_leave_out_only_what_cannot_be_trusted() {
    let mut fixture = Fixture::new("failures");
    // no room: neither the copy of the game's pack nor the mods' pack; the unfiltered one is not listed
    let Step::Done(listing) = fixture.run_with(true, 0) else { panic!() };
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, None, 2), "{listing:?}");

    // a mod that cannot be read, with nothing to protect: the game's pack stays
    fixture.input.listed[0].sharp = false;
    fs::write(fixture.mod_path("workshop.pack"), "not a pack").unwrap();
    let listing = fixture.run();
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, Some(PACK_NAME), 1), "{listing:?}");

    // what must stay sharp cannot be told: nothing at all
    fixture.input.listed[0].sharp = true;
    let listing = fixture.run();
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, None, 1), "{listing:?}");
    fs::remove_dir_all(&fixture.root).unwrap();
}

/// A version 8 model of one part with three vertices, one texture and `vertex` in its geometry.
fn model(texture: &str, vertex: u8) -> Vec<u8> {
    let put = |bytes: &mut Vec<u8>, at: usize, value: usize| {
        bytes[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    };
    let mut material = vec![0u8; 860 + 260];
    material[..2].copy_from_slice(&3u16.to_le_bytes());
    material[2..6].copy_from_slice(b"body");
    put(&mut material, 716, 1);
    let path = format!("tex/{texture}.dds");
    material[864..864 + path.len()].copy_from_slice(path.as_bytes());
    let vertex_offset = 80 + material.len();
    let index_offset = vertex_offset + 3 * 32;
    let mut part = vec![0u8; 80];
    part[..2].copy_from_slice(&65u16.to_le_bytes());
    for (at, value) in [(4, index_offset + 6), (8, vertex_offset), (12, 3), (16, index_offset), (20, 3)] {
        put(&mut part, at, value);
    }
    part.extend(material);
    part.extend([vertex; 3 * 32]);
    part.extend([0; 6]);
    let mut bytes = vec![0u8; 168];
    bytes[..4].copy_from_slice(b"RMV2");
    for (at, value) in [(4, 8), (8, 1), (140, 1), (144, 96), (148, 6), (152, 168)] {
        put(&mut bytes, at, value);
    }
    bytes.extend(part);
    bytes
}

fn scans() -> usize {
    protect::SCANS.get()
}

impl Fixture {
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.dir.join(name)).unwrap()
    }

    /// What a launch leaves in the cache, then what one gives that can take nothing over.
    fn compare_with_a_full_build(&self) {
        let protected = |fixture: &Self| {
            read_cache_file::<Protected>(&fixture.dir, PROTECTED_NAME).map(|p| (p.key, p.paths))
        };
        let results = || (protected(self), self.read(MODS_PACK_NAME), self.read(FILTERED_PACK_NAME));
        let incremental = results();
        fs::remove_dir_all(&self.dir).unwrap();
        self.run();
        assert!(incremental == results(), "a full build gives something else");
    }
}

#[test]
fn a_changed_pack_is_scanned_only_when_the_answer_could_change() {
    let fixture = Fixture::new("fingerprint");
    let (data_mod, workshop) = (fixture.mod_path("data_mod.pack"), fixture.mod_path("workshop.pack"));
    let read = |path: &Path| -> Files {
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        let entries = reader.index().entries.iter().enumerate();
        entries.map(|(at, e)| (e.name.clone(), reader.read_payload(at, 1 << 30).unwrap())).collect()
    };
    let (own, shrunk) = (read(&data_mod), read(&workshop));
    let with = |files: &Files, name: &str, data: Vec<u8>| {
        let mut files = files.clone();
        match files.iter_mut().find(|(existing, _)| existing == name) {
            Some(found) => found.1 = data,
            None => files.push((name.to_owned(), data)),
        }
        files
    };
    let part = "m\\part.rigid_model_v2";
    let mut shrunk = with(&shrunk, part, model("free", 1));
    pack(&workshop, &shrunk);
    let mut own = with(&own, part.replace("part", "data").as_str(), model("own", 1));
    pack(&data_mod, &own);
    fixture.run();

    // whether writing these files to the pack and launching scanned
    let scanned = |path: &Path, files: &Files| {
        let before = scans();
        pack(path, files);
        fixture.run();
        scans() - before
    };
    assert_eq!(scanned(&workshop, &shrunk), 0);
    // a texture's pixels
    let mut pixels = dds(256);
    *pixels.last_mut().unwrap() ^= 1;
    shrunk = with(&shrunk, "tex\\free.dds", pixels);
    assert_eq!(scanned(&workshop, &shrunk), 0);
    // a model's geometry, in either kind of pack
    shrunk = with(&shrunk, part, model("free", 2));
    assert_eq!(scanned(&workshop, &shrunk), 0);
    own = with(&own, "m\\data.rigid_model_v2", model("own", 2));
    assert_eq!(scanned(&data_mod, &own), 0);
    // a file the scan does not read
    shrunk.push(("script\\a.lua".to_owned(), vec![1]));
    assert_eq!(scanned(&workshop, &shrunk), 0);
    fixture.compare_with_a_full_build();

    // the textures a model names
    shrunk = with(&shrunk, part, model("stat", 2));
    assert_eq!(scanned(&workshop, &shrunk), 1);
    own = with(&own, "m\\data.rigid_model_v2", model("prop", 2));
    assert_eq!(scanned(&data_mod, &own), 1);
    // a material
    let material = wsmodel("new", &["shared", "ws", "own", "free"]).pop().unwrap();
    own = with(&own, &material.0, material.1);
    assert_eq!(scanned(&data_mod, &own), 1);
    // a unit table
    let row = table("main_units", "!stats", &[&[("unit", "chg"), ("land_unit", "chg")]]);
    own = with(&own, &row.0, row.1);
    assert_eq!(scanned(&data_mod, &own), 1);
    // a new visual file
    shrunk = with(&shrunk, "tex\\more.dds", dds(256));
    assert_eq!(scanned(&workshop, &shrunk), 1);
    // a model that cannot be read, another such, and the mended one
    shrunk = with(&shrunk, part, vec![1, 2, 3]);
    assert_eq!(scanned(&workshop, &shrunk), 1);
    shrunk = with(&shrunk, part, vec![4, 5, 6]);
    assert_eq!(scanned(&workshop, &shrunk), 1);
    shrunk = with(&shrunk, part, model("stat", 2));
    assert_eq!(scanned(&workshop, &shrunk), 1);
    fixture.compare_with_a_full_build();

    // only the date changed: nothing is scanned, and the next launch reads nothing
    let before = scans();
    let file = fs::File::options().write(true).open(&workshop).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
    drop(file);
    assert_eq!(fixture.run_with(false, u64::MAX), Step::NeedsBuild);
    fixture.run();
    assert!(matches!(fixture.run_with(false, u64::MAX), Step::Done(_)));
    assert_eq!(scans(), before);
    fs::remove_dir_all(&fixture.root).unwrap();
}

#[test]
fn a_damaged_record_or_pack_gives_a_full_build_and_a_cancel_keeps_the_previous_one() {
    let fixture = Fixture::new("record");
    fixture.run();
    let workshop = fixture.mod_path("workshop.pack");
    let mut pixels = dds(256);
    let mut edit = || {
        pixels[128] ^= 1;
        let mut files: Files = ["ws", "free", "stat"].map(texture).into();
        files[1].1 = pixels.clone();
        pack(&workshop, &files);
    };
    let damage: [&dyn Fn(); 5] = [
        &|| fs::remove_file(fixture.dir.join(MODS_RECORD_NAME)).unwrap(),
        &|| fs::write(fixture.dir.join(MODS_RECORD_NAME), "{").unwrap(),
        &|| {
            let mut record: ModsRecord = read_cache_file(&fixture.dir, MODS_RECORD_NAME).unwrap();
            record.key = "other".to_owned();
            // would be copied if the record were used
            record.record.entries.iter_mut().for_each(|made| made.skipped = Some("cloth".to_owned()));
            write_cache_file(&fixture.dir, MODS_RECORD_NAME, &record).unwrap();
        },
        &|| {
            let bytes = fixture.read(MODS_PACK_NAME);
            fs::write(fixture.dir.join(MODS_PACK_NAME), &bytes[..bytes.len() - 1]).unwrap();
        },
        &|| fs::remove_file(fixture.dir.join(MODS_PACK_NAME)).unwrap(),
    ];
    for damage in damage {
        damage();
        edit();
        fixture.run();
        assert_eq!(fixture.textures(MODS_PACK_NAME), ["free", "stat"]);
        fixture.compare_with_a_full_build();
    }

    // canceled while the new pack is written
    let kept = || {
        let meta = read_meta(&fixture.dir).unwrap();
        (meta.mods, fixture.read(MODS_PACK_NAME), fixture.read(MODS_RECORD_NAME))
    };
    let before = kept();
    edit();
    let (packs, key) = sources(PackGame::Wh3, &fixture.data).unwrap();
    let user_data = fixture.root.join("userdata");
    let work = Work {
        game: PackGame::Wh3,
        dir: &fixture.dir,
        user_data: &user_data,
        data_folder: &fixture.data,
        sources: &packs,
        key: &key,
        input: &fixture.input,
        free_space: &|_| Ok(u64::MAX),
    };
    let canceled = pass(&work, true, &|| fixture.dir.join(SPOOL_TEMP).exists(), &|_| {});
    assert!(matches!(canceled, Err(BuildError::Canceled)));
    assert!(kept() == before);
    assert!(!fixture.dir.join(MODS_PACK_TEMP).exists() && !fixture.dir.join(SPOOL_TEMP).exists());
    fixture.run();
    fixture.compare_with_a_full_build();
    fs::remove_dir_all(&fixture.root).unwrap();
}

/// A copy of the pack at `path` with the payload of one entry replaced, the order of the entries kept.
fn replace_entry(path: &Path, at: usize, data: Vec<u8>) {
    let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
    let index = reader.index();
    let entries: Vec<PackWriteEntry> = (0..index.entries.len())
        .map(|i| match i == at {
            true => PackWriteEntry::buffer(index.entries[i].name.clone(), data.clone(), false),
            false => PackWriteEntry::from_index_entry(index, i),
        })
        .collect();
    let next = path.with_extension("edited");
    write_raw_pack(&next.to_string_lossy(), &entries, &PackWriteMetadata::from_index(index)).unwrap();
    drop(reader);
    fs::rename(next, path).unwrap();
}

/// Changes the first entry `change` accepts in the first of `packs` that has one.
fn edit_an_entry(packs: &[PathBuf], extension: &str, change: impl Fn(&mut Vec<u8>) -> bool) -> String {
    for path in packs {
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).unwrap();
        for (at, entry) in reader.index().entries.iter().enumerate() {
            if !entry.name.to_lowercase().ends_with(extension) {
                continue;
            }
            let Ok(mut data) = reader.read_payload(at, 1 << 30) else { continue };
            if change(&mut data) {
                let name = format!("{} in {}", entry.name, path.display());
                drop(reader);
                replace_entry(path, at, data);
                return name;
            }
        }
    }
    panic!("no {extension} to edit");
}

/// Times launches with real mods. `WHMM_LOW_DETAIL_DATA`: the game's data folder (read only). `WHMM_LOW_DETAIL_MODS`: a
/// folder of mod packs, which are copied before anything is done with them. `WHMM_LOW_DETAIL_OUT`: a scratch folder.
/// `WHMM_LOW_DETAIL_SHARP` (optional): the names, comma separated, of the packs kept sharp as data mods are; without
/// it the first by name.
#[test]
#[ignore = "needs the game and mods"]
fn time_launches_with_real_mods() {
    let var = |name: &str| PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("set {name}")));
    let (data, source, out) =
        (var("WHMM_LOW_DETAIL_DATA"), var("WHMM_LOW_DETAIL_MODS"), var("WHMM_LOW_DETAIL_OUT"));
    fs::create_dir_all(&out).unwrap();
    let run = out.join(format!("run-{}", std::process::id()));
    fs::create_dir(&run).unwrap();
    assert!(!run.canonicalize().unwrap().starts_with(data.canonicalize().unwrap()), "scratch inside the game");
    let mods = run.join("mods");
    fs::create_dir(&mods).unwrap();
    let mut copies: Vec<PathBuf> = fs::read_dir(&source)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pack")))
        .map(|path| {
            let copy = mods.join(path.file_name().unwrap());
            fs::copy(&path, &copy).unwrap();
            copy
        })
        .collect();
    copies.sort();
    let sharp = std::env::var("WHMM_LOW_DETAIL_SHARP").ok();
    let listed: Vec<ListedMod> = copies
        .iter()
        .enumerate()
        .map(|(at, path)| {
            let name = path.file_name().unwrap().to_string_lossy();
            let sharp = match &sharp {
                Some(names) => names.split(',').any(|wanted| wanted.trim().eq_ignore_ascii_case(&name)),
                None => at == 0,
            };
            ListedMod { path: path.clone(), sharp, generated: false }
        })
        .collect();
    let shrunk: Vec<PathBuf> = listed.iter().filter(|m| !m.sharp).map(|m| m.path.clone()).collect();
    let sharp: Vec<PathBuf> = listed.iter().filter(|m| m.sharp).map(|m| m.path.clone()).collect();
    let user_data = run.join("userdata");
    let dir = user_data.join(CACHE_DIR);
    let input = ModsInput { listed, shrink_mods: true, ..Default::default() };
    let (packs, key) = sources(PackGame::Wh3, &data).unwrap();
    let work = Work {
        game: PackGame::Wh3,
        dir: &dir,
        user_data: &user_data,
        data_folder: &data,
        sources: &packs,
        key: &key,
        input: &input,
        free_space: &crate::mod_file_actions::free_bytes,
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(super::super::build_threads(threads)).build().unwrap();
    // as a launch does it: a look without building, then the build if one is needed
    let launch = |label: &str| {
        let started = std::time::Instant::now();
        let mut step = pass(&work, false, &|| false, &|_| {}).unwrap().step;
        if step == Step::NeedsBuild {
            step = pool.install(|| pass(&work, true, &|| false, &|_| {})).unwrap().step;
        }
        println!("{label}: {:?} {step:?}", started.elapsed());
    };
    let base = Work { input: &ModsInput::default(), ..work };
    let started = std::time::Instant::now();
    pool.install(|| pass(&base, true, &|| false, &|_| {})).unwrap();
    println!("the game's pack alone: {:?}", started.elapsed());
    launch("first build");
    launch("unchanged");
    let edited = edit_an_entry(&shrunk, ".dds", |data| {
        // the last byte of the smallest mip level
        data.len() > 128 && data.last_mut().map(|byte| *byte ^= 1).is_some()
    });
    println!("edited {edited}");
    launch("after changing one texture");
    let edited = edit_an_entry(&shrunk, ".rigid_model_v2", |data| {
        let u32_at = |data: &[u8], at: usize| {
            data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
        };
        // a bit of the first vertex of the first part of the first LOD
        let Some(part) = u32_at(data, 152).filter(|_| data.starts_with(b"RMV2")) else { return false };
        let Some(vertices) = u32_at(data, part + 8) else { return false };
        data.get_mut(part + vertices).map(|byte| *byte ^= 1).is_some()
    });
    println!("edited {edited}");
    launch("after changing one model's geometry");
    let edited = edit_an_entry(&shrunk, ".rigid_model_v2", |data| data.last_mut().map(|byte| *byte ^= 1).is_some());
    println!("edited {edited}");
    for name in [PROTECTED_NAME, MODS_RECORD_NAME] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    launch("after such a change, with nothing to take over");
    for extension in [".dds", ".rigid_model_v2"] {
        let edited = edit_an_entry(&sharp, extension, |data| data.last_mut().map(|byte| *byte ^= 1).is_some());
        println!("edited {edited}");
        launch("after such a change in a sharp mod");
    }
    fs::remove_file(dir.join(PROTECTED_NAME)).unwrap();
    launch("scanning again, as any change in a mod once did");
    println!("left in {}", run.display());
}
