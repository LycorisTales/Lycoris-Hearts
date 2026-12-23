//! Mod feature `kh2-combo`: the camp's Customize screen, opened from the
//! Customize entry of Jack's Status page while a Keyblade is equipped. Its
//! rows are the L1 shortcut slots; each steps through the spells and empty.
use crate::combat::kh2_shortcuts::{SLOTS, Shortcuts};

/// Frames of the list window's entry.
pub const CUSTOMIZE_ENTRY_FRAMES: f32 = super::camp_abilities::ABILITY_ENTRY_FRAMES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCustomize {
    /// The highlighted slot.
    pub row: u8,
    /// The shortcuts as edited; the caller keeps the game's copy in step.
    pub values: Shortcuts,
    clock_bits: u32,
    /// The window's exit clock once Cancel closed the screen.
    exit_bits: Option<u32>,
}

impl CampCustomize {
    #[must_use]
    pub fn new(shortcuts: &Shortcuts) -> Self {
        Self {
            row: 0,
            values: *shortcuts,
            clock_bits: 0.0f32.to_bits(),
            exit_bits: None,
        }
    }

    /// The window's entry clock, 0 to [`CUSTOMIZE_ENTRY_FRAMES`].
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// The window's exit clock, once the screen is closing.
    #[must_use]
    pub fn exit_clock(&self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }

    /// Starts the window's exit; false when it already leaves.
    pub fn begin_exit(&mut self) -> bool {
        if self.exit_bits.is_some() {
            return false;
        }
        self.exit_bits = Some(0.0f32.to_bits());
        true
    }

    /// Up/Down, without wrapping. Returns whether the cursor moved.
    pub fn move_row(&mut self, down: bool) -> bool {
        let next = if down {
            self.row + 1
        } else {
            match self.row.checked_sub(1) {
                Some(row) => row,
                None => return false,
            }
        };
        if usize::from(next) >= SLOTS {
            return false;
        }
        self.row = next;
        true
    }

    /// The highlighted slot's next or previous spell, among those learned
    /// (tier above 0 in `tiers`).
    pub fn step(&mut self, forward: bool, tiers: &[u8; 6]) -> bool {
        self.values
            .step_learned(usize::from(self.row), forward, tiers)
    }

    pub(super) fn tick(&mut self, delta: f32) {
        self.clock_bits = (self.clock() + delta).min(CUSTOMIZE_ENTRY_FRAMES).to_bits();
        if let Some(exit) = self.exit_clock() {
            self.exit_bits = Some((exit + delta).to_bits());
        }
    }

    pub(super) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.row));
        self.values.fold_digest(fold);
        fold(self.clock_bits);
        fold(self.exit_bits.unwrap_or(u32::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kh2_customize_rows_stop_at_the_ends_and_step_their_slot() {
        let mut screen = CampCustomize::new(&Shortcuts {
            slots: [Some(0), Some(1), Some(2), Some(3)],
        });
        assert!(!screen.move_row(false));
        for _ in 0..3 {
            assert!(screen.move_row(true));
        }
        assert!(!screen.move_row(true));
        assert!(screen.step(false, &[3; 6]));
        assert_eq!(screen.values.slots, [Some(0), Some(1), Some(2), Some(2)]);
        assert!(screen.begin_exit());
        assert!(!screen.begin_exit());
    }
}
