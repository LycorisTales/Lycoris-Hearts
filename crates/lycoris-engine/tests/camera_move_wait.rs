use crate::common;
use common::decoded_command as command;

use lycoris_core::Tick;
use lycoris_engine::camera_runtime::{
    self as camera, CameraDiagnostic, CameraRequest, MoveFlags, MoveKind, TickInput,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::session::PlaybackSession;
use lycoris_engine::world::camera::{
    CameraOutcome, CameraScene, DEFAULT_SCREEN, PositionsOnly, SessionCamera,
};
use lycoris_engine::world::{EventAssets, PlaybackPolicy};
use std::io;

fn move_command(argument: u8, frames: f32, destination: [f32; 3]) -> DecodedCommand {
    command(
        0x54,
        argument,
        &[
            frames.to_bits(),
            destination[0].to_bits(),
            destination[1].to_bits(),
            destination[2].to_bits(),
        ],
    )
}

fn only_request(command: &DecodedCommand) -> io::Result<(CameraRequest, Vec<CameraDiagnostic>)> {
    let mut diagnostics = Vec::new();
    let mut requests = camera::decode_camera_command(command, &mut diagnostics)?;
    if requests.len() != 1 {
        return Err(io::Error::other(format!(
            "expected one request, got {}",
            requests.len()
        )));
    }
    Ok((requests.remove(0), diagnostics))
}

fn tick_input() -> TickInput {
    TickInput {
        sync_count: 1.0,
        ..TickInput::default()
    }
}

// ---------------------------------------------------------------------------
// 1. The decode
// ---------------------------------------------------------------------------

#[test]
fn selector_two_carries_its_own_destination() -> io::Result<()> {
    let (request, diagnostics) =
        only_request(&move_command(0x40, 360.0, [-10695.0, -158.0, 1438.0]))?;
    let CameraRequest::MoveCamera {
        kind,
        flags,
        offset_mode,
        source,
        frames,
        offset,
        destination,
        ..
    } = request
    else {
        return Err(io::Error::other("opcode 0x54 did not decode into a move"));
    };
    if kind != MoveKind::CameraPosition || source.0 != 2 || offset_mode != 0 {
        return Err(io::Error::other("kind, selector or offset mode"));
    }
    if flags != MoveFlags(0) || frames != 360 || offset.is_some() {
        return Err(io::Error::other("flags, frames or offset"));
    }
    if destination != Some([-10695.0, -158.0, 1438.0]) {
        return Err(io::Error::other(format!(
            "selector 2 destination: {destination:?}"
        )));
    }
    if diagnostics.contains(&CameraDiagnostic::MoveSourceUnresolved(2)) {
        return Err(io::Error::other(
            "selector 2 names no scene node and must not report one unresolved",
        ));
    }
    // `arg & 1` picks the kind and `(arg >> 1) & 1` the linear-pool flag.
    let (target, _) = only_request(&move_command(0x41, 180.0, [1.0, 2.0, 3.0]))?;
    let CameraRequest::MoveCamera { kind, .. } = target else {
        return Err(io::Error::other("0x41 did not decode into a move"));
    };
    if kind != MoveKind::TargetPosition {
        return Err(io::Error::other("argument bit 0 is the kind"));
    }
    Ok(())
}

#[test]
fn an_offset_mode_pushes_the_destination_past_it() -> io::Result<()> {
    let (request, _) = only_request(&command(
        0x54,
        0x40 | 0x04,
        &[
            60.0f32.to_bits(),
            1.0f32.to_bits(),
            2.0f32.to_bits(),
            3.0f32.to_bits(),
            (-100.0f32).to_bits(),
            (-200.0f32).to_bits(),
            (-300.0f32).to_bits(),
        ],
    ))?;
    let CameraRequest::MoveCamera {
        offset_mode,
        offset,
        destination,
        ..
    } = request
    else {
        return Err(io::Error::other("opcode 0x54 did not decode into a move"));
    };
    if offset_mode != 1 || offset != Some([1.0, 2.0, 3.0]) {
        return Err(io::Error::other("offset words"));
    }
    if destination != Some([-100.0, -200.0, -300.0]) {
        return Err(io::Error::other(format!("destination: {destination:?}")));
    }
    Ok(())
}

#[test]
fn every_other_selector_still_reports_its_source() -> io::Result<()> {
    for selector in [0u8, 1, 4, 5] {
        let (request, diagnostics) =
            only_request(&move_command(selector << 5, 30.0, [0.0, 0.0, 0.0]))?;
        let CameraRequest::MoveCamera {
            source,
            destination,
            ..
        } = request
        else {
            return Err(io::Error::other("opcode 0x54 did not decode into a move"));
        };
        if source.0 != selector || destination.is_some() {
            return Err(io::Error::other(format!(
                "selector {selector} resolved a destination it does not carry"
            )));
        }
        if !diagnostics.contains(&CameraDiagnostic::MoveSourceUnresolved(selector)) {
            return Err(io::Error::other(format!(
                "selector {selector} was not reported"
            )));
        }
    }
    // Selector 3 is now decoded rather than reported: it names a node of a
    // live character, which the session resolves.
    let (request, diagnostics) = only_request(&move_command(3 << 5, 30.0, [0.0, 0.0, 0.0]))?;
    let CameraRequest::MoveCamera { source, node, .. } = request else {
        return Err(io::Error::other("opcode 0x54 did not decode into a move"));
    };
    if source.0 != 3 || node.is_none() {
        return Err(io::Error::other("selector 3 did not decode its node"));
    }
    if !diagnostics.is_empty() {
        return Err(io::Error::other(format!(
            "selector 3 is transcribed and must report nothing: {diagnostics:?}"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. The arming
// ---------------------------------------------------------------------------

#[test]
fn the_moving_halfword_holds_for_the_move_length() -> io::Result<()> {
    let (request, _) = only_request(&move_command(0x40, 10.0, [100.0, 0.0, 0.0]))?;
    let mut session = SessionCamera::default();
    session.system.set_camera_position([0.0, 0.0, 0.0]);
    session.system.set_target_position([0.0, 0.0, 100.0]);
    let mut source = PositionsOnly(|_| Some([100.0, 0.0, 0.0]));
    let outcome = session.apply(
        request,
        &mut CameraScene {
            source: &mut source,
            screen: DEFAULT_SCREEN,
        },
        false,
    );
    if !matches!(outcome, CameraOutcome::Applied) {
        return Err(io::Error::other("a resolved move is applied"));
    }
    if session.system.moving() == 0 {
        return Err(io::Error::other("the move did not arm +0x02"));
    }
    // `t` reaches `end` on Run 10 and the Run that *finds* `t == end` is the
    // one that releases, so the halfword survives ten Runs and clears on the
    // eleventh — `camera-runtime.md` §2's "released on tick N + 1".
    for run in 1..=10u32 {
        let _ = session.system.run(&tick_input());
        if session.system.moving() == 0 {
            return Err(io::Error::other(format!("released early at Run {run}")));
        }
    }
    let _ = session.system.run(&tick_input());
    if session.system.moving() != 0 {
        return Err(io::Error::other("still moving after Run 11"));
    }
    Ok(())
}

#[test]
fn an_unresolved_source_still_arms_and_still_holds() -> io::Result<()> {
    let (request, _) = only_request(&move_command(0x40 | (3 << 5), 25.0, [0.0, 0.0, 0.0]))?;
    let mut session = SessionCamera::default();
    session.system.set_camera_position([7.0, 8.0, 9.0]);
    session.system.set_target_position([0.0, 0.0, 100.0]);
    let mut source = PositionsOnly(|_| None);
    let outcome = session.apply(
        request,
        &mut CameraScene {
            source: &mut source,
            screen: DEFAULT_SCREEN,
        },
        false,
    );
    if !matches!(outcome, CameraOutcome::SceneUnresolved(_)) {
        return Err(io::Error::other(
            "an unresolved scene node must still be reported",
        ));
    }
    if session.system.moving() == 0 {
        return Err(io::Error::other(
            "an unresolved destination must not release the wait",
        ));
    }
    for _ in 0..26 {
        let _ = session.system.run(&tick_input());
    }
    if session.system.moving() != 0 {
        return Err(io::Error::other("the hold outlasted its frame count"));
    }
    // The endpoint stood in for the missing destination, so the camera did not
    // travel to an invented position.
    let position = session.system.current_value(MoveKind::CameraPosition);
    if position != [7.0, 8.0, 9.0] {
        return Err(io::Error::other(format!(
            "the captured value did not stand in: {position:?}"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. The script hold, end to end
// ---------------------------------------------------------------------------

struct NoAssets;

impl EventAssets for NoAssets {}

use common::evd;

fn script_command(opcode: u8, argument: u8, keep_going: bool, operands: &[u32]) -> Vec<u32> {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    let mut out = vec![
        u32::from(opcode)
            | (u32::from(count) << 8)
            | (u32::from(argument) << 16)
            | (u32::from(keep_going) << 31),
    ];
    out.extend_from_slice(operands);
    out
}

use common::prepared_usa as prepared;

#[test]
fn trigger_type_5_holds_the_script_for_the_whole_camera_move() -> io::Result<()> {
    const FRAMES: u64 = 12;
    let mut words = vec![0u32, 0];
    words.extend(script_command(
        0x54,
        0x40,
        true,
        &[
            (FRAMES as f32).to_bits(),
            500.0f32.to_bits(),
            0.0f32.to_bits(),
            0.0f32.to_bits(),
        ],
    ));
    // Trigger type 5, flags 0x0001 — the shipped form in 757/2 and 500/13.
    words.extend(script_command(0x03, 0x00, false, &[0x0001_0005]));
    words.extend(script_command(0x0f, 0x00, false, &[]));
    words.extend(script_command(0x00, 0x00, false, &[]));

    let options = common::session_options();
    let mut session = PlaybackSession::start(prepared(evd(&words)), Box::new(NoAssets), options)?;

    let first = session.run()?;
    if first.report.commands != 2 || !first.report.blocked.is_empty() {
        return Err(io::Error::other(format!(
            "Run 1 executed {} commands, blocked {:?}",
            first.report.commands, first.report.blocked
        )));
    }
    for run in 2..=FRAMES + 1 {
        let outcome = session.run()?;
        if outcome.report.blocked != vec![0] || outcome.report.commands != 0 {
            return Err(io::Error::other(format!(
                "Run {run} was not held: blocked {:?}, {} commands",
                outcome.report.blocked, outcome.report.commands
            )));
        }
        if outcome.tick != Tick(run) {
            return Err(io::Error::other("tick numbering"));
        }
    }
    let released = session.run()?;
    if !released.report.blocked.is_empty() || released.report.commands == 0 {
        return Err(io::Error::other(format!(
            "the wait did not release on Run {}: blocked {:?}",
            FRAMES + 2,
            released.report.blocked
        )));
    }
    Ok(())
}

/// The same script with the selector-2 destination refused by the provider:
/// the hold is identical, because the engine's arming does not read `info`.
#[test]
fn the_hold_does_not_depend_on_resolving_the_destination() -> io::Result<()> {
    const FRAMES: u64 = 8;
    let mut words = vec![0u32, 0];

    words.extend(script_command(
        0x54,
        0x40 | (3 << 5),
        true,
        &[(FRAMES as f32).to_bits(), 0, 0, 0],
    ));
    words.extend(script_command(0x03, 0x00, false, &[0x0001_0005]));
    words.extend(script_command(0x00, 0x00, false, &[]));

    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session = PlaybackSession::start(prepared(evd(&words)), Box::new(NoAssets), options)?;

    session.run()?;
    let mut held = 0u64;
    for _ in 0..FRAMES + 4 {
        let outcome = session.run()?;
        if outcome.report.blocked == vec![0] {
            held += 1;
        }
    }
    if held != FRAMES {
        return Err(io::Error::other(format!(
            "an unresolved destination held {held} Runs, not {FRAMES}"
        )));
    }
    Ok(())
}
