use super::*;

struct FieldAssets;
impl EventAssets for FieldAssets {
    fn field_motion_presence(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: u32,
        _: u8,
    ) -> io::Result<Option<u8>> {
        Ok(Some(1))
    }
    fn ez_motion(
        &mut self,
        _: lycoris_core::DiskIndex,
        request: u8,
        _: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        assert_eq!(request, 1);
        Ok(slots.first().copied().flatten().map(|set| EzResolution {
            processor: EzProcessor::Field,
            motion: 1,
            group: 0,
            index: 1,
            set,
            slot: 0,
        }))
    }
}

fn field_world() -> io::Result<(World, crate::actors::ActorId, Interpreter)> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let file = crate::placement::character_file(1, lycoris_core::GameBuild::Usa);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1, 0, file, 0)? else {
        return Err(io::Error::other("field hero creation refused"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(0, (1 << 10) | 1);
    actor.default_rotation_speed = Some(0.1);
    let interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    Ok((world, id, interpreter))
}

#[test]
fn native_triangle_and_r1_enter_distinct_camp_modes_before_movement() -> io::Result<()> {
    for (button, mode) in [(crate::pad::TRIANGLE, 3), (crate::pad::R1, 4)] {
        let (mut world, _, mut interpreter) = field_world()?;
        world.field_active = true;
        world.map.displayed = Some(5);
        assert!(
            world.install_field_application_task(super::super::application::TaskArtifact {
                number: 2,
                disk: 28,
                overlay_index: 3,
                sha256: "field".into(),
                decoded: vec![1, 2, 3].into(),
            })
        );
        world.run_field_control(
            &mut FieldAssets,
            1.,
            Ps2PadState {
                connected: true,
                pressed: button,
                held: button,
                ..Default::default()
            },
            &mut interpreter,
        )?;
        assert_eq!(world.game_mode.pending, mode);
        assert!(world.audio_requests.iter().any(|request| matches!(
            request.kind,
            super::super::audio::AudioRequestKind::SePlay {
                bank: 0,
                id: 5,
                packed: 0x5000_0000,
                positional: false,
                spatial: None,
                params: super::super::audio::SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0
                },
            }
        )));
        assert!(interpreter.flags.get(0));
        assert_eq!(
            world.game_mode.stage, 0,
            "the scene watcher runs next frame"
        );
    }
    Ok(())
}
#[test]
fn releasing_field_input_freezes_the_partially_completed_turn() -> io::Result<()> {
    let (mut world, id, mut interpreter) = field_world()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .rotate
        .set_chara_posture_smooth(crate::placement::Posture {
            yaw: 1.2,
            ..Default::default()
        });
    actor.rotate.set_speed_limit(0.1, 0.0, None);
    let current = actor.rotate.run(1.0);
    actor.placement.posture = current;
    assert!(current.yaw > 0.0 && current.yaw < 1.2);
    world.run_field_control(
        &mut FieldAssets,
        1.0,
        Ps2PadState {
            connected: true,
            ..Default::default()
        },
        &mut interpreter,
    )?;
    let actor = world.actors.get_mut(id).unwrap();
    assert_eq!(
        actor.rotate.target, current,
        "native neutral input hard-writes current posture instead of retaining the old target"
    );
    assert_eq!(actor.rotate.run(1.0), current);
    assert_eq!(actor.animation.field_lasting.unwrap().resolution.motion, 1);
    Ok(())
}

#[test]
fn a_field_heading_is_yaw_only_and_uses_the_clone_masters_turn_speed() -> io::Result<()> {
    let (mut world, id, _) = field_world()?;
    let crate::actors::CreateOutcome::Created(master) = world.actors.create(20, 0, None, 0)? else {
        return Err(io::Error::other("rotation master creation refused"));
    };
    world.actors.get_mut(master).unwrap().default_rotation_speed = Some(0.125);
    let actor = world.actors.get_mut(id).unwrap();
    actor.clone_of = Some(master);
    actor.default_rotation_speed = Some(0.01);
    actor.placement.posture.pitch = 0.3;
    actor.placement.posture.roll = -0.4;
    let mut intent = select_intent(0.0, 0.0, 90.0, true, 0, 1, 1);
    intent.yaw = 0.75;
    world.request_field_heading(id, intent, 3);
    let actor = world.actors.get_mut(id).unwrap();
    assert_eq!(
        actor.rotate.target,
        crate::placement::Posture {
            yaw: 0.75,
            ..Default::default()
        }
    );
    assert!((actor.rotate.run(1.0).yaw - 0.125).abs() < 0.00001);
    let held = actor.rotate.current;
    world.request_field_heading(id, intent, 9);
    let actor = world.actors.get_mut(id).unwrap();
    assert_eq!(
        actor.rotate.target, held,
        "physical hit9 takes the current-posture freeze branch"
    );
    Ok(())
}

#[test]
fn partial_field_input_does_not_slow_an_idle_or_unstarted_clip() -> io::Result<()> {
    let (mut world, id, mut interpreter) = field_world()?;
    let pad = Ps2PadState {
        connected: true,
        sticks: [128, 70, 128, 128],
        ..Default::default()
    };
    world.run_field_control(&mut FieldAssets, 1.0, pad, &mut interpreter)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        (
            actor.animation.field_lasting.unwrap().resolution.motion,
            actor.animation.field_lasting.unwrap().resolution.group
        ),
        (2, 0)
    );
    assert_eq!(
        actor.anim.map_animation_rate(),
        1.0,
        "the native current-motion gate resets the low-stick fraction before motion playback begins"
    );
    Ok(())
}

#[test]
fn resident_clock_does_not_own_field_input_but_message_window_does() {
    use crate::message::{clock_window::CLOCK_WINDOW_ID, window::message};
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.field_active = true;
    for id in [CLOCK_WINDOW_ID, 5, 6] {
        world.messages.windows.send(0, id, message::START, None);
    }
    assert!(!world.field_has_modal_owner());
    assert_eq!(world.input_context(), crate::pad::InputContext::Overworld);
    world.talk_action_running = true;
    assert_eq!(
        world.input_context(),
        crate::pad::InputContext::DialogueEvents
    );
    world.talk_action_running = false;
    world.messages.windows.send(0, 9, message::START, None);
    assert!(world.field_has_modal_owner());
    assert_eq!(world.input_context(), crate::pad::InputContext::Menus);
}

#[test]
fn clock_input_obeys_live_event_and_conversation_ownership() -> io::Result<()> {
    use crate::message::{clock_window::CLOCK_WINDOW_ID, window::WindowProcessState};

    for blocked_by in [0, 99, u32::MAX] {
        let (mut world, _, mut interpreter) = field_world()?;
        world
            .messages
            .windows
            .set_overlay_running(crate::message::window::Overlay::Field, true);
        let pad = Ps2PadState {
            connected: true,
            held: crate::pad::L1,
            ..Default::default()
        };
        if blocked_by == u32::MAX {
            world.talk_action_running = true;
        } else {
            interpreter.flags.set(blocked_by, true);
        }
        world.run_field_control(&mut FieldAssets, 1.0, pad, &mut interpreter)?;
        let clock =
            |world: &World| match &world.messages.windows.get(CLOCK_WINDOW_ID).unwrap().state {
                WindowProcessState::Clock(clock) => clock.framed_in(),
                _ => panic!("resident clock process missing"),
            };
        assert!(
            !clock(&world),
            "clock opened while owner {blocked_by} blocked field input"
        );

        world.talk_action_running = false;
        interpreter.flags.set(0, false);
        interpreter.flags.set(99, false);
        world.run_field_control(&mut FieldAssets, 1.0, pad, &mut interpreter)?;
        assert!(
            clock(&world),
            "holding L1 after the owner releases opens the clock"
        );

        world.talk_action_running = true;
        world.run_field_control(&mut FieldAssets, 1.0, pad, &mut interpreter)?;
        assert!(world.messages.windows.session_clock_invalidated);
        world.messages.windows.run(1, 1.0, None, None);
        if let WindowProcessState::Clock(clock) =
            &world.messages.windows.get(CLOCK_WINDOW_ID).unwrap().state
        {
            assert!(!clock.framed_in());
            assert!(clock.snapshot().exit_elapsed_frames.is_some());
        }
    }
    Ok(())
}

#[test]
fn successful_talk_replaces_running_lasting_motion_with_idle_one() {
    let mut intent = select_intent(2.0, 1.0, 90.0, true, 0, 1, 1);
    let running_yaw = intent.yaw;
    assert_eq!((intent.motion, intent.group), (2, 1));

    select_talk_stop(&mut intent);

    assert_eq!((intent.motion, intent.group, intent.rate), (1, 0, 1.0));
    assert_eq!(intent.yaw, running_yaw);
    let mut slow = select_intent(2.0, 1.0, 25.0, true, 0, 1, 1);
    select_talk_stop(&mut slow);
    assert_eq!(
        (slow.motion, slow.group, slow.rate),
        (1, 0, 0.5),
        "successful CheckAround bypasses the later rate-reset block"
    );
}

#[test]
fn feather_earring_rate_requests_ground_smoke_every_base_minus_speed_frames() -> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let (mut world, id, interpreter) = field_world()?;
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "hero-speed-smoke".into(),
        std::sync::Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )
    .unwrap();
    let ready = seed.ready_mut().unwrap();
    world.install_session_seed(ready.clone());
    world.policy.current_character = 1;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.collision_present = true;
    actor.attributes = Some(crate::actors::AttributeFacts {
        ground_effect: true,
        ..Default::default()
    });
    // |xz| = 10 against the <160 base 24: the request fires once +2C reaches 14.
    actor.floor.previous_velocity = [6.0, -3.0, 8.0, 0.0];
    for _ in 0..20 {
        world.run_hero_speed_smoke(1.0, &interpreter)?;
    }
    assert!(!world.actors.get(id).unwrap().ground_navigator_pulse);
    assert_eq!(world.hero_speed_smoke_timer, 0.0);

    let ready = seed.ready_mut().unwrap();
    ready.state.set_hero_speed_setting(150);
    world.install_session_seed(ready.clone());
    world.policy.current_character = 1;
    let calls = (1..=30)
        .find(|_| {
            world.run_hero_speed_smoke(1.0, &interpreter).unwrap();
            world.actors.get(id).unwrap().ground_navigator_pulse
        })
        .unwrap_or(0);
    assert_eq!((calls, world.hero_speed_smoke_timer), (15, 0.0));
    Ok(())
}
