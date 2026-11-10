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

/// CGame::CharacterControlByJoyPad USA387FCC..387FE0: a newly pressed Circle
/// removes Cross from the new-press word, so the kick test (3889E4) fails.
#[test]
fn a_new_circle_press_takes_cross_out_of_the_kick_test() -> io::Result<()> {
    struct KickAssets;
    impl EventAssets for KickAssets {
        fn field_motion_presence(
            &mut self,
            disk: lycoris_core::DiskIndex,
            set: u32,
            option: u8,
        ) -> io::Result<Option<u8>> {
            FieldAssets.field_motion_presence(disk, set, option)
        }
        fn ez_motion(
            &mut self,
            disk: lycoris_core::DiskIndex,
            request: u8,
            option: u8,
            slots: &[Option<u32>],
        ) -> io::Result<Option<EzResolution>> {
            FieldAssets.ez_motion(disk, request, option, slots)
        }
        fn field_action_present(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: u32,
            motion: u8,
        ) -> io::Result<Option<bool>> {
            Ok(Some(motion == 8))
        }
    }
    let cross = crate::pad::CROSS;
    for (pressed, kicks) in [(cross, true), (cross | crate::pad::CIRCLE, false)] {
        let (mut world, id, mut interpreter) = field_world()?;
        world.run_field_control(
            &mut KickAssets,
            1.0,
            Ps2PadState {
                connected: true,
                pressed,
                held: pressed,
                ..Default::default()
            },
            &mut interpreter,
        )?;
        assert_eq!(
            world.actors.get(id).unwrap().kick_requested,
            kicks,
            "new-press word {pressed:#06x}"
        );
    }
    Ok(())
}

fn camp_ready_world() -> io::Result<(World, crate::actors::ActorId, Interpreter)> {
    let (mut world, id, interpreter) = field_world()?;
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
    Ok((world, id, interpreter))
}

fn triangle() -> Ps2PadState {
    Ps2PadState {
        connected: true,
        pressed: crate::pad::TRIANGLE,
        held: crate::pad::TRIANGLE,
        ..Default::default()
    }
}

/// CharacterControlByJoyPad 387F78..388010: a move class whose +0x1E4 (the
/// fall control section, ChangeSection 2B24F4) is nonzero blocks the camp
/// buttons.
#[test]
fn a_falling_hero_cannot_open_the_camp() -> io::Result<()> {
    let (mut world, id, mut interpreter) = camp_ready_world()?;
    let mut fall = crate::fall_control::FallController::fresh();
    fall.section = 2;
    world.actors.get_mut(id).unwrap().fall = Some(fall);
    world.run_field_control(&mut FieldAssets, 1., triangle(), &mut interpreter)?;
    assert_eq!(world.game_mode.pending, 0);
    assert!(!interpreter.flags.get(0));
    Ok(())
}

/// 3880BC..388150 play the SE and call ChangeGameMode 2C2E50 with no gate of
/// their own; a refusal (here Radi+0x174 bits 2-3, 2C2F18) stores config
/// flag 0 = 0 (2C2F38) and the Run ends with CGame in Step5 state 1.
#[test]
fn a_refused_camp_request_still_plays_the_se_and_returns() -> io::Result<()> {
    let (mut world, _, mut interpreter) = camp_ready_world()?;
    world.application.flags_174 |= 0x04;
    world.run_field_control(&mut FieldAssets, 1., triangle(), &mut interpreter)?;
    assert_eq!(world.game_mode.pending, 0);
    assert!(!interpreter.flags.get(0));
    assert_eq!(world.application.field_game.step5_state, 1);
    assert!(world.audio_requests.iter().any(|request| matches!(
        request.kind,
        super::super::audio::AudioRequestKind::SePlay { bank: 0, id: 5, .. }
    )));
    Ok(())
}

/// 3883D0..388424: fmodf(3pi/2 - atan2f(z, x), 2pi). Looking down +x gives
/// atan2f(0, 1) = 0, so the yaw is 3pi/2 itself.
#[test]
fn field_camera_yaw_is_three_half_pi_minus_the_look_heading() {
    assert_eq!(field_camera_yaw(1.0, 0.0).to_bits(), 0x4096_cbe4);
}

/// CGame::Step5 383A90..383B54: once Radi+0x1AC no longer holds the camp
/// mode, Radi+0x176 bit5 is set and CGame returns to Step2; that Run runs no
/// field control.
#[test]
fn step5_returns_to_step2_after_the_camp_mode() -> io::Result<()> {
    let (mut world, _, mut interpreter) = camp_ready_world()?;
    world.application.field_game.step5_state = 2;
    world.application.flags_176 &= !0x20;
    world.run_field_control(&mut FieldAssets, 1., triangle(), &mut interpreter)?;
    assert_eq!(world.application.field_game.step5_state, 0);
    assert_ne!(world.application.flags_176 & 0x20, 0);
    assert_eq!(world.game_mode.pending, 0, "no Step2 in the Step5 Run");
    Ok(())
}

/// CharacterControlByJoyPad 387F24..387F2C: CGame+0x34 bit0 (the port's
/// `talk_action_running`) returns before any test, the camp buttons included.
#[test]
fn the_talk_lock_returns_before_the_camp_buttons() -> io::Result<()> {
    let (mut world, _, mut interpreter) = camp_ready_world()?;
    world.talk_action_running = true;
    world.run_field_control(&mut FieldAssets, 1., triangle(), &mut interpreter)?;
    assert_eq!(world.game_mode.pending, 0);
    assert!(!interpreter.flags.get(0));
    assert_eq!(world.application.field_game.step5_state, 0);
    Ok(())
}

/// 3889A0..3889B0 and 388A38..388A48: CGame+0x28 blocks CheckAround and
/// +0x24 the kick start; both count down by the sync each Run (3888E8).
#[test]
fn lockout_timers_block_the_kick_start() -> io::Result<()> {
    let (mut world, id, mut interpreter) = field_world()?;
    world.application.field_game.kick_wait = 2.0;
    let cross = Ps2PadState {
        connected: true,
        pressed: crate::pad::CROSS,
        held: crate::pad::CROSS,
        ..Default::default()
    };
    world.run_field_control(&mut FieldAssets, 1.0, cross, &mut interpreter)?;
    assert!(!world.actors.get(id).unwrap().kick_requested);
    assert_eq!(world.application.field_game.kick_wait, 1.0);
    Ok(())
}

struct ExitAssets;
impl EventAssets for ExitAssets {
    fn field_motion_presence(
        &mut self,
        disk: lycoris_core::DiskIndex,
        set: u32,
        option: u8,
    ) -> io::Result<Option<u8>> {
        FieldAssets.field_motion_presence(disk, set, option)
    }
    fn ez_motion(
        &mut self,
        disk: lycoris_core::DiskIndex,
        request: u8,
        option: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        FieldAssets.ez_motion(disk, request, option, slots)
    }
    fn map_exit_records(&mut self, _: u32) -> io::Result<Vec<crate::field_transition::ExitRecord>> {
        Ok(vec![crate::field_transition::ExitRecord {
            conditions: [crate::field_transition::ExitCondition { id: 0, operand: 0 }; 4],
            destination: 0,
            entrance: 0,
            exit_id: 3,
            script: 5,
        }])
    }
}

/// The hero standing on exit 3 (land atari byte 2, attribute 0x10) under
/// ordinary field control: CharacterControlByJoyPad reaches its tail ChangeMap
/// 388C10, so the exit consumer runs the exit's map script.
fn walk_into_exit(talk_lock: bool) -> io::Result<Vec<super::super::PendingScriptStart>> {
    let (mut world, id, mut interpreter) = field_world()?;
    world.map.displayed = Some(5);
    world.talk_action_running = talk_lock;
    let actor = world.actors.get_mut(id).unwrap();
    actor.floor.land_normal = 3 << 16;
    actor.floor.attribute = 0x10;
    world.run_field_control(
        &mut ExitAssets,
        1.0,
        Ps2PadState {
            connected: true,
            ..Default::default()
        },
        &mut interpreter,
    )?;
    world.run_field_transition(&mut ExitAssets, id, 1, |_, _, _| Ok(true))?;
    Ok(world.pending_script_starts)
}

#[test]
fn walking_into_an_exit_under_field_control_starts_it() -> io::Result<()> {
    let starts = walk_into_exit(false)?;
    assert!(
        starts
            .iter()
            .any(|start| start.mode == 3 && start.script == 5)
    );
    Ok(())
}

/// 387F24..387F2C: with CGame+0x34 bit0 (the talk lock) field control returns
/// before either ChangeMap call, so the exit is not taken.
#[test]
fn the_talk_lock_keeps_the_hero_out_of_exits() -> io::Result<()> {
    let starts = walk_into_exit(true)?;
    assert!(!starts.iter().any(|start| start.mode == 3));
    Ok(())
}

/// CGame::Step5 383AC0..383B54 → PreLoad_PartyEquipment(true) 3833E0 →
/// PreLoad_PartyWeapons 296490: the Run after Camp rebuilds the party weapon
/// preload slots from the current party.
#[test]
fn step5_reloads_the_party_weapon_preloads() -> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let (mut world, _, mut interpreter) = camp_ready_world()?;
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "step5-preload".into(),
        std::sync::Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )
    .unwrap();
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_party([3, 0, 0, 0, 0]);
    world.install_session_seed(ready.clone());
    world.application.field_game.step5_state = 1;
    world.run_field_control(
        &mut FieldAssets,
        1.,
        Ps2PadState::default(),
        &mut interpreter,
    )?;
    assert_eq!(world.application.field_game.step5_state, 0);
    assert_eq!(world.field_party_weapon_preloads[0].character, 3);
    Ok(())
}

/// GetCameraLookAt 1B47C0 reads column 2 of the camera matrix: the normalized
/// eye-to-target direction, not the raw difference. A roll (MakeLookAtMatrix
/// 1E8980 turns only columns 0 and 1) leaves it unchanged.
#[test]
fn camera_look_is_the_matrix_forward_column() -> io::Result<()> {
    let (eye, target) = ([10.0, -50.0, 7.0], [-122.0, -69.0, 329.0]);
    let rolled = crate::camera_runtime::look_at_world(eye, target, 0.4)?;
    let look = camera_look_xz(eye, target);
    assert_eq!(look, [rolled[0][2], rolled[2][2]]);
    assert_ne!(look, [target[0] - eye[0], target[2] - eye[2]]);
    Ok(())
}
