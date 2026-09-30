use lycoris_assets::renderer_colour::RendererColour;

#[test]
fn polygon_transparency_preserves_cache_and_header_branch_order() -> std::io::Result<()> {
    use lycoris_formats::fps::TransparencyHeader;
    let mut state = RendererColour::from_constructor(0, 0);
    assert_eq!(
        state.polygon_transparency(0x1000, 4, || panic!("forced"))?,
        7
    );
    assert_eq!(state.flags_59d & 8, 8);
    state.flags_59d = 1;
    assert_eq!(state.polygon_transparency(0, 11, || panic!("cached"))?, 11);
    state.flags_59d = 0x19;
    assert_eq!(state.polygon_transparency(0, 0, || panic!("override"))?, 10);
    state.flags_59d = 9;
    state.transparency_210 = 2;
    assert_eq!(state.polygon_transparency(0, 0, || Ok(None))?, 2);
    assert_eq!(state.flags_59d, 9);
    for (kind, expected) in [(0, 2), (2, 1), (4, 6), (3, 3), (5, 8), (6, 11), (255, 2)] {
        state.flags_59d = 0x49;
        assert_eq!(
            state.polygon_transparency(0, 0, || Ok(Some(TransparencyHeader {
                field_04: 1,
                kind_3c: kind,
                flags_54: 0
            })))?,
            expected
        );
        assert_eq!(state.flags_59d, 0x41);
    }
    state.flags_59d |= 8;
    assert_eq!(
        state.polygon_transparency(0, 0, || Ok(Some(TransparencyHeader {
            field_04: 0,
            kind_3c: 2,
            flags_54: 1
        })))?,
        8
    );
    state.flags_59d |= 8;
    let before = state;
    assert!(
        state
            .polygon_transparency(0, 0, || Err(std::io::Error::other("missing data")))
            .is_err()
    );
    assert_eq!(state, before);
    Ok(())
}

#[test]
fn constructor_preserves_only_upper_flags_and_reads_manager_low_bit() {
    for (previous, manager, expected) in [(0xff, 0, 0xe9), (0, 3, 0x0b), (0x40, 2, 0x49)] {
        let state = RendererColour::from_constructor(previous, manager);
        assert_eq!(state.base_560, [1.; 4]);
        assert_eq!(state.multiplier_570, [1.; 4]);
        assert_eq!(state.combined_580, [1.; 4]);
        assert_eq!(state.transparency_210, 0);
        assert_eq!(state.flags_59d, expected);
    }
}

#[test]
fn automatic_transparency_preserves_rgb_and_updates_mode_dirty_and_combined() -> std::io::Result<()>
{
    let mut state = RendererColour {
        base_560: [2., 3., 4., 0.5],
        multiplier_570: [0.5, 2., 0.25, 1.],
        combined_580: [1., 6., 1., 0.5],
        transparency_210: 7,
        flags_59d: 0x41,
    };
    let original = state;
    assert!(!state.set_auto_transparent(-1.)?);
    assert_eq!(state, original);
    assert!(state.set_auto_transparent(0.25)?);
    assert_eq!(state.transparency_210, 2);
    assert_eq!(state.flags_59d, 0x49);
    assert_eq!(state.multiplier_570, [0.5, 2., 0.25, 0.25]);
    assert_eq!(state.combined_580, [1., 6., 1., 0.125]);
    for amount in [1., 2.] {
        assert!(state.set_auto_transparent(amount)?);
        assert_eq!(state.transparency_210, 0);
        assert_eq!(state.combined_580, original.combined_580);
    }
    state.set_auto_transparent(-0.)?;
    assert_eq!(state.transparency_210, 2);
    assert_eq!(state.multiplier_570[3].to_bits(), (-0.0f32).to_bits());
    let previous = state;
    assert!(state.set_auto_transparent(f32::NAN).is_err());
    assert_eq!(state, previous);
    state.base_560[1] = f32::MAX;
    let previous = state;
    assert!(state.set_auto_transparent(0.5).is_err());
    assert_eq!(state, previous);
    Ok(())
}
