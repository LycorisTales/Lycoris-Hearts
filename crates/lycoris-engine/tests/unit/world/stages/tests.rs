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
