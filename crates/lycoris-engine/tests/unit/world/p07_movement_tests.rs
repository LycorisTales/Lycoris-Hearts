use super::*;
use crate::{checkpoint::WorldState, movement};

fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    world.actors.create(7, 0, None, 0)?;
    let id = world.actors.find(7, 0).unwrap();
    // This constructed handler fixture represents the native mask1 Move and
    // Collision callbacks; actor allocation alone does not create those classes.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.actors.get_mut(id).unwrap().render.differential_motion = true;
    Ok((world, id))
}

#[test]
fn reflect_consumes_translation_once_without_erasing_animation_blend_history() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.root_delta = [3.0, 4.0, 0.0];
    actor.animation.root_delta_world_space = true;
    actor.animation.root_delta_native_frame = true;
    actor.anim.set_root_delta([3.0, 4.0, 0.0]);
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.local_position().as_array(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert!(!actor.animation.root_delta_world_space);
        assert!(!actor.animation.root_delta_native_frame);
        assert_eq!(actor.anim.root_delta(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.walking_distance, 5.0);
        // No producer intervenes. A repeated reflection cannot reinterpret
        // the consumed world-space difference as another local-space step.
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.local_position().as_array(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.walking_distance, 5.0);
        traces.push(world.seeded_digest("consumed character differ".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn reflect_discards_translation_when_handler_or_differ_application_is_disabled() -> io::Result<()> {
    for (attached, enabled) in [(false, true), (true, false)] {
        let (mut world, id) = setup()?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = attached;
        actor.render.differential_motion = enabled;
        actor.animation.root_delta = [7.0, 8.0, 9.0];
        actor.animation.root_delta_world_space = true;
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.local_position().as_array(), [0.0; 3]);
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert!(!actor.animation.root_delta_world_space);
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.render.differential_motion = true;
        world.animation.reflect_actor_differ(&mut world.actors, id);
        assert_eq!(
            world.actors.get(id).unwrap().local_position().as_array(),
            [0.0; 3]
        );
    }
    Ok(())
}

#[test]
fn walking_distance_uses_three_dimensional_delta_resets_and_restores() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let before = world.seeded_digest("walking".into());
    world.actors.get_mut(id).unwrap().animation.root_delta = [3.0, 4.0, 12.0];
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    let digest = world.seeded_digest("walking".into());
    let saved = WorldState::capture(&world);
    assert_ne!(before, digest);
    world.actors.get_mut(id).unwrap().walking_distance = 14.0;
    assert_ne!(
        world.seeded_digest("walking".into()),
        digest,
        "counter alone belongs to digest"
    );
    world.actors.get_mut(id).unwrap().walking_distance = 99990.0;
    // Reflect consumed the earlier differ; the next producer publishes anew.
    world.actors.get_mut(id).unwrap().animation.root_delta = [3.0, 4.0, 12.0];
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 0.0);
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    assert_eq!(world.seeded_digest("walking".into()), digest);
    // A teleport is not differential motion and contributes nothing.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_local_position(crate::placement::Vector3 {
            x: 1000.0,
            y: 0.0,
            z: 0.0,
        });
    world.actors.get_mut(id).unwrap().halt_mask = 8;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    world.actors.get_mut(id).unwrap().halt_mask = 0;
    world.actors.get_mut(id).unwrap().render.differential_motion = false;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    world.actors.get_mut(id).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) =
        world.actors.create_clone(id, 0, 0x4000_00f0, 1)?
    else {
        panic!("clone refused");
    };
    assert_eq!(world.actors.get(clone).unwrap().walking_distance, 0.0);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    Ok(())
}
fn command(world: &mut World, mode: u8, operands: Vec<u32>) -> io::Result<()> {
    world.actor_semantics_command_with_values(
        &mut NoAssets,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 1,
        },
        &DecodedCommand {
            offset: 12,
            header: 0,
            opcode: 0x2a,
            argument: mode << 4,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
        None,
    )
}

#[test]
fn halted_character_runs_no_move_or_reflect_differ() -> io::Result<()> {
    let (mut world, id) = setup()?;
    command(
        &mut world,
        5,
        vec![8, 1.0f32.to_bits(), 0, 0, 2.0f32.to_bits()],
    )?;
    world.move_stage(&mut NoAssets, 1.0)?;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [1.0, 0.0, 0.0]
    );
    world.actors.get_mut(id).unwrap().halt_mask = 8;
    world.move_stage(&mut NoAssets, 1.0)?;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [1.0, 0.0, 0.0],
        "the retained differential must not move a halted character"
    );
    world.actors.get_mut(id).unwrap().halt_mask = 0;
    world.move_stage(&mut NoAssets, 1.0)?;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [2.0, 0.0, 0.0]
    );
    Ok(())
}
#[test]
fn straight_command_reaches_local_differ_transform_and_restores_mid_motion() -> io::Result<()> {
    let (mut world, id) = setup()?;
    // StraightSetParam duration is distance, not elapsed Run count.
    command(
        &mut world,
        5,
        vec![8, 1.0f32.to_bits(), 0, 0, 2.0f32.to_bits()],
    )?;
    world.move_stage(&mut NoAssets, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.root_delta,
        [1.0, 0.0, 0.0]
    );
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .animation
            .root_delta_world_space
    );
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [1.0, 0.0, 0.0]
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("fixture".into());
    world.move_stage(&mut NoAssets, 1.0)?;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [2.0, 0.0, 0.0]
    );
    world.move_stage(&mut NoAssets, 1.0)?;
    assert!(!world.actors.get(id).unwrap().movement.running());
    // Arrival takes the no-new-differ branch. The previously consumed step
    // must not be applied again when this tick has no movement producer.
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [2.0, 0.0, 0.0]
    );
    assert_eq!(world.actors.get(id).unwrap().animation.root_delta, [0.0; 3]);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    world.move_stage(&mut NoAssets, 1.0)?;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [2.0, 0.0, 0.0]
    );
    Ok(())
}
#[test]
fn vibration_uses_one_shared_seed_in_actor_slot_order_and_restores() -> io::Result<()> {
    let (mut world, a) = setup()?;
    world.actors.create(8, 0, None, 0)?;
    let b = world.actors.find(8, 0).unwrap();
    world.actors.get_mut(b).unwrap().data_attached = true;
    let params = movement::VibrationParams {
        attribute: 1,
        count: movement::VibrationCount::Frames(2.0),
        field_0c: 0.0,
        field_10: std::f32::consts::FRAC_PI_2,
        field_14: 0.0,
        field_18: 10.0,
        field_1c: 0.0,
        field_20: 5.0,
        field_24: 1.0,
    };
    for id in [a, b] {
        world
            .actors
            .get_mut(id)
            .unwrap()
            .movement
            .vibration_position(params);
    }
    world.camera_system.system.set_noise_seed(0);
    let saved = WorldState::capture(&world);
    world.move_stage(&mut NoAssets, 1.0)?;
    let first = world.actors.get(a).unwrap().animation.root_delta;
    let second = world.actors.get(b).unwrap().animation.root_delta;
    let mut expected = 0u32;
    for _ in 0..4 {
        expected = expected
            .wrapping_mul(crate::camera_runtime::VIBRATION_NOISE_MULTIPLIER)
            .wrapping_add(crate::camera_runtime::VIBRATION_NOISE_INCREMENT);
    }
    assert_eq!(world.camera_system.system.noise_seed(), expected);
    assert_ne!(first, second);
    let digest = world.seeded_digest("fixture".into());
    saved.restore(&mut world)?;
    world.move_stage(&mut NoAssets, 1.0)?;
    assert_eq!(world.actors.get(a).unwrap().animation.root_delta, first);
    assert_eq!(world.actors.get(b).unwrap().animation.root_delta, second);
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    Ok(())
}
#[test]
fn active_camera_catch_requires_frame_without_mutating_or_claiming_move_wait() -> io::Result<()> {
    let (mut world, id) = setup()?;
    command(
        &mut world,
        8,
        vec![
            3.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            10.0f32.to_bits(),
        ],
    )?;
    assert!(!world.actors.get(id).unwrap().movement.running());
    let digest = world.seeded_digest("fixture".into());
    let error = world.move_stage(&mut NoAssets, 1.0).unwrap_err();
    assert!(error.to_string().contains("AM01"));
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    command(&mut world, 8, vec![0, 0, 0, 0])?;
    world.move_stage(&mut NoAssets, 1.0)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .movement
            .catch_camera()
            .is_none()
    );
    Ok(())
}

#[test]
fn authored_throw_modes_publish_root_motion_and_restore_pending_output() -> io::Result<()> {
    for mode in [3, 6] {
        let (mut world, id) = setup()?;
        world.actors.get_mut(id).unwrap().placement.posture.yaw = std::f32::consts::FRAC_PI_2;
        let operands = if mode == 3 {
            vec![60.0f32.to_bits(), 0.0f32.to_bits(), 9.8f32.to_bits(), 0]
        } else {
            vec![
                1,
                60.0f32.to_bits(),
                9.8f32.to_bits(),
                0xdeadbeef,
                60.0f32.to_bits(),
                0,
                0,
            ]
        };
        command(&mut world, mode, operands)?;
        assert_eq!(
            world.actors.get(id).unwrap().movement.state(),
            if mode == 3 { 4 } else { 6 }
        );
        world.move_stage(&mut NoAssets, 1.0)?;
        world.animation.reflect_differ(&mut world.actors);
        let checkpoint = WorldState::capture(&world);
        world.move_stage(&mut NoAssets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        let delta = actor
            .animation
            .world_root_delta_in_frame(&actor.placement.matrix());
        assert!(
            delta[0].abs() > 0.5,
            "native root forward/target must move X: {delta:?}"
        );
        assert!(
            actor.animation.root_delta_native_frame,
            "native FallProc publishes handler-local differ before Collision"
        );
        world.animation.reflect_differ(&mut world.actors);
        let position = world.actors.get(id).unwrap().local_position();
        checkpoint.restore(&mut world)?;
        world.move_stage(&mut NoAssets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor
                .animation
                .world_root_delta_in_frame(&actor.placement.matrix()),
            delta
        );
        world.animation.reflect_differ(&mut world.actors);
        assert_eq!(world.actors.get(id).unwrap().local_position(), position);
    }
    Ok(())
}

/// Synthetic command fixture: native count exhaustion emits zero for one Run
/// before deleting the vector. The script wait must remain blocked on that Run.
#[test]
fn vibration_command_waits_through_zero_output_and_restores_both_count_modes() -> io::Result<()> {
    use crate::{flags::EventFlags, interpreter::Interpreter, rng::EngineRandom};

    for (attribute, count, exhaustion) in [(1u32, 3.75f32.to_bits(), 3), (0x101, 2, 4)] {
        let (mut world, id) = setup()?;
        // Explicit actor7, mode2, six vector lanes, then a movement wait and end.
        // Frames truncate 3.75 to3; wrap mode decrements twice with phase step4.
        let words = [
            0x01445645,
            0,
            0,
            0x8021_092a,
            7,
            attribute,
            count,
            4.0f32.to_bits(),
            0,
            10.0f32.to_bits(),
            0,
            0,
            0,
            0x0000_0203,
            0x0002_0006,
            7,
            0,
        ];
        let payload: Arc<[u8]> = words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into();
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
        let slot = interpreter
            .set_prepared_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                },
                payload,
                1,
                1,
                7,
                0,
                0.0,
            )?
            .slot
            .unwrap();
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        })?;
        assert_eq!(world.actors.get(id).unwrap().movement.state(), 3);
        let original = world.actors.get(id).unwrap().movement.vibration();
        command(&mut world, 2, vec![1, 99.0f32.to_bits(), 0, 0, 0, 0, 0, 0])?;
        assert_eq!(
            world.actors.get(id).unwrap().movement.vibration(),
            original,
            "an active vector refuses replacement"
        );
        // Checkpoint both with a nonzero pending output and after zero output,
        // where the owner and script slot are still alive for one more Run.
        for checkpoint_run in [1, exhaustion] {
            let initial = WorldState::capture(&world);
            let initial_slots = interpreter.slots_snapshot();
            let mut checkpoint = None;
            let mut reference = Vec::new();
            let mut phase = 0.0f32;
            for run in 1..=exhaustion + 1 {
                world.run_actors(&mut NoAssets, 1.0)?;
                phase += 4.0;
                if phase > std::f32::consts::TAU {
                    phase %= std::f32::consts::TAU;
                }
                let actor = world.actors.get(id).unwrap();
                let position = actor.local_position().as_array();
                let expected = if run >= exhaustion {
                    0.0
                } else {
                    phase.sin() * 10.0
                };
                assert!(
                    (position[0] - expected).abs() < 0.00001,
                    "Run {run}: {position:?}"
                );
                assert_eq!((position[1], position[2]), (0.0, 0.0));
                let running = run <= exhaustion;
                assert_eq!(actor.movement.running(), running);
                let report = interpreter.run(&mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                })?;
                assert_eq!(report.blocked.contains(&slot), running);
                assert_eq!(interpreter.slot(slot).unwrap().live(), running);
                if run == checkpoint_run {
                    checkpoint = Some((WorldState::capture(&world), interpreter.slots_snapshot()));
                }
                if run > checkpoint_run {
                    reference.push((
                        position,
                        running,
                        world.seeded_digest("vibration-lifecycle".into()),
                    ));
                }
            }
            let (saved, slots) = checkpoint.unwrap();
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots)?;
            for (position, running, digest) in reference {
                world.run_actors(&mut NoAssets, 1.0)?;
                let report = interpreter.run(&mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                })?;
                let actor = world.actors.get(id).unwrap();
                assert_eq!(actor.local_position().as_array(), position);
                assert_eq!(actor.movement.running(), running);
                assert_eq!(report.blocked.contains(&slot), running);
                assert_eq!(interpreter.slot(slot).unwrap().live(), running);
                assert_eq!(world.seeded_digest("vibration-lifecycle".into()), digest);
            }
            initial.restore(&mut world)?;
            interpreter.restore_slots(initial_slots)?;
        }
    }
    Ok(())
}
