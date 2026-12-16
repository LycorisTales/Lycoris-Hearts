use super::*;
use crate::{
    actors::CreateOutcome,
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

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
fn random_eye_mode_needs_shared_rng_only_after_eye_binding() -> io::Result<()> {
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
    // A script request alone cannot create the option/eye gate.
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

/// The rotation uses the angle AFTER interpolation and clears the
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
fn actor_walk_option_rng_follows_actor_priority() -> io::Result<()> {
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
    // The option process draws the shared Knuth stream in each completed
    // character turn. Use the eye controller directly as an independent
    // reference for the priority 1 before slot 0 sequence.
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
fn battle_floor_source_radius_blocks_walk_and_attack_displacement() -> io::Result<()> {
    use crate::animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    };
    // 1207#0.1/2~0 (Jack) and 1519#0.1/2~0 (enemy 1008), in tree order.
    // Field move-attribute and hit volumes precede or follow the movement
    // volume.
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
        // Radii 50 + 16.5 and the first-pass one-unit margin. Radii of
        // 25 + 15 would let both requested movements through this boundary.
        assert_eq!(separation, 67.5, "incoming displacement{displacement}");
    }
    Ok(())
}

#[test]
fn collision_reciprocal_clamps_instead_of_overflowing() {
    use super::ee_float::{div, mul};
    let one = 1f32.to_bits();
    // div.s: 1/0 and 1/denormal are the signed 0x7FFFFFFF, never Inf.
    assert_eq!(div(one, 0), 0x7fff_ffff);
    assert_eq!(div(one, 0x8000_0001), 0xffff_ffff);
    // mul.s: products clamp or stay exponent-255 words; zero stays zero.
    assert_eq!(mul(one, 0x7fff_ffff), 0x7fff_ffff);
    assert_eq!(mul(0.25f32.to_bits(), 0x7fff_ffff), 0x7eff_ffff);
    assert_eq!(mul((-0.0f32).to_bits(), 0x7fff_ffff), 0x8000_0000);
    // In range the divide is the R5900 `div.s`, rounded to nearest: 1/3 is
    // 0x3EAAAAAB.
    let third = crate::camera_runtime::r5900::div(1.0, 3.0);
    assert_eq!(div(one, 3f32.to_bits()), third.to_bits());
    assert_eq!(div(one, 3f32.to_bits()), 0x3eaa_aaab);
}

/// First setting leaves a clipped-out character out of the collision cache
/// unless its clone chain is set.
#[test]
fn clipped_out_character_enrols_in_collision_only_with_a_clone_chain() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let clone = native_collision_actor(&mut world, 2, 100.0, 0)?;
    assert!(world.collision_candidate(id).is_some());
    world.actors.get_mut(id).unwrap().render.clip_out = true;
    assert!(world.collision_candidate(id).is_none());
    world.actors.get_mut(id).unwrap().clone_next = Some(clone);
    assert!(world.collision_candidate(id).is_some());
    Ok(())
}

#[test]
fn strict_dynamics_stage_runs_a_local_collision_link() -> io::Result<()> {
    use crate::dynamics::{
        IDENTITY, NodeChannels, Rig, Skeleton,
        tables::{ColliderKind, ColliderSpec, JointSpec, LinkSpec, ManagerSpec, link_flags},
    };
    let node = |position| NodeChannels {
        position,
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let nodes = [node([0.; 3]), node([10., 0., 0.]), node([5., 1., 0.])];
    let mut skeleton = Skeleton::new(&nodes, &[None, Some(0), None], IDENTITY)?;
    skeleton.begin_input(IDENTITY);
    skeleton.commit_input();
    let joint = |node, fixed, link_count| JointSpec {
        node,
        constraint: None,
        mass: 1.0,
        radius: 1.0,
        motion_rate: 0.0,
        drag: 0.0,
        rest_rate: 0.0,
        fixed,
        flags: 0,
        link_count,
    };
    let spec = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.; 3],
        joints: vec![joint(0, true, 1), joint(1, false, 0)],
        links: vec![LinkSpec {
            source: 0,
            target: 1,
            stiffness: 1.0,
            radius: 0.5,
            trim_start: 0.0,
            trim_end: 0.0,
            kind: 0,
            flags: link_flags::COLLISION | link_flags::LOCAL_SPACE,
            offset: [0.; 3],
            scale: [1.; 3],
        }],
        collisions: vec![ColliderSpec {
            node: 2,
            kind: ColliderKind::Sphere { radius: 2.0 },
            friction: 0.0,
        }],
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let rig = Rig::new(vec![spec], skeleton, None)?;
    assert_eq!(rig.active_managers(), 1);

    let mut policy = PlaybackPolicy::default();
    policy.accuracy = crate::accuracy::AccuracyPolicy::Strict;
    let mut world = World::new(GameBuild::Usa, policy);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.dynamics_asked = true;
    actor.dynamics = Some(Box::new(crate::world::DynamicsRig::new(
        rig,
        vec![[0; 16]; 3],
    )));
    world.dynamics_stage(&mut NoAssets, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    let rig = &actor.dynamics.as_ref().unwrap().rig;
    assert_eq!(rig.last_tick(), Some(world.tick()));
    Ok(())
}

#[test]
fn newly_scheduled_joint_uses_the_pose_written_on_registration() -> io::Result<()> {
    use crate::dynamics::{
        IDENTITY, NodeChannels, Rig, Skeleton,
        tables::{JointSpec, ManagerSpec},
    };
    let node = NodeChannels {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let nodes = [
        node,
        NodeChannels {
            position: [4., 0., 0.],
            ..node
        },
    ];
    let names = [[1; 16], [2; 16]];
    let skeleton = Skeleton::new(&nodes, &[None, Some(0)], IDENTITY)?;
    let spec = ManagerSpec {
        node: 1,
        blend: 0.,
        force: [0.; 3],
        joints: vec![JointSpec {
            node: 1,
            constraint: None,
            mass: 1.,
            radius: 1.,
            motion_rate: 0.,
            drag: 0.,
            rest_rate: 0.,
            fixed: true,
            flags: 0,
            link_count: 0,
        }],
        links: vec![],
        collisions: vec![],
        constraints: vec![],
        ik_after_collision: false,
        root: None,
    };
    let mut rig = Rig::new(vec![spec], skeleton, None)?;
    rig.defer_initialization_until_first_input();
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.object_registration.begin_dispatch();
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    world.object_registration.register_actor(id)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.dynamics_asked = true;
    actor.dynamics = Some(Box::new(crate::world::DynamicsRig::new(
        rig,
        names.to_vec(),
    )));
    let animation = &mut actor.animation;
    animation.applied.prepare_nodes(&names, &nodes)?;
    animation.pose.prepare(1)?;
    animation.pose.set_name(0, &names[0]);
    let row = animation.pose.row_mut(0).unwrap();
    row.position = Some([10., 20., 0.]);
    row.rotation = Some([0., 0., 1., 0.]);
    animation.applied.apply_pose(&animation.pose);
    world.dynamics_stage(&mut NoAssets, 1.)?;
    assert_eq!(world.subsystems.dynamics_ticks, 0);

    // The next sample changes only Y. The half turn and X must survive.
    world.set_tick(1);
    world.object_registration.begin_dispatch();
    let animation = &mut world.actors.get_mut(id).unwrap().animation;
    animation.pose.prepare(1)?;
    animation.pose.set_name(0, &names[0]);
    animation.pose.row_mut(0).unwrap().position_axis[1] = Some(21.);
    animation.applied.apply_pose(&animation.pose);
    world.dynamics_stage(&mut NoAssets, 1.)?;
    let rig = &world.actors.get(id).unwrap().dynamics.as_ref().unwrap().rig;
    assert_eq!(rig.joint_position(0, 0), Some([6., 21., 0.]));
    assert_eq!(rig.outputs()[0].world.map(|row| row[3]), [6., 21., 0., 1.]);
    Ok(())
}

#[test]
fn skeleton_input_respects_bound_duplicates_and_track_only_providers() -> io::Result<()> {
    use crate::dynamics::{IDENTITY, NodeChannels, Skeleton};
    let nodes = [NodeChannels {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: IDENTITY,
        runtime_root: false,
    }; 2];
    let names = [[1; 16]; 2];
    let mut skeleton = Skeleton::new(&nodes, &[None, None], IDENTITY)?;
    let mut animation = crate::animation_driver::ActorAnimation::default();
    animation.pose.prepare(1)?;
    animation.pose.set_name(0, &names[0]);
    animation.pose.row_mut(0).unwrap().position = Some([3.; 3]);
    animation.applied.prepare_nodes(&names, &nodes)?;
    animation
        .applied
        .apply_pose_bound(&animation.pose, None, None, Some(&[Some(1)]));
    skeleton.begin_input(IDENTITY);
    animation.input_skeleton_pose(&mut skeleton, &names, &[Some(0)], None);
    skeleton.commit_input();
    assert_eq!(skeleton.node_position(0), [0.; 3]);
    assert_eq!(skeleton.node_position(1), [3.; 3]);

    animation.applied.invalidate_nodes();
    skeleton.begin_input(IDENTITY);
    animation.input_skeleton_pose(&mut skeleton, &names, &[Some(0)], None);
    skeleton.commit_input();
    assert_eq!(skeleton.node_position(0), [3.; 3]);
    Ok(())
}

const SELECT_MAP: u32 = 91;

/// A landscape holding group 0x5A, recording the 0x5A write each reader saw.
#[derive(Default)]
struct SelectableGround {
    /// The write the live query states took.
    live: Option<bool>,
    casts: Vec<Option<bool>>,
    falls: Vec<Option<bool>>,
}

impl EventAssets for SelectableGround {
    fn landscape_enable_groups(&mut self, map: u32) -> io::Result<Option<u8>> {
        Ok(Some(u8::from(map == SELECT_MAP)))
    }

    fn apply_landscape_enable(
        &mut self,
        _resource: crate::world::MapResource,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[crate::world::map_object_animation::Frame],
        view: crate::background::ObjectVisibilityView<'_>,
    ) -> io::Result<Option<bool>> {
        self.live = view.landscape.group_hidden(0, 0, 0x5a);
        Ok(Some(false))
    }

    fn capture_field_landscape(
        &mut self,
        _runtime: &mut crate::world::field_landscape::Runtime,
    ) -> io::Result<bool> {
        Ok(true)
    }

    fn has_landscape(&mut self, map: u32) -> bool {
        map == SELECT_MAP
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<crate::movement::GroundHit>> {
        self.casts.push(self.live);
        Ok(None)
    }

    fn prepare_native_fall_ground(
        &mut self,
        _binding: crate::world::fall_ground::GroundBinding,
        _runtime: Option<&crate::world::field_landscape::Runtime>,
        frame: &crate::world::fall_ground::GroundFrame,
    ) -> io::Result<Box<dyn crate::world::fall_ground::PreparedGroundSource>> {
        let seen = frame.landscape_visibility.group_hidden(0, 0, 0x5a);
        self.falls.push(seen);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the fixture only records the frame",
        ))
    }
}

/// Character A's attribute opens group 0x5A for its casts and every later
/// reader in the walk, B's Fall query included; B's own attribute closes it
/// for B's casts, and the walk's end closes it again.
#[test]
fn a_cast_selection_lasts_until_the_next_cast_or_the_close() -> io::Result<()> {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    use crate::world::background_global;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let resource = crate::world::MapResource {
        map: SELECT_MAP,
        serial: 5,
        disk: None,
    };
    world.field_active = true;
    world.map.displayed = Some(SELECT_MAP);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { SELECT_MAP as u16 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(resource),
    }));
    background_global::attach_owner(
        &mut world.map.background_globals,
        resource,
        &background_global::PreparedRbad::Absent,
    )?;
    let a = native_collision_actor(&mut world, 1, 0.0, 0)?;
    let b = native_collision_actor(&mut world, 2, 100.0, 1)?;
    for (id, attribute) in [(a, 0x1001), (b, 1)] {
        let actor = world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("collision actor missing"))?;
        actor.floor.landscape_follow = true;
        actor.floor.attribute = attribute;
    }
    let mut assets = SelectableGround::default();
    let mut frame = CollisionFrame::default();
    world.floor_stage_selected_mode(&mut assets, 1.0, Some(a), &mut frame, false)?;
    let after_a = assets.casts.len();
    assert!(PreparedFallGround::new(&world, &mut assets).is_err());
    world.floor_stage_selected_mode(&mut assets, 1.0, Some(b), &mut frame, false)?;
    world.close_landscape_enable(&mut assets, Some(&mut frame.enable))?;
    let (by_a, by_b) = assets.casts.split_at(after_a);
    assert!(!by_a.is_empty() && !by_b.is_empty());
    assert!(by_a.iter().all(|cast| *cast == Some(false)));
    assert!(by_b.iter().all(|cast| *cast == Some(true)));
    assert_eq!(assets.falls, [Some(false)]);
    assert_eq!(assets.live, Some(true));
    Ok(())
}
