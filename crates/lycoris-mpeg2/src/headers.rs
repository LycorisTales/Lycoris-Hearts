//! Header syntax of ITU-T H.262 §6.2.2–6.2.3 and the start codes of
//! Table 6-1.
//!
//! Each parser takes the payload after the 32-bit start code. It requires
//! everything after the last field to be `next_start_code()` zero stuffing,
//! so a field-layout mistake fails on real streams instead of yielding
//! plausible values.

use crate::bits::{BitReader, OutOfData};
use std::fmt;

/// Start-code values (Table 6-1).
pub mod start_code {
    pub const PICTURE: u8 = 0x00;
    pub const SLICE_FIRST: u8 = 0x01;
    pub const SLICE_LAST: u8 = 0xAF;
    pub const USER_DATA: u8 = 0xB2;
    pub const SEQUENCE_HEADER: u8 = 0xB3;
    pub const SEQUENCE_ERROR: u8 = 0xB4;
    pub const EXTENSION: u8 = 0xB5;
    pub const SEQUENCE_END: u8 = 0xB7;
    pub const GROUP: u8 = 0xB8;
    /// `0xB9..=0xFF` are system start codes (ISO/IEC 13818-1).
    pub const SYSTEM_FIRST: u8 = 0xB9;
}

/// `extension_start_code_identifier` values (Table 6-2).
pub mod extension_id {
    pub const SEQUENCE: u8 = 1;
    pub const SEQUENCE_DISPLAY: u8 = 2;
    pub const QUANT_MATRIX: u8 = 3;
    pub const COPYRIGHT: u8 = 4;
    pub const SEQUENCE_SCALABLE: u8 = 5;
    pub const PICTURE_DISPLAY: u8 = 7;
    pub const PICTURE_CODING: u8 = 8;
    pub const PICTURE_SPATIAL_SCALABLE: u8 = 9;
    pub const PICTURE_TEMPORAL_SCALABLE: u8 = 10;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderKind {
    SequenceHeader,
    SequenceExtension,
    SequenceDisplayExtension,
    QuantMatrixExtension,
    PictureCodingExtension,
    Extension,
    GroupOfPictures,
    Picture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderErrorKind {
    Truncated,
    MarkerBit,
    /// Nonzero bits between the last field and the next start code.
    TrailingData,
    /// A field holds a forbidden or reserved value.
    InvalidValue {
        field: &'static str,
        value: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderError {
    pub header: HeaderKind,
    pub kind: HeaderErrorKind,
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header = self.header;
        match self.kind {
            HeaderErrorKind::Truncated => write!(f, "{header:?} is truncated"),
            HeaderErrorKind::MarkerBit => write!(f, "{header:?} has a zero marker bit"),
            HeaderErrorKind::TrailingData => {
                write!(f, "{header:?} is followed by nonzero bits")
            }
            HeaderErrorKind::InvalidValue { field, value } => {
                write!(f, "{header:?} field {field} has invalid value {value}")
            }
        }
    }
}

impl std::error::Error for HeaderError {}

/// 64 quantiser weights in transmission order: the default zig-zag scan of
/// §7.3.1, whatever `alternate_scan` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuantMatrix(pub [u8; 64]);

/// `sequence_header()` (§6.2.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceHeader {
    pub horizontal_size_value: u16,
    pub vertical_size_value: u16,
    pub aspect_ratio_information: u8,
    pub frame_rate_code: u8,
    pub bit_rate_value: u32,
    pub vbv_buffer_size_value: u16,
    pub constrained_parameters_flag: bool,
    pub intra_quantiser_matrix: Option<QuantMatrix>,
    pub non_intra_quantiser_matrix: Option<QuantMatrix>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaFormat {
    Yuv420,
    Yuv422,
    Yuv444,
}

/// `sequence_extension()` (§6.2.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceExtension {
    pub profile_and_level_indication: u8,
    pub progressive_sequence: bool,
    pub chroma_format: ChromaFormat,
    pub horizontal_size_extension: u8,
    pub vertical_size_extension: u8,
    pub bit_rate_extension: u16,
    pub vbv_buffer_size_extension: u8,
    pub low_delay: bool,
    pub frame_rate_extension_n: u8,
    pub frame_rate_extension_d: u8,
}

impl SequenceExtension {
    /// The escape bit of `profile_and_level_indication` (§8.1).
    pub const fn profile_escape(&self) -> bool {
        self.profile_and_level_indication & 0x80 != 0
    }

    /// Profile identification (Table 8-2): 4 is Main.
    pub const fn profile(&self) -> u8 {
        (self.profile_and_level_indication >> 4) & 0x07
    }

    /// Level identification (Table 8-3): 8 is Main.
    pub const fn level(&self) -> u8 {
        self.profile_and_level_indication & 0x0F
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourDescription {
    pub colour_primaries: u8,
    pub transfer_characteristics: u8,
    pub matrix_coefficients: u8,
}

/// `sequence_display_extension()` (§6.2.2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceDisplayExtension {
    pub video_format: u8,
    pub colour_description: Option<ColourDescription>,
    pub display_horizontal_size: u16,
    pub display_vertical_size: u16,
}

/// `quant_matrix_extension()` (§6.2.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuantMatrixExtension {
    pub intra_quantiser_matrix: Option<QuantMatrix>,
    pub non_intra_quantiser_matrix: Option<QuantMatrix>,
    pub chroma_intra_quantiser_matrix: Option<QuantMatrix>,
    pub chroma_non_intra_quantiser_matrix: Option<QuantMatrix>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureStructure {
    TopField,
    BottomField,
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompositeDisplay {
    pub v_axis: bool,
    pub field_sequence: u8,
    pub sub_carrier: bool,
    pub burst_amplitude: u8,
    pub sub_carrier_phase: u8,
}

/// `picture_coding_extension()` (§6.2.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureCodingExtension {
    /// `f_code[s][t]`: `s` 0 forward, 1 backward; `t` 0 horizontal,
    /// 1 vertical. 15 marks an unused vector.
    pub f_code: [[u8; 2]; 2],
    /// 0..=3, for 8..=11 bits of DC precision.
    pub intra_dc_precision: u8,
    pub picture_structure: PictureStructure,
    pub top_field_first: bool,
    pub frame_pred_frame_dct: bool,
    pub concealment_motion_vectors: bool,
    pub q_scale_type: bool,
    pub intra_vlc_format: bool,
    pub alternate_scan: bool,
    pub repeat_first_field: bool,
    pub chroma_420_type: bool,
    pub progressive_frame: bool,
    pub composite_display: Option<CompositeDisplay>,
}

/// An extension unit, by `extension_start_code_identifier`.
// Kept inline for the same reason as `Unit`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extension {
    Sequence(SequenceExtension),
    SequenceDisplay(SequenceDisplayExtension),
    QuantMatrix(QuantMatrixExtension),
    PictureCoding(PictureCodingExtension),
    /// Recognised by identifier only: copyright, scalability, picture
    /// display, or a reserved identifier.
    Other {
        identifier: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeCode {
    pub drop_frame_flag: bool,
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub pictures: u8,
}

/// `group_of_pictures_header()` (§6.2.2.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupOfPicturesHeader {
    pub time_code: TimeCode,
    pub closed_gop: bool,
    pub broken_link: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureCodingType {
    Intra,
    Predictive,
    Bidirectional,
    /// D pictures exist only in ISO/IEC 11172-2 streams.
    DcIntra,
}

/// `picture_header()` (§6.2.3). The vector fields are zero where the
/// picture type does not carry them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureHeader {
    pub temporal_reference: u16,
    pub picture_coding_type: PictureCodingType,
    pub vbv_delay: u16,
    pub full_pel_forward_vector: bool,
    pub forward_f_code: u8,
    pub full_pel_backward_vector: bool,
    pub backward_f_code: u8,
}

/// One parsed start-code unit.
// Units are transient stack values, so the matrix-carrying variants stay
// inline rather than costing an allocation.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit<'a> {
    Picture(PictureHeader),
    /// Slice syntax is left to the decoder; `vertical_position` is the
    /// start-code value (§6.3.16).
    Slice {
        vertical_position: u8,
        data: &'a [u8],
    },
    UserData(&'a [u8]),
    SequenceHeader(SequenceHeader),
    SequenceError,
    Extension(Extension),
    SequenceEnd,
    Group(GroupOfPicturesHeader),
    /// `0xB0`, `0xB1` or `0xB6`.
    Reserved(u8),
    /// A system start code, which never belongs in a video elementary
    /// stream.
    System(u8),
}

impl<'a> Unit<'a> {
    pub fn parse(code: u8, payload: &'a [u8]) -> Result<Self, HeaderError> {
        Ok(match code {
            start_code::PICTURE => Self::Picture(PictureHeader::parse(payload)?),
            start_code::SLICE_FIRST..=start_code::SLICE_LAST => Self::Slice {
                vertical_position: code,
                data: payload,
            },
            start_code::USER_DATA => Self::UserData(payload),
            start_code::SEQUENCE_HEADER => Self::SequenceHeader(SequenceHeader::parse(payload)?),
            start_code::SEQUENCE_ERROR => Self::SequenceError,
            start_code::EXTENSION => Self::Extension(Extension::parse(payload)?),
            start_code::SEQUENCE_END => Self::SequenceEnd,
            start_code::GROUP => Self::Group(GroupOfPicturesHeader::parse(payload)?),
            start_code::SYSTEM_FIRST..=0xFF => Self::System(code),
            _ => Self::Reserved(code),
        })
    }
}

/// Field reader for one header, mapping bit errors to that header.
struct Fields<'a> {
    bits: BitReader<'a>,
    header: HeaderKind,
}

impl<'a> Fields<'a> {
    const fn new(payload: &'a [u8], header: HeaderKind) -> Self {
        Self {
            bits: BitReader::new(payload),
            header,
        }
    }

    const fn error(&self, kind: HeaderErrorKind) -> HeaderError {
        HeaderError {
            header: self.header,
            kind,
        }
    }

    const fn invalid(&self, field: &'static str, value: u32) -> HeaderError {
        self.error(HeaderErrorKind::InvalidValue { field, value })
    }

    fn read(&mut self, bits: u32) -> Result<u32, HeaderError> {
        self.bits
            .read(bits)
            .map_err(|OutOfData| self.error(HeaderErrorKind::Truncated))
    }

    fn read_u8(&mut self, bits: u32) -> Result<u8, HeaderError> {
        debug_assert!(bits <= 8);
        Ok(self.read(bits)? as u8)
    }

    fn read_u16(&mut self, bits: u32) -> Result<u16, HeaderError> {
        debug_assert!(bits <= 16);
        Ok(self.read(bits)? as u16)
    }

    fn flag(&mut self) -> Result<bool, HeaderError> {
        Ok(self.read(1)? == 1)
    }

    fn marker(&mut self) -> Result<(), HeaderError> {
        if self.flag()? {
            Ok(())
        } else {
            Err(self.error(HeaderErrorKind::MarkerBit))
        }
    }

    /// A load flag and, when set, the 64 weights that follow it.
    fn optional_matrix(&mut self) -> Result<Option<QuantMatrix>, HeaderError> {
        if !self.flag()? {
            return Ok(None);
        }
        let mut weights = [0_u8; 64];
        for weight in &mut weights {
            *weight = self.read_u8(8)?;
        }
        Ok(Some(QuantMatrix(weights)))
    }

    /// `next_start_code()`: only zero stuffing may follow.
    fn end(mut self) -> Result<(), HeaderError> {
        if self.bits.align_to_byte() == 0 && self.bits.rest_is_zero() {
            Ok(())
        } else {
            Err(self.error(HeaderErrorKind::TrailingData))
        }
    }
}

impl SequenceHeader {
    pub fn parse(payload: &[u8]) -> Result<Self, HeaderError> {
        let mut fields = Fields::new(payload, HeaderKind::SequenceHeader);
        let horizontal_size_value = fields.read_u16(12)?;
        let vertical_size_value = fields.read_u16(12)?;
        let aspect_ratio_information = fields.read_u8(4)?;
        let frame_rate_code = fields.read_u8(4)?;
        let bit_rate_value = fields.read(18)?;
        fields.marker()?;
        let vbv_buffer_size_value = fields.read_u16(10)?;
        let constrained_parameters_flag = fields.flag()?;
        let intra_quantiser_matrix = fields.optional_matrix()?;
        let non_intra_quantiser_matrix = fields.optional_matrix()?;
        if horizontal_size_value == 0 {
            return Err(fields.invalid("horizontal_size_value", 0));
        }
        if vertical_size_value == 0 {
            return Err(fields.invalid("vertical_size_value", 0));
        }
        // Codes 5..=14 are reserved in H.262 but are pel aspect ratios in
        // ISO/IEC 11172-2, so only the code both forbid is rejected.
        if aspect_ratio_information == 0 {
            return Err(fields.invalid("aspect_ratio_information", 0));
        }
        if !(1..=8).contains(&frame_rate_code) {
            return Err(fields.invalid("frame_rate_code", u32::from(frame_rate_code)));
        }
        fields.end()?;
        Ok(Self {
            horizontal_size_value,
            vertical_size_value,
            aspect_ratio_information,
            frame_rate_code,
            bit_rate_value,
            vbv_buffer_size_value,
            constrained_parameters_flag,
            intra_quantiser_matrix,
            non_intra_quantiser_matrix,
        })
    }
}

impl Extension {
    /// Parses an extension payload, starting at its 4-bit identifier.
    pub fn parse(payload: &[u8]) -> Result<Self, HeaderError> {
        let Some(identifier) = payload.first().map(|byte| byte >> 4) else {
            return Err(HeaderError {
                header: HeaderKind::Extension,
                kind: HeaderErrorKind::Truncated,
            });
        };
        let kind = match identifier {
            extension_id::SEQUENCE => HeaderKind::SequenceExtension,
            extension_id::SEQUENCE_DISPLAY => HeaderKind::SequenceDisplayExtension,
            extension_id::QUANT_MATRIX => HeaderKind::QuantMatrixExtension,
            extension_id::PICTURE_CODING => HeaderKind::PictureCodingExtension,
            _ => return Ok(Self::Other { identifier }),
        };
        let mut fields = Fields::new(payload, kind);
        fields.read(4)?;
        let extension = match identifier {
            extension_id::SEQUENCE => Self::Sequence(sequence_extension(&mut fields)?),
            extension_id::SEQUENCE_DISPLAY => {
                Self::SequenceDisplay(sequence_display_extension(&mut fields)?)
            }
            extension_id::QUANT_MATRIX => Self::QuantMatrix(QuantMatrixExtension {
                intra_quantiser_matrix: fields.optional_matrix()?,
                non_intra_quantiser_matrix: fields.optional_matrix()?,
                chroma_intra_quantiser_matrix: fields.optional_matrix()?,
                chroma_non_intra_quantiser_matrix: fields.optional_matrix()?,
            }),
            _ => Self::PictureCoding(picture_coding_extension(&mut fields)?),
        };
        fields.end()?;
        Ok(extension)
    }
}

fn sequence_extension(fields: &mut Fields<'_>) -> Result<SequenceExtension, HeaderError> {
    let profile_and_level_indication = fields.read_u8(8)?;
    let progressive_sequence = fields.flag()?;
    let chroma_format = match fields.read(2)? {
        1 => ChromaFormat::Yuv420,
        2 => ChromaFormat::Yuv422,
        3 => ChromaFormat::Yuv444,
        value => return Err(fields.invalid("chroma_format", value)),
    };
    let horizontal_size_extension = fields.read_u8(2)?;
    let vertical_size_extension = fields.read_u8(2)?;
    let bit_rate_extension = fields.read_u16(12)?;
    fields.marker()?;
    Ok(SequenceExtension {
        profile_and_level_indication,
        progressive_sequence,
        chroma_format,
        horizontal_size_extension,
        vertical_size_extension,
        bit_rate_extension,
        vbv_buffer_size_extension: fields.read_u8(8)?,
        low_delay: fields.flag()?,
        frame_rate_extension_n: fields.read_u8(2)?,
        frame_rate_extension_d: fields.read_u8(5)?,
    })
}

fn sequence_display_extension(
    fields: &mut Fields<'_>,
) -> Result<SequenceDisplayExtension, HeaderError> {
    let video_format = fields.read_u8(3)?;
    let colour_description = if fields.flag()? {
        Some(ColourDescription {
            colour_primaries: fields.read_u8(8)?,
            transfer_characteristics: fields.read_u8(8)?,
            matrix_coefficients: fields.read_u8(8)?,
        })
    } else {
        None
    };
    let display_horizontal_size = fields.read_u16(14)?;
    fields.marker()?;
    Ok(SequenceDisplayExtension {
        video_format,
        colour_description,
        display_horizontal_size,
        display_vertical_size: fields.read_u16(14)?,
    })
}

fn picture_coding_extension(
    fields: &mut Fields<'_>,
) -> Result<PictureCodingExtension, HeaderError> {
    let mut f_code = [[0_u8; 2]; 2];
    for code in f_code.iter_mut().flatten() {
        *code = fields.read_u8(4)?;
    }
    let intra_dc_precision = fields.read_u8(2)?;
    let picture_structure = match fields.read(2)? {
        1 => PictureStructure::TopField,
        2 => PictureStructure::BottomField,
        3 => PictureStructure::Frame,
        value => return Err(fields.invalid("picture_structure", value)),
    };
    let top_field_first = fields.flag()?;
    let frame_pred_frame_dct = fields.flag()?;
    let concealment_motion_vectors = fields.flag()?;
    let q_scale_type = fields.flag()?;
    let intra_vlc_format = fields.flag()?;
    let alternate_scan = fields.flag()?;
    let repeat_first_field = fields.flag()?;
    let chroma_420_type = fields.flag()?;
    let progressive_frame = fields.flag()?;
    let composite_display = if fields.flag()? {
        Some(CompositeDisplay {
            v_axis: fields.flag()?,
            field_sequence: fields.read_u8(3)?,
            sub_carrier: fields.flag()?,
            burst_amplitude: fields.read_u8(7)?,
            sub_carrier_phase: fields.read_u8(8)?,
        })
    } else {
        None
    };
    Ok(PictureCodingExtension {
        f_code,
        intra_dc_precision,
        picture_structure,
        top_field_first,
        frame_pred_frame_dct,
        concealment_motion_vectors,
        q_scale_type,
        intra_vlc_format,
        alternate_scan,
        repeat_first_field,
        chroma_420_type,
        progressive_frame,
        composite_display,
    })
}

impl GroupOfPicturesHeader {
    pub fn parse(payload: &[u8]) -> Result<Self, HeaderError> {
        let mut fields = Fields::new(payload, HeaderKind::GroupOfPictures);
        let drop_frame_flag = fields.flag()?;
        let hours = fields.read_u8(5)?;
        let minutes = fields.read_u8(6)?;
        fields.marker()?;
        let time_code = TimeCode {
            drop_frame_flag,
            hours,
            minutes,
            seconds: fields.read_u8(6)?,
            pictures: fields.read_u8(6)?,
        };
        let closed_gop = fields.flag()?;
        let broken_link = fields.flag()?;
        fields.end()?;
        Ok(Self {
            time_code,
            closed_gop,
            broken_link,
        })
    }
}

impl PictureHeader {
    pub fn parse(payload: &[u8]) -> Result<Self, HeaderError> {
        let mut fields = Fields::new(payload, HeaderKind::Picture);
        let temporal_reference = fields.read_u16(10)?;
        let picture_coding_type = match fields.read(3)? {
            1 => PictureCodingType::Intra,
            2 => PictureCodingType::Predictive,
            3 => PictureCodingType::Bidirectional,
            4 => PictureCodingType::DcIntra,
            value => return Err(fields.invalid("picture_coding_type", value)),
        };
        let vbv_delay = fields.read_u16(16)?;
        let mut header = Self {
            temporal_reference,
            picture_coding_type,
            vbv_delay,
            full_pel_forward_vector: false,
            forward_f_code: 0,
            full_pel_backward_vector: false,
            backward_f_code: 0,
        };
        if matches!(
            picture_coding_type,
            PictureCodingType::Predictive | PictureCodingType::Bidirectional
        ) {
            header.full_pel_forward_vector = fields.flag()?;
            header.forward_f_code = fields.read_u8(3)?;
        }
        if picture_coding_type == PictureCodingType::Bidirectional {
            header.full_pel_backward_vector = fields.flag()?;
            header.backward_f_code = fields.read_u8(3)?;
        }
        // extra_bit_picture / extra_information_picture: reserved, skipped.
        while fields.flag()? {
            fields.read(8)?;
        }
        fields.end()?;
        Ok(header)
    }
}

#[cfg(test)]
#[path = "../tests/unit/headers/tests.rs"]
mod tests;
