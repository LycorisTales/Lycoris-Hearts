use lycoris_engine::background::{self, BackgroundVisibility, VisibilityRequest, VisibilityTarget};
use lycoris_engine::commands::DecodedCommand;
use std::io;

/// The operand words 500/13 carries for both calls, little-endian.
const EVA_PIC03_OPERANDS: [u32; 4] = [0x5f41_5645, 0x3063_6970, 0xcccc_0033, 0xcccc_cccc];

/// Map 6's node 66, sixteen bytes as the FSS tree stores them.
const NODE_EVA_PIC03: [u8; 16] = *b"EVA_pic03\0\0\0\0\0\0\0";
/// Node 94, the near wall of Jack's house the map-entry script hides.
const NODE_EVA_KABE01X: [u8; 16] = *b"EVA_kabe01x\0\0\0\0\0";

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

/// The argument decode, field by field, against the instructions above.
#[test]
fn the_argument_bits_are_the_handlers() -> io::Result<()> {
    // 500/13's hide: mode 1, value 0, no children, no light/shadow arm.
    let hide = decode(65, &EVA_PIC03_OPERANDS)?;
    if hide.target != VisibilityTarget::Named {
        return Err(io::Error::other("argument 65 is mode 1"));
    }
    if hide.value != 0.0 || hide.with_children || hide.light_shadow_mode.is_some() {
        return Err(io::Error::other("argument 65 hides one object only"));
    }
    if hide.slot != 0 {
        return Err(io::Error::other("opcode 0x47 always passes slot 0"));
    }
    // Its show: the same command with bit 0 clear.
    let show = decode(64, &EVA_PIC03_OPERANDS)?;
    if show.value != 1.0 || show.target != VisibilityTarget::Named {
        return Err(io::Error::other("argument 64 shows the same object"));
    }
    // The with-children bit and the light/shadow arm.
    let children = decode(0x43, &EVA_PIC03_OPERANDS)?;
    if !children.with_children {
        return Err(io::Error::other("bit 1 is the with-children flag"));
    }
    let shadow = decode(0x60 | 0x20, &EVA_PIC03_OPERANDS)?;
    if shadow.light_shadow_mode != Some(1) {
        return Err(io::Error::other(
            "bits 4-5 pass their value minus one to SetLightShadowEnable",
        ));
    }
    // Modes 0 and 3 name nothing; mode 2 names the interpreter's default
    // object, which this decode is not given.
    if decode(0x00, &[])?.target != VisibilityTarget::Background
        || decode(0xc0, &[])?.target != VisibilityTarget::Background
    {
        return Err(io::Error::other("modes 0 and 3 take the unnamed arm"));
    }
    if decode(0x80, &EVA_PIC03_OPERANDS)?.target != VisibilityTarget::DefaultObject {
        return Err(io::Error::other("mode 2 is the default object"));
    }
    Ok(())
}

#[test]
fn the_counted_prefix_is_the_engines() -> io::Result<()> {
    let request = decode(65, &EVA_PIC03_OPERANDS)?;
    if request.prefix() != b"EVA_pic03" {
        return Err(io::Error::other(format!(
            "compared prefix is {:?}",
            request.prefix()
        )));
    }
    if !request.matches(&NODE_EVA_PIC03) {
        return Err(io::Error::other("EVA_pic03 must match map 6's node 66"));
    }
    if request.matches(&NODE_EVA_KABE01X) {
        return Err(io::Error::other("EVA_pic03 must not match another node"));
    }
    // The map-entry script's own hide: a ten-byte name taking an eleven-byte
    // node as a prefix, which is how `EVA_kabe01` reaches `EVA_kabe01x`.
    let kabe = decode(0x43, &[0x5f41_5645, 0x6562_616b, 0x0000_3130])?;
    if kabe.prefix() != b"EVA_kabe01" {
        return Err(io::Error::other("the entry script's name is ten bytes"));
    }
    if !kabe.matches(&NODE_EVA_KABE01X) || !kabe.with_children {
        return Err(io::Error::other(
            "EVA_kabe01 takes EVA_kabe01x and its children",
        ));
    }
    // A request with no NUL in sixteen bytes counts all sixteen, so it can only
    // match a node whose own sixteen bytes are identical.
    let unterminated = decode(65, &[0x5f41_5645, 0x3063_6970, 0xcccc_cc33, 0xcccc_cccc])?;
    if unterminated.prefix().len() != 16 {
        return Err(io::Error::other("an unterminated name counts sixteen"));
    }
    if unterminated.matches(&NODE_EVA_PIC03) {
        return Err(io::Error::other(
            "sixteen counted bytes cannot match a NUL-padded node",
        ));
    }
    Ok(())
}

#[test]
fn the_two_uses_on_500_13_are_executed_and_net_neutral() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    let hide = decode(65, &EVA_PIC03_OPERANDS)?;
    let show = decode(64, &EVA_PIC03_OPERANDS)?;
    state.push(hide, 512)?;
    if state.resolved(0, &NODE_EVA_PIC03) != Some(0.0) {
        return Err(io::Error::other("the first call must hide node 66"));
    }
    if state.hidden(0).len() != 1 {
        return Err(io::Error::other("one name is hidden after the first call"));
    }
    state.push(show, 512)?;
    if state.applied() != 2 {
        return Err(io::Error::other(format!(
            "both calls must be executed, applied is {}",
            state.applied()
        )));
    }
    if state.resolved(0, &NODE_EVA_PIC03) != Some(1.0) {
        return Err(io::Error::other("the net state of EVA_pic03 is visible"));
    }
    if state.ops().len() != 2 || state.hidden(0).len() != 1 {
        return Err(io::Error::other(
            "both ordered writes remain available for overlapping prefixes",
        ));
    }
    if state.dropped() != 0 {
        return Err(io::Error::other("neither call was dropped"));
    }
    Ok(())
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

#[test]
fn a_particle_node_takes_its_visibility_on_the_engine_0033949c_003394e4() -> io::Result<()> {
    // Map 754's script 0, EVD 0x0BB0: `EVA_NOTE`, argument 65.
    const EVA_NOTE_OPERANDS: [u32; 4] = [0x5f41_5645, 0x4554_4f4e, 0x0000_0000, 0x0000_0000];
    const NODE_EVA_NOTE: [u8; 16] = *b"EVA_NOTE\0\0\0\0\0\0\0\0";
    let mut state = BackgroundVisibility::default();
    state.push(decode(65, &EVA_NOTE_OPERANDS)?, 64)?;
    if state.resolved(0, &NODE_EVA_NOTE) != Some(0.0) {
        return Err(io::Error::other(
            "map 754 script 0 hides EVA_NOTE, the phonograph's note emitter",
        ));
    }
    // `lycoris-engine`'s map particle owner reads exactly this answer for each
    // `MapParticlePack::names` entry, so the emitter it names is held.
    if state.hidden(0) != vec![&b"EVA_NOTE"[..]] {
        return Err(io::Error::other("the hidden set is the engine's own"));
    }

    state.push(decode(64, &EVA_NOTE_OPERANDS)?, 64)?;
    if state.resolved(0, &NODE_EVA_NOTE) != Some(1.0) {
        return Err(io::Error::other(
            "map 754 script 103's own 0x47 shows it again when the phonograph is on",
        ));
    }
    // `BackgroundVisibility::hidden` lists the hide *requests* in stream
    // order, not the resolved state; `resolved` is the last-writer answer the
    // engine's own `+0x6C` bit carries, and it is what the map particle owner
    // reads.
    if state.hidden(0).len() != 1 {
        return Err(io::Error::other(
            "hidden() reports requests, resolved() reports the node's bit",
        ));
    }

    state.clear();
    if state.resolved(0, &NODE_EVA_NOTE).is_some() {
        return Err(io::Error::other(
            "a map change clears the live object state",
        ));
    }
    Ok(())
}
