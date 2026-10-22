use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    combat::{runtime::BattleRuntime, setup::BattleSetup},
    flags::EventFlags,
    rng::EngineRandom,
    world::application::ProcessTask,
};

struct NoSources;
impl EventAssets for NoSources {}

fn world() -> World {
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Strict;
    let mut world = World::new(GameBuild::Usa, policy);
    world.battle.runtime = Some(BattleRuntime::new(BattleSetup::default(), false));
    world
}

fn admit(world: &mut World, readiness: u8) {
    world.application.records[0] = ProcessTask {
        number: 4,
        status: if readiness == 3 { 6 } else { 7 },
        task_present: true,
        task_ready_byte: u8::from(readiness == 4),
        ..Default::default()
    };
}

fn interpreter() -> Interpreter {
    Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    )
}

fn actor(world: &mut World, variant: u32) -> io::Result<ActorId> {
    match world
        .actors
        .create(countdown::CHARACTER, variant, None, 0)?
    {
        CreateOutcome::Created(id) => Ok(id),
        _ => Err(io::Error::other("countdown test actor was not created")),
    }
}

fn manager(world: &mut World) -> io::Result<&mut CountdownWindow> {
    world
        .battle
        .presentation
        .countdown
        .as_mut()
        .ok_or_else(|| io::Error::other("countdown test facade absent"))
}

#[test]
fn global30_seeks_the_actor_without_advancing_timer_and_stop_resume_checkpoint_is_exact()
-> io::Result<()> {
    let mut world = world();
    let mut interpreter = interpreter();
    admit(&mut world, 4);
    world.battle_window_message(15, 1)?;
    let id = actor(&mut world, 0)?;
    manager(&mut world)?.state = CountdownState::Run;
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?
        .anim
        .set_data_attached();
    interpreter.values.global[30] = 1800;
    let random = interpreter.random.clone();
    world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
    assert_eq!(interpreter.values.global[30], 1800);
    let actor = world
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    assert_eq!(actor.anim.counter(), 4140.0);
    assert!(actor.anim.frame_pending());
    world.battle_window_message(15, 4)?;
    world.battle_window_message(15, 8)?;
    world.battle_window_message(15, 13)?;
    assert_eq!(world.messages.obi_window_result, 2);
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        saved.restore(&mut world)?;
        interpreter.values.global[30] = 900;
        world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("actor absent"))?
            .animation
            .halt_flags_90 = 0x80;
        world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
        let actor = world
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("actor absent"))?;
        assert_eq!(actor.animation.halt_flags_90, 1);
        assert_eq!(actor.anim.counter(), 4140.0);
        assert!(actor.render.no_render);
        world.battle_window_message(15, 3)?;
        world.battle_window_message(15, 9)?;
        world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
        let actor = world
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("actor absent"))?;
        assert_eq!(actor.animation.halt_flags_90, 0);
        assert_eq!(actor.anim.counter(), 5040.0);
        assert!(!actor.render.no_render);
        assert_eq!(interpreter.random, random);
        outcomes.push(world.seeded_digest("countdown-source-frame".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    world.end_battle_presentation_windows_with_scripts(&mut NoSources, Some(&mut interpreter))?;
    assert!(world.actors.get(id).is_none());
    assert!(world.battle.presentation.countdown.is_none());
    Ok(())
}
