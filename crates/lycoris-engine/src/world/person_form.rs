use super::{EventAssets, World};
use crate::equipment::{EquipmentEffect, set_equipped_index};
use std::io;

// The step0_00 Shift-JIS literals CSEElement_ForConeria writes into person
// 45's name, as little-endian byte pairs. USA 372FE0/372FC8 (debug
// 3A4170/3A4158 holds the same bytes) are fullwidth Cornelia/Rachel; Japan
// 372D50/372D48 are コーネリア and ナミ, the second form's Japanese name.
const USA_CORNELIA: &[u16] = &[
    0x6282, 0x8f82, 0x9282, 0x8e82, 0x8582, 0x8c82, 0x8982, 0x8182,
];
const USA_RACHEL: &[u16] = &[0x7182, 0x8182, 0x8382, 0x8882, 0x8582, 0x8c82];
const JAPAN_CORNELIA: &[u16] = &[0x5283, 0x5b81, 0x6c83, 0x8a83, 0x4183];
const JAPAN_NAMI: &[u16] = &[0x6983, 0x7e83];

/// Form `value`'s armor model, its item and the name this build writes.
pub(super) fn person_form(
    build: lycoris_core::GameBuild,
    value: u32,
) -> Option<(u8, u32, &'static [u16])> {
    let japan = build == lycoris_core::GameBuild::Japan;
    match value {
        1 => Some((1, 383, if japan { JAPAN_CORNELIA } else { USA_CORNELIA })),
        2 => Some((3, 547, if japan { JAPAN_NAMI } else { USA_RACHEL })),
        _ => None,
    }
}

impl World {
    /// USA2E5720..2E5A94: the controller always targets literal45, regardless
    /// of its owner. Same-model Runs leave both name and inventory untouched.
    pub(super) fn run_person_form_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        if !seed.state.config.party().contains(&45) {
            return Ok(());
        }
        let Some(person) = seed.state.people.get(45) else {
            return Ok(());
        };
        let day =
            (0x13c680..0x3b5380).contains(&((self.map.world_clock.current() as u32) % 0x4f1a00));
        let (model, value) = if day { (1, 1) } else { (3, 2) };
        if person.armor_model() == model {
            return Ok(());
        }
        self.apply_person_form_effect(assets, 45, value)
    }

    pub(super) fn apply_person_form_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        _executor: u32,
        value: u32,
    ) -> io::Result<()> {
        // USA2E4020/2E4200 always use literal45, without DEBUG's executor diagnostic.
        let Some((model, item, name)) = person_form(self.build, value) else {
            return Ok(());
        };
        if self.session_seed.is_none() {
            return Ok(());
        }
        self.require_field_effect_context()?;
        self.require_camp_use_write_access(None, "personal form equipment replacement")?;
        let metrics = assets.glyph_metrics()?;
        let mut encoded = [0u8; 32];
        for (target, code) in encoded.chunks_exact_mut(2).zip(name) {
            // The native converter emits record1 when neither SJIS table
            // contains the requested character.
            let word = metrics
                .font()
                .and_then(|font| font.glyph_for_shift_jis(*code))
                .unwrap_or(1);
            target.copy_from_slice(&word.to_le_bytes());
        }
        let mut effects = Vec::new();
        let seed = self.session_seed.as_ref().unwrap();
        let mut state = seed.state.clone();
        state.config.set_world_clock(self.map.world_clock);
        let mut manager = self.special_effects.clone();
        let in_party = state.config.party().contains(&45);
        let person = state.people.get_mut(45).unwrap();
        person.set_armor_model(model);
        person.prefix_mut()[0x2c..0x4c].copy_from_slice(&encoded);
        if let Some(index) = person
            .inventory
            .search(item, 0)
            .map(|(index, _)| index as u32)
        {
            let table = lycoris_formats::item_parameters::ItemParameters::parse(
                &seed.resources.item_parameters,
                1024,
            )?;
            set_equipped_index(
                Some(&mut person.inventory),
                &table,
                45,
                index,
                1 | if in_party { 0x100 } else { 0 },
                self.special_effects.is_some(),
                |effect| {
                    effects.push(effect);
                    Ok(())
                },
            )?;
        }
        for effect in effects {
            let manager = manager
                .as_mut()
                .ok_or_else(|| io::Error::other("P24 form effect owner absent"))?;
            match effect {
                EquipmentEffect::Abort {
                    id,
                    character,
                    parameter,
                } => manager.abort_equipment_effect(
                    &mut state,
                    character,
                    u32::from(id),
                    parameter,
                )?,
                EquipmentEffect::Execute {
                    id,
                    character,
                    parameter,
                } => manager.execute_equipment_effect(
                    &mut state,
                    character,
                    u32::from(id),
                    parameter,
                )?,
            }
        }
        // Commit the shared personal model/name/inventory and effects together.
        // Native Run writes personal data; it does not directly reload actors.
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = manager;
        if let Some(person) = self.persons.get_mut(45) {
            person.model = model;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/person_form/tests.rs"]
mod tests;
