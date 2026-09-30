use super::{EventAssets, World};
use crate::{flags::EventFlags, interpreter::Interpreter};
use std::io;
#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub number: u16,
    pub attributes: u8,
    pub default_live: u16,
    pub flags: Vec<u16>,
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "truncated chara-put group table",
    )
}
pub(crate) fn parse(bytes: &[u8]) -> io::Result<Vec<Group>> {
    let word = |offset: usize| -> io::Result<u16> {
        Ok(u16::from_le_bytes(
            bytes
                .get(offset..offset + 2)
                .ok_or_else(invalid)?
                .try_into()
                .unwrap(),
        ))
    };
    let count =
        u32::from_le_bytes(bytes.get(8..12).ok_or_else(invalid)?.try_into().unwrap()) as usize;
    if count > bytes.len() / 8 {
        return Err(invalid());
    }
    let mut result = Vec::with_capacity(count);
    let mut offset = 12;
    for _ in 0..count {
        let number = word(offset)?;
        let attributes = *bytes.get(offset + 2).ok_or_else(invalid)?;
        let count = word(offset + 4)? as usize;
        let default_live = word(offset + 6)?;
        let mut flags = Vec::with_capacity(count);
        for i in 0..count {
            flags.push(word(offset + 8 + 2 * i)?);
        }
        result.push(Group {
            number,
            attributes,
            default_live,
            flags,
        });
        offset += 8 + ((count + 1) & !1) * 2;
    }
    Ok(result)
}
pub(crate) fn live(group: &Group, flags: &EventFlags) -> usize {
    group
        .flags
        .iter()
        .filter(|id| flags.get(u32::from(**id)))
        .count()
}
/// Draw one index, then scan cyclically for a flag of the requested state.
/// This is not uniform selection among eligible flags; preserving this bias
/// and exactly one Random(n) draw per changed flag is native behavior.
pub(crate) fn set(
    group: &Group,
    wanted: i32,
    flags: &mut EventFlags,
    mut random: impl FnMut(u32) -> u32,
) -> i32 {
    let old = live(group, flags);
    let wanted = wanted.clamp(0, group.flags.len() as i32) as usize;
    if wanted == old {
        return old as i32;
    }
    if wanted == 0 || wanted == group.flags.len() {
        for flag in &group.flags {
            flags.set(u32::from(*flag), wanted != 0);
        }
        return old as i32;
    }
    let enable = wanted > old;
    for _ in 0..old.abs_diff(wanted) {
        let start = random(group.flags.len() as u32) as usize;
        if let Some(flag) = (0..group.flags.len())
            .map(|i| group.flags[(start + i) % group.flags.len()])
            .find(|id| flags.get(u32::from(*id)) != enable)
        {
            flags.set(u32::from(flag), enable);
        } else {
            break;
        }
    }
    old as i32
}
impl World {
    pub(crate) fn shuffle_chara_put_live_flags(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(bytes) = assets.chara_put_groups()? else {
            return Ok(());
        };
        for group in parse(&bytes)?
            .iter()
            .filter(|group| group.attributes & 1 != 0)
        {
            let count = live(group, &interpreter.flags) as i32;
            set(group, 0, &mut interpreter.flags, |n| {
                if n == 0 {
                    0
                } else {
                    interpreter.random.draw() % n
                }
            });
            set(group, count, &mut interpreter.flags, |n| {
                if n == 0 {
                    0
                } else {
                    interpreter.random.draw() % n
                }
            });
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "../../tests/unit/world/chara_put_groups/tests.rs"]
mod tests;
