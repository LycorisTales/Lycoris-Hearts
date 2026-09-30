//! Command1A composition over explicit session state and scene services.
use crate::{
    abstraction,
    character_lookup::CharacterIdentity,
    defaults::ScriptDefaults,
    equipment::{
        EquipmentCommandOwner, EquipmentEffect, EquipmentRequest, InventoryEquipmentUpdate,
        execute_resolved, update_personal_equipment,
    },
    equipment_display::{DisplaySelection, DisplayTarget, EquipmentDisplayState},
    equipment_element::{EquipmentModelOwner, EquipmentResourceOwner},
    equipment_list::EquipmentSlots,
    event_values::ScriptValues,
    personal::PersonalStore,
};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub struct SessionEquipment<'a, 'data, T, S> {
    pub available: bool,
    pub effects_available: bool,
    pub identities: &'a [CharacterIdentity],
    pub slots: &'a mut EquipmentSlots<T>,
    pub people: &'a mut PersonalStore,
    pub parameters: &'a ItemParameters<'data>,
    pub fade_duration: f32,
    pub scene: &'a mut S,
    pub common: &'a mut dyn FnMut(u32) -> io::Result<u32>,
    pub party: &'a mut dyn FnMut(u32) -> io::Result<bool>,
    pub effect: &'a mut dyn FnMut(EquipmentEffect) -> io::Result<()>,
    pub zero_item_gate: &'a mut dyn FnMut() -> io::Result<bool>,
}
impl<T: Clone + PartialEq, S: EquipmentModelOwner<T> + EquipmentResourceOwner<T>>
    SessionEquipment<'_, '_, T, S>
{
    /// Suitable for ScriptRuntime::step_with_owners. Runtime latches failures.
    pub fn execute(
        &mut self,
        request: EquipmentRequest,
        defaults: &ScriptDefaults,
        values: &ScriptValues,
        external: impl FnOnce(u32) -> io::Result<(u32, u32)>,
    ) -> io::Result<()> {
        let (character, variant) = abstraction::character(
            u32::from(request.character),
            u32::from(request.variant),
            defaults,
            values,
            &mut self.common,
            external,
        )?;
        let item = abstraction::item(u32::from(request.item), values)?;
        execute_resolved(request, character, variant, item, self)
    }
    fn display(&mut self, target: DisplayTarget, selection: DisplaySelection) -> io::Result<()> {
        EquipmentDisplayState {
            identities: self.identities,
            slots: self.slots,
            people: self.people,
            parameters: self.parameters,
            fade_duration: self.fade_duration,
        }
        .display(target, selection, &mut self.common, self.scene)
    }
}
impl<T: Clone + PartialEq, S: EquipmentModelOwner<T> + EquipmentResourceOwner<T>>
    EquipmentCommandOwner for SessionEquipment<'_, '_, T, S>
{
    fn manager_available(&self) -> bool {
        self.available
    }
    fn is_party(&mut self, character: u32) -> io::Result<bool> {
        (self.party)(character)
    }
    fn update_inventory(&mut self, character: u32, item: u32, flags: u32) -> io::Result<()> {
        update_personal_equipment(
            self.people,
            self.parameters,
            InventoryEquipmentUpdate {
                character,
                item,
                flags,
                effects_available: self.effects_available,
            },
            &mut self.effect,
            &mut self.zero_item_gate,
        )
    }
    fn display_all(&mut self, character: u32, variant: u32, kind: u8, mode: u8) -> io::Result<()> {
        self.display(
            DisplayTarget {
                character,
                variant,
                kind,
                mode,
            },
            DisplaySelection::AllEquipped,
        )
    }
    fn display_item(
        &mut self,
        character: u32,
        variant: u32,
        item: u32,
        kind: u8,
        mode: u8,
    ) -> io::Result<()> {
        self.display(
            DisplayTarget {
                character,
                variant,
                kind,
                mode,
            },
            DisplaySelection::Item(item),
        )
    }
}
