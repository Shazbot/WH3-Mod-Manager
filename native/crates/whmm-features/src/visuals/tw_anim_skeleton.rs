//! `src/visuals/twAnimSkeleton.ts`: the bone names, parents and first-frame local transforms of a Total War `.anim`
//! (versions 4 to 8), and the tech animation fallback.
//!
//! The reader copies `DataView`/`subarray` behaviour, because the TypeScript has no bounds checks of its own:
//! a read outside the buffer fails with V8's `Offset is outside the bounds of the DataView`, a string length is a signed
//! i16 whose cursor move can go backwards, and `subarray` clamps and treats negative indexes as relative to the end.
//! `Math.hypot` is V8's algorithm (`v8_hypot`), not `f64::hypot`.
use serde::Serialize;
use whmm_core::js::lower;

type Vec3 = [f64; 3];
type Vec4 = [f64; 4];

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct TwAnimBone {
    pub name: String,
    pub parent: i32,
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
}

const OUT_OF_BOUNDS: &str = "Offset is outside the bounds of the DataView";
/// A corrupt file can make the cursor loop in place (a negative string length) while a count says millions of
/// entries; the TypeScript then runs out of memory. Reads past this budget fail instead.
const READ_BUDGET: u32 = 1 << 22;

type Res<T> = Result<T, String>;

struct Reader<'a> {
    data: &'a [u8],
    offset: i64,
    reads: u32,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Res<[u8; N]> {
        self.reads += 1;
        if self.reads > READ_BUDGET {
            return Err("Animation file is corrupt".to_string());
        }
        let start = usize::try_from(self.offset).map_err(|_| OUT_OF_BOUNDS.to_string())?;
        let bytes = self.data.get(start..start + N).ok_or_else(|| OUT_OF_BOUNDS.to_string())?;
        self.offset += N as i64;
        Ok(bytes.try_into().expect("length N"))
    }

    fn u32(&mut self) -> Res<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> Res<i32> {
        self.take::<4>().map(i32::from_le_bytes)
    }
    fn i16(&mut self) -> Res<i16> {
        self.take::<2>().map(i16::from_le_bytes)
    }
    fn i8(&mut self) -> Res<i8> {
        self.take::<1>().map(|b| b[0] as i8)
    }
    fn f32(&mut self) -> Res<f32> {
        self.take::<4>().map(f32::from_le_bytes)
    }

    /// An i16 length, then `TextDecoder("utf-8").decode(data.subarray(offset, offset + length))`.
    fn string(&mut self) -> Res<String> {
        let length = i64::from(self.i16()?);
        let size = self.data.len() as i64;
        let resolve = |index: i64| if index < 0 { (size + index).max(0) } else { index.min(size) };
        let (begin, end) = (resolve(self.offset), resolve(self.offset + length));
        let bytes = if end > begin { &self.data[begin as usize..end as usize] } else { &[][..] };
        self.offset += length;
        // The decoder drops one leading byte order mark and replaces invalid sequences with U+FFFD.
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

const SHORT_SCALE: f64 = 1.0 / 32767.0;

fn read_float_vec3(reader: &mut Reader) -> Res<Vec3> {
    Ok([f64::from(reader.f32()?), f64::from(reader.f32()?), f64::from(reader.f32()?)])
}

fn read_short_quat(reader: &mut Reader) -> Res<Vec4> {
    Ok([
        f64::from(reader.i16()?) * SHORT_SCALE,
        f64::from(reader.i16()?) * SHORT_SCALE,
        f64::from(reader.i16()?) * SHORT_SCALE,
        f64::from(reader.i16()?) * SHORT_SCALE,
    ])
}

/// V8's `Math.hypot` (`math.tq`): scale by the largest magnitude and sum the squares with Kahan compensation.
pub fn v8_hypot(values: &[f64]) -> f64 {
    let mut max = 0.0f64;
    let mut nan = false;
    for &v in values {
        if v.is_nan() {
            nan = true;
        } else if v.abs() > max {
            max = v.abs();
        }
    }
    if max == f64::INFINITY {
        return f64::INFINITY;
    }
    if nan {
        return f64::NAN;
    }
    if max == 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut compensation = 0.0f64;
    for &v in values {
        let n = v.abs() / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

fn normalize_quat(q: Vec4) -> Vec4 {
    let length = v8_hypot(&q);
    if length > 1e-6 {
        [q[0] / length, q[1] / length, q[2] / length, q[3] / length]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

#[derive(Default)]
struct Frame {
    translations: Vec<Vec3>,
    rotations: Vec<Vec4>,
}

struct Range<T> {
    min: T,
    max: T,
}

fn missing_range() -> String {
    "Cannot read properties of undefined (reading 'max')".to_string()
}

/// `readFrameV8`: a frame lists only the bones whose bit rate matches, in bone order.
fn read_frame_v8(
    reader: &mut Reader,
    translation_rates: &[i8],
    rotation_rates: &[i8],
    is_dynamic: bool,
    translation_ranges: &[Range<Vec3>],
    rotation_ranges: &[Range<Vec4>],
) -> Res<Frame> {
    let mut frame = Frame::default();
    for (bone, &rate) in translation_rates.iter().enumerate() {
        let bits = if is_dynamic { i32::from(rate) } else { -i32::from(rate) };
        if bits == 12 {
            frame.translations.push(read_float_vec3(reader)?);
        } else if bits == 3 {
            let range = translation_ranges.get(bone);
            let raw =
                [f64::from(reader.i8()?) / 127.0, f64::from(reader.i8()?) / 127.0, f64::from(reader.i8()?) / 127.0];
            let range = range.ok_or_else(missing_range)?;
            frame.translations.push([
                range.max[0] + raw[0] * range.min[0],
                range.max[1] + raw[1] * range.min[1],
                range.max[2] + raw[2] * range.min[2],
            ]);
        } else if bits != 0 && bits != -12 && bits != -3 {
            return Err("Unknown translation bit rate".to_string());
        }
    }
    for (bone, &rate) in rotation_rates.iter().enumerate() {
        let bits = if is_dynamic { i32::from(rate) } else { -i32::from(rate) };
        if bits == 8 {
            frame.rotations.push(read_short_quat(reader)?);
        } else if bits == 4 {
            let range = rotation_ranges.get(bone);
            let raw = [
                f64::from(reader.i8()?) / 127.0,
                f64::from(reader.i8()?) / 127.0,
                f64::from(reader.i8()?) / 127.0,
                f64::from(reader.i8()?) / 127.0,
            ];
            let range = range.ok_or_else(missing_range)?;
            frame.rotations.push([
                range.max[0] + raw[0] * range.min[0],
                range.max[1] + raw[1] * range.min[1],
                range.max[2] + raw[2] * range.min[2],
                range.max[3] + raw[3] * range.min[3],
            ]);
        } else if bits != 0 && bits != -8 && bits != -4 {
            return Err("Unknown rotation bit rate".to_string());
        }
    }
    Ok(frame)
}

/// `pick`: mapping -1 none, 10000 and up a static index, otherwise a dynamic index; out of range is none.
fn pick<T: Copy>(mapping: i64, static_values: Option<&[T]>, dynamic_values: Option<&[T]>) -> Option<T> {
    if mapping >= 10000 {
        static_values?.get(usize::try_from(mapping - 10000).ok()?).copied()
    } else if mapping >= 0 {
        dynamic_values?.get(usize::try_from(mapping).ok()?).copied()
    } else {
        None
    }
}

/// `parseTwAnimSkeleton`. Errors are the TypeScript's messages.
pub fn parse_tw_anim_skeleton(input: &[u8]) -> Result<Vec<TwAnimBone>, String> {
    let mut reader = Reader { data: input, offset: 0, reads: 0 };
    let version = reader.u32()?;
    if !(4..=8).contains(&version) {
        return Err(format!("Unsupported animation version {version}"));
    }
    reader.u32()?;
    reader.f32()?;
    reader.string()?;
    if version > 6 {
        let flag_count = reader.u32()?;
        for _ in 0..flag_count {
            reader.string()?;
        }
    }
    reader.f32()?;
    let bone_count = reader.u32()?;
    let mut bones: Vec<(String, i32)> = Vec::new();
    for _ in 0..bone_count {
        let name = reader.string()?;
        let parent = reader.i32()?;
        bones.push((name, parent));
    }

    let mut translation_map: Vec<i64> = Vec::new();
    let mut rotation_map: Vec<i64> = Vec::new();
    let mut static_frame: Option<Frame> = None;
    let mut dynamic_frame: Option<Frame> = None;

    if version == 8 {
        reader.u32()?;
        let part_count = reader.u32()?;
        if part_count == 0 {
            return Err("Animation has no parts".to_string());
        }
        let mut translation_rates = Vec::new();
        let mut rotation_rates = Vec::new();
        for _ in 0..bone_count {
            translation_rates.push(reader.i8()?);
        }
        for _ in 0..bone_count {
            rotation_rates.push(reader.i8()?);
        }
        let translation_range_count = reader.u32()?;
        let rotation_range_count = reader.u32()?;
        let mut translation_ranges = Vec::new();
        let mut rotation_ranges = Vec::new();
        for _ in 0..translation_range_count {
            let min = read_float_vec3(&mut reader)?;
            let max = read_float_vec3(&mut reader)?;
            translation_ranges.push(Range { min, max });
        }
        for _ in 0..rotation_range_count {
            let min = [
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
            ];
            let max = [
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
                f64::from(reader.f32()?),
            ];
            rotation_ranges.push(Range { min, max });
        }
        let const_translations = reader.u32()?;
        let const_rotations = reader.u32()?;
        if const_translations != 0 || const_rotations != 0 {
            static_frame = Some(read_frame_v8(
                &mut reader,
                &translation_rates,
                &rotation_rates,
                false,
                &translation_ranges,
                &rotation_ranges,
            )?);
        }
        let track_translations = reader.u32()?;
        let track_rotations = reader.u32()?;
        let frame_count = reader.u32()?;
        if (track_translations != 0 || track_rotations != 0) && frame_count > 0 {
            dynamic_frame = Some(read_frame_v8(
                &mut reader,
                &translation_rates,
                &rotation_rates,
                true,
                &translation_ranges,
                &rotation_ranges,
            )?);
        }
        let map = |rates: &[i8]| {
            let (mut static_index, mut dynamic_index) = (0i64, 0i64);
            rates
                .iter()
                .map(|&rate| {
                    if rate < 0 {
                        static_index += 1;
                        10000 + static_index - 1
                    } else if rate > 0 {
                        dynamic_index += 1;
                        dynamic_index - 1
                    } else {
                        -1
                    }
                })
                .collect::<Vec<i64>>()
        };
        translation_map = map(&translation_rates);
        rotation_map = map(&rotation_rates);
    } else {
        for _ in 0..bone_count {
            translation_map.push(i64::from(reader.i32()?));
        }
        for _ in 0..bone_count {
            rotation_map.push(i64::from(reader.i32()?));
        }
        let read_frame = |reader: &mut Reader, positions: i64, rotations: i64| -> Res<Frame> {
            let mut frame = Frame::default();
            for _ in 0..positions {
                frame.translations.push(read_float_vec3(reader)?);
            }
            for _ in 0..rotations {
                frame.rotations.push(read_short_quat(reader)?);
            }
            Ok(frame)
        };
        if version == 7 {
            let positions = i64::from(reader.u32()?);
            let rotations = i64::from(reader.u32()?);
            if positions != 0 || rotations != 0 {
                static_frame = Some(read_frame(&mut reader, positions, rotations)?);
            }
        }
        let positions = i64::from(reader.i32()?);
        let rotations = i64::from(reader.i32()?);
        let frame_count = reader.i32()?;
        if (positions != 0 || rotations != 0) && frame_count > 0 {
            dynamic_frame = Some(read_frame(&mut reader, positions, rotations)?);
        }
    }

    Ok(bones
        .into_iter()
        .enumerate()
        .map(|(index, (name, parent))| {
            let translation = translation_map.get(index).and_then(|&mapping| {
                pick(
                    mapping,
                    static_frame.as_ref().map(|f| f.translations.as_slice()),
                    dynamic_frame.as_ref().map(|f| f.translations.as_slice()),
                )
            });
            let rotation = rotation_map.get(index).and_then(|&mapping| {
                pick(
                    mapping,
                    static_frame.as_ref().map(|f| f.rotations.as_slice()),
                    dynamic_frame.as_ref().map(|f| f.rotations.as_slice()),
                )
            });
            TwAnimBone {
                name,
                parent,
                translation: translation.unwrap_or([0.0, 0.0, 0.0]),
                rotation: normalize_quat(rotation.unwrap_or([0.0, 0.0, 0.0, 1.0])),
            }
        })
        .collect())
}

/// `findTechAnimationFallback`: shared tech skeletons can have another appearance's file name, so only an unambiguous
/// sibling in the same `\tech\` folder is accepted.
pub fn find_tech_animation_fallback<'a>(
    requested_path: &str,
    available_paths: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let normalize = |path: &str| lower(&path.replace('/', "\\"));
    let requested = normalize(requested_path);
    let folder = &requested[..requested.rfind('\\').map_or(0, |i| i + 1)];
    if !folder.ends_with("\\tech\\") || !requested.ends_with(".anim") {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    for path in available_paths {
        let normalized = normalize(path);
        let Some(rest) = normalized.strip_prefix(folder) else { continue };
        if rest.len() > ".anim".len()
            && !rest.contains('\\')
            && rest.ends_with(".anim")
            && !candidates.contains(&normalized)
        {
            candidates.push(normalized);
        }
    }
    (candidates.len() == 1).then(|| candidates.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le(sizes: &[(&str, Vec<u8>)]) -> Vec<u8> {
        sizes.iter().flat_map(|(_, b)| b.clone()).collect()
    }

    fn u32b(v: u32) -> (&'static str, Vec<u8>) {
        ("u32", v.to_le_bytes().to_vec())
    }

    fn string(s: &str) -> (&'static str, Vec<u8>) {
        let mut b = (s.len() as i16).to_le_bytes().to_vec();
        b.extend_from_slice(s.as_bytes());
        ("str", b)
    }

    fn f32b(v: f32) -> (&'static str, Vec<u8>) {
        ("f32", v.to_le_bytes().to_vec())
    }

    fn i32b(v: i32) -> (&'static str, Vec<u8>) {
        ("i32", v.to_le_bytes().to_vec())
    }

    /// Version 6 header with two bones.
    fn v6_header() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            u32b(6),
            u32b(0),
            f32b(0.0),
            string("x"),
            f32b(0.0),
            u32b(2),
            string("root"),
            i32b(-1),
            string("spine"),
            i32b(0),
        ]
    }

    #[test]
    fn hypot_is_v8s_algorithm_bit_for_bit() {
        // Values printed by node 24 (`Math.hypot`), as f64 bit patterns: four components, then the result.
        let vectors: &[[&str; 5]] = &[
            ["3fd3dc27b84f709f", "bfd8fbb1f763eec8", "3fd0f521ea43d488", "3fefbc7f78fef1fe", "3ff242975a09499c"],
            ["3fd6f89800000000", "bfe4f28400000000", "3fda87f300000000", "3fdea54b00000000", "3fef54150b347081"],
            ["3f5d803b007600ec", "3f40002000400080", "bfe2a0a5414a8295", "3fe7c36f86df0dbe", "3fee31b588db7201"],
            ["bfe8dff1bfe37fc7", "bfae543ca87950f3", "3fdd9c3b387670ed", "bfd126a24d449a89", "3fee40116dc4b8f1"],
            ["bfdc3f5500000000", "3feacc6180000000", "bfc4aaca00000000", "3f44f3d060000000", "3feebadb1c5335df"],
            ["bf61002200440088", "bfcf7e3efc7df8fc", "3f67c02f805f00be", "3f598033006600cc", "3fcf7f40fa81c47f"],
            ["3fb3f96800000000", "3fe895c500000000", "bf411c8e60000000", "bf4ba9f920000000", "3fe8b625da07f4f0"],
            ["3f5d003a007400e8", "3f56002c005800b0", "3f50002000400080", "3fde263c4c7898f1", "3fde26568504e133"],
            ["3fec6e38dc71b8e3", "bfe21d643ac87591", "3fd1a32346468c8d", "bfa3e827d04fa09f", "3ff16f11f9b2e96a"],
            ["3f62002400480090", "3fe02f205e40bc81", "bf65002a005400a8", "bf5180230046008c", "3fe02f3a5e7f7d58"],
            ["3fe936f26de4dbca", "bfdc833906720ce4", "bfd106220c441888", "bfda8c35186a30d4", "3ff07d6abb997faa"],
            ["3f4b920520000000", "3fd0de2240000000", "bf25d3d500000000", "3fef6c8ca0000000", "3ff0449fe725cd62"],
        ];
        let bits = |h: &str| f64::from_bits(u64::from_str_radix(h, 16).unwrap());
        for v in vectors {
            let q = [bits(v[0]), bits(v[1]), bits(v[2]), bits(v[3])];
            assert_eq!(v8_hypot(&q).to_bits(), bits(v[4]).to_bits(), "{v:?}");
        }
        assert_eq!(v8_hypot(&[]), 0.0);
        assert_eq!(v8_hypot(&[0.0, -0.0]), 0.0);
        assert_eq!(v8_hypot(&[f64::NAN, 1.0]).to_bits(), f64::NAN.to_bits());
        assert_eq!(v8_hypot(&[f64::NAN, f64::NEG_INFINITY]), f64::INFINITY);
        assert_eq!(v8_hypot(&[3.0, 4.0]), 5.0);
    }

    #[test]
    fn versions_and_short_buffers() {
        assert_eq!(parse_tw_anim_skeleton(&le(&[u32b(3)])), Err("Unsupported animation version 3".to_string()));
        assert_eq!(parse_tw_anim_skeleton(&le(&[u32b(9)])), Err("Unsupported animation version 9".to_string()));
        assert_eq!(parse_tw_anim_skeleton(&[]), Err(OUT_OF_BOUNDS.to_string()));
        assert_eq!(parse_tw_anim_skeleton(&[6, 0, 0]), Err(OUT_OF_BOUNDS.to_string()));
        let v8 = vec![u32b(8), u32b(0), f32b(0.0), string("x"), u32b(0), f32b(0.0), u32b(0), u32b(0), u32b(0)];
        assert_eq!(parse_tw_anim_skeleton(&le(&v8)), Err("Animation has no parts".to_string()));
    }

    #[test]
    fn v6_maps_static_and_dynamic_values() {
        let mut parts = v6_header();
        // translation maps: bone 0 dynamic 0, bone 1 none; rotation maps: bone 0 none, bone 1 static 0 (never present).
        parts.extend([i32b(0), i32b(-1), i32b(-1), i32b(10000)]);
        parts.extend([i32b(1), i32b(0), i32b(1)]);
        for v in [1.0f32, 2.0, 3.0] {
            parts.push(f32b(v));
        }
        let bones = parse_tw_anim_skeleton(&le(&parts)).unwrap();
        assert_eq!(bones[0].translation, [1.0, 2.0, 3.0]);
        assert_eq!(bones[1].translation, [0.0, 0.0, 0.0]);
        assert_eq!(bones[0].rotation, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(bones[1].rotation, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!((bones[1].name.as_str(), bones[1].parent), ("spine", 0));
    }

    #[test]
    fn short_quaternions_are_normalised() {
        let mut parts = v6_header();
        parts.extend([i32b(-1), i32b(-1), i32b(0), i32b(-1)]);
        parts.extend([i32b(0), i32b(1), i32b(1)]);
        for v in [32767i16, 0, 32767, 0] {
            parts.push(("i16", v.to_le_bytes().to_vec()));
        }
        let bones = parse_tw_anim_skeleton(&le(&parts)).unwrap();
        let h = std::f64::consts::FRAC_1_SQRT_2;
        assert!((bones[0].rotation[0] - h).abs() < 1e-15 && (bones[0].rotation[2] - h).abs() < 1e-15);
    }

    #[test]
    fn string_cursor_follows_the_typescript() {
        // A string with a negative length moves the cursor back and decodes through `subarray`'s relative indexes.
        let mut data = vec![6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        data.extend_from_slice(&(-2i16).to_le_bytes());
        data.extend_from_slice(b"abcd");
        let mut reader = Reader { data: &data, offset: 12, reads: 0 };
        // length -2 at offset 12; the data is 18 bytes; offset 14 .. 12 is empty, the cursor ends at 12.
        assert_eq!(reader.string().unwrap(), "");
        assert_eq!(reader.offset, 12);
        // end index relative to the end: offset 14 + (-20) = -6 -> 18 - 6 = 12; begin 14 > end 12 is empty.
        let mut reader = Reader { data: &data, offset: 12, reads: 0 };
        let mut again = data.clone();
        again[12..14].copy_from_slice(&(-20i16).to_le_bytes());
        reader.data = &again;
        assert_eq!(reader.string().unwrap(), "");
        assert_eq!(reader.offset, -6);
        assert_eq!(reader.u32(), Err(OUT_OF_BOUNDS.to_string()));
        // A length beyond the end clamps in `subarray`, then the next read fails.
        let mut long = vec![0u8; 4];
        long.extend_from_slice(&100i16.to_le_bytes());
        long.extend_from_slice(b"hi");
        let mut reader = Reader { data: &long, offset: 4, reads: 0 };
        assert_eq!(reader.string().unwrap(), "hi");
        assert_eq!(reader.offset, 106);
        // BOM and invalid UTF-8 as `TextDecoder` does.
        let mut text = (6i16).to_le_bytes().to_vec();
        text.extend_from_slice(&[0xEF, 0xBB, 0xBF, b'a', 0xFF, b'b']);
        let mut reader = Reader { data: &text, offset: 0, reads: 0 };
        assert_eq!(reader.string().unwrap(), "a\u{FFFD}b");
    }

    #[test]
    fn tech_fallback_needs_exactly_one_sibling() {
        let tech = "variantmeshes\\wh\\x\\tech\\req.anim";
        let all = [
            "Variantmeshes/WH/x/Tech/only.ANIM",
            "variantmeshes\\wh\\x\\tech\\sub\\deep.anim",
            "variantmeshes\\wh\\y\\tech\\z.anim",
        ];
        assert_eq!(find_tech_animation_fallback(tech, all), Some("variantmeshes\\wh\\x\\tech\\only.anim".to_string()));
        let two = ["variantmeshes\\wh\\x\\tech\\a.anim", "variantmeshes\\wh\\x\\tech\\b.anim"];
        assert_eq!(find_tech_animation_fallback(tech, two), None);
        let same_twice = ["variantmeshes\\wh\\x\\tech\\a.anim", "VARIANTMESHES\\WH\\X\\TECH\\A.ANIM"];
        assert!(find_tech_animation_fallback(tech, same_twice).is_some());
        assert_eq!(find_tech_animation_fallback("variantmeshes\\wh\\x\\req.anim", all), None);
        assert_eq!(find_tech_animation_fallback("req.anim", all), None);
        assert_eq!(find_tech_animation_fallback("variantmeshes\\wh\\x\\tech\\req.txt", all), None);
        assert_eq!(find_tech_animation_fallback(tech, ["variantmeshes\\wh\\x\\tech\\.anim"]), None);
    }
}
