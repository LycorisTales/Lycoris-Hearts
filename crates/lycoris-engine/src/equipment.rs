//! Command 0x1A's authored equipment request. Character/item abstraction and
//! equipment-manager mutation are separate owner operations.
use crate::defaults::ScriptDefaults;
use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

pub fn display_equipped_items(
    inventory: &crate::inventory::PersonalInventory,
    kind: i32,
    mode: u32,
    mut display: impl FnMut(u16, i32, u32) -> io::Result<()>,
) -> io::Result<()> {
    for item in inventory.entries() {
        if item.0[3] & 1 != 0 {
            display(item.item(), kind, mode)?;
        }
    }
    Ok(())
}

pub trait EquipmentCommandOwner {
    fn manager_available(&self) -> bool;
    fn is_party(&mut self, character: u32) -> io::Result<bool>;
    fn update_inventory(&mut self, character: u32, item: u32, flags: u32) -> io::Result<()>;
    fn display_all(&mut self, character: u32, variant: u32, kind: u8, mode: u8) -> io::Result<()>;
    fn display_item(
        &mut self,
        character: u32,
        variant: u32,
        item: u32,
        kind: u8,
        mode: u8,
    ) -> io::Result<()>;
}

/// Runs command 0x1A. Call only after both script abstractions succeed,
/// including when the equipment manager is absent. Host errors stop dispatch;
/// mutations already made by an owner remain and the runtime must latch failure.
pub fn execute_resolved(
    request: EquipmentRequest,
    character: u32,
    variant: u32,
    item: u32,
    owner: &mut impl EquipmentCommandOwner,
) -> io::Result<()> {
    if !owner.manager_available() {
        return Ok(());
    }
    if character < 305 {
        if request.update_inventory_equipment {
            let flags = u32::from(request.equipment_flags)
                | if owner.is_party(character)? { 0x100 } else { 0 };
            owner.update_inventory(character, item, flags)?;
        }
        if request.display_operation != 0 {
            owner.display_all(
                character,
                variant,
                request.display_type,
                request.display_operation - 1,
            )?;
        }
    } else if request.display_operation != 0 {
        owner.display_item(
            character,
            variant,
            item,
            request.display_type,
            request.display_operation - 1,
        )?;
    }
    Ok(())
}

/// Resolved inventory branch input. flags combines authored equipment flags
/// with party membership bit 0x100; effects_available describes the actual owner.
pub struct InventoryEquipmentUpdate {
    pub character: u32,
    pub item: u32,
    pub flags: u32,
    pub effects_available: bool,
}

/// Command 0x1A's inventory branch after abstraction and manager availability gates.
/// Display is a subsequent, independent operation owned by the caller.
pub fn update_personal_equipment(
    people: &mut crate::personal::PersonalStore,
    table: &lycoris_formats::item_parameters::ItemParameters<'_>,
    request: InventoryEquipmentUpdate,
    effect: impl FnMut(EquipmentEffect) -> io::Result<()>,
    zero_item_gate: impl FnOnce() -> io::Result<bool>,
) -> io::Result<()> {
    if request.character >= 305 {
        return Ok(());
    }
    if let Some(person) = people.get_mut(request.character) {
        let index = person
            .inventory
            .search(request.item, 0)
            .map(|(index, _)| index as u32);
        if let Some(index) = index {
            // The game's return codes are ignored here; host failures still halt.
            set_equipped_index(
                Some(&mut person.inventory),
                table,
                request.character,
                index,
                request.flags,
                request.effects_available,
                effect,
            )?;
        }
    }

    reflect_armor_model(Some(table), request.item, zero_item_gate, |model| {
        if let Some(person) = people.get_mut(request.character) {
            person.set_armor_model(model);
        }
        Ok(())
    })
}

/// Reflects the armour's model type. The item-zero query is a gate: its
/// result is tested but does not replace the retained item index.
/// The owner performs character abstraction/personal lookup only when writing.
pub fn reflect_armor_model(
    table: Option<&lycoris_formats::item_parameters::ItemParameters<'_>>,
    item: u32,
    zero_item_gate: impl FnOnce() -> io::Result<bool>,
    write_personal_model: impl FnOnce(u8) -> io::Result<()>,
) -> io::Result<()> {
    let Some(table) = table else { return Ok(()) };
    if item == 0 && !zero_item_gate()? {
        return Ok(());
    }
    let parameter = table.record(item)?;
    if parameter.kind() != 2 || parameter.modeling_value() == 0 {
        return Ok(());
    }
    // The byte store truncates after the full u16 nonzero test.
    write_personal_model(parameter.modeling_value() as u8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EquipmentEffect {
    Abort {
        id: u16,
        character: u32,
        parameter: u32,
    },
    /// Executes a special effect: source and target are this character;
    /// remaining parameter fields zero except effect ID and parameter word.
    Execute {
        id: u16,
        character: u32,
        parameter: u32,
    },
}

pub fn set_equipped_index(
    inventory: Option<&mut crate::inventory::PersonalInventory>,
    table: &lycoris_formats::item_parameters::ItemParameters<'_>,
    character: u32,
    index: u32,
    flags: u32,
    effect_manager_present: bool,
    mut effect: impl FnMut(EquipmentEffect) -> io::Result<()>,
) -> io::Result<i32> {
    let Some(inventory) = inventory else {
        return Ok(-3);
    };
    let Some(target) = inventory.get(index) else {
        return Ok(-1);
    };
    let parameter = table.record(u32::from(target.item()))?;
    if !parameter.equippable() {
        return Ok(-2);
    }
    let effects = flags & 0x100 != 0 && effect_manager_present;
    let mut mode = flags & 0x7f;
    if mode == 1 {
        let kind = parameter.kind();
        let count = inventory.entries().count();
        for current in 0..count {
            let entry = inventory
                .get_mut(current as u32)
                .ok_or_else(|| io::Error::other("inventory changed during equip"))?;
            if entry.0[3] & 1 == 0 {
                continue;
            }
            let old = table.record(u32::from(entry.item()))?;
            if old.kind() != kind {
                continue;
            }
            entry.0[3] &= !1;
            if effects && old.special_effect() != 0 {
                effect(EquipmentEffect::Abort {
                    id: old.special_effect(),
                    character,
                    parameter: old.effect_parameter(),
                })?;
            }
        }
    } else if mode == 0 {
        if effects && target.0[3] & 1 != 0 && parameter.special_effect() != 0 {
            effect(EquipmentEffect::Abort {
                id: parameter.special_effect(),
                character,
                parameter: parameter.effect_parameter(),
            })?;
        }
    } else {
        mode = 1;
    }
    let target = inventory
        .get_mut(index)
        .ok_or_else(|| io::Error::other("equipment target disappeared"))?;
    target.0[3] = (target.0[3] & !1) | (mode as u8 & 1);
    // The final effect call is not gated on the resulting equipped bit.
    if effects && parameter.special_effect() != 0 {
        effect(EquipmentEffect::Execute {
            id: parameter.special_effect(),
            character,
            parameter: parameter.effect_parameter(),
        })?;
    }
    Ok(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EquipmentRequest {
    pub character: u16,
    pub variant: u16,
    pub item: u16,
    pub update_inventory_equipment: bool,
    pub equipment_flags: u8,
    pub display_type: u8,
    /// Argument bits 6..7: zero skips display update, otherwise the display mode is
    /// this value minus one. Party/ordinary-character paths differ downstream.
    pub display_operation: u8,
}

pub fn command_1a(
    command: &Instruction<'_>,
    defaults: &ScriptDefaults,
) -> io::Result<EquipmentRequest> {
    if command.opcode() != 0x1a {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command1A",
        ));
    }
    let reader = Reader::new(command.operands);
    let read = |offset| {
        reader
            .u32(offset)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    };
    let (character, variant, offset) = if command.argument() & 1 != 0 {
        let value = read(0)?;
        (value as u16, ((value >> 16) & 255) as u16, 4)
    } else {
        (defaults.character, defaults.variant, 0)
    };
    let item = read(offset)?;
    Ok(EquipmentRequest {
        character,
        variant,
        item: item as u16,
        update_inventory_equipment: command.argument() & 2 != 0,
        equipment_flags: (item >> 16) as u8,
        display_type: (item >> 24) as u8,
        display_operation: command.argument() >> 6,
    })
}
