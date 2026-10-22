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
    assert!(state.play_colour_rate(0, 0, 9.0, None, shade));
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
            "lane {lane}: {scaled} vs the console's {}",
            expected[lane]
        );
    }

    assert!(state.play_colour_rate(0, 0, 30.0, None, [1.0; 3]));
    assert!(!state.play_colour_rate(COLOUR_FLAG_KEEP_RUNNING, 0, 30.0, None, [0.5, 0.5, 0.5]));
    state.stop_colour_rate(None);
    assert!(!state.colour_is_working(0));
    assert!(!state.play_colour_rate(0, 0, 30.0, None, state.colour_rate(0)));

    assert!(state.play_colour_rate(0, 0, 0.0, None, [0.25, 0.5, 0.75]));
    assert_eq!(state.colour_rate(0), [0.25, 0.5, 0.75]);
    assert!(!state.colour_is_working(0));

    assert!(state.play_colour_rate(0, 1, 0.0, None, [0.5, 1.0, 1.0]));
    let product = state.colour_rate_product();
    assert!((product[0] - 0.125).abs() < 1e-6, "{product:?}");
    assert!(
        (product[3] - 1.0).abs() < 1e-6,
        "the alpha lane is not a colour rate"
    );
}
