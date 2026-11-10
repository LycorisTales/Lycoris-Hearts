use super::*;
use crate::dynamics::IDENTITY;

fn textured(node: usize, mask: u32) -> Projector {
    let mut projector = Projector {
        node,
        mask_22c: mask,
        target_230: Some(100 + node),
        distance_218: 256.0,
        active_50: true,
        ..Projector::default()
    };
    projector.attach_texture([7, 7]);
    projector
}

/// CMatrix::MakeProjectionMatrix USA 1EBCF0 on the identity: `0.5*256/128`
/// is 1, so a point on the axis lands on the centre (0.5) after the divide
/// by `q = z`, and one unit of `x` per unit of `z` moves `s/q` by 1.
/// MakeParallelProjectionMatrix 1EBBD0 keeps `q` at 1.
#[test]
fn a_projector_matrix_maps_its_axis_to_the_texture_centre() {
    let perspective = texture_projection(&IDENTITY, 256.0, 128.0, 128.0, 0.5, 0.5, false);
    let receiver = ProjectorReceiver {
        projection_object_2c0: perspective,
        projector_local_2b0: [0.0, 0.0, 0.0, 1.0],
        vertex_alpha_25c: 96.5,
        backface_mask_298: 0x20,
        address_796: 1,
        blend_2be: 0,
        clut_offset_2c1: 0,
        multipass_2c2: 0,
    };
    let vertex = projected_vertex(&receiver, [5.0, 0.0, 10.0], [0.0, 0.0, -1.0]);
    assert_eq!(vertex.stq, [10.0, 5.0, 10.0]);
    assert_eq!(vertex.stq_fixed12, [40960, 20480, 40960]);
    // ftoi0 of +0x25C.
    assert_eq!(vertex.alpha, 96);
    // 39C428: q negative, behind the projector.
    assert_eq!(
        projected_vertex(&receiver, [0.0, 0.0, -10.0], [0.0, 0.0, 1.0]).alpha,
        0
    );
    // 39C438: facing away with the 0x20 mask; a two-sided projector keeps it.
    assert_eq!(
        projected_vertex(&receiver, [0.0, 0.0, 10.0], [0.0, 0.0, 1.0]).alpha,
        0
    );
    let two_sided = ProjectorReceiver {
        backface_mask_298: 0,
        ..receiver
    };
    assert_eq!(
        projected_vertex(&two_sided, [0.0, 0.0, 10.0], [0.0, 0.0, 1.0]).alpha,
        96
    );

    let parallel = texture_projection(&IDENTITY, 256.0, 128.0, 128.0, 0.5, 0.5, true);
    let flat = ProjectorReceiver {
        projection_object_2c0: parallel,
        ..receiver
    };
    assert_eq!(
        projected_vertex(&flat, [0.25, 0.5, 10.0], [0.0, 0.0, -1.0]).stq,
        [0.75, 1.0, 1.0]
    );
}

/// CProjectorManager::GetProjector USA 217470: the mask, the texture and
/// the target box (extent plus radius) choose; the previous projector is
/// tried first unless Delete's countdown (217790, +0x8C = 2) is running.
#[test]
fn get_projector_tests_mask_texture_and_target_box_from_the_previous_one() {
    let mut manager = ProjectorManager::default();
    manager.add(textured(1, 0b01));
    manager.add(textured(2, 0b11));
    let mut bare = textured(3, 0b11);
    bare.textured_2c0 = false;
    manager.add(bare);
    let target = |_: usize| {
        Some(ProjectorTarget {
            inverse_190: IDENTITY,
            extents_210: [10.0, 10.0, 10.0],
        })
    };
    let make = |p: &Projector| Some(p.world_90);
    let no_multipass = |_: u8| -> Option<[u8; 2]> { None };

    let sphere = [0.0, 0.0, 11.0, 2.0];
    assert_eq!(
        manager.get_projector(0b10, sphere, None, &target, &make, &no_multipass),
        Some(1)
    );
    assert_eq!(
        manager.get_projector(0b01, sphere, None, &target, &make, &no_multipass),
        Some(0)
    );
    // The previous projector wins when it qualifies.
    assert_eq!(
        manager.get_projector(0b11, sphere, Some(2), &target, &make, &no_multipass),
        Some(1)
    );
    // Outside 10 + 2 on z.
    assert_eq!(
        manager.get_projector(
            0b11,
            [0.0, 0.0, 12.5, 2.0],
            None,
            &target,
            &make,
            &no_multipass
        ),
        None
    );

    manager.delete_where(|p| p.node == 3);
    assert_eq!(manager.delete_countdown_8c, 2);
    assert_eq!(
        manager.get_projector(0b11, sphere, Some(2), &target, &make, &no_multipass),
        Some(0)
    );
}

/// CProjectorManager::Run USA 2175F0: the countdown falls, SyncLight
/// (217890) takes the light's translation and FromMatrix(TowardYAxis),
/// IncrementFrame (217930) adds gfSyncCount and hands the animation its
/// `cvt.w.s`, and an active projector makes its projection matrix.
#[test]
fn run_syncs_the_light_advances_the_frame_and_makes_the_projection() {
    let mut manager = ProjectorManager {
        delete_countdown_8c: 2,
        ..ProjectorManager::default()
    };
    let mut projector = textured(1, 1);
    projector.sync_light_2c3 = true;
    projector.light_2b4 = Some(7);
    projector.auto_texture_animation_2bf = true;
    // A two-frame FISA order (InitializeDirect found one): 2 then 3 frames.
    projector.texture_order = Some(lycoris_formats::ssf::FisaOrder {
        mode: 0,
        total: 5,
        frames: vec![(0x100, 2), (0x200, 3)],
    });
    projector.frame_sizes_log2 = vec![Some([7, 7]), Some([6, 6])];
    projector.attach_texture([7, 7]);
    projector.frame_228 = 1.5;
    manager.add(projector);

    let mut light = IDENTITY;
    light[0][3] = 3.0;
    light[1][3] = 4.0;
    light[2][3] = 5.0;
    let node_world = move |node: usize| (node == 7).then_some(light);
    let camera = |_: usize| -> Option<(MatrixRows, Option<CameraLens>)> { None };
    let make = |p: &Projector| {
        let mut world = IDENTITY;
        world[0][3] = p.position[0];
        world[1][3] = p.position[1];
        world[2][3] = p.position[2];
        Some(world)
    };
    let multipass = |_: u8| -> Option<[u8; 2]> { None };
    manager.run(&ProjectorRunInputs {
        sync_count: 1.0,
        node_world: &node_world,
        camera: &camera,
        make_matrix: &make,
        multipass_size_log2: &multipass,
    });
    let projector = &manager.projectors[0];
    assert_eq!(manager.delete_countdown_8c, 1);
    assert_eq!(projector.position, [3.0, 4.0, 5.0, 1.0]);
    // TowardYAxis of the identity: rows (1,0,0), (0,0,1), (0,-1,0).
    assert_eq!(toward_y_axis(&IDENTITY)[1], [0.0, -0.0, 1.0, 0.0]);
    assert_eq!(
        projector.posture,
        quaternion_from_matrix(&toward_y_axis(&IDENTITY))
    );
    assert_eq!(projector.frame_228, 2.5);
    assert_eq!(projector.texture_animation_frame, 2);
    assert_eq!(projector.world_90[2][3], 5.0);
    assert_ne!(projector.projection_270, UNWRITTEN);
    // SetTexture 26A3E0: frame 2 is past the first entry's 2, so entry 1.
    assert_eq!(projector.texture_pointer_260, Some(0x200));
    assert_eq!(projector.texture_size_log2, [6, 6]);
}

/// One FSS node record of 0x90 bytes: parent, segment offset, class, local
/// position, identity rotation and unit scale.
fn node_record(
    parent: i32,
    segment: u32,
    category: u8,
    node_type: u8,
    position: [f32; 3],
) -> Vec<u8> {
    let mut record = vec![0u8; 0x90];
    record[0..2].copy_from_slice(&0x90u16.to_le_bytes());
    record[4..8].copy_from_slice(&parent.to_le_bytes());
    record[8..12].copy_from_slice(&segment.to_le_bytes());
    record[14] = category;
    record[15] = node_type;
    record[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
    record[0x30..0x34].copy_from_slice(&1.0f32.to_le_bytes());
    for (lane, value) in position.iter().enumerate() {
        record[0x34 + lane * 4..0x38 + lane * 4].copy_from_slice(&value.to_le_bytes());
    }
    for lane in 0..3 {
        record[0x44 + lane * 4..0x48 + lane * 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    record
}

fn chain_segment(magic: &[u8; 4], payload: &[u8], last: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let next = if last { 0 } else { 16 + payload.len() as u32 };
    bytes.extend_from_slice(&next.to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

/// A synthetic tree no disc has: a root, a projector (type 0x14) whose
/// target is a CProjectBox (type 0x15), with an embedded 128x128 TPFC.
/// CreateTree 23D120/23D278 parse it, Run 2175F0 projects from the node's
/// world, GetProjector 217470 picks it for a sphere inside the box, and
/// `_$Vu1ProjectionShader` gives a lit vertex the projector's alpha.
#[test]
fn a_synthetic_tree_projects_onto_a_receiver_inside_its_box() {
    let fss_payload_len = 4 + 8 + 4 + 3 * 0x90 + 4;
    let projector_offset = 16 + fss_payload_len;
    let projector_payload_len = 0xb0;
    let box_offset = projector_offset + 16 + projector_payload_len;

    let mut fss = Vec::new();
    fss.extend_from_slice(&2u32.to_le_bytes());
    fss.extend_from_slice(&0u32.to_le_bytes());
    fss.extend_from_slice(&3u32.to_le_bytes());
    fss.extend_from_slice(&3u32.to_le_bytes());
    fss.extend(node_record(0, 0, 3, 0, [0.0; 3]));
    fss.extend(node_record(
        0,
        projector_offset as u32,
        0,
        0x14,
        [0.0, 0.0, -10.0],
    ));
    fss.extend(node_record(0, box_offset as u32, 0, 0x15, [0.0; 3]));
    fss.extend_from_slice(&1u32.to_le_bytes());
    assert_eq!(fss.len(), fss_payload_len);

    let mut parameters = vec![0u8; projector_payload_len];
    parameters[0..4].copy_from_slice(&2u32.to_le_bytes());
    parameters[0x0c..0x10].copy_from_slice(&0x40u32.to_le_bytes());
    parameters[0x10..0x14].copy_from_slice(&256.0f32.to_le_bytes());
    parameters[0x14..0x18].copy_from_slice(&96.0f32.to_le_bytes());
    parameters[0x20..0x24].copy_from_slice(&1u32.to_le_bytes());
    parameters[0x26] = 2;
    // The embedded TPFC at reference + 0x30 = +0x70: its +0x10 points 0x20
    // on to a header whose +0x0E/+0x0F are log2 128.
    parameters[0x70 + 0x10 + 0x0c..0x70 + 0x10 + 0x10].copy_from_slice(&0x20u32.to_le_bytes());
    parameters[0x70 + 0x30 + 0x0e] = 7;
    parameters[0x70 + 0x30 + 0x0f] = 7;

    let mut extents = Vec::new();
    for value in [5.0f32, 5.0, 5.0, 0.0] {
        extents.extend_from_slice(&value.to_le_bytes());
    }

    let mut package = chain_segment(b"FSS\0", &fss, false);
    package.extend(chain_segment(b"PRJ\0", &parameters, false));
    package.extend(chain_segment(b"BOX\0", &extents, true));
    let segments = lycoris_formats::chain::segments(&package, 16).unwrap();
    let tree = lycoris_formats::ssf::parse(&segments[0], 16, 16).unwrap();

    let nodes = projector_nodes(&package, &segments, &tree);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].texture_size_log2, Some([7, 7]));
    let boxes = project_box_nodes(&segments, &tree);
    assert_eq!(
        boxes,
        vec![ProjectBoxNode {
            node: 2,
            extents_210: [5.0; 3]
        }]
    );

    let mut manager = ProjectorManager::default();
    manager.create_tree(&nodes);
    assert_eq!(manager.projectors[0].target_230, Some(2));
    assert!(manager.projectors[0].textured_2c0);

    let mut projector_world = IDENTITY;
    projector_world[2][3] = -10.0;
    let worlds = vec![Some(IDENTITY), Some(projector_world), Some(IDENTITY)];
    let node_world = |node: usize| worlds.get(node).copied().flatten();
    let camera = |_: usize| -> Option<(MatrixRows, Option<CameraLens>)> { None };
    let make = |p: &Projector| projector_world_of(p, &worlds);
    let multipass = |_: u8| -> Option<[u8; 2]> { None };
    manager.run(&ProjectorRunInputs {
        sync_count: 1.0,
        node_world: &node_world,
        camera: &camera,
        make_matrix: &make,
        multipass_size_log2: &multipass,
    });
    let targets = project_box_targets(&boxes, &worlds);
    let mut presentation = ProjectorPresentation {
        manager,
        targets,
        multipass_sizes_log2: Vec::new(),
    };
    let chosen = presentation.select(1, [0.0, 0.0, 0.0, 1.0], None).unwrap();
    // Outside the box (z 7 > 5 + 1) nothing is chosen.
    assert_eq!(presentation.select(1, [0.0, 0.0, 7.0, 1.0], None), None);

    let receiving = receiver(&presentation.manager.projectors[chosen], &IDENTITY);
    let vertex = projected_vertex(&receiving, [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    // In the projector's frame the point is (1, 0, 10): s = 1 + 0.5*10.
    assert_eq!(vertex.stq, [6.0, 5.0, 10.0]);
    assert_eq!(vertex.alpha, 96);
}

fn projector_world_of(projector: &Projector, worlds: &[Option<MatrixRows>]) -> Option<MatrixRows> {
    projector_world(projector, worlds)
}

/// CMatrix::InverseMatrixLowError USA 1EB280 on a scaled frame (the branch
/// Inverse 1CE6B0 takes when an axis is not unit length), and
/// MakeLookAtMatrix 1E8980 with the receiver on the eye.
#[test]
fn a_scaled_target_inverts_through_the_low_error_path_and_a_zero_aim_keeps_the_eye() {
    let mut world = IDENTITY;
    world[0][0] = 2.0;
    world[1][1] = 4.0;
    world[0][3] = 6.0;
    let inverse = object_inverse(&world);
    assert_eq!(inverse[0][0], 0.5);
    assert_eq!(inverse[1][1], 0.25);
    assert_eq!(inverse[0][3], -3.0);
    assert_eq!(inverse[3], [0.0, 0.0, 0.0, 1.0]);

    let mut projector = textured(1, 1);
    projector.look_at_2bc = true;
    let mut eye = IDENTITY;
    eye[1][3] = 3.0;
    assert!(projector.make_projection_matrix(Some([0.0, 3.0, 0.0]), eye, None));
    assert_eq!(projector.world_90[1], [0.0, 0.0, 0.0, 3.0]);
    assert_eq!(projector.world_90[0][..3], [0.0; 3]);
}
