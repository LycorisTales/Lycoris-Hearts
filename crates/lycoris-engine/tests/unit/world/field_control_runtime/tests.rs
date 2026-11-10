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
