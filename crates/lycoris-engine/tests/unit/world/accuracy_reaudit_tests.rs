//! Character parameter, scheduling, and world-state regression tests.
use super::*;
use crate::{actors::CreateOutcome, checkpoint::WorldState};

#[path = "playtest_vibration_tests.rs"]
mod playtest_vibration;

struct Assets;
impl EventAssets for Assets {}

#[test]
fn movement_fast_random_survives_camera_transition_and_restore() -> io::Result<()> {
    let mut policy = PlaybackPolicy::default();
    policy.particle_fast_seed = 123;
    let mut world = World::new(GameBuild::Usa, policy);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor
        .movement
        .vibration_position(crate::movement::VibrationParams {
            attribute: 1,
            count: crate::movement::VibrationCount::Frames(2.),
            field_0c: 0.,
            field_10: std::f32::consts::FRAC_PI_2,
            field_14: 0.,
            field_18: 10.,
            field_1c: 0.,
            field_20: 5.,
            field_24: 1.,
        });
    let saved = WorldState::capture(&world);
    for _ in 0..2 {
        world.run_actors(&mut Assets, 1.)?;
        world.run_camera(&mut Assets, 1.)?;
        // Two USA2BE884 draws from the single 37EDE0 word seeded123.
        assert_eq!(world.particles.random().parts().0.seed(), 1_868_869_221);
        assert_eq!(world.faces.fast_random_state().seed(), 1_868_869_221);
        assert_eq!(world.camera_system.system.noise_seed(), 1_868_869_221);
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn field_transition_restores_owned_state_and_next_run() -> io::Result<()> {
    use super::field_transition_runtime::{FieldTransition, PartyWeaponPreload};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!()
    };
    for (state, held) in [(1, false), (3, true)] {
        world.field_transition = Some(FieldTransition {
            state,
            staged_map: Some(49),
            fade_seen_held: true,
            attach_data_held: held,
        });
        world.field_transition_flags = vec![(99, true)];
        world.field_party_weapon_preloads[0] = PartyWeaponPreload {
            character: 7,
            weapons: [20, 10],
        };
        let original = world.seeded_digest("checkpoint".into());
        let saved = WorldState::capture(&world);
        world.field_transition = None;
        assert_ne!(world.seeded_digest("checkpoint".into()), original);
        world.field_transition_flags.clear();
        world.field_party_weapon_preloads = Default::default();
        saved.restore(&mut world)?;
        assert_eq!(world.field_transition, saved.field_transition);
        assert_eq!(world.field_transition_flags, [(99, true)]);
        assert_eq!(world.field_party_weapon_preloads[0].weapons, [20, 10]);
        assert_eq!(world.seeded_digest("checkpoint".into()), original);
        if state == 1 {
            world.run_field_transition(&mut Assets, id, 7, |_, _, _| Ok(true))?;
            assert_eq!(world.field_transition.unwrap().state, 5);
            assert!(world.model_resources.fast());
        }
    }
    Ok(())
}

#[test]
fn held_confirm_does_not_interrupt_native_wait() -> io::Result<()> {
    use crate::message::{
        FixedPitch, MessagePacket, PAD_CONFIRM, PadInput, PageStyle, TalkConfig, TalkRuntime,
    };
    let mut raw = Vec::new();
    for v in [1u32, 1] {
        raw.extend(v.to_le_bytes());
    }
    for v in [1u16, 0] {
        raw.extend(v.to_le_bytes());
    }
    // Sentence, speed256, glyph96, interruptible wait60, End.
    raw.extend([
        15, 37, 0, 0, 1, 0, 7, 16, 0, 1, 96, 0, 15, 32, 60, 0, 3, 0, 15, 0,
    ]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 65536)?;
    let mut original = TalkRuntime::new(TalkConfig::default());
    assert!(original.start(&packet));
    for _ in 0..3 {
        original.step(&packet, &FixedPitch, PadInput::none())?;
    }

    assert_eq!(original.snapshot(3).wait_remaining, 58.);
    let mut held = original.clone();
    held.step(
        &packet,
        &FixedPitch,
        PadInput {
            trigger: 0,
            held: PAD_CONFIRM,
            ..PadInput::none()
        },
    )?;
    assert!(held.waiting());
    assert_eq!(held.snapshot(4).wait_remaining, 57.);
    let mut pressed = original;
    pressed.step(&packet, &FixedPitch, PadInput::press())?;
    assert!(!pressed.waiting());
    Ok(())
}
