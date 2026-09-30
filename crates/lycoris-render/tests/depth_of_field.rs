use lycoris_render::depth_of_field::{
    BEHIND_MASK_GAIN, BEHIND_MASK_RADIUS, ClutBuilder, DATE_SATURATION, DofPlan,
    FRONT_OUTER_MASK_GAIN, FRONT_OUTER_MASK_RADIUS, FRONT_RADIUS_CEILING, FocusOptics,
    LAYER_MODE_BEHIND, LAYER_MODE_FRONT, MASK_SCALE, MASK_SOURCE_MODE, MASK_SOURCE_SCALE,
    MAX_CLUT_INDEX, MAX_SLIDE_RECORDS, NEAR_REFERENCE_INDEX, Z_STAGE_HEIGHT_SCALE,
    Z_TEXTURE_FILTER, Z_TEXTURE_PSM, clut_shift, clut_weight, console_z_probe, gaussian_weights,
    mask_weight, palette_z_probe_row, slide_table, z_probe_pixel,
};

const SCREEN_OFFSET: f32 = -36.015_568;

const SCREEN_SCALE: f32 = 603_981_060.0;

fn unscreen(z: f32) -> f32 {
    SCREEN_SCALE / (z - SCREEN_OFFSET)
}

fn fade_in_optics() -> FocusOptics {
    FocusOptics::new(614.4, 576.0, 576.0, 0.720_001, 485.472_47)
}

fn fade_in_plan() -> DofPlan {
    let optics = fade_in_optics();
    // `filter+0x4B0` live, and the ladder's shift for it against `+0x5FC = 3`.
    let focus_scaled = 18.983_06;
    DofPlan::new(
        &optics,
        unscreen,
        2,
        2,
        clut_shift(focus_scaled, 3),
        focus_scaled,
    )
}

fn close(value: f32, expected: f32, tolerance: f32, what: &str) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{what}: {value} against the console's {expected}"
    );
}

#[test]
fn the_two_sides_index_the_clut_at_different_z_scales() {
    let plan = fade_in_plan();
    close(plan.behind_step, 8192.0, 0.0, "+0x6D8");
    close(plan.front_step, 65536.0, 0.0, "+0x6D4");
    close(plan.focus_index, 151.864_5, 1e-2, "+0x6DC");
}

#[test]
fn the_behind_layer_is_the_savestate_s_0x540() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("filter+0x4C8 = 2 casts a behind layer");
    };
    close(behind.radius, 0.672_245_6, 1e-4, "layer 0x540 argument");
    assert_eq!(behind.blur.scale, 128, "layer 0x540 +0x18");
    close(behind.blur.radius, 0.936_12, 1e-4, "layer 0x540 +0x24");
    assert_eq!(behind.blur.alpha, 72, "layer 0x540 +0x1F");
}

/// The two front layers, which is where the console's blur actually lives:
/// the outer one runs at **half resolution** with a `5.39926`-pixel radius
/// (`+0x18 = 64`, `+0x24 = 2.69963`), six times the behind layer's.
#[test]
fn the_front_layers_are_the_savestate_s_0x5b0_and_0x578() {
    let plan = fade_in_plan();
    let Some(inner) = plan.front_inner else {
        panic!("filter+0x4CC = 2 with a split casts an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("filter+0x4CC = 2 casts an outer front layer");
    };
    close(plan.near_radius, 5.399_26, 5e-3, "f25");
    close(plan.far_knot, NEAR_REFERENCE_INDEX, 0.0, "f26");
    close(plan.front_ceiling, FRONT_RADIUS_CEILING, 0.0, "+0x4BC");

    close(inner.knots[0], 18.9859, 1e-3, "layer 0x5B0 +0x04");
    close(inner.knots[1], 18.9859, 1e-3, "layer 0x5B0 +0x08");
    close(inner.knots[2], 51.7394, 1e-2, "layer 0x5B0 +0x0C");
    close(inner.knots[3], 51.7394, 1e-2, "layer 0x5B0 +0x10");
    close(inner.knots[4], 150.0, 0.0, "layer 0x5B0 +0x14");
    close(inner.radius, 1.295_02, 1e-2, "layer 0x5B0 argument");
    assert_eq!(inner.blur.scale, 128, "layer 0x5B0 +0x18");
    close(inner.blur.radius, 1.295_02, 1e-2, "layer 0x5B0 +0x24");
    assert_eq!(inner.blur.alpha, 128, "layer 0x5B0 +0x1F");

    close(outer.knots[0], 51.7394, 1e-2, "layer 0x578 +0x04");
    close(outer.knots[2], 150.0, 0.0, "layer 0x578 +0x0C");
    close(outer.knots[3], MAX_CLUT_INDEX, 0.0, "layer 0x578 +0x10");
    close(outer.knots[4], MAX_CLUT_INDEX, 0.0, "layer 0x578 +0x14");
    close(outer.radius, 5.399_26, 5e-3, "layer 0x578 argument");
    assert_eq!(outer.blur.scale, 64, "layer 0x578 +0x18");
    close(outer.blur.radius, 2.699_63, 5e-3, "layer 0x578 +0x24");
    assert_eq!(outer.blur.alpha, 128, "layer 0x578 +0x1F");
}

#[test]
fn the_near_side_carries_the_frame_s_blur_not_the_far_side() {
    let plan = fade_in_plan();
    let behind = plan.behind.map_or(0.0, |layer| layer.radius);
    close(
        plan.peak_radius(),
        5.399_26,
        5e-3,
        "the frame's peak radius",
    );
    assert!(
        plan.peak_radius() > behind * 5.0,
        "the near side is {} against the far side's {behind}",
        plan.peak_radius()
    );
}

#[test]
fn the_front_ceiling_follows_the_layer_count() {
    let optics = fade_in_optics();
    let focus_scaled = 18.983_06;
    let shift = clut_shift(focus_scaled, 3);
    let one = DofPlan::new(&optics, unscreen, 2, 1, shift, focus_scaled);
    close(
        one.front_ceiling,
        FRONT_RADIUS_CEILING / 2.0,
        0.0,
        "+0x4BC/2",
    );
    assert!(one.front_inner.is_none(), "one front layer is not split");
    assert!(one.front_outer.is_some());

    let none = DofPlan::new(&optics, unscreen, 2, 0, shift, focus_scaled);
    assert!(none.front_inner.is_none() && none.front_outer.is_none());
    assert!(none.behind.is_some(), "+0x3E1 clear leaves the far side on");
}

#[test]
fn the_far_band_is_the_savestate_s_descending_knots() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("filter+0x4C8 = 2 casts a behind layer");
    };
    assert_eq!(behind.builder, ClutBuilder::Behind, "layer 0x540 +0x21 = 0");
    close(behind.knots[0], 151.8382, 5e-3, "layer 0x540 +0x04");
    close(behind.knots[1], 151.8382, 5e-3, "layer 0x540 +0x08");
    close(
        behind.knots[2],
        0.0,
        0.0,
        "layer 0x540 +0x0C = filter+0x4C0",
    );
    close(behind.knots[3], 0.0, 0.0, "layer 0x540 +0x10");
    close(behind.knots[4], 0.0, 0.0, "layer 0x540 +0x14");
    // `unscreen(0)` is the far plane, and the radius there is above
    // `filter+0x4B4` — the reference radius is not a ceiling.
    close(
        behind.knot_radius,
        fade_in_optics().blur_radius(unscreen(0.0)),
        1e-6,
        "the far band's divisor",
    );
    assert!(
        behind.knot_radius > behind.radius,
        "r(far plane) {} against +0x4B4 {}",
        behind.knot_radius,
        behind.radius
    );
}

#[test]
fn only_the_behind_layer_composites_through_a_z_test() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("a behind layer");
    };
    let Some(inner) = plan.front_inner else {
        panic!("an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("an outer front layer");
    };
    assert_eq!(behind.mode, LAYER_MODE_BEHIND);
    assert_eq!(inner.mode, LAYER_MODE_FRONT);
    assert_eq!(outer.mode, LAYER_MODE_FRONT);
    assert_eq!(inner.z_test, None, "2 & 3 != 1 leaves TEST_1 = 0");
    assert_eq!(outer.z_test, None);
    let Some(z) = behind.z_test else {
        panic!("1 & 3 == 1 arms the Z test");
    };
    // `(int)151.8382 + 1 = 152` steps of `filter+0x6D8 = 8192`.
    close(z, 152.0 * 8192.0, 0.0, "layer 0x540 +0x34");
}

#[test]
fn the_far_clut_ramps_and_gates_below_nineteen() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("a behind layer");
    };
    // `G = trunc(0.5 + 128 r / r(far))`, so the gate opens at
    // `r = 18.5 r(far) / 128`.
    let opens = 18.5 * behind.knot_radius / 128.0;
    close(
        clut_weight(&behind, 100.0, opens * 0.5),
        0.0,
        0.0,
        "half the gate radius is gated off",
    );
    assert!(
        clut_weight(&behind, 100.0, opens * 1.01) > 0.0,
        "past the gate the far side contributes"
    );
    // Index 0 is the far plane: `k3 == k4` there, so `G` is the flat 128 and
    // the weight is `layer+0x1F` alone.
    close(
        clut_weight(&behind, 0.0, behind.knot_radius),
        72.0 / 128.0,
        1e-6,
        "the far plane's own weight",
    );
    // Outside the descending band — an index past the upper knot, i.e. nearer
    // than the focus — nothing is drawn.
    close(
        clut_weight(&behind, 200.0, behind.knot_radius),
        0.0,
        0.0,
        "past +0x04 the band is closed",
    );
}

#[test]
fn the_front_alpha_threshold_is_the_band_s_own_foot() {
    let plan = fade_in_plan();
    let Some(inner) = plan.front_inner else {
        panic!("an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("an outer front layer");
    };
    assert_eq!(inner.builder, ClutBuilder::Front, "layer 0x5B0 +0x21 = 1");
    assert_eq!(inner.alpha_threshold, 0, "layer 0x5B0 a2");
    assert_eq!(outer.alpha_threshold, 31, "layer 0x578 a2");
    close(outer.foot_ratio, 128.0 * 1.295_02 / 5.399_26, 0.2, "f7");
    // The threshold never gates off the band's own opaque core: `a2` is at
    // most the foot's own `G`, and the flat segment writes 128.
    assert!(outer.alpha_threshold < 128);
    assert!(clut_weight(&outer, 200.0, 5.0) > 0.99);
    // The foot itself is gated off: at the `+0x08` knot `G` is exactly `a2`
    // and the test is strict (`slt at, a2, s0`).
    close(
        clut_weight(&outer, outer.knots[1], 1.295_02),
        0.0,
        0.0,
        "the band's foot",
    );
}

/// The outer front layer normalises by the radius at its `+0x0C` knot, which
/// is `f25`, so a pixel only reaches full weight at the frame's own widest
/// near radius.
#[test]
fn the_front_layers_normalise_by_their_own_radius() {
    let plan = fade_in_plan();
    let Some(inner) = plan.front_inner else {
        panic!("an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("an outer front layer");
    };
    close(inner.knot_radius, inner.radius, 1e-4, "layer 0x5B0 divisor");
    close(outer.knot_radius, outer.radius, 1e-4, "layer 0x578 divisor");
    close(outer.knot_radius, 5.399_26, 5e-3, "f25");
}

#[test]
fn the_clut_weight_walks_the_layer_s_band() {
    let plan = fade_in_plan();
    let Some(outer) = plan.front_outer else {
        panic!("the outer front layer exists");
    };
    assert!(
        clut_weight(&outer, 20.0, 5.0) == 0.0,
        "an index before +0x04 is outside the band"
    );
    assert!(
        clut_weight(&outer, 200.0, 5.0) > 0.99,
        "the flat segment between +0x0C and +0x10 is opaque"
    );

    let at_knot = clut_weight(&outer, 52.0, outer.knot_radius);
    assert!(
        (at_knot - 1.0).abs() < 1e-2,
        "the band's first knot is full weight, not {at_knot}"
    );
    let half = clut_weight(&outer, 52.0, outer.knot_radius / 2.0);
    assert!(
        (half - 0.5).abs() < 1e-2,
        "half the knot radius is half weight, not {half}"
    );
}

/// The mask chain's three per-layer fields, against the live filter.
/// `6 - Fade in`'s savestate reads `+0x1A / +0x1D / +0x28` as
/// `64 / 200 / 2.3` on the behind slot `0x540`, `64 / 163 / 3.9` on the inner
/// front slot `0x5B0` and `64 / 182 / 5.2` on the outer `0x578`; `5 - Mid
/// Scene`, whose split is zero, reads `64 / 128 / 2.6` on `0x5B0`.
#[test]
fn the_mask_targets_match_the_savestate() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("a behind layer");
    };
    let Some(inner) = plan.front_inner else {
        panic!("an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("an outer front layer");
    };
    for (name, layer) in [("0x540", &behind), ("0x5B0", &inner), ("0x578", &outer)] {
        assert_eq!(layer.mask_scale, MASK_SCALE, "layer {name} +0x1A");
    }
    assert_eq!(behind.mask_gain, BEHIND_MASK_GAIN, "layer 0x540 +0x1D");
    close(
        behind.mask_radius,
        BEHIND_MASK_RADIUS,
        0.0,
        "layer 0x540 +0x28",
    );

    assert_eq!(inner.mask_gain, 163, "layer 0x5B0 +0x1D");
    close(inner.mask_radius, 3.9, 1e-5, "layer 0x5B0 +0x28");
    assert_eq!(outer.mask_gain, FRONT_OUTER_MASK_GAIN, "layer 0x578 +0x1D");
    close(
        outer.mask_radius,
        FRONT_OUTER_MASK_RADIUS,
        0.0,
        "layer 0x578 +0x28",
    );

    let mid = FocusOptics::new(614.4, 576.0, 576.0, 4.0, 485.472_47);
    let flat = DofPlan::new(&mid, unscreen, 2, 2, clut_shift(18.983_06, 3), 18.983_06);
    let Some(single) = flat.front_outer else {
        panic!("an unsplit front layer");
    };
    assert!(flat.front_inner.is_none(), "f7 == 0 casts one front layer");
    assert_eq!(single.mask_gain, 128, "layer 0x5B0 +0x1D with no split");
    close(
        single.mask_radius,
        2.6,
        1e-5,
        "layer 0x5B0 +0x28 with no split",
    );
}

#[test]
fn the_mask_chain_gains_and_saturates_the_g_lane() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("a behind layer");
    };
    // `layer+0x1D = 200` is a gain of 2 * 200/128 = 3.125, so the far band
    // saturates at `G = 128 / 3.125 = 40.96`.
    let gain = 2.0 * f32::from(BEHIND_MASK_GAIN) / DATE_SATURATION;
    close(mask_weight(&behind, 0.0), 0.0, 0.0, "an empty mask");
    close(
        mask_weight(&behind, DATE_SATURATION / gain * 1.01),
        72.0 / 128.0,
        1e-6,
        "past the saturation the weight is layer+0x1F alone",
    );
    close(
        mask_weight(&behind, DATE_SATURATION / gain * 0.5),
        0.5 * 72.0 / 128.0,
        1e-3,
        "half the saturating G is half the weight",
    );
    // The console's own opaque core, G = 128, saturates well past the DATE.
    close(
        mask_weight(&behind, 128.0),
        72.0 / 128.0,
        1e-6,
        "the band's opaque core",
    );
    // The palette's `g < 19` alpha gate does **not** reach the composite: a
    // `G` the old hard gate zeroed still contributes here.
    assert!(
        clut_weight(&behind, 100.0, 18.5 * behind.knot_radius / 128.0 * 0.5) == 0.0
            && mask_weight(&behind, 18.0) > 0.0,
        "the alpha lane gates the taps, not the composite"
    );
}

#[test]
fn a_camera_with_no_layers_casts_nothing() {
    let optics = fade_in_optics();
    let plan = DofPlan::new(&optics, unscreen, 0, 0, 3, 18.983_06);
    assert!(plan.behind.is_none());
    assert!(plan.front_inner.is_none() && plan.front_outer.is_none());
    assert!(plan.peak_radius() == 0.0);
}

#[test]
fn the_slide_table_is_the_console_s_sequential_over() {
    for radius in [1.29502_f32, 2.699_63, 2.3, 2.6, 5.2] {
        let table = slide_table(radius);
        assert!(
            table.len().is_multiple_of(2) && table.len() <= MAX_SLIDE_RECORDS,
            "an even record count at r {radius}: {}",
            table.len()
        );
        // Every offset is at least one buffer pixel out and the table is
        // mirrored in pairs.
        for record in &table {
            assert!(
                record.offset.abs() >= 1.0,
                "r {radius}: a record at {}",
                record.offset
            );
            assert!(
                (0.0..=1.0).contains(&record.alpha),
                "r {radius}: alpha {}",
                record.alpha
            );
        }
        // The sequential `over` in the console's own order gives each record
        // its own weight and leaves the centre's to the base copy.
        let mut weights = vec![0.0f32; table.len()];
        let mut base = 1.0f32;
        for (index, record) in table.iter().enumerate() {
            for weight in &mut weights {
                *weight *= 1.0 - record.alpha;
            }
            base *= 1.0 - record.alpha;
            weights[index] += record.alpha;
        }
        let total = base + weights.iter().sum::<f32>();
        close(total, 1.0, 1e-4, "the chain is a partition of unity");
        let centre = gaussian_weights(radius)[0];
        close(base, centre, 2e-2, "the base copy carries w[0]");
    }
}

#[test]
fn the_behind_layer_s_gaussian_packs_the_two_original_records() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("a behind layer");
    };
    close(behind.blur.radius, 0.936_12, 1e-3, "layer 0x540 +0x24");
    let table = slide_table(behind.blur.radius);
    assert_eq!(table.len(), 2);
    assert_eq!((table[0].alpha * 128.0, table[0].offset), (17.0, -1.0));
    assert_eq!((table[1].alpha * 128.0, table[1].offset), (15.0, 1.0));
    // The two front layers do get records.
    let Some(outer) = plan.front_outer else {
        panic!("an outer front layer");
    };
    assert_eq!(slide_table(outer.blur.radius).len(), 4, "layer 0x578 +0x24");
}

/// Blur output offsets use signed sixteenths and integer division.
#[test]
fn packed_kernel_records_use_integer_offsets_and_omit_zero_tail_pairs() {
    let expected = [(3.0, -3.0), (3.0, 3.0), (58.0, -1.1875), (40.0, 1.1875)];
    let table = slide_table(2.0);
    assert_eq!(table.len(), expected.len());
    for (record, (alpha, offset)) in table.iter().zip(expected) {
        close(record.alpha * 128.0, alpha, 0.0, "packed alpha");
        close(record.offset, offset, 0.0, "packed offset");
    }
    let mask = slide_table(2.3);
    assert_eq!(mask.len(), 4);
    close(
        mask[3].offset,
        1.25,
        0.0,
        "mask centroid truncated to sixteenths",
    );

    let wider = slide_table(6.0);
    assert_eq!(wider.len(), 8);
    assert!(wider.iter().all(|record| record.alpha > 0.0));
    for record in wider {
        close(
            record.offset * 16.0,
            (record.offset * 16.0).trunc(),
            0.0,
            "integer UV",
        );
    }
}

fn optical_plan(scale: f32, aperture: f32, focus: f32, far: f32, front: u32) -> DofPlan {
    let near = scale / 16.0;
    let b = 15_728_639.0 / (1.0 / near - 1.0 / far);
    let a = -b / far;
    let focus_scaled = (a + b / focus) / 65536.0;
    let optics = FocusOptics::new(scale, 576.0, 576.0, aperture, focus);
    DofPlan::new(
        &optics,
        |z| b / (z - a),
        2,
        front,
        clut_shift(focus_scaled, 3),
        focus_scaled,
    )
}

#[test]
fn saturated_front_stops_at_the_first_integer_crossing() {
    for (scale, count, expected) in [(921.6, 2, 149.0), (1843.2, 2, 97.0), (921.6, 1, 84.0)] {
        let plan = optical_plan(scale, 0.5, 1000.0, 16_770_000.0, count);
        close(plan.far_knot, expected, 0.0, "first saturation knot");
        let Some(outer) = plan.front_outer else {
            panic!("front layer")
        };
        close(
            outer.radius,
            if count == 1 { 6.0 } else { 12.0 },
            0.0,
            "clipped layer radius",
        );
        assert!(
            outer.knot_radius > outer.radius,
            "direct floating-knot radius is not the clipped table value"
        );
    }
}

/// The one-layer denominator is f24=6 at0x001DF408, not filter+0x4BC=12.
#[test]
fn single_front_mask_uses_the_halved_ceiling() {
    let plan = optical_plan(921.6, 0.5, 1000.0, 16_770_000.0, 1);
    assert!(plan.front_inner.is_none());
    let Some(outer) = plan.front_outer else {
        panic!("single front layer")
    };
    close(outer.mask_radius, 3.9, 1e-5, "2.6*(1+0.5*6/6)");
}

#[test]
fn behind_reference_is_bounded_and_must_lie_beyond_focus() {
    let narrow = optical_plan(921.6, 44.0, 1000.0, 16_770_000.0, 2);
    assert!(
        narrow.behind.is_none(),
        "reference208.523636 lies in front of focus1000"
    );
    assert!(
        narrow.front_outer.is_some(),
        "front activation is independent"
    );
    let bounded = optical_plan(921.6, 0.5, 500.0, 1000.0, 2);
    let Some(behind) = bounded.behind else {
        panic!("bounded behind layer")
    };
    close(
        behind.radius,
        1.166_401_1,
        1e-4,
        "radius at U(1), below1000",
    );
}

#[test]
fn over_twenty_five_solves_the_behind_reference_knot() {
    let plan = optical_plan(1843.2, 0.5, 150.0, 16_770_000.0, 2);
    close(
        plan.behind_reference_index,
        47.586_704,
        1e-2,
        "behind25 knot",
    );
    let Some(behind) = plan.behind else {
        panic!("strong behind layer")
    };
    close(behind.radius, 25.0, 1e-3, "recomputed radius");
    close(behind.knots[2], 47.586_704, 1e-2, "far band knee");
    close(
        behind.blur.radius,
        17.773_438,
        1e-3,
        "flag1 keeps91-pixel layer",
    );
}

#[test]
fn the_mask_is_looked_up_on_the_back_frame_s_grid() {
    assert_eq!(MASK_SOURCE_MODE, 4);
    const { assert!(MASK_SOURCE_MODE >= 3, "no slot halves the lookup width") };
    assert_eq!(MASK_SOURCE_SCALE, 128);
    assert_eq!(MASK_SOURCE_SCALE / MASK_SCALE, 2, "the rescale's own ratio");
    let plan = fade_in_plan();
    for layer in [plan.behind, plan.front_inner, plan.front_outer]
        .into_iter()
        .flatten()
    {
        assert_eq!(layer.mask_scale, MASK_SCALE, "layer+0x1A");
    }
}

#[test]
fn the_palette_reads_one_point_sample_of_the_frame_s_own_z() {
    assert_eq!(Z_TEXTURE_PSM, 0x31, "PSMZ24");
    assert_eq!(Z_TEXTURE_FILTER, 1, "MMAG = MMIN = NEAREST");
    assert_eq!(Z_STAGE_HEIGHT_SCALE, 2, "2 * filter+0x6C0 at 0x001DB774");

    for index in 0..u32::from(MASK_SOURCE_SCALE) {
        let expected = if index == 99 {
            448.0
        } else {
            ((f64::from(index) + 0.5) * 4.5).floor()
        };
        assert_eq!(
            f64::from(z_probe_pixel(index, 128, 576)),
            expected,
            "texel {index}"
        );
    }
    assert_eq!(z_probe_pixel(0, 128, 576), 2);
    assert_eq!(z_probe_pixel(99, 128, 576), 448);
    assert_eq!(z_probe_pixel(127, 128, 576), 573);
    // An integral four-to-one scale has no truncated strip widths.
    assert_eq!(z_probe_pixel(99, 128, 512), 398);
    assert_eq!(z_probe_pixel(99, 64, 576), 571, "out-of-grid index clamps");
    // Every probe is inside the console's own draw target, and the mapping is
    // strictly increasing — no texel reads a pixel behind its neighbour's.
    let probes: Vec<u32> = (0..128).map(|i| z_probe_pixel(i, 128, 576)).collect();
    assert!(probes.iter().all(|pixel| *pixel < 576));
    assert!(probes.windows(2).all(|pair| pair[0] < pair[1]));
    // A degenerate grid answers 0 rather than dividing by zero.
    assert_eq!(z_probe_pixel(5, 0, 576), 0);
    assert_eq!(z_probe_pixel(5, 128, 0), 0);
    assert_eq!(z_probe_pixel(5, 128, 575), 0, "incomplete GS source strip");
}

#[test]
fn the_palette_probe_preserves_the_doubled_stage_vertical_phase() {
    for (row, expected) in [(0, 1), (1, 5), (4, 19), (8, 38), (16, 75), (88, 412)] {
        assert_eq!(palette_z_probe_row(row, 89, 416), expected, "row {row}");
    }
    assert_eq!(
        palette_z_probe_row(88, 89, 832),
        824,
        "height scales independently"
    );
    assert_eq!(palette_z_probe_row(100, 89, 416), 412);
    assert_eq!(palette_z_probe_row(5, 0, 416), 0);
    assert_eq!(palette_z_probe_row(5, 89, 0), 0);
}

/// This minimum is a conservative port policy, not the GS GEQUAL rule across
/// different sample positions. The one-finite-sample case is its identity case.
#[test]
fn several_probes_of_one_console_pixel_keep_the_front_most() {
    close(
        console_z_probe([485.472_47]),
        485.472_47,
        1e-4,
        "one probe is itself",
    );
    close(
        console_z_probe([1200.0, 203.69, 16_770_000.0, 640.0]),
        203.69,
        1e-3,
        "conservative coverage keeps the nearest",
    );
    // A probe the projection could not invert must not win.
    close(
        console_z_probe([f32::NAN, 268.89, f32::INFINITY]),
        268.89,
        1e-3,
        "only finite probes compete",
    );
}

#[test]
fn the_shift_ladder_rung_reparameterises_the_far_band_without_moving_it() {
    let below = 63.999;
    let above = 64.001;
    assert_eq!(clut_shift(below, 3), 2);
    assert_eq!(clut_shift(above, 3), 1);

    for (focus, shift) in [(below, 2u32), (above, 1u32)] {
        let index = focus * f32::from(u8::try_from(1u32 << shift).unwrap_or(1));
        assert!(
            index <= MAX_CLUT_INDEX + 1.0,
            "+0x6DC {index} at +0x4B0 {focus}"
        );
        assert!(index > (MAX_CLUT_INDEX + 1.0) / 4.0, "+0x6DC {index}");
    }
    let optics = fade_in_optics();
    let mut coverage = Vec::new();
    for focus in [below, above] {
        let plan = DofPlan::new(&optics, unscreen, 2, 2, clut_shift(focus, 3), focus);
        let Some(behind) = plan.behind else {
            panic!("filter+0x4C8 = 2 casts a behind layer");
        };
        coverage.push((
            plan.behind_step,
            behind.knots.map(|knot| knot * plan.behind_step),
            behind.z_test,
        ));
    }
    close(coverage[0].0, 16384.0, 0.0, "+0x6D8 below the rung");
    close(coverage[1].0, 32768.0, 0.0, "+0x6D8 above the rung");
    for (index, (low, high)) in coverage[0].1.iter().zip(coverage[1].1).enumerate() {
        close(
            *low,
            high,
            2.0 * 32768.0,
            &format!("the far band's knot {index} in z"),
        );
    }
    let (Some(low), Some(high)) = (coverage[0].2, coverage[1].2) else {
        panic!("the behind layer composites through a z test");
    };
    close(low, high, 2.0 * 32768.0, "layer+0x34 in z");
}
