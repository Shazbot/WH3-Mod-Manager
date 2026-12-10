//! SHA-256 (FIPS 180-4), written out here because no hash crate is a dependency of this workspace. Used for the
//! content-addressed map image files (`esf-map-images/<sha256>.png`) and the vanilla loc cache stamp (`contentSha256`).
//! On x86-64 CPUs with the SHA extensions (`is_x86_feature_detected!("sha")`) the blocks go through `sha256rnds2`;
//! everywhere else the portable code below runs. Both give the same digest.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be,
    0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa,
    0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85,
    0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
    0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f,
    0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (i, chunk) in block.chunks_exact(4).enumerate() {
        w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (slot, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(add);
    }
}

/// Runs `blocks` (a multiple of 64 bytes) through the compression function, hardware assisted when the CPU has it.
fn compress_blocks(state: &mut [u32; 8], blocks: &[u8], hardware: bool) {
    #[cfg(target_arch = "x86_64")]
    if hardware {
        shani::compress_blocks(state, blocks);
        return;
    }
    let _ = hardware;
    for block in blocks.as_chunks::<64>().0 {
        compress(state, block);
    }
}

fn hardware_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        shani::available()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn digest_hex(data: &[u8], hardware: bool) -> String {
    let mut state: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let whole = data.len() - data.len() % 64;
    compress_blocks(&mut state, &data[..whole], hardware);
    let mut tail = data[whole..].to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    compress_blocks(&mut state, &tail, hardware);
    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// The lowercase hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    digest_hex(data, hardware_available())
}

/// Incremental SHA-256 for data that is read in chunks (a file hash that must not hold the file in memory).
pub struct Sha256Hasher {
    state: [u32; 8],
    pending: Vec<u8>,
    length: u64,
    hardware: bool,
}

impl Sha256Hasher {
    pub fn new() -> Self {
        Self {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            pending: Vec::with_capacity(64),
            length: 0,
            hardware: hardware_available(),
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.length += data.len() as u64;
        if !self.pending.is_empty() {
            let take = (64 - self.pending.len()).min(data.len());
            self.pending.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.pending.len() < 64 {
                return;
            }
            compress_blocks(&mut self.state, &self.pending, self.hardware);
            self.pending.clear();
        }
        let whole = data.len() - data.len() % 64;
        compress_blocks(&mut self.state, &data[..whole], self.hardware);
        self.pending.extend_from_slice(&data[whole..]);
    }

    /// The lowercase hex digest of everything passed to `update`.
    pub fn finalize_hex(mut self) -> String {
        let mut tail = std::mem::take(&mut self.pending);
        tail.push(0x80);
        while tail.len() % 64 != 56 {
            tail.push(0);
        }
        tail.extend_from_slice(&(self.length * 8).to_be_bytes());
        compress_blocks(&mut self.state, &tail, self.hardware);
        self.state.iter().map(|word| format!("{word:08x}")).collect()
    }
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

/// The x86-64 SHA extensions path (`sha256rnds2`, `sha256msg1`, `sha256msg2`), the layout of Intel's reference code.
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod shani {
    use super::K;
    use std::arch::x86_64::*;

    pub fn available() -> bool {
        is_x86_feature_detected!("sha")
            && is_x86_feature_detected!("sse2")
            && is_x86_feature_detected!("ssse3")
            && is_x86_feature_detected!("sse4.1")
    }

    /// Callers check [`available`] first.
    pub fn compress_blocks(state: &mut [u32; 8], blocks: &[u8]) {
        debug_assert!(blocks.len().is_multiple_of(64) && available());
        // SAFETY: `available()` confirmed the `sha`, `sse2`, `ssse3` and `sse4.1` features this function needs.
        unsafe { compress_blocks_shani(state, blocks) }
    }

    #[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
    unsafe fn compress_blocks_shani(state: &mut [u32; 8], blocks: &[u8]) {
        unsafe {
            let mask = _mm_set_epi64x(0x0c0d0e0f08090a0b_u64 as i64, 0x0405060700010203_u64 as i64);
            // state = a..h; the instructions want ABEF and CDGH.
            let mut tmp = _mm_loadu_si128(state.as_ptr().cast());
            let mut state1 = _mm_loadu_si128(state.as_ptr().add(4).cast());
            tmp = _mm_shuffle_epi32(tmp, 0xB1); // CDAB
            state1 = _mm_shuffle_epi32(state1, 0x1B); // EFGH
            let mut state0 = _mm_alignr_epi8(tmp, state1, 8); // ABEF
            state1 = _mm_blend_epi16(state1, tmp, 0xF0); // CDGH

            for block in blocks.as_chunks::<64>().0 {
                let (save0, save1) = (state0, state1);
                let mut w = [_mm_setzero_si128(); 4];
                for (i, slot) in w.iter_mut().enumerate() {
                    *slot = _mm_shuffle_epi8(_mm_loadu_si128(block.as_ptr().add(i * 16).cast()), mask);
                }
                for group in 0..16 {
                    let current = if group < 4 {
                        w[group]
                    } else {
                        // W[g] = msg2(msg1(W[g-4], W[g-3]) + alignr(W[g-1], W[g-2], 4), W[g-1])
                        let (w4, w3, w2, w1) = (w[group & 3], w[(group + 1) & 3], w[(group + 2) & 3], w[(group + 3) & 3]);
                        let sum = _mm_add_epi32(_mm_sha256msg1_epu32(w4, w3), _mm_alignr_epi8(w1, w2, 4));
                        let next = _mm_sha256msg2_epu32(sum, w1);
                        w[group & 3] = next;
                        next
                    };
                    let mut msg = _mm_add_epi32(current, _mm_loadu_si128(K.as_ptr().add(group * 4).cast()));
                    state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
                    msg = _mm_shuffle_epi32(msg, 0x0E);
                    state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
                }
                state0 = _mm_add_epi32(state0, save0);
                state1 = _mm_add_epi32(state1, save1);
            }

            tmp = _mm_shuffle_epi32(state0, 0x1B); // FEBA
            state1 = _mm_shuffle_epi32(state1, 0xB1); // DCHG
            state0 = _mm_blend_epi16(tmp, state1, 0xF0); // DCBA
            state1 = _mm_alignr_epi8(state1, tmp, 8); // HGFE
            _mm_storeu_si128(state.as_mut_ptr().cast(), state0);
            _mm_storeu_si128(state.as_mut_ptr().add(4).cast(), state1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{digest_hex, hardware_available, sha256_hex, Sha256Hasher};

    /// Both the portable code and (when this CPU has it) the SHA extensions path must give the same digest.
    fn paths(data: &[u8]) -> Vec<String> {
        let mut digests = vec![digest_hex(data, false)];
        if hardware_available() {
            digests.push(digest_hex(data, true));
        }
        assert_eq!(*digests.last().unwrap(), sha256_hex(data));
        digests
    }

    fn check(data: &[u8], expected: &str) {
        for digest in paths(data) {
            assert_eq!(digest, expected);
        }
    }

    #[test]
    fn matches_the_published_vectors() {
        check(b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        check(b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        check(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        );
        let million_a = vec![b'a'; 1_000_000];
        check(&million_a, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    /// xorshift32 bytes `(x >>> 11) & 255` from `x = seed | 1` (13, 17, 5 shifts), generated identically in Node for the fixture.
    fn stream(seed: u32, len: usize) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 11) as u8
            })
            .collect()
    }

    /// Node `crypto.createHash("sha256")` over xorshift32 inputs of every padding-relevant length, on both paths.
    #[test]
    fn matches_node_crypto_on_random_inputs() {
        let fixture = include_str!("sha256_node_fixture.txt");
        let mut checked = 0;
        for line in fixture.lines().filter(|line| !line.starts_with('#') && !line.is_empty()) {
            let mut parts = line.split(' ');
            let seed: u32 = parts.next().unwrap().parse().unwrap();
            let len: usize = parts.next().unwrap().parse().unwrap();
            check(&stream(seed, len), parts.next().unwrap());
            checked += 1;
        }
        assert!(checked >= 200, "{checked}");
        eprintln!("sha256 paths checked: {} (hardware: {})", checked, hardware_available());
    }

    #[test]
    fn incremental_hasher_matches_one_shot_for_every_split() {
        let data: Vec<u8> = (0..300u32).map(|i| (i * 7 + 3) as u8).collect();
        for length in [0usize, 1, 55, 56, 63, 64, 65, 127, 128, 300] {
            let expected = sha256_hex(&data[..length]);
            for chunk in [1usize, 7, 63, 64, 65, 200] {
                let mut hasher = Sha256Hasher::new();
                for piece in data[..length].chunks(chunk) {
                    hasher.update(piece);
                }
                assert_eq!(hasher.finalize_hex(), expected, "length {length} chunk {chunk}");
            }
        }
    }
}
