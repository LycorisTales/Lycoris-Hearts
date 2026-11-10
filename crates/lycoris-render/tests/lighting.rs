//! Hand-computed and engine-evidence fixtures for LIGHTSTATE assembly and the
//! VU1 per-vertex lit-colour kernel.
//!
//! Every case here is synthesised in memory except the last, which reads map 6
//! from a real source and skips with a printed reason when none is configured.
//! No game bytes are copied into the repository.
use lycoris_assets::lights::{BaseParameters, SelectedLight, SpotCoefficients};
use lycoris_render::lighting::{
    self, LIGHT_ROWS, ManagerShading, ObjectShading, PREPARED_ALPHA_LIMIT, ShadingLight,
    VERTEX_COLOUR_MAXIMUM,
};
use std::io;

fn directional(colour: [f32; 3], cached_direction: [f32; 3]) -> ShadingLight {
    ShadingLight {
        colour,
        kind: 0,
        per_object_direction: false,
        cached_direction,
        world_position: [0.; 3],
    }
}

fn no_ambient() -> ManagerShading {
    ManagerShading {
        ambient: [0.; 4],
        hemisphere: None,
    }
}

fn row(index: usize, rate: f32) -> SelectedLight {
    SelectedLight {
        index,
        rate,
        shadow_weight: 0.,
    }
}

fn shading<'a>(
    lights: &'a [ShadingLight],
    rows: &'a [SelectedLight],
    manager: ManagerShading,
    base_colour: [f32; 4],
) -> ObjectShading<'a> {
    ObjectShading {
        lights,
        rows,
        manager,
        position: [0.; 3],
        base_colour,
        limit_alpha: false,
    }
}

/// One directional light at three known angles. Both the row negation and the
/// Lambert clamp are exact in `f32` for these operands, so the expected bytes
/// are written out rather than recomputed by the implementation's own formula.
#[test]
fn a_single_directional_light_lights_by_the_negated_cosine() -> io::Result<()> {
    // Cached +Y points down the world's +Y, so the shading row is (0,-1,0).
    let lights = [directional([1., 0.5, 0.25], [0., 1., 0.])];
    let rows = [row(0, 2.)];
    let state = lighting::assemble(&shading(&lights, &rows, no_ambient(), [1.; 4]))?;
    assert_eq!(state.rows, 1);
    assert_eq!(state.directions[0], [0., -1., 0.]);
    assert_eq!(state.colours[0], [2., 1., 0.5, 0.]);
    // Head on: dot((0,-1,0),(0,-1,0)) = 1.
    assert_eq!(state.intensities([0., -1., 0.])?, [1., 0., 0., 0.]);
    assert_eq!(state.lit_colour([0., -1., 0.])?, [2., 1., 0.5, 1.]);
    assert_eq!(
        state.shade_vertex([0., -1., 0.], [100, 100, 100, 100])?,
        [200, 100, 50, 100]
    );
    // A 0.8 cosine: 3-4-5 normal, exact in binary.
    assert_eq!(state.intensities([0.6, -0.8, 0.])?[0], 0.8);
    assert_eq!(
        state.shade_vertex([0.6, -0.8, 0.], [200, 200, 200, 200])?,
        // 200*1.6 = 320 -> 255, 200*0.8 = 160, 200*0.4 = 80, alpha 200*1 = 200.
        [255, 160, 80, 200]
    );
    // Facing away: MAXx against vf0.x floors the lane, so nothing is emitted.
    assert_eq!(state.intensities([0., 1., 0.])?, [0.; LIGHT_ROWS]);
    assert_eq!(
        state.shade_vertex([0., 1., 0.], [200, 200, 200, 200])?,
        [0, 0, 0, 200]
    );
    Ok(())
}

/// A positional light aims at the receiving object, and only when `+0x288` is
/// set. The stored row is the negation, i.e. the surface-to-light vector.
#[test]
fn a_positional_light_aims_at_the_receiving_object() -> io::Result<()> {
    let aiming = ShadingLight {
        colour: [1.; 3],
        kind: 1,
        per_object_direction: true,
        cached_direction: [0., 1., 0.],
        world_position: [0., 0., 0.],
    };
    let mut fixed = aiming;
    fixed.per_object_direction = false;
    let lights = [aiming, fixed];
    let rows = [row(0, 1.), row(1, 1.)];
    let mut object = shading(&lights, &rows, no_ambient(), [1.; 4]);
    object.position = [0., 0., 10.];
    let state = lighting::assemble(&object)?;
    assert_eq!(state.directions[0], [0., 0., -1.]);
    // A clear +0x288 keeps the cached direction even for a positional kind.
    assert_eq!(state.directions[1], [0., -1., 0.]);
    assert_eq!(state.intensities([0., 0., -1.])?[0], 1.);

    assert_eq!(aiming.direction([0., 0., 10.])?, [0., 0., 1.]);
    assert_eq!(fixed.direction([0., 0., 10.])?, [0., 1., 0.]);
    // A coincident object: the EE's rsqrt(0) is MAX and 0 * MAX is 0, so the
    // console lights it along a zero direction instead of stopping.
    assert_eq!(aiming.direction([0.; 3])?, [0.; 3]);
    Ok(())
}

/// Event 659/1 put an object exactly on a spot light: the console's 1/0 is
/// MAX, the cone factor comes out 0, and the picture carries on. Equal cone
/// angles and a zero attenuation denominator saturate the same way.
#[test]
fn spot_and_attenuation_saturate_like_the_ee_instead_of_refusing() -> io::Result<()> {
    let cache = BaseParameters {
        position: [0., 0., 0., 1.],
        direction: [0., 0., 1., 1.],
    };
    let cone = SpotCoefficients::from_angles(30., 60.)?;
    assert_eq!(cone.intensity(cache, [0.; 3])?, 0.);
    let hard_edge = SpotCoefficients::from_angles(40., 40.)?;
    assert_eq!(hard_edge.inverse_cosine_square_span, f32::MAX);
    assert_eq!(hard_edge.intensity(cache, [0., 0., 10.])?, 1.);
    let attenuation = lycoris_assets::lights::DistanceAttenuation {
        start: 0.,
        cutoff: 0.,
        kind: 1,
        enabled: true,
        cull: false,
    };
    let at_light = lycoris_assets::lights::AttenuationDistance::PositionalSquared(0.);
    assert_eq!(attenuation.factor(at_light)?, f32::MAX);
    Ok(())
}

/// The spot cone gate lives in row selection, not in the shading rows: a spot
/// outside its cone reaches `assemble` with a zero rate, so its colour column
/// is zero and the vertex keeps only the ambient.
#[test]
fn a_spot_outside_its_cone_contributes_no_colour() -> io::Result<()> {
    let cache = BaseParameters {
        position: [0., 0., 0., 1.],
        direction: [0., 0., 1., 1.],
    };
    let cone = SpotCoefficients::from_angles(30., 60.)?;
    let inside = cone.intensity(cache, [0., 0., 10.])?;
    let outside = cone.intensity(cache, [10., 0., 10.])?;
    // On the axis the coefficients saturate; at 45 degrees the 60-degree full
    // cone has already closed.
    assert_eq!(inside, 1.);
    assert_eq!(outside, 0.);
    let lights = [ShadingLight {
        colour: [1., 1., 1.],
        kind: 2,
        per_object_direction: false,
        cached_direction: [0., 0., 1.],
        world_position: [0., 0., 0.],
    }];
    let manager = ManagerShading {
        ambient: [0.25, 0.25, 0.25, 1.],
        hemisphere: None,
    };
    let lit = lighting::assemble(&shading(&lights, &[row(0, inside)], manager, [1.; 4]))?;
    let dark = lighting::assemble(&shading(&lights, &[row(0, outside)], manager, [1.; 4]))?;
    assert_eq!(lit.colours[0], [1., 1., 1., 0.]);
    assert_eq!(dark.colours[0], [0., 0., 0., 0.]);
    // The row is stored as the negated cached direction, so a normal pointing
    // back along -Z is fully lit.
    assert_eq!(lit.lit_colour([0., 0., -1.])?, [1.25, 1.25, 1.25, 1.]);
    assert_eq!(dark.lit_colour([0., 0., -1.])?, [0.25, 0.25, 0.25, 1.]);
    assert_eq!(
        lit.shade_vertex([0., 0., -1.], [128; 4])?,
        [160, 160, 160, 128]
    );
    assert_eq!(
        dark.shade_vertex([0., 0., -1.], [128; 4])?,
        [32, 32, 32, 128]
    );
    Ok(())
}

/// `MINI` against 255 then `MAXx` against zero then `FTOI0`, on the stored byte
/// scale where 128 is 1.0 and 255 is the intentional over-bright maximum.
#[test]
fn the_vertex_clamp_saturates_at_the_stored_byte_maximum() -> io::Result<()> {
    assert_eq!(VERTEX_COLOUR_MAXIMUM, 255.);
    let bright = lighting::assemble(&shading(&[], &[], no_ambient(), [3., 1., 0.5, 1.]))?;
    // 128 is 1.0: an unchanged rate reproduces the archive's byte exactly.
    assert_eq!(bright.shade_vertex_unlit([128; 4])?[1], 128);
    assert_eq!(bright.shade_vertex_unlit([255; 4])?[1], 255);
    // 200*3 = 600 saturates; 200*0.5 = 100 does not.
    assert_eq!(bright.shade_vertex_unlit([200; 4])?, [255, 200, 100, 200]);
    // Truncation, not rounding: 201*0.5 = 100.5.
    assert_eq!(bright.shade_vertex_unlit([201; 4])?[2], 100);
    // A negative rate floors at zero rather than wrapping.
    let negative = lighting::assemble(&shading(&[], &[], no_ambient(), [-1.; 4]))?;
    assert_eq!(negative.shade_vertex_unlit([200; 4])?, [0; 4]);
    // The lit path clamps identically, including a saturating ambient.
    let manager = ManagerShading {
        ambient: [4., 4., 4., 1.],
        hemisphere: None,
    };
    let saturated = lighting::assemble(&shading(&[], &[], manager, [1.; 4]))?;
    assert_eq!(
        saturated.shade_vertex([0., -1., 0.], [200; 4])?,
        [255, 255, 255, 200]
    );
    Ok(())
}

/// The prepared-alpha limit is applied last, so it reaches quadword 13 but not
/// the ambient or the colour rows that were already formed.
#[test]
fn the_prepared_alpha_limit_applies_after_every_product() -> io::Result<()> {
    let manager = ManagerShading {
        ambient: [1.; 4],
        hemisphere: None,
    };
    let lights = [directional([1.; 3], [0., 1., 0.])];
    let rows = [row(0, 1.)];
    let mut object = shading(&lights, &rows, manager, [1.; 4]);
    object.limit_alpha = true;
    let state = lighting::assemble(&object)?;
    assert_eq!(state.base_colour[3], PREPARED_ALPHA_LIMIT);
    assert_eq!(PREPARED_ALPHA_LIMIT.to_bits(), 0x3f7e_353f);
    // The ambient kept the unlimited 1.0, and so did the colour scale.
    assert_eq!(state.ambient, [1.; 4]);
    assert_eq!(state.colours[0], [1., 1., 1., 0.]);
    // Alpha comes from quadword 13, so it is the limited value.
    assert_eq!(state.lit_colour([0., -1., 0.])?[3], PREPARED_ALPHA_LIMIT);
    assert_eq!(state.shade_vertex([0., -1., 0.], [255; 4])?[3], 253);
    // A value already under the limit is left alone.
    object.base_colour = [1., 1., 1., 0.5];
    assert_eq!(lighting::assemble(&object)?.base_colour[3], 0.5);
    object.limit_alpha = false;
    object.base_colour = [1.; 4];
    assert_eq!(lighting::assemble(&object)?.base_colour[3], 1.);
    Ok(())
}

// ------------------------------------------------ the live per-light rate

#[test]
fn the_prefix_table_selects_the_clock_and_only_wld_takes_the_day_frame() {
    use lycoris_render::lighting::{
        DAY_FRAME_NAME_PREFIX, DAY_FRAME_SLOTS, HALTED_NAME_PREFIXES, LightAnimationClock,
    };

    assert_eq!(
        HALTED_NAME_PREFIXES,
        [
            "WLD_",
            "EVA_",
            "RailCam",
            "AnimCam",
            "BttlCam",
            "FocusDepth",
            "LFlareStr",
            "LGlareStr",
        ]
    );
    assert_eq!(HALTED_NAME_PREFIXES[0], DAY_FRAME_NAME_PREFIX);
    assert_eq!(DAY_FRAME_SLOTS, 32);
    for name in ["WLD_TL01", "WLD_SUN02", "WLD_SL01", "WLD_"] {
        assert_eq!(
            LightAnimationClock::for_name(name),
            LightAnimationClock::DayFrame,
            "{name} is registered by the 0x00289E70 handler"
        );
    }

    for name in [
        "spot_stove01",
        "Omni_c01",
        "spot_light01",
        "EVA_kabe01",
        "RailCam01",
        "wld_lower",
    ] {
        assert_eq!(
            LightAnimationClock::for_name(name),
            LightAnimationClock::MapAnimation,
            "{name} is not a WLD_ node"
        );
    }
}
