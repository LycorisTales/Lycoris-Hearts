//! Personal Skills and Commands, USA camp overlay 3FA1A0..3FBF08.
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
    /// Square guard 3FB73C lets one open while another leaves).
    #[serde(default)]
    pub detail_exit_older_bits: Option<u32>,
    /// Which detail window is open, exiting and older-exiting (in that
    /// order), kept through its exit, so its Camp text stays its own.
    #[serde(default)]
    pub detail_serials: [u32; 3],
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
    /// The list's own OnPush gate (CheckAnimMoving, 3FB508..3FB548). A detail
    /// playing its exit is a separate window and does not hold the list.
    pub fn accepts_input(self) -> bool {
        self.clock() >= 9.0
            && self.exit_bits.is_none()
            && self.scroll.is_none()
            && self.page_bits.is_none()
            && self
                .detail_bits
                .is_none_or(|clock| f32::from_bits(clock) >= 9.0)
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
        // SwapSkillData USA3FA1A0 takes any id: an empty list's zero row
        // (memset 401EB4, one kept point 3FA988) passes 0. Ids outside 1..39
        // keep rank and progress 0 (3FA350, 3FA3D0) and still replace +0x58.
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
        // Instance-zero StatusParameter borrows these same bytes on console.
        // Mirror the portable cache before any new skill callback observes it.
        staged.battle_mirror_personal_life_lane(character, 0x58, 3)?;
        // SetSkillSpecialEffect 2DF980: nothing runs for skill byte 0 or
        // rank 0 (2DFA2C..2DFA3C); the 0xC000 abort above already ran.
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
        // SwapSkillData3FA330 and DisarmSkillSpEffect319B20 remove the first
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
        // DisplaySkillSpEffect 319BD8..319C1C: the flags' 3-bit rank, unclamped.
        let rank = bits(&interpreter.flags, 1800 + 3 * u32::from(skill - 1), 3);
        // USA319C80 computes after-before with only the old/candidate effects
        // exchanged, then restores HP. Keep the state callbacks in an
        // isolated copy so browsing cannot clamp live HP or replace skill
        // bytes. Retail cannot restore Random(), though: Disarm (319E70),
        // Display(candidate) (319E84), Disarm (319FF8) and Display(original
        // person+0x58, rank from its flags) (31A024) all run on the live
        // stream, and ExecuteSpecialEffect_Main draws Random 1239F0 in its
        // battle arms (2E0AB8, 2E26E8). Those draws advance the real stream.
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
            // CCampOrderListWindow::OnPush USA3FB908: any new press but R3
            // closes the detail; it plays OK unless only directions or
            // Triangle were pressed (& 0xEF0F, 3FB954).
            if pressed & !pad::R3 != 0 {
                list.detail_bits = None;
                list.detail_exit_older_bits = list.detail_exit_bits.take();
                list.detail_exit_bits = Some(0);
                list.detail_serials = [0, list.detail_serials[0], list.detail_serials[1]];
                if pressed & 0xef0f != 0 {
                    sounds.push(CampSound::Ok);
                }
            }
        } else {
            // CCampSkillListWindow::OnPush USA3FA780 (Cross 3FA7A0, Circle
            // 3FA810) and CCampOrderListWindow::OnPush 3FB4E0 (Circle 3FB634,
            // Square 3FB6A8, L1/R1 3FB7E8) are else-if chains on the new
            // press that return before their fits guards (3FA848, 3FB878)
            // and L2/R2 (3FA858/3FA898, 3FB884/3FB8C8). SetCursorPoints binds
            // the ICampScroll from eight skills (3FAA1C) or nine commands
            // (3FBB7C), and CCampCursor::Run 31F1A0/31F238 then pages on the
            // repeat word (`directions`) after OnPush unless it stopped the
            // window or rebuilt the points. A warning Cross keeps the page.
            let bound = list.count >= if list.skills { 8 } else { 9 };
            let slot = list.selected.saturating_sub(list.top);
            // 31F050/31F0F8: Up at the top point and Down at the bottom point
            // scroll a row before L2/R2.
            let edge = bound
                && (directions & pad::UP != 0 && slot == 0
                    || directions & pad::DOWN != 0 && slot == 7);
            let page = if edge {
                None
            } else {
                crate::message::list_navigation::shoulder_page_bound(bound, pressed, directions)
            };
            let (pushed, kept) = if list.skills && pressed & pad::CROSS != 0 {
                // OnPush 3FA7A0..3FA7B8 passes the cursor row's id, which is
                // 0 on an empty list (ids memset at 401EB4, one point kept by
                // SetCursorPoints 3FA988); SwapSkillData returns 1 for it too.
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
            } else if pressed & pad::CIRCLE != 0 {
                list.exit_bits = Some(0);
                sounds.push(CampSound::Cancel);
                (true, false)
            } else if !list.skills && pressed & pad::SQUARE != 0 {
                // An empty entry returns silently (3FB6F0), and so does a
                // window list already holding two detail windows (3FB73C).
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
            // The native cursor-stop navigation is shared with equipment.
            let mut cursor = super::camp_equipment::PersonalEquipment::navigation(
                list.count,
                list.selected,
                list.top,
            );
            let moved = if let Some((next, new_press)) = page {
                // A page takes the Run's directions (31EF78, 31F1C8).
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
