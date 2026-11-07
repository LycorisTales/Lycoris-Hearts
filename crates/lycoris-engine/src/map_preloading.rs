//! Passive prediction from authored data, never a gameplay interpreter.
//! USA Warp OnPush3A67F0 accepts a point; winRun3A46B8 publishes point+2.
//! The caller copies that result, rejects cancel, subtracts a literal and
//! seeks a marker whose first instruction requests a map (Command40).
use crate::commands::DecodedCommand as Command;
use lycoris_formats::evd::Script;
use std::sync::Arc;

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WarpOwner {
    pub slot: usize,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub invocation: Arc<()>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub payload: Arc<[u8]>,
    pub start: usize,
    pub opened: u64,
    pub consumed: bool,
}

fn next(c: &Command) -> usize {
    c.offset + 4 + c.operands.len() * 4
}
fn target(c: &Command) -> Option<usize> {
    if c.opcode != 2 {
        return None;
    }
    let control = *c.operands.first()?;
    let base = c.offset + if control >> 24 == 0 { 8 } else { 16 };
    usize::try_from(base as i64 + i64::from((control << 8) as i32 >> 8) * 4).ok()
}
fn comparison(c: &Command, kind: u8, left: u32, right: u32) -> bool {
    c.opcode == 2
        && c.operands.len() == 3
        && c.operands[0] >> 24 == u32::from(kind)
        && c.operands[1] == left
        && c.operands[2] == right
}
fn window(c: &Command, message: u32) -> bool {
    c.opcode == 0x1b && c.operands.first() == Some(&((message << 16) | 18))
}

/// Recognize a bounded result-to-marker slice. Every local and destination is
/// discovered from the payload. Unsupported control/data flow is a hint miss;
/// it cannot affect the actual script's later native load. No flags, locals,
/// conditions, RNG, script cursor, window result or world state are modified.
pub fn warp_destination(payload: &[u8], start: usize, accepted: i32) -> Option<u32> {
    if accepted < 2 {
        return None;
    }
    let script = Script::parse(payload, 1024 * 1024, 4096).ok()?;
    let read = |at| Command::from_instruction(&script.instruction(at).ok()?).ok();
    let mut at = start;
    let mut poll = None;
    for _ in 0..64 {
        let c = read(at)?;
        if window(&c, 5) {
            poll = Some(c);
            break;
        }
        match c.opcode {
            0x0f | 0x03 | 0x67 => {}
            0x1b if window(&c, 1) || window(&c, 11) => {}
            _ => return None,
        }
        at = next(&c);
    }
    let poll = poll?;
    let wait = read(next(&poll))?;
    if !comparison(&wait, 2, 18, 0) || target(&wait)? > poll.offset {
        return None;
    }
    let copy = read(next(&wait))?;
    if copy.opcode != 0x14
        || copy.operands.len() != 3
        || copy.operands[0] != 0x110
        || copy.operands[2] != 18
    {
        return None;
    }
    let local = copy.operands[1];
    if !(1000..1010).contains(&local) {
        return None;
    }
    let cancel = read(next(&copy))?;
    let accept = read(next(&cancel))?;
    // This is a structural proof of the accepted branch: the native result
    // is greater than 1, so the cancel equality cannot take it.
    if !comparison(&cancel, 2, local, 1) || !comparison(&accept, 2, 0x6000_0000 | local, 1) {
        return None;
    }
    let cancel_store = read(target(&cancel)?)?;
    if cancel_store.opcode != 0x14 || cancel_store.operands != [0xf10, local, u32::MAX] {
        return None;
    }
    let arithmetic = read(target(&accept)?)?;
    if arithmetic.opcode != 0x14
        || arithmetic.operands.len() != 3
        || arithmetic.operands[..2] != [0xf12, local]
    {
        return None;
    }
    let index = (accepted as u32).wrapping_sub(arithmetic.operands[2]);
    if index > i32::MAX as u32 {
        return None;
    }
    let join = read(next(&arithmetic))?;
    if join.opcode != 2 || join.operands.len() != 1 || join.operands[0] >> 24 != 0 {
        return None;
    }
    at = target(&join)?;
    let mut last_poll = None;
    for _ in 0..64 {
        let c = read(at)?;
        if c.opcode == 0x0d {
            let seek = crate::commands::flow::command_0d(&c).ok()?;
            if seek.selector != 2 || !seek.advance_if_lower || c.operands != [local] {
                return None;
            }
            for n in 0..script.marker_count() {
                let marker = script.marker_entry(n).ok()??;
                if ((marker.command >> 28) & 7) != u32::from(seek.marker_kind) {
                    continue;
                }
                let value = (marker.command >> 8) & 0xfffff;
                if value == index {
                    if marker.command as u8 != 0xf0 {
                        return None;
                    }
                    let load = read(marker.offset + 4)?;
                    if load.opcode != 0x40
                        || load.argument & 0x80 != 0
                        || load.argument & 3 != 1
                        || load.operands.len() != 1
                    {
                        return None;
                    }
                    let map = u32::from(load.operands[0] as u16);
                    return (map < 1000).then_some(map);
                }
            }
            return None;
        }
        match c.opcode {
            0x0f | 0x03 | 0x67 | 0x11 => {}
            0x1b if window(&c, 5) => last_poll = Some(c.offset),
            0x1b if window(&c, 2) || window(&c, 12) => {}
            0x02 if comparison(&c, 0x82, 18, u32::MAX) => {
                // Closing the same window is a wait, not a destination branch.
                let back = target(&c)?;
                if last_poll.is_none_or(|poll| back > poll || poll - back > 4) {
                    return None;
                }
            }
            0x02 if comparison(&c, 0x82, local, u32::MAX) => {
                let forward = target(&c)?;
                if forward <= c.offset || forward - c.offset > 256 {
                    return None;
                }
                at = forward;
                continue;
            }
            // Only config-flag stores are harmless to this local dependency.
            0x14 if c.operands.len() == 3 && (c.operands[0] >> 4) & 15 == 0 => {}
            _ => return None,
        }
        at = next(&c);
    }
    None
}
