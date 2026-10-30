use super::{
    EventAssets, World, equipment_effects::FieldEffectHost,
    special_effects::SpecialEffectCollection,
};
use crate::equipment::{EquipmentEffect, set_equipped_index};
use crate::game_state::PersistentGameState;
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

/// What the 2082 forms read outside the manager: this build's literals,
/// gpCTMessage's SJIS converter (2B9C30, the session font) and the item
/// table SetEquipedItemByIndex 296900 reads.
pub(super) struct PersonForms<'a> {
    pub(super) build: lycoris_core::GameBuild,
    pub(super) assets: &'a mut dyn EventAssets,
    pub(super) items: std::sync::Arc<[u8]>,
    /// Person 45's +77 model as the last form wrote it. The person record
    /// is the same native byte, so the caller mirrors it after committing.
    pub(super) written: Option<u8>,
}

impl<'a> PersonForms<'a> {
    pub(super) fn new(
        build: lycoris_core::GameBuild,
        assets: &'a mut dyn EventAssets,
        items: std::sync::Arc<[u8]>,
    ) -> Self {
        Self {
            build,
            assets,
            items,
            written: None,
        }
    }
}

/// ConvetStringFromSJIS 2B9C30 into the zeroed 0x20-byte name (2E40C8..2E4104).
pub(super) fn encode_form_name(assets: &mut dyn EventAssets, name: &[u16]) -> io::Result<[u8; 32]> {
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
    Ok(encoded)
}

/// USA2E4020 (value 1) / 2E4200 (value 2) of the field
/// ExecuteSpecialEffect_Main: literal person45's +77 model and name, then
/// SetEquipedItemByIndex 296900 on the form's item with IsJoinParty's 0x100
/// bit. Its Abort/Execute re-enter `manager` before the row's empty tail.
pub(super) fn execute_person_form(
    state: &mut PersistentGameState,
    mut manager: Option<&mut SpecialEffectCollection>,
    value: u32,
    host: &mut FieldEffectHost<'_>,
) -> io::Result<()> {
    let forms = host.forms.as_mut().ok_or_else(|| {
        io::Error::other("2082 person form was reached without the session's text owner")
    })?;
    let Some((model, item, name)) = person_form(forms.build, value) else {
        return Ok(());
    };
    // 2E409C: no life record for 45 skips the whole row.
    if state.people.get(45).is_none() {
        return Ok(());
    }
    let encoded = encode_form_name(&mut *forms.assets, name)?;
    let items = forms.items.clone();
    forms.written = Some(model);
    let in_party = state.config.party().contains(&45);
    let person = state.people.get_mut(45).unwrap();
    person.set_armor_model(model);
    person.prefix_mut()[0x2c..0x4c].copy_from_slice(&encoded);
    let mut effects = Vec::new();
    if let Some(index) = person
        .inventory
        .search(item, 0)
        .map(|(index, _)| index as u32)
    {
        let table = lycoris_formats::item_parameters::ItemParameters::parse(&items, 1024)?;
        set_equipped_index(
            Some(&mut person.inventory),
            &table,
            45,
            index,
            1 | if in_party { 0x100 } else { 0 },
            manager.is_some(),
            |effect| {
                effects.push(effect);
                Ok(())
            },
        )?;
    }
    for effect in effects {
        let manager = manager
            .as_deref_mut()
            .ok_or_else(|| io::Error::other("P24 form effect owner absent"))?;
        match effect {
            EquipmentEffect::Abort {
                id,
                character,
                parameter,
            } => manager.abort_equipment_effect(state, character, u32::from(id), parameter)?,
            EquipmentEffect::Execute {
                id,
                character,
                parameter,
            } => manager.execute_equipment_effect(
                state,
                character,
                u32::from(id),
                parameter,
                host,
            )?,
        }
    }
    Ok(())
}

impl World {
    /// The person record mirrors the +77 model a 2082 form last wrote.
    pub(super) fn publish_person_form(&mut self, written: Option<u8>) {
        if let Some(model) = written
            && let Some(person) = self.persons.get_mut(45)
        {
            person.model = model;
        }
    }

    /// Field effect host with the global Random and this session's forms.
    pub(super) fn field_effect_host<'a>(
        &self,
        assets: &'a mut dyn EventAssets,
        random: Option<&'a mut crate::rng::EngineRandom>,
    ) -> FieldEffectHost<'a> {
        let forms = match self.session_seed.as_ref() {
            Some(seed) => Some(PersonForms::new(
                self.build,
                assets,
                seed.resources.item_parameters.clone(),
            )),
            None => None,
        };
        FieldEffectHost::new(random, forms)
    }

    /// USA2E5720..2E5A94: the controller always targets literal45, regardless
    /// of its owner. Same-model Runs leave both name and inventory untouched.
    pub(super) fn run_person_form_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        random: &mut crate::rng::EngineRandom,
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
        self.apply_person_form_effect(assets, 45, value, Some(random))
    }

    pub(super) fn apply_person_form_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        _executor: u32,
        value: u32,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        // USA2E4020/2E4200 always use literal45, without DEBUG's executor diagnostic.
        if person_form(self.build, value).is_none() || self.session_seed.is_none() {
            return Ok(());
        }
        self.require_field_effect_context()?;
        self.require_camp_use_write_access(None, "personal form equipment replacement")?;
        let mut state = self.session_seed.as_ref().unwrap().state.clone();
        state.config.set_world_clock(self.map.world_clock);
        let mut manager = self.special_effects.clone();
        let mut host = self.field_effect_host(assets, random);
        execute_person_form(&mut state, manager.as_mut(), value, &mut host)?;
        let written = host.written_form();
        // Commit the shared personal model/name/inventory and effects together.
        // Native Run writes personal data; it does not directly reload actors.
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = manager;
        self.publish_person_form(written);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/person_form/tests.rs"]
mod tests;
