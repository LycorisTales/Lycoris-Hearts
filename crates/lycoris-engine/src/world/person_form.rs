use super::{
    EventAssets, World, equipment_effects::FieldEffectHost,
    special_effects::SpecialEffectCollection,
};
use crate::equipment::{EquipmentEffect, set_equipped_index};
use crate::game_state::PersistentGameState;
use std::io;

// The Shift-JIS literals the Cornelia form effect writes into person 45's
// name, as little-endian byte pairs: fullwidth Cornelia/Rachel on the USA
// disc, コーネリア and ナミ (the second form's Japanese name) on the Japan disc.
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

/// What the 2082 forms read outside the manager: this build's literals, the
/// message system's SJIS converter (the session font) and the item table the
/// equip-by-index step reads.
pub(super) struct PersonForms<'a> {
    pub(super) build: lycoris_core::GameBuild,
    pub(super) assets: &'a mut dyn EventAssets,
    pub(super) items: std::sync::Arc<[u8]>,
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
        }
    }
}

/// The form name as displayed, and the name to preserve in ordinary saves.
pub(super) struct FormName {
    model: u8,
    displayed: [u8; 32],
    original: [u8; 32],
}

pub(super) fn display_form_name(
    assets: &mut dyn EventAssets,
    form: u32,
    default: &[u16],
) -> io::Result<[u8; 32]> {
    match assets.person_form_name(form) {
        Some(name) => Ok(name),
        None => encode_form_name(assets, default),
    }
}

/// Converts SJIS into the zeroed 0x20-byte name.
pub(super) fn encode_form_name(assets: &mut dyn EventAssets, name: &[u16]) -> io::Result<[u8; 32]> {
    let metrics = assets.glyph_metrics()?;
    let mut encoded = [0u8; 32];
    for (target, code) in encoded.chunks_exact_mut(2).zip(name) {
        // The converter emits record 1 when neither SJIS table
        // contains the requested character.
        let word = metrics
            .font()
            .and_then(|font| font.glyph_for_shift_jis(*code))
            .unwrap_or(1);
        target.copy_from_slice(&word.to_le_bytes());
    }
    Ok(encoded)
}

/// The field special effect's person forms (value 1 / value 2): literal person
/// 45's model and name, then equipping the form's item by index with the
/// party-join 0x100 bit. Its Abort/Execute re-enter `manager` before the row's
/// empty tail.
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
    // No life record for 45 skips the whole row.
    if state.people.get(45).is_none() {
        return Ok(());
    }
    let encoded = display_form_name(forms.assets, value, name)?;
    let items = forms.items.clone();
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
    /// Continue can start in either form. Apply its name once without replaying
    /// the transformation, which would also change equipment and consume RNG.
    pub(crate) fn install_person_form_names(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let overrides = [1, 2].map(|form| assets.person_form_name(form));
        if overrides.iter().all(Option::is_none) {
            return Ok(());
        }
        let Some(person) = self
            .session_seed
            .as_mut()
            .and_then(|seed| seed.state.people.get_mut(45))
        else {
            return Ok(());
        };
        let mut names = Vec::new();
        for (form, replacement) in [1, 2].into_iter().zip(overrides) {
            let Some(displayed) = replacement else {
                continue;
            };
            let Some((model, _, default)) = person_form(self.build, form) else {
                continue;
            };
            let original = if person.armor_model() == model {
                let mut original = [0; 32];
                original.copy_from_slice(&person.prefix()[0x2c..0x4c]);
                person.prefix_mut()[0x2c..0x4c].copy_from_slice(&displayed);
                original
            } else {
                encode_form_name(assets, default)?
            };
            names.push(FormName {
                model,
                displayed,
                original,
            });
        }
        self.form_names = names.into();
        Ok(())
    }

    /// Only undo a substitution we still recognize. Leave later script edits intact.
    pub(super) fn restore_form_name_for_save(&self, state: &mut PersistentGameState) {
        if self.form_names.is_empty() {
            return;
        }
        let Some(person) = state.people.get_mut(45) else {
            return;
        };
        for name in self.form_names.iter() {
            if person.armor_model() == name.model && person.prefix()[0x2c..0x4c] == name.displayed {
                person.prefix_mut()[0x2c..0x4c].copy_from_slice(&name.original);
            }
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

    /// The controller always targets literal person 45, regardless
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
        // Values 1 and 2 always use literal person 45, with no executor diagnostic.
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
        // Commit the shared personal model/name/inventory and effects together.
        // Run writes personal data; it does not directly reload actors.
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = manager;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/person_form/tests.rs"]
mod tests;
