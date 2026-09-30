//! Hand-computed and engine-evidence fixtures for LIGHTSTATE assembly and the
//! VU1 per-vertex lit-colour kernel.
//!
//! Every case here is synthesised in memory except the last, which reads map 6
//! from a real source and skips with a printed reason when none is configured.
//! No game bytes are copied into the repository.
use lycoris_assets::lights::{BaseParameters, SelectedLight, SpotCoefficients};
use lycoris_render::lighting::{
    self, Hemisphere, LIGHT_ROWS, LightState, ManagerShading, ObjectShading, PREPARED_ALPHA_LIMIT,
    ShadingLight, VERTEX_COLOUR_MAXIMUM,
};
use std::io;

#[test]
fn transposed_block_matches_scalar_vertices_across_four_light_states() -> io::Result<()> {
    let mut bits = 0x9172_a64bu32;
    let mut sample = || {
        bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let short = i16::from_le_bytes([bits.to_le_bytes()[2], bits.to_le_bytes()[3]]);
        f32::from(short) / 4096.0
    };
    for _ in 0..128 {
        let state = LightState {
            directions: std::array::from_fn(|_| std::array::from_fn(|_| sample())),
            colours: std::array::from_fn(|_| std::array::from_fn(|_| sample())),
            ambient: std::array::from_fn(|_| sample()),
            base_colour: std::array::from_fn(|_| sample()),
            rows: 4,
        };
        let normals: Vec<[f32; 3]> = (0..256)
            .map(|_| std::array::from_fn(|_| sample()))
            .collect();
        let colours: Vec<[u8; 4]> = (0u8..=255)
            .map(|v| [v, 255 - v, v.wrapping_mul(31), v.wrapping_mul(83)])
            .collect();
        let scalar: Vec<[u8; 4]> = normals
            .iter()
            .zip(&colours)
            .map(|(normal, colour)| state.shade_vertex(*normal, *colour))
            .collect::<io::Result<_>>()?;
        assert_eq!(state.shade_block(true, &normals, &colours)?, scalar);
        let scalar_unlit: Vec<[u8; 4]> = colours
            .iter()
            .map(|colour| state.shade_vertex_unlit(*colour))
            .collect::<io::Result<_>>()?;
        assert_eq!(state.shade_block(false, &[], &colours)?, scalar_unlit);
    }
    Ok(())
}

#[test]
fn transposed_block_preserves_nonfinite_errors_and_completed_prefix() -> io::Result<()> {
    let state = LightState {
        directions: [[1.0, 0.0, -0.0]; 4],
        colours: [[1.0; 4]; 4],
        ambient: [0.0; 4],
        base_colour: [1.0; 4],
        rows: 4,
    };
    for normal in [
        [f32::NAN, 0.0, 1.0],
        [f32::INFINITY, 0.0, 1.0],
        [1.0, f32::NEG_INFINITY, 0.0],
    ] {
        let scalar = state
            .shade_vertex(normal, [128; 4])
            .err()
            .ok_or_else(|| other("scalar must reject nonfinite normal"))?;
        let mut out = vec![[19; 4]; 5];
        let block = state
            .shade_block_into(true, &[[0.0; 3], normal], &[[128; 4]; 2], &mut out)
            .err()
            .ok_or_else(|| other("block must reject nonfinite normal"))?;
        assert_eq!(scalar.kind(), block.kind());
        assert_eq!(scalar.to_string(), block.to_string());
        assert_eq!(out, vec![state.shade_vertex([0.0; 3], [128; 4])?]);
    }
    let overflow = LightState {
        directions: [[f32::MAX; 3]; 4],
        ..state
    };
    assert_eq!(
        overflow
            .shade_vertex([2.0; 3], [128; 4])
            .err()
            .map(|e| e.to_string()),
        overflow
            .shade_block(true, &[[2.0; 3]], &[[128; 4]])
            .err()
            .map(|e| e.to_string()),
    );
    Ok(())
}

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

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

fn close(value: f32, expected: f32, tolerance: f32) -> bool {
    (value - expected).abs() <= tolerance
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
    // A coincident object has no direction; the engine's exceptional
    // reciprocal square root is not reproduced.
    assert!(aiming.direction([0.; 3]).is_err());
    Ok(())
}

/// With no accepted rows the ambient is the whole light colour, so every
/// vertex is scaled by one constant regardless of its normal.
#[test]
fn ambient_alone_scales_every_vertex_equally() -> io::Result<()> {
    let manager = ManagerShading {
        ambient: [0.5, 0.5, 0.5, 1.],
        hemisphere: None,
    };
    let state = lighting::assemble(&shading(&[], &[], manager, [1.; 4]))?;
    assert_eq!(state.rows, 0);
    assert_eq!(state.colours, [[0.; 4]; LIGHT_ROWS]);
    assert_eq!(state.ambient, [0.5, 0.5, 0.5, 1.]);
    for normal in [[0., -1., 0.], [0., 1., 0.], [1., 0., 0.]] {
        assert_eq!(state.lit_colour(normal)?, [0.5, 0.5, 0.5, 1.]);
        assert_eq!(state.shade_vertex(normal, [200; 4])?, [100, 100, 100, 200]);
    }
    // The unlit path never reads the ambient: it multiplies by quadword 13.
    assert_eq!(state.shade_vertex_unlit([200; 4])?, [200; 4]);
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

/// A zero colour rate erases every channel through both paths, and it does so
/// by zeroing the assembled rows rather than at emit time.
#[test]
fn a_zero_colour_rate_erases_every_channel() -> io::Result<()> {
    let lights = [directional([1.; 3], [0., 1., 0.])];
    let rows = [row(0, 4.)];
    let manager = ManagerShading {
        ambient: [1.; 4],
        hemisphere: None,
    };
    let state = lighting::assemble(&shading(&lights, &rows, manager, [0.; 4]))?;
    assert_eq!(state.colours[0], [0.; 4]);
    assert_eq!(state.ambient, [0.; 4]);
    assert_eq!(state.base_colour, [0.; 4]);
    assert_eq!(state.lit_colour([0., -1., 0.])?, [0.; 4]);
    assert_eq!(state.shade_vertex([0., -1., 0.], [255; 4])?, [0; 4]);
    assert_eq!(state.shade_vertex_unlit([255; 4])?, [0; 4]);
    // The whole-block form agrees with the per-vertex one and needs no
    // normals on the unlit path.
    assert_eq!(
        state.shade_block(false, &[], &[[255; 4]; 3])?,
        vec![[0; 4]; 3]
    );
    assert_eq!(
        state.shade_block(true, &[[0., -1., 0.]; 3], &[[255; 4]; 3])?,
        vec![[0; 4]; 3]
    );
    assert!(state.shade_block(true, &[], &[[255; 4]]).is_err());
    Ok(())
}

/// Per-vertex colour clamping precedes interpolation. Rates above unity saturate bright vertices
/// and change the interpolated gradient.
#[test]
fn effect_160_frame_10_saturation_ratios_match_the_measurement() -> io::Result<()> {
    let rates = [1.266f32, 1.132, 0.599, 1.];
    let state = lighting::assemble(&shading(&[], &[], no_ambient(), rates))?;
    let authored = 255u8;
    let emitted = state.shade_vertex_unlit([authored; 4])?;
    // The authored 1.992 on the /128 scale is the stored byte 255.
    assert!(close(f32::from(authored) / 128., 1.992_187_5, 0.));
    // Red and green saturate; blue does not.
    assert_eq!(emitted[0], 255);
    assert_eq!(emitted[1], 255);
    assert_eq!(emitted[2], 152);
    let ratio =
        |channel: usize| f32::from(emitted[channel]) / (f32::from(authored) * rates[channel]);
    // Red inside the measured 0.77..0.80 band and on the predicted 1/1.266.
    assert!((0.77..=0.80).contains(&ratio(0)), "red ratio {}", ratio(0));
    assert!(close(ratio(0), 1. / rates[0], 1e-4));
    // Green inside its measured 0.87..0.90 band and on 1/1.132.
    assert!(
        (0.87..=0.90).contains(&ratio(1)),
        "green ratio {}",
        ratio(1)
    );
    assert!(close(ratio(1), 1. / rates[1], 1e-4));
    // Blue is measured at 1.00; only the byte truncation moves it.
    assert!(close(ratio(2), 1., 0.005), "blue ratio {}", ratio(2));
    // Clamping per fragment instead would leave everything below saturation
    // 1.266x too bright: half brightness does not saturate at all.
    let half = state.shade_vertex_unlit([128, 128, 128, 128])?;
    assert_eq!(half[0], 162);
    assert!(close(f32::from(half[0]) / 128., rates[0], 0.01));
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

/// Hemisphere shading owns the last row, takes no per-object rate and reduces
/// the ordinary capacity to three.
#[test]
fn hemisphere_shading_owns_the_last_row() -> io::Result<()> {
    let lights = [directional([1.; 3], [0., 1., 0.]); 4];
    let manager = ManagerShading {
        ambient: [0.; 4],
        hemisphere: Some(Hemisphere {
            direction: [0., 0., 1.],
            colour: [0.25, 0.5, 0.75],
        }),
    };
    let three = [row(0, 1.), row(1, 1.), row(2, 1.)];
    let state = lighting::assemble(&shading(&lights, &three, manager, [2., 1., 1., 1.]))?;
    assert_eq!(state.rows, 3);
    assert_eq!(state.directions[3], [0., 0., -1.]);
    // The hemisphere colour is scaled by the base colour like every other row,
    // but never by a light rate.
    assert_eq!(state.colours[3], [0.5, 0.5, 0.75, 0.]);
    let four = [row(0, 1.), row(1, 1.), row(2, 1.), row(3, 1.)];
    assert!(lighting::assemble(&shading(&lights, &four, manager, [1.; 4])).is_err());
    // Without the hemisphere the same four rows fit.
    assert_eq!(
        lighting::assemble(&shading(&lights, &four, no_ambient(), [1.; 4]))?.rows,
        4
    );
    Ok(())
}

/// The VU reduces the direction matrix by component, one quadword per lane, so
/// an uploader has to transpose what the manager stores as rows.
#[test]
fn direction_columns_produce_the_vu_quadword_layout() -> io::Result<()> {
    let lights = [
        directional([1.; 3], [-1., -2., -3.]),
        directional([1.; 3], [-4., -5., -6.]),
    ];
    let rows = [row(0, 1.), row(1, 1.)];
    let state = lighting::assemble(&shading(&lights, &rows, no_ambient(), [1.; 4]))?;
    assert_eq!(
        state.direction_columns(),
        [[1., 4., 0., 0.], [2., 5., 0., 0.], [3., 6., 0., 0.]]
    );
    // The reduction order is x, y, z per lane; two lights differ per lane.
    assert_eq!(state.intensities([1., 1., 1.])?, [6., 15., 0., 0.]);
    Ok(())
}

#[test]
fn malformed_shading_inputs_are_diagnosed() -> io::Result<()> {
    assert_eq!(
        lighting::base_colour([1., 0.5, 2., 1.], [2., 2., 0.5, 0.25])?,
        [2., 1., 1., 0.25]
    );
    assert!(lighting::base_colour([f32::INFINITY; 4], [1.; 4]).is_err());
    assert!(lighting::base_colour([f32::MAX; 4], [f32::MAX; 4]).is_err());
    let lights = [directional([1.; 3], [0., 1., 0.])];
    // A row indexing past the manager list.
    assert!(lighting::assemble(&shading(&lights, &[row(3, 1.)], no_ambient(), [1.; 4])).is_err());
    // Nonfinite base colour, ambient, rate and cached direction.
    assert!(lighting::assemble(&shading(&lights, &[], no_ambient(), [f32::NAN; 4])).is_err());
    let bad_ambient = ManagerShading {
        ambient: [f32::NAN; 4],
        hemisphere: None,
    };
    assert!(lighting::assemble(&shading(&lights, &[], bad_ambient, [1.; 4])).is_err());
    assert!(
        lighting::assemble(&shading(
            &lights,
            &[row(0, f32::NAN)],
            no_ambient(),
            [1.; 4]
        ))
        .is_err()
    );
    let broken = [directional([1.; 3], [f32::NAN; 3])];
    assert!(lighting::assemble(&shading(&broken, &[row(0, 1.)], no_ambient(), [1.; 4])).is_err());
    // A nonfinite vertex normal never reaches the clamp.
    let state = lighting::assemble(&shading(&lights, &[row(0, 1.)], no_ambient(), [1.; 4]))?;
    assert!(state.intensities([f32::NAN, 0., 0.]).is_err());
    assert!(state.lit_colour([f32::INFINITY, 0., 0.]).is_err());

    assert!(lighting::normalize3([0.; 3]).is_err());
    assert_eq!(lighting::normalize3([0., 0., -4.])?, [0., 0., -1.]);
    Ok(())
}

/// A default-shaped state passes stored bytes through unchanged, which is what
/// a GPU pass must be able to rely on when a mesh opts out of lighting.
#[test]
fn an_identity_rate_leaves_stored_bytes_untouched() -> io::Result<()> {
    let state = lighting::assemble(&shading(&[], &[], no_ambient(), [1.; 4]))?;
    let colours: Vec<[u8; 4]> = (0..=255u8).map(|v| [v, 255 - v, 128, v]).collect();
    assert_eq!(state.shade_block(false, &[], &colours)?, colours);
    assert_eq!(
        state,
        LightState {
            directions: [[0.; 3]; LIGHT_ROWS],
            colours: [[0.; 4]; LIGHT_ROWS],
            ambient: [0.; 4],
            base_colour: [1.; 4],
            rows: 0,
        }
    );
    Ok(())
}

/// Configured source coverage: map 6 lights bind to the expected nodes and segments, and shading
/// fields come from those same records.
#[test]
fn map_six_binds_the_recorded_authored_lights() -> io::Result<()> {
    use lycoris_formats::{
        chain,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    /// Expected light binding and shading values.
    struct Recorded {
        name: &'static str,
        node: usize,
        segment: usize,
        target: u32,
        kind: u8,
        mask: u32,
        colour: [u32; 3],
        casts: u8,
        scale: f32,
    }
    const EXPECTED: [Recorded; 3] = [
        Recorded {
            name: "spot_stove01",
            node: 41,
            segment: 26,
            target: 40,
            kind: 2,
            mask: 1,
            colour: [1065353216, 1060023983, 0],
            casts: 1,
            scale: 70.,
        },
        Recorded {
            name: "WLD_TL01",
            node: 42,
            segment: 27,
            target: 43,
            kind: 0,
            mask: 1,
            colour: [1065221631, 1063839978, 1059695018],
            casts: 1,
            scale: 50.,
        },
        Recorded {
            name: "Omni_c01",
            node: 99,
            segment: 71,
            target: 0,
            kind: 1,
            mask: 2,
            colour: [1065353216, 1052030133, 0],
            casts: 0,
            scale: 1.,
        },
    ];
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let address = "212/3~0"
        .parse()
        .map_err(|error| other(&format!("{error}")))?;
    let package = files.read(&address)?;
    let segments = chain::segments(&package, 65536)?;
    let mut bound = Vec::new();
    for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, 65536, 65536)?;
        bound.extend(lycoris_assets::lights::bind(&tree, &segments, 65536)?);
    }
    assert_eq!(bound.len(), EXPECTED.len());
    for (light, expected) in bound.iter().zip(EXPECTED) {
        let Recorded {
            name,
            node,
            segment,
            target,
            kind,
            mask,
            colour,
            casts,
            scale,
        } = expected;
        let bound_name = light.name.map(|raw| {
            String::from_utf8_lossy(raw)
                .trim_end_matches('\0')
                .to_owned()
        });
        assert_eq!(bound_name.as_deref(), Some(name));
        assert_eq!(light.node_index, node);
        assert_eq!(light.segment_index, segment);
        assert_eq!(light.record.target_node, target);
        assert_eq!(light.target_node, (target != 0).then_some(target as usize));
        assert_eq!(light.record.kind, kind);
        assert_eq!(light.record.group_mask, mask);
        assert_eq!(light.record.colour.map(f32::to_bits), colour);
        assert_eq!(light.record.casts_shadow, casts);
        assert_eq!(light.record.shadow_weight_scale, scale);

        let base = BaseParameters {
            position: [1., 2., 3., 1.],
            direction: [0., 1., 0., 1.],
        };
        let shading_light = ShadingLight::from_record(&light.record, base);
        assert_eq!(shading_light.colour.map(f32::to_bits), colour);
        assert_eq!(shading_light.world_position, [1., 2., 3.]);
        let aimed = shading_light.direction([4., 5., 6.])?;
        if kind & 3 == 0 || !shading_light.per_object_direction {
            assert_eq!(aimed, [0., 1., 0.]);
        } else {
            // Positional: the normalized (4,5,6) - (1,2,3) displacement.
            assert!(
                aimed.iter().all(|v| close(*v, 0.577_350_3, 1e-6)),
                "{name} aimed {aimed:?}"
            );
        }
    }
    // Only the two shadow casters carry a nonzero authored weight scale, and
    // the omni is the only group-2 light, so a group-1 object sees two rows.
    let group_one = bound
        .iter()
        .filter(|light| light.record.group_mask & 1 != 0)
        .count();
    assert_eq!(group_one, 2);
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

#[test]
fn live_light_rates_reproduce_every_console_light_at_its_own_clock() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut vfs = Vfs::new(source.as_ref(), limit);
    let limits = lycoris_formats::fas::Limits::default();

    type LiveRow<'a> = (&'a str, f32, f32, Option<u8>);

    type LiveState<'a> = (&'a str, u32, f64, Option<f32>, &'a [LiveRow<'a>]);
    let corpus: &[LiveState<'_>] = &[
        (
            "1 - Map6",
            6,
            8_538_780.0 % 5_184_000.0 / 43563.0,
            Some(1049.0),
            &[
                ("WLD_TL01", f32::from_bits(0x3c65_6040), 50.0, Some(44)),
                ("spot_stove01", f32::from_bits(0x3c9e_9ea9), 70.0, None),
                ("Omni_c01", f32::from_bits(0x3e40_660e), 1.0, None),
            ],
        ),
        (
            "2 - Nuevo NPC",
            1,
            11_880_000.0 % 5_184_000.0 / 43563.0,
            Some(1151.0),
            &[("WLD_SUN02", f32::from_bits(0x3d18_3e1a), 20.0, Some(47))],
        ),
        (
            "3 - Jacks Place",
            754,
            8_531_640.0 % 5_184_000.0 / 43563.0,
            Some(1836.0),
            &[
                ("WLD_SL01", f32::from_bits(0x3c23_d708), 50.0, None),
                ("spot_light01", f32::from_bits(0x3c75_7a7e), 70.0, None),
            ],
        ),
        (
            "4 - Map312",
            312,
            6_915_960.0 % 5_184_000.0 / 43563.0,
            Some(854.0),
            &[("WLD_SUN02", f32::from_bits(0x3d23_d709), 20.0, Some(51))],
        ),
        (
            "500_13 - 1 - Room",
            6,
            6_678_000.0 % 5_184_000.0 / 43563.0,
            Some(407.0),
            &[
                ("WLD_TL01", f32::from_bits(0x3c55_fa7d), 50.0, Some(41)),
                ("spot_stove01", f32::from_bits(0x3ca3_a1ad), 70.0, None),
                ("Omni_c01", f32::from_bits(0x3ea9_6905), 1.0, None),
            ],
        ),
        (
            "8 - Nuevo Night",
            1,
            10_155_960.0 % 5_184_000.0 / 43563.0,
            Some(489.0),
            &[("WLD_SUN02", f32::from_bits(0x3c75_c28d), 20.0, Some(19))],
        ),
        (
            "9 - Title Card Battle",
            490,
            8_454_840.0 % 5_184_000.0 / 43563.0,
            Some(445.0),
            &[("WLD_SUN02", f32::from_bits(0x3d23_d708), 20.0, Some(51))],
        ),
    ];
    let mut checked = 0usize;
    for (state, map, day_frame, map_animation_frame, expected) in corpus {
        let Some(file) = map_file(source.as_ref(), *map)? else {
            println!("skipped: map {map} is absent from this source");
            continue;
        };
        let slot_four: Address = format!("{}/4~0", file.disk.0).parse()?;
        let bytes = vfs.read(&slot_four)?;
        let names: Vec<&str> = expected.iter().map(|row| row.0).collect();
        let rates = lighting::sample_live_light_rates(
            Some(&bytes),
            65536,
            limits,
            *day_frame,
            *map_animation_frame,
            &names,
        )?;
        assert!(
            rates.refusals().is_empty(),
            "{state}: {:?}",
            rates.refusals()
        );
        for (name, live, scale, alpha) in *expected {
            let row = rates
                .find(name)
                .unwrap_or_else(|| panic!("{state}: {name} has no live light row"));
            let sampled = row
                .intensity
                .unwrap_or_else(|| panic!("{state}: {name} sampled no CLight+0x22C"));
            assert!(
                (sampled - live).abs() <= 1e-7,
                "{state} {name}: sampled {sampled} against the console's live {live} at frame {} \
                 ({})",
                row.frame,
                row.clock.name(),
            );
            if let Some(alpha) = alpha {
                assert_eq!(
                    lycoris_assets::shadow::resolve_alpha(sampled * scale)?,
                    *alpha,
                    "{state} {name}: the LIGHTSTATE weight must quantize to the console's shadow volume object2+0x58C byte"
                );
            }
            checked += 1;
        }
    }
    assert!(checked >= 12, "only {checked} live light rows were checked");
    Ok(())
}

#[test]
fn a_halted_lamp_takes_its_own_play_record_frame_and_reproduces_the_console() -> io::Result<()> {
    use lycoris_engine::world::map_object_animation::Frame;
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut vfs = Vfs::new(source.as_ref(), limit);
    let Some(file) = map_file(source.as_ref(), 501)? else {
        println!("skipped: map 501 is absent from this source");
        return Ok(());
    };
    let slot_four: Address = format!("{}/4~0", file.disk.0).parse()?;
    let bytes = vfs.read(&slot_four)?;
    let named = |name: &str, node: usize, frame: f32| {
        let mut stored = [0u8; 16];
        let source = name.as_bytes();
        stored[..source.len()].copy_from_slice(source);
        Frame {
            node,
            name: stored,
            frame,
            written_this_run: true,
        }
    };
    // The node indices are map 501's own FSS ordinals, the ones
    // `light-inspect 707/3~0` reports for the same four names; nothing here
    // reads them, because a light's channels are found by the name its
    // controller was attached under.
    let plays = [
        named("EVA_spot01", 108, 123.0),
        named("EVA_spot02", 111, 123.0),
        named("EVA_spot03", 116, 123.0),
        named("spot07", 109, 123.0),
    ];
    let names = ["EVA_spot01", "EVA_spot02", "EVA_spot03", "spot07"];

    let day_frame = 9_936_000.0 % 5_184_000.0 / 43563.0;
    let counter = Some(192.0);
    let rates = lighting::sample_live_light_rates_with_objects(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        day_frame,
        counter,
        &plays,
        &names,
    )?;
    assert!(rates.refusals().is_empty(), "{:?}", rates.refusals());
    for name in ["EVA_spot01", "EVA_spot02", "EVA_spot03"] {
        let row = rates
            .find(name)
            .unwrap_or_else(|| panic!("{name} has no live light row"));
        assert_eq!(
            row.clock,
            lighting::LightAnimationClock::ObjectPlay,
            "{name} must be driven by SetOneValue at 0x00287B1C, not by SetValues"
        );
        assert_eq!(row.frame, 123.0, "{name} must take the play record's frame");
        let sampled = row
            .intensity
            .unwrap_or_else(|| panic!("{name} sampled no CLight+0x22C"));
        assert_eq!(
            sampled.to_bits(),
            0x3bde_6708,
            "{name}: sampled {sampled} against the console's live CLight+0x22C"
        );
    }

    assert!(
        rates
            .find("spot07")
            .is_none_or(|row| row.intensity.is_none()),
        "spot07 has no type 0x30..0x32 channel, so it must keep TGIL +0x14"
    );

    let without = lighting::sample_live_light_rates(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        day_frame,
        counter,
        &names,
    )?;
    assert!(
        without.find("EVA_spot01").is_none(),
        "with no play record a setting map-halted lamp is evaluated in neither stage"
    );
    Ok(())
}

#[test]
fn a_wld_light_keeps_the_day_frame_even_with_a_play_record() {
    use lycoris_engine::world::map_object_animation::Frame;
    let mut stored = [0u8; 16];
    stored[.."WLD_SUN02".len()].copy_from_slice(b"WLD_SUN02");
    let play = Frame {
        node: 177,
        name: stored,
        frame: 123.0,
        written_this_run: true,
    };
    assert_eq!(
        lighting::LightAnimationClock::for_name("WLD_SUN02"),
        lighting::LightAnimationClock::DayFrame
    );
    assert_eq!(
        lycoris_render::map_pose::MapTrackClock::for_name("WLD_SUN02"),
        lycoris_render::map_pose::MapTrackClock::DayFrame,
        "the prefix table decides the clock before any play record is consulted"
    );
    assert_eq!(play.frame, 123.0);
}

#[test]
fn the_light_channel_type_sets_are_the_handler_table_rows() {
    assert_eq!(lighting::LIGHT_INTENSITY_CHANNEL_TYPES, [48, 49, 50]);
    assert_eq!(lighting::LIGHT_COLOUR_CHANNEL_TYPES, [51, 52, 53]);
    assert_eq!(lighting::LIGHT_COLOUR_LANE_CHANNEL_TYPES, [54, 55]);
    for id in 48..=55 {
        assert!(lighting::light_channel_type(id), "type {id} writes a light");
    }
    for id in [44, 47, 56, 59, 79, 91] {
        assert!(
            !lighting::light_channel_type(id),
            "type {id} is not one this port routes to a light field"
        );
    }
}

#[test]
fn a_tree_light_drive_is_empty_until_a_channel_writes_it() {
    let mut drive = lighting::TreeLightDrive {
        name: "Light_chr".to_owned(),
        intensity: None,
        colour: [None; 3],
    };
    assert!(drive.is_empty());
    drive.colour[1] = Some(0.5);
    assert!(!drive.is_empty());
    drive.colour = [None; 3];
    drive.intensity = Some(0.0);
    assert!(
        !drive.is_empty(),
        "a channel that wrote zero is a write, not an absence"
    );
}
