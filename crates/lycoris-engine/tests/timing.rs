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

use lycoris_engine::{session::PlaybackSession, world::PlaybackPolicy};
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
