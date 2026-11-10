use super::*;
use lycoris_engine::dynamics::IDENTITY;
use lycoris_engine::projector::{Projector, ProjectorManager, ProjectorTarget};

/// SpecialTextureProcess USA 20E4F0 chooses the projector, InitProjectorTexture
/// 209F94 gives the pass ALPHA entry 0x44 and TME|ABE, and each vertex keeps
/// its lit RGB with `_$Vu1ProjectionShader`'s alpha; a vertex behind the
/// projector gets alpha 0. The mesh remembers its projector (+0x780).
#[test]
fn a_receiving_mesh_gets_the_projector_pass_vertices() {
    let mut world = IDENTITY;
    world[2][3] = -10.0;
    let mut projector = Projector {
        node: 4,
        mask_22c: 1,
        target_230: Some(9),
        distance_218: 256.0,
        intensity_21c: 96.0,
        blend_2be: 2,
        active_50: true,
        ..Projector::default()
    };
    projector.attach_texture([7, 7]);
    assert!(projector.make_projection_matrix(None, world, None));
    let mut presentation = ProjectorPresentation {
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
    };
    let mut memory = ReceiverMemory::default();
    let pass = build_pass(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 0.0, 2.0],
        0x000C << 15,
        &[[1.0, 0.0, 0.0], [0.0, 0.0, -20.0]],
        &[[0.0, 0.0, -1.0], [0.0, 0.0, -1.0]],
        &[[100, 110, 120, 128], [10, 20, 30, 128]],
    )
    .unwrap()
    .unwrap();
    assert_eq!(pass.projector, 0);
    assert_eq!(pass.address_796, 1);
    assert_eq!(pass.state.alpha.map(|alpha| alpha.raw), Some(0x44));
    assert_eq!(pass.vertices[0].stq, [6.0, 5.0, 10.0]);
    assert_eq!(pass.vertices[0].colour, [100, 110, 120, 96]);
    // Behind the projector (q = -10): alpha 0.
    assert_eq!(pass.vertices[1].colour[3], 0);
    assert_eq!(memory.previous.get(&(0, 3)), Some(&4));

    // A mesh outside the box gets no pass and forgets its projector.
    let none = build_pass(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 30.0, 2.0],
        0,
        &[],
        &[],
        &[],
    )
    .unwrap();
    assert!(none.is_none());
    assert!(memory.previous.is_empty());
}
