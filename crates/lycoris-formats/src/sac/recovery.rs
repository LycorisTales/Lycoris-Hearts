//! Contiguous-frame recovery policy from Csd 0x2734 and 0x2f74.
//! Chunk markers, ring refills, seeking and final-sequence handling are caller-owned.
use super::{Frame, frame_crc};
use std::io;

/// Original mode 2 retains damaged input; other inspected modes advance it.
/// Choose from verified playback setup, not from the frame header.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum DamagedInput {
    Retain,
    Advance,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    /// Keep the cursor and refill the contiguous input. Recovery becomes active.
    NeedMore {
        required: usize,
    },

    Damaged {
        sequence: u16,
        consumed: usize,
    },
    /// Verified dependent frame discarded while awaiting independent coefficients.
    Skipped {
        sequence: u16,
        consumed: usize,
    },
    Decoded {
        value: T,
        consumed: usize,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Recovery {
    awaiting_independent: bool,
}

impl Recovery {
    pub fn from_snapshot(awaiting_independent: bool) -> Self {
        Self {
            awaiting_independent,
        }
    }

    pub fn awaiting_independent(&self) -> bool {
        self.awaiting_independent
    }

    /// Decode only checksum-verified, usable frames. The callback should commit
    /// decoder histories transactionally (as decoder::State::decode_frame does).
    /// A callback error leaves this recovery state unchanged and consumes nothing.
    /// Skips preserve synthesis/entropy histories and do not produce PCM.
    pub fn process<'a, T>(
        &mut self,
        input: &'a [u8],
        damaged: DamagedInput,
        decode: impl FnOnce(Frame<'a>) -> io::Result<T>,
    ) -> io::Result<Outcome<T>> {
        let Some(header) = input.get(..8) else {
            self.awaiting_independent = true;
            return Ok(Outcome::NeedMore { required: 8 });
        };
        let flags = u16::from_le_bytes([header[2], header[3]]);
        let length = usize::from(flags & 0x7fff) + 8;
        let Some(bytes) = input.get(..length) else {
            self.awaiting_independent = true;
            return Ok(Outcome::NeedMore { required: length });
        };
        let sequence = u16::from_le_bytes([header[4], header[5]]);
        if frame_crc(&bytes[4..]) != u16::from_le_bytes([header[0], header[1]]) {
            self.awaiting_independent = true;
            return Ok(Outcome::Damaged {
                sequence,
                consumed: match damaged {
                    DamagedInput::Retain => 0,
                    DamagedInput::Advance => length,
                },
            });
        }
        let dependent = flags & 0x8000 != 0;
        if dependent && self.awaiting_independent {
            return Ok(Outcome::Skipped {
                sequence,
                consumed: length,
            });
        }
        let value = decode(Frame {
            dependent,
            sequence,
            unknown: [header[6], header[7]],
            entropy: &bytes[8..],
        })?;
        self.awaiting_independent = false;
        Ok(Outcome::Decoded {
            value,
            consumed: length,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sac/recovery/tests.rs"]
mod tests;
