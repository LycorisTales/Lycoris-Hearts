//! Results window (window 3, task 5) adapter for the immutable results inputs.
use super::battle_formation::BattleFormationRuntime;
use super::*;
use crate::{combat::results_presentation::*, interpreter::Interpreter, inventory::ItemInfo};
use lycoris_formats::item_parameters::ItemParameters;
use std::collections::BTreeMap;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
struct ResultsBridge<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    interpreter: &'a mut Interpreter,
}
impl ResultsPresentationHost for ResultsBridge<'_> {
    fn paf(&mut self, member: u16) -> io::Result<Arc<lycoris_formats::paf::Paf>> {
        self.world.battle_revised_paf_member(0x18, member)
    }
    fn optional_paf(&mut self, member: u16) -> io::Result<Option<Arc<lycoris_formats::paf::Paf>>> {
        let archive = self
            .world
            .script_sprites
            .prepared_paf(0x18)
            .ok_or_else(|| invalid("Results PAF slot24 has not been prepared"))?;
        let limits = lycoris_formats::paf::Limits::default();
        if self.wide()
            && let Some(next) = member.checked_add(1)
            && let Some(source) = archive.member(usize::from(next), &limits)?
        {
            return Ok(Some(Arc::new(source)));
        }
        archive
            .member(usize::from(member), &limits)
            .map(|source| source.map(Arc::new))
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        self.world.battle_tactics_paf_offset(member)
    }
    fn wide(&self) -> bool {
        self.world.display_option().widescreen()
    }
    fn execute(&mut self, command: ResultsCommand) -> io::Result<()> {
        match command {
            ResultsCommand::PauseByte(value) => *self.world.stick_as_dpad_mut() = value,
            ResultsCommand::Recover { character, hp_max } => {
                let runtime = &mut BattleFormationRuntime::Full(&mut *self.interpreter);
                self.world.battle_results_recover_character(
                    self.assets,
                    character,
                    hp_max,
                    runtime,
                )?;
            }
            ResultsCommand::Sound(sound) => {
                let id = match sound {
                    ResultsSound::Ok => 1,
                    ResultsSound::Cancel => 2,
                    ResultsSound::Cursor => 0,
                    ResultsSound::Warning => 3,
                    ResultsSound::Count => 16,
                    ResultsSound::Learned | ResultsSound::Level => 18,
                };
                self.world
                    .push_audio_request(audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id,
                        packed: 0,
                        positional: false,
                        in_world: false,
                        spatial: None,
                        params: audio::SeParams {
                            p5: 0,
                            p6: 112,
                            p7: 64,
                            p8: 0,
                        },
                    });
            }
        }
        Ok(())
    }
    fn swap(&mut self, index: u32, incoming: ItemInfo) -> io::Result<Option<ItemInfo>> {
        self.world.battle_results_swap_inventory(index, incoming)
    }
    fn inventory(&mut self) -> io::Result<Vec<crate::combat::reward_results::ResultInventoryRow>> {
        self.world.battle_results_inventory()
    }
    fn character_status(
        &mut self,
        character: u32,
        actor: Option<ActorId>,
    ) -> io::Result<(bool, i32, u8)> {
        let person = self
            .world
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(character))
            .ok_or_else(|| invalid("results status PersonalData absent"))?;
        let bytes = person.prefix();
        let live = actor.is_some_and(|id| {
            self.world
                .battle
                .plugins
                .get(&id)
                .is_some_and(|plugin| match plugin.ids[3] {
                    0x400 | 0x402 => true,
                    0x401 => self.world.battle.character(id).is_some_and(|c| c.hp != 0),
                    _ => false,
                })
        });
        Ok((
            live,
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            bytes[0x54],
        ))
    }
}
impl World {
    fn battle_request_results_sources(&mut self) {
        // Window init registers window texture data (0, 36, 39). Its
        // request rows do not own the battle-loaded PAF/texture slot 24.
        self.battle
            .sources
            .textures
            .insert(RESULTS_ITEM_TEXTURE_SLOT, (0, 0x24, 0xffff, true));
        self.battle
            .sources
            .ready_textures
            .remove(&RESULTS_ITEM_TEXTURE_SLOT);
        self.battle.sources.other_data.extend([2, 4]);
        self.battle.sources.ready = false;
    }
    fn battle_clear_results_sources(&mut self, detach_faces: bool) -> io::Result<()> {
        // Clearing explicitly detaches item icons, then deleting the window data
        // releases the manager's other-data 2/4 rows and parameter kind 5.
        self.script_sprites
            .release_resource(0x60, RESULTS_ITEM_TEXTURE_SLOT as usize)?;
        self.battle
            .sources
            .textures
            .remove(&RESULTS_ITEM_TEXTURE_SLOT);
        self.battle
            .sources
            .ready_textures
            .remove(&RESULTS_ITEM_TEXTURE_SLOT);
        self.battle.sources.other_data.remove(&2);
        self.battle.sources.other_data.remove(&4);
        self.battle.sources.loaded_parameter_kinds.remove(&5);
        if detach_faces {
            // The face icons used the owned (external=false) slot 25 atlas;
            // detaching them clears that slot only after End.
            self.script_sprites
                .release_resource(0x60, RESULTS_FACE_TEXTURE_SLOT as usize)?;
            self.battle
                .sources
                .textures
                .remove(&RESULTS_FACE_TEXTURE_SLOT);
            self.battle
                .sources
                .ready_textures
                .remove(&RESULTS_FACE_TEXTURE_SLOT);
        }
        Ok(())
    }
    fn battle_results_facts(&self, assets: &mut dyn EventAssets) -> io::Result<ResultsWindowFacts> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| invalid("results persistent people absent"))?;
        let hero = u32::from(seed.state.config.current_character());
        // The status window scans exactly the first four configuration
        // flag bytes and uses the first active party entry.
        let party_leader = seed.state.config.party_words()[..4]
            .iter()
            .find(|word| **word & (1 << 16) != 0)
            .map(|word| u32::from(*word as u16));
        let person = seed
            .state
            .people
            .get(hero)
            .ok_or_else(|| invalid("results hero absent"))?;
        let tables = self.battle_effect_tables()?;
        let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let acq = &self.battle.acquisition;
        let mut characters = Vec::new();
        if let Some(runtime) = &self.battle.runtime {
            for number in seed
                .state
                .config
                .party()
                .into_iter()
                .take(4)
                .filter(|number| *number != 0)
            {
                for order in
                    runtime.setup().orders().iter().filter(|order| {
                        order.flags.team() == 0 && order.character == u32::from(number)
                    })
                {
                    let Some(person) = seed.state.people.get(order.character) else {
                        continue;
                    };
                    let bytes = person.prefix();
                    let group = (bytes[0x11] >> 1) & 3;
                    let mut thresholds = [0; 100];
                    if group < 3 {
                        for (level, threshold) in thresholds[..99].iter_mut().enumerate() {
                            *threshold = assets
                                .party_experience_threshold(group, level as u8)?
                                .unwrap_or(0)
                        }
                    }
                    let info = party_roster_entry(
                        number,
                        person,
                        &items,
                        Some(thresholds[usize::from(bytes[0x25])]),
                        None,
                        true,
                        true,
                    )?
                    .info;
                    // Character data searches team 0's living characters in
                    // actor-slot order, independently of the matching order record
                    // that created this status row. Only the configured hero has the
                    // subsequent hero-sieve fallback.
                    let actor = self
                        .battle
                        .characters
                        .iter()
                        .filter(|c| {
                            c.team == 0 && c.hp != 0 && c.order.character == order.character
                        })
                        .min_by_key(|c| c.actor.index)
                        .map(|c| c.actor)
                        .or_else(|| {
                            (order.character == hero)
                                .then(|| {
                                    self.battle
                                        .characters
                                        .iter()
                                        .filter(|character| character.controlled_hero)
                                        .min_by_key(|character| character.actor.index)
                                        .map(|character| character.actor)
                                })
                                .flatten()
                        });
                    characters.push(ResultCharacter {
                        character: order.character,
                        actor,
                        name: person.proper_name_words(),
                        // Selector 0 goes to the face icon, which resolves it from the
                        // personal record's appearance byte. The renderer needs that
                        // resolved appearance selector.
                        variant: person.armor_model(),
                        level: bytes[0x25],
                        stats: [
                            info.max_hp as i32,
                            info.strength as i32,
                            info.defense as i32,
                            info.evasion as i32,
                            info.luck as i32,
                        ],
                        hp_cap: i32::from_le_bytes([
                            bytes[0x0c],
                            bytes[0x0d],
                            bytes[0x0e],
                            bytes[0x0f],
                        ]),
                        experience: u32::from_le_bytes([
                            bytes[0x50],
                            bytes[0x51],
                            bytes[0x52],
                            bytes[0x53],
                        ]),
                        hp: info.hp as i32,
                        ailment: bytes[0x54],
                        controlled_hero: order.character == hero,
                        party_leader: party_leader == Some(order.character),
                        next_experience: thresholds,
                        reflection: acq
                            .experience_records
                            .iter()
                            .find(|record| record.character == order.character)
                            .cloned(),
                    });
                }
            }
        }
        let mut leftovers = Vec::new();
        for row in acq.drops.iter().skip(acq.obtained_drop_count) {
            let record = items.record(u32::from(row.item))?;
            let held = person.inventory.one_item_num(&items, u32::from(row.item))?;
            let bit4 = record.bytes()[0x16] & 0x10 != 0;
            let caution_eligible = row.flags & 1 != 0 && if bit4 { held != 99 } else { held == 0 };
            let unavailable = row.flags & 2 != 0 && (!bit4 || held == 99);
            let number = row.item.to_le_bytes();
            leftovers.push(ResultDrop {
                item: ItemInfo([number[0], number[1], row.count, 0]),
                unavailable,
                caution_eligible,
            });
        }
        Ok(ResultsWindowFacts {
            money: acq.money,
            experience: acq.experience,
            characters,
            drops: acq.drops.clone(),
            obtained_drop_count: acq.obtained_drop_count,
            leftovers,
            inventory: self.battle_results_inventory()?,
            skill_levels: acq.skill_level_ups.clone(),
            learned_link: acq.learned_link,
            learned_skills: acq.revealed_skills.clone(),
            learned_attacks: acq.learned_attacks.clone(),
            learned_volty: acq.learned_volty.clone(),
            kh2_learning: self.kh2_combo.is_some(),
        })
    }
    fn battle_results_text(
        &self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<BTreeMap<u32, Arc<[u8]>>> {
        let tables = self.battle_effect_tables()?;
        let mut result = BTreeMap::new();
        for key in [5, 6] {
            let text = tables
                .battle_window_text
                .get(&key)
                .ok_or_else(|| invalid(format!("results OtherData2 member {key} absent")))?;
            result.insert(u32::from(key), text.clone());
        }
        if tables.results_skill_names.is_empty() {
            return Err(invalid("results OtherData4 member2 absent"));
        }
        result.insert(SKILL_TEXT, tables.results_skill_names.clone());
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| invalid("results hero source absent"))?;
        let hero = seed.state.config.current_character();
        let style = seed
            .state
            .people
            .get(u32::from(hero))
            .ok_or_else(|| invalid("results hero variant absent"))?
            .prefix()[0x77];
        let mut weapons = self
            .battle
            .acquisition
            .learned_attacks
            .iter()
            .map(|id| id & 15)
            .chain(self.battle.acquisition.learned_volty.iter().copied())
            .collect::<Vec<_>>();
        weapons.sort_unstable();
        weapons.dedup();
        results_technique_text(assets, hero, style, &weapons, &mut result)?;
        Ok(result)
    }
    pub(super) fn battle_results_window_message(&mut self, message: u32) -> io::Result<i32> {
        if message == 1 {
            // Starting the window process accepts task 5 at readiness 3
            // (source-loaded) or 4 (null task). A request/pending/releasing
            // row does not.
            if self.battle.presentation.results.is_some()
                || !matches!(self.application.task_readiness(5), 3 | 4)
            {
                return Ok(self.messages.obi_window_result);
            }
            let resume_time = self.application.flags_176 & 0x20 != 0
                && self.system_parameters.app_flags_177() & 2 == 0;
            self.application.flags_176 &= !0x20;
            let mut manager = ResultsWindowManager::default();
            manager.resume_time = resume_time;
            self.battle.presentation.results = Some(manager);
            self.battle_request_results_sources();
            // Window init requests the face archive. prepare_battle_sources
            // loads it before the next frame.
            self.battle.sources.face_icons_requested = true;
            self.window_list_changed();
            return Ok(self.messages.obi_window_result);
        }
        if message == 2 {
            if let Some(mut manager) = self.battle.presentation.results.take() {
                // Window end calls Clear, but the message then destroys this
                // process and the manager's linked children immediately. No exit
                // or cached texture page survives that destructor.
                self.battle_clear_results_sources(manager.detach_face_icons())?;
                self.battle.sources.face_icons_requested = false;
                // Clear restores the saved pause byte.
                *self.stick_as_dpad_mut() = manager.saved_pause_byte();
                self.application.flags_176 =
                    (self.application.flags_176 & !0x20) | (u8::from(manager.resume_time) << 5);
            }
            self.window_list_changed();
            return Ok(self.messages.obi_window_result);
        }
        if message == 12
            && let Some(mut manager) = self.battle.presentation.results.take()
        {
            // Frame-out clears active child pointers while their exit PAFs
            // remain owned by the window manager.
            let result = manager.frame_out(|member| self.battle_revised_paf_member(0x18, member));
            if result.is_ok() {
                manager.retain_exit_textures(self.battle_prepared_window_textures());
                self.battle_clear_results_sources(false)?;
                // Frame-out calls Clear.
                *self.stick_as_dpad_mut() = manager.saved_pause_byte();
                self.application.flags_176 =
                    (self.application.flags_176 & !0x20) | (u8::from(manager.resume_time) << 5);
            }
            self.battle.presentation.results = Some(manager);
            result?;
            return Ok(self.messages.obi_window_result);
        }
        if matches!(message, 10 | 11) {
            let request = self
                .battle
                .presentation
                .results
                .as_mut()
                .is_some_and(|manager| {
                    manager.request_frame_in();
                    manager.pending_frame
                });
            if request
                && !self
                    .battle
                    .sources
                    .textures
                    .contains_key(&RESULTS_ITEM_TEXTURE_SLOT)
            {
                self.battle_request_results_sources();
            }
        }
        let Some(manager) = self.battle.presentation.results.as_mut() else {
            self.messages.obi_window_result = -1;
            self.messages.windows.result = -1;
            return Ok(-1);
        };
        match message {
            3 => manager.shown = true,
            4 => manager.shown = false,
            5 => self.messages.obi_window_result = manager.result,
            8 => manager.stopped = true,
            9 => manager.stopped = false,
            10 | 11 => {}
            13 => {
                self.messages.obi_window_result = i32::from(manager.shown)
                    | (i32::from(manager.stopped) << 1)
                    | (i32::from(manager.pending_frame || manager.framing) << 2)
            }
            _ => {}
        }
        self.messages.windows.result = self.messages.obi_window_result;
        Ok(self.messages.obi_window_result)
    }
    pub(crate) fn run_battle_results_window(
        &mut self,
        assets: &mut dyn EventAssets,
        _pad: crate::pad::Ps2PadState,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(mut manager) = self.battle.presentation.results.take() else {
            return Ok(());
        };
        let result = (|| {
            if manager.stopped {
                return Ok(());
            }
            if manager.result == -2 {
                self.battle_delete_showing_conversation(assets, Some(&mut *interpreter), false)?;
                // The authored ending polls result -2 before sending FrameIn.
                // Loading waits for its files and then stores zero, without
                // creating windows or changing the app's result word.
                if self.battle.sources.face_icons_digest.is_none()
                    || !self.battle.sources.ready_pafs.contains(&0x18)
                    || !self.battle.sources.ready_textures.contains(&0x18)
                    || !self
                        .battle
                        .sources
                        .ready_textures
                        .contains(&RESULTS_ITEM_TEXTURE_SLOT)
                {
                    return Ok(());
                }
                let tables = self.battle_effect_tables()?;
                manager.admit(
                    tables.results_window_native.clone(),
                    self.battle_results_text(assets)?,
                )?;
                manager.admit_ailment_icons(tables.battle_window_native.clone())?;
                manager.finish_loading(self.battle.acquisition.experience as i32)?;
                self.battle.sources.loaded_parameter_kinds.insert(5);
                // The face icons have kept the prepared pictures; the file
                // object is released here rather than at FrameIn.
                self.battle.sources.face_icons_requested = false;
                self.battle.sources.released_data_files.insert(0xb8);
            }
            if manager.pending_frame {
                if !self
                    .battle
                    .sources
                    .ready_textures
                    .contains(&RESULTS_ITEM_TEXTURE_SLOT)
                {
                    return Ok(());
                }
                let tables = self.battle_effect_tables()?;
                let text = self.battle_results_text(assets)?;
                let facts = self.battle_results_facts(assets)?;
                manager.admit(tables.results_window_native.clone(), text)?;
                manager.admit_ailment_icons(tables.battle_window_native.clone())?;
                // Frame-in saves this and writes 1.
                let pause_byte = *self.stick_as_dpad_mut();
                manager.frame_in(
                    facts,
                    pause_byte,
                    sync,
                    &mut ResultsBridge {
                        world: self,
                        assets,
                        interpreter: &mut *interpreter,
                    },
                )?;
            }
            let (pressed, repeat) = self.messages.windows.current_save_load_pad();
            manager.run(
                pressed,
                repeat,
                sync,
                &mut ResultsBridge {
                    world: self,
                    assets,
                    interpreter: &mut *interpreter,
                },
            )
        })();
        self.battle.presentation.results = Some(manager);
        result
    }
    pub(crate) fn battle_results_frames(&self) -> Vec<ResultsMenuFrame> {
        self.battle
            .presentation
            .results
            .as_ref()
            .map_or_else(Vec::new, ResultsWindowManager::frames)
    }
    pub(super) fn battle_results_exit_textures(
        &self,
    ) -> Vec<crate::combat::window_frame::BattleWindowTexture> {
        self.battle
            .presentation
            .results
            .as_ref()
            .map_or_else(Vec::new, |manager| manager.exit_textures().to_vec())
    }
    pub fn battle_results_mode(&self) -> Option<ResultsState> {
        self.battle
            .presentation
            .results
            .as_ref()
            .map(|manager| manager.state)
    }
}

/// The technique names the results page attaches, one per learned weapon. An
/// empty slot (the lookup answers 0, or no record matches) gives the window no
/// technique message and the results screen carries on; the name is left out.
/// An archive that is not loaded yet stays a host error.
fn results_technique_text(
    assets: &mut dyn EventAssets,
    hero: u16,
    style: u8,
    weapons: &[u8],
    result: &mut BTreeMap<u32, Arc<[u8]>>,
) -> io::Result<()> {
    for &weapon in weapons {
        let names = match assets.prepared_camp_technique_names(hero, style, weapon) {
            Ok(names) => names,
            Err(error) if lycoris_formats::camp_technique::is_empty_slot(&error) => continue,
            Err(error) => return Err(error),
        };
        let names = names.ok_or_else(|| {
            invalid(format!(
                "results technique text for hero {hero} style {style} weapon {weapon} unprepared"
            ))
        })?;
        result.insert(TECHNIQUE_TEXT_BASE + u32::from(weapon), names);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_results.rs"]
mod tests;
