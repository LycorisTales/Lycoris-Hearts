use super::*;
use lycoris_engine::dynamics::IDENTITY;
use lycoris_engine::projector::{Projector, ProjectorManager, ProjectorTarget};

/// One projector 10 units behind the origin, lighting mask 1 inside a box of
/// half-extent 10 around the origin.
fn presentation(projector: Projector) -> ProjectorPresentation {
    let mut world = IDENTITY;
    world[2][3] = -10.0;
    let mut projector = Projector {
        node: 4,
        mask_22c: 1,
        target_230: Some(9),
        distance_218: 256.0,
        intensity_21c: 96.0,
        active_50: true,
        ..projector
    };
    projector.attach_texture([7, 7]);
    assert!(projector.make_projection_matrix(None, world, None));
    ProjectorPresentation {
        manager: ProjectorManager {
            projectors: vec![projector],
            delete_countdown_8c: 0,
        },
        targets: vec![(
            9,
            ProjectorTarget {
                inverse_190: IDENTITY,
                extents_210: [10.0; 3],
            },
        )],
        multipass_sizes_log2: Vec::new(),
    }
}

/// The special-texture pass chooses the projector once for the object, the
/// projector texture gives the pass ALPHA entry 0x44 and TME|ABE, and each
/// vertex keeps its lit RGB with the projection shader's alpha; a vertex
/// behind the projector gets alpha 0. The mesh remembers its projector.
#[test]
fn a_receiving_mesh_gets_the_projector_pass_vertices() {
    let mut presentation = presentation(Projector {
        blend_2be: 2,
        ..Projector::default()
    });
    let mut memory = ReceiverMemory::default();
    let choice = choose(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 0.0, 2.0],
    )
    .unwrap();
    assert_eq!(choice.projector, 0);
    assert_eq!(choice.block.address_796, 1);
    assert_eq!(memory.previous, HashMap::from([((0, 3), 4)]));
    let pass = build_pass(
        &choice,
        0x000C << 15,
        &[[1.0, 0.0, 0.0], [0.0, 0.0, -20.0]],
        &[[0.0, 0.0, -1.0], [0.0, 0.0, -1.0]],
        &[[100, 110, 120, 128], [10, 20, 30, 128]],
    )
    .unwrap();
    assert_eq!(pass.projector, 0);
    assert_eq!(pass.address_796, 1);
    assert_eq!(pass.state.alpha.map(|alpha| alpha.raw), Some(0x44));
    assert_eq!(pass.vertices[0].stq, [6.0, 5.0, 10.0]);
    assert_eq!(pass.vertices[0].colour, [100, 110, 120, 96]);
    // Behind the projector (q = -10): alpha 0.
    assert_eq!(pass.vertices[1].colour[3], 0);

    // A mesh outside the box gets no projector and forgets the one it had.
    let none = choose(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 30.0, 2.0],
    );
    assert!(none.is_none());
    assert!(memory.previous.is_empty());
}

/// The object's CLAMP_1 byte comes from the choice, before and whatever the
/// pass state: a repeating projector whose blend index is past the alpha table
/// leaves the pass out and still gives the object byte 2.
#[test]
fn a_choice_keeps_its_address_when_the_pass_state_fails() {
    let mut presentation = presentation(Projector {
        blend_2be: u8::MAX,
        repeat_2c6: true,
        ..Projector::default()
    });
    let mut memory = ReceiverMemory::default();
    let choice = choose(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 0.0, 2.0],
    )
    .unwrap();
    assert_eq!(choice.block.address_796, 2);
    assert!(build_pass(&choice, 0, &[[1.0, 0.0, 0.0]], &[[0.0; 3]], &[[0; 4]]).is_err());
}
