use lycoris_formats::slz;
use std::io;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SplitDecoder {
    payload: Vec<u8>,
    output: Vec<u8>,
    input: usize,
    raw_size: usize,
    mode: u8,
    flags: u16,
    remaining: u8,
    finished: bool,
    failed: bool,
    /// The stream outruns `block`: its tail was never loaded.
    truncated: bool,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
impl SplitDecoder {
    /// `CSplitDecompress::InitDecode` (USA 0x132650) and `Decode` (0x132560,
    /// which hands `DecodeLZWordSplit` 0x131670, `DecodeLZOnlySplit` 0x1320F0
    /// or `DecodeLZRunSplit` 0x131B70 the COMPINFO) keep a source pointer and
    /// no input length. A stream that outruns `block` reads on into memory
    /// nothing loaded, so what it writes from there is unknowable: the decode
    /// finishes with the last byte the loaded input decodes to
    /// (`slz::decode_loaded_prefix`).
    pub fn new(block: &[u8], output_limit: usize) -> io::Result<Self> {
        let h = slz::Header::parse(block)?;
        let raw_size = h.raw_size as usize;
        if raw_size > output_limit {
            return Err(invalid("split output exceeds allocation budget"));
        }
        let end = 16usize
            .checked_add(h.compressed_size as usize)
            .ok_or_else(|| invalid("split input length overflow"))?;
        let truncated = block.len() < end;
        let mut payload = block
            .get(16..end.min(block.len()))
            .ok_or_else(|| invalid("truncated split payload"))?
            .to_vec();
        if h.encrypted {
            slz::decrypt(&mut payload);
        }
        let mut output = Vec::new();
        output
            .try_reserve_exact(raw_size)
            .map_err(io::Error::other)?;
        Ok(Self {
            payload,
            output,
            input: 0,
            raw_size,
            mode: h.mode,
            flags: 0,
            remaining: 1,
            finished: false,
            failed: false,
            truncated,
        })
    }
    pub(crate) fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        for value in [
            self.input,
            self.raw_size,
            self.payload.len(),
            self.output.len(),
        ] {
            bytes(&(value as u64).to_le_bytes());
        }
        bytes(&[
            self.mode,
            self.remaining,
            self.finished as u8,
            self.failed as u8,
            self.truncated as u8,
        ]);
        bytes(&self.flags.to_le_bytes());
        bytes(&self.payload);
        bytes(&self.output);
    }
    pub fn output(&self) -> &[u8] {
        &self.output
    }
    pub fn retained_bytes(&self) -> usize {
        self.payload.capacity() + self.output.capacity()
    }
    pub fn step(&mut self, budget: u32) -> io::Result<bool> {
        if self.failed {
            return Err(invalid("split decoder previously failed"));
        }
        let result = match self.step_inner(budget) {
            // Only `take` reports the end of the input this way.
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                if self.truncated {
                    // The rest of the stream was never loaded (see `new`).
                    self.finished = true;
                    Ok(true)
                } else {
                    Err(invalid("truncated split token"))
                }
            }
            result => result,
        };
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn take(&mut self) -> io::Result<u8> {
        let Some(&value) = self.payload.get(self.input) else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated split token",
            ));
        };
        self.input += 1;
        Ok(value)
    }
    fn push(&mut self, value: u8) -> io::Result<()> {
        if self.output.len() >= self.raw_size {
            return Err(invalid("split token exceeds declared output"));
        }
        self.output.push(value);
        Ok(())
    }
    fn step_inner(&mut self, budget: u32) -> io::Result<bool> {
        if self.finished {
            return Ok(true);
        }
        if budget > i32::MAX as u32 {
            return Err(invalid("negative native split budget"));
        }
        let budget = budget as usize;
        if self.mode == 0 {
            let amount = budget.min(self.raw_size - self.output.len());
            let mut end = self.input + amount;
            if end > self.payload.len() {
                if !self.truncated {
                    return Err(invalid("truncated stored split payload"));
                }
                // Copy what was loaded; the rest is unknowable (see `new`).
                end = self.payload.len();
                self.finished = true;
            }
            self.output.extend_from_slice(
                self.payload
                    .get(self.input..end)
                    .ok_or_else(|| invalid("truncated stored split payload"))?,
            );
            self.input = end;
            self.finished |= self.output.len() == self.raw_size;
            return Ok(self.finished);
        }
        let start = self.output.len();
        loop {
            // LZRun's end check precedes the budget test; the other two modes
            // must consume a terminator on a later call if budget was exhausted.
            if self.mode == 2 && self.output.len() == self.raw_size {
                self.finished = true;
                break;
            }
            if self.output.len() - start >= budget {
                break;
            }
            self.remaining -= 1;
            if self.remaining == 0 {
                self.flags = u16::from(self.take()?);
                self.remaining = 8;
                if self.mode == 3 {
                    self.flags |= u16::from(self.take()?) << 8;
                    self.remaining = 16;
                }
            } else {
                self.flags >>= 1;
            }
            if self.flags & 1 != 0 {
                let byte = self.take()?;
                self.push(byte)?;
                if self.mode == 3 {
                    let byte = self.take()?;
                    self.push(byte)?;
                }
                continue;
            }
            // Native zero-distance terminator leaves the input pointer on it.
            let token_start = self.input;
            let lo = self.take()?;
            let hi = self.take()?;
            let distance = (usize::from(hi & 15) << 8) | usize::from(lo);
            if self.mode != 2 && distance == 0 {
                self.input = token_start;
                if self.output.len() != self.raw_size {
                    return Err(invalid("split terminates before declared output"));
                }
                self.finished = true;
                break;
            }
            if self.mode == 2 && hi >= 0xf0 {
                let (length, value) = if hi == 0xf0 {
                    (usize::from(lo) + 19, self.take()?)
                } else {
                    (usize::from(hi & 15) + 3, lo)
                };
                for _ in 0..length {
                    self.push(value)?;
                }
            } else {
                let (distance, length) = if self.mode == 3 {
                    (distance * 2, (usize::from(hi >> 4) + 2) * 2)
                } else {
                    (distance, usize::from(hi >> 4) + 3)
                };
                if distance == 0 || distance > self.output.len() {
                    return Err(invalid("split back-reference outside initialized output"));
                }
                for _ in 0..length {
                    let value = self.output[self.output.len() - distance];
                    self.push(value)?;
                }
            }
        }
        Ok(self.finished)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/model_development/split/tests.rs"]
mod tests;
