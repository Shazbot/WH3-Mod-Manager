//! Low-resolution copies of DDS files by dropping top mips. Port of `build_textures.py`: only plain 2D block
//! compressed textures, cube maps and arrays, and large uncompressed pictures without a data-like name. Dimensions
//! stay whole multiples of 4 (the D3D11 rule for block compression).

/// Why a file is left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Unreadable,
    Format,
    AlreadySmall,
    BadLength,
}

/// Uncompressed flat pictures with such a name are data.
const DATA_NAMES: [&str; 14] = [
    "lut", "noise", "ramp", "gradient", "lookup", "height", "random", "dither", "_uv", "_pos", "_quat", "_vert", "_id.",
    "flow",
];

struct Header {
    width: u32,
    height: u32,
    mips: u32,
    /// Bytes per 4x4 block, or 0 for an uncompressed format.
    block: u64,
    /// Bits per pixel of an uncompressed format, 0 if unknown.
    bits: u64,
    faces: u64,
    cube: bool,
    volume: bool,
    data: usize,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

fn block_of_dxgi(format: u32) -> u64 {
    match format {
        71 | 72 | 80 | 81 => 8,
        74..=78 | 83 | 84 | 95 | 96 | 98 | 99 => 16,
        _ => 0,
    }
}

fn bits_of_dxgi(format: u32) -> u64 {
    match format {
        2 => 128,
        10 | 11 => 64,
        24 | 26 | 28 | 29 | 34 | 35 | 41 | 87 | 91 => 32,
        49 | 54 | 56 => 16,
        61 => 8,
        _ => 0,
    }
}

fn header(d: &[u8]) -> Option<Header> {
    if d.get(..4)? != b"DDS " || d.len() < 128 {
        return None;
    }
    let (height, width, mips) = (u32_at(d, 12)?, u32_at(d, 16)?, u32_at(d, 28)?);
    let four: [u8; 4] = d.get(84..88)?.try_into().ok()?;
    let code = u32::from_le_bytes(four);
    let caps2 = u32_at(d, 112)?;
    let mut data = 128;
    let mut cube = caps2 & 0x200 != 0;
    let mut volume = caps2 & 0x20_0000 != 0;
    let mut faces = if cube { u64::from((caps2 & 0xfc00).count_ones()) } else { 1 };
    let mut block = match &four {
        b"DXT1" | b"ATI1" | b"BC4U" => 8,
        b"DXT3" | b"DXT5" | b"ATI2" | b"BC5U" => 16,
        _ => 0,
    };
    let mut bits = 0;
    if &four == b"DX10" {
        let (format, dimension, misc, array) = (u32_at(d, 128)?, u32_at(d, 132)?, u32_at(d, 136)?, u32_at(d, 140)?);
        data = 148;
        block = block_of_dxgi(format);
        bits = bits_of_dxgi(format);
        cube = misc & 4 != 0;
        volume = dimension == 4;
        faces = u64::from(array.max(1)) * if cube { 6 } else { 1 };
    } else if block == 0 {
        // the Direct3D 9 numbers of the float formats, else the bit count of a plain RGB format
        bits = match code {
            0 => u64::from(u32_at(d, 88)?),
            111 => 16,
            112 | 114 => 32,
            113 | 115 | 36 => 64,
            116 => 128,
            _ => 0,
        };
    }
    Some(Header { width, height, mips: mips.max(1), block, bits, faces, cube, volume, data })
}

fn level_size(h: &Header, level: u32) -> Option<u64> {
    let shift = |v: u32| u64::from(v.checked_shr(level).unwrap_or(0).max(1));
    let (width, height) = (shift(h.width), shift(h.height));
    if h.block != 0 {
        width.div_ceil(4).checked_mul(height.div_ceil(4))?.checked_mul(h.block)
    } else {
        width.checked_mul(h.bits)?.div_ceil(8).checked_mul(height)
    }
}

/// `name` uses `/`.
fn allowed(name: &str, h: &Header) -> bool {
    let lower = name.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    if h.volume || (h.block == 0 && h.bits == 0) || lower.contains("/alpha/") || file.starts_with("ui_") {
        return false;
    }
    h.block != 0 || h.cube || (h.width.min(h.height) >= 512 && !DATA_NAMES.iter().any(|part| lower.contains(part)))
}

/// The copy of `d` without its top levels. `fixed`: drop that many levels, so textures that share an array stay
/// matched; `None`: drop until the longer side is at most 64. `name` uses `/`.
pub fn shrink(d: &[u8], name: &str, fixed: Option<u32>) -> Result<Vec<u8>, Skip> {
    let h = header(d).ok_or(Skip::Unreadable)?;
    if !allowed(name, &h) {
        return Err(Skip::Format);
    }
    let multiple = if h.block != 0 { 8 } else { 2 };
    let (mut width, mut height, mut drop) = (h.width, h.height, 0u32);
    while drop < h.mips - 1
        && width % multiple == 0
        && height % multiple == 0
        && fixed.map_or(width.max(height) > 64, |levels| drop < levels)
    {
        width /= 2;
        height /= 2;
        drop += 1;
    }
    if drop == 0 {
        return Err(Skip::AlreadySmall);
    }
    // a longer chain than a 2^31 texture has is nonsense
    if h.mips > 32 || h.faces == 0 {
        return Err(Skip::BadLength);
    }
    let levels = (0..h.mips).map(|k| level_size(&h, k)).collect::<Option<Vec<u64>>>().ok_or(Skip::BadLength)?;
    let sum = |sizes: &[u64]| sizes.iter().try_fold(0u64, |total, &size| total.checked_add(size));
    let chain = sum(&levels).ok_or(Skip::BadLength)?;
    let skip = sum(&levels[..drop as usize]).ok_or(Skip::BadLength)?;
    let expected = chain.checked_mul(h.faces).and_then(|size| size.checked_add(h.data as u64));
    if expected != Some(d.len() as u64) {
        return Err(Skip::BadLength);
    }
    // everything below is within `d.len()`, so it fits a usize
    let (chain, skip) = (chain as usize, skip as usize);
    let pitch = if h.block != 0 { levels[drop as usize] } else { (u64::from(width) * h.bits).div_ceil(8) };
    let pitch = u32::try_from(pitch).map_err(|_| Skip::BadLength)?;
    let mut out = Vec::with_capacity(h.data + (chain - skip) * h.faces as usize);
    out.extend_from_slice(&d[..h.data]);
    for (offset, value) in [(12, height), (16, width), (20, pitch), (28, h.mips - drop)] {
        out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    // the header alone holds no level when the chain is empty
    if chain > 0 {
        for face in d[h.data..].chunks_exact(chain) {
            out.extend_from_slice(&face[skip..]);
        }
    }
    Ok(out)
}
