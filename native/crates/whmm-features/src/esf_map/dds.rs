//! DDS to PNG for the map textures: `utility/ddsLayout.ts` (`inspectDdsLayout`), `esfMap/ddsDecode.ts` (BC1, BC2, BC3
//! and BC7 block decoders, `decodeDds`) and `esfMap/dds.ts` (`encodeDdsAsPngImage`). The decoded RGBA equals the
//! TypeScript's pixel for pixel; the PNG bytes differ from node's zlib (parity compares the decoded pixels).
use std::io::Write;

use rayon::prelude::*;

/// A decoded image, RGBA8 top row first.
#[derive(Debug)]
pub struct Rgba {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

const MAX_SAFE: u128 = 9_007_199_254_740_991;

fn u32_at(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]])
}

fn ascii_at(buf: &[u8], start: usize, end: usize) -> String {
    buf[start..end].iter().map(|&b| b as char).collect()
}

/// One mip of `DdsLayout.mips` (surface zero).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdsMip {
    pub level: usize,
    pub width: usize,
    pub height: usize,
    pub depth: usize,
    pub offset: u128,
    pub byte_length: u128,
    pub row_pitch: u128,
    /// `offset + byte_length <= the file's length`: the mip's data is stored in full.
    pub present: bool,
}

/// `DdsLayout`.
#[derive(Debug, Clone)]
pub struct DdsLayout {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// The header's mip count, which may be 0 where `mip_count` is 1.
    pub declared_mip_count: u32,
    pub four_cc: Option<String>,
    pub dxgi_format: Option<u32>,
    pub resource_dimension: &'static str,
    pub array_size: u32,
    pub is_cubemap: bool,
    pub data_offset: usize,
    pub block_bytes: Option<u32>,
    pub bits_per_pixel: Option<u32>,
    /// False when the mip offsets cannot be known; `chain_bytes` is then 0 and `expected_bytes` is `None`.
    pub layout_supported: bool,
    pub expected_bytes: Option<u128>,
    /// The file's logical length.
    pub actual_bytes: u64,
    pub mip_count: usize,
    pub surface_count: usize,
    pub format: String,
    pub preview_supported: bool,
    pub preview_unsupported_reason: Option<String>,
    pub chain_bytes: u128,
    /// Empty when the mip layout is unsupported.
    pub mips: Vec<DdsMip>,
}

fn dxgi_bc(format: u32) -> Option<(String, u32, bool)> {
    const FAMILIES: [(u32, &str, u32, bool); 7] = [
        (70, "BC1", 8, true),
        (73, "BC2", 16, true),
        (76, "BC3", 16, true),
        (79, "BC4", 8, false),
        (82, "BC5", 16, false),
        (94, "BC6H", 16, false),
        (97, "BC7", 16, true),
    ];
    for (base, family, bytes, preview) in FAMILIES {
        if (base..base + 3).contains(&format) {
            let index = (format - base) as usize;
            let suffix = match family {
                "BC6H" => ["TYPELESS", "UF16", "SF16"][index],
                "BC4" | "BC5" => ["TYPELESS", "UNORM", "SNORM"][index],
                _ => ["TYPELESS", "UNORM", "UNORM_SRGB"][index],
            };
            return Some((format!("{family}_{suffix}"), bytes, preview));
        }
    }
    None
}

fn legacy_bc(four_cc: &str) -> Option<(&'static str, u32, bool)> {
    Some(match four_cc {
        "DXT1" => ("BC1_UNORM", 8, true),
        "DXT2" => ("BC2_UNORM_PREMULTIPLIED", 16, false),
        "DXT3" => ("BC2_UNORM", 16, true),
        "DXT4" => ("BC3_UNORM_PREMULTIPLIED", 16, false),
        "DXT5" => ("BC3_UNORM", 16, true),
        "ATI1" | "BC4U" => ("BC4_UNORM", 8, false),
        "BC4S" => ("BC4_SNORM", 8, false),
        "ATI2" | "BC5U" => ("BC5_UNORM", 16, false),
        "BC5S" => ("BC5_SNORM", 16, false),
        _ => return None,
    })
}

fn dxgi_rgb(format: u32) -> Option<(&'static str, u32)> {
    Some(match format {
        28 => ("R8G8B8A8_UNORM", 32),
        29 => ("R8G8B8A8_UNORM_SRGB", 32),
        49 => ("R8G8_UNORM", 16),
        61 => ("R8_UNORM", 8),
        87 => ("B8G8R8A8_UNORM", 32),
        88 => ("B8G8R8X8_UNORM", 32),
        91 => ("B8G8R8A8_UNORM_SRGB", 32),
        93 => ("B8G8R8X8_UNORM_SRGB", 32),
        _ => return None,
    })
}

/// `inspectDdsLayout` (same checks, same messages).
pub fn inspect_dds_layout(buf: &[u8]) -> Result<DdsLayout, String> {
    inspect_dds_header(buf, buf.len() as u64)
}

/// `inspectDdsLayout(buffer, logicalLength)`: `buf` is the start of a file of `logical_length` bytes (148 bytes hold
/// any header).
pub fn inspect_dds_header(buf: &[u8], logical_length: u64) -> Result<DdsLayout, String> {
    if logical_length > MAX_SAFE as u64 || logical_length < buf.len() as u64 {
        return Err(format!("Invalid DDS logical length: {logical_length}"));
    }
    if buf.len() < 128 || &buf[0..4] != b"DDS " {
        return Err("Invalid DDS file: missing or truncated header".to_string());
    }
    if u32_at(buf, 4) != 124 || u32_at(buf, 76) != 32 {
        return Err("Invalid DDS header or pixel-format size".to_string());
    }
    let width = u32_at(buf, 16);
    let height = u32_at(buf, 12);
    if width == 0 || height == 0 {
        return Err(format!("Invalid DDS dimensions {width}x{height}"));
    }
    let pixel_flags = u32_at(buf, 80);
    let four_cc = (pixel_flags & 4 != 0).then(|| ascii_at(buf, 84, 88));
    let mut data_offset = 128usize;
    let mut dxgi_format = None;
    let mut array_size = 1u32;
    let caps2 = u32_at(buf, 112);
    let mut is_cubemap = caps2 & 0x200 != 0;
    let mut resource_dimension = if caps2 & 0x200000 != 0 { "3D" } else { "2D" };
    let mut depth = if resource_dimension == "3D" { u32_at(buf, 24) } else { 1 };
    let mut surface_count = 1usize;
    let mut format = match &four_cc {
        Some(cc) => format!("FOURCC_{cc}"),
        None => format!("RGB_{}BIT", u32_at(buf, 88)),
    };
    let mut block_bytes: Option<u32> = None;
    let mut bits_per_pixel: Option<u32> = None;
    let mut preview_supported = false;
    if four_cc.as_deref() == Some("DX10") {
        if buf.len() < 148 {
            return Err("Truncated DDS DX10 header".to_string());
        }
        data_offset = 148;
        let dxgi = u32_at(buf, 128);
        let dimension = u32_at(buf, 132);
        if ![2, 3, 4].contains(&dimension) {
            return Err(format!("Invalid DDS resource dimension {dimension}"));
        }
        resource_dimension = if dimension == 2 { "1D" } else if dimension == 3 { "2D" } else { "3D" };
        is_cubemap = u32_at(buf, 136) & 4 != 0;
        array_size = u32_at(buf, 140);
        dxgi_format = Some(dxgi);
        if array_size == 0
            || (dimension == 4 && array_size != 1)
            || (is_cubemap && dimension != 3)
            || (dimension == 2 && height != 1)
        {
            return Err("Invalid DDS DX10 array/dimension combination".to_string());
        }
        depth = if dimension == 4 { u32_at(buf, 24) } else { 1 };
        surface_count = array_size as usize * if is_cubemap { 6 } else { 1 };
        if let Some((name, bytes, preview)) = dxgi_bc(dxgi) {
            format = name;
            block_bytes = Some(bytes);
            preview_supported = preview;
        } else if let Some((name, bits)) = dxgi_rgb(dxgi) {
            format = name.to_string();
            bits_per_pixel = Some(bits);
        } else {
            format = format!("DXGI_{dxgi}");
        }
    } else if let Some(cc) = &four_cc {
        if let Some((name, bytes, preview)) = legacy_bc(cc) {
            format = name.to_string();
            block_bytes = Some(bytes);
            preview_supported = preview;
        }
    } else if pixel_flags & 0x40 != 0 && [8, 16, 24, 32].contains(&u32_at(buf, 88)) {
        bits_per_pixel = Some(u32_at(buf, 88));
    }
    if is_cubemap && four_cc.as_deref() != Some("DX10") {
        surface_count = [0x400u32, 0x800, 0x1000, 0x2000, 0x4000, 0x8000].iter().filter(|&&flag| caps2 & flag != 0).count();
        if surface_count == 0 || resource_dimension == "3D" {
            return Err("Invalid DDS cubemap faces/dimensions".to_string());
        }
    }
    if depth == 0 {
        return Err("Invalid DDS volume depth".to_string());
    }
    let declared_mip_count = u32_at(buf, 28);
    let mip_count = if declared_mip_count == 0 { 1 } else { declared_mip_count } as usize;
    let largest = width.max(height).max(depth);
    if mip_count as u32 > (32 - largest.leading_zeros()) {
        return Err("DDS mip count exceeds the dimensions' full mip chain".to_string());
    }
    let mut layout_supported = block_bytes.is_some() || bits_per_pixel.is_some();
    if let Some(bits) = bits_per_pixel {
        if u32_at(buf, 8) & 8 != 0 && u64::from(u32_at(buf, 20)) != (u64::from(width) * u64::from(bits)).div_ceil(8) {
            layout_supported = false;
        }
    }
    let mut mips = Vec::new();
    let mut offset = data_offset as u128;
    if layout_supported {
        for level in 0..mip_count {
            let w = (width >> level.min(31)).max(1) as u128;
            let h = (height >> level.min(31)).max(1) as u128;
            let d = (depth >> level.min(31)).max(1) as u128;
            let (row_pitch, rows) = match block_bytes {
                Some(bytes) => (w.div_ceil(4).max(1) * u128::from(bytes), h.div_ceil(4).max(1)),
                None => ((w * u128::from(bits_per_pixel.unwrap_or(0))).div_ceil(8), h),
            };
            let byte_length = row_pitch * rows * d;
            if offset + byte_length > MAX_SAFE {
                return Err("DDS payload size exceeds safe integer bounds".to_string());
            }
            mips.push(DdsMip {
                level,
                width: w as usize,
                height: h as usize,
                depth: d as usize,
                offset,
                byte_length,
                row_pitch,
                present: offset + byte_length <= u128::from(logical_length),
            });
            offset += byte_length;
        }
    }
    let chain_bytes = if layout_supported { offset - data_offset as u128 } else { 0 };
    if layout_supported && data_offset as u128 + chain_bytes * surface_count as u128 > MAX_SAFE {
        return Err("DDS surface payload size exceeds safe integer bounds".to_string());
    }
    let mut reason = if preview_supported { None } else { Some(format!("PNG decoding is not supported for {format}")) };
    if resource_dimension == "3D" {
        preview_supported = false;
        reason = Some("PNG preview of volume textures is unsupported".to_string());
    }
    if !layout_supported {
        preview_supported = false;
        reason = Some("Mip layout is unsupported (unknown format or padded RGB rows)".to_string());
    }
    let expected_bytes =
        layout_supported.then(|| data_offset as u128 + chain_bytes * surface_count as u128);
    Ok(DdsLayout { width, height, depth, declared_mip_count, four_cc, dxgi_format, resource_dimension, array_size, is_cubemap, data_offset, block_bytes, bits_per_pixel, layout_supported, expected_bytes, actual_bytes: logical_length, mip_count, surface_count, format, preview_supported, preview_unsupported_reason: reason, chain_bytes, mips })
}

fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

fn colour565(value: u16) -> [i32; 3] {
    [
        js_round(f64::from((value >> 11) & 0x1f) * 255.0 / 31.0) as i32,
        js_round(f64::from((value >> 5) & 0x3f) * 255.0 / 63.0) as i32,
        js_round(f64::from(value & 0x1f) * 255.0 / 31.0) as i32,
    ]
}

fn interpolate(first: [i32; 3], second: [i32; 3], first_weight: i32, second_weight: i32) -> [i32; 3] {
    let mut out = [0; 3];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = js_round(f64::from(first[i] * first_weight + second[i] * second_weight) / f64::from(first_weight + second_weight)) as i32;
    }
    out
}

fn u16_at(buf: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

/// The block rows of a block decoder run in parallel: each gets the pixel rows `4*block_y .. 4*block_y+4`.
fn for_block_rows(width: usize, height: usize, f: impl Fn(usize, &mut [u8]) + Send + Sync) -> Vec<u8> {
    let mut pixels = vec![0u8; width * height * 4];
    let row_bytes = width * 4;
    pixels.par_chunks_mut(row_bytes * 4).enumerate().for_each(|(block_y, chunk)| {
        f(block_y, chunk);
    });
    pixels
}

fn put(chunk: &mut [u8], width: usize, local_y: usize, x: usize, rgba: [u8; 4]) {
    let at = (local_y * width + x) * 4;
    chunk[at..at + 4].copy_from_slice(&rgba);
}

fn colour_block(buf: &[u8], offset: usize, four_colour: bool) -> ([[i32; 4]; 4], u32) {
    let c0 = u16_at(buf, offset);
    let c1 = u16_at(buf, offset + 2);
    let rgb0 = colour565(c0);
    let rgb1 = colour565(c1);
    let mid = |a: [i32; 3]| [a[0], a[1], a[2], 255];
    let palette = if four_colour || c0 > c1 {
        let i2 = interpolate(rgb0, rgb1, 2, 1);
        let i3 = interpolate(rgb0, rgb1, 1, 2);
        [mid(rgb0), mid(rgb1), mid(i2), mid(i3)]
    } else {
        let i2 = interpolate(rgb0, rgb1, 1, 1);
        [mid(rgb0), mid(rgb1), mid(i2), [0, 0, 0, 0]]
    };
    (palette, u32_at(buf, offset + 4))
}

fn truncated(data_bytes: usize, have: usize) -> String {
    format!("Truncated DDS data: need {data_bytes} bytes, file has {have}.")
}

fn decode_dxt1(buf: &[u8], width: usize, height: usize, data_offset: usize) -> Result<Rgba, String> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let data_bytes = bw * bh * 8;
    if data_offset + data_bytes > buf.len() {
        return Err(truncated(data_bytes, buf.len().saturating_sub(data_offset)));
    }
    let pixels = for_block_rows(width, height, |block_y, chunk| {
        for block_x in 0..bw {
            let (palette, bits) = colour_block(buf, data_offset + (block_y * bw + block_x) * 8, false);
            for ly in 0..4 {
                for lx in 0..4 {
                    let (x, y) = (block_x * 4 + lx, block_y * 4 + ly);
                    if x >= width || y >= height {
                        continue;
                    }
                    let c = palette[((bits >> ((ly * 4 + lx) * 2)) & 3) as usize];
                    put(chunk, width, ly, x, [c[0] as u8, c[1] as u8, c[2] as u8, c[3] as u8]);
                }
            }
        }
    });
    Ok(Rgba { width, height, pixels })
}

fn decode_dxt3(buf: &[u8], width: usize, height: usize, data_offset: usize) -> Result<Rgba, String> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let data_bytes = bw * bh * 16;
    if data_offset + data_bytes > buf.len() {
        return Err(truncated(data_bytes, buf.len().saturating_sub(data_offset)));
    }
    let pixels = for_block_rows(width, height, |block_y, chunk| {
        for block_x in 0..bw {
            let at = data_offset + (block_y * bw + block_x) * 16;
            let alpha_first = u32_at(buf, at);
            let alpha_second = u32_at(buf, at + 4);
            let (palette, bits) = colour_block(buf, at + 8, true);
            for ly in 0..4 {
                for lx in 0..4 {
                    let (x, y) = (block_x * 4 + lx, block_y * 4 + ly);
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = ly * 4 + lx;
                    let alpha_bits = if pixel < 8 { alpha_first } else { alpha_second };
                    let alpha = ((alpha_bits >> ((pixel % 8) * 4)) & 0x0f) * 17;
                    let c = palette[((bits >> (pixel * 2)) & 3) as usize];
                    put(chunk, width, ly, x, [c[0] as u8, c[1] as u8, c[2] as u8, alpha as u8]);
                }
            }
        }
    });
    Ok(Rgba { width, height, pixels })
}

fn alpha_palette(a0: u8, a1: u8) -> [u8; 8] {
    let (v0, v1) = (i32::from(a0), i32::from(a1));
    let mut palette = [a0, a1, 0, 0, 0, 0, 0, 0];
    if a0 > a1 {
        for index in 1..=6 {
            palette[index + 1] = (((7 - index as i32) * v0 + index as i32 * v1) / 7) as u8;
        }
    } else {
        for index in 1..=4 {
            palette[index + 1] = (((5 - index as i32) * v0 + index as i32 * v1) / 5) as u8;
        }
        palette[6] = 0;
        palette[7] = 255;
    }
    palette
}

fn decode_dxt5(buf: &[u8], width: usize, height: usize, data_offset: usize) -> Result<Rgba, String> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let data_bytes = bw * bh * 16;
    if data_offset + data_bytes > buf.len() {
        return Err(truncated(data_bytes, buf.len().saturating_sub(data_offset)));
    }
    let pixels = for_block_rows(width, height, |block_y, chunk| {
        for block_x in 0..bw {
            let at = data_offset + (block_y * bw + block_x) * 16;
            let alphas = alpha_palette(buf[at], buf[at + 1]);
            let first = u32::from(buf[at + 2]) | (u32::from(buf[at + 3]) << 8) | (u32::from(buf[at + 4]) << 16);
            let second = u32::from(buf[at + 5]) | (u32::from(buf[at + 6]) << 8) | (u32::from(buf[at + 7]) << 16);
            let (palette, bits) = colour_block(buf, at + 8, true);
            for ly in 0..4 {
                for lx in 0..4 {
                    let (x, y) = (block_x * 4 + lx, block_y * 4 + ly);
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = ly * 4 + lx;
                    let alpha_bits = if pixel < 8 { first } else { second };
                    let alpha = alphas[((alpha_bits >> ((pixel % 8) * 3)) & 7) as usize];
                    let c = palette[((bits >> (pixel * 2)) & 3) as usize];
                    put(chunk, width, ly, x, [c[0] as u8, c[1] as u8, c[2] as u8, alpha]);
                }
            }
        }
    });
    Ok(Rgba { width, height, pixels })
}

const BC7_COLOR_BITS: [u32; 8] = [4, 6, 5, 7, 5, 7, 7, 5];
const BC7_ALPHA_BITS: [u32; 8] = [0, 0, 0, 0, 6, 8, 7, 5];
const BC7_WEIGHTS_2: [i32; 4] = [0, 21, 43, 64];
const BC7_WEIGHTS_3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const BC7_WEIGHTS_4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

const BC7_TWO_SUBSET_PARTITION_ROWS: [&str; 64] = [
    "4011001100110015", "4001000100010005", "4111011101110115", "4001001100110115", "4000000100010015",
    "4011011101111115", "4001001101111115", "4000000100110115", "4000000000010015", "4011011111111115",
    "4000000101111115", "4000000000010115", "4001011111111115", "4000000011111115", "4000111111111115",
    "4000000000001115", "4000100011101115", "4151000100000000", "4000000050001110", "4151001100010000",
    "4051000100000000", "4000100050001110", "4000000050001100", "4111001100110005", "4051000100010000",
    "4000100050001100", "4150011001100110", "4051011001101100", "4001011151101000", "4000111151110000",
    "4151000110001110", "4051100110011100", "4101010101010105", "4000111100001115", "4101105001011010",
    "4011001151001100", "4051110000111100", "4101010150101010", "4110100101101005", "4101101010100105",
    "4151001111001110", "4001001151001000", "4051001001001100", "4051101111011100", "4150100110010110",
    "4011110011000015", "4110011010011005", "4000015001100000", "4100115001000000", "4050011100100000",
    "4000005001110010", "4000010051100100", "4110110010010015", "4011011011001005", "4150001110011100",
    "4051100111000110", "4110110011001005", "4110001100111005", "4111111010000005", "4001100011100115",
    "4000111100110015", "4051001111110000", "4050001011101110", "4100010001110115",
];

const BC7_THREE_SUBSET_PARTITION_ROWS: [&str; 16] = [
    "4015001102212226", "4005001162112221", "4000200162112215", "4226002200110115", "4000000051221126",
    "4015001100220026", "4026002211111115", "4011001162112215", "4000000051112226", "4000111151112226",
    "4000115122222226", "4012005200120016", "4112015201120116", "4122052201220126", "4015011211221226",
    "4015200162002220",
];

fn partitions(rows: &[&str]) -> Vec<u8> {
    rows.iter().flat_map(|row| row.chars().map(|c| c.to_digit(16).expect("hex digit") as u8)).collect()
}

struct Bc7Reader {
    words: [u32; 4],
    bit_offset: usize,
}

impl Bc7Reader {
    fn new(buf: &[u8], offset: usize) -> Self {
        let mut words = [0u32; 4];
        for (i, word) in words.iter_mut().enumerate() {
            *word = u32_at(buf, offset + i * 4);
        }
        Bc7Reader { words, bit_offset: 0 }
    }

    fn read_bits(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        let word_index = self.bit_offset >> 5;
        let bit_index = (self.bit_offset & 31) as u32;
        let mut value = self.words.get(word_index).copied().unwrap_or(0) >> bit_index;
        if bit_index + count > 32 {
            value |= self.words.get(word_index + 1).copied().unwrap_or(0) << (32 - bit_index);
        }
        self.bit_offset += count as usize;
        (value & ((1u32 << count) - 1)) as i32
    }
}

fn bc7_interpolate(first: i32, second: i32, weights: &[i32], index: i32) -> i32 {
    let w = weights[index as usize];
    (first * (64 - w) + second * w + 32) >> 6
}

fn decode_bc7(buf: &[u8], width: usize, height: usize, data_offset: usize) -> Result<Rgba, String> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let data_bytes = bw * bh * 16;
    if data_offset + data_bytes > buf.len() {
        return Err(format!("Truncated BC7 data: need {data_bytes} bytes, file has {}.", buf.len().saturating_sub(data_offset)));
    }
    let two = partitions(&BC7_TWO_SUBSET_PARTITION_ROWS);
    let three = partitions(&BC7_THREE_SUBSET_PARTITION_ROWS);
    let pixels = for_block_rows(width, height, |block_y, chunk| {
        let mut endpoints = [0i32; 24];
        let mut indices = [0i32; 16];
        for block_x in 0..bw {
            let mut reader = Bc7Reader::new(buf, data_offset + (block_y * bw + block_x) * 16);
            let mut mode = 0usize;
            while mode < 8 && reader.read_bits(1) == 0 {
                mode += 1;
            }
            if mode >= 8 {
                continue;
            }
            let num_partitions = if mode == 0 || mode == 2 { 3 } else if mode == 1 || mode == 3 || mode == 7 { 2 } else { 1 };
            let partition = if num_partitions == 1 { 0 } else { reader.read_bits(if mode == 0 || mode == 2 { 4 } else { 6 }) as usize };
            let partition_values: &[u8] = if num_partitions == 3 { &three } else { &two };
            let mut rotation = 0;
            let mut index_selection_bit = 0;
            if mode == 4 || mode == 5 {
                rotation = reader.read_bits(2);
                if mode == 4 {
                    index_selection_bit = reader.read_bits(1);
                }
            }
            endpoints.fill(0);
            let color_bits = BC7_COLOR_BITS[mode];
            let alpha_bits = BC7_ALPHA_BITS[mode];
            let endpoint_count = num_partitions * 2;
            for component in 0..3 {
                for endpoint in 0..endpoint_count {
                    endpoints[endpoint * 4 + component] = reader.read_bits(color_bits);
                }
            }
            if alpha_bits > 0 {
                for endpoint in 0..endpoint_count {
                    endpoints[endpoint * 4 + 3] = reader.read_bits(alpha_bits);
                }
            }
            let mode_has_p_bits = (0b1100_1011u32 & (1 << mode)) != 0;
            if mode_has_p_bits {
                for endpoint in 0..endpoint_count {
                    for component in 0..4 {
                        endpoints[endpoint * 4 + component] <<= 1;
                    }
                }
                if mode == 1 {
                    let first = reader.read_bits(1);
                    let second = reader.read_bits(1);
                    for component in 0..3 {
                        endpoints[component] |= first;
                        endpoints[4 + component] |= second;
                        endpoints[8 + component] |= first;
                        endpoints[12 + component] |= second;
                    }
                } else {
                    for endpoint in 0..endpoint_count {
                        let p_bit = reader.read_bits(1);
                        for component in 0..4 {
                            endpoints[endpoint * 4 + component] |= p_bit;
                        }
                    }
                }
            }
            for endpoint in 0..endpoint_count {
                let endpoint_color_bits = color_bits + u32::from(mode_has_p_bits);
                for component in 0..3 {
                    let i = endpoint * 4 + component;
                    endpoints[i] = (endpoints[i] << (8 - endpoint_color_bits)) | (endpoints[i] >> endpoint_color_bits);
                }
                let endpoint_alpha_bits = alpha_bits + u32::from(mode_has_p_bits);
                if endpoint_alpha_bits > 0 {
                    let i = endpoint * 4 + 3;
                    endpoints[i] = (endpoints[i] << (8 - endpoint_alpha_bits)) | (endpoints[i] >> endpoint_alpha_bits);
                }
            }
            if alpha_bits == 0 {
                for endpoint in 0..endpoint_count {
                    endpoints[endpoint * 4 + 3] = 255;
                }
            }
            let color_index_bits = if mode == 0 || mode == 1 { 3 } else if mode == 6 { 4 } else { 2 };
            let secondary_index_bits = if mode == 4 { 3 } else if mode == 5 { 2 } else { 0 };
            let color_weights: &[i32] = match color_index_bits {
                2 => &BC7_WEIGHTS_2,
                3 => &BC7_WEIGHTS_3,
                _ => &BC7_WEIGHTS_4,
            };
            let secondary_weights: &[i32] = if secondary_index_bits == 2 { &BC7_WEIGHTS_2 } else { &BC7_WEIGHTS_3 };
            let partition_value = |x: usize, y: usize| -> u8 {
                if num_partitions == 1 {
                    if x == 0 && y == 0 { 0x04 } else { 0 }
                } else {
                    partition_values[partition * 16 + y * 4 + x]
                }
            };
            for y in 0..4 {
                for x in 0..4 {
                    let bits = color_index_bits - u32::from(partition_value(x, y) & 0x04 != 0);
                    indices[y * 4 + x] = reader.read_bits(bits);
                }
            }
            for y in 0..4 {
                for x in 0..4 {
                    let subset = (partition_value(x, y) & 0x03) as usize;
                    let e = subset * 2 * 4;
                    let color_index = indices[y * 4 + x];
                    let (mut red, mut green, mut blue, mut alpha);
                    if secondary_index_bits == 0 {
                        red = bc7_interpolate(endpoints[e], endpoints[e + 4], color_weights, color_index);
                        green = bc7_interpolate(endpoints[e + 1], endpoints[e + 5], color_weights, color_index);
                        blue = bc7_interpolate(endpoints[e + 2], endpoints[e + 6], color_weights, color_index);
                        alpha = bc7_interpolate(endpoints[e + 3], endpoints[e + 7], color_weights, color_index);
                    } else {
                        let secondary = reader.read_bits(if x == 0 && y == 0 { secondary_index_bits - 1 } else { secondary_index_bits });
                        let (primary_index, primary_weights, alpha_index, alpha_weights) = if index_selection_bit != 0 {
                            (secondary, secondary_weights, color_index, color_weights)
                        } else {
                            (color_index, color_weights, secondary, secondary_weights)
                        };
                        red = bc7_interpolate(endpoints[e], endpoints[e + 4], primary_weights, primary_index);
                        green = bc7_interpolate(endpoints[e + 1], endpoints[e + 5], primary_weights, primary_index);
                        blue = bc7_interpolate(endpoints[e + 2], endpoints[e + 6], primary_weights, primary_index);
                        alpha = bc7_interpolate(endpoints[e + 3], endpoints[e + 7], alpha_weights, alpha_index);
                    }
                    match rotation {
                        1 => std::mem::swap(&mut red, &mut alpha),
                        2 => std::mem::swap(&mut green, &mut alpha),
                        3 => std::mem::swap(&mut blue, &mut alpha),
                        _ => {}
                    }
                    let (out_x, out_y) = (block_x * 4 + x, block_y * 4 + y);
                    if out_x >= width || out_y >= height {
                        continue;
                    }
                    put(chunk, width, y, out_x, [red as u8, green as u8, blue as u8, alpha as u8]);
                }
            }
        }
    });
    Ok(Rgba { width, height, pixels })
}

/// `decodeDds(buffer)` (mip 0, surface 0, no pixel limit).
pub fn decode_dds(buf: &[u8]) -> Result<Rgba, String> {
    decode_dds_mip(buf, 0, 0, usize::MAX)
}

/// The pixel limit of the Visuals hover preview (`DDS_MAX_PIXELS`).
pub const DDS_MAX_PIXELS: usize = 16_777_216;
/// The longer edge the hover preview aims for (`VISUALS_DDS_PREVIEW_EDGE`).
pub const DDS_PREVIEW_EDGE: usize = 512;

/// `decodeDds(buffer, mipLevel, surface, maxPixels)`: one mip of one surface to RGBA, with the same checks and messages
/// in the same order (invalid level, invalid surface, unsupported format, truncated data, pixel limit).
pub fn decode_dds_mip(buf: &[u8], level: usize, surface: usize, max_pixels: usize) -> Result<Rgba, String> {
    let layout = inspect_dds_layout(buf)?;
    if level >= layout.mip_count {
        return Err(format!("Invalid DDS mip level {level}"));
    }
    if surface >= layout.surface_count {
        return Err(format!("Invalid DDS surface {surface}"));
    }
    if !layout.preview_supported {
        return Err(layout.preview_unsupported_reason.unwrap_or_else(|| "Unsupported DDS preview format".to_string()));
    }
    let mip = &layout.mips[level];
    let offset = mip.offset + surface as u128 * layout.chain_bytes;
    if offset + mip.byte_length > buf.len() as u128 {
        return Err(format!("Truncated DDS data for mip {level}, surface {surface}"));
    }
    if mip.width as u128 * mip.height as u128 > max_pixels as u128 {
        return Err(format!(
            "DDS preview exceeds the {}-pixel limit; select a smaller mip",
            group_thousands(max_pixels)
        ));
    }
    let (width, height, offset) = (mip.width, mip.height, offset as usize);
    let format = layout.format.as_str();
    if format.starts_with("BC1_") {
        decode_dxt1(buf, width, height, offset)
    } else if format.starts_with("BC2_") {
        decode_dxt3(buf, width, height, offset)
    } else if format.starts_with("BC3_") {
        decode_dxt5(buf, width, height, offset)
    } else if format.starts_with("BC7_") {
        decode_bc7(buf, width, height, offset)
    } else {
        Err(format!("Unsupported DDS preview format {format}"))
    }
}

/// `Number.prototype.toLocaleString("en-US")` for a whole number.
fn group_thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The mip the Visuals hover decodes: of the stored mips (`present`), the last one whose longer edge is at least
/// `min_edge` (the smallest such), else the largest stored one. `None` when no mip is stored (the layout is
/// unsupported or the data is cut before the first mip ends); the caller then decodes level 0 and reports its error.
pub fn choose_preview_mip(layout: &DdsLayout, min_edge: usize) -> Option<usize> {
    let present: Vec<&DdsMip> = layout.mips.iter().filter(|mip| mip.present).collect();
    present
        .iter()
        .rev()
        .find(|mip| mip.width.max(mip.height) >= min_edge)
        .or_else(|| present.first())
        .map(|mip| mip.level)
}

/// The hover preview of a DDS file: the chosen mip decoded (limited to [`DDS_MAX_PIXELS`]) and encoded as a PNG.
pub fn dds_hover_png(buf: &[u8]) -> Result<Vec<u8>, String> {
    let layout = inspect_dds_layout(buf)?;
    let level = choose_preview_mip(&layout, DDS_PREVIEW_EDGE).unwrap_or(0);
    let image = decode_dds_mip(buf, level, 0, DDS_MAX_PIXELS)?;
    Ok(encode_png(&image.pixels, image.width, image.height))
}

/// Test support: the dimensions and RGBA pixels of a PNG written by [`encode_png`] (colour type 6, filter 0 on every row).
#[cfg(any(test, feature = "test-support"))]
pub fn decode_png_rgba(png: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    use std::io::Read;
    if png.len() < 8 || png[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("not a PNG".to_string());
    }
    let (mut at, mut width, mut height) = (8usize, 0usize, 0usize);
    let mut idat = Vec::new();
    while at + 8 <= png.len() {
        let length = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
        let kind = &png[at + 4..at + 8];
        let body = png.get(at + 8..at + 8 + length).ok_or("truncated PNG chunk")?;
        match kind {
            b"IHDR" => {
                width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
                height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                if body[8..13] != [8, 6, 0, 0, 0] {
                    return Err("unsupported PNG format".to_string());
                }
            }
            b"IDAT" => idat.extend_from_slice(body),
            _ => {}
        }
        at += 12 + length;
    }
    let mut scanlines = Vec::new();
    flate2::read::ZlibDecoder::new(&idat[..]).read_to_end(&mut scanlines).map_err(|e| e.to_string())?;
    let stride = width * 4 + 1;
    if scanlines.len() != stride * height {
        return Err("unexpected PNG data length".to_string());
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in scanlines.chunks(stride) {
        if row[0] != 0 {
            return Err("unsupported PNG filter".to_string());
        }
        pixels.extend_from_slice(&row[1..]);
    }
    Ok((width, height, pixels))
}

fn resize(image: &Rgba, target_width: usize, target_height: usize) -> Vec<u8> {
    if image.width == target_width && image.height == target_height {
        return image.pixels.clone();
    }
    let mut out = vec![0u8; target_width * target_height * 4];
    for y in 0..target_height {
        let source_y = (image.height - 1).min(y * image.height / target_height);
        for x in 0..target_width {
            let source_x = (image.width - 1).min(x * image.width / target_width);
            let from = (source_y * image.width + source_x) * 4;
            let to = (y * target_width + x) * 4;
            out[to..to + 4].copy_from_slice(&image.pixels[from..from + 4]);
        }
    }
    out
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

/// The largest `IDAT` chunk written. WebKitGTK refuses to decode a PNG with a single chunk of about 100 MB.
const IDAT_CHUNK_BYTES: usize = 1 << 20;

/// `encodePng`: 8 bit RGBA, filter 0. TypeScript writes one `IDAT`; the same bytes follow here up to one chunk's size.
pub fn encode_png(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let stride = width * 4 + 1;
    let mut scanlines = vec![0u8; stride * height];
    for y in 0..height {
        scanlines[y * stride + 1..(y + 1) * stride].copy_from_slice(&pixels[y * width * 4..(y + 1) * width * 4]);
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::with_capacity(scanlines.len() / 4), flate2::Compression::new(3));
    encoder.write_all(&scanlines).expect("in-memory write");
    let compressed = encoder.finish().expect("in-memory finish");
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png_chunk(&mut out, b"IHDR", &header);
    for part in compressed.chunks(IDAT_CHUNK_BYTES) {
        png_chunk(&mut out, b"IDAT", part);
    }
    png_chunk(&mut out, b"IEND", &[]);
    out
}

pub struct EncodedPng {
    pub width: usize,
    pub height: usize,
    pub png: Vec<u8>,
}

/// `encodeDdsAsPngImage(buffer, width?, height?)`.
pub fn encode_dds_as_png(buf: &[u8], width: Option<usize>, height: Option<usize>) -> Result<EncodedPng, String> {
    encode_image(&decode_dds(buf)?, width, height)
}

/// The encoding half of [`encode_dds_as_png`], for an image that was decoded earlier.
pub fn encode_image(image: &Rgba, width: Option<usize>, height: Option<usize>) -> Result<EncodedPng, String> {
    let target_width = width.unwrap_or(image.width);
    let target_height = height.unwrap_or(image.height);
    if target_width == 0 || target_height == 0 {
        return Err(format!("Invalid target image dimensions {target_width}x{target_height}."));
    }
    let pixels = resize(image, target_width, target_height);
    Ok(EncodedPng { width: target_width, height: target_height, png: encode_png(&pixels, target_width, target_height) })
}

#[cfg(test)]
mod hover_tests {
    use super::*;

    /// A DXT1 file of `width` x `height` with `mips` declared mips; only the first `stored` mips carry their data
    /// (the rest is cut), `extra` bytes of the next mip are kept.
    fn dxt1(width: u32, height: u32, mips: u32, stored: usize, extra: usize) -> Vec<u8> {
        let mut dds = vec![0u8; 128];
        dds[0..4].copy_from_slice(b"DDS ");
        dds[4..8].copy_from_slice(&124u32.to_le_bytes());
        dds[12..16].copy_from_slice(&height.to_le_bytes());
        dds[16..20].copy_from_slice(&width.to_le_bytes());
        dds[28..32].copy_from_slice(&mips.to_le_bytes());
        dds[76..80].copy_from_slice(&32u32.to_le_bytes());
        dds[80..84].copy_from_slice(&4u32.to_le_bytes());
        dds[84..88].copy_from_slice(b"DXT1");
        for level in 0..stored.min(mips as usize) {
            let (w, h) = ((width >> level).max(1) as usize, (height >> level).max(1) as usize);
            dds.resize(dds.len() + w.div_ceil(4).max(1) * h.div_ceil(4).max(1) * 8, level as u8);
        }
        dds.resize(dds.len() + extra, 0);
        dds
    }

    fn chosen(dds: &[u8]) -> Option<usize> {
        choose_preview_mip(&inspect_dds_layout(dds).unwrap(), DDS_PREVIEW_EDGE)
    }

    #[test]
    fn mip_choice_for_every_layout_class() {
        // every mip stored: the smallest whose longer edge is at least 512
        assert_eq!(chosen(&dxt1(2048, 1024, 12, 12, 0)), Some(2));
        assert_eq!(chosen(&dxt1(1024, 1024, 11, 11, 0)), Some(1));
        // exactly 512 is enough
        assert_eq!(chosen(&dxt1(512, 512, 10, 10, 0)), Some(0));
        // the longer edge counts, not the shorter
        assert_eq!(chosen(&dxt1(1024, 64, 11, 11, 0)), Some(1));
        assert_eq!(chosen(&dxt1(64, 600, 10, 10, 0)), Some(0));
        // nothing reaches 512: the largest stored mip
        assert_eq!(chosen(&dxt1(256, 128, 9, 9, 0)), Some(0));
        // a single stored mip
        assert_eq!(chosen(&dxt1(4096, 4096, 13, 1, 0)), Some(0));
        // only the larger mips are stored (the data of the rest is cut): the last stored one that is big enough
        assert_eq!(chosen(&dxt1(2048, 2048, 12, 3, 0)), Some(2));
        assert_eq!(chosen(&dxt1(2048, 2048, 12, 2, 5)), Some(1));
        // the last stored mip is smaller than 512 and an earlier one is not: still the last big enough one
        assert_eq!(chosen(&dxt1(1024, 1024, 11, 3, 0)), Some(1));
        // a partly stored next mip is not present
        assert_eq!(chosen(&dxt1(1024, 1024, 11, 1, 100)), Some(0));
        // nothing is stored at all: none (the decode reports the truncation of mip 0)
        let none = dxt1(1024, 1024, 11, 0, 0);
        assert_eq!(chosen(&none), None);
        assert_eq!(dds_hover_png(&none).unwrap_err(), "Truncated DDS data for mip 0, surface 0");
        // an unsupported layout has no mips
        let mut unknown = dxt1(64, 64, 1, 1, 0);
        unknown[84..88].copy_from_slice(b"ABCD");
        assert_eq!(chosen(&unknown), None);
        assert_eq!(
            dds_hover_png(&unknown).unwrap_err(),
            "Mip layout is unsupported (unknown format or padded RGB rows)"
        );
    }

    /// The pixel cases of `esfMapDds` (BC1, BC2 and BC7 map backgrounds).
    #[test]
    fn map_backgrounds_decode_to_the_expected_pixels() {
        let header = |four_cc: &[u8; 4], data: usize| {
            let mut dds = vec![0u8; data];
            dds[0..4].copy_from_slice(b"DDS ");
            for (at, value) in [(4, 124u32), (12, 4), (16, 4), (76, 32), (80, 4)] {
                dds[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            dds[84..88].copy_from_slice(four_cc);
            dds
        };
        let colours = |dds: &mut Vec<u8>, at: usize, first: u16, second: u16, bits: u32| {
            dds[at..at + 2].copy_from_slice(&first.to_le_bytes());
            dds[at + 2..at + 4].copy_from_slice(&second.to_le_bytes());
            dds[at + 4..at + 8].copy_from_slice(&bits.to_le_bytes());
        };
        let dxt1_pixels = |first, second, bits| {
            let mut dds = header(b"DXT1", 136);
            colours(&mut dds, 128, first, second, bits);
            decode_dds(&dds).unwrap().pixels
        };
        assert_eq!(dxt1_pixels(0xf800, 0x001f, 0)[..4], [255, 0, 0, 255]);
        // The fourth palette entry of a punch-through block is transparent.
        assert_eq!(dxt1_pixels(0x001f, 0x001f, 3)[..4], [0, 0, 0, 0]);

        let mut dds = header(b"DXT3", 144);
        dds[128..132].copy_from_slice(&0xf0u32.to_le_bytes());
        colours(&mut dds, 136, 0xf800, 0x001f, 4);
        assert_eq!(decode_dds(&dds).unwrap().pixels[..8], [255, 0, 0, 0, 0, 0, 255, 255]);

        let dx10 = |format: u32, block: &[u8]| {
            let mut dds = header(b"DX10", 148);
            for (at, value) in [(128, format), (132, 3), (140, 1)] {
                dds[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            dds.extend_from_slice(block);
            decode_dds(&dds).unwrap()
        };
        assert_eq!(dx10(71, &[0x00, 0xf8, 0x1f, 0x00, 0, 0, 0, 0]).pixels[..4], [255, 0, 0, 255]);
        let block = |hex: &str| -> Vec<u8> {
            (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
        };
        assert_eq!(dx10(98, &block("c0ff1f000000fe7f0000000000000000")).pixels[..4], [254, 0, 0, 254]);
        // Mode 1, partition 0: the first and last texels have one bit shorter colour indices.
        let image = dx10(98, &block("02ff0f0000000000f0ff000000000000"));
        assert_eq!((image.width, image.height), (4, 4));
        assert_eq!(image.pixels[..4], [252, 0, 0, 255]);
        assert_eq!(image.pixels[60..64], [0, 0, 252, 255]);
    }

    #[test]
    fn present_marks_the_mips_whose_data_is_stored() {
        let layout = inspect_dds_layout(&dxt1(64, 64, 7, 3, 3)).unwrap();
        let present: Vec<bool> = layout.mips.iter().map(|mip| mip.present).collect();
        assert_eq!(present, [true, true, true, false, false, false, false]);
        // 64x64 DXT1 is 16 x 16 blocks of 8 bytes
        assert_eq!(layout.mips[1].offset, 128 + 16 * 16 * 8);
    }

    #[test]
    fn hover_png_decodes_the_chosen_mip() {
        let dds = dxt1(1024, 1024, 11, 11, 0);
        let png = dds_hover_png(&dds).unwrap();
        // IHDR: the 512x512 mip
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 512);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 512);
    }

    #[test]
    fn decode_dds_mip_errors_in_the_typescript_order_and_wording() {
        let dds = dxt1(16, 16, 3, 3, 0);
        assert_eq!(decode_dds_mip(&dds, 3, 0, usize::MAX).unwrap_err(), "Invalid DDS mip level 3");
        assert_eq!(decode_dds_mip(&dds, 0, 1, usize::MAX).unwrap_err(), "Invalid DDS surface 1");
        // level and surface are checked before the format
        let mut ati = dxt1(16, 16, 1, 1, 0);
        ati[84..88].copy_from_slice(b"ATI2");
        assert_eq!(decode_dds_mip(&ati, 1, 0, usize::MAX).unwrap_err(), "Invalid DDS mip level 1");
        assert_eq!(decode_dds_mip(&ati, 0, 0, usize::MAX).unwrap_err(), "PNG decoding is not supported for BC5_UNORM");
        let cut = dxt1(16, 16, 3, 2, 3);
        assert_eq!(decode_dds_mip(&cut, 2, 0, usize::MAX).unwrap_err(), "Truncated DDS data for mip 2, surface 0");
        assert_eq!(decode_dds_mip(&dds, 2, 0, usize::MAX).unwrap().width, 4);
        assert_eq!(
            decode_dds_mip(&dds, 0, 0, 255).unwrap_err(),
            "DDS preview exceeds the 255-pixel limit; select a smaller mip"
        );
        assert!(decode_dds_mip(&dds, 0, 0, 256).is_ok());
        // truncation is reported before the pixel limit
        assert_eq!(decode_dds_mip(&cut, 2, 0, 1).unwrap_err(), "Truncated DDS data for mip 2, surface 0");
    }

    #[test]
    fn the_pixel_guard_is_16_777_216_and_uses_grouped_digits() {
        // 4096 x 4097 BC1 is 16,781,312 pixels: over the limit
        let over = dxt1(4096, 4097, 1, 1, 0);
        assert_eq!(
            dds_hover_png(&over).unwrap_err(),
            "DDS preview exceeds the 16,777,216-pixel limit; select a smaller mip"
        );
        assert_eq!(group_thousands(16_777_216), "16,777,216");
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn unsupported_formats_name_their_reason() {
        for (cc, reason) in [
            (b"DXT2", "PNG decoding is not supported for BC2_UNORM_PREMULTIPLIED"),
            (b"DXT4", "PNG decoding is not supported for BC3_UNORM_PREMULTIPLIED"),
            (b"ATI1", "PNG decoding is not supported for BC4_UNORM"),
        ] {
            let mut dds = dxt1(8, 8, 1, 1, 0);
            dds[84..88].copy_from_slice(cc);
            assert_eq!(dds_hover_png(&dds).unwrap_err(), reason);
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// A DX10 header: BC1 sRGB, resource dimension 3 (2D) or 4 (volume).
    fn dx10(width: u32, height: u32, mips: u32, dimension: u32, depth: u32, array: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 148];
        bytes[..4].copy_from_slice(b"DDS ");
        for (at, value) in [
            (4, 124),
            (12, height),
            (16, width),
            (24, depth),
            (28, mips),
            (76, 32),
            (80, 4),
            (128, 72),
            (132, dimension),
            (140, array),
        ] {
            bytes[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        bytes[84..88].copy_from_slice(b"DX10");
        bytes
    }

    #[test]
    fn arrays_cubemaps_volumes_and_logical_lengths() {
        let header = dx10(9, 5, 4, 3, 1, 2);
        let layout = inspect_dds_header(&header, 148 + 144).expect("array");
        assert_eq!((layout.format.as_str(), layout.data_offset), ("BC1_UNORM_SRGB", 148));
        assert_eq!((layout.surface_count, layout.chain_bytes), (2, 72));
        assert_eq!(layout.expected_bytes, Some(148 + 144));
        let truncated = inspect_dds_header(&header, 148 + 50).expect("truncated");
        assert_eq!(truncated.expected_bytes, Some(148 + 144));
        assert!(truncated.mips[0].present && !truncated.mips[1].present);

        let mut cube = dx10(4, 4, 1, 3, 1, 1);
        cube[136] = 4;
        let layout = inspect_dds_layout(&cube).expect("cube");
        assert_eq!((layout.is_cubemap, layout.array_size, layout.surface_count), (true, 1, 6));

        let layout = inspect_dds_layout(&dx10(4, 4, 1, 4, 3, 1)).expect("volume");
        assert_eq!((layout.depth, layout.resource_dimension), (3, "3D"));
        assert_eq!(layout.mips[0].byte_length, 24);
        assert!(!layout.preview_supported);
        assert!(inspect_dds_header(&header, 100).is_err());
    }
}
