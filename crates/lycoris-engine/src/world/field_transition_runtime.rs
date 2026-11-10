//! USA walked-exit consumer. Contact comes from the completed floor query.
use super::{EventAssets, PendingScriptStart, World, map_change};
use crate::{
    actors::ActorId,
    background::BackgroundLoad,
    commands::request::RequestOrigin,
    field_transition::{ExitAction, ExitCondition, ExitContact, select_exit},
};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldTransition {
    pub state: u8,
    pub staged_map: Option<u32>,
    pub fade_seen_held: bool,

    pub attach_data_held: bool,
}

/// USA equipment manager +330/+33A: five character identities, each owning
/// two independent counted model and linked-animation references.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PartyWeaponPreload {
    pub character: u16,
    pub weapons: [u16; 2],
}

impl World {
    pub(crate) fn resume_field_step3_after_attachment(&mut self) {
        self.field_transition = Some(FieldTransition {
            state: 4,
            staged_map: None,
            fade_seen_held: false,
            attach_data_held: false,
        });
    }

    pub fn run_field_transition(
        &mut self,
        assets: &mut dyn EventAssets,
        player: ActorId,
        hero: u32,
        mut condition: impl FnMut(&mut World, &mut dyn EventAssets, ExitCondition) -> io::Result<bool>,
    ) -> io::Result<()> {
        if let Some(transition) = self.field_transition {
            return self.advance_field_transition(assets, player, transition);
        }
        // Everything below is CGame::ChangeMap 3872F0. Its only callers are
        // CharacterControlByJoyPad's kick branch (3881C8) and its tail
        // (388C10, skipped when CheckAround started a talk); this Run's
        // `run_field_control` records whether it reached one. Taken first so
        // a Run without field control never sees a stale request.
        if !std::mem::take(&mut self.application.field_game.change_map) {
            return Ok(());
        }

        if self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(0) || seed.state.flags.get(99))
        {
            return Ok(());
        }

        if self.talk_action_running {
            return Ok(());
        }
        let Some(map) = self.map.displayed else {
            return Ok(());
        };
        let Some(actor) = self.actors.get(player) else {
            return Ok(());
        };
        let variant = actor.packed as u16;
        let contact = ExitContact {
            normal_payload: actor.floor.land_normal,
            collision_attribute: actor.floor.attribute,
            character: actor.number,
            hero,
            request_busy: self.map.transition.is_some(),
        };
        if contact.normal_payload & 0xff0000 == 0 || contact.collision_attribute & 0x10 == 0 {
            return Ok(());
        }
        let records = assets.map_exit_records(map)?;
        let Some(selected) =
            select_exit(&records, contact, |check| condition(self, assets, check))?
        else {
            return Ok(());
        };
        let staged_map = selected.stage.map(|stage| u32::from(stage.map));
        if let Some(stage) = selected.stage {
            self.background_load(
                assets,
                self.field_origin(),
                BackgroundLoad {
                    slot: 1,
                    map: u32::from(stage.map),
                    option: stage.preload_only,
                },
            )?;
            // USA writes current map, not destination, into cfg+84A here.
            self.entry_context.set_map(map as u16);
            self.entry_context.set_stand(u32::from(stage.entrance));
        }
        match selected.action {
            ExitAction::PreloadOnly => {}
            ExitAction::RunMapScript(script) => {
                self.pending_script_starts.push(PendingScriptStart {
                    mode: 3,
                    script: u32::from(script),
                    character: contact.character as u16,
                    variant,
                });
            }
            ExitAction::RequestTravel => {
                if self.field_active {
                    self.prepare_walked_exit(assets, player, selected.exit_id)?;
                }
                self.field_transition_flags.push((99, true));
                self.field_transition = Some(FieldTransition {
                    state: 1,
                    staged_map,
                    fade_seen_held: false,
                    attach_data_held: false,
                });
            }
        }
        Ok(())
    }

    /// USA387508..387604: use exit+250 stand yaw, fall back to exit,
    /// smooth rotate by yaw+PI, and request EzLasting3 unless pending motion2.
    fn prepare_walked_exit(
        &mut self,
        assets: &mut dyn EventAssets,
        player: ActorId,
        exit: u8,
    ) -> io::Result<()> {
        let map = self
            .map
            .displayed
            .ok_or_else(|| io::Error::other("walked exit has no map"))?;
        let first = assets.map_stand_position(map, u32::from(exit) + 250)?;
        let pose = match first {
            Some(pose) if !pose.empty => Some(pose),
            _ => assets.map_stand_position(map, u32::from(exit))?,
        };
        if let Some(pose) = pose.filter(|pose| !pose.empty) {
            let yaw = pose.rotation[1] + f32::from_bits(0x4049_0fdb);
            if let Some(actor) = self.actors.get_mut(player) {
                actor
                    .rotate
                    .set_chara_posture_smooth(crate::placement::Posture {
                        pitch: 0.0,
                        yaw,
                        roll: 0.0,
                    });
            }
        } else {
            self.note_once(
                "session.field.exit_stand_unresolved",
                format!(
                    "map {map} exit {exit} answered no authored facing stand at exit+250 or exit"
                ),
                None,
            );
        }
        let hero = self
            .actors
            .find(u32::from(self.policy.current_character), 0);
        if let Some(hero) = hero {
            // Native checks the pending immediate/lasting motion byte, not
            // the running clip. Field lasting is the owned pending path.
            let motion2 = self.actors.get(hero).is_some_and(|actor| {
                actor
                    .animation
                    .field_lasting
                    .is_some_and(|state| state.resolution.motion == 2)
            });
            if !motion2 {
                self.ez_animation_unbilled(
                    assets,
                    hero,
                    crate::complement::EzRequest {
                        request: 3,
                        flags: 6,
                        pending_blend: Some(0.0),
                        play_speed: 1.0,
                    },
                )?;
            }
        }
        Ok(())
    }

    /// USA296490: five party slots, up to two equipped kind1 weapons each.
    /// Native sorts the two modeling entities before submitting selector1 loads.
    pub(super) fn preload_field_party_weapons(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        let mut wanted = [PartyWeaponPreload::default(); 5];
        for (slot, character) in seed
            .state
            .config
            .party()
            .iter()
            .take(5)
            .copied()
            .enumerate()
        {
            wanted[slot].character = character;
            if character == 0 {
                continue;
            }
            let Some(person) = seed.state.people.get(u32::from(character)) else {
                // USA29659C skips the weapon walk when the personal record
                // is absent. An unchanged character retains its old slots.
                if self.field_party_weapon_preloads[slot].character == character {
                    wanted[slot].weapons = self.field_party_weapon_preloads[slot].weapons;
                }
                continue;
            };
            let mut weapons = Vec::with_capacity(2);
            for item in person.inventory.entries() {
                if item.0[3] & 1 == 0 {
                    continue;
                }
                let record = table.record(u32::from(item.item()))?;
                if record.kind() != 1 || record.modeling_value() == 0 {
                    continue;
                }
                weapons.push(record.modeling_value());
                if weapons.len() == 2 {
                    break;
                }
            }
            weapons.sort_unstable_by(|a, b| b.cmp(a));
            for (index, weapon) in weapons.into_iter().enumerate() {
                wanted[slot].weapons[index] = weapon;
            }
        }
        self.replace_field_party_weapon_preloads(assets, wanted)
    }

    pub(super) fn clear_field_party_weapon_slot(&mut self, slot: usize) {
        use crate::model_resources::Key;
        for character in self.field_party_weapon_preloads[slot].weapons {
            if character != 0 {
                self.model_resources.release_model(
                    Key {
                        character,
                        selector: 1,
                    },
                    1,
                );
                self.model_resources.release_animation(
                    Key {
                        character,
                        selector: 0x1801,
                    },
                    1,
                );
            }
        }
        self.field_party_weapon_preloads[slot] = PartyWeaponPreload::default();
    }

    fn replace_field_party_weapon_preloads(
        &mut self,
        assets: &mut dyn EventAssets,
        wanted: [PartyWeaponPreload; 5],
    ) -> io::Result<()> {
        use crate::model_resources::{Key, SourceLocator};
        for (slot, next) in wanted.into_iter().enumerate() {
            if self.field_party_weapon_preloads[slot].character != next.character {
                self.clear_field_party_weapon_slot(slot);
                self.field_party_weapon_preloads[slot].character = next.character;
            }
            for (index, character) in next.weapons.into_iter().enumerate() {
                let old = self.field_party_weapon_preloads[slot].weapons[index];
                if old == character {
                    continue;
                }
                if old != 0 {
                    self.model_resources.release_model(
                        Key {
                            character: old,
                            selector: 1,
                        },
                        1,
                    );
                    self.model_resources.release_animation(
                        Key {
                            character: old,
                            selector: 0x1801,
                        },
                        1,
                    );
                }
                if character != 0 {
                    // USA296718 ignores the native admission result, then
                    // stores the selector. Preserve that refusal behavior.
                    self.model_resources.load_model(
                        Key {
                            character,
                            selector: 1,
                        },
                        0,
                        1,
                        &mut SourceLocator {
                            assets,
                            packing: &self.packing_files,
                        },
                    )?;
                }
                self.field_party_weapon_preloads[slot].weapons[index] = character;
            }
        }
        Ok(())
    }

    pub(super) fn field_origin(&self) -> RequestOrigin {
        RequestOrigin {
            tick: self.tick(),
            slot: 0,
            mode: 3,
            script: 0,
        }
    }

    /// Step2's busy bit0 arm enters Step3, not the time/schedule Step4.
    fn advance_field_transition(
        &mut self,
        assets: &mut dyn EventAssets,
        _player: ActorId,
        mut transition: FieldTransition,
    ) -> io::Result<()> {
        match transition.state {
            1 => {
                // USA384648: every state1 Run enables DataCenter fast.
                self.model_resources.set_fast(true);
                // USA384658 consumes Step2's pending map-request bit before
                // either waiting on the fade or trying ChangeMap.
                self.application.flags_174 &= !1;
                // USA 384664..3846C0 records a held existing fade once, then
                // permits it; an active fade must first reach its endpoint.
                let working = self.fade.get(0).map_or(0, |fade| fade.working()) & 3;
                if working == 3 && !transition.fade_seen_held {
                    transition.fade_seen_held = true;
                } else if working == 0 || transition.fade_seen_held {
                    transition.fade_seen_held = false;
                    transition.state = match map_change::change_map(self, 1, 0x7f) {
                        map_change::ChangeMapResult::Started => {
                            // USA384728: a successful ChangeMap releases the
                            // scene camera hold; a refused request does not.
                            self.clock_environment.camera_halted = false;
                            transition.attach_data_held = true;
                            2
                        }
                        // Native 3846F8 handles every refused start by exiting.
                        _ => 5,
                    };
                }
            }
            2 => {
                if self.map.transition.is_none_or(|map| map.state >= 6) {
                    self.hero_loading(assets)?;
                    for slot in 0..5 {
                        self.clear_field_party_weapon_slot(slot);
                    }
                    transition.state = 3;
                }
            }
            3 => {
                self.hero_loading(assets)?;
                let hero = u32::from(self.policy.current_character);
                if self
                    .actors
                    .iter()
                    .any(|actor| actor.number == hero && actor.data_attached)
                {
                    self.preload_field_party_weapons(assets)?;

                    transition.attach_data_held = false;
                    transition.state = 4;
                }
            }
            4 => {
                // USA3847E0..384818 permits early return only if the authored
                // script has cleared99. A busy map plus99 always holds.
                let flag99 = self
                    .session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(99));
                let low6 = self.background_mode_low6();
                if low6 == 0 || !flag99 {
                    // Step3 registers now; the host reads disc29 before the next Run.
                    self.request_battle_preload_application_task();
                    transition.state = 5;
                }
            }
            5 => {
                self.model_resources.set_fast(false);
                // USA384910 re-enables ordinary field control at Step3's tail.
                self.application.flags_176 |= 8;
                self.field_transition = None;
                return Ok(());
            }
            _ => return Err(io::Error::other("invalid USA Step3 field transition state")),
        }
        self.field_transition = Some(transition);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_transition_runtime/tests.rs"]
mod tests;
