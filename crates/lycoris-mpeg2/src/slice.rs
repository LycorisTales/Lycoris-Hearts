//! Slice and macroblock decoding for frame pictures (ITU-T H.262 §6.2.4,
//! §6.2.5, §7.2–7.6): address increments and skipped macroblocks,
//! macroblock modes, motion vectors with their predictors, coded blocks,
//! and reconstruction into the current frame.

use crate::bits::SliceReader;
use crate::block::{self, BlockError};
use crate::frames::Frame;
use crate::headers::PictureCodingType;
use crate::idct::idct;
use crate::motion::{Motion, MotionType, predict_macroblock};
use crate::vlc::{MBA_ESCAPE, Tables, mb};
use std::fmt;

/// Everything a slice needs from its picture's headers.
#[derive(Debug, Clone)]
pub struct PictureContext {
    pub coding_type: PictureCodingType,
    /// `f_code[s][t]`.
    pub f_code: [[u8; 2]; 2],
    pub intra_dc_precision: u8,
    pub frame_pred_frame_dct: bool,
    pub concealment_motion_vectors: bool,
    pub q_scale_type: bool,
    pub intra_vlc_format: bool,
    pub alternate_scan: bool,
    pub intra_matrix: [u8; 64],
    pub non_intra_matrix: [u8; 64],
    pub mb_width: usize,
    pub mb_height: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceErrorKind {
    /// No code of the named table matches.
    InvalidCode(&'static str),
    Block(BlockError),
    /// The slice ended inside a macroblock.
    Truncated,
    /// A macroblock address beyond the slice's row.
    Address,
    ZeroQuantiserScale,
    /// `frame_motion_type` 0.
    ReservedMotionType,
    /// A macroblock skipped where §7.6.6 forbids it.
    ForbiddenSkip,
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceError {
    /// Macroblock address being decoded.
    pub macroblock: usize,
    pub kind: SliceErrorKind,
}

impl fmt::Display for SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "macroblock {}: ", self.macroblock)?;
        match self.kind {
            SliceErrorKind::InvalidCode(table) => write!(f, "invalid {table} code"),
            SliceErrorKind::Block(BlockError::InvalidCode) => {
                f.write_str("invalid DCT coefficient code")
            }
            SliceErrorKind::Block(BlockError::RunOverflow) => {
                f.write_str("DCT coefficients run past the block")
            }
            SliceErrorKind::Block(BlockError::ForbiddenLevel) => {
                f.write_str("escape codes a forbidden level")
            }
            SliceErrorKind::Truncated => f.write_str("slice data ends inside the macroblock"),
            SliceErrorKind::Address => f.write_str("macroblock address leaves the slice row"),
            SliceErrorKind::ZeroQuantiserScale => f.write_str("quantiser_scale_code is zero"),
            SliceErrorKind::ReservedMotionType => f.write_str("reserved frame_motion_type"),
            SliceErrorKind::ForbiddenSkip => f.write_str("forbidden skipped macroblock"),
            SliceErrorKind::Unsupported(feature) => write!(f, "unsupported {feature}"),
        }
    }
}

impl std::error::Error for SliceError {}

/// The reference pictures: `forward` is the past anchor (P and B pictures),
/// `backward` the future anchor (B pictures).
#[derive(Debug, Clone, Copy)]
pub struct References<'a> {
    pub forward: &'a Frame,
    pub backward: &'a Frame,
}

/// Per-slice decoding state (§7.2.1, §7.6.3.4).
struct State {
    quantiser_scale: i32,
    dc_pred: [i32; 3],
    /// `PMV[r][s][t]`.
    pmv: [[[i32; 2]; 2]; 2],
    /// `macroblock_type` flags of the previous macroblock; a skipped
    /// B macroblock repeats its directions.
    previous: u8,
}

/// Decodes one slice of a frame picture into `current`. Returns the number
/// of macroblocks it covered, skipped ones included.
pub fn decode_slice(
    ctx: &PictureContext,
    tables: &Tables,
    references: References<'_>,
    current: &mut Frame,
    vertical_position: u8,
    data: &[u8],
) -> Result<usize, SliceError> {
    let row = usize::from(vertical_position) - 1;
    let fail = |macroblock, kind| SliceError { macroblock, kind };
    if row >= ctx.mb_height {
        return Err(fail(row * ctx.mb_width, SliceErrorKind::Address));
    }
    let mut decoder = MacroblockDecoder::new(ctx, tables, references, current);
    let mut bits = SliceReader::new(data);
    let row_start = row * ctx.mb_width;
    let row_end = row_start + ctx.mb_width;

    let code = bits.read(5);
    if code == 0 {
        return Err(fail(row_start, SliceErrorKind::ZeroQuantiserScale));
    }
    let mut state = State {
        quantiser_scale: block::quantiser_scale(code, ctx.q_scale_type),
        dc_pred: [decoder.dc_reset; 3],
        pmv: [[[0; 2]; 2]; 2],
        previous: mb::INTRA,
    };
    if bits.peek(1) == 1 {
        // intra_slice_flag, intra_slice, reserved_bits, then
        // extra_information_slice bytes.
        bits.skip(9);
        while bits.read_bool() {
            bits.skip(8);
        }
    } else {
        bits.skip(1);
    }

    let mut address = row_start;
    let mut covered = 0;
    let mut first = true;
    loop {
        let mut increment = 0;
        loop {
            let entry = tables.macroblock_address_increment.get(bits.peek32());
            if entry.len == 0 {
                let at = if first { row_start } else { address + 1 };
                return Err(fail(
                    at,
                    SliceErrorKind::InvalidCode("macroblock_address_increment"),
                ));
            }
            bits.skip(u32::from(entry.len));
            if entry.value == MBA_ESCAPE {
                increment += 33;
            } else {
                increment += usize::from(entry.value);
                break;
            }
        }
        let next = if first {
            row_start + increment - 1
        } else {
            address + increment
        };
        if next >= row_end {
            return Err(fail(next, SliceErrorKind::Address));
        }
        if !first {
            for skipped in address + 1..next {
                decoder
                    .skipped(&mut state, skipped)
                    .map_err(|kind| fail(skipped, kind))?;
                covered += 1;
            }
        }
        address = next;
        first = false;
        decoder
            .macroblock(&mut bits, &mut state, address)
            .map_err(|kind| fail(address, kind))?;
        covered += 1;
        if bits.overran() {
            return Err(fail(address, SliceErrorKind::Truncated));
        }
        // The slice ends where only start-code zeros remain.
        if bits.peek(23) == 0 {
            return Ok(covered);
        }
    }
}

struct MacroblockDecoder<'a> {
    ctx: &'a PictureContext,
    tables: &'a Tables,
    references: References<'a>,
    planes: [&'a mut [u8]; 3],
    scan: &'static [u8; 64],
    intra_table: &'a crate::vlc::ByZeros<crate::vlc::RunLevel>,
    dc_reset: i32,
    dc_mult: i32,
    block: [i32; 64],
}

impl<'a> MacroblockDecoder<'a> {
    fn new(
        ctx: &'a PictureContext,
        tables: &'a Tables,
        references: References<'a>,
        current: &'a mut Frame,
    ) -> Self {
        Self {
            ctx,
            tables,
            references,
            planes: current.planes_mut(),
            scan: if ctx.alternate_scan {
                &block::ALTERNATE
            } else {
                &block::ZIGZAG
            },
            intra_table: if ctx.intra_vlc_format {
                &tables.dct_one
            } else {
                &tables.dct_zero
            },
            dc_reset: 1 << (7 + ctx.intra_dc_precision),
            dc_mult: 8 >> ctx.intra_dc_precision,
            block: [0; 64],
        }
    }

    fn position(&self, address: usize) -> (usize, usize) {
        (address % self.ctx.mb_width, address / self.ctx.mb_width)
    }

    /// A skipped macroblock (§7.6.6).
    fn skipped(&mut self, state: &mut State, address: usize) -> Result<(), SliceErrorKind> {
        state.dc_pred = [self.dc_reset; 3];
        let (mbx, mby) = self.position(address);
        match self.ctx.coding_type {
            PictureCodingType::Predictive => {
                state.pmv = [[[0; 2]; 2]; 2];
                predict_macroblock(
                    &mut self.planes,
                    self.references.forward,
                    mbx,
                    mby,
                    &Motion::ZERO,
                    false,
                );
                Ok(())
            }
            PictureCodingType::Bidirectional => {
                // Same directions and vectors as the previous macroblock,
                // as frame prediction; it may not follow an intra one.
                let flags = state.previous;
                if flags & mb::INTRA != 0 {
                    return Err(SliceErrorKind::ForbiddenSkip);
                }
                let motion = |s: usize| Motion {
                    vectors: [(state.pmv[0][s][0], state.pmv[0][s][1]), (0, 0)],
                    ..Motion::ZERO
                };
                self.predict(flags, &motion(0), &motion(1), mbx, mby);
                Ok(())
            }
            _ => Err(SliceErrorKind::ForbiddenSkip),
        }
    }

    fn predict(&mut self, flags: u8, forward: &Motion, backward: &Motion, mbx: usize, mby: usize) {
        let mut average = false;
        if flags & mb::MOTION_FORWARD != 0 {
            predict_macroblock(
                &mut self.planes,
                self.references.forward,
                mbx,
                mby,
                forward,
                false,
            );
            average = true;
        }
        if flags & mb::MOTION_BACKWARD != 0 {
            predict_macroblock(
                &mut self.planes,
                self.references.backward,
                mbx,
                mby,
                backward,
                average,
            );
        }
    }

    fn macroblock(
        &mut self,
        bits: &mut SliceReader<'_>,
        state: &mut State,
        address: usize,
    ) -> Result<(), SliceErrorKind> {
        let ctx = self.ctx;
        let (table, name) = match ctx.coding_type {
            PictureCodingType::Intra => (&self.tables.macroblock_type_i, "I macroblock_type"),
            PictureCodingType::Predictive => (&self.tables.macroblock_type_p, "P macroblock_type"),
            PictureCodingType::Bidirectional => {
                (&self.tables.macroblock_type_b, "B macroblock_type")
            }
            PictureCodingType::DcIntra => return Err(SliceErrorKind::Unsupported("D picture")),
        };
        let entry = table.get(bits.peek32());
        if entry.len == 0 {
            return Err(SliceErrorKind::InvalidCode(name));
        }
        bits.skip(u32::from(entry.len));
        let mut flags = entry.value;
        let intra = flags & mb::INTRA != 0;

        let mut motion_type = MotionType::Frame;
        if flags & (mb::MOTION_FORWARD | mb::MOTION_BACKWARD) != 0 && !ctx.frame_pred_frame_dct {
            motion_type = match bits.read(2) {
                1 => MotionType::Field,
                2 => MotionType::Frame,
                3 => return Err(SliceErrorKind::Unsupported("dual-prime prediction")),
                _ => return Err(SliceErrorKind::ReservedMotionType),
            };
        }
        let field_dct =
            !ctx.frame_pred_frame_dct && flags & (mb::INTRA | mb::PATTERN) != 0 && bits.read_bool();
        if flags & mb::QUANT != 0 {
            let code = bits.read(5);
            if code == 0 {
                return Err(SliceErrorKind::ZeroQuantiserScale);
            }
            state.quantiser_scale = block::quantiser_scale(code, ctx.q_scale_type);
        }
        let (mbx, mby) = self.position(address);

        if intra {
            if ctx.concealment_motion_vectors {
                // Concealment vectors only update the predictors (§7.6.3.9).
                self.motion_vectors(bits, state, 0, MotionType::Frame)?;
                bits.skip(1);
            } else {
                state.pmv = [[[0; 2]; 2]; 2];
            }
            state.previous = flags;
            return self.intra_blocks(bits, state, mbx, mby, field_dct);
        }

        state.dc_pred = [self.dc_reset; 3];
        let mut forward = Motion::ZERO;
        let mut backward = Motion::ZERO;
        if flags & mb::MOTION_FORWARD != 0 {
            forward = self.motion_vectors(bits, state, 0, motion_type)?;
        } else if ctx.coding_type == PictureCodingType::Predictive {
            // No motion compensation: a zero-vector frame prediction, and
            // the predictors reset (§7.6.3.5).
            state.pmv = [[[0; 2]; 2]; 2];
            flags |= mb::MOTION_FORWARD;
        }
        if flags & mb::MOTION_BACKWARD != 0 {
            backward = self.motion_vectors(bits, state, 1, motion_type)?;
        }
        state.previous = flags;
        let pattern = if flags & mb::PATTERN != 0 {
            let entry = self.tables.coded_block_pattern.get(bits.peek32());
            if entry.len == 0 {
                return Err(SliceErrorKind::InvalidCode("coded_block_pattern"));
            }
            bits.skip(u32::from(entry.len));
            entry.value
        } else {
            0
        };
        self.predict(flags, &forward, &backward, mbx, mby);
        if pattern != 0 {
            self.non_intra_blocks(bits, state, pattern, mbx, mby, field_dct)?;
        }
        Ok(())
    }

    /// `motion_vectors(s)` and the vector reconstruction of §7.6.3.1.
    fn motion_vectors(
        &self,
        bits: &mut SliceReader<'_>,
        state: &mut State,
        s: usize,
        motion_type: MotionType,
    ) -> Result<Motion, SliceErrorKind> {
        let mut motion = Motion {
            motion_type,
            ..Motion::ZERO
        };
        match motion_type {
            MotionType::Frame => {
                motion.vectors[0] = self.motion_vector(bits, state, 0, s, false)?;
                state.pmv[1][s] = state.pmv[0][s];
            }
            MotionType::Field => {
                for r in 0..2 {
                    motion.field_select[r] = bits.read_bool();
                    motion.vectors[r] = self.motion_vector(bits, state, r, s, true)?;
                }
            }
        }
        Ok(motion)
    }

    fn motion_vector(
        &self,
        bits: &mut SliceReader<'_>,
        state: &mut State,
        r: usize,
        s: usize,
        field: bool,
    ) -> Result<(i32, i32), SliceErrorKind> {
        let mut vector = [0; 2];
        for (t, component) in vector.iter_mut().enumerate() {
            let entry = self.tables.motion_code.get(bits.peek32());
            if entry.len == 0 {
                return Err(SliceErrorKind::InvalidCode("motion_code"));
            }
            bits.skip(u32::from(entry.len));
            let code = i32::from(entry.value);
            let r_size = u32::from(self.ctx.f_code[s][t]) - 1;
            let delta = if r_size == 0 || code == 0 {
                code
            } else {
                let residual = bits.read(r_size) as i32;
                let magnitude = ((code.abs() - 1) << r_size) + residual + 1;
                if code < 0 { -magnitude } else { magnitude }
            };
            let halve = field && t == 1;
            let prediction = if halve {
                state.pmv[r][s][t] >> 1
            } else {
                state.pmv[r][s][t]
            };
            let f = 1 << r_size;
            let mut value = prediction + delta;
            if value < -16 * f {
                value += 32 * f;
            } else if value > 16 * f - 1 {
                value -= 32 * f;
            }
            state.pmv[r][s][t] = if halve { value * 2 } else { value };
            *component = value;
        }
        Ok((vector[0], vector[1]))
    }

    /// Plane, first sample and line stride of block `b` (§6.1.3, Figures
    /// 6-13 and 6-14).
    fn block_target(
        &self,
        b: usize,
        mbx: usize,
        mby: usize,
        field_dct: bool,
    ) -> (usize, usize, usize) {
        let width = self.ctx.mb_width * 16;
        if b < 4 {
            let x = mbx * 16 + (b & 1) * 8;
            if field_dct {
                (0, (mby * 16 + (b >> 1)) * width + x, width * 2)
            } else {
                (0, (mby * 16 + (b >> 1) * 8) * width + x, width)
            }
        } else {
            let chroma_width = width / 2;
            (b - 3, mby * 8 * chroma_width + mbx * 8, chroma_width)
        }
    }

    fn intra_blocks(
        &mut self,
        bits: &mut SliceReader<'_>,
        state: &mut State,
        mbx: usize,
        mby: usize,
        field_dct: bool,
    ) -> Result<(), SliceErrorKind> {
        for b in 0..6 {
            let (component, sizes) = if b < 4 {
                (0, &self.tables.dct_dc_size_luminance)
            } else {
                (b - 3, &self.tables.dct_dc_size_chrominance)
            };
            let differential =
                block::dc_differential(bits, sizes).map_err(SliceErrorKind::Block)?;
            state.dc_pred[component] += differential;
            let dc = state.dc_pred[component] * self.dc_mult;
            self.block = [0; 64];
            block::decode_intra(
                bits,
                self.intra_table,
                self.scan,
                &self.ctx.intra_matrix,
                state.quantiser_scale,
                dc,
                &mut self.block,
            )
            .map_err(SliceErrorKind::Block)?;
            idct(&mut self.block);
            let (plane, offset, stride) = self.block_target(b, mbx, mby, field_dct);
            put_block(self.planes[plane], offset, stride, &self.block);
        }
        Ok(())
    }

    fn non_intra_blocks(
        &mut self,
        bits: &mut SliceReader<'_>,
        state: &State,
        pattern: u8,
        mbx: usize,
        mby: usize,
        field_dct: bool,
    ) -> Result<(), SliceErrorKind> {
        for b in 0..6 {
            if pattern & (32 >> b) == 0 {
                continue;
            }
            self.block = [0; 64];
            block::decode_non_intra(
                bits,
                &self.tables.dct_zero,
                self.scan,
                &self.ctx.non_intra_matrix,
                state.quantiser_scale,
                &mut self.block,
            )
            .map_err(SliceErrorKind::Block)?;
            idct(&mut self.block);
            let (plane, offset, stride) = self.block_target(b, mbx, mby, field_dct);
            add_block(self.planes[plane], offset, stride, &self.block);
        }
        Ok(())
    }
}

/// Writes an intra block, saturated to 0..=255 (§7.6.8).
fn put_block(plane: &mut [u8], offset: usize, stride: usize, block: &[i32; 64]) {
    for (row, samples) in block.as_chunks::<8>().0.iter().enumerate() {
        let start = offset + row * stride;
        if let Some(out) = plane.get_mut(start..start + 8) {
            for (out, &sample) in out.iter_mut().zip(samples) {
                *out = sample.clamp(0, 255) as u8;
            }
        }
    }
}

/// Adds a residual block to the prediction, saturated to 0..=255.
fn add_block(plane: &mut [u8], offset: usize, stride: usize, block: &[i32; 64]) {
    for (row, samples) in block.as_chunks::<8>().0.iter().enumerate() {
        let start = offset + row * stride;
        if let Some(out) = plane.get_mut(start..start + 8) {
            for (out, &sample) in out.iter_mut().zip(samples) {
                *out = (i32::from(*out) + sample).clamp(0, 255) as u8;
            }
        }
    }
}
