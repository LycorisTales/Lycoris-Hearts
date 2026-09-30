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
    words.extend(command(0x16, 0, &[303, 1]));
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
fn condition_0f_is_unowned_before_preparation_and_after_preview_battle() -> io::Result<()> {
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
        EngineRequest::from_family(origin, decoded_command(0x16, 0, &[303, 1])),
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
    assert_eq!(world.battle_transition.script_condition_finish_word(), None);
    assert_eq!(world.battle_transition.script_system_parameter_5(), None);
    assert!(
        (WorldHost {
            world: &mut world,
            assets: &mut assets
        })
        .condition_base(0x0f, 0, 0, &slots)
        .is_none()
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
