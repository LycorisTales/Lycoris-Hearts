use super::*;

fn native_material() -> Vec<u8> {
    let mut raw = vec![0; 0xf0];
    let write = |raw: &mut [u8], offset, value: u64| {
        raw[offset..offset + 8].copy_from_slice(&value.to_le_bytes())
    };
    write(&mut raw, 0x10, 0x1000_0000_0000_8004);
    write(&mut raw, 0x18, 0xeeee_eeee);
    for (offset, address) in [
        (0x28, 0x42),
        (0x38, 6),
        (0x48, 0xb350_0000_0006),
        (0x58, 0),
        (0x98, 0x42),
        (0xa8, 6),
        (0xb8, 6),
    ] {
        write(&mut raw, offset, address);
    }
    raw
}

#[test]
fn material_preserves_camera_tex1_with_upper_address_metadata() -> io::Result<()> {
    let mut raw = native_material();
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(draw_tex1_1(&draw, false)?, None);
    assert_eq!(draw_tex1_1(&draw, true)?, None);
    raw[0x84..0x88].copy_from_slice(&1u32.to_le_bytes());
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(draw_tex1_1(&draw, true)?, None);
    Ok(())
}

fn alpha(value: u32) -> GsAlpha {
    GsAlpha::from_raw(value)
}

#[test]
fn subtract_is_reverse_subtract_and_not_ordinary_alpha() -> io::Result<()> {
    let mode = BlendMode::classify(alpha(0x42));
    assert_eq!(mode, BlendMode::Subtract);
    assert_eq!(
        mode.equation(),
        BlendEquation {
            operation: BlendOperation::ReverseSubtract,
            source: BlendFactor::One,
            destination: BlendFactor::One,
        }
    );
    assert_eq!(
        BlendMode::Alpha.equation().destination,
        BlendFactor::OneMinusSourceAlpha
    );
    assert_eq!(BlendMode::Add.equation().destination, BlendFactor::One);
    Ok(())
}

#[test]
fn make_trans_table_only_overrides_a_record_that_does_not_already_blend() -> io::Result<()> {
    assert_eq!(
        transparent_override(COLOUR_RATE_TRANSPARENT_MODE, false)?,
        Some(BlendMode::Alpha)
    );
    assert_eq!(
        transparent_override(COLOUR_RATE_TRANSPARENT_MODE, true)?,
        None
    );

    assert_eq!(transparent_override(0, false)?, None);
    assert_eq!(transparent_override(0, true)?, None);
    // Mode 2's table entry is 0x044, ordinary alpha; mode 1's is additive
    // and mode 3's subtractive, so the override is the table, not a
    // hard-coded equation.
    assert_eq!(transparent_override(1, false)?, Some(BlendMode::Add));
    assert_eq!(transparent_override(3, false)?, Some(BlendMode::Subtract));
    assert_eq!(TRANSPARENT_ALPHA_TABLE[2], 0x044);
    // Eleven entries, so a twelfth mode is reported rather than guessed.
    let error = transparent_override(11, false)
        .err()
        .ok_or_else(|| invalid("mode 11 must be rejected"))?;
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    // The tail slots add Cs*As alone as slot 11.
    assert_eq!(TAIL_ALPHA_TABLE[..11], TRANSPARENT_ALPHA_TABLE);
    let source = BlendMode::classify_checked(GsAlpha::from_raw(TAIL_ALPHA_TABLE[11]))?;
    assert_eq!(source, BlendMode::Source);
    assert_eq!(
        crate::overlay::composite([200, 100, 10, 64], [50, 50, 50], source),
        [100, 50, 5]
    );
    Ok(())
}

#[test]
fn destination_add_selects_feedback_instead_of_source_over() {
    assert_eq!(BlendMode::classify(alpha(0x49)), BlendMode::DestinationAdd);
    assert_eq!(
        BlendMode::classify_checked(alpha(0x49)).unwrap(),
        BlendMode::DestinationAdd
    );
    assert_eq!(
        crate::overlay::composite([16, 200, 0, 64], [80, 81, 213], BlendMode::DestinationAdd),
        [120, 121, 255]
    );
}
