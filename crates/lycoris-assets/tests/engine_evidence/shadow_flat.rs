use lycoris_assets::shadow::{Light, PlaneRuntime, flat_ground_plane, prepare_plane};
use std::io;

const CASTER: [f32; 3] = [-364.0, 0.0, 307.0];
/// `WLD_TL01` recorded `static_direction` XYZ.
const DIRECTION: [f32; 3] = [-0.557_217_1, 0.830_366_85, -6.568_864_6e-8];
const PROBE_OFFSET: f32 = 12.0;
const BIAS: f32 = 10.0;

const FLAT_THRESHOLD: f32 = 0.2;

fn runtime() -> PlaneRuntime {
    PlaneRuntime {
        caster_position: CASTER,
        flat_direction_threshold: FLAT_THRESHOLD,
        probe_y_offset: PROBE_OFFSET,
        flat_bias: BIAS,
        sideways_distance: lycoris_assets::shadow::SidewaysDistance {
            object_850: 480.0,
            object_78: 2.0,
            camera_278: 480.0,
        },
    }
}

#[test]
fn shadow_flat_ground_two_queries() -> std::io::Result<()> {
    let light = Light::Directional(DIRECTION);
    let recorded_y = DIRECTION[1];
    assert!(recorded_y >= FLAT_THRESHOLD);

    let first_height = 8.0_f32;
    let second_height = 25.0_f32;
    let mut probes = Vec::new();
    let plane = flat_ground_plane(light, CASTER, PROBE_OFFSET, BIAS, |probe| {
        probes.push(probe);
        Ok(if probes.len() == 1 {
            first_height
        } else {
            second_height
        })
    })?;

    // Exactly two queries, through the same interface slot.
    assert_eq!(probes.len(), 2);
    let expected_first = [CASTER[0], CASTER[1] - PROBE_OFFSET, CASTER[2]];
    assert_eq!(probes[0], expected_first);
    let travel = (first_height - expected_first[1]) / DIRECTION[1];
    let expected_second: [f32; 3] =
        std::array::from_fn(|i| expected_first[i] + DIRECTION[i] * travel);
    for i in 0..3 {
        assert!((probes[1][i] - expected_second[i]).abs() < 1e-3);
    }
    // The second probe lies on the plane y = first_height that the first query
    // established, which is what the projection plus 1/W divide produces.
    assert!((probes[1][1] - first_height).abs() < 1e-4);
    assert!((probes[1][0] + 377.421).abs() < 1e-2);

    // max(second, first) + bias. Dropping the second query would give 18.0.
    assert_eq!(plane, [0., -1., 0., 35.0]);

    // The same maximum when the first query is the larger of the two: the second
    // call still happens, and its lower height does not lower the plane.
    let mut count = 0_u32;
    let reversed = flat_ground_plane(light, CASTER, PROBE_OFFSET, BIAS, |_| {
        count += 1;
        Ok(if count == 1 {
            second_height
        } else {
            first_height
        })
    })?;
    assert_eq!(count, 2);
    assert_eq!(reversed, [0., -1., 0., 35.0]);

    // The branch dispatch reaches the same plane through the mode/threshold gate.
    let mut queries = 0_u32;
    let dispatched = prepare_plane(2, [9., 9., 9., 9.], light, runtime(), |_| {
        queries += 1;
        Ok(if queries == 1 {
            first_height
        } else {
            second_height
        })
    })?;
    assert_eq!(queries, 2);
    assert_eq!(dispatched, plane);

    // Both queries are load-bearing: failing the second fails preparation, it is
    // not silently skipped.
    let mut calls = 0_u32;
    assert!(
        flat_ground_plane(light, CASTER, PROBE_OFFSET, BIAS, |_| {
            calls += 1;
            if calls == 1 {
                Ok(first_height)
            } else {
                Err(io::Error::other("background height query failed"))
            }
        })
        .is_err()
    );
    assert_eq!(calls, 2);

    Ok(())
}
