//! Script character/item indirection, debug 2E5470 and 2E4FE0.
use crate::{defaults::ScriptDefaults, event_values::ScriptValues};
use std::io;

/// Session config fields at830 and834+4*i; no implicit save-game defaults.
pub struct CommonCharacters {
    pub current: u16,
    pub party: [u16; 5],
}

impl CommonCharacters {
    /// IsJoinParty28C910 after common abstraction. Empty slots can match zero.
    pub fn contains_resolved(&self, character: u32) -> bool {
        self.party
            .iter()
            .any(|&member| u32::from(member) == character)
    }
    /// Common helper2C0BA0. Person key is byte57 after owner lookup, with
    /// missing person ordered as signed -1. All five party slots participate,
    /// including zero slots. The owner handles any recursive abstraction.
    pub fn resolve(
        &self,
        number: u32,
        talk_character: impl FnOnce() -> io::Result<Option<u32>>,
        mut person_key: impl FnMut(u16) -> io::Result<Option<u8>>,
    ) -> io::Result<u32> {
        match number {
            0..9900 => Ok(number),
            9900 => Ok(u32::from(self.current)),
            9901..=9905 => Ok(u32::from(self.party[(number - 9901) as usize])),
            9906 => Ok(talk_character()?.unwrap_or(number)),
            9907..=9911 => {
                let mut ordered = [(0u16, 0i32); 5];
                for (index, character) in self.party.iter().copied().enumerate() {
                    let key = person_key(character)?.map_or(-1, i32::from);
                    let mut position = index;
                    while position > 0 && key < ordered[position - 1].1 {
                        ordered[position] = ordered[position - 1];
                        position -= 1;
                    }
                    ordered[position] = (character, key);
                }
                Ok(u32::from(ordered[(number - 9907) as usize].0))
            }
            // USA 2A8924..2A8928: no arm above 9911, the number is unchanged.
            _ => Ok(number),
        }
    }
}

/// GetAbstractionItemNumber (USA 2C74E0). 9900..9909 read the caller's locals;
/// above that it returns -1 and leaves the number (2C7538), and no caller
/// tests the return, so the raw number is the item.
pub fn item(number: u32, values: &ScriptValues) -> io::Result<u32> {
    match number {
        9900..=9909 => Ok(values.local[(number - 9900) as usize]),
        _ => Ok(number),
    }
}

pub fn character(
    mut number: u32,
    mut variant: u32,
    defaults: &ScriptDefaults,
    values: &ScriptValues,
    common: impl FnOnce(u32) -> io::Result<u32>,
    external: impl FnOnce(u32) -> io::Result<(u32, u32)>,
) -> io::Result<(u32, u32)> {
    match number {
        0 => {
            number = u32::from(defaults.character);
            variant = u32::from(defaults.variant);
        }
        1..9900 => {}
        9900..=9949 => number = common(number)?,
        9953..=9962 => {
            let packed = values.local[(number - 9953) as usize];
            number = packed & 65535;
            variant = (packed >> 16) & 255;
        }
        9950..=9952 | 9970..=9971 => {
            (number, variant) = external(number)?;
        }
        // USA 2C7A80: 9963..9969 and numbers above 9971 resolve to (0, 0).
        _ => {
            number = 0;
            variant = 0;
        }
    }
    if variant >= 200 {
        variant -= 199;
        if variant < 41 {
            let byte = 40 - variant;
            variant = (values.local[(byte / 4) as usize] >> ((byte % 4) * 8)) & 255;
        }
    }
    Ok((number, variant))
}
