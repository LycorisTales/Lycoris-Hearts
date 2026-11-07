use std::io;

/// One SPU ADPCM block: a shift/filter byte, a flag byte and 14 payload bytes.
pub const BLOCK_BYTES: usize = 16;
/// Two four-bit residuals per payload byte.
pub const BLOCK_SAMPLES: usize = 28;
/// Stored shifts above this are reserved; [`Mode`] decides what they mean.
pub const MAX_DEFINED_SHIFT: u8 = 12;
/// psx-spx: a reserved stored shift decodes as if it were this one.
pub const RESERVED_SHIFT_SUBSTITUTE: u32 = 9;

/// The SPU's five `(positive, negative)` predictor pairs. XA-ADPCM defines only
/// the first four; the fifth is SPU-only.
pub const FILTER_COEFFICIENTS: [[i32; 2]; 5] = [[0, 0], [60, 0], [115, -52], [98, -55], [122, -60]];

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// How a block whose header is outside the defined ranges is decoded.
///
/// Every mode is bit-identical for defined headers. They differ only for a
/// stored shift above [`MAX_DEFINED_SHIFT`] or a filter without a coefficient
/// pair, which no body in either release's corpus contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    /// Refuse a reserved shift or an undefined filter. Use for untrusted or
    /// newly located data, where an out-of-range header means the offset is
    /// wrong rather than that the encoder used a reserved value.
    Strict,
    /// Reproduce the documented hardware behaviour: a reserved shift decodes as
    /// [`RESERVED_SHIFT_SUBSTITUTE`], an undefined filter uses zero
    /// coefficients. Use when decoding what the SPU would actually have played.
    Hardware,
    /// Compatibility arithmetic: a reserved shift zeroes the residual and an undefined filter uses
    /// zero coefficients.
    LegacyReference,
}

/// Decoder history plus the reserved-header policy, carried together because a
/// stream keeps both for its whole life. Copy is cheap enough to checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct State {
    mode: Mode,
    history1: i32,
    history2: i32,
}

impl Default for State {
    /// Hardware behaviour with zero history, which is the SPU's key-on state.
    fn default() -> Self {
        Self::new(Mode::Hardware)
    }
}

impl State {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            history1: 0,
            history2: 0,
        }
    }
    /// Resume from a known pair of decoded samples. Both are `i16` because every
    /// decoded sample is clamped into that range before it becomes history.
    pub fn resumed(mode: Mode, history1: i16, history2: i16) -> Self {
        Self {
            mode,
            history1: i32::from(history1),
            history2: i32::from(history2),
        }
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    /// `(most recent, second most recent)` decoded sample.
    pub fn history(&self) -> (i16, i16) {
        // Both were clamped into i16 before being stored.
        (self.history1 as i16, self.history2 as i16)
    }
    /// Return to key-on history without changing the policy.
    pub fn reset(&mut self) {
        self.history1 = 0;
        self.history2 = 0;
    }
}

/// The flag byte of a block. Bit 0 ends the block chain, bit 1 makes that end a
/// jump back to the repeat address instead of a stop, and bit 2 copies the
/// current block address into the repeat address. Bits 3..7 are undefined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Flags(pub u8);

impl Flags {
    pub const LOOP_END: u8 = 0x01;
    pub const LOOP_REPEAT: u8 = 0x02;
    pub const LOOP_START: u8 = 0x04;
    pub fn loop_end(self) -> bool {
        self.0 & Self::LOOP_END != 0
    }
    pub fn loop_repeat(self) -> bool {
        self.0 & Self::LOOP_REPEAT != 0
    }
    pub fn loop_start(self) -> bool {
        self.0 & Self::LOOP_START != 0
    }
    /// Bits the reference does not define. Reported, never acted on.
    pub fn undefined_bits(self) -> u8 {
        self.0 & !(Self::LOOP_END | Self::LOOP_REPEAT | Self::LOOP_START)
    }
}

/// A parsed block header. `filter` is read as the whole high nibble, matching
/// both legacy implementations and PCSX2's sixteen-row coefficient table; if
/// the SPU really masks bit 7 then filters 8..12 would alias 0..4, which no
/// corpus body exercises. Recorded as an open question, not guessed at here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockHeader {
    pub shift: u8,
    pub filter: u8,
    pub flags: Flags,
}

impl BlockHeader {
    pub fn parse(control: u8, flags: u8) -> Self {
        Self {
            shift: control & 0x0f,
            filter: control >> 4,
            flags: Flags(flags),
        }
    }
    pub fn reserved_shift(self) -> bool {
        self.shift > MAX_DEFINED_SHIFT
    }
    pub fn undefined_filter(self) -> bool {
        usize::from(self.filter) >= FILTER_COEFFICIENTS.len()
    }
    fn coefficients(self, mode: Mode) -> io::Result<[i32; 2]> {
        match FILTER_COEFFICIENTS.get(usize::from(self.filter)) {
            Some(pair) => Ok(*pair),
            None if mode == Mode::Strict => {
                Err(invalid("ADPCM block filter has no defined coefficients"))
            }
            // Both legacy implementations and PCSX2 use zero coefficients here.
            None => Ok([0, 0]),
        }
    }
    /// `None` means "the residual is zero whatever the nibble is", which is only
    /// the legacy reference's answer for a reserved shift.
    fn residual_shift(self, mode: Mode) -> io::Result<Option<u32>> {
        if !self.reserved_shift() {
            return Ok(Some(u32::from(self.shift)));
        }
        match mode {
            Mode::Strict => Err(invalid("ADPCM block shift is reserved")),
            Mode::Hardware => Ok(Some(RESERVED_SHIFT_SUBSTITUTE)),
            Mode::LegacyReference => Ok(None),
        }
    }
}

/// Decode one block into a caller-owned buffer.
///
/// The header is validated before `state` or `output` is touched, so a rejected
/// block leaves both exactly as they were. No allocation, no panic: every index
/// is a compile-time constant and the arithmetic cannot overflow because the
/// history is bounded by `i16` and the coefficients by 122.
pub fn decode_block(
    block: &[u8; BLOCK_BYTES],
    state: &mut State,
    output: &mut [i16; BLOCK_SAMPLES],
) -> io::Result<BlockHeader> {
    let header = BlockHeader::parse(block[0], block[1]);
    let [c0, c1] = header.coefficients(state.mode)?;
    let shift = header.residual_shift(state.mode)?;
    let (mut history1, mut history2) = (state.history1, state.history2);
    // Operation order is the reference's: residual, then the rounded predictor,
    // then saturation, then the history rotation. Low nibble first.
    for (payload, pair) in block[2..].iter().zip(output.as_chunks_mut::<2>().0) {
        for (half, sample) in pair.iter_mut().enumerate() {
            let nibble = i32::from((payload >> (half * 4)) & 0x0f);
            let signed = if nibble >= 8 { nibble - 16 } else { nibble };
            let mut value = match shift {
                Some(shift) => (signed * 4096) >> shift,
                None => 0,
            };
            value += (history1 * c0 + history2 * c1 + 32) >> 6;
            let value = value.clamp(-32768, 32767);
            *sample = value as i16;
            history2 = history1;
            history1 = value;
        }
    }
    state.history1 = history1;
    state.history2 = history2;
    Ok(header)
}

/// Sample count of a whole number of blocks. Trailing bytes are not a block and
/// contribute nothing.
pub fn sample_capacity(bytes: usize) -> usize {
    bytes / BLOCK_BYTES * BLOCK_SAMPLES
}

/// Where one decoded block sits in its chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockPosition {
    /// Index of this block in the chain.
    pub block: usize,
    /// Index of this block's first sample, `block * 28`.
    pub sample: usize,
    pub header: BlockHeader,
}

/// A block chain decoded in order, reporting flag positions as it goes.
///
/// This reports what the flags say; it never decides where playback stops or
/// jumps. A caller that wants the SPU's own audible span asks [`Span::scan`]
/// first and then decodes the block range it chose.
#[derive(Debug, Clone)]
pub struct Stream<'a> {
    data: &'a [u8],
    state: State,
    next: usize,
}

impl<'a> Stream<'a> {
    /// `Mode::Strict` additionally refuses a chain that does not end on a block
    /// boundary; the other modes report the trailing bytes and ignore them, as
    /// both legacy implementations do.
    pub fn new(data: &'a [u8], mode: Mode) -> io::Result<Self> {
        if mode == Mode::Strict && !data.len().is_multiple_of(BLOCK_BYTES) {
            return Err(invalid("ADPCM chain is not a whole number of blocks"));
        }
        Ok(Self {
            data,
            state: State::new(mode),
            next: 0,
        })
    }
    /// Resume a chain from saved history, for checkpointed playback.
    pub fn resumed(data: &'a [u8], state: State, block: usize) -> io::Result<Self> {
        let mut stream = Self::new(data, state.mode())?;
        if block > stream.blocks() {
            return Err(invalid("ADPCM resume block is past the chain"));
        }
        stream.state = state;
        stream.next = block;
        Ok(stream)
    }
    /// Whole blocks available. A trailing partial block is not one of them.
    pub fn blocks(&self) -> usize {
        self.data.len() / BLOCK_BYTES
    }
    /// Bytes after the last whole block.
    pub fn trailing_bytes(&self) -> usize {
        self.data.len() % BLOCK_BYTES
    }
    /// Index of the block the next call will decode.
    pub fn position(&self) -> usize {
        self.next
    }
    pub fn state(&self) -> State {
        self.state
    }
    /// Decode the next block, or `Ok(None)` at the end of the whole blocks.
    /// A failure leaves the stream and the output buffer untouched.
    pub fn decode_next(
        &mut self,
        output: &mut [i16; BLOCK_SAMPLES],
    ) -> io::Result<Option<BlockPosition>> {
        let start = self.next * BLOCK_BYTES;
        let Some(block) = self
            .data
            .get(start..start + BLOCK_BYTES)
            .and_then(|slice| <&[u8; BLOCK_BYTES]>::try_from(slice).ok())
        else {
            return Ok(None);
        };
        let header = decode_block(block, &mut self.state, output)?;
        let position = BlockPosition {
            block: self.next,
            sample: self.next * BLOCK_SAMPLES,
            header,
        };
        self.next += 1;
        Ok(Some(position))
    }
    /// Decode into one caller-owned buffer, returning the samples written.
    ///
    /// The capacity is checked against the whole request before anything is
    /// written, so a buffer that is too small leaves `output` and the stream
    /// unchanged. This preserves the legacy native entry point's contract.
    pub fn decode_into(&mut self, output: &mut [i16], blocks: usize) -> io::Result<usize> {
        let available = self.blocks().saturating_sub(self.next);
        let blocks = blocks.min(available);
        let wanted = blocks
            .checked_mul(BLOCK_SAMPLES)
            .ok_or_else(|| invalid("ADPCM output length overflow"))?;
        if output.len() < wanted {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ADPCM output buffer is smaller than the requested blocks",
            ));
        }
        let mut scratch = [0i16; BLOCK_SAMPLES];
        let mut written = 0;
        for target in output[..wanted].as_chunks_mut::<BLOCK_SAMPLES>().0 {
            if self.decode_next(&mut scratch)?.is_none() {
                break;
            }
            target.copy_from_slice(&scratch);
            written += BLOCK_SAMPLES;
        }
        Ok(written)
    }
}

/// Flag geometry of a block chain, read without decoding any audio.
///
/// Positions only. Whether a voice stops at the end block, jumps to a repeat
/// address, or plays the stored tail is the caller's policy, and the numbers
/// here are what that policy needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    /// Whole 16-byte blocks in the input.
    pub whole_blocks: usize,
    /// Bytes after the last whole block; a truncated chain has some.
    pub trailing_bytes: usize,
    /// First block with the loop-end flag.
    pub end_block: Option<usize>,
    /// That block's repeat flag: a jump back rather than a stop.
    pub end_repeats: bool,
    /// Blocks up to and including the end block, or every whole block when no
    /// block ends the chain.
    pub audible_blocks: usize,
    /// Whole blocks stored after the end block. For every voice-bank entry this
    /// is the `00 07 77 ...` terminator plus zero padding.
    pub stored_tail_blocks: usize,
    /// First loop-start marker at or before the end block.
    pub first_loop_start: Option<usize>,
    /// Last loop-start marker at or before the end block. The reference says
    /// each marker copies its own address into the repeat address register, so
    /// this is the one a repeating end would jump to; `seqw_tool` returns the
    /// first instead, which its own docstring contradicts.
    pub last_loop_start: Option<usize>,
    /// Loop-start markers at or before the end block.
    pub loop_start_count: usize,
    /// Loop-start markers in the stored tail, which no voice ever reaches.
    pub tail_loop_start_count: usize,
    /// Audible blocks whose stored shift is reserved.
    pub reserved_shift_blocks: usize,
    /// Audible blocks whose filter has no defined coefficient pair.
    pub undefined_filter_blocks: usize,
    /// Audible blocks with flag bits the reference does not define.
    pub undefined_flag_blocks: usize,
}

impl Span {
    /// Header-only walk. Any byte pattern is a well-formed header, so this
    /// cannot fail; a chain with no end block reports `end_block: None`.
    pub fn scan(data: &[u8]) -> Self {
        let mut span = Self {
            whole_blocks: data.len() / BLOCK_BYTES,
            trailing_bytes: data.len() % BLOCK_BYTES,
            ..Self::default()
        };
        span.audible_blocks = span.whole_blocks;
        for (index, block) in data.as_chunks::<BLOCK_BYTES>().0.iter().enumerate() {
            let header = BlockHeader::parse(block[0], block[1]);
            let ended = span.end_block.is_some();
            if header.flags.loop_start() {
                if ended {
                    span.tail_loop_start_count += 1;
                } else {
                    span.loop_start_count += 1;
                    span.first_loop_start.get_or_insert(index);
                    span.last_loop_start = Some(index);
                }
            }
            if !ended {
                if header.reserved_shift() {
                    span.reserved_shift_blocks += 1;
                }
                if header.undefined_filter() {
                    span.undefined_filter_blocks += 1;
                }
                if header.flags.undefined_bits() != 0 {
                    span.undefined_flag_blocks += 1;
                }
                if header.flags.loop_end() {
                    span.end_block = Some(index);
                    span.end_repeats = header.flags.loop_repeat();
                    span.audible_blocks = index + 1;
                }
            }
        }
        span.stored_tail_blocks = span.whole_blocks - span.audible_blocks;
        span
    }
    /// Samples in the audible blocks.
    pub fn audible_samples(&self) -> usize {
        self.audible_blocks * BLOCK_SAMPLES
    }
    /// Byte length of the audible blocks, for slicing the chain.
    pub fn audible_bytes(&self) -> usize {
        self.audible_blocks * BLOCK_BYTES
    }
}

#[cfg(test)]
#[path = "../tests/unit/adpcm/tests.rs"]
mod tests;
