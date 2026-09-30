use crate::common;

use lycoris_core::Tick;
use lycoris_engine::{
    checkpoint::CheckpointLimits,
    commands::DecodedCommand,
    movie::{
        FeedbackOutcome, MOVIE_FINISHED, MovieFeedback, MovieFeedbackKind, MovieInput,
        MovieManager, MovieRequestKind, MovieStopReason, PAD_CIRCLE, PAD_START, PlayFailure,
        PlayMovieCommand, PlayOutcome,
    },
    session::{PlaybackSession, PreparedEvent, SessionOptions},
    world::{EventAssets, PlaybackPolicy},
};
use std::{io, sync::Arc};

fn decoded(operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: 0x7c | ((operands.len() as u32) << 8),
        opcode: 0x7c,
        argument: 0,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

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
fn command_7c_preserves_signed_placement_and_maps_movie_files() -> io::Result<()> {
    let packed = u32::from(u16::from_ne_bytes((-320i16).to_ne_bytes()))
        | (u32::from(u16::from_ne_bytes(127i16.to_ne_bytes())) << 16);
    let command = lycoris_engine::movie::decode_play(&decoded(&[7, packed, 9]))
        .ok_or_else(|| io::Error::other("three operands must decode"))?;
    assert_eq!(command.x, -320);
    assert_eq!(command.y, 127);
    let mut manager = MovieManager::default();
    let serial = started(manager.play(4, 12, command, true, 4))?;
    let publication = manager.take_publication(4, 12, 1.0);
    assert_eq!(publication.requests.len(), 1);
    let request = publication
        .requests
        .first()
        .ok_or_else(|| io::Error::other("play request missing"))?;
    assert_eq!((request.generation, request.serial), (12, serial));
    let MovieRequestKind::Play(request) = request.kind else {
        return Err(io::Error::other("expected play request"));
    };
    assert_eq!(request.id, 7);
    assert_eq!(request.toc_file, 14);
    assert_eq!((request.x, request.y), (1728, 2175));
    assert_eq!(request.depth, 0x00ff_fff6);
    assert!(request.widescreen);

    manager.run(
        5,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 12,
            serial,
            kind: MovieFeedbackKind::NaturalEnd,
        }),
        4,
    );
    let serial = started(manager.play(6, 12, play(1), false, 4))?;
    let publication = manager.take_publication(6, 12, 1.0);
    let request = publication
        .requests
        .iter()
        .find(|request| request.serial == serial)
        .ok_or_else(|| io::Error::other("movie 1 request missing"))?;
    let MovieRequestKind::Play(request) = request.kind else {
        return Err(io::Error::other("expected movie 1 play request"));
    };
    assert_eq!(request.toc_file, 8);
    Ok(())
}

#[test]
fn id_zero_is_a_no_op_and_concurrent_or_out_of_range_play_fails() -> io::Result<()> {
    let mut manager = MovieManager::default();
    let serial = started(manager.play(1, 1, play(7), false, 8))?;
    let before = manager.state();
    assert_eq!(manager.play(1, 1, play(0), false, 8), PlayOutcome::NoOp);
    assert_eq!(manager.state(), before);
    assert_eq!(
        manager.play(1, 1, play(1), false, 8),
        PlayOutcome::Failed(PlayFailure::AlreadyActive)
    );
    assert_eq!(manager.state().request_serial, serial);
    manager.run(
        2,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 1,
            serial,
            kind: MovieFeedbackKind::NaturalEnd,
        }),
        8,
    );
    assert_eq!(
        manager.play(3, 1, play(11), false, 8),
        PlayOutcome::Failed(PlayFailure::IdOutOfRange)
    );
    assert!(!manager.state().state_4c);
    let second = started(manager.play(4, 1, play(10), false, 8))?;
    assert!(second > serial);
    let publication = manager.take_publication(4, 1, 1.0);
    assert!(publication.requests.iter().any(|request| {
        request.serial == second
            && matches!(
                request.kind,
                MovieRequestKind::Play(request) if request.id == 10 && request.toc_file == 17
            )
    }));
    manager.run(
        5,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 1,
            serial: second,
            kind: MovieFeedbackKind::StartFailed,
        }),
        8,
    );
    assert_eq!(manager.state().presented_5c, MOVIE_FINISHED);
    Ok(())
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

#[test]
fn host_request_queue_is_bounded_and_a_refused_start_never_holds() {
    let mut manager = MovieManager::default();
    assert_eq!(
        manager.play(1, 1, play(7), false, 0),
        PlayOutcome::Failed(PlayFailure::RequestLimit)
    );
    assert!(!manager.state().state_4c);
    let publication = manager.take_publication(1, 1, 1.0);
    assert!(publication.requests.is_empty());
    assert_eq!(publication.requests_dropped, 1);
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

#[test]
fn cold_500_1_holds_for_movie_7_then_replaces_with_500_13() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x7c, 0, &[7, 0, 9]));
    words.extend(command(0x03, 0, &[0x0b]));
    words.extend(command(0x01, 1, &[13]));
    let mut script_13 = vec![0, 0];
    script_13.extend(command(0x10, 0, &[703 | (1 << 16)]));
    let assets = Scripts {
        entries: vec![(13, Arc::from(evd(&script_13)))],
    };
    let mut session =
        PlaybackSession::start(prepared(500, 1, evd(&words)), Box::new(assets), options())?;

    let first = session.run()?;
    let play = first
        .movie
        .requests
        .first()
        .ok_or_else(|| io::Error::other("cold 500/1 did not publish movie 7"))?;
    let MovieRequestKind::Play(request) = play.kind else {
        return Err(io::Error::other("first movie record was not Play"));
    };
    assert_eq!((request.id, request.toc_file), (7, 14));
    session.run()?;
    let held = session.run()?;
    assert_eq!(held.report.blocked, vec![0]);
    assert_eq!(
        session.interpreter().slot(0).map(|slot| slot.script_number),
        Some(1)
    );

    session.submit_movie_feedback(MovieFeedback {
        generation: play.generation,
        serial: play.serial,
        kind: MovieFeedbackKind::Presented { frames: 100 },
    })?;
    let still_held = session.run()?;
    assert_eq!(still_held.report.blocked, vec![0]);
    session.submit_movie_feedback(MovieFeedback {
        generation: play.generation,
        serial: play.serial,
        kind: MovieFeedbackKind::NaturalEnd,
    })?;
    session.run()?;
    assert_eq!(
        session.interpreter().slot(0).map(|slot| slot.script_number),
        Some(13)
    );
    assert!(session.interpreter().flags.get(703));
    Ok(())
}

#[test]
fn reentered_500_1_skips_the_movie_request() -> io::Result<()> {
    // `tests/interpreter.rs::local_1008_survives_the_500_17_to_500_1_reentry`
    // proves the preceding 500/17 write and same-slot local preservation. This
    // payload is the selected 500/1 re-entry arm after that condition.
    let mut script_1 = vec![0, 0];
    script_1.extend(command(0x01, 1, &[13]));
    let mut script_13 = vec![0, 0];
    script_13.extend(command(0x10, 0, &[704 | (1 << 16)]));
    let assets = Scripts {
        entries: vec![(13, Arc::from(evd(&script_13)))],
    };
    let mut session = PlaybackSession::start(
        prepared(500, 1, evd(&script_1)),
        Box::new(assets),
        options(),
    )?;
    let outcome = session.run()?;
    assert!(outcome.movie.requests.is_empty());
    assert!(session.interpreter().flags.get(704));
    Ok(())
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
