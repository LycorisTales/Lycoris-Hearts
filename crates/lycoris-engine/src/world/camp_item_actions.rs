//! Native camp item action permissions and list-parent discard commit.
//! DEBUG UpdateItemData45DEB0, SetItemData45DC00 in step2_00.
use super::World;
use crate::{flags::EventFlags, inventory::ItemInfo};
use lycoris_formats::item_parameters::{ItemParameter, ItemParameters};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemActions {
    pub item: u16,
    pub inventory_index: u8,
    pub quantity: u8,
    pub can_discard: bool,
    pub can_use: bool,
    pub kind: u8,
    pub target_mode: u8,
    pub effect: u16,
}
impl CampItemActions {
    pub fn project(
        index: u8,
        entry: ItemInfo,
        parameter: ItemParameter<'_>,
        battle: bool,
        restricted_item: u32,
    ) -> Self {
        let bits = parameter.bytes()[0x15];
        let permitted = restricted_item == 0 || restricted_item == u32::from(entry.item());
        let usage = (bits >> 1) & 3;
        Self {
            item: entry.item(),
            inventory_index: index,
            quantity: entry.quantity(),
            can_discard: permitted && !entry.equipped() && bits & 0x80 != 0,
            can_use: permitted
                && match usage {
                    1 => !battle,
                    2 => battle,
                    3 => true,
                    _ => false,
                },
            kind: parameter.kind(),
            target_mode: (bits >> 3) & 7,
            effect: parameter.special_effect(),
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            u32::from(self.item),
            u32::from(self.inventory_index),
            u32::from(self.quantity),
            u32::from(self.can_discard),
            u32::from(self.can_use),
            u32::from(self.kind),
            u32::from(self.target_mode),
            u32::from(self.effect),
        ] {
            fold(value);
        }
    }
}
impl World {
    pub fn camp_item_actions(
        &self,
        inventory_index: u8,
        flags: &EventFlags,
    ) -> io::Result<CampItemActions> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp item action has no persistent state"))?;
        let number =
            self.resolve_inventory_character(u32::from(seed.state.config.current_character()))?;
        let person = seed
            .state
            .people
            .get(number)
            .ok_or_else(|| io::Error::other("camp item action has no inventory owner"))?;
        let entry = person
            .inventory
            .get(u32::from(inventory_index))
            .copied()
            .ok_or_else(|| io::Error::other("camp item action row no longer exists"))?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let config = seed.state.config.bytes();
        let restricted = u32::from_le_bytes(config[0x520..0x524].try_into().unwrap());
        Ok(CampItemActions::project(
            inventory_index,
            entry,
            table.record(u32::from(entry.item()))?,
            flags.get(220),
            restricted,
        ))
    }

    /// Call only when the list parent consumes action result3, after the
    /// count child confirms. Revalidate the selected inventory row before
    /// mutation so an intervening script cannot discard a different item.
    pub fn commit_camp_item_discard(
        &mut self,
        expected: CampItemActions,
        count: u8,
        flags: &mut EventFlags,
    ) -> io::Result<bool> {
        let live = self.camp_item_actions(expected.inventory_index, flags)?;
        if live.item != expected.item || !live.can_discard || count == 0 || count > live.quantity {
            return Ok(false);
        }
        let number = self.resolve_inventory_character(u32::from(
            self.session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .current_character(),
        ))?;
        let seed = self.session_seed.as_mut().unwrap();
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let individual = table.record(u32::from(live.item))?.bytes()[0x16] & 0x10 != 0;
        let person = seed
            .state
            .people
            .get_mut(number)
            .ok_or_else(|| io::Error::other("camp inventory owner disappeared"))?;
        let mut inventory = person.inventory.clone();
        if individual {
            if !inventory.delete_possession_item(u32::from(live.inventory_index)) {
                return Ok(false);
            }
        } else if inventory.set_possession_item(&table, u32::from(live.item), -i32::from(count))?
            != 0
        {
            return Ok(false);
        }
        person.inventory = inventory;
        flags.set(437, true);
        seed.state
            .update_script_domains(flags, seed.state.global_values);
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_item_actions/tests.rs"]
mod tests;
