use crate::transport::StereoFrame;
use std::{error, fmt};

/// Direct SPU2 AutoDMA output rate reached by `Csd_ 0x2184..0x21A8` through
/// `Csm_` export 27 and `libsd` `sceSdBlockTrans`.
pub const MOVIE_PCM_SAMPLE_RATE: u32 = 48_000;
pub const MOVIE_PCM_CHANNELS: usize = 2;
pub const MOVIE_PCM_SAMPLE_BYTES: usize = 2;

/// One channel plane in `Csd_ 0x3358`; the second starts at base `+0x800`.
pub const MOVIE_PCM_PLANE_BYTES: usize = 0x800;
/// `Csd_ 0x33D0` selects `0x400` samples for an ordinary plane pair.
pub const MOVIE_PCM_BLOCK_FRAMES: usize = 0x400;
pub const MOVIE_PCM_BLOCK_BYTES: usize = MOVIE_PCM_PLANE_BYTES * MOVIE_PCM_CHANNELS;

pub const MOVIE_PCM_TRANSFER_BYTES: usize = 0x2000;
pub const MOVIE_PCM_TRANSFER_FRAMES: usize = MOVIE_PCM_BLOCK_FRAMES * 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushReport {
    /// Bytes accepted from this call. A caller with more input calls again with
    /// the unconsumed suffix after handling any produced transfer.
    pub consumed_bytes: usize,
    /// Either zero or [`MOVIE_PCM_TRANSFER_FRAMES`].
    pub produced_frames: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Complete,
    /// One valid plane pair remains after the last complete `0x2000` transfer.
    /// Movies 4 and 5 have this retail shape. The console path holds it rather
    /// than manufacturing a second block to force a transfer.
    HeldLayoutBlock {
        bytes: usize,
        frames: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmError {
    /// The selector-free stream ended within a `0x1000` plane pair.
    PartialLayoutBlock { bytes: usize },
}

impl fmt::Display for PcmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PartialLayoutBlock { bytes } => write!(
                formatter,
                "movie PCM ends with {bytes} bytes outside a complete 0x1000-byte layout block"
            ),
        }
    }
}

impl error::Error for PcmError {}

/// Decode one exact retail plane pair into caller-owned interleaved PCM.
///
/// Original USA `Csd_ 0x3398` sets the second source to base `+0x800`,
/// `0x33D0` selects `0x400` samples, and `0x3408..0x342C` copies one halfword
/// from each source to distinct channel planes. The later `Csd_ 0x1F4C` path
/// preserves those channel identities while repacking for SPU2 AutoDMA.
pub fn decode_block(
    block: &[u8; MOVIE_PCM_BLOCK_BYTES],
    output: &mut [StereoFrame; MOVIE_PCM_BLOCK_FRAMES],
) {
    decode_block_slices(block, output);
}

fn decode_block_slices(block: &[u8], output: &mut [StereoFrame]) {
    debug_assert_eq!(block.len(), MOVIE_PCM_BLOCK_BYTES);
    debug_assert_eq!(output.len(), MOVIE_PCM_BLOCK_FRAMES);
    for (frame, stereo) in output.iter_mut().enumerate() {
        let left = frame * MOVIE_PCM_SAMPLE_BYTES;
        let right = MOVIE_PCM_PLANE_BYTES + left;
        stereo[0] = i16::from_le_bytes([block[left], block[left + 1]]);
        stereo[1] = i16::from_le_bytes([block[right], block[right + 1]]);
    }
}

pub struct MoviePcmDecoder {
    carry: [u8; MOVIE_PCM_TRANSFER_BYTES],
    carry_len: usize,
}

impl MoviePcmDecoder {
    pub const fn new() -> Self {
        Self {
            carry: [0; MOVIE_PCM_TRANSFER_BYTES],
            carry_len: 0,
        }
    }

    pub const fn buffered_bytes(&self) -> usize {
        self.carry_len
    }

    pub const fn input_capacity(&self) -> usize {
        MOVIE_PCM_TRANSFER_BYTES - self.carry_len
    }

    /// Accept as much of `input` as fits before the next console transfer.
    /// When the transfer becomes complete, decode its two layout blocks into
    /// `output`, reset the carry length, and report 2,048 produced frames.
    pub fn push(
        &mut self,
        input: &[u8],
        output: &mut [StereoFrame; MOVIE_PCM_TRANSFER_FRAMES],
    ) -> PushReport {
        let consumed = input.len().min(self.input_capacity());
        let end = self.carry_len + consumed;
        self.carry[self.carry_len..end].copy_from_slice(&input[..consumed]);
        self.carry_len = end;

        if self.carry_len != MOVIE_PCM_TRANSFER_BYTES {
            return PushReport {
                consumed_bytes: consumed,
                produced_frames: 0,
            };
        }

        let (first_input, second_input) = self.carry.split_at(MOVIE_PCM_BLOCK_BYTES);
        let (first_output, second_output) = output.split_at_mut(MOVIE_PCM_BLOCK_FRAMES);
        decode_block_slices(first_input, first_output);
        decode_block_slices(second_input, second_output);
        self.carry_len = 0;
        PushReport {
            consumed_bytes: consumed,
            produced_frames: MOVIE_PCM_TRANSFER_FRAMES,
        }
    }

    pub fn finish(self) -> Result<Finish, PcmError> {
        match self.carry_len {
            0 => Ok(Finish::Complete),
            MOVIE_PCM_BLOCK_BYTES => Ok(Finish::HeldLayoutBlock {
                bytes: MOVIE_PCM_BLOCK_BYTES,
                frames: MOVIE_PCM_BLOCK_FRAMES,
            }),
            bytes => Err(PcmError::PartialLayoutBlock { bytes }),
        }
    }
}

impl Default for MoviePcmDecoder {
    fn default() -> Self {
        Self::new()
    }
}
