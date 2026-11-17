use super::*;

/// The scene advances the world clock after its game-mode change: the field
/// mode change's last stage clears config flag 0, and the clock runs in that
/// same Run.
#[test]
fn the_clock_runs_in_the_run_whose_mode_change_clears_flag_0() -> io::Result<()> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "clock-after-mode-change-fixture".into(),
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
        payload: [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    let mut session = PlaybackSession::start(prepared, Box::new(crate::world::NoAssets), options)?;
    let clock = &mut session.world.map.world_clock;
    clock.enabled = true;
    clock.running = [true, false];
    clock.counters = [1000, 0];
    session.interpreter.flags.set(0, true);
    session.world.game_mode.pending = 1;
    session.world.game_mode.stage = 4;
    session.run()?;
    assert_eq!(session.world.game_mode.pending, 0);
    assert!(!session.interpreter.flags.get(0));
    assert_eq!(
        session.world.map.world_clock.counters[0],
        1000 + crate::world::clock::WorldClock::sync_delta(session.world.game_speed)
    );
    Ok(())
}
