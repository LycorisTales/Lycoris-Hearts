//! Camp tag-2 Items child projection. The inventory remains owned by the
//! persistent personal record; this child stores only cursor/lifecycle state.
use crate::inventory::PersonalInventory;
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemTab {
    All,
    Consumables,
    Equipment,
    Other,
}

impl ItemTab {
    pub const ALL: [Self; 4] = [Self::All, Self::Consumables, Self::Equipment, Self::Other];
    pub const fn index(self) -> u8 {
        match self {
            Self::All => 0,
            Self::Consumables => 1,
            Self::Equipment => 2,
            Self::Other => 3,
        }
    }

    const fn accepts_kind(self, kind: u8) -> bool {
        match self {
            Self::All => true,
            Self::Consumables => kind == 7,
            Self::Equipment => matches!(kind, 1..=3),
            Self::Other => matches!(kind, 4..=6 | 8 | 9),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemRow {
    pub inventory_index: u8,
    pub item: u16,
    pub quantity: u8,
    pub equipped: bool,
    pub kind: u8,

    pub can_discard: bool,
    pub can_use: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemsPhase {
    Active,
    Returning,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemsChild {
    pub tab: ItemTab,
    pub selected_row: usize,

    pub first_visible_row: usize,
    /// Selects the bank by bit 0 of the item parameter's byte 0x15.
    pub special_bank: bool,
    pub phase: ItemsPhase,
    /// The list's scroll hand; rows 3..10 of the list PAF 70 travel 225.
    #[serde(default)]
    pub hand: crate::world::camp_equipment::EquipmentScrollHand,
}

impl CampItemsChild {
    pub fn start(inventory: &PersonalInventory, table: &ItemParameters<'_>) -> io::Result<Self> {
        let child = Self {
            tab: ItemTab::All,
            selected_row: 0,
            first_visible_row: 0,
            special_bank: false,
            phase: ItemsPhase::Active,
            hand: Default::default(),
        };
        // Resolve every displayed item parameter when the window opens. A corrupt or
        // absent source record is an explicit error, never a blank item page.
        child.visible_rows(inventory, table)?;
        Ok(child)
    }

    /// Rebuild from the current persistent personal record each frame. The
    /// list never owns a second inventory copy, so item grants/use/equipment
    /// changes by their existing owners are visible at the next projection.
    pub fn visible_rows(
        &self,
        inventory: &PersonalInventory,
        table: &ItemParameters<'_>,
    ) -> io::Result<Vec<CampItemRow>> {
        let mut rows = Vec::new();
        for (index, entry) in inventory.entries().enumerate() {
            let item = entry.item();
            let parameter = table.record(u32::from(item))?;
            let special = parameter.bytes()[0x15] & 1 != 0;
            if special != self.special_bank {
                continue;
            }
            let kind = parameter.kind();
            if special {
                if kind != 9 {
                    continue;
                }
            } else if !self.tab.accepts_kind(kind) {
                continue;
            }
            rows.push(CampItemRow {
                inventory_index: u8::try_from(index).map_err(|_| {
                    io::Error::other("camp item index exceeds expanded inventory capacity")
                })?,
                item,
                quantity: entry.quantity(),
                equipped: entry.equipped(),
                kind,
                can_discard: false,
                can_use: false,
            });
        }
        Ok(rows)
    }

    pub fn select_tab(&mut self, tab: ItemTab) -> bool {
        if self.phase != ItemsPhase::Active || self.tab == tab {
            return false;
        }
        self.tab = tab;
        self.selected_row = 0;
        self.first_visible_row = 0;
        self.hand.rebind(225);
        true
    }

    pub fn select_bank(&mut self, special: bool) -> bool {
        if self.phase != ItemsPhase::Active || self.special_bank == special {
            return false;
        }
        self.special_bank = special;
        self.selected_row = 0;
        self.first_visible_row = 0;
        self.hand.rebind(225);
        true
    }

    pub fn move_row(&mut self, forward: bool, row_count: usize) -> bool {
        if self.phase != ItemsPhase::Active || row_count <= 1 {
            return false;
        }
        let previous = self.selected_row.min(row_count - 1);
        let next = if forward {
            (previous + 1) % row_count
        } else if previous == 0 {
            row_count - 1
        } else {
            previous - 1
        };
        self.selected_row = next;
        if row_count <= 8 || next == 0 {
            self.first_visible_row = 0;
        } else if next == row_count - 1 && previous == 0 {
            self.first_visible_row = row_count - 8;
        } else if next < self.first_visible_row {
            self.first_visible_row = next;
        } else if next >= self.first_visible_row + 8 {
            self.first_visible_row = next - 7;
        }
        true
    }

    /// L2/R2 (from the item list, or the cursor for a scrolled list) page
    /// through the list: keep the visible row while a page moves; on the
    /// first/last page go to the end, then wrap only on a fresh press. A true
    /// result plays the cursor sound.
    pub fn page(&mut self, next: bool, row_count: usize, fresh: bool) -> bool {
        if self.phase != ItemsPhase::Active {
            return false;
        }
        let Some((first, selected)) = super::list_navigation::scroll_page(
            self.first_visible_row,
            self.selected_row,
            row_count,
            8,
            next,
            fresh,
        ) else {
            return false;
        };
        self.first_visible_row = first;
        self.selected_row = selected;
        true
    }

    pub fn visible_window(&self, row_count: usize) -> std::ops::Range<usize> {
        let start = self.first_visible_row.min(row_count.saturating_sub(8));
        start..(start + 8).min(row_count)
    }

    pub fn refresh_selection(&mut self, row_count: usize) -> bool {
        let previous = (self.selected_row, self.first_visible_row);
        if self.selected_row >= row_count {
            self.selected_row = 0;
        }
        if row_count <= 8 {
            self.first_visible_row = 0;
        } else {
            self.first_visible_row = self.first_visible_row.min(row_count - 8);
            if self.selected_row < self.first_visible_row {
                self.first_visible_row = self.selected_row;
            } else if self.selected_row >= self.first_visible_row + 8 {
                self.first_visible_row = self.selected_row - 7;
            }
        }
        previous != (self.selected_row, self.first_visible_row)
    }
    pub fn selected<'a>(&self, rows: &'a [CampItemRow]) -> Option<&'a CampItemRow> {
        rows.get(self.selected_row)
    }

    /// The parent returns only after the list and all four tabs are inactive.
    /// This records the child's exit request; the parent owns that completion
    /// gate and the transition to Top.
    pub fn begin_return(&mut self) -> bool {
        if self.phase != ItemsPhase::Active {
            return false;
        }
        self.phase = ItemsPhase::Returning;
        true
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.tab.index()));
        fold(self.selected_row as u32);
        fold(self.first_visible_row as u32);
        fold(u32::from(self.special_bank));
        fold(u32::from(self.phase == ItemsPhase::Returning));
    }

    pub const fn retained_bytes(&self) -> usize {
        0
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/window_items/tests.rs"]
mod tests;
