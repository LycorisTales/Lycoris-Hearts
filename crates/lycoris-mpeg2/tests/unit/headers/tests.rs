use super::*;

use crate::test_support::BitWriter;

type TestResult = Result<(), HeaderError>;

fn weights(first: u8) -> [u8; 64] {
    std::array::from_fn(|index| first + index as u8)
}

fn put_matrix(writer: &mut BitWriter, matrix: Option<[u8; 64]>) {
    writer.flag(matrix.is_some());
    for weight in matrix.into_iter().flatten() {
        writer.put(u32::from(weight), 8);
    }
}

#[test]
fn sequence_header_with_loaded_intra_matrix() -> TestResult {
    let mut writer = BitWriter::new();
    writer
        .put(640, 12)
        .put(448, 12)
        .put(2, 4)
        .put(5, 4)
        .put(0x2_5BCD, 18)
        .flag(true)
        .put(112, 10)
        .flag(false);
    put_matrix(&mut writer, Some(weights(8)));
    put_matrix(&mut writer, None);
    let header = SequenceHeader::parse(&writer.bytes())?;
    assert_eq!(
        header,
        SequenceHeader {
            horizontal_size_value: 640,
            vertical_size_value: 448,
            aspect_ratio_information: 2,
            frame_rate_code: 5,
            bit_rate_value: 0x2_5BCD,
            vbv_buffer_size_value: 112,
            constrained_parameters_flag: false,
            intra_quantiser_matrix: Some(QuantMatrix(weights(8))),
            non_intra_quantiser_matrix: None,
        }
    );
    Ok(())
}

#[test]
fn sequence_extensions() -> TestResult {
    let mut writer = BitWriter::new();
    writer
        .put(1, 4)
        .put(0x48, 8)
        .flag(false)
        .put(1, 2)
        .put(0, 2)
        .put(0, 2)
        .put(0x123, 12)
        .flag(true)
        .put(0x45, 8)
        .flag(false)
        .put(0, 2)
        .put(0, 5);
    let Extension::Sequence(sequence) = Extension::parse(&writer.bytes())? else {
        panic!("not a sequence extension");
    };
    assert_eq!((sequence.profile(), sequence.level()), (4, 8));
    assert!(!sequence.profile_escape());
    assert_eq!(sequence.chroma_format, ChromaFormat::Yuv420);
    assert_eq!(sequence.bit_rate_extension, 0x123);
    assert_eq!(sequence.vbv_buffer_size_extension, 0x45);

    let mut writer = BitWriter::new();
    writer
        .put(2, 4)
        .put(2, 3)
        .flag(true)
        .put(5, 8)
        .put(5, 8)
        .put(6, 8)
        .put(640, 14)
        .flag(true)
        .put(448, 14);
    assert_eq!(
        Extension::parse(&writer.bytes())?,
        Extension::SequenceDisplay(SequenceDisplayExtension {
            video_format: 2,
            colour_description: Some(ColourDescription {
                colour_primaries: 5,
                transfer_characteristics: 5,
                matrix_coefficients: 6,
            }),
            display_horizontal_size: 640,
            display_vertical_size: 448,
        })
    );
    Ok(())
}

#[test]
fn quant_matrix_extension_loads_chroma_matrices() -> TestResult {
    let mut writer = BitWriter::new();
    writer.put(3, 4);
    put_matrix(&mut writer, None);
    put_matrix(&mut writer, Some(weights(16)));
    put_matrix(&mut writer, Some(weights(1)));
    put_matrix(&mut writer, None);
    assert_eq!(
        Extension::parse(&writer.bytes())?,
        Extension::QuantMatrix(QuantMatrixExtension {
            intra_quantiser_matrix: None,
            non_intra_quantiser_matrix: Some(QuantMatrix(weights(16))),
            chroma_intra_quantiser_matrix: Some(QuantMatrix(weights(1))),
            chroma_non_intra_quantiser_matrix: None,
        })
    );
    Ok(())
}

#[test]
fn group_of_pictures_header() -> TestResult {
    let mut writer = BitWriter::new();
    writer
        .flag(false)
        .put(1, 5)
        .put(2, 6)
        .flag(true)
        .put(3, 6)
        .put(4, 6)
        .flag(false)
        .flag(true);
    let group = GroupOfPicturesHeader::parse(&writer.bytes())?;
    assert_eq!(
        (group.time_code.hours, group.time_code.minutes),
        (1, 2),
        "{group:?}"
    );
    assert_eq!((group.time_code.seconds, group.time_code.pictures), (3, 4));
    assert!(!group.closed_gop && group.broken_link);
    Ok(())
}

#[test]
fn b_picture_header_skips_extra_information() -> TestResult {
    let mut writer = BitWriter::new();
    writer
        .put(513, 10)
        .put(3, 3)
        .put(0xFFFF, 16)
        .flag(false)
        .put(7, 3)
        .flag(false)
        .put(7, 3)
        .flag(true)
        .put(0xA5, 8)
        .flag(false);
    assert_eq!(
        PictureHeader::parse(&writer.bytes())?,
        PictureHeader {
            temporal_reference: 513,
            picture_coding_type: PictureCodingType::Bidirectional,
            vbv_delay: 0xFFFF,
            full_pel_forward_vector: false,
            forward_f_code: 7,
            full_pel_backward_vector: false,
            backward_f_code: 7,
        }
    );
    Ok(())
}

#[test]
fn picture_coding_extension_with_composite_display() -> TestResult {
    let mut writer = BitWriter::new();
    writer.put(8, 4);
    for code in [1, 2, 3, 15] {
        writer.put(code, 4);
    }
    writer.put(2, 2).put(3, 2);
    for flag in [true, false, true, false, true, false, false, true, false] {
        writer.flag(flag);
    }
    writer
        .flag(true)
        .flag(true)
        .put(5, 3)
        .flag(false)
        .put(0x55, 7)
        .put(0xC3, 8);
    let Extension::PictureCoding(coding) = Extension::parse(&writer.bytes())? else {
        panic!("not a picture coding extension");
    };
    assert_eq!(coding.f_code, [[1, 2], [3, 15]]);
    assert_eq!(coding.intra_dc_precision, 2);
    assert_eq!(coding.picture_structure, PictureStructure::Frame);
    assert!(coding.top_field_first && !coding.frame_pred_frame_dct);
    assert!(coding.concealment_motion_vectors && !coding.q_scale_type);
    assert!(coding.intra_vlc_format && !coding.alternate_scan);
    assert!(!coding.repeat_first_field && coding.chroma_420_type);
    assert!(!coding.progressive_frame);
    assert_eq!(
        coding.composite_display,
        Some(CompositeDisplay {
            v_axis: true,
            field_sequence: 5,
            sub_carrier: false,
            burst_amplitude: 0x55,
            sub_carrier_phase: 0xC3,
        })
    );
    Ok(())
}

fn error<T>(header: HeaderKind, kind: HeaderErrorKind) -> Result<T, HeaderError> {
    Err(HeaderError { header, kind })
}

#[test]
fn malformed_headers_are_rejected() {
    // GOP with a zero marker bit after the minutes.
    let mut writer = BitWriter::new();
    writer.put(0, 12).flag(false).put(0, 14);
    assert_eq!(
        GroupOfPicturesHeader::parse(&writer.bytes()),
        error(HeaderKind::GroupOfPictures, HeaderErrorKind::MarkerBit)
    );
    // I picture whose stuffing holds a one bit.
    let mut writer = BitWriter::new();
    writer.put(0, 10).put(1, 3).put(0, 16).flag(false).put(1, 2);
    assert_eq!(
        PictureHeader::parse(&writer.bytes()),
        error(HeaderKind::Picture, HeaderErrorKind::TrailingData)
    );
    // Picture coding type 0 is forbidden.
    let mut writer = BitWriter::new();
    writer.put(0, 10).put(0, 3).put(0, 19);
    assert_eq!(
        PictureHeader::parse(&writer.bytes()),
        error(
            HeaderKind::Picture,
            HeaderErrorKind::InvalidValue {
                field: "picture_coding_type",
                value: 0
            }
        )
    );
    // Picture structure 0 is reserved.
    let mut writer = BitWriter::new();
    writer
        .put(8, 4)
        .put(0xFFFF, 16)
        .put(0, 2)
        .put(0, 2)
        .put(0, 16);
    assert_eq!(
        Extension::parse(&writer.bytes()),
        error(
            HeaderKind::PictureCodingExtension,
            HeaderErrorKind::InvalidValue {
                field: "picture_structure",
                value: 0
            }
        )
    );
    // A sequence header cut off inside its fields.
    assert_eq!(
        SequenceHeader::parse(&[0x28, 0x01, 0xC0]),
        error(HeaderKind::SequenceHeader, HeaderErrorKind::Truncated)
    );
}

#[test]
fn units_dispatch_on_start_code() -> TestResult {
    assert_eq!(
        Unit::parse(0x1C, &[0x13])?,
        Unit::Slice {
            vertical_position: 0x1C,
            data: &[0x13]
        }
    );
    assert_eq!(Unit::parse(0xB2, b"ud")?, Unit::UserData(b"ud"));
    assert_eq!(Unit::parse(0xB7, &[])?, Unit::SequenceEnd);
    assert_eq!(Unit::parse(0xB6, &[])?, Unit::Reserved(0xB6));
    assert_eq!(Unit::parse(0xE0, &[])?, Unit::System(0xE0));
    assert_eq!(
        Unit::parse(0xB5, &[0x40, 0x00])?,
        Unit::Extension(Extension::Other {
            identifier: extension_id::COPYRIGHT
        })
    );
    Ok(())
}
