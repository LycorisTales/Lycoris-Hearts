use super::{EventAssets, World};
use crate::{
    flags::EventFlags,
    interpreter::{Interpreter, ScriptValueAccess},
};
use std::{io, sync::Arc};
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Group {
    pub number: u16,
    pub attributes: u8,
    /// File182 byte+3, distinct from the byte+2 shuffle attributes.
    pub revival: u8,
    pub default_live: u16,
    pub flags: Vec<u16>,
}

/// Native field class2 is registered only after Step0's group-data gate.
/// Prepared metadata alone does not make GetCharacterSubManager(2) succeed.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldManager {
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    groups: Option<Arc<[Group]>>,
    registered: bool,
}

impl FieldManager {
    pub(crate) fn prepare(&mut self, bytes: Option<&[u8]>) -> io::Result<()> {
        let groups = bytes.map(parse).transpose()?.map(Arc::from);
        self.groups = groups;
        self.registered = false;
        Ok(())
    }

    pub(crate) fn register(&mut self) {
        self.registered = true;
    }

    pub(crate) fn retire(&mut self) {
        *self = Self::default();
    }

    pub fn registered(&self) -> bool {
        self.registered
    }

    /// Resident Command44 2D59A0 selects class2; the field-overlay target
    /// 381200 is Revival(0x80), not the battle-overlay acquisition function.
    pub(crate) fn revive(
        &self,
        argument: u8,
        values: Option<&mut ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        if !self.registered {
            return Ok(());
        }
        let groups = self.groups.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "registered field CharaPut manager has no prepared group data",
            )
        })?;
        if !groups
            .iter()
            .any(|group| revival_mode(group, argument).is_some() && !group.flags.is_empty())
        {
            return Ok(());
        }
        let values = values.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "field CharaPut revival requires the live script flags/RNG owner",
            )
        })?;
        let mut flags = values.flags().clone();
        revive(groups, argument, &mut flags, |bound| {
            values.random_bounded(bound)
        });
        for group in groups {
            if revival_mode(group, argument).is_some() {
                for id in &group.flags {
                    values.set_flag(u32::from(*id), flags.get(u32::from(*id)));
                }
            }
        }
        Ok(())
    }

    pub fn retained_bytes(&self) -> usize {
        self.groups.as_ref().map_or(0, |groups| {
            2 * std::mem::size_of::<usize>()
                + std::mem::size_of_val(groups.as_ref())
                + groups
                    .iter()
                    .map(|group| group.flags.capacity() * std::mem::size_of::<u16>())
                    .sum::<usize>()
        })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.registered));
        fold(u32::from(self.groups.is_some()));
        if let Some(groups) = &self.groups {
            fold(groups.len() as u32);
            for group in groups.iter() {
                fold(u32::from(group.number));
                fold(u32::from(group.attributes));
                fold(u32::from(group.revival));
                fold(u32::from(group.default_live));
                fold(group.flags.len() as u32);
                for flag in &group.flags {
                    fold(u32::from(*flag));
                }
            }
        }
    }
}

fn revival_mode(group: &Group, argument: u8) -> Option<u8> {
    // USA38125C compares against the full u8 argument, not argument&0x80.
    let mode = group.revival & 0x7f;
    (group.revival & 0x80 == argument && matches!(mode, 1 | 2)).then_some(mode)
}

fn revive(
    groups: &[Group],
    argument: u8,
    flags: &mut EventFlags,
    mut random: impl FnMut(u32) -> u32,
) {
    for group in groups {
        let wanted = match revival_mode(group, argument) {
            Some(1) => i32::MAX,
            Some(2) => live(group, flags) as i32 + 1,
            _ => continue,
        };
        // Fill/last-member paths consume no Random; partial mode2 calls use
        // exactly the existing native Random(n) plus cyclic eligible scan.
        set(group, wanted, flags, &mut random);
    }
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
        let revival = *bytes.get(offset + 3).ok_or_else(invalid)?;
        let count = word(offset + 4)? as usize;
        let default_live = word(offset + 6)?;
        let mut flags = Vec::with_capacity(count);
        for i in 0..count {
            flags.push(word(offset + 8 + 2 * i)?);
        }
        result.push(Group {
            number,
            attributes,
            revival,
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
    /// Field class2 owns this table. Resident E0 sees a NULL submanager as a
    /// completed no-op, even when group metadata has already been prepared.
    pub(crate) fn attach_life_flag_record(
        &mut self,
        character: u32,
        variant: u32,
        flag: u16,
    ) -> bool {
        if !self.chara_put_manager.registered() {
            return true;
        }
        if character == 0 || character >= 0x10cd || flag == 0 {
            self.note_once_dynamic(
                format!("session.charaput.refused:{character}:{flag}"),
                "session.charaput.refused",
                format!(
                    "attach life flag refuses character {character} flag {flag}; the guard is id != 0 && id < 0x10CD && flag != 0 (USA381580)"
                ),
                Some(0xe0),
            );
            return false;
        }
        let record = super::CharaPutRecord {
            character: character as u16,
            variant: variant as u8,
            flag,
        };
        // USA3815B0 stops at the first free row, before any later duplicate.
        // Detach therefore leaves a zero row rather than compacting the table.
        if let Some(row) = self
            .chara_put
            .iter_mut()
            .take(crate::actors::ACTOR_SLOTS)
            .find(|row| {
                row.character == 0
                    || (row.character == record.character && row.variant == record.variant)
            })
        {
            if row.character == 0 {
                *row = record;
                return true;
            }
            // Same flag returns1; a conflicting flag returns-1 without a write.
            return row.flag == flag;
        }
        if self.chara_put.len() >= crate::actors::ACTOR_SLOTS {
            return false;
        }
        self.chara_put.push(record);
        true
    }

    pub(crate) fn chara_put_life_flag(&self, character: u32, variant: u32) -> i16 {
        if !self.chara_put_manager.registered() || character == 0 || character >= 0x10cd {
            return -1;
        }
        self.chara_put
            .iter()
            .take(crate::actors::ACTOR_SLOTS)
            .find(|row| u32::from(row.character) == character && row.variant == variant as u8)
            .map_or(-1, |row| row.flag as i16)
    }

    /// Detach3814F0 affects the first native row only and does not clear the
    /// persistent flag or a battle's already captured initiating flag.
    pub(crate) fn detach_life_flag_record(&mut self, character: u32, variant: u32) -> bool {
        if !self.chara_put_manager.registered() || character == 0 || character >= 0x10cd {
            return false;
        }
        if let Some(row) = self
            .chara_put
            .iter_mut()
            .take(crate::actors::ACTOR_SLOTS)
            .find(|row| u32::from(row.character) == character && row.variant == variant as u8)
        {
            *row = super::CharaPutRecord::default();
            return true;
        }
        false
    }

    /// CharacterRelease385A20 runs after model detach, before physical Delete.
    pub(super) fn chara_put_character_released(&mut self, actor: crate::actors::ActorId) {
        if let Some(actor) = self.actors.get(actor) {
            let (character, variant) = (actor.number, actor.packed);
            self.detach_life_flag_record(character, variant);
        }
    }

    pub(crate) fn retire_field_chara_put_manager(&mut self) {
        self.chara_put_manager.retire();
        // The native inline196-slot allocation is freed with the manager.
        self.chara_put = Vec::new();
    }

    /// A fixed native196-row image makes an implicit empty suffix equivalent
    /// to explicit zero rows without hashing vector capacity or write history.
    pub(super) fn chara_put_binding_image(&self) -> [u8; crate::actors::ACTOR_SLOTS * 8] {
        let mut image = [0; crate::actors::ACTOR_SLOTS * 8];
        for (index, row) in self
            .chara_put
            .iter()
            .take(crate::actors::ACTOR_SLOTS)
            .enumerate()
        {
            let packed = u32::from(row.character) | (u32::from(row.variant) << 24);
            image[index * 8..index * 8 + 4].copy_from_slice(&packed.to_le_bytes());
            image[index * 8 + 4..index * 8 + 6].copy_from_slice(&row.flag.to_le_bytes());
        }
        image
    }

    pub(crate) fn prepare_field_chara_put_manager(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let bytes = assets.chara_put_groups()?;
        self.chara_put_manager.prepare(bytes.as_deref())?;
        self.chara_put = Vec::new();
        Ok(())
    }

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

    /// MakeAllCharaSchedule state2 calls Revival(0) on CGame+3C directly
    /// after ShuffleLiveFlags (USA3838FC..38390C), before SetScriptNumber
    /// 1000/0. Like the shuffle, it does not go through GetCharacterSubManager.
    pub(crate) fn revive_chara_put_live_flags(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        argument: u8,
    ) -> io::Result<()> {
        let Some(bytes) = assets.chara_put_groups()? else {
            return Ok(());
        };
        revive(&parse(&bytes)?, argument, &mut interpreter.flags, |n| {
            if n == 0 {
                0
            } else {
                interpreter.random.draw() % n
            }
        });
        Ok(())
    }

    /// Field Step0 route1 (Radi+182 == 1: New Game via AtFirstProc_Run
    /// 3833AC, or a tag6 Strong load rewritten at 385B6C) calls
    /// InitializeDefaultLiveFlags3813D0 after registering the manager
    /// (USA384FE8, 385070..3850A8). Each group with a nonzero default goes
    /// through SetGroupLiveFlagNumber from its current count; route2 loads
    /// keep the saved flags. Groups outside script 1000's resets (451,
    /// Killer Queen's 0x17EB) are only ever raised here.
    pub(crate) fn initialize_default_chara_put_live_flags(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(bytes) = assets.chara_put_groups()? else {
            return Ok(());
        };
        for group in parse(&bytes)?
            .iter()
            .filter(|group| group.default_live != 0)
        {
            let wanted = i32::from(group.default_live);
            set(group, wanted, &mut interpreter.flags, |n| {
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
