use std::fmt;

const QWORD_BYTES: usize = 8;
const GROUP_COUNTER_MASK: u64 = 31;

const MASK_CONSTANTS: [u64; 8] = [
    0x432F_9643_9F77_3428,
    0x7726_FDC1_5439_F654,
    0x35F4_3793_9FFF_7CCD,
    0x6432_7FCC_DF7E_F358,
    0x5432_6789_3246_4312,
    0xCCDE_FACD_3243_2146,
    0x4329_9F76_5832_1943,
    0x7739_FD01_4DF7_3254,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieCipherKey([u8; 16]);

impl MovieCipherKey {
    pub const fn from_post_vu0_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(self) -> [u8; 16] {
        self.0
    }
}

pub const MOVIE_CIPHER_KEY: MovieCipherKey = MovieCipherKey::from_post_vu0_bytes([
    0x66, 0x66, 0x54, 0x42, 0xB3, 0x79, 0xF0, 0xC7, 0xE7, 0xD5, 0x1E, 0x4B, 0x7B, 0xA4, 0x1C, 0x7D,
]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherError {
    UnalignedOffset { offset: u64 },
    UnalignedLength { length: usize },
    OffsetOverflow,
    Allocation,
    TrailingBytes { count: usize },
}

impl fmt::Display for CipherError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnalignedOffset { offset } => {
                write!(f, "movie cipher offset {offset} is not qword-aligned")
            }
            Self::UnalignedLength { length } => {
                write!(f, "movie cipher length {length} is not qword-aligned")
            }
            Self::OffsetOverflow => write!(f, "movie cipher absolute offset overflow"),
            Self::Allocation => write!(f, "movie cipher output allocation failed"),
            Self::TrailingBytes { count } => {
                write!(f, "movie cipher ended with {count} incomplete qword bytes")
            }
        }
    }
}

impl std::error::Error for CipherError {}

#[derive(Debug, Clone, Copy)]
pub struct MovieCipher {
    masks: [u64; 8],
}

impl MovieCipher {
    pub fn new(key: MovieCipherKey) -> Self {
        let bytes = key.as_bytes();
        let mut key0_bytes = [0_u8; 8];
        let mut key1_bytes = [0_u8; 8];
        key0_bytes.copy_from_slice(&bytes[..8]);
        key1_bytes.copy_from_slice(&bytes[8..]);
        let keys = [
            u64::from_le_bytes(key0_bytes),
            u64::from_le_bytes(key1_bytes),
        ];
        let mut masks = [0_u64; 8];
        for (index, mask) in masks.iter_mut().enumerate() {
            *mask = keys[index & 1] ^ MASK_CONSTANTS[index];
        }
        Self { masks }
    }

    pub fn decrypt_aligned_in_place(
        &self,
        absolute_offset: u64,
        bytes: &mut [u8],
    ) -> Result<(), CipherError> {
        if !absolute_offset.is_multiple_of(QWORD_BYTES as u64) {
            return Err(CipherError::UnalignedOffset {
                offset: absolute_offset,
            });
        }
        if !bytes.len().is_multiple_of(QWORD_BYTES) {
            return Err(CipherError::UnalignedLength {
                length: bytes.len(),
            });
        }
        let length = u64::try_from(bytes.len()).map_err(|_| CipherError::OffsetOverflow)?;
        absolute_offset
            .checked_add(length)
            .ok_or(CipherError::OffsetOverflow)?;

        let first_qword = absolute_offset / QWORD_BYTES as u64;
        let (qwords, remainder) = bytes.as_chunks_mut::<QWORD_BYTES>();
        debug_assert!(remainder.is_empty());
        for (relative, chunk) in qwords.iter_mut().enumerate() {
            let relative = u64::try_from(relative).map_err(|_| CipherError::OffsetOverflow)?;
            let qword_index = first_qword
                .checked_add(relative)
                .ok_or(CipherError::OffsetOverflow)?;
            let mask_index =
                usize::try_from(qword_index & 7).map_err(|_| CipherError::OffsetOverflow)?;
            let counter = (qword_index / 8) & GROUP_COUNTER_MASK;
            let mut encoded = [0_u8; QWORD_BYTES];
            encoded.copy_from_slice(chunk);
            let plain = (u64::from_le_bytes(encoded) ^ self.masks[mask_index])
                .wrapping_sub(57)
                .wrapping_sub(counter);
            chunk.copy_from_slice(&plain.to_le_bytes());
        }
        Ok(())
    }
}

/// Sequential adapter that accepts arbitrarily split encrypted input chunks.
/// It retains at most seven bytes and publishes only complete decrypted qwords.
#[derive(Debug, Clone)]
pub struct MovieDecryptor {
    cipher: MovieCipher,
    next_qword_offset: u64,
    pending: [u8; QWORD_BYTES],
    pending_len: usize,
}

impl MovieDecryptor {
    pub fn new(key: MovieCipherKey, absolute_offset: u64) -> Result<Self, CipherError> {
        if !absolute_offset.is_multiple_of(QWORD_BYTES as u64) {
            return Err(CipherError::UnalignedOffset {
                offset: absolute_offset,
            });
        }
        Ok(Self {
            cipher: MovieCipher::new(key),
            next_qword_offset: absolute_offset,
            pending: [0; QWORD_BYTES],
            pending_len: 0,
        })
    }

    pub const fn next_qword_offset(&self) -> u64 {
        self.next_qword_offset
    }

    pub const fn pending_len(&self) -> usize {
        self.pending_len
    }

    pub fn push(&mut self, mut input: &[u8], output: &mut Vec<u8>) -> Result<(), CipherError> {
        let publishable = self
            .pending_len
            .checked_add(input.len())
            .ok_or(CipherError::OffsetOverflow)?
            / QWORD_BYTES
            * QWORD_BYTES;
        output
            .try_reserve(publishable)
            .map_err(|_| CipherError::Allocation)?;

        if self.pending_len != 0 {
            let needed = QWORD_BYTES - self.pending_len;
            let copied = needed.min(input.len());
            self.pending[self.pending_len..self.pending_len + copied]
                .copy_from_slice(&input[..copied]);
            self.pending_len += copied;
            input = &input[copied..];
            if self.pending_len < QWORD_BYTES {
                return Ok(());
            }
            let mut qword = self.pending;
            self.decrypt_and_publish(&mut qword, output)?;
            self.pending_len = 0;
        }

        let whole_len = input.len() / QWORD_BYTES * QWORD_BYTES;
        if whole_len != 0 {
            let start = output.len();
            output.extend_from_slice(&input[..whole_len]);
            self.cipher.decrypt_aligned_in_place(
                self.next_qword_offset,
                &mut output[start..start + whole_len],
            )?;
            self.next_qword_offset = self
                .next_qword_offset
                .checked_add(u64::try_from(whole_len).map_err(|_| CipherError::OffsetOverflow)?)
                .ok_or(CipherError::OffsetOverflow)?;
            input = &input[whole_len..];
        }

        self.pending[..input.len()].copy_from_slice(input);
        self.pending_len = input.len();
        Ok(())
    }

    pub fn finish(&self) -> Result<(), CipherError> {
        if self.pending_len == 0 {
            Ok(())
        } else {
            Err(CipherError::TrailingBytes {
                count: self.pending_len,
            })
        }
    }

    fn decrypt_and_publish(
        &mut self,
        qword: &mut [u8; QWORD_BYTES],
        output: &mut Vec<u8>,
    ) -> Result<(), CipherError> {
        self.cipher
            .decrypt_aligned_in_place(self.next_qword_offset, qword)?;
        output.extend_from_slice(qword);
        self.next_qword_offset = self
            .next_qword_offset
            .checked_add(QWORD_BYTES as u64)
            .ok_or(CipherError::OffsetOverflow)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/cipher/tests.rs"]
mod tests;
