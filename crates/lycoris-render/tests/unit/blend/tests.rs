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
fn native_material_preserves_camera_tex1_with_upper_address_metadata() -> io::Result<()> {
    let mut raw = native_material();
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(draw_tex1_1(&draw, false)?, None);
    assert_eq!(draw_tex1_1(&draw, true)?, None);
    raw[0x84..0x88].copy_from_slice(&1u32.to_le_bytes());
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(draw_tex1_1(&draw, true)?, None);
    Ok(())
}

#[test]
fn tex1_carry_refuses_arbitrary_unrelocated_addresses_instead_of_inheriting() -> io::Result<()> {
    let mut raw = native_material();
    raw[0x38..0x40].copy_from_slice(&0x14u64.to_le_bytes());
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(
        draw_tex1_1(&draw, false).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    Ok(())
}

#[test]
fn a_prim_only_tag_writes_no_tex1() -> io::Result<()> {
    // step2_99's free-camera target: NLOOP 0, PRE with PRIM 0x244, no A+D.
    let mut raw = vec![0; 0xf0];
    raw[0x10..0x18].copy_from_slice(&((1u64 << 46) | (0x244u64 << 47)).to_le_bytes());
    let draw = fps::DrawRecord::read_at(&raw, 0)?;
    assert_eq!(draw_tex1_1(&draw, false)?, None);
    Ok(())
}

#[test]
fn polygonizer_front_face_keeps_the_negative_screen_cross_product() {
    let vertices = [[0.0f32, 0.0], [0.0, 1.0], [1.0, 0.0]];
    let edge = |index: usize| {
        [
            vertices[index][0] - vertices[0][0],
            vertices[index][1] - vertices[0][1],
        ]
    };
    let a = edge(1);
    let b = edge(2);
    assert_eq!(a[0] * b[1] - a[1] * b[0], -1.0);
    assert_eq!(SCREEN_FRONT_FACE, ScreenWinding::CounterClockwise);
}

fn alpha(value: u32) -> GsAlpha {
    GsAlpha::from_raw(value)
}

#[test]
fn transparent_table_entries_name_their_documented_blends() -> io::Result<()> {
    let expected = [
        BlendMode::Opaque,   // 0x000  Cs
        BlendMode::Add,      // 0x148  Cs*As + Cd
        BlendMode::Alpha,    // 0x044  (Cs-Cd)*As + Cd
        BlendMode::Subtract, // 0x142  Cd - Cs*As
    ];
    for (index, mode) in expected.into_iter().enumerate() {
        let entry = *TRANSPARENT_ALPHA_TABLE
            .get(index)
            .ok_or_else(|| invalid("alpha table index"))?;
        assert_eq!(BlendMode::classify(alpha(entry)), mode, "entry {index}");
    }
    // Entries 1 and 3 carry bit 8, outside ALPHA's fields; it is preserved
    // and does not participate in the classification.
    assert_eq!(alpha(TRANSPARENT_ALPHA_TABLE[1]).raw & 0x100, 0x100);
    assert_eq!(alpha(TRANSPARENT_ALPHA_TABLE[3]).raw & 0x100, 0x100);
    Ok(())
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
fn unnamed_alpha_selectors_are_reported_when_asked() -> io::Result<()> {
    // (A,B,C,D) = (0,2,1,0): Cs*Ad, not one of the four named equations.
    let value = alpha(0b00_01_10_00);
    assert_eq!(value.selectors(), (0, 2, 1, 0));
    assert_eq!(BlendMode::classify(value), BlendMode::Alpha);
    let error = BlendMode::classify_checked(value)
        .err()
        .ok_or_else(|| invalid("unnamed selectors must be rejected"))?;
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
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
    Ok(())
}

#[test]
fn the_abe_gate_bit_is_prim_abe_in_the_giftag_high_word() -> io::Result<()> {
    let mask = 0x0020_0000u32;
    assert_eq!(mask, 1 << (47 + 6 - 32));

    let tag = |high: u32| (u64::from(high) << 32) | 0x0000_8000;
    let opaque = Prim::from_giftag(tag(0x300e_4000)).ok_or_else(|| invalid("PRE"))?;
    let glow = Prim::from_giftag(tag(0x3026_4000)).ok_or_else(|| invalid("PRE"))?;
    assert_eq!(opaque.raw, 0x01c);
    assert_eq!(glow.raw, 0x04c);
    assert!(!opaque.blending() && opaque.textured());
    assert!(glow.blending() && !glow.textured());
    assert_eq!(0x300e_4000u32 & mask, 0);
    assert_eq!(0x3026_4000u32 & mask, mask);
    Ok(())
}

#[test]
fn pre_bit_default_makes_slot_b_textured_and_blended() -> io::Result<()> {
    assert!(PRE_ABSENT_DEFAULT.textured());
    assert!(PRE_ABSENT_DEFAULT.blending());
    assert_eq!(Prim::from_giftag(0), None);
    // The shipped slot-B PRIM template, 0x05C: TRISTRIP + IIP + TME + ABE.
    let tag = (1u64 << 46) | (0x05cu64 << 47);
    let prim = Prim::from_giftag(tag).ok_or_else(|| invalid("PRE bit not decoded"))?;
    assert!(prim.textured() && prim.blending());
    // Package 2400's Armageddon5: 0x04C, TME clear, so its second pass is an
    // untextured additive wash and its slot-B texture is never sampled.
    let tag = (1u64 << 46) | (0x04cu64 << 47);
    let prim = Prim::from_giftag(tag).ok_or_else(|| invalid("PRE bit not decoded"))?;
    assert!(!prim.textured() && prim.blending());
    Ok(())
}

#[test]
fn shadow_masks_follow_the_recorded_passes() -> io::Result<()> {
    assert_eq!(
        ShadowPass::CasterRecord.masks(),
        GsMasks {
            fbmsk: 0x00ff_ffff,
            zmsk: true
        }
    );
    assert_eq!(ShadowPass::VolumeCounter.masks().fbmsk, 0x00ff_ffff);
    assert_eq!(ShadowPass::Resolve.masks().fbmsk, 0);
    assert_eq!(ShadowPass::Resolve.blend(), Some(BlendMode::Alpha));
    assert!(!ShadowPass::resolve_prim().textured());
    assert!(ShadowPass::resolve_prim().blending());
    assert_eq!(ShadowPass::CasterRecord.blend(), None);
    Ok(())
}

#[test]
fn blend_names_round_trip() -> io::Result<()> {
    for mode in BlendMode::ALL {
        assert_eq!(BlendMode::from_name(mode.name()), Some(mode));
    }
    assert_eq!(BlendMode::from_name("multiply"), None);
    Ok(())
}
