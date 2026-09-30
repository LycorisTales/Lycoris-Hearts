//! Composition of live lookup, equipped-item selection and equipment lists.
use crate::{
    character_lookup::{CharacterIdentity, find_character},
    equipment::display_equipped_items,
    equipment_element::{EquipmentModelOwner, EquipmentResourceOwner},
    equipment_list::{EquipmentDisplay, EquipmentSlots},
    personal::PersonalStore,
};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub struct DisplayTarget {
    pub character: u32,
    pub variant: u32,
    pub kind: u8,
    /// Already decoded native mode (authored operation minus one).
    pub mode: u8,
}
pub enum DisplaySelection {
    AllEquipped,
    Item(u32),
}

pub struct EquipmentDisplayState<'a, 'data, T> {
    pub identities: &'a [CharacterIdentity],
    pub slots: &'a mut EquipmentSlots<T>,
    pub people: &'a PersonalStore,
    pub parameters: &'a ItemParameters<'data>,
    pub fade_duration: f32,
}
impl<T: Clone + PartialEq> EquipmentDisplayState<'_, '_, T> {
    pub fn display(
        &mut self,
        target: DisplayTarget,
        selection: DisplaySelection,
        mut common: impl FnMut(u32) -> io::Result<u32>,
        owner: &mut (impl EquipmentModelOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        let Some(index) = find_character(
            self.identities,
            target.character as i32,
            target.variant,
            None,
            255,
            &mut common,
        )?
        else {
            return Ok(());
        };
        let actual = self.identities[index].number;
        let mut display = |item: u32, kind: i32, mode: u32| {
            let Some(list) = self.slots.get_mut(index) else {
                return Ok(());
            };
            list.display(
                EquipmentDisplay {
                    item: item as i32,
                    kind,
                    mode,
                    parent: actual,
                    fade_duration: self.fade_duration,
                },
                self.parameters,
                owner,
            )
        };
        match selection {
            DisplaySelection::Item(item) => {
                display(item, i32::from(target.kind), u32::from(target.mode))
            }
            DisplaySelection::AllEquipped => {
                let personal_id = if actual >= 9900 {
                    common(actual)?
                } else {
                    actual
                };
                let person = self.people.get(personal_id).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "equipment display has no personal record",
                    )
                })?;
                display_equipped_items(
                    &person.inventory,
                    i32::from(target.kind),
                    u32::from(target.mode),
                    |item, kind, mode| display(u32::from(item), kind, mode),
                )
            }
        }
    }
}

/// USA GetAbstractionCharacterNumber2C7898..2C7970, equipment branch only.
/// `identities` must retain native slot order, including unused entries.
/// The owner resolves a primary handle to its live identity; stale handles are
/// errors, not an excuse to run the native null-pointer fallback.
pub fn resolve_equipment_reference<T: Clone + PartialEq>(
    reference: u32,
    defaults: (u16, u16),
    identities: &[CharacterIdentity],
    equipment: Option<&EquipmentSlots<T>>,
    resolve_common: impl FnOnce(u32) -> io::Result<u32>,
    identity: impl FnOnce(&T) -> io::Result<CharacterIdentity>,
) -> io::Result<(u32, u16)> {
    let category = match reference {
        9950 => 1,
        9951 => u32::MAX,
        9952 => 3,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "equipment reference outside9950..9952",
            ));
        }
    };
    if let Some(equipment) = equipment
        && let Some(handle) =
            equipment.equipped_character(identities, defaults, category, 0, resolve_common)?
    {
        let actor = identity(handle)?;
        return Ok((actor.number, (actor.packed & 255) as u16));
    }
    let packed =
        ((reference - 9949) << 28) | (u32::from(defaults.0) << 8) | (u32::from(defaults.1) << 20);
    let found = find_character(identities, -1, packed, None, 0x7fff_ff00, Ok)?;
    Ok(found.map_or((0, 0), |index| {
        let actor = identities[index];
        (actor.number, (actor.packed & 255) as u16)
    }))
}
