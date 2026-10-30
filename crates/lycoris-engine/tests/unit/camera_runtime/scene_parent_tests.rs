use super::{AnimationValues, CameraMode, CameraSystem, SceneObject, TickInput};

/// CameraProcess_Animation 278B00: SetOneValue's camera stores reach the
/// active lens, and its nonzero return releases the slot before Run.
#[test]
fn set_one_value_stores_the_camera_lens_and_its_loop_count_ends_the_slot() {
    let mut system = CameraSystem::new();
    system.play_camera_animation(0x80, 0.0, 10.0, 1.0, [-1.0, -1.0]);
    let camera = AnimationValues {
        position: Some([1.0, 2.0, 3.0]),
        roll_214: Some(0.25),
        angle_260: Some(0.75),
        ..AnimationValues::default()
    };
    let mut input = TickInput {
        animation: Some([AnimationValues::default(), camera]),
        ..TickInput::default()
    };
    system.camera_process_animation(&input);
    assert_eq!(system.camera().position, [1.0, 2.0, 3.0]);
    assert_eq!(
        (system.lens().roll_214, system.lens().angle_260),
        (0.25, 0.75)
    );
    assert_eq!(system.animation_frames()[1], Some(1.0));
    input.animation = Some([
        AnimationValues::default(),
        AnimationValues {
            loop_count: 1,
            ..AnimationValues::default()
        },
    ]);
    system.camera_process_animation(&input);
    assert_eq!(system.mode(), CameraMode::None);
}

#[test]
fn native_parent_uses_the_target_base_and_keeps_its_pivot_out_of_the_child_origin() {
    let mut system = CameraSystem::new();
    let target = SceneObject {
        position: [100.0, -20.0, 300.0],
        pivot: [7.0, 8.0, 9.0, 1.0],
        basis: Some([[0.0, 0.0, 2.0], [0.0, 3.0, 0.0], [-4.0, 0.0, 0.0]]),
        scale: [4.0, 3.0, 2.0],
        posture: None,
    };
    system.select_target_object(Some(target), None, false);
    system.set_camera_position([1.0, 2.0, 3.0]);
    system.bind_camera_target(true).unwrap();
    let frame = system.frame(&TickInput::default()).unwrap();
    assert_eq!(frame.eye, [106.0, -14.0, 296.0]);
    assert_eq!(frame.target, [118.0, 4.0, 272.0]);
    assert_eq!(
        [frame.world[0][3], frame.world[1][3], frame.world[2][3]],
        frame.eye
    );
    assert_eq!(system.camera().position, [1.0, 2.0, 3.0]);
    system.bind_camera_target(false).unwrap();
    assert_eq!(
        system.frame(&TickInput::default()).unwrap().eye,
        [1.0, 2.0, 3.0]
    );
}

#[test]
fn authored_battle_pan_captures_the_subject_facing_and_retains_it_after_one_tick() {
    let mut system = CameraSystem::new();
    system.arm_capture(1.0);
    system.set_capture_offset([0.0, -100.0, 0.0], true);
    system.set_capture_posture([0.0; 3], false);
    system.set_camera_target_coefficient(1.0, 0.0);
    system.set_camera_position([-3.0, -203.0, 333.0]);
    system.bind_camera_target(true).unwrap();
    let world =
        crate::dynamics::root_matrix([0.0, std::f32::consts::FRAC_PI_2, 0.0], [100.0, 0.0, 200.0]);
    let input = TickInput {
        capture_source: Some(super::CapturedObject {
            world,
            ground_height: None,
        }),
        ..TickInput::default()
    };
    let frame = system.run(&input).unwrap();
    for (actual, expected) in frame.eye.into_iter().zip([433.0, -303.0, 203.0]) {
        assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
    }
    let retained = system.target().basis;
    let mut later = input;
    later.capture_source.as_mut().unwrap().world = crate::dynamics::IDENTITY;
    system.run(&later).unwrap();
    assert_eq!(
        system.target().basis,
        retained,
        "one-frame capture must retain subject facing"
    );
}

/// SetValue 2203F0 on CameraProcess_Animation's objects: SetPosture keeps
/// the raw quaternion (1AD910), SetScale (1AD9F0) keeps that posture, so
/// MakeMatrix rebuilds +D0 from both; a lane case replaces one lane of a
/// copy of +0x20 (220810). Lens fields stay a camera's own.
#[test]
fn set_value_rotates_the_camera_and_scales_the_target_from_their_own_posture() {
    use super::{SetValueSample, set_value_store};
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let quaternion = [0.0, 0.0, half, half];
    let mut camera = AnimationValues::default();
    let (posture, counted) = set_value_store(4, false, 0).unwrap();
    assert!(counted);
    assert!(camera.store(posture, SetValueSample::Quaternion(quaternion), 0));
    let (lane, _) = set_value_store(10, false, 0).unwrap();
    assert!(camera.store(lane, SetValueSample::Scalar(5.0), 1));
    assert!(!camera.store(lane, SetValueSample::Vector([1.0; 3]), 0));
    assert!(set_value_store(16, true, 0).is_err());
    let mut object = SceneObject::default();
    camera.apply(&mut object, None);
    let rows = crate::dynamics::quaternion_rows(quaternion, [0.0; 3]);
    let rotated: [[f32; 3]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|column| rows[row][column]));
    assert_eq!(object.position, [0.0, 5.0, 0.0]);
    assert_eq!(object.basis, Some(rotated));

    let (scale, counted) = set_value_store(7, true, 0).unwrap();
    assert!(!counted);
    let mut target = AnimationValues::default();
    assert!(target.store(scale, SetValueSample::Vector([2.0, 3.0, 4.0]), 0));
    let mut node = SceneObject {
        posture: Some(quaternion),
        ..SceneObject::default()
    };
    target.apply(&mut node, None);
    let scaled: [[f32; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|column| rows[row][column] * [2.0, 3.0, 4.0][column])
    });
    assert_eq!(node.basis, Some(scaled));
}

/// BackGroundProcess's SetValues (2721F8) run after CameraProcess made the
/// look-at matrix (27910C): the eye stays CameraProcess's, MakeCameraMatrix
/// projects with the stored +0x260, and the stored position carries into
/// the next Run.
#[test]
fn background_set_values_reach_the_projection_and_the_next_run() {
    let mut system = CameraSystem::new();
    system.set_camera_position([0.0, 0.0, 0.0]);
    system.set_target_position([0.0, 0.0, 100.0]);
    let camera = AnimationValues {
        position: Some([0.0, 0.0, -50.0]),
        angle_260: Some(1.0),
        ..AnimationValues::default()
    };
    let input = TickInput {
        background: Some([AnimationValues::default(), camera]),
        ..TickInput::default()
    };
    let frame = system.run(&input).unwrap();
    assert_eq!(frame.eye, [0.0, 0.0, 0.0]);
    assert_eq!(frame.angle_260, 1.0);
    assert_eq!(system.camera().position, [0.0, 0.0, -50.0]);
    let next = system.run(&TickInput::default()).unwrap();
    assert_eq!(next.eye, [0.0, 0.0, -50.0]);
}

/// SetValue 2203F0's stores outside the object: types 12/13 fill the SAF
/// controller's +0x20 scratch and 19-21 its +0x4C, 79/80 gpLightManager's
/// ambient clamped at 0 (2219A0), 82/84 the active camera's FOGCOL bytes
/// (221C18, 221D60) and 86 its far rate. A fog store SetWldFog came after
/// stands only where SetWldFog has no writer for the field.
#[test]
fn set_value_stores_reach_the_controller_the_light_manager_and_the_fog() {
    use super::{CameraFogStores, SetValueSample as V, set_value_lane, set_value_store};
    let mut values = AnimationValues::default();
    for (type_id, sample, lane) in [
        (12, V::Scalar(0.5), 0),
        (13, V::Scalar(0.25), 1),
        (20, V::Scalar(3.0), 0),
        (79, V::Vector([-1.0, 0.5, 2.0]), 0),
        (80, V::Scalar(0.75), 3),
        (82, V::Vector([0.5, 2.0, -1.0]), 0),
        (84, V::Scalar(0.1), 1),
        (86, V::Scalar(0.9), 0),
    ] {
        let (store, _) = set_value_store(type_id, true, 0).unwrap();
        set_value_lane(type_id, lane).unwrap();
        assert!(values.store(store, sample, lane));
    }
    assert_eq!(values.controller.euler_20, [Some(0.5), Some(0.25), None]);
    assert!(values.controller.euler_input().is_err());
    assert_eq!(values.controller.roll_4c, Some(3.0));
    assert_eq!(
        values.ambient_310,
        [Some(0.0), Some(0.5), Some(2.0), Some(0.75)]
    );
    assert_eq!(values.fog.colour_540, [Some(127), Some(25), Some(0)]);
    assert_eq!(values.fog.far_rate_550, Some(0.9));
    assert!(set_value_lane(12, 6).is_err());
    let stores = CameraFogStores {
        before_wld_fog: values.fog,
        ..CameraFogStores::default()
    };
    assert_eq!(stores.standing(true, false, false).colour_540, [None; 3]);
    assert_eq!(stores.standing(false, false, true).far_rate_550, None);
    assert_eq!(
        stores
            .standing(false, false, false)
            .colour_word(0x00ff_ffff),
        0x0000_197f
    );
}

/// SetValue cases that store CCamera fields MakeCameraMatrix reads: 237's
/// -v at +0x288 and 2v at +0x290 (226DB8), 243's alpha packed into +0x298's
/// top byte (2271D4), 277's bytes over +0x3DC..+0x3DF (+0x3DD the near-plane
/// flag, +0x3DE the distance tracking); 101 lands in a matrix CCamera::Run
/// rewrites, and 113 branches on unwritten heap.
#[test]
fn camera_field_stores_reach_the_lens_and_its_packed_words() {
    use super::{CameraLens, SetValueSample as V, set_value_store};
    let mut values = AnimationValues::default();
    for (type_id, sample) in [
        (237, V::Scalar(3.0)),
        (243, V::Scalar(1.0)),
        (277, V::Scalar(f32::from_bits(0x0001_0100))),
        (101, V::Scalar(9.0)),
    ] {
        let (store, _) = set_value_store(type_id, false, 0).unwrap();
        assert!(values.store(store, sample, 0));
    }
    let mut lens = CameraLens::default();
    lens.viewport_290[2] = f32::from_bits(0x1234_5678);
    let mut object = SceneObject::default();
    values.apply(&mut object, Some(&mut lens));
    assert_eq!(lens.centre_288, Some(-3.0));
    assert_eq!(lens.viewport_290[0], 6.0);
    assert_eq!(lens.viewport_290[2].to_bits(), 0x8034_5678);
    assert_eq!(lens.flag_3dd, 1);
    assert!(lens.track_3de);
    assert!(set_value_store(113, false, 0).is_err());
}

/// SetValue type 25 on a target and type 26 store +0x208 (220D88, 220E1C);
/// type 26 marks the controller's +0x60 when +0x208 is not the next frame's
/// object (220E00..220E0C), and SetValues samples the marked object's later
/// entries, or an objectless one while unmarked, at the truncated frame
/// (2201D8..2201F4); any other entry clears the mark (220210).
#[test]
fn type_26_marks_its_object_for_the_truncated_frame() {
    use super::{ObjectParent, SetValueSample as V, SetValueStore, SetValuesMark, set_value_store};
    assert_eq!(
        set_value_store(25, true, 0).unwrap().0,
        SetValueStore::Parent208
    );
    let (store, counted) = set_value_store(26, true, 0).unwrap();
    assert_eq!(store, SetValueStore::Parent208Marked);
    assert!(counted);
    assert!(set_value_store(27, false, 0).is_err());
    let node = *b"Node01\0\0\0\0\0\0\0\0\0\0";
    let other = *b"Other\0\0\0\0\0\0\0\0\0\0\0";
    let mut values = AnimationValues::default();
    let sample = V::NodeFrames {
        now: Some(node),
        next: Some(other),
    };
    assert!(values.store(store, sample, 0));
    assert_eq!(values.parent_208, Some(node));
    let mut mark = SetValuesMark::default();
    assert_eq!(mark.entry_frame(None, 2.75), 2.0);
    assert_eq!(mark.entry_frame(Some(node), 2.75), 2.75);
    mark.store_type_26(node, ObjectParent::Node(other), Some(other));
    assert_eq!(mark.entry_frame(Some(node), 2.75), 2.75);
    mark.store_type_26(node, ObjectParent::None, Some(other));
    assert_eq!(mark.entry_frame(Some(node), 2.75), 2.0);
    assert_eq!(mark.entry_frame(Some(other), 2.75), 2.75);
    assert_eq!(mark.entry_frame(Some(node), 2.75), 2.75);
}

/// The target's +0x208 node (type 25, 220D88): its MakeMatrix +0xD0 is the
/// node's times its own (1CEBF0), so the look-at point follows the node,
/// until SetCameraTarget clears +0x208 (27A0EC).
#[test]
fn a_target_node_parent_moves_the_looked_at_point() {
    let mut system = CameraSystem::new();
    let before = system.frame(&TickInput::default()).unwrap();
    system.set_target_node_parent(Some(SceneObject {
        position: [0.0, 50.0, 0.0],
        ..SceneObject::default()
    }));
    let after = system.frame(&TickInput::default()).unwrap();
    assert_eq!(
        after.target,
        [before.target[0], before.target[1] + 50.0, before.target[2]]
    );
    system.set_camera_target(None);
    let cleared = system.frame(&TickInput::default()).unwrap();
    assert_eq!(cleared.target, before.target);
}

/// 277/278 lay the float's low byte over +0x3DC: nonzero skips the camera's
/// SetRenderingContext (1B4BD4), whose GS state the port does not keep.
#[test]
fn a_nonzero_context_byte_is_refused() {
    use super::{SetValueSample as V, set_value_sample_refusal};
    assert!(set_value_sample_refusal(277, V::Scalar(f32::from_bits(0x3f80_0001))).is_err());
    assert!(set_value_sample_refusal(278, V::Scalar(f32::from_bits(0x0001_0100))).is_ok());
}
