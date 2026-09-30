use crate::common::{command, evd};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    script::Cursor,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::{io, sync::Arc};

struct Scripts {
    caller: Arc<[u8]>,
    queries: Vec<u32>,
}
impl EventAssets for Scripts {
    fn event_script(&mut self, _file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        self.queries.push(script);
        Ok(matches!(script, 1 | 298).then(|| self.caller.clone()))
    }
}
fn setup(id: u8, word0: u32, word1: u32) -> io::Result<(Interpreter, World, Scripts)> {
    let mut words = vec![0, 0];
    words.extend(command(0x05, id, &[word0, word1]));
    words.extend(command(0x0f, 0, &[]));
    let mut assets = Scripts {
        caller: Arc::from(evd(&words)),
        queries: Vec::new(),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.event_file = Some(1);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(19),
    );
    interpreter.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        1,
        1,
        0,
        0,
        0.0,
    )?;
    Ok((interpreter, world, assets))
}
fn add_running(interpreter: &mut Interpreter, script: u32) {
    let slot = interpreter.slot_mut(1).expect("slot1");
    slot.script_number = script;
    slot.defaults.status = 1;
    slot.cursor = Cursor(Some(12));
    slot.pause_mask = 1;
}
fn run(interpreter: &mut Interpreter, world: &mut World, assets: &mut Scripts) -> io::Result<bool> {
    interpreter.run(&mut WorldHost { world, assets })?;
    Ok(!interpreter.slot(0).expect("caller").live())
}
#[test]
fn immediate_global_and_local_script_numbers_reach_the_same_real_search() -> io::Result<()> {
    for (word1, global, local) in [
        (298, None, None),
        (0x2000_0003, Some(298), None),
        (0x2000_03e8, None, Some(298)),
    ] {
        for invert in [false, true] {
            let (mut interpreter, mut world, mut assets) =
                setup(if invert { 0x8a } else { 0x0a }, 0, word1)?;
            if let Some(value) = global {
                interpreter.values.global[3] = value;
            }
            if let Some(value) = local {
                interpreter.slot_mut(0).expect("caller").values.local[0] = value;
            }
            add_running(&mut interpreter, 298);
            let rng = interpreter.random.state();
            assert_eq!(run(&mut interpreter, &mut world, &mut assets)?, !invert);
            assert_eq!(interpreter.random.state(), rng);
            assert!(
                (WorldHost {
                    world: &mut world,
                    assets: &mut assets
                })
                .accuracy_fault()
                .is_none()
            );
        }
    }
    Ok(())
}
#[test]
fn full_width_dynamic_script_number_is_not_truncated_and_missing_is_false() -> io::Result<()> {
    for (wanted, live, expected) in [
        (0x1_012a, 0x1_012a, true),
        (0x1_012a, 298, false),
        (299, 298, false),
    ] {
        let (mut interpreter, mut world, mut assets) = setup(0x0a, 0, 0x2000_0003)?;
        interpreter.values.global[3] = wanted;
        add_running(&mut interpreter, live);
        assert_eq!(run(&mut interpreter, &mut world, &mut assets)?, expected);
    }
    Ok(())
}
#[test]
fn random_event_value_uses_old_number_and_refreshes_shared_rng_exactly_once() -> io::Result<()> {
    let (mut interpreter, mut world, mut assets) = setup(0x0a, 0, 0x2000_0000)?;
    interpreter.values.global[0] = 298;
    add_running(&mut interpreter, 298);
    let mut expected = interpreter.random.clone();
    let next = expected.next_event_value() & 0x7fff_ffff;
    assert!(run(&mut interpreter, &mut world, &mut assets)?);
    assert_eq!(interpreter.values.global[0], next);
    assert_eq!(interpreter.random.state(), expected.state());
    Ok(())
}
#[test]
fn event_number_address_probe_keeps_native_mode_and_missing_result() -> io::Result<()> {
    for (word0, word1, value, expected) in [
        (0x0100_0000, 0xb000_0003, 298, true),
        (0x0100_0000, 0xb000_0003, 299, false),
        (0, 0x3000_0003, 298, false),
    ] {
        let (mut interpreter, mut world, mut assets) = setup(0x0a, word0, word1)?;
        interpreter.values.global[3] = value;
        let resolved = world.stats().nested_starts_resolved;
        assert_eq!(run(&mut interpreter, &mut world, &mut assets)?, expected);
        assert_eq!(world.stats().nested_starts_resolved, resolved);
        if word0 != 0 {
            assert_eq!(assets.queries.last(), Some(&value));
        }
    }
    Ok(())
}
#[test]
fn field_condition_has_global_values_but_no_caller_locals() -> io::Result<()> {
    let (mut interpreter, mut world, mut assets) = setup(0x0a, 0, 298)?;
    add_running(&mut interpreter, 298);
    interpreter.values.global[3] = 298;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    let global = interpreter.field_condition(&mut host, 0x0a, 0x2000_0003u64 << 32);
    assert!(global.result);
    let no_local = interpreter.field_condition(&mut host, 0x0a, 0x2000_03e8u64 << 32);
    assert!(!no_local.result);
    Ok(())
}

#[test]
fn all_character_land_condition_preserves_native_rng_order_and_inversion() -> io::Result<()> {
    use lycoris_engine::actors::CreateOutcome;
    for (id, lands, expected) in [
        (0x0b, vec![3, 7], true),
        (0x0b, vec![7, 3], true),
        (0x8b, vec![7, 7], true),
        (0x8b, vec![7, 3], false),
        (0x0b, vec![], false),
        (0x8b, vec![], true),
    ] {
        let (mut interpreter, mut world, mut assets) = setup(id, 0x9000_0000, 1000)?;
        interpreter.slot_mut(0).unwrap().values.local[0] = 7;
        for (index, land) in lands.iter().enumerate() {
            let CreateOutcome::Created(actor_id) =
                world.actors.create(index as u32 + 1, 0, None, 0)?
            else {
                panic!("actor");
            };
            let actor = world.actors.get_mut(actor_id).unwrap();
            actor.data_attached = true;
            actor.floor.land_normal = *land;
        }
        assert_eq!(run(&mut interpreter, &mut world, &mut assets)?, expected);
        // Re-evaluate with global zero as RHS: its refreshed full-width random
        // value cannot match the 8-bit land, so only an initial equality stops.
        let rng_before = interpreter.random.clone();
        let mut rng_expected = rng_before.clone();
        let random_draws = if lands.is_empty() {
            0
        } else if lands[0] == 7 {
            1
        } else {
            lands.len()
        };
        for _ in 0..random_draws {
            rng_expected.next_event_value();
        }
        interpreter.values.global[0] = 7;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        let _ = interpreter.field_condition(&mut host, 0x0b, 0x9000_0000);
        assert_eq!(interpreter.random.state(), rng_expected.state());
    }
    Ok(())
}
