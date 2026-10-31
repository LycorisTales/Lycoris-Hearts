//! Native-qualified field reset branch for condition 0F.
use crate::common::decoded_command;
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::request::{EngineRequest, RequestOrigin},
    interpreter::{ConditionSlots, ScriptHost},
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
fn condition_0f_tracks_the_native_running_battle_and_checkpoint_restore() -> io::Result<()> {
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
    let mut assets = ScriptAsset(Arc::from([0u8; 4].as_slice()));
    let slots = ConditionSlots::new(&[], 0);
    // Startup's ResetParameter zeroed Radi+0x31C before any script ran.
    assert_eq!(
        world.battle_transition.script_condition_finish_word(),
        Some(0)
    );
    assert!(
        (WorldHost {
            world: &mut world,
            assets: &mut assets
        })
        .condition_base(0x0f, 0, 0, &slots)
        .is_some()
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
