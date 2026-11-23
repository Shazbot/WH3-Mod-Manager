use super::*;

fn w32(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}
fn wstr(out: &mut Vec<u8>, s: &str) {
    w32(out, s.len() as u32);
    out.extend(s.as_bytes());
}
fn front(out: &mut Vec<u8>, previous: &str, name: &str) {
    let (p, n): (Vec<u16>, Vec<u16>) = (previous.encode_utf16().collect(), name.encode_utf16().collect());
    let mut shared = p.iter().zip(&n).take_while(|(a, b)| a == b).count();
    if shared > 0 && (0xd800..=0xdbff).contains(&p[shared - 1]) {
        shared -= 1;
    }
    w32(out, shared as u32);
    wstr(out, &String::from_utf16_lossy(&n[shared..]));
}

/// `files`: (name, size, compressed). Mirrors `encodeVanillaPackFilesCache` for one expanded record.
fn expanded(path: &str, size: u64, mtime: f64, header: &[u8], deps: &[&str], first_start: u64, files: &[(&str, u32, bool)]) -> Vec<u8> {
    let mut r = Vec::new();
    wstr(&mut r, path);
    r.extend(size.to_le_bytes());
    r.extend(mtime.to_le_bytes());
    w32(&mut r, header.len() as u32);
    r.extend(header);
    r.extend((-5i32).to_le_bytes());
    w32(&mut r, 7);
    w32(&mut r, 9);
    w32(&mut r, files.len() as u32);
    w32(&mut r, 2);
    r.extend([0xaa, 0xbb]);
    w32(&mut r, deps.len() as u32);
    for d in deps {
        wstr(&mut r, d);
    }
    w32(&mut r, files.len() as u32);
    w32(&mut r, files.iter().filter(|f| !f.0.to_lowercase().ends_with(".wem")).count() as u32);
    r.extend(first_start.to_le_bytes());
    let mut previous = "";
    for (name, file_size, compressed) in files {
        front(&mut r, previous, name);
        w32(&mut r, *file_size);
        r.push(u8::from(*compressed));
        previous = name;
    }
    r
}

fn names_only(path: &str, size: u64, mtime: f64, names: &[&str]) -> Vec<u8> {
    let mut r = Vec::new();
    wstr(&mut r, path);
    r.extend(size.to_le_bytes());
    r.extend(mtime.to_le_bytes());
    w32(&mut r, names.len() as u32);
    let mut previous = "";
    for n in names {
        front(&mut r, previous, n);
        previous = n;
    }
    r
}

fn file(records: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"WVFC".to_vec();
    w32(&mut out, 4);
    w32(&mut out, records.len() as u32);
    for (kind, record) in records {
        out.push(*kind);
        w32(&mut out, record.len() as u32);
        out.extend(record);
    }
    out
}

fn sample() -> Vec<u8> {
    file(&[
        (1, expanded("C:\\g\\data.pack", 1000, 1700000000000.5, &[1, 2, 3], &["dep.pack"], 100, &[("a.txt", 10, false), ("a.wem", 5, true), ("b\\c.TXT", 20, true), ("\u{1f600}x", 1, false), ("\u{1f600}y", 2, false)])),
        (2, names_only("C:\\mods\\legacy.pack", 5, 0.0, &["x", "xy", "z"])),
        (1, expanded("C:\\g\\empty.pack", 0, 1.0, &[], &[], 0, &[])),
    ])
}

#[test]
fn directory_and_records_decode() {
    let cache = VanillaPackFilesCache::open_bytes(sample()).expect("opens");
    let packs: Vec<(&str, f64, f64, bool)> = cache.records().iter().map(|r| (r.pack_path.as_str(), r.size, r.last_changed_local, r.has_expanded_index)).collect();
    assert_eq!(packs, [("C:\\g\\data.pack", 1000.0, 1700000000000.5, true), ("C:\\mods\\legacy.pack", 5.0, 0.0, false), ("C:\\g\\empty.pack", 0.0, 1.0, true)]);
    assert_eq!(cache.total_file_count(), 5 + 3);

    let Entry::Expanded(e) = cache.decode_record(cache.find_record("C:\\g\\data.pack").unwrap()).unwrap() else { panic!("expanded") };
    assert_eq!((e.header.as_slice(), e.byte_mask, e.ref_file_count, e.pack_file_index_size, e.pack_file_count), (&[1u8, 2, 3][..], -5, 7, 9, 5));
    assert_eq!(e.header_buffer, [0xaa, 0xbb]);
    assert_eq!(e.dependency_packs, ["dep.pack"]);
    let files: Vec<(&str, u32, f64, bool)> = e.packed_files.iter().map(|f| (f.name.as_str(), f.file_size, f.start_pos, f.is_compressed)).collect();
    assert_eq!(files, [("a.txt", 10, 100.0, false), ("a.wem", 5, 110.0, true), ("b\\c.TXT", 20, 115.0, true), ("\u{1f600}x", 1, 135.0, false), ("\u{1f600}y", 2, 136.0, false)]);

    let Entry::NamesOnly(n) = cache.decode_record(cache.find_record("C:\\mods\\legacy.pack").unwrap()).unwrap() else { panic!("names only") };
    assert_eq!(n.packed_file_names, ["x", "xy", "z"]);

    let Entry::Expanded(empty) = cache.decode_record(cache.find_record("c:/g/EMPTY.pack").unwrap()).unwrap() else { panic!("expanded") };
    assert!(empty.packed_files.is_empty());
    assert!(cache.find_record("C:\\g\\none.pack").is_none());

    let all = cache.decode_all().expect("full decode");
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].0, "C:\\g\\data.pack");
}

#[test]
fn directory_rules() {
    let good = sample();
    assert!(VanillaPackFilesCache::open_bytes(good.clone()).is_ok());
    for cut in [0, 3, 8, 11, 20, good.len() - 1] {
        assert!(VanillaPackFilesCache::open_bytes(good[..cut].to_vec()).is_err(), "cut {cut}");
    }
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(VanillaPackFilesCache::open_bytes(trailing).is_err());
    let mut version = good.clone();
    version[4] = 3;
    assert!(VanillaPackFilesCache::open_bytes(version).is_err());
    let mut kind = good.clone();
    kind[12] = 3;
    assert!(VanillaPackFilesCache::open_bytes(kind).is_err());
    let mut too_many = good.clone();
    too_many[8..12].copy_from_slice(&100_001u32.to_le_bytes());
    assert!(VanillaPackFilesCache::open_bytes(too_many).is_err());
    // a non-finite double in the first record
    let record = expanded("p", 1, 1.0, &[], &[], 0, &[]);
    let mut bad = file(&[(1, record)]);
    let at = 4 + 4 + 4 + 1 + 4 + 4 + 1 + 8;
    bad[at..at + 8].copy_from_slice(&f64::NAN.to_le_bytes());
    assert!(VanillaPackFilesCache::open_bytes(bad).is_err());
    // a size above 2^53 - 1
    let mut huge = file(&[(1, expanded("p", 1, 1.0, &[], &[], 0, &[]))]);
    let at = 4 + 4 + 4 + 1 + 4 + 4 + 1;
    huge[at..at + 8].copy_from_slice(&(1u64 << 53).to_le_bytes());
    assert!(VanillaPackFilesCache::open_bytes(huge).is_err());
}

#[test]
fn duplicate_pack_paths_replace_in_the_first_position() {
    let bytes = file(&[(2, names_only("a", 1, 1.0, &["x"])), (2, names_only("b", 1, 1.0, &["y"])), (2, names_only("a", 2, 2.0, &["z"]))]);
    let cache = VanillaPackFilesCache::open_bytes(bytes).unwrap();
    assert_eq!(cache.records().iter().map(|r| (r.pack_path.as_str(), r.size)).collect::<Vec<_>>(), [("a", 2.0), ("b", 1.0)]);
    let all = cache.decode_all().unwrap();
    assert_eq!(all.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["a", "b"]);
}

#[test]
fn damaged_records_are_rejected_not_the_directory() {
    // non-contiguous is a writer rule; the reader accepts any sizes. A bad compression flag only fails the decode.
    let mut bytes = file(&[(1, expanded("p", 1, 1.0, &[], &[], 0, &[("a", 3, false)]))]);
    let last = bytes.len() - 1;
    bytes[last] = 2;
    let cache = VanillaPackFilesCache::open_bytes(bytes).expect("directory does not read the files");
    assert!(cache.decode_record(&cache.records()[0]).is_err());
    assert!(cache.decode_all().is_none());
}

#[test]
fn front_coded_prefix_longer_than_previous_is_rejected() {
    let mut bytes = file(&[(2, names_only("p", 1, 1.0, &["ab", "abc"]))]);
    // the second name's prefix length is the u32 before its suffix: set it to 5 (> 2 code units)
    let at = bytes.len() - 4 - 1 - 4;
    bytes[at..at + 4].copy_from_slice(&5u32.to_le_bytes());
    let cache = VanillaPackFilesCache::open_bytes(bytes).unwrap();
    assert!(cache.decode_record(&cache.records()[0]).is_err());
}
