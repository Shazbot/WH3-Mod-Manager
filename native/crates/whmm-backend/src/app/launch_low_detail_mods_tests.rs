use std::sync::atomic::{AtomicUsize, Ordering};

use whmm_automation::tables::bundled_schema;
use whmm_core::db::{encode_db_table, CellValue, DbHeader, FieldType};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

use super::super::{pass, sources, CACHE_DIR};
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
    let folder = format!("{table}_tables");
    let version = &bundled_schema().versions(&folder).unwrap()[0];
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
            .map(|(name, is_data)| ListedMod { path: mods.join(name), data: is_data, generated: false })
            .into();
        let input = ModsInput { listed, shrink_mods: true, skip_data_mods: true, ..Default::default() };
        let dir = root.join("userdata").join(CACHE_DIR);
        Self { root, data, dir, input }
    }

    fn run_with(&self, may_build: bool, free: u64) -> Step {
        let (packs, key) = sources(&self.data).unwrap();
        let user_data = self.root.join("userdata");
        let work = Work {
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
fn the_sub_options() {
    let mut fixture = Fixture::new("options");
    fixture.input.skip_data_mods = false;
    assert_eq!(fixture.run(), Listing { mods: Some(MODS_PACK_NAME), base: Some(PACK_NAME), warnings: Vec::new() });
    assert_eq!(fixture.textures(MODS_PACK_NAME), ["free", "own", "stat", "ws"]);

    fixture.input.skip_data_mods = true;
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
fn failures_leave_out_only_what_cannot_be_trusted() {
    let mut fixture = Fixture::new("failures");
    // no room: neither the copy of the game's pack nor the mods' pack; the unfiltered one is not listed
    let Step::Done(listing) = fixture.run_with(true, 0) else { panic!() };
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, None, 2), "{listing:?}");

    // a mod that cannot be read, with nothing to protect: the game's pack stays
    fixture.input.skip_data_mods = false;
    fs::write(fixture.mod_path("workshop.pack"), "not a pack").unwrap();
    let listing = fixture.run();
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, Some(PACK_NAME), 1), "{listing:?}");

    // what must stay sharp cannot be told: nothing at all
    fixture.input.skip_data_mods = true;
    let listing = fixture.run();
    assert_eq!((listing.mods, listing.base, listing.warnings.len()), (None, None, 1), "{listing:?}");
    fs::remove_dir_all(&fixture.root).unwrap();
}
