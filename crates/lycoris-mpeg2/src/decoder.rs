//! The picture-level decoder: elementary-stream bytes in, pictures out in
//! display order (ITU-T H.262 §6.1.1.11, §7.6).
//!
//! Three frame buffers are allocated once per sequence size: the two
//! anchors (I or P pictures) and the picture being decoded. A B picture is
//! emitted as soon as its last slice is decoded; an anchor is held and
//! emitted when the next anchor starts, and the last one at end of
//! sequence or stream.

use crate::bits::{RawUnit, StartCodeScanner, UnitTooLarge};
use crate::block::{DEFAULT_INTRA_MATRIX, DEFAULT_NON_INTRA_MATRIX, matrix_to_raster};
use crate::frames::Frame;
use crate::headers::{
    ChromaFormat, Extension, HeaderError, PictureCodingExtension, PictureCodingType, PictureHeader,
    PictureStructure, SequenceExtension, SequenceHeader, Unit, extension_id,
};
use crate::slice::{PictureContext, References, SliceError, decode_slice};
use crate::vlc::TABLES;
use std::fmt;
use std::ops::ControlFlow;

/// The largest picture the decoder accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecoderLimits {
    pub max_width: u16,
    pub max_height: u16,
}

impl DecoderLimits {
    /// Main Level (Table 8-10).
    pub const MAIN_LEVEL: Self = Self {
        max_width: 720,
        max_height: 576,
    };
}

impl Default for DecoderLimits {
    fn default() -> Self {
        Self::MAIN_LEVEL
    }
}

/// A decoded picture, lent to the caller's `emit` callback.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub width: u16,
    pub height: u16,
    /// Tightly packed Y (`width * height`), then Cb, then Cr, each
    /// `((width + 1) / 2) * ((height + 1) / 2)`.
    pub yuv420p: &'a [u8],
    pub picture_type: PictureCodingType,
    pub temporal_reference: u16,
    /// Display-order index from 0.
    pub index: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeErrorKind {
    UnitTooLarge(UnitTooLarge),
    Header(HeaderError),
    Slice(SliceError),
    /// A valid stream feature outside this decoder's subset.
    Unsupported(&'static str),
    /// The picture exceeds [`DecoderLimits`].
    TooLarge {
        width: u16,
        height: u16,
    },
    /// A unit where the stream syntax does not allow it.
    Syntax(&'static str),
}

impl fmt::Display for DecodeErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnitTooLarge(error) => error.fmt(f),
            Self::Header(error) => error.fmt(f),
            Self::Slice(error) => error.fmt(f),
            Self::Unsupported(feature) => write!(f, "unsupported: {feature}"),
            Self::TooLarge { width, height } => {
                write!(f, "{width}x{height} exceeds the decoder's size limit")
            }
            Self::Syntax(problem) => f.write_str(problem),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    /// Stream offset of the start code of the failing unit.
    pub offset: u64,
    /// Coded-order index of the picture being decoded.
    pub picture: u64,
    pub kind: DecodeErrorKind,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MPEG-2 byte {}, picture {}: {}",
            self.offset, self.picture, self.kind
        )
    }
}

impl std::error::Error for DecodeError {}

type Emit<'e> = dyn FnMut(Picture<'_>) -> ControlFlow<()> + 'e;

/// Streaming MPEG-2 Main Profile video decoder for 4:2:0 frame pictures.
#[derive(Debug, Default)]
pub struct Decoder {
    scanner: StartCodeScanner,
    state: State,
}

impl Decoder {
    pub fn new(limits: DecoderLimits) -> Self {
        Self {
            scanner: StartCodeScanner::default(),
            state: State {
                limits,
                ..State::default()
            },
        }
    }

    /// Feeds elementary-stream bytes in any chunking. Every picture that
    /// becomes displayable is passed to `emit` in display order. Returns
    /// `Break` when `emit` did: decoding stops after the current start-code
    /// unit, and a later `push` or `finish` resumes.
    pub fn push(
        &mut self,
        bytes: &[u8],
        emit: &mut Emit<'_>,
    ) -> Result<ControlFlow<()>, DecodeError> {
        self.scanner.push(bytes);
        self.drain(emit)
    }

    /// End of stream: decodes the buffered tail and emits the held anchor.
    pub fn finish(&mut self, emit: &mut Emit<'_>) -> Result<ControlFlow<()>, DecodeError> {
        self.scanner.finish();
        if self.drain(emit)?.is_break() {
            return Ok(ControlFlow::Break(()));
        }
        self.state.end_of_sequence(emit);
        Ok(if self.state.stopped {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    }

    /// Drops all stream state, keeping the frame allocations.
    pub fn reset(&mut self) {
        self.scanner.reset();
        let frames = std::mem::take(&mut self.state.frames);
        let staging = std::mem::take(&mut self.state.staging);
        self.state = State {
            limits: self.state.limits,
            frames,
            staging,
            ..State::default()
        };
    }

    /// Pictures emitted so far.
    pub const fn pictures_emitted(&self) -> u64 {
        self.state.emitted
    }

    fn drain(&mut self, emit: &mut Emit<'_>) -> Result<ControlFlow<()>, DecodeError> {
        self.state.stopped = false;
        loop {
            let raw = match self.scanner.next_unit() {
                Ok(Some(raw)) => raw,
                Ok(None) => return Ok(ControlFlow::Continue(())),
                Err(error) => {
                    return Err(self
                        .state
                        .error(error.offset, DecodeErrorKind::UnitTooLarge(error)));
                }
            };
            self.state.unit(raw, emit)?;
            if self.state.stopped {
                return Ok(ControlFlow::Break(()));
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Sequence {
    width: u16,
    height: u16,
    mb_width: usize,
    mb_height: usize,
}

#[derive(Debug, Clone)]
struct OpenPicture {
    header: PictureHeader,
    ctx: PictureContext,
    slices: u64,
}

/// What an emitted picture reports about itself.
#[derive(Debug, Clone, Copy)]
struct PictureInfo {
    picture_type: PictureCodingType,
    temporal_reference: u16,
}

#[derive(Debug, Default)]
struct FrameSet {
    /// The picture being decoded.
    current: Frame,
    /// The past anchor.
    older: Frame,
    /// The most recent anchor.
    newer: Frame,
}

#[derive(Debug)]
struct State {
    limits: DecoderLimits,
    sequence: Option<Sequence>,
    /// A sequence header waiting for its extension.
    pending_sequence: Option<(u64, SequenceHeader)>,
    /// A picture header waiting for its coding extension.
    pending_picture: Option<PictureHeader>,
    picture: Option<OpenPicture>,
    intra_matrix: [u8; 64],
    non_intra_matrix: [u8; 64],
    frames: FrameSet,
    /// The newest anchor, decoded but not yet emitted.
    held: Option<PictureInfo>,
    /// Pictures started, in coded order.
    coded: u64,
    emitted: u64,
    /// Cropped output when the coded size exceeds the display size.
    staging: Vec<u8>,
    /// `emit` asked to stop.
    stopped: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            limits: DecoderLimits::MAIN_LEVEL,
            sequence: None,
            pending_sequence: None,
            pending_picture: None,
            picture: None,
            intra_matrix: DEFAULT_INTRA_MATRIX,
            non_intra_matrix: DEFAULT_NON_INTRA_MATRIX,
            frames: FrameSet::default(),
            held: None,
            coded: 0,
            emitted: 0,
            staging: Vec::new(),
            stopped: false,
        }
    }
}

impl State {
    const fn error(&self, offset: u64, kind: DecodeErrorKind) -> DecodeError {
        DecodeError {
            offset,
            picture: self.coded,
            kind,
        }
    }

    fn unit(&mut self, raw: RawUnit<'_>, emit: &mut Emit<'_>) -> Result<(), DecodeError> {
        let offset = raw.offset;
        let unit = Unit::parse(raw.code, raw.payload)
            .map_err(|error| self.error(offset, DecodeErrorKind::Header(error)))?;

        if let Some((header_offset, header)) = self.pending_sequence.take() {
            let Unit::Extension(Extension::Sequence(extension)) = unit else {
                return Err(self.error(
                    header_offset,
                    DecodeErrorKind::Unsupported("MPEG-1 video (no sequence_extension)"),
                ));
            };
            return self.start_sequence(offset, &header, &extension, emit);
        }
        if let Some(header) = self.pending_picture.take() {
            let Unit::Extension(Extension::PictureCoding(coding)) = unit else {
                return Err(self.error(
                    offset,
                    DecodeErrorKind::Unsupported("MPEG-1 picture (no picture_coding_extension)"),
                ));
            };
            return self.start_picture(offset, header, &coding, emit);
        }

        let ends_picture = match unit {
            Unit::Slice { .. } => false,
            Unit::Picture(_) | Unit::SequenceHeader(_) | Unit::Group(_) | Unit::SequenceEnd => true,
            _ => self
                .picture
                .as_ref()
                .is_some_and(|picture| picture.slices > 0),
        };
        if ends_picture {
            self.finish_picture(emit);
        }

        match unit {
            Unit::Slice {
                vertical_position,
                data,
            } => self.slice(offset, vertical_position, data),
            Unit::Picture(header) => {
                if self.sequence.is_none() {
                    return Err(self.error(
                        offset,
                        DecodeErrorKind::Syntax("picture before any sequence header"),
                    ));
                }
                self.pending_picture = Some(header);
                Ok(())
            }
            Unit::SequenceHeader(header) => {
                self.pending_sequence = Some((offset, header));
                Ok(())
            }
            Unit::SequenceEnd => {
                self.flush(emit);
                Ok(())
            }
            Unit::Extension(Extension::QuantMatrix(matrices)) => {
                // Chroma matrices apply only to 4:2:2 and 4:4:4.
                if let Some(matrix) = matrices.intra_quantiser_matrix {
                    self.intra_matrix = matrix_to_raster(&matrix.0);
                }
                if let Some(matrix) = matrices.non_intra_quantiser_matrix {
                    self.non_intra_matrix = matrix_to_raster(&matrix.0);
                }
                if let Some(picture) = &mut self.picture {
                    picture.ctx.intra_matrix = self.intra_matrix;
                    picture.ctx.non_intra_matrix = self.non_intra_matrix;
                }
                Ok(())
            }
            Unit::Extension(Extension::Sequence(_)) => Err(self.error(
                offset,
                DecodeErrorKind::Syntax("sequence_extension without a sequence header"),
            )),
            Unit::Extension(Extension::PictureCoding(_)) => Err(self.error(
                offset,
                DecodeErrorKind::Syntax("picture_coding_extension without a picture header"),
            )),
            Unit::Extension(Extension::Other { identifier })
                if identifier == extension_id::SEQUENCE_SCALABLE =>
            {
                Err(self.error(offset, DecodeErrorKind::Unsupported("scalable sequence")))
            }
            Unit::Extension(_)
            | Unit::Group(_)
            | Unit::UserData(_)
            | Unit::SequenceError
            | Unit::Reserved(_)
            | Unit::System(_) => Ok(()),
        }
    }

    fn start_sequence(
        &mut self,
        offset: u64,
        header: &SequenceHeader,
        extension: &SequenceExtension,
        emit: &mut Emit<'_>,
    ) -> Result<(), DecodeError> {
        if extension.chroma_format != ChromaFormat::Yuv420 {
            return Err(self.error(
                offset,
                DecodeErrorKind::Unsupported("chroma format other than 4:2:0"),
            ));
        }
        let width =
            header.horizontal_size_value | (u16::from(extension.horizontal_size_extension) << 12);
        let height =
            header.vertical_size_value | (u16::from(extension.vertical_size_extension) << 12);
        if width > self.limits.max_width || height > self.limits.max_height {
            return Err(self.error(offset, DecodeErrorKind::TooLarge { width, height }));
        }
        let mb_width = usize::from(width).div_ceil(16);
        // Interlaced frames round to whole field macroblock rows (§6.3.3).
        let mb_height = if extension.progressive_sequence {
            usize::from(height).div_ceil(16)
        } else {
            2 * usize::from(height).div_ceil(32)
        };
        let (coded_width, coded_height) = (mb_width * 16, mb_height * 16);
        let frames = &self.frames;
        if frames.current.width() != coded_width || frames.current.height() != coded_height {
            // A new size invalidates the references.
            self.flush(emit);
            for frame in [
                &mut self.frames.current,
                &mut self.frames.older,
                &mut self.frames.newer,
            ] {
                frame.allocate(coded_width, coded_height);
            }
        }
        self.sequence = Some(Sequence {
            width,
            height,
            mb_width,
            mb_height,
        });
        self.intra_matrix = header
            .intra_quantiser_matrix
            .map_or(DEFAULT_INTRA_MATRIX, |matrix| matrix_to_raster(&matrix.0));
        self.non_intra_matrix = header
            .non_intra_quantiser_matrix
            .map_or(DEFAULT_NON_INTRA_MATRIX, |matrix| {
                matrix_to_raster(&matrix.0)
            });
        Ok(())
    }

    fn start_picture(
        &mut self,
        offset: u64,
        header: PictureHeader,
        coding: &PictureCodingExtension,
        emit: &mut Emit<'_>,
    ) -> Result<(), DecodeError> {
        let Some(sequence) = self.sequence else {
            return Err(self.error(
                offset,
                DecodeErrorKind::Syntax("picture before any sequence header"),
            ));
        };
        if coding.picture_structure != PictureStructure::Frame {
            return Err(self.error(offset, DecodeErrorKind::Unsupported("field pictures")));
        }
        let directions = match header.picture_coding_type {
            PictureCodingType::Intra => usize::from(coding.concealment_motion_vectors),
            PictureCodingType::Predictive => 1,
            PictureCodingType::Bidirectional => 2,
            PictureCodingType::DcIntra => {
                return Err(self.error(offset, DecodeErrorKind::Unsupported("D pictures")));
            }
        };
        if coding.f_code[..directions]
            .iter()
            .flatten()
            .any(|&code| !(1..=9).contains(&code))
        {
            return Err(self.error(offset, DecodeErrorKind::Syntax("f_code outside 1..=9")));
        }
        if header.picture_coding_type != PictureCodingType::Bidirectional {
            // A new anchor releases the previous one for display.
            self.flush(emit);
        }
        self.picture = Some(OpenPicture {
            header,
            ctx: PictureContext {
                coding_type: header.picture_coding_type,
                f_code: coding.f_code,
                intra_dc_precision: coding.intra_dc_precision,
                frame_pred_frame_dct: coding.frame_pred_frame_dct,
                concealment_motion_vectors: coding.concealment_motion_vectors,
                q_scale_type: coding.q_scale_type,
                intra_vlc_format: coding.intra_vlc_format,
                alternate_scan: coding.alternate_scan,
                intra_matrix: self.intra_matrix,
                non_intra_matrix: self.non_intra_matrix,
                mb_width: sequence.mb_width,
                mb_height: sequence.mb_height,
            },
            slices: 0,
        });
        Ok(())
    }

    fn slice(
        &mut self,
        offset: u64,
        vertical_position: u8,
        data: &[u8],
    ) -> Result<(), DecodeError> {
        let Some(picture) = &mut self.picture else {
            return Err(self.error(offset, DecodeErrorKind::Syntax("slice outside a picture")));
        };
        picture.slices += 1;
        let frames = &mut self.frames;
        let references = match picture.ctx.coding_type {
            PictureCodingType::Bidirectional => References {
                forward: &frames.older,
                backward: &frames.newer,
            },
            _ => References {
                forward: &frames.newer,
                backward: &frames.newer,
            },
        };
        let result = decode_slice(
            &picture.ctx,
            &TABLES,
            references,
            &mut frames.current,
            vertical_position,
            data,
        );
        result
            .map(|_| ())
            .map_err(|error| self.error(offset, DecodeErrorKind::Slice(error)))
    }

    /// Completes the open picture: a B picture is emitted, an anchor
    /// becomes the newest reference and is held.
    fn finish_picture(&mut self, emit: &mut Emit<'_>) {
        let Some(picture) = self.picture.take() else {
            return;
        };
        self.coded += 1;
        let info = PictureInfo {
            picture_type: picture.header.picture_coding_type,
            temporal_reference: picture.header.temporal_reference,
        };
        if info.picture_type == PictureCodingType::Bidirectional {
            self.emit(Which::Current, info, emit);
        } else {
            let frames = &mut self.frames;
            std::mem::swap(&mut frames.older, &mut frames.newer);
            std::mem::swap(&mut frames.newer, &mut frames.current);
            self.held = Some(info);
        }
    }

    /// Emits the held anchor, if any.
    fn flush(&mut self, emit: &mut Emit<'_>) {
        if let Some(info) = self.held.take() {
            self.emit(Which::Newer, info, emit);
        }
    }

    /// End of sequence or stream: the open picture, then the held anchor.
    fn end_of_sequence(&mut self, emit: &mut Emit<'_>) {
        self.finish_picture(emit);
        if !self.stopped {
            self.flush(emit);
        }
    }

    fn emit(&mut self, which: Which, info: PictureInfo, emit: &mut Emit<'_>) {
        let Some(sequence) = self.sequence else {
            return;
        };
        let frame = match which {
            Which::Current => &self.frames.current,
            Which::Newer => &self.frames.newer,
        };
        let (width, height) = (usize::from(sequence.width), usize::from(sequence.height));
        let yuv420p = if frame.width() == width && frame.height() == height {
            frame.data()
        } else {
            crop(frame, width, height, &mut self.staging);
            &self.staging
        };
        let flow = emit(Picture {
            width: sequence.width,
            height: sequence.height,
            yuv420p,
            picture_type: info.picture_type,
            temporal_reference: info.temporal_reference,
            index: self.emitted,
        });
        self.emitted += 1;
        if flow.is_break() {
            self.stopped = true;
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Which {
    Current,
    Newer,
}

/// Copies the display area of `frame` into `out` as packed `yuv420p`.
fn crop(frame: &Frame, width: usize, height: usize, out: &mut Vec<u8>) {
    out.clear();
    let [luma, cb, cr] = frame.planes();
    let coded_width = frame.width();
    for row in luma.chunks_exact(coded_width).take(height) {
        out.extend_from_slice(&row[..width]);
    }
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    for plane in [cb, cr] {
        for row in plane.chunks_exact(coded_width / 2).take(chroma_height) {
            out.extend_from_slice(&row[..chroma_width]);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/decoder/tests.rs"]
mod tests;
