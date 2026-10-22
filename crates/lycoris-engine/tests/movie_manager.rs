use crate::common;

use lycoris_core::Tick;
use lycoris_engine::{
    checkpoint::CheckpointLimits,
    movie::{
        FeedbackOutcome, MOVIE_FINISHED, MovieFeedback, MovieFeedbackKind, MovieInput,
        MovieManager, MovieRequestKind, MovieStopReason, PAD_CIRCLE, PAD_START, PlayMovieCommand,
        PlayOutcome,
    },
    session::{PlaybackSession, PreparedEvent, SessionOptions},
    world::{EventAssets, PlaybackPolicy},
};
use std::{io, sync::Arc};

fn play(id: u16) -> PlayMovieCommand {
    PlayMovieCommand {
        id,
        x: 0,
        y: 0,
        extra: 0,
    }
}

fn started(outcome: PlayOutcome) -> io::Result<u64> {
    match outcome {
        PlayOutcome::Started { serial } => Ok(serial),
        other => Err(io::Error::other(format!(
            "expected a started movie, got {other:?}"
        ))),
    }
}

#[test]
fn stale_feedback_cannot_mutate_a_newer_movie_request() -> io::Result<()> {
    let mut manager = MovieManager::default();
    manager.set_generation(9);
    let serial = started(manager.play(1, 9, play(7), false, 8))?;
    assert_eq!(
        manager.run(
            2,
            1.0,
            MovieInput::default(),
            Some(MovieFeedback {
                generation: 8,
                serial,
                kind: MovieFeedbackKind::NaturalEnd,
            }),
            8,
        ),
        FeedbackOutcome::Stale
    );
    assert!(manager.state().state_4c);
    assert_eq!(
        manager.run(
            3,
            1.0,
            MovieInput::default(),
            Some(MovieFeedback {
                generation: 9,
                serial: serial.saturating_add(1),
                kind: MovieFeedbackKind::Presented { frames: 99 },
            }),
            8,
        ),
        FeedbackOutcome::Stale
    );
    assert_eq!(manager.state().presented_5c, 0);
    Ok(())
}

#[test]
fn explicit_stop_natural_end_and_start_failure_all_settle() -> io::Result<()> {
    for kind in [
        MovieFeedbackKind::NaturalEnd,
        MovieFeedbackKind::StartFailed,
    ] {
        let mut manager = MovieManager::default();
        let serial = started(manager.play(1, 3, play(6), false, 8))?;
        manager.run(
            2,
            1.0,
            MovieInput::default(),
            Some(MovieFeedback {
                generation: 3,
                serial,
                kind,
            }),
            8,
        );
        assert!(!manager.state().state_4c);
        assert_eq!(manager.state().presented_5c, MOVIE_FINISHED);
        assert_eq!(manager.state().previous_60, 0);
    }

    let mut manager = MovieManager::default();
    let serial = started(manager.play(1, 4, play(5), false, 8))?;
    assert!(manager.stop(2, MovieStopReason::Script, 8));
    assert!(!manager.state().state_4c);
    assert_eq!(manager.state().presented_5c, MOVIE_FINISHED);
    let publication = manager.take_publication(2, 4, 1.0);
    assert!(publication.requests.iter().any(|request| {
        request.serial == serial
            && request.kind
                == MovieRequestKind::Stop {
                    reason: MovieStopReason::Script,
                }
    }));
    Ok(())
}

#[test]
fn no_progress_watchdog_uses_vsyncs_and_progress_resets_it() -> io::Result<()> {
    let mut manager = MovieManager::default();
    let serial = started(manager.play(1, 1, play(2), false, 8))?;
    manager.run(2, 899.0, MovieInput::default(), None, 8);
    assert!(manager.state().state_4c);
    assert_eq!(manager.state().watchdog_64, 899.0);
    manager.run(
        3,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 1,
            serial,
            kind: MovieFeedbackKind::Presented { frames: 1 },
        }),
        8,
    );
    assert_eq!(manager.state().watchdog_64, 0.0);
    manager.run(4, 900.0, MovieInput::default(), None, 8);
    assert!(!manager.state().state_4c);
    let publication = manager.take_publication(4, 1, 1.0);
    assert!(publication.requests.iter().any(|request| {
        request.kind
            == MovieRequestKind::Stop {
                reason: MovieStopReason::Watchdog,
            }
    }));
    Ok(())
}

#[test]
fn start_and_circle_are_explicit_one_run_skip_inputs() -> io::Result<()> {
    for button in [PAD_START, PAD_CIRCLE] {
        let mut manager = MovieManager::default();
        let _ = started(manager.play(1, 1, play(4), false, 8))?;
        manager.run(2, 1.0, MovieInput::new(button), None, 8);
        assert!(!manager.state().state_4c);
        let publication = manager.take_publication(2, 1, 1.0);
        assert!(publication.requests.iter().any(|request| {
            request.kind
                == MovieRequestKind::Stop {
                    reason: MovieStopReason::Pad,
                }
        }));
    }
    Ok(())
}

// -------------------------------------------------------------------------
// Session fixtures
// -------------------------------------------------------------------------

use common::evd;

use common::header;

fn command(opcode: u8, argument: u8, operands: &[u32]) -> Vec<u32> {
    let mut out = vec![header(opcode, operands.len() as u8, argument, false)];
    out.extend_from_slice(operands);
    out
}

#[derive(Default)]
struct Scripts {
    entries: Vec<(u32, Arc<[u8]>)>,
}

impl EventAssets for Scripts {
    fn event_script(&mut self, _file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self
            .entries
            .iter()
            .find(|(number, _)| *number == script)
            .map(|(_, bytes)| Arc::clone(bytes)))
    }
}

fn prepared(file: i32, script: u32, payload: Vec<u8>) -> PreparedEvent {
    let mut event = common::prepared(payload);
    event.identity.source_revision = "movie-manager-test".to_owned();
    event.identity.semantic_version = "movie-manager-test";
    event.entry.file = file;
    event.entry.script = script;
    event
}

fn options() -> SessionOptions {
    common::session_options()
}

/// `SessionCheckpoint` restores manager `+0x4C/+0x5C/+0x60/+0x64`, active
/// id and generation/serial. A feedback record accepted on a Run boundary is
/// replayable between checkpoint ticks, so a seek reproduces the same movie
/// digest instead of auto-settling the wait.
#[test]
fn checkpoint_seek_restores_movie_state_and_digest() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x7c, 0, &[7, 0, 9]));
    for _ in 0..8 {
        words.extend(command(0x0f, 0, &[]));
    }
    let mut options = options();
    options.checkpoints = CheckpointLimits {
        interval: 1,
        bytes: 16 * 1024 * 1024,
    };
    options.policy = PlaybackPolicy::default();
    let mut session = PlaybackSession::start(
        prepared(500, 1, evd(&words)),
        Box::new(Scripts::default()),
        options,
    )?;
    let first = session.run()?;
    let request = first
        .movie
        .requests
        .first()
        .copied()
        .ok_or_else(|| io::Error::other("play request missing"))?;
    session.submit_movie_feedback(MovieFeedback {
        generation: request.generation,
        serial: request.serial,
        kind: MovieFeedbackKind::Presented { frames: 5 },
    })?;
    session.run()?;
    let at_three = session.run()?;
    let wanted_state = session.movie_state();
    assert_eq!(wanted_state.presented_5c, 5);
    assert_eq!(wanted_state.previous_60, 5);
    assert_eq!(wanted_state.watchdog_64, 1.0);
    assert_eq!(wanted_state.active_id, Some(7));
    assert_eq!(wanted_state.request_serial, request.serial);
    assert_eq!(wanted_state.request_generation, request.generation);
    session.submit_movie_feedback(MovieFeedback {
        generation: request.generation,
        serial: request.serial,
        kind: MovieFeedbackKind::NaturalEnd,
    })?;
    session.run()?;
    assert!(!session.movie_state().state_4c);

    let seek = session.seek(Tick(3), |_| false)?;
    assert_eq!(seek.digest, at_three.digest);
    assert_eq!(session.movie_state(), wanted_state);
    assert!(session.movie_state().state_4c);
    Ok(())
}
