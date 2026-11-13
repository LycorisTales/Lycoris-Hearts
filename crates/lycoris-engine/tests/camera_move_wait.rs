use crate::common;

use lycoris_core::Tick;
use lycoris_engine::session::PlaybackSession;
use lycoris_engine::world::{EventAssets, PlaybackPolicy};
use std::io;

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

/// The same script with a selector-3 source no live character answers: the
/// source lookup returns -1 before the camera move starts, so nothing is
/// armed and the type-5 wait does not hold.
#[test]
fn an_unresolved_source_arms_no_move_and_no_hold() -> io::Result<()> {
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
    if held != 0 {
        return Err(io::Error::other(format!(
            "an unresolved source held {held} Runs"
        )));
    }
    Ok(())
}
