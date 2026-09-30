//! Relative branch Command02, debug 2EBD10.
use crate::script::Cursor;
use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

/// CheckCondition02 and common comparison dispatch at 2E7F30.
pub fn value_condition(
    kind: u8,
    operand: u64,
    mut get: impl FnMut(i32) -> io::Result<u32>,
) -> io::Result<bool> {
    if kind & 127 != 2 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("condition kind {kind:#x} requires owner"),
        ));
    }
    let left = get((operand as u32 & 4095) as i32)? as i32;
    let control = (operand >> 24) as u8;
    let mut right = (operand >> 32) as u32;
    if control & 128 != 0 {
        right = get(right as i32)?;
    }
    let right = right as i32;
    Ok(match ((kind >> 7) << 2) | ((control >> 5) & 3) {
        0 => left == right,
        2 => left >= right,
        3 => left > right,
        4 => left != right,
        6 => left < right,
        7 => left <= right,
        _ => false,
    })
}

pub fn command_02(
    command: &Instruction<'_>,
    cursor: &mut Cursor,
    condition: impl FnOnce(u8, u64) -> io::Result<bool>,
) -> io::Result<i32> {
    if command.opcode() != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command02",
        ));
    }
    let reader = Reader::new(command.operands);
    let read = |offset| {
        reader
            .u32(offset)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    };
    let control = read(0)?;
    let kind = (control >> 24) as u8;
    let consumed = if kind == 0 { 4 } else { 12 };
    if kind != 0 && !condition(kind, u64::from(read(4)?) | (u64::from(read(8)?) << 32))? {
        return Ok(0);
    }
    let displacement = ((control << 8) as i32 >> 8) as i64 * 4;
    let base = command
        .offset
        .checked_add(4 + consumed)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "branch base overflow"))?;
    let target = i64::try_from(base)
        .ok()
        .and_then(|base| base.checked_add(displacement))
        .and_then(|target| usize::try_from(target).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "branch target outside address space",
            )
        })?;
    cursor.0 = Some(target);
    Ok(2)
}
