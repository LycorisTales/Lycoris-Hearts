use lycoris_engine::background::{self, BackgroundVisibility, VisibilityRequest, VisibilityTarget};
use lycoris_engine::commands::DecodedCommand;
use std::io;

/// The operand words 500/13 carries for both calls, little-endian.
const EVA_PIC03_OPERANDS: [u32; 4] = [0x5f41_5645, 0x3063_6970, 0xcccc_0033, 0xcccc_cccc];

/// Map 6's node 66, sixteen bytes as the FSS tree stores them.
const NODE_EVA_PIC03: [u8; 16] = *b"EVA_pic03\0\0\0\0\0\0\0";

fn command(argument: u8, operands: &[u32]) -> DecodedCommand {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    DecodedCommand {
        offset: 0,
        header: 0x47 | (u32::from(count) << 8) | (u32::from(argument) << 16),
        opcode: 0x47,
        argument,
        operand_count: count,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

fn decode(argument: u8, operands: &[u32]) -> io::Result<VisibilityRequest> {
    background::command_47(&command(argument, operands), None)
}

/// The unnamed arm writes the whole background's render flag, and it is a
/// different piece of state from any name.
#[test]
fn the_unnamed_arm_writes_the_whole_background() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    if state.display(0).is_some() {
        return Err(io::Error::other("nothing is written before a call"));
    }
    let request = decode(0x01, &[])?;
    if request.target != VisibilityTarget::Background {
        return Err(io::Error::other("argument 1 is mode 0"));
    }

    state.set_display(0, request.value >= 0.5);
    if state.display(0) != Some(false) {
        return Err(io::Error::other("argument 1 hides the whole background"));
    }
    state.set_display(0, decode(0x00, &[])?.value >= 0.5);
    if state.display(0) != Some(true) {
        return Err(io::Error::other("argument 0 shows it again"));
    }
    Ok(())
}

/// The retained ordered history is bounded and resolution is last-writer-wins,
/// so a looping script cannot grow it and overlapping engine prefixes remain
/// reproducible.
#[test]
fn the_history_is_bounded_and_last_writer_wins() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    for _ in 0..64 {
        state.push(decode(65, &EVA_PIC03_OPERANDS)?, 4)?;
        state.push(decode(64, &EVA_PIC03_OPERANDS)?, 4)?;
    }
    if state.ops().len() != 4 {
        return Err(io::Error::other(
            "the ordered history retains exactly its configured bound",
        ));
    }
    if state.resolved(0, &NODE_EVA_PIC03) != Some(1.0) {
        return Err(io::Error::other("the last write stands"));
    }
    for index in 0..8u32 {
        // "AAA<digit>\0": three 'A's then one distinct digit, NUL terminated.
        let word = 0x0041_4141 | ((u32::from(b'0') + index) << 24);
        state.push(decode(65, &[word, 0])?, 4)?;
    }
    if state.ops().len() > 4 {
        return Err(io::Error::other("the retained history exceeded its bound"));
    }
    if state.dropped() == 0 {
        return Err(io::Error::other("a dropped row must be reported"));
    }
    Ok(())
}
