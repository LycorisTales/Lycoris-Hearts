use super::*;

#[test]
fn the_blush_ramps_over_its_rate_and_the_zero_rate_write_is_immediate() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_palette_morph(0, 1, 15.0, None, 1.0));
    assert_eq!(state.value(1), 0.0);
    assert!(state.is_working(1));
    for _ in 0..15 {
        state.run(1.0);
    }
    // Native writes the sample at t=14 before advancing the fifteenth
    // Run to t=15; the next Run first writes the full endpoint.
    assert!(state.value(1) < 1.0);
    assert!(state.is_working(1));
    state.run(1.0);
    assert!((state.value(1) - 1.0).abs() < 1e-6);
    assert!(state.is_working(1));

    state.run(1.0);
    assert!(!state.is_working(1));
    assert!((state.value(1) - 1.0).abs() < 1e-6);

    // Rate 0 takes `c.le.s f22, f0` and writes through at once.
    assert!(state.play_palette_morph(0, 1, 0.0, None, 0.0));
    assert_eq!(state.value(1), 0.0);
    assert!(!state.is_working(1));
}

#[test]
fn the_colour_rate_ramps_to_the_507_1_shade_and_scales_the_base_colour() {
    let mut state = CharaAutoRate::default();

    assert_eq!(state.colour_rate(0), [1.0; 3]);
    assert_eq!(state.colour_rate_product(), [1.0; 4]);

    let shade = [0.54, 0.840_000_03, 0.840_000_03];
    assert!(state.play_colour_rate(0x0e, 0, 9.0, None, shade));
    assert!(state.colour_is_working(0));

    assert_eq!(state.colour_rate(0), [1.0; 3]);
    for _ in 0..9 {
        state.run(1.0);
    }
    assert!(state.colour_rate(0)[0] > shade[0]);
    state.run(1.0);
    let value = state.colour_rate(0);
    for lane in 0..3 {
        assert!(
            (value[lane] - shade[lane]).abs() < 1e-6,
            "lane {lane} reached {}",
            value[lane]
        );
    }

    state.run(1.0);
    assert!(!state.colour_is_working(0));

    let product = state.colour_rate_product();
    let ambient = [0.843_137_1_f32, 0.823_529_3, 0.764_705_8];
    let expected = [0.455_294_1_f32, 0.691_764_6, 0.642_352_9];
    for lane in 0..3 {
        let scaled = ambient[lane] * product[lane];
        assert!(
            (scaled - expected[lane]).abs() < 1e-5,
            "lane {lane}: {scaled} vs the expected {}",
            expected[lane]
        );
    }

    assert!(state.play_colour_rate(0x0e, 0, 30.0, None, [1.0; 3]));
    assert!(!state.play_colour_rate(COLOUR_FLAG_KEEP_RUNNING, 0, 30.0, None, [0.5, 0.5, 0.5]));
    state.stop_colour_rate(None);
    assert!(!state.colour_is_working(0));
    assert!(!state.play_colour_rate(0, 0, 30.0, None, state.colour_rate(0)));

    assert!(state.play_colour_rate(0x0e, 0, 0.0, None, [0.25, 0.5, 0.75]));
    assert_eq!(state.colour_rate(0), [0.25, 0.5, 0.75]);
    assert!(!state.colour_is_working(0));

    assert!(state.play_colour_rate(0x0e, 1, 0.0, None, [0.5, 1.0, 1.0]));
    let product = state.colour_rate_product();
    assert!((product[0] - 0.125).abs() < 1e-6, "{product:?}");
    assert!(
        (product[3] - 1.0).abs() < 1e-6,
        "the alpha lane is not a colour rate"
    );
}

#[test]
fn only_the_keep_running_flag_holds_a_running_palette_record() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_palette_morph(0, 1, 15.0, None, 1.0));
    // The clone flags alone do not hold the running record.
    assert!(state.play_palette_morph(0x0001_0080, 1, 0.0, None, 0.5));
    assert!(!state.is_working(1));
    assert_eq!(state.value(1), 0.5);
    assert!(state.play_palette_morph(0, 1, 15.0, None, 1.0));
    assert!(!state.play_palette_morph(FLAG_KEEP_RUNNING, 1, 0.0, None, 0.0));
    assert!(state.is_working(1));
}

#[test]
fn flag_bit_0_eases_a_scalar_record_and_bit_6_loops_it() {
    let mut linear = CharaAutoRate::default();
    let mut eased = CharaAutoRate::default();
    assert!(linear.play_transparency(0, 1, 4.0, Some(0.0), 1.0));
    assert!(eased.play_transparency(0x01, 1, 4.0, Some(0.0), 1.0));
    for _ in 0..2 {
        linear.run(1.0);
        eased.run(1.0);
    }
    assert_eq!(linear.transparency(1), 0.25);
    assert_eq!(eased.transparency(1), 0.156_25);
    let mut looping = CharaAutoRate::default();
    assert!(looping.play_transparency(0x40, 1, 2.0, Some(0.0), 1.0));
    for _ in 0..4 {
        looping.run(1.0);
    }
    assert_eq!(looping.transparency(1), 1.0);
    assert!(looping.transparency_is_working(1));
    looping.run(1.0);
    // The clock wrapped past the end and the ramp starts again.
    assert!(looping.transparency(1) < 1.0);
    assert!(looping.transparency_is_working(1));
}

#[test]
fn flag_bit_0_eases_every_lane_of_a_colour_record() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_colour_rate(0x0f, 1, 4.0, Some([0.0; 3]), [1.0, 2.0, 4.0]));
    state.run(1.0);
    state.run(1.0);
    assert_eq!(state.colour_rate(1), [0.156_25, 0.312_5, 0.625]);
}

#[test]
fn a_colour_record_writes_only_the_lanes_its_flags_name() {
    let mut state = CharaAutoRate::default();
    // Flags bit 1 names lane 0 only.
    assert!(state.play_colour_rate(0x02, 1, 0.0, None, [0.5; 3]));
    assert_eq!(state.colour_rate(1), [0.5, 1.0, 1.0]);
    // Bits 2 and 3 name lanes 1 and 2.
    assert!(state.play_colour_rate(0x0c, 1, 2.0, None, [0.0; 3]));
    for _ in 0..3 {
        state.run(1.0);
    }
    assert_eq!(state.colour_rate(1), [0.5, 0.0, 0.0]);
}
