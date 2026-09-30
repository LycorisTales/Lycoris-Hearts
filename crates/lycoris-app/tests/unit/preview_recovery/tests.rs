use super::*;
use lycoris_engine::{
    commands::request::RequestOrigin,
    game_state::SessionSeed,
    placement::Vector3,
    playtime::PlayTime,
    world::{
        PlaybackPolicy,
        application::ProcessTask,
        battle_transition::{BattlePreparation, BattleRequest, BattleTransitionResult},
    },
};
use std::sync::Arc;

fn boundary() -> std::io::Result<World> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let SessionSeed::Ready(mut seed) = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "recovery-test".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    seed.state.config.set_current_character(1);
    seed.state.config.set_party([1, 22, 0, 0, 0]);
    seed.state.set_config_event_flag(120, true);
    world.install_session_seed(*seed);
    world.policy.accuracy = AccuracyPolicy::Preview;
    world.field_active = true;
    world.application.installed = true;
    world.application.records[0] = ProcessTask {
        status: 7,
        number: 2,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    world.map.displayed = Some(366);
    world.playtime = Some(PlayTime::new(111));
    world.actors.create(1, 0, None, 0)?;
    let id = world.actors.find(1, 0).unwrap();
    world.actors.get_mut(id).unwrap().placement.position = Vector3::new(12.5, -3.0, 44.25);
    world.battle_transition.sequence = 1;
    world.battle_transition.last_request = Some(BattleRequest {
        sequence: 1,
        origin: RequestOrigin {
            tick: 50,
            slot: 2,
            mode: 12,
            script: 0,
        },
        character: 22,
        variant: 0,
        alternate: true,
        preparation: BattlePreparation::default(),
        result: BattleTransitionResult::Unavailable,
    });
    Ok(world)
}

#[test]
fn recovery_retains_live_state_without_mutating_or_inventing_a_battle_result() -> std::io::Result<()>
{
    let mut world = boundary()?;
    let original = world.session_seed.clone();
    let recovery = PreviewFieldRecovery::battle_boundary(&world, 0).unwrap();
    let saved = recovery.state.unwrap();
    assert_eq!(world.session_seed, original);
    assert_eq!(saved.playtime, 111);
    assert_eq!(saved.state.config.field_map_and_stand(), (366, 0));
    assert_eq!(saved.state.config.hero_position()[0], 12.5f32.to_bits());
    assert!(saved.state.flags.get(120));
    assert_eq!(saved.state.config.party(), [1, 22, 0, 0, 0]);
    assert_eq!(
        world
            .battle_transition
            .last_request
            .as_ref()
            .unwrap()
            .result,
        BattleTransitionResult::Unavailable
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .set_config_event_flag(120, false);
    assert!(
        saved.state.flags.get(120),
        "capture stays at its completed boundary"
    );
    assert!(PreviewFieldRecovery::battle_boundary(&world, 1).is_none());
    world.policy.accuracy = AccuracyPolicy::Strict;
    assert!(PreviewFieldRecovery::battle_boundary(&world, 0).is_none());
    Ok(())
}

#[test]
fn unavailable_field_state_preserves_the_capture_failure() -> std::io::Result<()> {
    let mut world = boundary()?;
    world.application.records[0].task_ready_byte = 0;
    let recovery = PreviewFieldRecovery::battle_boundary(&world, 0).unwrap();
    assert_eq!(
        recovery.state.unwrap_err(),
        "normal save requires ready field task 2"
    );
    Ok(())
}
