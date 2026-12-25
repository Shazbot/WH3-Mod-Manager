//! SHA-256 (lower-case hex) and canonical Base64, as `crypto.createHash("sha256")` and `Buffer#toString("base64")`.

pub use whmm_core::sha256::{sha256_hex, Sha256Hasher as Sha256};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub use whmm_core::db::base64_string as base64_encode;

/// `Buffer.from(text, "base64")` for text whose alphabet and padding were checked: decoding stops at the first `=` or other
/// byte outside the alphabet; trailing bits of an incomplete group are dropped.
pub fn base64_decode_lenient(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut accumulator, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let Some(value) = ALPHABET.iter().position(|candidate| *candidate == byte) else { break };
        accumulator = (accumulator << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let long = vec![b'a'; 1000];
        assert_eq!(sha256_hex(&long), "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3");
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_decode_lenient("TWFu"), b"Man");
        assert_eq!(base64_decode_lenient("TWE="), b"Ma");
        assert_eq!(base64_decode_lenient("TQ=="), b"M");
        // incremental updates in odd pieces give the one-shot hash
        let mut hasher = Sha256::new();
        for piece in long.chunks(37) {
            hasher.update(piece);
        }
        assert_eq!(hasher.finalize_hex(), "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3");
    }
}
