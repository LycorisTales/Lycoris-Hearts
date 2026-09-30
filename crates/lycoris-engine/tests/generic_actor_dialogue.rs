//! Synthetic coverage for the shared personal-parameter getter used by dialogue.
use crate::common::{evd, header};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    world::{NoAssets, PlaybackPolicy, World, WorldHost},
};
use std::io;

#[test]
fn interaction_parameter_without_a_person_record_returns_zero_and_does_not_write() -> io::Result<()>
{
    for build in [GameBuild::Usa, GameBuild::Japan] {
        for seeded in [false, true] {
            let mut world = World::new(build, PlaybackPolicy::default());
            if seeded {
                let seed = SessionSeed::blank(
                    build,
                    "synthetic interaction parameter".into(),
                    vec![0; ITEM_PARAMETER_BYTES].into(),
                )?;
                world.install_session_seed(seed.ready().unwrap().clone());
            }
            for number in [305, 1400, u32::MAX] {
                for variant in [0, 100] {
                    let mut host = WorldHost {
                        world: &mut world,
                        assets: &mut NoAssets,
                    };
                    assert_eq!(host.character_parameter(number, variant, 17, None), Some(0));
                    assert_eq!(
                        host.character_parameter(number, variant, 17, Some(9)),
                        Some(0)
                    );
                }
            }
            assert_eq!(world.stats().character_parameter_writes, 0);
            assert!(
                WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                }
                .accuracy_fault()
                .is_none()
            );
        }
    }
    Ok(())
}

#[test]
fn generic_actor_conditional_end_does_not_enter_the_next_dialogue_branch() -> io::Result<()> {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        for actor_present in [false, true] {
            let mut world = World::new(build, PlaybackPolicy::default());
            world.field_active = true;
            if actor_present {
                world.actors.create(1400, 100, None, 0)?;
            }
            let mut interpreter =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(3));
            // A dialogue branch ends when its default character's interaction
            // parameter is zero. Reaching the following flag would represent
            // falling through into another mutually exclusive dialogue.
            let payload = evd(&[
                0,
                0,
                header(0x05, 2, 0x07, false),
                17 << 16,
                0,
                header(0x10, 1, 0, false),
                300 | (1 << 16),
                header(0, 0, 0, false),
            ]);
            for _ in 0..2 {
                let mut host = WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                };
                interpreter.set_prepared_script_number(
                    &mut host,
                    payload.clone().into(),
                    1,
                    1,
                    1400,
                    100,
                    0.0,
                )?;
                for _ in 0..4 {
                    interpreter.run(&mut host)?;
                }
                assert!(!interpreter.flags.get(300));
                assert!(!interpreter.slots().iter().any(|slot| slot.live()));
                assert!(host.accuracy_fault().is_none());
            }
        }
    }
    Ok(())
}
