//! A test-only fixture using the production Session publisher and digest.
use super::*;
use crate::world::background_global::EmptyMapFixtureAssets;

pub(crate) fn snapshot_for(world: &World, interpreter: &Interpreter) -> io::Result<TickSnapshot> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "native-battle-digest-fixture".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: [0x0144_5645, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let options = SessionOptions::new(interpreter.flags.clone(), interpreter.random.clone());
    let mut session = PlaybackSession::start(prepared, Box::new(EmptyMapFixtureAssets), options)?;
    // Publication observes the retained owners. It performs no Script/Actors/
    // BattleMain Run and cannot manufacture a battle action or outcome.
    session.world = world.clone();
    session.interpreter = interpreter.clone();
    session.publish(
        1.0,
        &RunReport {
            tick: interpreter.tick(),
            active: interpreter.active_slots(),
            ..Default::default()
        },
        None,
    )
}

#[test]
fn native_model_selector_is_part_of_the_actual_published_snapshot_digest() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(actor) = world.actors.create(45, 0, None, 0)? else {
        return Err(io::Error::other("snapshot fixture actor was not created"));
    };
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let before = snapshot_for(&world, &interpreter)?;
    assert_eq!(before.actors[0].modelling_selector, None);
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(1);
    let selected = snapshot_for(&world, &interpreter)?;
    assert_eq!(selected.actors[0].modelling_selector, Some(1));
    assert_ne!(selected.digest(), before.digest());
    checkpoint.restore(&mut world)?;
    assert_eq!(
        snapshot_for(&world, &interpreter)?.digest(),
        before.digest()
    );
    Ok(())
}
