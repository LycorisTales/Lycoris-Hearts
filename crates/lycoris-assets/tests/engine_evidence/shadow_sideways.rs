use lycoris_assets::shadow::{
    Light, PlaneRuntime, SidewaysDistance, prepare_plane, sideways_plane,
};
use std::io;

const CASTER: [f32; 3] = [-364.0, 0.0, 307.0];
/// `Omni_c01` recorded static position, with the engine's fourth component.
const OMNI: [f32; 4] = [181.26239, -86.57082, 213.6993, 1.0];
const DISTANCE: SidewaysDistance = SidewaysDistance {
    object_850: 480.0,
    object_78: 2.0,
    camera_278: 480.0,
};

const FLAT_THRESHOLD: f32 = 0.2;

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn normalize(value: [f32; 3]) -> io::Result<[f32; 3]> {
    let square = dot(value, value);
    if !square.is_finite() || square <= 0. {
        return Err(io::Error::other("degenerate direction"));
    }
    let inverse = 1. / square.sqrt();
    Ok(value.map(|component| component * inverse))
}

fn runtime() -> PlaneRuntime {
    PlaneRuntime {
        caster_position: CASTER,
        flat_direction_threshold: FLAT_THRESHOLD,
        // Unused by this branch; the flat branch's mesh probe offset and bias.
        probe_y_offset: 12.0,
        flat_bias: 10.0,
        sideways_distance: DISTANCE,
    }
}

#[test]
fn shadow_sideways_constructed_plane() -> std::io::Result<()> {
    let direction = normalize([
        CASTER[0] - OMNI[0],
        CASTER[1] - OMNI[1],
        CASTER[2] - OMNI[2],
    ])?;

    assert!(direction[1] < FLAT_THRESHOLD);
    assert!((direction[1] - 0.154_612_8).abs() < 1e-6);

    // The height interface must not be reached: a call would surface as Err.
    let mut queries = 0_u32;
    let plane = prepare_plane(2, [9., 9., 9., 9.], Light::Omni(OMNI), runtime(), |_| {
        queries += 1;
        Err(io::Error::other(
            "terrain height queried in the sideways branch",
        ))
    })?;
    assert_eq!(queries, 0);

    let displacement = (DISTANCE.object_850 * DISTANCE.object_78) / DISTANCE.camera_278;
    assert_eq!(displacement, 2.0);
    let center: [f32; 3] = std::array::from_fn(|i| CASTER[i] + direction[i] * displacement);
    let expected_d = -dot(direction, center);
    for i in 0..3 {
        assert!((plane[i] - direction[i]).abs() < 1e-5);
    }
    assert!((plane[3] - expected_d).abs() < 1e-2);
    // The displaced point lies on the returned plane.
    assert!((dot([plane[0], plane[1], plane[2]], center) + plane[3]).abs() < 1e-2);

    // Same result through the branch entry point and the helper directly.
    assert_eq!(sideways_plane(CASTER, direction, DISTANCE)?, plane);

    // The displacement uses the raw direction: doubling it doubles the offset
    // while the plane normal (a normalized cross product) is unchanged.
    let doubled = direction.map(|component| component * 2.);
    let scaled = sideways_plane(CASTER, doubled, DISTANCE)?;
    let far: [f32; 3] = std::array::from_fn(|i| CASTER[i] + doubled[i] * displacement);
    for i in 0..3 {
        assert!((scaled[i] - direction[i]).abs() < 1e-5);
    }
    assert!((scaled[3] + dot(direction, far)).abs() < 1e-2);
    assert!(scaled[3] < plane[3]);

    // A terrain fit would move the plane when the ground moves; this one cannot,
    // because no height is read. Mode 0 keeps the stored plane untouched.
    let mut ground_queries = 0_u32;
    let preserved = prepare_plane(0, [1., 2., 3., 4.], Light::Omni(OMNI), runtime(), |_| {
        ground_queries += 1;
        Ok(1234.0)
    })?;
    assert_eq!(preserved, [1., 2., 3., 4.]);
    assert_eq!(ground_queries, 0);

    let mut answered = 0_u32;
    let with_ground = prepare_plane(2, [0.; 4], Light::Omni(OMNI), runtime(), |_| {
        answered += 1;
        Ok(1234.0)
    })?;
    assert_eq!(answered, 0);
    assert_eq!(with_ground, plane);

    Ok(())
}
