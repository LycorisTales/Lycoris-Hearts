use super::*;
use crate::{
    actors::CreateOutcome,
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

#[test]
fn vector_and_character_captures_keep_native_pitch_axis_and_world_frame() -> io::Result<()> {
    use crate::{
        movement::RotateCapture,
        placement::{AttachedTransform, Attachment, Vector3},
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(vector) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let CreateOutcome::Created(character) = world.actors.create(8, 0, None, 0)? else {
        unreachable!()
    };
    let CreateOutcome::Created(target) = world.actors.create(9, 0, None, 0)? else {
        unreachable!()
    };
    let source = [10.0, 20.0, 30.0];
    let point = [20.0, 0.0, 50.0];
    for id in [vector, character] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.placement.position = Vector3::new(source[0], source[1], source[2]);
    }
    world.actors.get_mut(target).unwrap().placement.position =
        Vector3::new(point[0], point[1], point[2]);
    world.actors.get_mut(vector).unwrap().rotate.arm(
        RotateCapture::Vector(point),
        20.0,
        3,
        Posture::default(),
        Posture::default(),
    );
    world.actors.get_mut(character).unwrap().rotate.arm(
        RotateCapture::Character {
            character: 9,
            variant: 0,
            offset: [0.0; 3],
            copy_posture: false,
        },
        20.0,
        3,
        Posture::default(),
        Posture::default(),
    );
    let vector_target = world.resolve_rotate_target(vector).unwrap();
    let character_target = world.resolve_rotate_target(character).unwrap();
    let expected = crate::movement::look_at(source, point);
    assert!((vector_target.pitch - expected.0).abs() < 1e-6);
    assert!((vector_target.yaw - expected.1).abs() < 1e-6);
    assert_eq!(vector_target, character_target);
    world.rotate_stage(1.0);
    let pitched = world.actors.get(vector).unwrap().local_posture();
    assert!(pitched.pitch > 0.0);
    assert!(
        (pitched.pitch - world.actors.get(character).unwrap().local_posture().pitch).abs() < 1e-6
    );

    // The same literal vector with only the yaw gate must keep level.
    let actor = world.actors.get_mut(vector).unwrap();
    actor.rotate.arm(
        RotateCapture::Vector(point),
        20.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    world.rotate_stage(1.0);
    assert!(world.actors.get(vector).unwrap().rotate.target.pitch.abs() < 1e-6);

    let actor = world.actors.get_mut(vector).unwrap();
    let local = crate::placement::Placement::default();
    actor.attachment = Some(Attachment::CharacterBone {
        parent: character,
        bone: [0; 16],
        transform: AttachedTransform {
            local,
            world: actor.placement,
            resolved: true,
            local_written: false,
            keep_world: false,
        },
    });
    actor.rotate.arm(
        RotateCapture::Vector(point),
        20.0,
        3,
        Posture::default(),
        Posture::default(),
    );
    assert_eq!(world.resolve_rotate_target(vector).unwrap(), vector_target);
    Ok(())
}

#[test]
fn hermite_world_state_restore_replays_the_same_future_turn() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.rotate.arm(
        crate::movement::RotateCapture::Posture(Posture::from_yaw(2.0)),
        1.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    actor.rotate.set_resolved_target(Posture::from_yaw(2.0));
    actor.rotate.timed_hermite(8.0);
    world.rotate_stage(1.0);
    world.rotate_stage(1.0);
    let state = crate::checkpoint::WorldState::capture(&world);
    world.rotate_stage(1.0);
    world.rotate_stage(1.0);
    let expected = world.actors.get(id).unwrap().rotate.clone();
    state.restore(&mut world)?;
    world.rotate_stage(1.0);
    world.rotate_stage(1.0);
    assert_eq!(world.actors.get(id).unwrap().rotate, expected);
    for _ in 0..12 {
        world.rotate_stage(1.0);
    }
    assert!(
        !world.actors.get(id).unwrap().status_bit1,
        "the native rotation wait releases on completion"
    );
    Ok(())
}

#[test]
fn normal_turn_holds_script_wait_until_facing_target() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.rotate.arm(
        crate::movement::RotateCapture::Posture(Posture::from_yaw(2.0)),
        -1.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    world.rotate_stage(1.0);
    assert!(world.actors.get(id).unwrap().status_bit1);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..60 {
        world.rotate_stage(1.0);
    }
    assert!(!world.actors.get(id).unwrap().status_bit1);
    checkpoint.restore(&mut world)?;
    assert!(world.actors.get(id).unwrap().status_bit1);
    Ok(())
}

#[test]
fn clone_option_skips_its_clock_even_in_a_lower_slot_than_master() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(clone_id) = world.actors.create(2, 0, None, 0)? else {
        panic!("clone actor creation refused");
    };
    let CreateOutcome::Created(master_id) = world.actors.create(1, 0, None, 0)? else {
        panic!("master actor creation refused");
    };
    {
        let clone = world.actors.get_mut(clone_id).unwrap();
        clone.data_attached = true;
        clone.clone_of = Some(master_id);
        clone.head_look.flags = look_flags::IK_ENABLED | look_flags::EASE;
        clone.head_look.current = [0.1, -0.2];
        clone.head_look.counters = [8.0, 9.0];
        clone.placement.position.x = 27.0;
    }
    {
        let master = world.actors.get_mut(master_id).unwrap();
        master.data_attached = true;
        master.head_look.flags = look_flags::IK_ENABLED | look_flags::EASE;
        master.head_look.target = [0.3, 0.4];
        master.head_look.previous = [0.3, 0.4];
        master.head_look.counters = [0.0, 0.0];
    }
    world.head_look_stage(&mut NoAssets, 1.0)?;
    world.head_look_stage(&mut NoAssets, 1.0)?;
    let master = world.actors.get(master_id).unwrap();
    let clone = world.actors.get(clone_id).unwrap();
    assert_eq!(master.head_look.counters, [2.0, 2.0]);
    assert_ne!(master.head_look.current, [0.0, 0.0]);
    assert_eq!(clone.head_look.counters, [8.0, 9.0]);
    assert_eq!(clone.head_look.current, [0.1, -0.2]);
    assert_eq!(clone.placement.position.x, 27.0);
    Ok(())
}

#[test]
fn clone_copied_head_chain_survives_world_state_restore() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(master_id) = world.actors.create(1, 0, None, 0)? else {
        panic!("master actor creation refused");
    };
    let CreateOutcome::Created(clone_id) = world.actors.create(2, 0, None, 0)? else {
        panic!("clone actor creation refused");
    };
    world.actors.get_mut(clone_id).unwrap().clone_of = Some(master_id);
    let master_chain = [ChainJoint {
        node: 7,
        rotation: [0.0, 0.1, 0.0, 0.994_987_4],
    }];
    let clone_chain = [ChainJoint {
        node: 23,
        rotation: [0.0, 0.0, 0.0, 1.0],
    }];
    let master_output = crate::head_look::HeadLookOutput::new();
    world
        .actors
        .get_mut(clone_id)
        .unwrap()
        .head_look_output
        .copy_master_chain(&master_chain, &master_output, &clone_chain)?;
    let before = world
        .actors
        .get(clone_id)
        .unwrap()
        .head_look_output
        .joints()
        .to_vec();
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.actors.get_mut(clone_id).unwrap().head_look_output =
        crate::head_look::HeadLookOutput::new();
    assert!(
        world
            .actors
            .get(clone_id)
            .unwrap()
            .head_look_output
            .joints()
            .is_empty()
    );
    saved.restore(&mut world)?;
    assert_eq!(
        world
            .actors
            .get(clone_id)
            .unwrap()
            .head_look_output
            .joints(),
        before
    );
    Ok(())
}

#[test]
fn active_local_dynamics_collision_stops_before_rig_advance() -> io::Result<()> {
    use crate::dynamics::{self, tables};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(8, 0, None, 0)? else {
        panic!("actor creation refused");
    };
    let channels = [dynamics::NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: dynamics::IDENTITY,
        runtime_root: false,
    }; 2];
    let skeleton = dynamics::Skeleton::new(&channels, &[None, Some(0)], dynamics::IDENTITY)?;
    let joint = |node, links| tables::JointSpec {
        node,
        constraint: None,
        mass: 1.0,
        radius: 1.0,
        motion_rate: 0.0,
        drag: 0.1,
        rest_rate: 0.0,
        fixed: false,
        flags: 0,
        link_count: links,
    };
    let spec = tables::ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.0; 3],
        joints: vec![joint(0, 1), joint(1, 0)],
        links: vec![tables::LinkSpec {
            source: 0,
            target: 1,
            stiffness: 1.0,
            radius: 1.0,
            trim_start: 0.0,
            trim_end: 0.0,
            kind: 0,
            flags: tables::link_flags::COLLISION | tables::link_flags::LOCAL_SPACE,
            offset: [0.0; 3],
            scale: [1.0; 3],
        }],
        collisions: vec![tables::ColliderSpec {
            node: 0,
            kind: tables::ColliderKind::Sphere { radius: 1.0 },
            friction: 0.0,
        }],
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let rig = dynamics::Rig::new(vec![spec], skeleton, None)?;
    assert_eq!(rig.active_managers(), 1);
    let actor = world.actors.get_mut(id).unwrap();
    actor.dynamics = Some(Box::new(super::super::DynamicsRig::new(
        rig,
        vec![[0; crate::animation_driver::TRACK_NAME_BYTES]; 2],
    )));
    actor.dynamics_asked = true;
    let error = world.dynamics_stage(&mut NoAssets, 1.0).unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .unwrap();
    assert_eq!(fault.finding, "AM14");
    assert!(fault.form.contains("local collision link"));
    assert_eq!(world.actors.get(id).unwrap().dynamics_applied, 0);
    Ok(())
}

#[test]
fn auto_rate_scale_feeds_dynamics_without_a_clip_track() -> io::Result<()> {
    use crate::dynamics;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(8, 0, None, 0)? else {
        panic!("actor creation refused");
    };
    let channels = [dynamics::NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: dynamics::IDENTITY,
        runtime_root: false,
    }; 2];
    let skeleton = dynamics::Skeleton::new(&channels, &[None, Some(0)], dynamics::IDENTITY)?;
    let rig = dynamics::Rig::new(Vec::new(), skeleton, None)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.dynamics = Some(Box::new(super::super::DynamicsRig::new(
        rig,
        vec![[0; crate::animation_driver::TRACK_NAME_BYTES]; 2],
    )));
    actor.dynamics_asked = true;
    actor
        .animation
        .applied
        .prepare_nodes(&[[0; 16]; 2], &channels)?;
    actor.auto_rate.sync_node_scale_value(1, [1.0; 3]);
    assert!(
        actor
            .auto_rate
            .play_scale_nodes(&[1], 0, 0.0, Some([1.0; 3]), [2.0; 3])
    );
    assert!(actor.animation.set_node_scale(1, [2.0; 3]));
    assert!(actor.animation.clip.is_none());
    world.dynamics_stage(&mut NoAssets, 1.0)?;
    let actor = world.actors.get_mut(id).unwrap();
    let world_matrix = actor.dynamics.as_mut().unwrap().rig.skeleton_mut().world(1);
    assert_eq!(
        world_matrix[0][0], 2.0,
        "post-AutoRate local scale must enter the dynamics hierarchy"
    );
    Ok(())
}
#[test]
fn random_eye_mode_needs_shared_rng_only_after_native_binding() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor creation refused");
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .head_look
        .eye
        .set_eye_move_type(1);
    // A script request alone cannot create the option+0x331/eye+0x24 gate.
    world.eye_control_stage(None)?;
    {
        world.actors.get_mut(id).unwrap().data_attached = true;
        let eye = &mut world.actors.get_mut(id).unwrap().head_look.eye;
        eye.enabled = true;
        eye.bound = true;
        eye.bound_node = Some(0);
        eye.model_morph_object = Some(crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 0,
        });
    }
    let error = world.eye_control_stage(None).unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .unwrap();
    assert_eq!(fault.finding, "AM13");
    assert!(fault.form.contains("shared session RNG unavailable"));
    let mut random = crate::rng::EngineRandom::from_seed(17);
    world.eye_control_stage(Some(&mut random))?;
    Ok(())
}

#[test]
fn clone_copies_master_eye_pair_to_own_polygon_without_processing_eye() -> io::Result<()> {
    use crate::animation_colour::ColourObjectId;
    use crate::head_look::eye::EyeUvOutput;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(master) = world.actors.create(7, 0, None, 0)? else {
        panic!("master creation refused");
    };
    {
        let actor = world.actors.get_mut(master).unwrap();
        actor.data_attached = true;
        let eye = &mut actor.head_look.eye;
        eye.binding_initialized = true;
        eye.enabled = true;
        eye.bound = true;
        eye.bound_node = Some(0);
        eye.model_morph_node = Some(0);
        eye.model_morph_object = Some(ColourObjectId {
            tree_offset: 0x100,
            node: 4,
        });
        eye.shift = [0.25, -0.125];
    }
    let crate::actors::CloneOutcome::Created(clone) = world.actors.create_clone(master, 0, 1, 0)?
    else {
        panic!("clone creation refused");
    };
    world.actors.get_mut(clone).unwrap().head_look.eye.shift = [0.9, 0.8];
    world.eye_control_stage(None)?;
    let expected = Some(EyeUvOutput {
        object: ColourObjectId {
            tree_offset: 0x100,
            node: 4,
        },
        pair: [0.25, -0.125],
    });
    assert_eq!(world.actors.get(master).unwrap().eye_uv_output, expected);
    assert_eq!(world.actors.get(clone).unwrap().eye_uv_output, expected);
    assert_eq!(
        world.actors.get(clone).unwrap().head_look.eye.shift,
        [0.9, 0.8],
        "native clone writes polygon+0x7D0/7D4, not its EyeControl+0x18/1C"
    );
    Ok(())
}

fn turning_actor(world: &mut World, number: u32, limit: Option<f32>) -> ActorId {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0).unwrap() else {
        panic!("actor creation refused");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.movement_angle_limit = limit;
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(std::f32::consts::PI));
    actor.rotate.set_speed_limit(0.25, 0.0, None);
    actor.animation.root_delta = [2.0, 3.0, 4.0];
    actor.anim.set_root_delta([2.0, 3.0, 4.0]);
    id
}

/// USA0029F49C..F574 uses the angle AFTER interpolation and clears the
/// character displacement only. The source animation keeps progressing.
#[test]
fn rotation_blocks_displacement_until_the_remaining_angle_is_below_rcad() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let hero = turning_actor(&mut world, 1, Some(1.0));
    world.rotate_stage(1.0);
    let actor = world.actors.get(hero).unwrap();
    assert_ne!(actor.rotate.current.yaw, 0.0);
    assert_eq!(actor.animation.root_delta, [0.0; 3]);
    assert_eq!(actor.anim.root_delta(), [2.0, 3.0, 4.0]);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    // Start just outside the threshold; THIS Run turns inside it.
    let actor = world.actors.get_mut(hero).unwrap();
    actor.rotate.set_chara_posture(Posture::from_yaw(0.0));
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(1.1));
    actor.rotate.set_speed_limit(0.25, 0.0, None);
    actor.animation.root_delta = [2.0, 3.0, 4.0];
    world.rotate_stage(1.0);
    assert_eq!(
        world.actors.get(hero).unwrap().animation.root_delta,
        [2.0, 3.0, 4.0]
    );
    // Restoring in the blocked portion reproduces the following turn.
    checkpoint.restore(&mut world).unwrap();
    world.rotate_stage(1.0);
    let expected = world.actors.get(hero).unwrap().clone();
    checkpoint.restore(&mut world).unwrap();
    world.rotate_stage(1.0);
    let restored = world.actors.get(hero).unwrap();
    assert_eq!(restored.rotate, expected.rotate);
    assert_eq!(restored.animation.root_delta, expected.animation.root_delta);
    assert_eq!(restored.movement_angle_limit, Some(1.0));
}

/// The strict c.lt.s also blocks equality/unordered, while a null RCAD
/// skips the test. State zero still passes through the native tail.
#[test]
fn rotation_movement_gate_preserves_native_zero_equal_and_missing_limits() {
    for (limit, expected) in [
        (None, [2.0, 3.0, 4.0]),
        (Some(std::f32::consts::PI), [0.0; 3]),
        (Some(f32::NAN), [0.0; 3]),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let hero = turning_actor(&mut world, 1, limit);
        world
            .actors
            .get_mut(hero)
            .unwrap()
            .rotate
            .set_speed_limit(0.0, 0.0, None);
        world.rotate_stage(1.0);
        assert_eq!(
            world.actors.get(hero).unwrap().animation.root_delta,
            expected
        );
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let hero = turning_actor(&mut world, 1, Some(0.0));
    world.actors.get_mut(hero).unwrap().rotate.reset();
    world.rotate_stage(1.0);
    assert_eq!(
        world.actors.get(hero).unwrap().animation.root_delta,
        [0.0; 3]
    );
}

/// +0x50 points to a clone master. A master's absent RCAD does not fall
/// back to the clone's own facts (USA0029F534..F558).
#[test]
fn rotation_movement_gate_uses_the_clone_master_record() {
    for master_limit in [Some(0.1), None] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let master = turning_actor(&mut world, 1, master_limit);
        let clone = turning_actor(&mut world, 2, Some(0.0));
        world.actors.get_mut(clone).unwrap().clone_of = Some(master);
        world.rotate_stage(1.0);
        assert_eq!(
            world.actors.get(clone).unwrap().animation.root_delta,
            if master_limit.is_some() {
                [0.0; 3]
            } else {
                [2.0, 3.0, 4.0]
            }
        );
    }
}

#[test]
fn floor_correction_keeps_animation_root_velocity_local() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    world.field_active = true;
    let actor = world
        .actors
        .get_mut(hero)
        .ok_or_else(|| io::Error::other("hero missing"))?;
    // At yaw -pi/2, the animation-local forward velocity is world left.
    // Collision owns the world differential; CharacterAnim retains the
    // local value because the next clip's blend ramp consumes it locally.
    actor.placement.posture.yaw = -std::f32::consts::FRAC_PI_2;
    actor.animation.root_delta = [-8.0, 0.0, 0.0];
    actor.animation.root_delta_world_space = true;
    actor.anim.set_root_delta([0.0, 0.0, 8.0]);

    world.floor_stage(&mut NoAssets, 1.0)?;

    let actor = world
        .actors
        .get(hero)
        .ok_or_else(|| io::Error::other("hero missing after collision"))?;
    assert_eq!(actor.animation.root_delta, [-8.0, 0.0, 0.0]);
    assert!(actor.animation.root_delta_world_space);
    assert_eq!(actor.anim.root_delta(), [0.0, 0.0, 8.0]);
    Ok(())
}

fn native_collision_actor(
    world: &mut World,
    number: u32,
    x: f32,
    priority: i8,
) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other("collision actor creation refused"));
    };
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("collision actor missing"))?;
    actor.data_attached = true;
    actor.collision_present = true;
    actor.render.differential_motion = true;
    actor.run_priority = priority;
    actor.placement.position.x = x;
    actor.floor.attribute = 1;
    actor.floor.landscape_follow = false;
    actor.camera_walk = Some(crate::character_display::CharacterWalk {
        height: 10.0,
        radius: 2.0,
        half_x: 0.0,
        half_z: 0.0,
        kind: 1,
        centre_x: 0.0,
        centre_z: 0.0,
    });
    Ok(id)
}

#[test]
fn live_battle_floor_mode_probes_above_terrain_and_publishes_complete_native_state()
-> io::Result<()> {
    use crate::world::fall_ground::{BackgroundPayload, BackgroundWrite, NativeHeight};
    #[derive(Default)]
    struct Ground {
        casts: Vec<[f32; 3]>,
    }
    impl EventAssets for Ground {
        fn prepared_ground_admission(
            &mut self,
            binding: crate::world::fall_ground::GroundBinding,
        ) -> io::Result<crate::world::fall_ground::GroundAdmission> {
            Ok(crate::world::fall_ground::GroundAdmission::Enabled {
                resource: binding.resource.unwrap(),
                geometry_digest: [7; 32],
            })
        }
        fn native_ground_height(
            &mut self,
            _: Option<u32>,
            point: [f32; 3],
        ) -> io::Result<Option<NativeHeight>> {
            self.casts.push(point);
            // A native normal surface may lie up to250 above queryY=Y-28.
            let mut payload = BackgroundPayload::reset(point[1] - 28.0 > 250.0);
            if payload.accepted() {
                payload.words_1430_145f[0] = 0x0300_0001;
                payload.words_1430_145f[7] = 0x1234_5678;
            }
            Ok(Some(NativeHeight {
                // Native normal-query miss preserves the supplied Y.
                height: if payload.accepted() { 0.0 } else { point[1] },
                cache_write: BackgroundWrite::Replace(payload),
                source: None,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let resource = crate::world::MapResource {
        map: 241,
        serial: 1,
        disk: None,
    };
    world.map.displayed = Some(241);
    world.map.slots = crate::background::BackgroundSlots::from_slots(std::array::from_fn(|slot| {
        crate::background::BackgroundSlot {
            map: if slot == 0 { 241 } else { 0 },
            status: if slot == 0 { 0x40 } else { 0 },
            flags: 0,
            resource: (slot == 0).then_some(resource),
        }
    }));
    // This synthetic terrain fixture has an explicit null RBAD attachment.
    // Collision still reads the attached primary background phase owner.
    crate::world::background_global::attach_owner(
        &mut world.map.background_globals,
        resource,
        &crate::world::background_global::PreparedRbad::Absent,
    )?;
    let actor = native_collision_actor(&mut world, 1008, 12.0, 0)?;
    {
        let actor = world.actors.get_mut(actor).unwrap();
        actor.placement.position.y = 300.0;
        actor.floor.attribute = 2;
        actor.floor.landscape_follow = true;
        actor.animation.root_delta = [0.0; 3];
    }
    let mut field = Ground::default();
    world.floor_stage_selected_mode(
        &mut field,
        1.0,
        Some(actor),
        &mut CollisionFrame::default(),
        false,
    )?;
    assert_eq!(
        world.actors.get(actor).unwrap().animation.root_delta[1],
        0.0
    );
    assert!(field.casts.iter().all(|point| point[1] == 300.0));
    let mut battle = Ground::default();
    world.floor_stage_selected_mode(
        &mut battle,
        1.0,
        Some(actor),
        &mut CollisionFrame::default(),
        true,
    )?;
    let actor = world.actors.get(actor).unwrap();
    assert_eq!(battle.casts, [[12.0, 100.0, 0.0]]);
    assert_eq!(actor.animation.root_delta[1], -300.0);
    assert_eq!(actor.floor.previous_velocity[1], -300.0);
    assert_eq!(actor.floor.battle.accepted.payload[7], 0x1234_5678);
    assert_eq!(actor.floor.group, 3);
    assert_eq!(
        world.background_query.payload.unwrap().words_1430_145f[7],
        0x1234_5678
    );
    Ok(())
}

#[test]
fn collision_first_setting_precedes_null_class_but_clears_only_present_touched_rows()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let without_class = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let with_class = native_collision_actor(&mut world, 2, 10.0, 0)?;
    world
        .actors
        .get_mut(without_class)
        .unwrap()
        .collision_present = false;
    for id in [without_class, with_class] {
        world.actors.get_mut(id).unwrap().floor.touched = true;
    }
    let mut frame = CollisionFrame::default();
    // USA2A2520 runs FirstSetting before row2594/null branch26F8. Null
    // class skips reciprocal/query work but still owns the cache boundary.
    world.floor_stage_selected(&mut NoAssets, 0.0, Some(without_class), &mut frame)?;
    assert!(frame.initialized);
    assert_eq!(world.subsystems.ground_casts, 0);
    assert_eq!(frame.candidates.len(), 1);
    assert_eq!(frame.candidates[0].slot, usize::from(with_class.index));
    assert!(!world.actors.get(with_class).unwrap().floor.touched);
    assert!(world.actors.get(without_class).unwrap().floor.touched);
    world.actors.get_mut(with_class).unwrap().floor.touched = true;
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(with_class), &mut frame)?;
    assert!(
        world.actors.get(with_class).unwrap().floor.touched,
        "a later Collision call must not clear FirstSetting's shared touched rows again"
    );
    Ok(())
}

#[test]
fn collision_refreshes_previous_geometry_without_repeating_initial_visibility_admission()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let follower = native_collision_actor(&mut world, 2, 10.0, 0)?;
    let mut frame = CollisionFrame::default();
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(hero), &mut frame)?;
    let actor = world.actors.get_mut(hero).unwrap();
    actor.placement.position.x = 6.0;
    actor.render.no_render = true;
    actor.floor.attribute = 0;
    world.actors.get_mut(follower).unwrap().animation.root_delta = [-1.0, 0.0, 0.0];
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(follower), &mut frame)?;
    let cached = frame
        .candidates
        .iter()
        .find(|row| row.slot == usize::from(hero.index))
        .unwrap();
    assert_eq!(cached.centre, [6.0, 0.0, 0.0]);
    assert_eq!(
        world.actors.get(follower).unwrap().animation.root_delta,
        [0.0; 3]
    );
    assert!(world.actors.get(follower).unwrap().floor.touched);
    Ok(())
}

#[test]
fn native_actor_walk_reflects_prior_priority_actor_before_later_collision_and_preserves_touch()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // Slot0 runs second. The native priority list, rather than slot order,
    // owns both the completed pose and the previous collider cache edge.
    let follower = native_collision_actor(&mut world, 2, 10.0, 2)?;
    let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let last = native_collision_actor(&mut world, 3, 50.0, 3)?;
    for (id, step) in [(hero, 6.0), (follower, -1.0)] {
        world.actors.get_mut(id).unwrap().movement.straight_move(
            crate::movement::straight_set_param([step, 0.0, 0.0, 1.0], None, None, None, 100.0),
        );
    }
    world.run_character_motion_walk(&mut NoAssets, 1.0, None)?;
    assert_eq!(world.actors.get(hero).unwrap().placement.position.x, 6.0);
    assert_eq!(
        world.actors.get(follower).unwrap().placement.position.x,
        10.0,
        "slot0 sees the hero's reflected x6 collider; x9 would overlap it"
    );
    assert!(
        world.actors.get(follower).unwrap().floor.touched,
        "last character's Collision must not repeat FirstSetting"
    );
    assert_eq!(world.actors.get(last).unwrap().placement.position.x, 50.0);
    assert!(!world.actors.manager_run_active());
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.run_character_motion_walk(&mut NoAssets, 1.0, None)?;
    let future = world.seeded_digest("native actor walk".into());
    saved.restore(&mut world)?;
    world.run_character_motion_walk(&mut NoAssets, 1.0, None)?;
    assert_eq!(world.seeded_digest("native actor walk".into()), future);
    Ok(())
}

#[test]
fn native_actor_walk_failure_keeps_completed_prior_pose_and_terminal_cursor() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let first = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let failing = native_collision_actor(&mut world, 2, 100.0, 1)?;
    world.actors.get_mut(first).unwrap().movement.straight_move(
        crate::movement::straight_set_param([6.0, 0.0, 0.0, 1.0], None, None, None, 100.0),
    );
    let actor = world.actors.get_mut(failing).unwrap();
    actor.fall = Some(crate::fall_control::FallController::fresh());
    actor.option_qualified = false;
    let error = world
        .run_character_motion_walk(&mut NoAssets, 1.0, None)
        .unwrap_err();
    assert!(error.to_string().contains("SettingCharacter facts"));
    assert_eq!(world.actors.get(first).unwrap().placement.position.x, 6.0);
    assert!(world.actors.manager_run_active());
    let saved = crate::checkpoint::WorldState::capture(&world);
    let failed = world.seeded_digest("failed native actor walk".into());
    assert!(
        world
            .run_character_motion_walk(&mut NoAssets, 1.0, None)
            .is_err()
    );
    assert_eq!(
        world.seeded_digest("failed native actor walk".into()),
        failed
    );
    saved.restore(&mut world)?;
    assert!(
        world
            .run_character_motion_walk(&mut NoAssets, 1.0, None)
            .is_err()
    );
    assert_eq!(
        world.seeded_digest("failed native actor walk".into()),
        failed
    );
    Ok(())
}

#[test]
fn native_actor_walk_option_rng_follows_actor_priority() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let later_slot0 = native_collision_actor(&mut world, 1, 0.0, 2)?;
    let earlier_slot1 = native_collision_actor(&mut world, 2, 100.0, 0)?;
    for id in [later_slot0, earlier_slot1] {
        let eye = &mut world.actors.get_mut(id).unwrap().head_look.eye;
        eye.binding_initialized = true;
        eye.enabled = true;
        eye.bound = true;
        eye.bound_node = Some(0);
        eye.model_morph_node = Some(0);
        eye.model_morph_object = Some(crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 0,
        });
        // Around always draws magnitudes and signs; Normal may legitimately
        // leave both eyes unchanged after its probabilistic trigger draws.
        eye.set_eye_move_type(2);
    }
    // The USA Option process draws the shared Knuth stream at29CEB8 in each
    // completed character turn. Use the native eye controller directly as an
    // independent reference for the priority1-before-slot0 sequence.
    let mut expected_random = crate::rng::EngineRandom::from_seed(17);
    let mut expected_first = world
        .actors
        .get(earlier_slot1)
        .unwrap()
        .head_look
        .eye
        .clone();
    let mut expected_last = world.actors.get(later_slot0).unwrap().head_look.eye.clone();
    expected_first.process(Some(&mut expected_random));
    expected_last.process(Some(&mut expected_random));
    assert_ne!(
        expected_first, expected_last,
        "fixture must distinguish the two random recipients"
    );
    let mut scripts = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.run_character_motion_walk(&mut NoAssets, 1.0, Some(&mut scripts))?;
    assert_eq!(
        world.actors.get(earlier_slot1).unwrap().head_look.eye,
        expected_first
    );
    assert_eq!(
        world.actors.get(later_slot0).unwrap().head_look.eye,
        expected_last
    );
    assert_eq!(scripts.random, expected_random);
    Ok(())
}

#[test]
fn native_reflect_differ_keeps_admission_captured_before_live_visibility_and_halt_writes()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let actor = world.actors.get_mut(id).unwrap();
    // A same-turn script callback may change these after CharacterManager's
    // captured admission. ReflectCharaDiffer28AE74/88 does not reread them.
    actor.render.no_render = true;
    actor.halt_mask = 8;
    actor.animation.root_delta = [6.0, 0.0, 0.0];
    world.animation.reflect_actor_differ(&mut world.actors, id);
    assert_eq!(world.actors.get(id).unwrap().placement.position.x, 6.0);
    world.actors.get_mut(id).unwrap().animation.root_delta = [7.0, 0.0, 0.0];
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().placement.position.x,
        6.0,
        "a separate manager admission still rejects the now-hidden/halted actor"
    );
    Ok(())
}

#[test]
fn collision_live_class_retirement_prunes_only_its_cache_and_new_classes_wait_for_next_run()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let peer = native_collision_actor(&mut world, 2, 20.0, 0)?;
    let removed = native_collision_actor(&mut world, 3, 100.0, 0)?;
    let mut frame = CollisionFrame::default();
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(hero), &mut frame)?;
    assert_eq!(frame.candidates.len(), 3);
    world.actors.get_mut(peer).unwrap().floor.touched = true;
    world.actors.remove(removed);
    let replacement = native_collision_actor(&mut world, 4, 100.0, 0)?;
    assert_eq!(replacement.index, removed.index);
    assert_ne!(replacement, removed);
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(peer), &mut frame)?;
    assert_eq!(frame.candidates.len(), 2);
    assert!(
        world.actors.get(peer).unwrap().floor.touched,
        "live-list creation must not run FirstSetting again"
    );
    assert!(
        !frame
            .candidates
            .iter()
            .any(|row| row.slot == usize::from(replacement.index))
    );
    // Actor-slot identity remains equal, but native mask1 recreates Collision.
    let generation = world.actors.get(hero).unwrap().collision_generation;
    let actor = world.actors.get_mut(hero).unwrap();
    actor.detach_move_collision_option_classes()?;
    actor.attach_move_collision_classes()?;
    actor.floor.attribute = 1;
    actor.floor.landscape_follow = false;
    assert!(actor.collision_generation > generation);
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(peer), &mut frame)?;
    assert_eq!(frame.candidates.len(), 1);
    assert_eq!(frame.candidates[0].slot, usize::from(peer.index));
    assert!(world.actors.get(peer).unwrap().floor.touched);
    // The next manager Run's FirstSetting admits both new allocations.
    let mut next = CollisionFrame::default();
    world.floor_stage_selected(&mut NoAssets, 1.0, Some(peer), &mut next)?;
    assert_eq!(next.candidates.len(), 3);
    assert!(!world.actors.get(peer).unwrap().floor.touched);
    Ok(())
}

#[test]
fn battle_floor_body_eligibility_uses_the_rta_handler_independently_of_model_attachment()
-> io::Result<()> {
    use crate::animation_precreate::collision::{CollisionControllerLayout, CollisionRuntimeState};
    // A real handler with no move sphere is still eligible with radius zero.
    // The null-handler case must therefore inspect handler ownership, not radius.
    for (own_handler, peer_handler, peer_model, peer_radius, contact, expected_x) in [
        (true, false, true, 0.0, false, 1.0),
        (false, true, true, 8.0, false, 1.0),
        (true, true, true, 8.0, true, -14.0),
        // Present handler is eligible, but a null model supplies position0.
        (true, true, false, 8.0, true, 17.0),
        (true, true, true, 0.0, true, -6.0),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.field_active = true;
        let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
        let peer = native_collision_actor(&mut world, 2, 3.0, 0)?;
        for (id, handler, radius) in [(hero, own_handler, 8.0), (peer, peer_handler, peer_radius)] {
            let mut state = if handler {
                CollisionRuntimeState::from_layout(CollisionControllerLayout {
                    handler_present: true,
                    ..Default::default()
                })?
            } else {
                CollisionRuntimeState::null_handler()
            };
            if handler {
                state.set_move_collision_radius(radius);
            }
            assert!(state.installed());
            world.actors.get_mut(id).unwrap().animation.collision_fields = state;
        }
        world.actors.get_mut(peer).unwrap().data_attached = peer_model;
        let actor = world.actors.get_mut(hero).unwrap();
        actor.floor.attribute = 0x101;
        actor.animation.root_delta = [1.0, 0.0, 0.0];
        actor.animation.root_delta_world_space = true;

        world.floor_stage_selected_mode(
            &mut NoAssets,
            1.0,
            Some(hero),
            &mut CollisionFrame::default(),
            true,
        )?;

        let actor = world.actors.get(hero).unwrap();
        assert_eq!(actor.floor.battle.contact, contact);
        assert_eq!(actor.animation.root_delta, [expected_x, 0.0, 0.0]);
    }
    Ok(())
}

#[test]
fn battle_floor_source_radius_blocks_walk_and_attack_displacement() -> io::Result<()> {
    use crate::animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    };
    // USA1207#0.1/2~0 (Jack) and1519#0.1/2~0 (enemy1008), in tree order.
    // Field MoveAtr and hit volumes precede or follow the movement volume.
    let source_volumes = [
        [(0x13, 25.0f32), (4, 25.0), (0x20, 50.0)],
        [
            (0x13, f32::from_bits(0x4170_000a)),
            (0x20, 16.5),
            (4, 9.383722),
        ],
    ];
    for displacement in [6.0, 24.0] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
        let peer = native_collision_actor(&mut world, 1008, 70.0, 0)?;
        for (id, volumes) in [hero, peer].into_iter().zip(source_volumes) {
            let mut nodes = vec![CollisionNode {
                child_index: Some(1),
                ..Default::default()
            }];
            nodes.extend(
                volumes
                    .iter()
                    .enumerate()
                    .map(|(index, (channel, _))| CollisionNode {
                        volume_index: index as i16,
                        broad_channel: *channel,
                        volume_channel: *channel,
                        last_sibling: index == 2,
                        ..Default::default()
                    }),
            );
            world.actors.get_mut(id).unwrap().animation.collision_fields =
                CollisionRuntimeState::from_layout(CollisionControllerLayout {
                    handler_present: true,
                    nodes,
                    volume_count: 3,
                    volume_words: volumes
                        .map(|(_, radius)| [0, 0, 0, 0x21, 0, 0, 0, radius.to_bits()])
                        .to_vec(),
                })?;
        }
        let actor = world.actors.get_mut(hero).unwrap();
        actor.floor.attribute = 0x101;
        actor.animation.root_delta = [displacement, 0.0, 0.0];
        actor.animation.root_delta_world_space = true;

        world.floor_stage_selected_mode(
            &mut NoAssets,
            1.0,
            Some(hero),
            &mut CollisionFrame::default(),
            true,
        )?;
        assert!(world.actors.get(hero).unwrap().floor.battle.contact);
        world
            .animation
            .reflect_actor_differ(&mut world.actors, hero);
        let separation = world.actors.get(peer).unwrap().placement.position.x
            - world.actors.get(hero).unwrap().placement.position.x;
        // Native radii50+16.5 and the first-pass one-unit margin. The old
        //25+15 radii allowed both requested movements through this boundary.
        assert_eq!(separation, 67.5, "incoming displacement{displacement}");
    }
    Ok(())
}

#[test]
fn battle_floor_rotated_contact_uses_world_differ_without_field_application() -> io::Result<()> {
    use crate::animation_precreate::collision::{CollisionControllerLayout, CollisionRuntimeState};
    // Native Battle2 selects this coordinate contract using flag220, even
    // when the field application is inactive. Keep the established field case.
    for field_active in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.field_active = field_active;
        let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
        let peer = native_collision_actor(&mut world, 2, 3.0, 0)?;
        for id in [hero, peer] {
            let mut state = CollisionRuntimeState::from_layout(CollisionControllerLayout {
                handler_present: true,
                ..Default::default()
            })?;
            state.set_move_collision_radius(8.0);
            world.actors.get_mut(id).unwrap().animation.collision_fields = state;
        }
        let actor = world.actors.get_mut(hero).unwrap();
        actor.floor.attribute = 0x101;
        actor.placement.posture.yaw = std::f32::consts::FRAC_PI_2;
        // Seed the animation differ's retained posture through its owner.
        world
            .animation
            .reflect_actor_differ(&mut world.actors, hero);
        world.actors.get_mut(hero).unwrap().animation.root_delta = [0.0, 0.0, 1.0];

        world.floor_stage_selected_mode(
            &mut NoAssets,
            1.0,
            Some(hero),
            &mut CollisionFrame::default(),
            true,
        )?;
        let actor = world.actors.get(hero).unwrap();
        assert!(actor.floor.battle.contact);
        assert!(actor.animation.root_delta_world_space);
        // Local forward is +worldX. Native contact therefore resolves the
        // two radius8 bodies at x3 to x-14, including its one-unit margin.
        assert!((actor.animation.root_delta[0] + 14.0).abs() < 1e-5);
        assert!(actor.animation.root_delta[2].abs() < 1e-5);
        assert_eq!(
            actor.floor.previous_velocity[0],
            actor.animation.root_delta[0]
        );
        assert_eq!(
            actor.floor.previous_velocity[2],
            actor.animation.root_delta[2]
        );
        world
            .animation
            .reflect_actor_differ(&mut world.actors, hero);
        let actor = world.actors.get(hero).unwrap();
        assert!((actor.placement.position.x + 14.0).abs() < 1e-5);
        assert!(actor.placement.position.z.abs() < 1e-5);
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
    }
    Ok(())
}

#[test]
fn battle_floor_recovery_anchor_is_not_rotated_again_without_field_application() -> io::Result<()> {
    use crate::{
        movement::battle_floor::FloorSnapshot, placement::Vector3,
        world::fall_ground::BackgroundPayload,
    };
    // Character12's captured near-pi yaw and accepted/recovery positions.
    // A missed terrain query must return to the saved world point once;
    // rotating its correction by this yaw instead creates positive feedback.
    let start = [-557.97797, 5.00679e-5, 973.62744];
    let anchor = [-664.47107, 0.0, 1493.8087];
    for field_active in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.field_active = field_active;
        // Disabled native GetHeight preserves rejection memory. This admits
        // the same missed-query recovery branch with no asset approximation.
        world.background_query.payload = Some(BackgroundPayload::reset(true));
        let id = native_collision_actor(&mut world, 12, start[0], 0)?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.placement.position = Vector3::new(start[0], start[1], start[2]);
        actor.placement.posture.yaw = 2.9917147;
        actor.floor.attribute = 4;
        actor.floor.landscape_follow = true;
        actor.floor.battle.walkable = FloorSnapshot {
            position: anchor,
            height: anchor[1],
            payload: [1, 0, 0, 0, 1, 0, 0, 0, 0, 3212109839, 0, 944301660],
        };
        actor.floor.battle.accepted = actor.floor.battle.walkable;
        world.animation.reflect_actor_differ(&mut world.actors, id);
        for _ in 0..4 {
            let before = world.actors.get(id).unwrap().placement.position.as_array();
            world.floor_stage_selected_mode(
                &mut NoAssets,
                1.0,
                Some(id),
                &mut CollisionFrame::default(),
                true,
            )?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.animation.root_delta_world_space);
            assert!(!actor.floor.battle.contact);
            assert!(actor.floor.battle.boundary_corrected);
            assert_eq!(actor.floor.battle.walkable.position, anchor);
            for lane in 0..3 {
                assert_eq!(
                    actor.floor.previous_velocity[lane],
                    anchor[lane] - before[lane]
                );
            }
            world.animation.reflect_actor_differ(&mut world.actors, id);
            let actor = world.actors.get(id).unwrap();
            for (actual, wanted) in actor.placement.position.as_array().into_iter().zip(anchor) {
                assert!((actual - wanted).abs() < 2e-4, "{actual} != {wanted}");
            }
        }
    }
    Ok(())
}

#[test]
fn battle_floor_null_model_peer_uses_native_zero_position_for_contact_and_push() -> io::Result<()> {
    use crate::animation_precreate::collision::{CollisionControllerLayout, CollisionRuntimeState};
    for resolve in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let hero = native_collision_actor(&mut world, 1, 0.0, 0)?;
        let peer = native_collision_actor(&mut world, 2, 1000.0, 0)?;
        for id in [hero, peer] {
            let mut collision = CollisionRuntimeState::from_layout(CollisionControllerLayout {
                handler_present: true,
                ..Default::default()
            })?;
            collision.set_move_collision_radius(8.0);
            world.actors.get_mut(id).unwrap().animation.collision_fields = collision;
        }
        world.actors.get_mut(peer).unwrap().data_attached = false;
        let actor = world.actors.get_mut(hero).unwrap();
        actor.floor.attribute = if resolve { 0x101 } else { 1 };
        actor.animation.root_delta = [1.0, 0.0, 0.0];
        actor.animation.root_delta_world_space = true;
        world.floor_stage_selected_mode(
            &mut NoAssets,
            1.0,
            Some(hero),
            &mut CollisionFrame::default(),
            true,
        )?;
        let actor = world.actors.get(hero).unwrap();
        assert!(actor.floor.battle.contact);
        // CheckTouch2A7CDC and AvrNormal2A798C substitute zero for a
        // null peer model. Its stale stored x1000 is never used natively.
        assert_eq!(
            actor.animation.root_delta,
            [if resolve { 17.0 } else { 0.0 }, 0.0, 0.0]
        );
        assert_eq!(world.actors.get(peer).unwrap().placement.position.x, 1000.0);
    }
    Ok(())
}

#[test]
fn battle_floor_refreshes_restored_map_visibility_after_hidden_terrain_was_retained()
-> io::Result<()> {
    use crate::world::{
        MapResource,
        fall_ground::{
            BackgroundPayload, BackgroundWrite, GroundAdmission, GroundBinding,
            GroundSourceIdentity, NativeHeight, PreparedGroundSource,
        },
        field_landscape::{Group, Runtime},
    };
    struct Ground {
        resource: MapResource,
        hidden: bool,
    }
    struct Lines(MapResource);
    impl PreparedGroundSource for Lines {
        fn admission(&self) -> GroundAdmission {
            GroundAdmission::Enabled {
                resource: self.0,
                geometry_digest: [7; 32],
            }
        }
        fn identity(&self) -> Option<GroundSourceIdentity> {
            Some(GroundSourceIdentity {
                resource: self.0,
                archive_digest: [6; 32],
                geometry_digest: Some([7; 32]),
            })
        }
        fn height(&mut self, _: crate::fall_control::NativeQuad) -> io::Result<NativeHeight> {
            Err(io::Error::other(
                "line snapshot does not own ordinary height casts",
            ))
        }
        fn cross_line(
            &mut self,
            _: u8,
            _: crate::fall_control::NativeQuad,
            _: crate::fall_control::NativeQuad,
        ) -> io::Result<Option<crate::movement::CrossSegment>> {
            Ok(None)
        }
        fn runtime(&self) -> io::Result<Option<Runtime>> {
            Ok(None)
        }
        fn battle_lines(&mut self) -> io::Result<Vec<crate::combat::movement::LandscapeLine>> {
            Ok(Vec::new())
        }
    }
    impl EventAssets for Ground {
        fn select_field_landscape(
            &mut self,
            resource: MapResource,
            runtime: Option<&Runtime>,
        ) -> io::Result<()> {
            assert_eq!(resource, self.resource);
            if let Some(runtime) = runtime {
                self.hidden = runtime.groups[0].flags & 0x8000 != 0;
            }
            Ok(())
        }
        fn update_field_landscape(
            &mut self,
            _: u32,
            _: Option<f32>,
            _: f32,
            _: &[crate::world::map_object_animation::Frame],
            visibility: &crate::background::BackgroundVisibility,
            _: &crate::background::LandscapeVisibility,
        ) -> io::Result<()> {
            self.hidden = visibility.display(0) == Some(false);
            Ok(())
        }
        fn capture_field_landscape(&mut self, runtime: &mut Runtime) -> io::Result<bool> {
            runtime.ground_source = Lines(self.resource).identity();
            runtime.groups = vec![Group {
                flags: u16::from(self.hidden) << 15,
                origin: [0.0; 3],
            }];
            Ok(true)
        }
        fn prepared_ground_admission(&mut self, _: GroundBinding) -> io::Result<GroundAdmission> {
            Ok(Lines(self.resource).admission())
        }
        fn prepare_native_fall_ground(
            &mut self,
            _: GroundBinding,
            _: Option<&Runtime>,
            _: &crate::world::fall_ground::GroundFrame,
        ) -> io::Result<Box<dyn PreparedGroundSource>> {
            Ok(Box::new(Lines(self.resource)))
        }
        fn native_ground_height(
            &mut self,
            _: Option<u32>,
            _: [f32; 3],
        ) -> io::Result<Option<NativeHeight>> {
            let mut payload = BackgroundPayload::reset(self.hidden);
            if !self.hidden {
                payload.words_1430_145f[0] = 0x0100_0000;
                payload.words_1430_145f[4] = 1;
                payload.words_1430_145f[7] = 0x1234_5678;
            }
            Ok(Some(NativeHeight {
                height: 0.0,
                cache_write: BackgroundWrite::Replace(payload),
                source: Lines(self.resource).identity(),
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let resource = MapResource {
        map: 733,
        serial: 12,
        disk: None,
    };
    world.map.displayed = Some(resource.map);
    world.map.slots = crate::background::BackgroundSlots::from_slots(std::array::from_fn(|slot| {
        crate::background::BackgroundSlot {
            map: if slot == 0 {
                u16::try_from(resource.map).unwrap()
            } else {
                0
            },
            status: if slot == 0 { 0x40 } else { 0 },
            flags: 0,
            resource: (slot == 0).then_some(resource),
        }
    }));
    // This synthetic terrain fixture has an explicit null RBAD attachment.
    // Collision still reads the attached primary background phase owner.
    crate::world::background_global::attach_owner(
        &mut world.map.background_globals,
        resource,
        &crate::world::background_global::PreparedRbad::Absent,
    )?;
    assert!(
        !world.field_active,
        "battle floor must not depend on the field application"
    );
    let actor = native_collision_actor(&mut world, 1, 0.0, 0)?;
    {
        let actor = world.actors.get_mut(actor).unwrap();
        actor.floor.attribute = 2 | 4 | 0x100;
        actor.floor.landscape_follow = true;
        actor.animation.root_delta = [4.0, 0.0, 0.0];
    }
    let mut assets = Ground {
        resource,
        hidden: true,
    };
    let mut retained = Runtime::new(resource);
    assets.capture_field_landscape(&mut retained)?;
    world
        .map
        .landscape_runtimes
        .insert(resource.serial, retained);
    world.map.visibility.set_display(0, true);
    let command = |pop| crate::world::clock::Command11 {
        mask: 0x40,
        control: 2 << 28,
        pop,
        time: false,
        select: 0,
        map_animation: false,
        map_animation_select: 0,
    };
    world.script_environment_command(command(false))?;
    world.floor_stage_selected_mode(
        &mut assets,
        1.0,
        Some(actor),
        &mut CollisionFrame::default(),
        true,
    )?;
    assert!(!world.actors.get(actor).unwrap().floor_hit);
    assert_eq!(
        world.actors.get(actor).unwrap().animation.root_delta,
        [0.0; 3]
    );
    assert_ne!(
        world.map.landscape_runtimes[&resource.serial].groups[0].flags & 0x8000,
        0
    );
    world.script_environment_command(command(true))?;
    assert_eq!(world.map.visibility.display(0), Some(true));
    assert!(world.script_environment.is_pristine());
    world.actors.get_mut(actor).unwrap().animation.root_delta = [4.0, 0.0, 0.0];
    world.floor_stage_selected_mode(
        &mut assets,
        1.0,
        Some(actor),
        &mut CollisionFrame::default(),
        true,
    )?;
    let restored = world.actors.get(actor).unwrap();
    assert!(restored.floor_hit && restored.floor_regrounded);
    assert_eq!(restored.animation.root_delta, [4.0, 0.0, 0.0]);
    assert_eq!(restored.floor.previous_velocity, [4.0, 0.0, 0.0, 0.0]);
    assert_eq!(restored.floor.battle.accepted.position, [4.0, 0.0, 0.0]);
    assert_eq!(restored.floor.battle.accepted.payload[7], 0x1234_5678);
    assert_eq!(
        world.map.landscape_runtimes[&resource.serial].groups[0].flags & 0x8000,
        0
    );
    world
        .animation
        .reflect_actor_differ(&mut world.actors, actor);
    assert_eq!(world.actors.get(actor).unwrap().placement.position.x, 4.0);
    Ok(())
}
