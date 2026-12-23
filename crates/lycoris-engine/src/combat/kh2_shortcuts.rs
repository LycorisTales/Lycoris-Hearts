//! Mod feature `kh2-combo`: the spells on the L1 shortcut panel, set on the
//! camp's Customize screen and kept beside the save slot.
use std::io;

/// Shortcut slots, in button order: Circle, Triangle, Square, Cross.
pub const SLOTS: usize = 4;
/// Spells a slot can hold, in spell order.
pub const SPELLS: u8 = 6;

const SIDECAR_MAGIC: &[u8; 8] = b"LTKH2SC1";
/// A slot without a spell, in the file.
const EMPTY: u8 = 0xff;

/// Each slot's spell; `None` is an empty slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shortcuts {
    pub slots: [Option<u8>; SLOTS],
}

impl Default for Shortcuts {
    /// Every slot empty: the player fills them on the Customize screen.
    fn default() -> Self {
        Self {
            slots: [None; SLOTS],
        }
    }
}

impl Shortcuts {
    /// The spell on `slot`, if any.
    #[must_use]
    pub fn spell(&self, slot: usize) -> Option<u8> {
        self.slots.get(slot).copied().flatten()
    }

    /// Steps `slot` to the next or previous spell, through every spell and
    /// then empty, wrapping. Returns whether the slot exists.
    pub fn step(&mut self, slot: usize, forward: bool) -> bool {
        let Some(value) = self.slots.get_mut(slot) else {
            return false;
        };
        // Spells are 0..SPELLS and empty is SPELLS.
        let at = value.unwrap_or(SPELLS);
        let count = SPELLS + 1;
        let next = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        *value = (next < SPELLS).then_some(next);
        true
    }

    /// [`Self::step`] past every spell not learned (tier 0 in `tiers`), so
    /// the slot lands on a learned spell or empty.
    pub fn step_learned(&mut self, slot: usize, forward: bool, tiers: &[u8; 6]) -> bool {
        for _ in 0..=SPELLS {
            if !self.step(slot, forward) {
                return false;
            }
            if self
                .spell(slot)
                .is_none_or(|spell| tiers[usize::from(spell)] > 0)
            {
                break;
            }
        }
        true
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = SIDECAR_MAGIC.to_vec();
        bytes.extend(self.slots.map(|slot| slot.unwrap_or(EMPTY)));
        bytes
    }

    /// Reads [`Shortcuts::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "shortcut file is invalid");
        let values = bytes
            .strip_prefix(SIDECAR_MAGIC.as_slice())
            .and_then(|rest| <[u8; SLOTS]>::try_from(rest).ok())
            .ok_or_else(invalid)?;
        let mut slots = [None; SLOTS];
        for (slot, value) in slots.iter_mut().zip(values) {
            *slot = match value {
                EMPTY => None,
                spell if spell < SPELLS => Some(spell),
                _ => return Err(invalid()),
            };
        }
        Ok(Self { slots })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for slot in self.slots {
            fold(u32::from(slot.unwrap_or(EMPTY)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fire, Blizzard, Thunder and Cure.
    const FILLED: Shortcuts = Shortcuts {
        slots: [Some(0), Some(1), Some(2), Some(3)],
    };

    #[test]
    fn kh2_shortcuts_start_empty() {
        assert_eq!(Shortcuts::default().slots, [None; SLOTS]);
    }

    #[test]
    fn kh2_shortcuts_step_through_every_spell_and_empty() {
        let mut shortcuts = FILLED;
        assert_eq!(shortcuts.spell(3), Some(3));
        shortcuts.step(3, true);
        shortcuts.step(3, true);
        assert_eq!(shortcuts.spell(3), Some(5));
        shortcuts.step(3, true);
        assert_eq!(shortcuts.spell(3), None);
        shortcuts.step(3, true);
        assert_eq!(shortcuts.spell(3), Some(0));
        shortcuts.step(3, false);
        assert_eq!(shortcuts.spell(3), None);
        assert!(!shortcuts.step(4, true));
    }

    #[test]
    fn kh2_shortcuts_sidecar_round_trips_and_refuses_others() {
        let shortcuts = Shortcuts {
            slots: [Some(5), None, Some(0), Some(0)],
        };
        assert_eq!(
            Shortcuts::from_bytes(&shortcuts.to_bytes()).unwrap(),
            shortcuts
        );
        assert!(Shortcuts::from_bytes(b"LTKH2SC1\x00\x01\x02\x06").is_err());
        assert!(Shortcuts::from_bytes(b"LTKH2SC1\x00\x01\x02").is_err());
        assert!(Shortcuts::from_bytes(b"nope").is_err());
    }

    #[test]
    fn stepping_skips_spells_not_learned() {
        let mut shortcuts = FILLED;
        let tiers = [1, 0, 0, 2, 0, 0];
        assert!(shortcuts.step_learned(0, true, &tiers));
        assert_eq!(shortcuts.spell(0), Some(3));
        assert!(shortcuts.step_learned(0, true, &tiers));
        assert_eq!(shortcuts.spell(0), None);
        assert!(shortcuts.step_learned(0, true, &tiers));
        assert_eq!(shortcuts.spell(0), Some(0));
    }
}
