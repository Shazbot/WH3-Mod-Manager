//! The front-coded string block of the vanilla pack index (`src/vanillaDbCache/frontCodedBlock.ts`), read side only.
//!
//! Entries are UTF-16 code unit sequences: the TypeScript code compares and slices JS strings, so ordering,
//! `startsWith` and the shared-prefix arithmetic all work on code units. Reads are as lenient as the TypeScript
//! ones: a missing byte reads as 0, a missing checkpoint is a `NaN` offset (`None`), so a damaged block gives the
//! same garbage on both sides.
use crate::vanilla_db_cache::decode::front_coded_step;
use crate::vanilla_db_cache::FRONT_CODED_CHECKPOINT_INTERVAL as INTERVAL;

#[derive(Debug, Clone)]
pub struct FrontCodedBlock {
    pub bytes: Vec<u8>,
    /// Byte offset of the first entry of each chunk.
    pub checkpoints: Vec<u32>,
    pub count: usize,
}

impl FrontCodedBlock {
    fn checkpoint(&self, chunk: usize) -> Option<usize> {
        self.checkpoints.get(chunk).map(|&c| c as usize)
    }

    /// `readFrontCodedEntry`: `None` where TypeScript returns `undefined` (rank outside the block).
    pub fn entry(&self, rank: usize) -> Option<Vec<u16>> {
        if rank >= self.count {
            return None;
        }
        let chunk_start = rank / INTERVAL * INTERVAL;
        let mut offset = self.checkpoint(chunk_start / INTERVAL);
        let mut value = Vec::new();
        for _ in chunk_start..=rank {
            offset = front_coded_step(&self.bytes, offset, &mut value);
        }
        Some(value)
    }

    /// `forEachFrontCodedEntry`: every value in rank order; `visit` returns false to stop.
    pub fn for_each(&self, mut visit: impl FnMut(usize, &[u16]) -> bool) {
        let mut offset = Some(0usize);
        let mut value: Vec<u16> = Vec::new();
        for rank in 0..self.count {
            offset = front_coded_step(&self.bytes, offset, &mut value);
            if !visit(rank, &value) {
                return;
            }
        }
    }

    /// `forEachFrontCodedEntryInRange`: ranks `[start, end)` without restarting at every entry.
    pub fn for_each_in_range(&self, start: usize, end: usize, mut visit: impl FnMut(usize, &[u16]) -> bool) {
        let bounded_end = self.count.min(end.max(start));
        if start >= bounded_end {
            return;
        }
        let chunk_start = start / INTERVAL * INTERVAL;
        let mut offset = self.checkpoint(chunk_start / INTERVAL);
        let mut value: Vec<u16> = Vec::new();
        for rank in chunk_start..bounded_end {
            offset = front_coded_step(&self.bytes, offset, &mut value);
            if rank >= start && !visit(rank, &value) {
                return;
            }
        }
    }

    /// `findFrontCodedLowerBound`: rank of the first value not ordered before `target`.
    pub fn lower_bound(&self, target: &[u16]) -> usize {
        if self.count == 0 {
            return 0;
        }
        let mut low_chunk = 0usize;
        let mut high_chunk = self.checkpoints.len();
        while low_chunk < high_chunk {
            let mid = (low_chunk + high_chunk) >> 1;
            match self.entry(mid * INTERVAL) {
                Some(chunk_start_value) if chunk_start_value.as_slice() < target => low_chunk = mid + 1,
                _ => high_chunk = mid,
            }
        }
        let search_chunk = low_chunk.saturating_sub(1);
        let scan_start = search_chunk * INTERVAL;
        let scan_end = self.count.min(scan_start + INTERVAL);
        let mut offset = self.checkpoint(search_chunk);
        let mut value = Vec::new();
        for rank in scan_start..scan_end {
            offset = front_coded_step(&self.bytes, offset, &mut value);
            if value.as_slice() >= target {
                return rank;
            }
        }
        scan_end
    }

    /// `findFrontCodedRank`: rank of an exact value.
    pub fn find_rank(&self, target: &[u16]) -> Option<usize> {
        let rank = self.lower_bound(target);
        if rank >= self.count {
            return None;
        }
        (self.entry(rank).as_deref() == Some(target)).then_some(rank)
    }

    /// `findFrontCodedPrefixRange`: the half-open rank range of every value starting with `prefix`.
    pub fn prefix_range(&self, prefix: &[u16]) -> (usize, usize) {
        let start = self.lower_bound(prefix);
        let mut chunk_index = start / INTERVAL;
        let mut rank = chunk_index * INTERVAL;
        // `checkpoints[chunkIndex] ?? 0`
        let mut offset = Some(self.checkpoint(chunk_index).unwrap_or(0));
        let mut value: Vec<u16> = Vec::new();
        while rank < self.count {
            if rank.is_multiple_of(INTERVAL) {
                chunk_index = rank / INTERVAL;
                offset = self.checkpoint(chunk_index);
            }
            offset = front_coded_step(&self.bytes, offset, &mut value);
            if rank >= start && !value.starts_with(prefix) {
                return (start, rank);
            }
            rank += 1;
        }
        (start, self.count)
    }
}

#[cfg(test)]
pub(crate) fn build_block(sorted: &[Vec<u16>]) -> FrontCodedBlock {
    // Test-only mirror of `buildFrontCodedBlock` (the builder stays TypeScript).
    fn varint(out: &mut Vec<u8>, mut v: usize) {
        while v >= 0x80 {
            out.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    let mut bytes = Vec::new();
    let mut checkpoints = Vec::new();
    let mut previous: &[u16] = &[];
    for (rank, value) in sorted.iter().enumerate() {
        let mut shared = 0;
        if rank.is_multiple_of(INTERVAL) {
            checkpoints.push(bytes.len() as u32);
        } else {
            let limit = previous.len().min(value.len());
            while shared < limit && previous[shared] == value[shared] {
                shared += 1;
            }
            if shared > 0 && (0xd800..=0xdbff).contains(&previous[shared - 1]) {
                shared -= 1;
            }
        }
        let suffix = String::from_utf16_lossy(&value[shared..]).into_bytes();
        varint(&mut bytes, shared);
        varint(&mut bytes, suffix.len());
        bytes.extend_from_slice(&suffix);
        previous = value;
    }
    FrontCodedBlock { bytes, checkpoints, count: sorted.len() }
}
