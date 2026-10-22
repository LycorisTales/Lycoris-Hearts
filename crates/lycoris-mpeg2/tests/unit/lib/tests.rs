use super::*;
use headers::{Extension, HeaderErrorKind, HeaderKind, PictureCodingType};

use crate::test_support::unit;

/// Sequence header, sequence extension, GOP, I picture with its coding
/// extension and one slice, a truncated picture header, sequence end.
fn stream() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(unit(
        0xB3,
        &[0x28, 0x01, 0xC0, 0x25, 0xFF, 0xFF, 0xE0, 0x00],
    ));
    bytes.extend(unit(0xB5, &[0x14, 0x8A, 0x00, 0x01, 0x00, 0x00]));
    bytes.extend(unit(0xB8, &[0x00, 0x08, 0x00, 0x40]));
    bytes.extend(unit(0x00, &[0x00, 0x0F, 0xFF, 0xF8]));
    bytes.extend(unit(0xB5, &[0x8F, 0xFF, 0xF3, 0x80, 0x00]));
    bytes.extend(unit(0x01, &[0x13, 0xF8, 0x00]));
    bytes.extend(unit(0x00, &[0x00, 0x08]));
    bytes.extend(unit(0xB7, &[]));
    bytes
}

fn kind(unit: &Unit<'_>) -> &'static str {
    match unit {
        Unit::SequenceHeader(_) => "sequence header",
        Unit::Extension(Extension::Sequence(_)) => "sequence extension",
        Unit::Extension(Extension::PictureCoding(_)) => "picture coding extension",
        Unit::Group(group) if group.closed_gop => "closed group",
        Unit::Picture(picture) if picture.picture_coding_type == PictureCodingType::Intra => {
            "I picture"
        }
        Unit::Slice { .. } => "slice",
        Unit::SequenceEnd => "sequence end",
        _ => "other",
    }
}

#[test]
fn parses_a_stream_pushed_one_byte_at_a_time() {
    let mut parser = StreamParser::new();
    let mut seen = Vec::new();
    let mut errors = Vec::new();
    let mut drain = |parser: &mut StreamParser| {
        loop {
            match parser.next_unit() {
                Ok(Some(parsed)) => seen.push((parsed.offset, kind(&parsed.unit))),
                Ok(None) => break,
                Err(error) => errors.push(error),
            }
        }
    };
    for byte in stream() {
        parser.push(&[byte]);
        drain(&mut parser);
    }
    parser.finish();
    drain(&mut parser);
    assert_eq!(
        seen,
        [
            (0, "sequence header"),
            (12, "sequence extension"),
            (22, "closed group"),
            (30, "I picture"),
            (38, "picture coding extension"),
            (47, "slice"),
            (60, "sequence end"),
        ]
    );
    assert_eq!(
        errors,
        [SyntaxError::Header {
            offset: 54,
            code: 0x00,
            error: HeaderError {
                header: HeaderKind::Picture,
                kind: HeaderErrorKind::Truncated,
            },
        }]
    );
    assert_eq!(parser.discarded_bytes(), 0);
}
