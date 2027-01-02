//! `.animpack` bundles: a u32 file count, then per file a u16-length name, a u32 size and the bytes.
use std::ops::Range;

/// The files of a bundle as their names and byte ranges; `None` for a truncated or corrupt one.
pub fn parse_animpack(data: &[u8]) -> Option<Vec<(String, Range<usize>)>> {
    let take = |offset: &mut usize, length: usize| -> Option<Range<usize>> {
        let end = offset.checked_add(length)?;
        (end <= data.len()).then(|| std::mem::replace(offset, end)..end)
    };
    let mut offset = 0;
    let count = u32::from_le_bytes(data.get(take(&mut offset, 4)?)?.try_into().ok()?);
    let mut files = Vec::new();
    for _ in 0..count {
        let length = u16::from_le_bytes(data.get(take(&mut offset, 2)?)?.try_into().ok()?);
        let name = data[take(&mut offset, usize::from(length))?].iter().map(|&b| char::from(b)).collect();
        let size = u32::from_le_bytes(data.get(take(&mut offset, 4)?)?.try_into().ok()?);
        files.push((name, take(&mut offset, usize::try_from(size).ok()?)?));
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_listed_and_corrupt_bundles_refused() {
        let mut data = 2u32.to_le_bytes().to_vec();
        for (name, bytes) in [("a/x.bin", &b"one"[..]), ("b.bin", &b""[..])] {
            data.extend_from_slice(&(name.len() as u16).to_le_bytes());
            data.extend_from_slice(name.as_bytes());
            data.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            data.extend_from_slice(bytes);
        }
        let files = parse_animpack(&data).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].0.as_str(), &data[files[0].1.clone()]), ("a/x.bin", &b"one"[..]));
        assert!(files[1].1.is_empty());
        for length in 0..data.len() {
            assert_eq!(parse_animpack(&data[..length]), None, "cut at {length}");
        }
        assert_eq!(parse_animpack(&u32::MAX.to_le_bytes()), None);
    }
}
