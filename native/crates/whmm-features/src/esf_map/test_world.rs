//! Hand-made inputs for the campaign map tests: a tiny CBAB writer, startpos and map_data files, TGA, DDS, PPD and
//! pack builders, and a temp "game folder". Compiled for tests and the `test-support` feature (the backend's tests).
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use whmm_core::pack::PackGame;

pub fn dds_header(width: u32, height: u32, four_cc: &[u8; 4], mips: u32) -> Vec<u8> {
    let mut h = vec![0u8; 128];
    h[0..4].copy_from_slice(b"DDS ");
    h[4..8].copy_from_slice(&124u32.to_le_bytes());
    h[12..16].copy_from_slice(&height.to_le_bytes());
    h[16..20].copy_from_slice(&width.to_le_bytes());
    h[28..32].copy_from_slice(&mips.to_le_bytes());
    h[76..80].copy_from_slice(&32u32.to_le_bytes());
    h[80..84].copy_from_slice(&4u32.to_le_bytes());
    h[84..88].copy_from_slice(four_cc);
    h
}


fn cauleb(value: usize) -> Vec<u8> {
    let mut digits = vec![(value % 128) as u8];
    let mut rest = value / 128;
    while rest > 0 {
        digits.insert(0, ((rest % 128) as u8) | 0x80);
        rest /= 128;
    }
    digits
}

/// A tiny CBAB writer: full record headers, ascii ids from a string table.
#[derive(Default)]
pub struct Esf {
    names: Vec<String>,
    strings: Vec<(u32, String)>,
}

impl Esf {
    pub fn ascii(&mut self, text: &str) -> Vec<u8> {
        let id = match self.strings.iter().find(|(_, t)| t == text) {
            Some((id, _)) => *id,
            None => {
                let id = self.strings.len() as u32 + 1;
                self.strings.push((id, text.to_string()));
                id
            }
        };
        let mut out = vec![0x0f];
        out.extend_from_slice(&id.to_le_bytes());
        out
    }
    pub fn u32(v: u32) -> Vec<u8> {
        let mut out = vec![0x08];
        out.extend_from_slice(&v.to_le_bytes());
        out
    }
    pub fn u16(v: u16) -> Vec<u8> {
        let mut out = vec![0x07];
        out.extend_from_slice(&v.to_le_bytes());
        out
    }
    pub fn u8(v: u8) -> Vec<u8> {
        vec![0x06, v]
    }
    pub fn coord(x: f32, y: f32) -> Vec<u8> {
        let mut out = vec![0x0c];
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out
    }
    pub fn array(bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![0x46];
        out.extend(cauleb(bytes.len()));
        out.extend_from_slice(bytes);
        out
    }
    pub fn record(&mut self, name: &str, children: &[Vec<u8>]) -> Vec<u8> {
        let index = match self.names.iter().position(|n| n == name) {
            Some(i) => i,
            None => {
                self.names.push(name.to_string());
                self.names.len() - 1
            }
        };
        let body: Vec<u8> = children.concat();
        let mut out = vec![0x80 | 0x20];
        out.extend_from_slice(&(index as u16).to_le_bytes());
        out.push(0);
        out.extend(cauleb(body.len()));
        out.extend(body);
        out
    }
    pub fn file(&self, root: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for v in [0xabcbu32, 7, 1234, 16 + root.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(root);
        out.extend_from_slice(&(self.names.len() as u16).to_le_bytes());
        for name in &self.names {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(self.strings.len() as u32).to_le_bytes());
        for (id, text) in &self.strings {
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(&id.to_le_bytes());
        }
        out
    }
}

pub struct Region<'a> {
    pub index: u32,
    pub key: &'a str,
    pub owner: &'a str,
    pub slots: &'a [(&'a str, &'a str)],
    pub building: &'a str,
}

/// An (uncompressed) startpos: the campaign identity and the regions.
pub fn startpos(campaign: &str, map: &str, regions: &[Region]) -> Vec<u8> {
    let mut e = Esf::default();
    let identity = {
        let (c, m) = (e.ascii(campaign), e.ascii(map));
        e.record("CAMPAIGN_PREOPEN_MAP_INFO", &[c, m])
    };
    let mut region_records = Vec::new();
    for region in regions {
        let mut slots = Vec::new();
        for (n, (template, kind)) in region.slots.iter().enumerate() {
            let strings = vec![e.ascii(&format!("{}:{n}", region.key)), e.ascii(template), e.ascii(kind)];
            let building = {
                let b = e.ascii(region.building);
                e.record("BUILDING_BASE", &[b])
            };
            let mut children = strings;
            children.push(building);
            slots.push(e.record("REGION_SLOT", &children));
        }
        let slot_array = e.record("REGION_SLOT_ARRAY", &slots);
        let container = e.record("SLOT_CONTAINER", &[slot_array]);
        let settlement = {
            let strings = vec![e.ascii(&format!("settlement:{}", region.key)), e.ascii(""), e.ascii("settlement_major_1"), e.ascii("")];
            e.record("SETTLEMENT", &strings)
        };
        let mut children = vec![Esf::u32(region.index), e.ascii(region.key), e.ascii(region.owner), e.ascii("sc_x"), e.ascii(""), e.ascii(region.owner), e.ascii("")];
        children.push(settlement);
        children.push(container);
        region_records.push(e.record("REGION", &children));
    }
    let regions_array = e.record("REGIONS_ARRAY", &region_records);
    let root = e.record("CAMPAIGN_STARTPOS", &[identity, regions_array]);
    e.file(&root)
}

/// A map_data.esf of a 4x2 grid (left half one token, right half another) with two region centres.
pub fn map_data_region_areas(left: &str, right: &str) -> Vec<u8> {
    let mut e = Esf::default();
    let mut payload = Vec::new();
    for y in 0..2 {
        for x in 0..4 {
            let _ = y;
            payload.extend_from_slice(if x < 2 { &[1, 2, 3, 4, 5, 6] } else { &[9, 8, 7, 6, 5, 4] });
        }
    }
    let hex = e.record("HEX_MAP_DATA", &[Esf::u16(4), Esf::u16(2), Esf::array(&payload)]);
    let mut centres = Vec::new();
    for (index, key, cx, cy) in [(1u32, left, 1u16, 0u16), (2, right, 3, 1)] {
        let index_record = e.record("REGION_INDEX", &[Esf::u32(index)]);
        let area = e.record("REGION_AREA_DATA", &[Esf::u8(0), Esf::u16(10), Esf::u16(0), Esf::u16(0), Esf::u16(0), Esf::u16(0), Esf::u16(cx), Esf::u16(cy), Esf::u32(10)]);
        let key = e.ascii(key);
        centres.push(e.record("REGION_DATA", &[index_record, key, area]));
    }
    let regions = e.record("REGION_MANAGER", &centres);
    let root = e.record("MAP", &[hex, regions]);
    e.file(&root)
}

/// A map_data.esf for the lookup path: THEATRE bounds and REGION_KEYS settlement points, plus the (unused) hex data.
pub fn map_data_theatre(points: &[(&str, f32, f32)]) -> Vec<u8> {
    let mut e = Esf::default();
    let payload = vec![0u8; 6 * 2];
    let hex = e.record("HEX_MAP_DATA", &[Esf::u16(2), Esf::u16(1), Esf::array(&payload)]);
    let mut keys = Vec::new();
    for (key, x, y) in points {
        keys.push(e.ascii(key));
        keys.push(Esf::coord(*x, *y));
    }
    let region_keys = e.record("REGION_KEYS", &keys);
    let theatre = e.record("THEATRE", &[Esf::coord(0.0, 0.0), Esf::coord(100.0, 100.0), region_keys]);
    let root = e.record("MAP", &[hex, theatre]);
    e.file(&root)
}

/// An 8 bit colour mapped TGA, origin at the bottom.
pub fn lookup_tga(width: u16, height: u16, ids: &[u8]) -> Vec<u8> {
    let mut tga = vec![0u8; 18];
    tga[1] = 1;
    tga[2] = 1;
    tga[5] = 1;
    tga[7] = 24;
    tga[12..14].copy_from_slice(&width.to_le_bytes());
    tga[14..16].copy_from_slice(&height.to_le_bytes());
    tga[16] = 8;
    tga.extend_from_slice(&[0, 0, 0]);
    tga.extend_from_slice(ids);
    tga
}

pub fn dds(colour0: u16) -> Vec<u8> {
    let mut dds = dds_header(4, 4, b"DXT1", 1);
    dds.extend_from_slice(&colour0.to_le_bytes());
    dds.extend_from_slice(&colour0.to_le_bytes());
    dds.extend_from_slice(&0u32.to_le_bytes());
    dds
}

pub fn pack(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut index = Vec::new();
    for (name, payload) in entries {
        index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut out = b"PFH5".to_vec();
    for n in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for (_, payload) in entries {
        out.extend_from_slice(payload);
    }
    out
}

pub struct World {
    pub dir: PathBuf,
    pub data: String,
}

impl World {
    pub fn new(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-esfmap-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = dir.join("data");
        std::fs::create_dir_all(data.join("campaigns")).unwrap();
        World { data: data.to_string_lossy().into_owned(), dir }
    }
    pub fn write(&self, relative: &str, bytes: &[u8]) -> String {
        let path = self.dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }
    pub fn path(&self, relative: &str) -> String {
        Path::new(&self.dir).join(relative).to_string_lossy().into_owned()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn unused() -> AtomicBool {
    AtomicBool::new(false)
}

pub fn game() -> PackGame {
    PackGame::Wh3
}

pub use super::loader::collect_vanilla_startpos_candidates as vanilla_startpos;
