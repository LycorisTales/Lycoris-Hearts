//! Native-qualified field reset branch for condition 0F.
use crate::common::{command, decoded_command, evd};
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::request::{EngineRequest, RequestOrigin},
    flags::EventFlags,
    interpreter::{ConditionSlots, Interpreter, ScriptHost},
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::{io, sync::Arc};

struct ScriptAsset(Arc<[u8]>);
impl EventAssets for ScriptAsset {
    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((file == 1 && script == 1).then(|| self.0.clone()))
    }
}

#[test]
fn authored_command_16_resets_condition_0f_before_next_branch() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x16, 0, &[303, 1, 0, 0, 0, 0]));
    words.extend(command(0x05, 0x0f, &[0, 0]));
    words.extend(command(0x0f, 0, &[]));
    let mut assets = ScriptAsset(Arc::from(evd(&words)));
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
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
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert!(world.battle_transition.preparation.configuration.is_some());
    assert_eq!(
        world.battle_transition.script_condition_finish_word(),
        Some(0)
    );
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert!(
        !interpreter.slot(0).expect("caller slot").live(),
        "zero halfword matches operand zero"
    );
    Ok(())
}

#[test]
fn condition_0f_tracks_the_native_running_battle_and_checkpoint_restore() -> io::Result<()> {
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
    let mut assets = ScriptAsset(Arc::from([0u8; 4].as_slice()));
    let slots = ConditionSlots::new(&[], 0);
    assert_eq!(world.battle_transition.script_condition_finish_word(), None);
    assert!(
        (WorldHost {
            world: &mut world,
            assets: &mut assets
        })
        .condition_base(0x0f, 0, 0, &slots)
        .is_none()
    );
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 1,
        script: 1,
    };
    world.execute(
        &mut assets,
        EngineRequest::from_family(origin, decoded_command(0x16, 0, &[303, 1, 0, 0, 0, 0])),
    )?;
    assert_eq!(
        world.battle_transition.script_condition_finish_word(),
        Some(0)
    );
    assert_eq!(world.battle_transition.script_system_parameter_5(), Some(1));
    let checkpoint = WorldState::capture(&world);
    world.execute(
        &mut assets,
        EngineRequest::from_family(origin, decoded_command(0x0a, 2, &[])),
    )?;
    assert!(world.battle_transition.last_request.is_some());
    assert_eq!(
        world.battle_transition.script_condition_finish_word(),
        Some(0)
    );
    assert_eq!(world.battle_transition.script_system_parameter_5(), Some(1));
    assert!(
        (WorldHost {
            world: &mut world,
            assets: &mut assets
        })
        .condition_base(0x0f, 0, 0, &slots)
        .is_some()
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.battle_transition.script_condition_finish_word(),
        Some(0)
    );
    assert_eq!(world.battle_transition.script_system_parameter_5(), Some(1));
    assert!(
        (WorldHost {
            world: &mut world,
            assets: &mut assets
        })
        .condition_base(0x0f, 0, 0, &slots)
        .is_some()
    );
    Ok(())
}

#[test]
fn battle_preparation_resolves_the_calling_scripts_local_handle_before_it_changes() -> io::Result<()>
{
    let mut words = vec![0, 0];
    words.extend(command(0x16, 0, &[388, 0, 9, 0, 5, 0, 0]));
    words.extend(command(0x14, 0, &[0x0f10, 1000, 1001 | (7 << 16)]));
    words.extend(command(0x17, 1, &[9953, 150, 0, 1]));
    words.extend(command(0x14, 0, &[0x0f10, 1000, 1002 | (3 << 16)]));
    words.extend(command(0x17, 1, &[9953, 151, 0, 1]));
    words.extend(command(0x00, 0, &[]));
    let mut assets = ScriptAsset(Arc::from(evd(&words)));
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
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
    for _ in 0..12 {
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
    }
    let orders = world.battle_transition.preparation.decoded.orders();
    assert_eq!(orders.len(), 2);
    assert_eq!((orders[0].character, orders[0].instance), (1001, 7));
    assert_eq!((orders[1].character, orders[1].instance), (1002, 3));
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .script_file(),
        0x8005
    );
    assert!(world.battle_transition.last_request.is_none());
    Ok(())
}
