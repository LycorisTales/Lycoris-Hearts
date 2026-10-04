use super::*;

#[test]
fn zero_control_and_unselected_operands_preserve_native_state() -> io::Result<()> {
    let mut state = PersistenceState::ordinary_main_loop();
    let before = state;
    assert!(!state.command(&[0, 0x3e4c_cccd, 0x43c8_0000, 0, 0xc248_0000, 0])?);
    assert_eq!(state, before);
    let mut words = before.words();
    words[6] = 0x8000_0000;
    assert_eq!(PersistenceState::from_words(&words)?.words(), words);
    Ok(())
}

#[test]
fn selected_cursor_order_and_final_warp_clear_match_command68() -> io::Result<()> {
    let mut state = PersistenceState::default();
    state.command(&[
        0x2000_1f6a,
        0x3f00_0000,
        0x3e80_0000,
        0x1234_5678,
        0x9abc_def0,
        0x3f80_0000,
        0x4000_0000,
        0x4040_0000,
        0x4080_0000,
        0x0080_8080,
        0x40a0_0000,
        0x40c0_0000,
        0x1080_8080,
        0x40e0_0000,
        0x4100_0000,
    ])?;
    assert!(state.enabled && state.image && state.capture);
    assert!(!state.warp);
    assert_eq!(state.layer_count, 2);
    assert_eq!(state.image_coefficient_bits, 0x3f00_0000);
    assert_eq!(state.capture_coefficient_bits, 0x3e80_0000);
    assert_eq!(state.image_rgba, 0x1234_5678);
    assert_eq!(state.warp_rgba, 0x9abc_def0);
    assert_eq!(
        state.warp_bits,
        [0x3f80_0000, 0x4000_0000, 0x4040_0000, 0x4080_0000]
    );
    assert_eq!(state.layer_rgba[..2], [0x0080_8080, 0x1080_8080]);
    assert_eq!(
        state.layer_offsets[..2],
        [[0x40a0_0000, 0x40c0_0000], [0x40e0_0000, 0x4100_0000]]
    );
    Ok(())
}

#[test]
fn bounds_and_short_selected_operand_refuse_before_any_store() {
    let mut state = PersistenceState::ordinary_main_loop();
    let before = state;
    for words in [&[0xf000_0000][..], &[0x9000_0100, 0][..], &[0x1000][..]] {
        assert!(state.command(words).is_err());
        assert_eq!(state, before);
    }
    assert!(PersistenceState::from_words(&[]).is_err());
}

#[test]
fn main_loop_coefficients_warp_quantization_and_alpha_cap_are_source_exact() -> io::Result<()> {
    let state = PersistenceState::ordinary_main_loop();
    let plan = state.compile(false, 0x61)?;
    assert!(plan.initialize);
    assert!(plan.sampling.magnify_linear && plan.sampling.minify_linear);
    assert_eq!(plan.capture_alpha, 23);
    assert_eq!(plan.warp_xy, [-3, -14, 3, 0]);
    assert_eq!(plan.layers[0].rgba, 0x6680_8080);
    assert!(!state.compile(true, 0x61)?.initialize);
    assert_eq!(prepare_alpha(true, Some(1), 1.0).to_bits(), 0x3f7e_353f);
    assert_eq!(prepare_alpha(true, Some(3), 1.0), 1.0);
    assert_eq!(prepare_alpha(true, None, 1.0), 1.0);
    assert_eq!(prepare_alpha(false, Some(1), 1.0), 1.0);
    assert_eq!(prepare_alpha(true, Some(1), 0.25), 0.25);
    assert!(state.compile(true, 0x101).is_err());
    Ok(())
}

#[test]
fn layer_coefficient_recurrence_and_authored_alpha_or_survive_checkpoint() -> io::Result<()> {
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 2;
    state.layer_rgba[0] = 0x8080_8080;
    let plan = state.compile(true, 0x61)?;
    assert_eq!(plan.layers[0].rgba >> 24, 128 | 85);
    assert_eq!(plan.layers[1].rgba >> 24, 51);
    assert_eq!(
        PersistenceState::from_words(&state.words())?.compile(true, 0x61)?,
        plan
    );
    Ok(())
}
