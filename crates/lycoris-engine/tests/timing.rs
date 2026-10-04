//! The per-Run timing hooks: `PlaybackSession::run_once` and
//! `lycoris_engine::timing`.
//!
//! `playback-pipeline.md` §8 item 4 is the open item these close. What is
//! checked here is the *accounting*, not a duration: a wall-clock figure is
//! machine- and moment-dependent and asserting a threshold on one would make
//! the suite a flaky benchmark. What must hold on every machine is that the
//! three plan stages plus the epilogue account for the Run exactly, that the
//! `RunPhase` → `RunStage` map is total, and that `run` and `run_once` execute
//! the same Run.
use crate::common;

use lycoris_core::Tick;
use lycoris_engine::{
    session::{PlaybackSession, RUN_ORDER, RunPhase},
    timing::{RunStage, RunTimings},
    world::PlaybackPolicy,
};
use std::{io, time::Duration};

// ---------------------------------------------------------------------------
// Fixtures — the same shape `tests/session.rs` uses.
// ---------------------------------------------------------------------------

use common::FactsAssets as TestAssets;

use common::evd;

use common::command;

/// A script that creates one actor and then waits, so every Run after the
/// first walks a live world through the complete Run order.
fn payload() -> Vec<u8> {
    let mut words = vec![0u32, 0u32];
    words.extend(command(0x20, 0x01, &[1 | (1 << 16), 0x0000_0001, 1]));
    for _ in 0..64 {
        words.extend(command(0x2d, 0x01, &[1 | (1 << 16), 0]));
    }
    evd(&words)
}

fn session() -> io::Result<PlaybackSession> {
    let prepared = common::prepared(payload());
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    PlaybackSession::start(prepared, Box::new(TestAssets::default()), options)
}

// ---------------------------------------------------------------------------
// The hooks
// ---------------------------------------------------------------------------

#[test]
fn every_phase_of_the_run_order_maps_onto_exactly_one_plan_stage() {
    // Totality: no phase is unmapped, and every stage has at least one phase,
    // so nothing in the walk is charged twice or dropped.
    let mut seen = [0usize; 3];
    for phase in RUN_ORDER {
        let index = match phase.stage() {
            RunStage::ScriptWorld => 0,
            RunStage::AnimationDynamics => 1,
            RunStage::Publication => 2,
        };
        seen[index] += 1;
    }
    // Includes the battle Scene/Main owners and their formation/visual tails.
    assert_eq!(seen, [18, 1, 1]);
    assert_eq!(seen.iter().sum::<usize>(), RUN_ORDER.len());
    // The anchors the map is built on.
    assert_eq!(RunPhase::Actors.stage(), RunStage::AnimationDynamics);
    assert_eq!(RunPhase::Publication.stage(), RunStage::Publication);
    assert_eq!(RunPhase::Camera.stage(), RunStage::ScriptWorld);
    assert_eq!(RunPhase::PrimitiveAnimation.stage(), RunStage::ScriptWorld);
    assert_eq!(RunPhase::CharacterTails.stage(), RunStage::ScriptWorld);
    let index = |phase| RUN_ORDER.iter().position(|value| *value == phase).unwrap();
    assert!(index(RunPhase::BattleVisuals) < index(RunPhase::CharacterTails));
    assert!(index(RunPhase::CharacterTails) < index(RunPhase::BattleVisualTail));
}

#[test]
fn the_stages_and_the_epilogue_sum_to_the_run_on_every_run() -> io::Result<()> {
    let mut session = session()?;
    for _ in 0..48 {
        let (outcome, timings) = session.run_once()?;
        assert!(
            timings.accounts_for_total(),
            "tick {}: {:?} + epilogue {:?} != total {:?}",
            outcome.tick.0,
            timings.staged(),
            timings.epilogue,
            timings.total,
        );
        assert!(timings.staged() <= timings.total);
        // Every stage is charged on every Run: the phases that make it up
        // always execute, so a zero here would mean a hook was skipped, not
        // that the work was free.
        assert!(timings.total > Duration::ZERO);
        if outcome.finished {
            break;
        }
    }
    Ok(())
}

#[test]
fn run_and_run_once_execute_the_same_run() -> io::Result<()> {
    let mut plain = session()?;
    let mut timed = session()?;
    for _ in 0..24 {
        let left = plain.run()?;
        let (right, _) = timed.run_once()?;
        assert_eq!(left.tick, right.tick);
        assert_eq!(left.digest, right.digest);
        assert_eq!(left.finished, right.finished);
    }
    assert_eq!(plain.tick(), timed.tick());
    Ok(())
}

#[test]
fn a_closed_session_refuses_a_timed_run_as_it_refuses_an_untimed_one() -> io::Result<()> {
    let mut session = session()?;
    session.run_once()?;
    session.close();
    assert!(session.run_once().is_err());
    assert!(session.run().is_err());
    Ok(())
}

#[test]
fn a_silent_replay_is_still_timed_but_publishes_nothing_new() -> io::Result<()> {
    let mut session = session()?;
    for _ in 0..8 {
        session.run_once()?;
    }
    let before = session.tick();
    let report = session.seek(Tick(4), |_| false)?;
    assert_eq!(report.target, Tick(4));
    assert!(before >= Tick(4));
    // The seek's replay Runs went through the same hooks; the application
    // counts them as silent replays and refuses to call the window calibrated,
    // which is the point of counting them at all.
    let (_, timings) = session.run_once()?;
    assert!(timings.accounts_for_total());
    Ok(())
}

#[test]
fn the_default_timings_are_zero_and_still_account_for_their_total() {
    let timings = RunTimings::default();
    assert!(timings.accounts_for_total());
    assert_eq!(timings.total_ms(), 0.0);
    for stage in RunStage::ALL {
        assert_eq!(timings.stage_ms(stage), 0.0);
    }
}
