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

/// The three early-outs, each at its own address.
#[test]
fn the_three_early_outs_hold() {
    let mut state = CharaAutoRate::default();

    assert!(!state.play_palette_morph(0, 1, 15.0, Some(0.0), 0.0));
    assert!(state.palette_morphs().is_empty());

    assert!(state.play_palette_morph(0, 1, 30.0, None, 1.0));

    assert!(!state.play_palette_morph(FLAG_KEEP_RUNNING, 1, 30.0, None, 0.5));
    assert!(state.is_working(1));
    // Without it the live record is replaced.
    assert!(state.play_palette_morph(0, 1, 30.0, None, 0.5));
    assert!(state.is_working(1));

    state.stop(None);
    assert!(!state.is_working(1));
}

#[test]
fn a_negative_from_starts_at_the_live_value() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_palette_morph(0, 1, 0.0, None, 0.75));
    assert_eq!(state.value(1), 0.75);
    assert!(state.play_palette_morph(0, 1, 10.0, None, 0.25));
    let value = state.palette_morphs().first().map(|channel| channel.value);
    assert_eq!(value.map(|value| (value - 0.75).abs() < 1e-6), Some(true));
    state.run(5.0);
    assert_eq!(
        state.value(1),
        0.75,
        "first Run writes t=0 before advancing"
    );
    state.run(1.0);
    let mid = state.value(1);
    assert!(mid < 0.75 && mid > 0.25, "mid ramp value {mid}");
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

#[test]
fn the_transparency_channel_writes_the_slots_alpha_and_leaves_its_colour() {
    let mut state = CharaAutoRate::default();
    assert_eq!(state.transparency(1), 1.0);
    assert_eq!(state.transparency_product(), 1.0);

    let shade = [0.54, 0.840_000_03, 0.840_000_03];
    assert!(state.play_colour_rate(0, 0, 0.0, None, shade));

    assert!(state.play_transparency(0, 1, 0.0, Some(-1.0), 0.0));
    assert_eq!(state.transparency(1), 0.0);
    assert!(!state.transparency_is_working(1));
    assert_eq!(state.transparency_product(), 0.0);
    assert_eq!(state.colour_rate(0), shade);
    assert_eq!(
        state.colour_rate_product(),
        [shade[0], shade[1], shade[2], 1.0]
    );

    // The restore.
    assert!(state.play_transparency(0, 1, 0.0, Some(-1.0), 1.0));
    assert_eq!(state.transparency_product(), 1.0);

    assert!(!state.play_transparency(0, 1, 6.0, Some(-1.0), 1.0));

    assert!(state.play_transparency(0, 1, 6.0, Some(-1.0), 0.0));
    assert!(state.transparency_is_working(1));
    assert_eq!(state.transparency(1), 1.0);
    state.run(3.0);
    assert_eq!(state.transparency(1), 1.0);
    state.run(1.0);
    let half = state.transparency(1);
    assert!((half - 0.5).abs() < 1e-6, "midpoint {half}");

    for _ in 0..4 {
        state.run(1.0);
    }
    assert_eq!(state.transparency(1), 0.0);
    assert!(!state.transparency_is_working(1));

    assert!(state.play_transparency(0, 1, 30.0, Some(-1.0), 1.0));
    assert!(!state.play_transparency(TRANSPARENT_FLAG_KEEP_RUNNING, 1, 30.0, Some(-1.0), 0.25));
    assert!(state.play_transparency(0, 1, 30.0, Some(-1.0), 0.25));
    state.stop_transparency(Some(1));
    assert!(!state.transparency_is_working(1));

    assert!(state.play_transparency(0, 1, 0.0, Some(-1.0), 0.5));
    assert!(state.play_transparency(0, 2, 0.0, Some(-1.0), 0.5));
    assert!((state.transparency_product() - 0.25).abs() < 1e-6);

    assert!(state.play_transparency(0, 0, 0.0, Some(0.75), 0.5));
    assert!((state.transparency_product() - 0.125).abs() < 1e-6);

    assert!(state.play_transparency(0, 3, 0.0, Some(-1.0), 0.0));
    assert!((state.transparency_product() - 0.125).abs() < 1e-6);
}

#[test]
fn a_completed_script_slot_two_can_be_replaced_but_a_live_one_is_kept() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_transparency(0, 2, 0.0, None, 0.3));
    assert!(!state.transparency_is_working(2));
    assert!(state.play_transparency(TRANSPARENT_FLAG_KEEP_RUNNING, 2, 6.0, None, 1.0));
    assert!(state.transparency_is_working(2));
    assert!(!state.play_transparency(TRANSPARENT_FLAG_KEEP_RUNNING, 2, 6.0, None, 0.0));
    for _ in 0..7 {
        state.run(1.0);
    }
    assert!((state.transparency(2) - 1.0).abs() < 1e-6);
}

#[test]
fn visibility_is_stored_once_per_resolved_node_and_overlaps_replace() {
    let mut state = CharaAutoRate::default();
    assert!(state.play_visibility(0, &[4, 9], 0.0, None, 0.0));
    assert_eq!(
        state
            .node_visibilities()
            .iter()
            .map(|row| (row.node, row.value))
            .collect::<Vec<_>>(),
        vec![(4, 0.0), (9, 0.0)]
    );
    assert!(state.play_visibility(0, &[9], 0.0, None, 1.0));
    assert_eq!(
        state
            .node_visibilities()
            .iter()
            .map(|row| (row.node, row.value))
            .collect::<Vec<_>>(),
        vec![(4, 0.0), (9, 1.0)]
    );
}
