//! Mod feature `kh2-combo`: the camp's Abilities screen, opened from the
//! Abilities entry of Jack's Status page while a Keyblade is equipped. L1/R1
//! step through its pages (action, growth and support abilities); its rows
//! toggle Jack's abilities, and each copy of a stacking ability is a row of
//! its own. Only what Jack owns is listed, up to the level or copies he owns,
//! and the AP is his earned capacity.
use crate::combat::kh2_abilities::{Abilities, Ability, Group};

/// Rows the list window shows at once.
pub const ABILITY_VISIBLE_ROWS: u8 = 10;
/// Frames of the list and info windows' entry.
pub const ABILITY_ENTRY_FRAMES: f32 = 9.0;

/// The rows of a page: each ability, and for a stacking ability each copy,
/// up to what `limits` holds (each ability's owned value; unowned abilities
/// have no row).
#[must_use]
pub fn group_rows(group: Group, limits: &Abilities) -> Vec<(Ability, u8)> {
    Ability::ALL
        .iter()
        .filter(|ability| ability.group() == group && limits.value(**ability) > 0)
        .flat_map(|ability| {
            let copies = if ability.stacks() {
                limits.value(*ability)
            } else {
                1
            };
            (0..copies).map(move |copy| (*ability, copy))
        })
        .collect()
}

/// What a press did to the abilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbilityChange {
    Accepted,
    /// The AP does not allow it.
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampAbilities {
    /// The page shown, an index into [`Group::ALL`].
    pub group: u8,
    /// The highlighted row on the page.
    pub row: u8,
    /// The first row the list shows.
    pub top: u8,
    /// Each growth ability's last level, which it takes again when turned on.
    levels: [u8; 5],
    /// The abilities as edited; the caller keeps the game's copy in step.
    pub values: Abilities,
    clock_bits: u32,
    /// Ticks since the page last changed.
    #[serde(default)]
    page_bits: u32,
    /// The windows' exit clock once Cancel closed the screen.
    #[serde(default)]
    exit_bits: Option<u32>,
    /// Each ability's owned value: the rows listed and how far they go.
    #[serde(default)]
    limits: Abilities,
    /// The AP Jack has earned.
    #[serde(default)]
    capacity: u16,
}

fn growth_slot(ability: Ability) -> Option<usize> {
    Ability::ALL
        .iter()
        .filter(|a| a.growth())
        .position(|a| *a == ability)
}

impl CampAbilities {
    /// The screen over the chosen `abilities`, listing what `limits` owns
    /// with `capacity` AP to spend.
    #[must_use]
    pub fn new(abilities: &Abilities, limits: &Abilities, capacity: u16) -> Self {
        let mut levels = [1; 5];
        for (slot, ability) in Ability::ALL.iter().filter(|a| a.growth()).enumerate() {
            levels[slot] = abilities.value(*ability).max(1);
        }
        Self {
            group: 0,
            row: 0,
            top: 0,
            levels,
            values: *abilities,
            clock_bits: 0.0f32.to_bits(),
            page_bits: 0.0f32.to_bits(),
            exit_bits: None,
            limits: *limits,
            capacity,
        }
    }

    /// The AP Jack has earned.
    #[must_use]
    pub fn capacity(&self) -> u16 {
        self.capacity
    }

    /// The page shown.
    #[must_use]
    pub fn page(&self) -> Group {
        Group::ALL[usize::from(self.group) % Group::ALL.len()]
    }

    /// Rows on the page shown.
    #[must_use]
    pub fn rows(&self) -> u8 {
        group_rows(self.page(), &self.limits).len() as u8
    }

    /// The ability a row of the page edits and, for a stacking ability,
    /// which copy.
    #[must_use]
    pub fn row_ability(&self, row: u8) -> Option<(Ability, u8)> {
        group_rows(self.page(), &self.limits)
            .get(usize::from(row))
            .copied()
    }

    /// Whether a row is on: a copy row while the count is past it.
    #[must_use]
    pub fn row_on(&self, row: u8) -> bool {
        self.row_ability(row)
            .is_some_and(|(ability, copy)| self.values.value(ability) > copy)
    }

    /// The windows' entry clock, 0 to [`ABILITY_ENTRY_FRAMES`].
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// The windows' exit clock, once the screen is closing.
    #[must_use]
    pub fn exit_clock(&self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }

    /// Starts the windows' exit; false when they already leave.
    pub fn begin_exit(&mut self) -> bool {
        if self.exit_bits.is_some() {
            return false;
        }
        self.exit_bits = Some(0.0f32.to_bits());
        true
    }

    /// The highlighted row's place in the list window.
    #[must_use]
    pub fn visible_row(&self) -> u8 {
        self.row - self.top
    }

    /// The level a growth row names: its own, or LV1 while off.
    #[must_use]
    pub fn shown_level(&self, ability: Ability) -> u8 {
        self.values.value(ability).max(1)
    }

    fn keep_shown(&mut self) {
        if self.row < self.top {
            self.top = self.row;
        } else if self.row >= self.top + ABILITY_VISIBLE_ROWS {
            self.top = self.row + 1 - ABILITY_VISIBLE_ROWS;
        }
    }

    /// Up/Down, without wrapping; the list scrolls to keep the row shown.
    /// Returns whether the cursor moved.
    pub fn move_row(&mut self, down: bool) -> bool {
        let next = if down {
            self.row + 1
        } else {
            match self.row.checked_sub(1) {
                Some(row) => row,
                None => return false,
            }
        };
        if next >= self.rows() {
            return false;
        }
        self.row = next;
        self.keep_shown();
        true
    }

    /// L2/R2: a window of rows up or down, stopping at the first and last.
    /// Returns whether the cursor moved.
    pub fn move_page(&mut self, down: bool) -> bool {
        let last = self.rows().saturating_sub(1);
        let next = if down {
            (self.row + ABILITY_VISIBLE_ROWS).min(last)
        } else {
            self.row.saturating_sub(ABILITY_VISIBLE_ROWS)
        };
        if next == self.row {
            return false;
        }
        self.row = next;
        if down {
            self.top = (self.top + ABILITY_VISIBLE_ROWS)
                .min(self.rows().saturating_sub(ABILITY_VISIBLE_ROWS));
        } else {
            self.top = self.top.saturating_sub(ABILITY_VISIBLE_ROWS);
        }
        self.keep_shown();
        true
    }

    /// L1/R1: the previous or next page, wrapping, from its first row.
    pub fn change_page(&mut self, next: bool) {
        let count = Group::ALL.len() as u8;
        self.group = if next {
            (self.group + 1) % count
        } else {
            (self.group + count - 1) % count
        };
        self.row = 0;
        self.top = 0;
        self.page_bits = 0.0f32.to_bits();
    }

    /// Ticks since the page last changed, for the change icons' loop.
    #[must_use]
    pub fn page_clock(&self) -> f32 {
        f32::from_bits(self.page_bits)
    }

    /// Confirm: the row turns on or off.
    pub fn toggle(&mut self) -> Option<AbilityChange> {
        let (ability, copy) = self.row_ability(self.row)?;
        let value = self.values.value(ability);
        let next = if ability.stacks() {
            if value > copy { value - 1 } else { value + 1 }
        } else if value > 0 {
            if let Some(slot) = growth_slot(ability) {
                self.levels[slot] = value;
            }
            0
        } else {
            growth_slot(ability).map_or(1, |slot| self.levels[slot])
        };
        let next = next.min(self.limits.value(ability));
        Some(if self.values.set(ability, next, self.capacity) {
            AbilityChange::Accepted
        } else {
            AbilityChange::Refused
        })
    }

    /// Left/Right on a growth row that is on: one level down or up. `None`
    /// on any other row or past LV1 and MAX.
    pub fn step_level(&mut self, up: bool) -> Option<AbilityChange> {
        let (ability, _) = self.row_ability(self.row)?;
        let slot = growth_slot(ability)?;
        let value = self.values.value(ability);
        if value == 0 {
            return None;
        }
        let next = if up {
            (value < self.limits.value(ability)).then_some(value + 1)?
        } else {
            (value > 1).then_some(value - 1)?
        };
        if !self.values.set(ability, next, self.capacity) {
            return Some(AbilityChange::Refused);
        }
        self.levels[slot] = next;
        Some(AbilityChange::Accepted)
    }

    pub(super) fn tick(&mut self, delta: f32) {
        self.clock_bits = (self.clock() + delta).min(ABILITY_ENTRY_FRAMES).to_bits();
        self.page_bits = (self.page_clock() + delta).min(1.0e6).to_bits();
        if let Some(exit) = self.exit_clock() {
            self.exit_bits = Some((exit + delta).to_bits());
        }
    }

    pub(super) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.group));
        fold(u32::from(self.row));
        fold(u32::from(self.top));
        for level in self.levels {
            fold(u32::from(level));
        }
        self.values.fold_digest(fold);
        fold(self.clock_bits);
        fold(self.page_bits);
        fold(self.exit_bits.unwrap_or(u32::MAX));
        self.limits.fold_digest(fold);
        fold(u32::from(self.capacity));
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_abilities/tests.rs"]
mod tests;
