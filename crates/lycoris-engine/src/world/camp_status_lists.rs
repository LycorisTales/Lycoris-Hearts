//! The camp's Personal Skills and Commands lists.
use super::{World, game_mode::CampSound};
use crate::{actors::ActorId, flags::EventFlags, interpreter::Interpreter, pad, rng::EngineRandom};
use std::io;

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalList {
    pub skills: bool,
    #[serde_as(as = "[_; 40]")]
    pub ids: [u8; 40],
    #[serde_as(as = "[_; 40]")]
    pub ranks: [u8; 40],
    /// Selected skill's max HP, strength, defense, evasion and luck differences.
    /// Recomputed on cursor changes, never by mutating the live equipped skill.
    pub stat_delta: Option<[i32; 5]>,
    pub count: u8,
    pub selected: u8,
    pub top: u8,
    pub page: u8,
    pub clock_bits: u32,
    pub exit_bits: Option<u32>,
    pub move_bits: u32,
    pub detail_bits: Option<u32>,
    pub detail_exit_bits: Option<u32>,
    /// An older detail still playing its exit when a newer one closed (the
    /// Square guard lets one open while another leaves).
    #[serde(default)]
    pub detail_exit_older_bits: Option<u32>,
    /// Which detail window is open, exiting and older-exiting (in that
    /// order), kept through its exit, so its Camp text stays its own.
    #[serde(default)]
    pub detail_serials: [u32; 3],
    /// Where each exiting detail's entry stood when it was deleted (older,
    /// newer): its exit plays on from that pose.
    #[serde(default)]
    detail_exit_entries: [u32; 2],
    pub page_bits: Option<u32>,
    pub scroll: Option<(u8, bool, u32)>,
    pub hand: super::camp_equipment::EquipmentScrollHand,
}
fn bits(flags: &EventFlags, first: u32, count: u32) -> u8 {
    (0..count).fold(0, |value, bit| {
        value | (u8::from(flags.get(first + bit)) << bit)
    })
}
fn save_skill(flags: &mut EventFlags, skill: u8, rank: u8, progress: u8) {
    if !(1..40).contains(&skill) {
        return;
    }
    for (base, count, value) in [(1800, 3, rank), (4000, 8, progress)] {
        let first = base + count * u32::from(skill - 1);
        for bit in 0..count {
            flags.set(first + bit, value & (1 << bit) != 0);
        }
    }
}
impl PersonalList {
    pub fn new(skills: bool, page: u8, flags: &EventFlags) -> Self {
        let mut list = Self {
            skills,
            ids: [0; 40],
            ranks: [0; 40],
            stat_delta: None,
            count: 0,
            selected: 0,
            top: 0,
            page,
            clock_bits: 0,
            exit_bits: None,
            move_bits: 0,
            detail_bits: None,
            detail_exit_bits: None,
            detail_exit_older_bits: None,
            detail_serials: [0; 3],
            detail_exit_entries: [0; 2],
            page_bits: None,
            scroll: None,
            hand: Default::default(),
        };
        let range = if skills {
            1..40
        } else if page == 0 {
            1..9
        } else {
            9..31
        };
        for id in range {
            let rank = if skills {
                bits(flags, 1800 + 3 * (id - 1), 3)
            } else {
                u8::from(flags.get(950 + id))
            };
            if rank != 0 {
                list.ids[usize::from(list.count)] = id as u8;
                list.ranks[usize::from(list.count)] = rank;
                list.count += 1;
            }
        }
        list
    }
    pub fn id(self) -> Option<u8> {
        (self.selected < self.count).then(|| self.ids[usize::from(self.selected)])
    }
    pub fn row(self) -> u8 {
        self.selected - self.top
    }
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    pub fn exit_clock(self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }
    /// Where each exiting detail's entry stood when it was deleted: older,
    /// then newer (`detail_exit_older_bits`, `detail_exit_bits`).
    #[must_use]
    pub fn detail_exit_entries(self) -> [f32; 2] {
        self.detail_exit_entries.map(f32::from_bits)
    }
    /// Closes the open detail: it plays its exit from where its entry stood.
    pub fn close_detail(&mut self) {
        let Some(entry) = self.detail_bits.take() else {
            return;
        };
        self.detail_exit_older_bits = self.detail_exit_bits.take();
        self.detail_exit_bits = Some(0);
        self.detail_exit_entries = [self.detail_exit_entries[1], entry];
        self.detail_serials = [0, self.detail_serials[0], self.detail_serials[1]];
    }
    /// Detail windows this list holds in the window list (open or exiting).
    #[must_use]
    pub fn detail_windows(self) -> usize {
        [
            self.detail_bits,
            self.detail_exit_bits,
            self.detail_exit_older_bits,
        ]
        .iter()
        .flatten()
        .count()
    }
    /// The list's own input gate (its animation must have settled). A
    /// detail is a separate window: its entry or exit does not hold the list,
    /// so a press can close a detail still entering.
    pub fn accepts_input(self) -> bool {
        self.clock() >= 9.0
            && self.exit_bits.is_none()
            && self.scroll.is_none()
            && self.page_bits.is_none()
            && f32::from_bits(self.move_bits) <= 0.0
    }
    pub fn tick(&mut self, delta: f32) {
        self.hand.tick(
            self.count,
            self.selected,
            self.clock() < 9.0 || self.scroll.is_some(),
            self.exit_bits.is_none(),
            delta,
        );
        self.clock_bits = (self.clock() + delta).to_bits();
        self.move_bits = (f32::from_bits(self.move_bits) - delta).max(0.0).to_bits();
        if let Some(clock) = self.exit_clock() {
            self.exit_bits = Some((clock + delta).to_bits());
        }
        for clock in [
            &mut self.detail_bits,
            &mut self.detail_exit_bits,
            &mut self.detail_exit_older_bits,
            &mut self.page_bits,
        ]
        .into_iter()
        .flatten()
        {
            *clock = (f32::from_bits(*clock) + delta).to_bits();
        }
        for exit in [&mut self.detail_exit_bits, &mut self.detail_exit_older_bits] {
            if exit.is_some_and(|clock| f32::from_bits(clock) >= 9.0) {
                *exit = None;
            }
        }
        if self
            .page_bits
            .is_some_and(|clock| f32::from_bits(clock) >= 9.0)
        {
            self.page_bits = None;
        }
        if let Some((top, down, clock)) = self.scroll {
            let clock = f32::from_bits(clock) + delta;
            self.scroll = (clock < 8.0).then_some((top, down, clock.to_bits()));
        }
    }
    pub fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        self.hand.fold_digest(fold);
        fold(u32::from(self.stat_delta.is_some()));
        if let Some(delta) = self.stat_delta {
            delta.into_iter().for_each(|value| fold(value as u32));
        }
        for value in [
            u32::from(self.skills),
            u32::from(self.count),
            u32::from(self.selected),
            u32::from(self.top),
            u32::from(self.page),
            self.clock_bits,
            self.exit_bits.unwrap_or(u32::MAX),
            self.move_bits,
            self.detail_bits.unwrap_or(u32::MAX),
            self.detail_exit_bits.unwrap_or(u32::MAX),
            self.detail_exit_older_bits.unwrap_or(u32::MAX),
            self.page_bits.unwrap_or(u32::MAX),
            self.detail_exit_entries[0],
            self.detail_exit_entries[1],
        ] {
            fold(value);
        }
        fold(u32::from(self.scroll.is_some()));
        if let Some((top, down, clock)) = self.scroll {
            fold(u32::from(top));
            fold(u32::from(down));
            fold(clock);
        }
        for i in 0..usize::from(self.count) {
            fold(u32::from(self.ids[i]));
            fold(u32::from(self.ranks[i]));
        }
    }
}

impl World {
    pub(super) fn open_camp_status_list(
        &mut self,
        interpreter: &mut Interpreter,
        skills: bool,
    ) -> io::Result<()> {
        let Some(mut personal) = self.game_mode.menu.status_personal else {
            return Ok(());
        };
        if !skills
            && !self
                .game_mode
                .menu
                .personal_facts
                .as_ref()
                .is_some_and(|f| f.commands_available)
        {
            self.play_camp_sound(CampSound::Warning);
            return Ok(());
        }
        let mut list = PersonalList::new(skills, personal.command_page, &interpreter.flags);
        if skills && let Some(seed) = self.session_seed.as_mut() {
            let person = seed
                .state
                .people
                .get(u32::from(personal.character))
                .ok_or_else(|| io::Error::other("Personal skill character absent"))?;
            save_skill(
                &mut interpreter.flags,
                person.prefix()[0x58],
                person.prefix()[0x59],
                person.prefix()[0x5a],
            );
            seed.state.flags = interpreter.flags.clone();
        }
        self.refresh_camp_skill_preview(interpreter, &mut list)?;
        personal.open_list(list);
        self.game_mode.menu.status_personal = Some(personal);
        self.play_camp_sound(CampSound::Ok);
        Ok(())
    }
    pub(super) fn equip_camp_skill(
        &mut self,
        interpreter: &mut Interpreter,
        skill: u8,
    ) -> io::Result<()> {
        // Swapping the skill takes any id: an empty list's zeroed row (one
        // cursor point kept) passes 0. Ids outside 1..39 keep rank and
        // progress 0 and still replace the equipped-skill bytes.
        let character = u32::from(
            self.game_mode
                .menu
                .status_personal
                .ok_or_else(|| io::Error::other("Personal skill window absent"))?
                .character,
        );
        // Skill callbacks mutate live battle parameters as well as PersonalData.
        // Publish them together, so a refused selection preserves the old skill,
        // its effects, saved progress, and the shared RNG.
        let mut staged = self.clone();
        let mut random = interpreter.random.clone();
        let state = &mut staged
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?
            .state;
        state.flags = interpreter.flags.clone();
        let person = state
            .people
            .get(character)
            .ok_or_else(|| io::Error::other("Personal skill character absent"))?;
        save_skill(
            &mut state.flags,
            person.prefix()[0x58],
            person.prefix()[0x59],
            person.prefix()[0x5a],
        );
        let (rank, progress) = if (1..40).contains(&skill) {
            (
                bits(&state.flags, 1800 + 3 * u32::from(skill - 1), 3).min(5),
                bits(&state.flags, 4000 + 8 * u32::from(skill - 1), 8).min(160),
            )
        } else {
            (0, 0)
        };
        let in_battle = state.flags.get(220);
        let battle_actor = if in_battle {
            Some(
                staged
                    .battle_action_parameter_character(character, 0)
                    .ok_or_else(|| io::Error::other("Personal skill battle actor absent"))?,
            )
        } else {
            None
        };

        staged.disarm_camp_skill_effect(character, battle_actor, &mut random)?;
        staged
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?
            .state
            .people
            .get_mut(character)
            .ok_or_else(|| io::Error::other("Personal skill character absent"))?
            .prefix_mut()[0x58..0x5b]
            .copy_from_slice(&[skill, rank, progress]);
        // The instance-zero status parameter borrows these same bytes. Mirror
        // the portable cache before any new skill callback observes it.
        staged.battle_mirror_personal_life_lane(character, 0x58, 3)?;
        // Setting the skill's special effect does nothing for skill byte 0 or
        // rank 0; the 0xC000 abort above already ran.
        if skill != 0 && rank != 0 {
            staged.display_camp_skill_effect(character, battle_actor, skill, rank, &mut random)?;
        }
        let seed = staged
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?;
        interpreter.flags = seed.state.flags.clone();
        interpreter.random = random;
        *self = staged;
        Ok(())
    }

    fn disarm_camp_skill_effect(
        &mut self,
        character: u32,
        battle_actor: Option<ActorId>,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        // Swapping and disarming the skill effect remove the first
        // C000/FF000 match, preserving any additional Link/reward effects.
        if let Some(actor) = battle_actor {
            let attached = self
                .battle
                .plugins
                .get(&actor)
                .is_some_and(|plugin| plugin.attached);
            let output =
                self.battle_abort_special_effect(actor, 0xc000, 0xff000, None, attached)?;
            self.battle_apply_effect_output_with_random(output, Some(random))?;
        } else {
            let effects = self
                .special_effects
                .as_mut()
                .ok_or_else(|| io::Error::other("Personal skill effects absent"))?;
            effects.disarm_character_skill(
                &mut self
                    .session_seed
                    .as_mut()
                    .ok_or_else(|| io::Error::other("Personal skill seed absent"))?
                    .state,
                character,
            )?;
        }
        Ok(())
    }

    fn display_camp_skill_effect(
        &mut self,
        character: u32,
        battle_actor: Option<ActorId>,
        skill: u8,
        rank: u8,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if let Some(actor) = battle_actor {
            let tables = self.battle_effect_tables()?;
            let subject = super::battle_effects::effect_subject(
                &self.battle.characters,
                &self.battle.parameters,
                &self.battle.progression,
                actor,
            )?;
            let output = self.battle.effects.execute_skill(
                &subject,
                skill,
                rank,
                &tables.skill_effects,
                self.battle_effect_frame(false),
                random,
            )?;
            self.battle_apply_effect_output_with_random(output, Some(random))?;
        } else {
            self.special_effects
                .as_mut()
                .ok_or_else(|| io::Error::other("Personal skill effects absent"))?
                .execute_character_skill(
                    &mut self
                        .session_seed
                        .as_mut()
                        .ok_or_else(|| io::Error::other("Personal skill seed absent"))?
                        .state,
                    character,
                    skill,
                    rank,
                )?;
        }
        Ok(())
    }

    fn camp_skill_stat_delta(
        &self,
        interpreter: &mut Interpreter,
        skill: u8,
    ) -> io::Result<[i32; 5]> {
        let character = self
            .game_mode
            .menu
            .status_personal
            .ok_or_else(|| io::Error::other("Personal skill window absent"))?
            .character;
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?;
        let bytes = &seed.resources.item_parameters;
        let table =
            lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)?;
        let stats = |state: &crate::game_state::PersistentGameState| -> io::Result<[i32; 5]> {
            let person = state
                .people
                .get(u32::from(character))
                .ok_or_else(|| io::Error::other("Personal skill character absent"))?;
            let value =
                super::party_roster_entry(character, person, &table, None, None, true, false)?.info;
            Ok([
                value.max_hp as i32,
                value.strength as i32,
                value.defense as i32,
                value.evasion as i32,
                value.luck as i32,
            ])
        };
        let before = stats(&seed.state)?;
        // The displayed skill effect uses the flags' 3-bit rank, unclamped.
        let rank = bits(&interpreter.flags, 1800 + 3 * u32::from(skill - 1), 3);
        // The stat delta is after - before with only the old/previewed effects
        // exchanged, then HP is restored. Keep the state callbacks in an
        // isolated copy so browsing cannot clamp live HP or replace skill
        // bytes. The random stream is not restored, though: disarm, display
        // the previewed skill, disarm and display the original skill all run on the
        // live stream, and the special effect draws random numbers in its
        // battle arms. Those draws advance the real stream.
        let after = if interpreter.flags.get(220) {
            let original = seed
                .state
                .people
                .get(u32::from(character))
                .map_or(0, |person| person.prefix()[0x58]);
            let original_rank = if original == 0 || original >= 0x28 {
                0
            } else {
                bits(&interpreter.flags, 1800 + 3 * u32::from(original - 1), 3)
            };
            let random = &mut interpreter.random;
            let mut preview = self.clone();
            let actor = preview
                .battle_action_parameter_character(u32::from(character), 0)
                .ok_or_else(|| io::Error::other("Personal skill battle actor absent"))?;
            preview.disarm_camp_skill_effect(u32::from(character), Some(actor), random)?;
            preview.display_camp_skill_effect(
                u32::from(character),
                Some(actor),
                skill,
                rank,
                random,
            )?;
            let after = stats(
                &preview
                    .session_seed
                    .as_ref()
                    .ok_or_else(|| io::Error::other("Personal skill preview seed absent"))?
                    .state,
            )?;
            preview.disarm_camp_skill_effect(u32::from(character), Some(actor), random)?;
            preview.display_camp_skill_effect(
                u32::from(character),
                Some(actor),
                original,
                original_rank,
                random,
            )?;
            after
        } else {
            let mut state = seed.state.clone();
            state.flags = interpreter.flags.clone();
            state.config.set_world_clock(self.map.world_clock);
            let mut effects = self
                .special_effects
                .clone()
                .ok_or_else(|| io::Error::other("Personal skill effects absent"))?;
            effects.disarm_character_skill(&mut state, u32::from(character))?;
            effects.execute_character_skill(&mut state, u32::from(character), skill, rank)?;
            stats(&state)?
        };
        Ok(std::array::from_fn(|i| after[i] - before[i]))
    }

    fn refresh_camp_skill_preview(
        &mut self,
        interpreter: &mut Interpreter,
        list: &mut PersonalList,
    ) -> io::Result<()> {
        list.stat_delta = None;
        if list.skills
            && let Some(skill) = list.id()
        {
            match self.camp_skill_stat_delta(interpreter, skill) {
                Ok(delta) => list.stat_delta = Some(delta),
                Err(error) => {
                    self.accuracy_limitation(
                        crate::accuracy::UnsupportedBehavior::new("FL02", format!("Camp skill preview: {error}"), self.tick),
                        "discard the isolated skill preview; retain current stats, effects and HP and allow menu navigation",
                    )?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn run_camp_status_list(
        &mut self,
        interpreter: &mut Interpreter,
        pressed: u16,
        directions: u16,
        fresh: u16,
    ) -> io::Result<()> {
        let windows = self.game_mode.menu.camp_detail_windows();
        let Some(mut list) = self.game_mode.menu.status_personal.and_then(|p| p.list) else {
            return Ok(());
        };
        if !list.accepts_input() {
            return Ok(());
        }
        let mut sounds = Vec::new();
        if list.detail_bits.is_some() {
            // In the Commands detail any new press but R3 closes the detail;
            // it plays OK unless only directions or Triangle were pressed
            // (& 0xEF0F).
            if pressed & !pad::R3 != 0 {
                list.close_detail();
                if pressed & 0xef0f != 0 {
                    sounds.push(CampSound::Ok);
                }
            }
        } else {
            // The Skills list (confirm, cancel) and the Commands list (cancel,
            // Square, L1/R1) are else-if chains on the new press that return
            // before their fits guards and L2/R2. The camp scroll pages eight
            // skills or nine commands, and the camp cursor then pages on the
            // repeat word (`directions`) after the press unless it stopped the
            // window or rebuilt the points. A warning confirm keeps the page.
            let bound = list.count >= if list.skills { 8 } else { 9 };
            let slot = list.selected.saturating_sub(list.top);
            // Up at the top point and Down at the bottom point scroll a row
            // before L2/R2.
            let edge = bound
                && (directions & pad::UP != 0 && slot == 0
                    || directions & pad::DOWN != 0 && slot == 7);
            let page = if edge {
                None
            } else {
                crate::message::list_navigation::shoulder_page_bound(bound, pressed, directions)
            };
            let (pushed, kept) = if list.skills && pressed & pad::confirm_button() != 0 {
                // Confirm passes the cursor row's id, which is 0 on an empty
                // list (ids zeroed, one cursor point kept); the swap returns 1
                // for it too.
                let id = list.ids[usize::from(list.selected).min(list.ids.len() - 1)];
                match self.equip_camp_skill(interpreter, id) {
                    Ok(()) => {
                        list.exit_bits = Some(0);
                        sounds.push(CampSound::Ok);
                        (true, false)
                    }
                    Err(error) => {
                        self.accuracy_limitation(
                            crate::accuracy::UnsupportedBehavior::new(
                                "FL02",
                                format!("Camp skill change: {error}"),
                                self.tick,
                            ),
                            "retain the previous skill, effects and progress; leave the skill menu open",
                        )?;
                        sounds.push(CampSound::Warning);
                        (true, true)
                    }
                }
            } else if pressed & pad::cancel_button() != 0 {
                list.exit_bits = Some(0);
                sounds.push(CampSound::Cancel);
                (true, false)
            } else if !list.skills && pressed & pad::SQUARE != 0 {
                // An empty entry returns silently, and so does a window list
                // already holding two detail windows.
                // The detail draws the selected command, so it stops the page.
                if list.id().is_some() && windows < 2 {
                    list.detail_bits = Some(0);
                    list.detail_serials[0] = list
                        .detail_serials
                        .iter()
                        .max()
                        .map_or(0, |serial| serial.wrapping_add(1));
                    sounds.push(CampSound::Ok);
                    (true, false)
                } else {
                    (true, true)
                }
            } else if !list.skills && pressed & (pad::L1 | pad::R1) != 0 {
                let clock = list.clock_bits;
                list = PersonalList::new(false, 1 - list.page, &interpreter.flags);
                list.clock_bits = clock;
                list.page_bits = Some(0);
                sounds.push(CampSound::WinMove);
                (true, false)
            } else {
                (false, true)
            };
            // The cursor-stop navigation is shared with equipment.
            let mut cursor = super::camp_equipment::PersonalEquipment::navigation(
                list.count,
                list.selected,
                list.top,
            );
            let moved = if let Some((next, new_press)) = page {
                // A page takes the frame's directions.
                crate::message::list_navigation::page_survives(bound, pushed, kept)
                    && cursor.page(next, new_press)
            } else if pushed {
                false
            } else if directions & pad::UP != 0 {
                cursor.move_row(false, fresh & pad::UP != 0)
            } else if directions & pad::DOWN != 0 {
                cursor.move_row(true, fresh & pad::DOWN != 0)
            } else {
                false
            };
            if moved {
                if (list.selected, list.top) != (cursor.selected, cursor.top) {
                    list.move_bits = 6f32.to_bits();
                }
                list.selected = cursor.selected;
                list.top = cursor.top;
                list.scroll = cursor.scroll;
                self.refresh_camp_skill_preview(interpreter, &mut list)?;
                sounds.push(CampSound::Cursor);
            }
        }
        let personal = self
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .ok_or_else(|| io::Error::other("Personal list window absent"))?;
        if list.exit_bits.is_some() && personal.rebuild_countdown < 0 {
            personal.rebuild_countdown = 2;
        }
        if !list.skills {
            personal.command_page = list.page;
            personal.command_scroll = list.top;
        }
        personal.list = Some(list);
        for sound in sounds {
            self.play_camp_sound(sound);
        }
        Ok(())
    }
}
