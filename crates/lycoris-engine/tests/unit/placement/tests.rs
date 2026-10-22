use super::*;

#[test]
fn the_placement_matrix_round_trips_through_its_euler_triple() {
    // `Placement::from_matrix` must invert `Placement::matrix` exactly
    // enough that a fold which composes and decomposes an unattached
    // actor's own placement gives it back: that is the identity the
    // attached-placement law leans on for a null offset.
    let cases = [
        Placement::default(),
        Placement {
            position: Vector3::new(110.0, -12.5, 100.0),
            posture: Posture {
                pitch: 0.3,
                yaw: -1.2,
                roll: 0.45,
            },
        },
        Placement {
            position: Vector3::new(-8059.955, -210.0, 62.947),
            posture: Posture::from_yaw(2.9),
        },
        Placement {
            position: Vector3::new(5.0, -145.0, 21.0),
            posture: Posture {
                pitch: -0.9,
                yaw: 3.0,
                roll: -2.5,
            },
        },
    ];
    for case in cases {
        let back = Placement::from_matrix(&case.matrix());
        for (left, right) in back
            .position
            .as_array()
            .iter()
            .zip(case.position.as_array().iter())
        {
            assert!((left - right).abs() <= 1e-3, "{back:?} vs {case:?}");
        }
        // The angles come back as the same rotation, which is what the
        // matrix product needs; compare the matrices rather than the
        // triples, because a pole has more than one triple.
        let left = back.matrix();
        let right = case.matrix();
        for row in 0..4 {
            for column in 0..4 {
                assert!(
                    (left[row][column] - right[row][column]).abs() <= 1e-3,
                    "row {row} column {column}: {left:?} vs {right:?}"
                );
            }
        }
    }
}

#[test]
fn flags_clear_reattach_preserves_the_authored_local() {
    let old_world = Placement {
        position: Vector3::new(900.0, 800.0, 700.0),
        posture: Posture::from_yaw(2.0),
    };
    let authored = Placement {
        position: Vector3::new(0.0, -7.0, 0.0),
        posture: Posture {
            pitch: -16.0f32.to_radians(),
            yaw: 2.0f32.to_radians(),
            roll: 5.0f32.to_radians(),
        },
    };
    let existing = Attachment::CharacterBone {
        parent: super::super::actors::ActorId {
            index: 1,
            generation: 1,
        },
        bone: [0; 16],
        transform: AttachedTransform {
            local: authored,
            world: old_world,
            resolved: true,
            local_written: true,
            keep_world: false,
        },
    };
    assert_eq!(attach_local(Some(existing), old_world, false), authored);
    assert_eq!(attach_local(Some(existing), old_world, true), old_world);
}
