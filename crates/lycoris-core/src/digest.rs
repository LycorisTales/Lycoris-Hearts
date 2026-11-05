//! The project's content digest: rapidhash v3, whose output is fixed across
//! crate versions.
//!
//! It replaced a pure-Rust SHA-256 on 2026-11-04 (fix log §139). Nothing
//! here faces an adversary, so a cryptographic hash bought nothing, and
//! SHA-256 cost the simulation thread 3-7 ms a Run. The 64-bit result fills
//! the first eight bytes of the existing 32-byte digest fields; the rest are
//! zero.
use rapidhash::v3::{RapidSecrets, RapidStreamHasherV3};

static SECRETS: RapidSecrets = RapidSecrets::seed(0);
const HEX: &[u8; 16] = b"0123456789abcdef";

/// Streaming digest state.
pub struct Digest {
    hash: RapidStreamHasherV3<'static>,
}

impl std::fmt::Debug for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Digest")
    }
}

impl Default for Digest {
    fn default() -> Self {
        Self::new()
    }
}

impl Digest {
    pub fn new() -> Self {
        Self {
            hash: RapidStreamHasherV3::new(&SECRETS),
        }
    }

    /// Digest of a complete byte slice, as lowercase hex.
    pub fn digest_hex(data: &[u8]) -> String {
        let mut digest = Self::new();
        digest.update(data);
        digest.finish_hex()
    }

    pub fn update(&mut self, data: &[u8]) {
        self.hash.write(data);
    }

    /// Append an ordered stream of little-endian u32 words.
    pub fn update_words_le(&mut self, produce: impl FnOnce(&mut dyn FnMut(u32))) {
        let mut block = [0u8; 256];
        let mut used = 0;
        produce(&mut |word| {
            block[used..used + 4].copy_from_slice(&word.to_le_bytes());
            used += 4;
            if used == block.len() {
                self.hash.write(&block);
                used = 0;
            }
        });
        self.hash.write(&block[..used]);
    }

    pub fn finish(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[..8].copy_from_slice(&self.hash.finish().to_le_bytes());
        out
    }

    pub fn finish_hex(self) -> String {
        let mut hex = String::with_capacity(64);
        for byte in self.finish() {
            hex.push(HEX[(byte >> 4) as usize] as char);
            hex.push(HEX[(byte & 15) as usize] as char);
        }
        hex
    }
}

#[cfg(test)]
#[path = "../tests/unit/digest/tests.rs"]
mod tests;
