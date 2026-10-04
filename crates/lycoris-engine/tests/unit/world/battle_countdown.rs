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

struct AbsentModel;
impl EventAssets for AbsentModel {
    fn character_file_source_owned(&self) -> bool {
        true
    }
}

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
fn strict_script_start_requires_ready_task_and_duplicate_preserves_status_and_r18() -> io::Result<()>
{
    let mut world = world();
    let mut interpreter = interpreter();
    interpreter.context.build = GameBuild::Usa;
    let script =
        |words: &[u32], interpreter: &mut Interpreter, world: &mut World| -> io::Result<()> {
            let bytes: Arc<[u8]> = [0x0144_5645, 0, 0]
                .into_iter()
                .chain(words.iter().copied())
                .chain([0])
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into();
            let mut host = WorldHost {
                world,
                assets: &mut NoSources,
            };
            let start =
                interpreter.set_prepared_script_number(&mut host, bytes, 1, 1, 0, 0, 0.0)?;
            let slot = start
                .slot
                .ok_or_else(|| io::Error::other("countdown test script absent"))?;
            interpreter.step_process(&mut host, slot)?;
            Ok(())
        };
    for readiness in [3, 5] {
        admit(&mut world, readiness);
        interpreter.values.global[18] = 99;
        script(&[0x8000_011b, 0x0001_000f], &mut interpreter, &mut world)?;
        assert!(world.battle.presentation.countdown.is_none());
        assert_eq!(interpreter.values.global[18], 99);
    }
    admit(&mut world, 4);
    script(
        &[0x8000_011b, 0x0001_000f, 0x0000_011b, 0x0007_000f],
        &mut interpreter,
        &mut world,
    )?;
    assert_eq!(interpreter.values.global[18], 0);
    assert_eq!(manager(&mut world)?.state(), CountdownState::Create);
    assert!(!manager(&mut world)?.framing());
    assert_eq!(
        world
            .messages
            .open_windows
            .iter()
            .filter(|id| **id == 15)
            .count(),
        1
    );
    assert!(
        world.messages.windows.get(15).is_none(),
        "native countdown never creates an opaque generic window"
    );
    world.battle_window_message(15, 8)?;
    interpreter.values.global[18] = 123;
    let saved = *manager(&mut world)?;
    script(&[0x8000_011b, 0x0001_000f], &mut interpreter, &mut world)?;
    assert_eq!(*manager(&mut world)?, saved);
    assert_eq!(interpreter.values.global[18], 123);
    script(&[0x8000_011b, 0x000d_000f], &mut interpreter, &mut world)?;
    assert_eq!(interpreter.values.global[18], 3);
    script(&[0x8000_011b, 0x0005_000f], &mut interpreter, &mut world)?;
    assert_eq!(interpreter.values.global[18], 0);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn stopped_loading_waits_before_frame_and_never_attaches_pending_source() -> io::Result<()> {
    let mut world = world();
    let mut interpreter = interpreter();
    admit(&mut world, 4);
    world.battle_window_message(15, 1)?;
    let id = actor(&mut world, 7)?;
    manager(&mut world)?.variant = 7;
    manager(&mut world)?.state = CountdownState::Load;
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?
        .shared_model_load = Some(1 | (1 << 5));
    world.battle_window_message(15, 11)?;
    world.battle_window_message(15, 8)?;
    for _ in 0..3 {
        world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
        assert_eq!(manager(&mut world)?.state(), CountdownState::Load);
    }
    world.battle_window_message(15, 9)?;
    world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
    assert_eq!(manager(&mut world)?.state(), CountdownState::Load);
    let actor = world
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    assert!(!actor.data_attached);
    assert!(actor.anim.next_parked().is_none());
    world.battle_window_message_with_scripts(&mut NoSources, Some(&mut interpreter), 15, 2)?;
    assert!(world.actors.get(id).is_none());
    assert!(world.battle.presentation.countdown.is_none());
    assert!(!world.messages.open_windows.contains(&15));
    Ok(())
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

#[test]
fn source_load_failure_releases_created_actor_and_external_deletion_retires_on_next_run()
-> io::Result<()> {
    let mut world = world();
    let mut interpreter = interpreter();
    admit(&mut world, 4);
    world.battle_window_message(15, 1)?;
    world.battle_window_message(15, 7)?;
    world.run_battle_countdown_window(&mut AbsentModel, &mut interpreter)?;
    assert!(world.battle.presentation.countdown.is_none());
    assert!(
        world
            .actors
            .find_any_variant(countdown::CHARACTER)
            .is_none()
    );
    world.battle_window_message(15, 1)?;
    manager(&mut world)?.state = CountdownState::Run;
    world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
    assert_eq!(manager(&mut world)?.state(), CountdownState::Finish);
    assert!(world.messages.open_windows.contains(&15));
    world.run_battle_countdown_window(&mut NoSources, &mut interpreter)?;
    assert!(world.battle.presentation.countdown.is_none());
    assert!(!world.messages.open_windows.contains(&15));
    Ok(())
}
