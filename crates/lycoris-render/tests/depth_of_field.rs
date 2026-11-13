use lycoris_render::depth_of_field::{
    ClutBuilder, DofPlan, FRONT_RADIUS_CEILING, FocusOptics, MASK_SOURCE_SCALE, MAX_CLUT_INDEX,
    NEAR_REFERENCE_INDEX, Z_STAGE_HEIGHT_SCALE, Z_TEXTURE_FILTER, Z_TEXTURE_PSM, clut_shift,
    slide_table, z_probe_pixel,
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
    // The live focus, and the ladder's shift for it against a CLUT shift of 3.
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
        "{what}: {value} against the savestate's {expected}"
    );
}

/// The two front layers, which is where the blur actually lives: the outer
/// one runs at **half resolution** with a `5.39926`-pixel radius (size 64,
/// radius 2.69963), six times the behind layer's.
#[test]
fn the_front_layers_are_the_savestate_s_0x5b0_and_0x578() {
    let plan = fade_in_plan();
    let Some(inner) = plan.front_inner else {
        panic!("two front layers with a split cast an inner front layer");
    };
    let Some(outer) = plan.front_outer else {
        panic!("two front layers cast an outer front layer");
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
fn the_far_band_is_the_savestate_s_descending_knots() {
    let plan = fade_in_plan();
    let Some(behind) = plan.behind else {
        panic!("two behind layers cast a behind layer");
    };
    assert_eq!(behind.builder, ClutBuilder::Behind, "layer 0x540 +0x21 = 0");
    close(behind.knots[0], 151.8382, 5e-3, "layer 0x540 +0x04");
    close(behind.knots[1], 151.8382, 5e-3, "layer 0x540 +0x08");
    close(
        behind.knots[2],
        0.0,
        0.0,
        "layer 0x540 +0x0C = the behind reference index",
    );
    close(behind.knots[3], 0.0, 0.0, "layer 0x540 +0x10");
    close(behind.knots[4], 0.0, 0.0, "layer 0x540 +0x14");
    // `unscreen(0)` is the far plane, and the radius there is above the
    // filter's reference radius, which is not a ceiling.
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

#[test]
fn the_palette_reads_one_point_sample_of_the_frame_s_own_z() {
    assert_eq!(Z_TEXTURE_PSM, 0x31, "PSMZ24");
    assert_eq!(Z_TEXTURE_FILTER, 1, "MMAG = MMIN = NEAREST");
    assert_eq!(Z_STAGE_HEIGHT_SCALE, 2, "the Z stage height is doubled");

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
    // Every probe is inside the 576-pixel draw target, and the mapping is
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
            panic!("two behind layers cast a behind layer");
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
    close(low, high, 2.0 * 32768.0, "the behind layer's z test in z");
}
