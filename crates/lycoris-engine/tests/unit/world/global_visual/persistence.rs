use super::*;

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
