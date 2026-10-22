//! Synthetic coverage for the shared personal-parameter getter used by dialogue.
use crate::common::{evd, header};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    world::{NoAssets, PlaybackPolicy, World, WorldHost},
};
use std::io;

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
