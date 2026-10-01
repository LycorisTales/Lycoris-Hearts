//! Personal Skills and Commands, USA camp overlay 3FA1A0..3FBF08.
use super::{World, game_mode::CampSound};
use crate::{flags::EventFlags, interpreter::Interpreter, pad};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonalList {
    pub skills: bool,
    pub ids: [u8; 40],
    pub ranks: [u8; 40],
    pub count: u8,
    pub selected: u8,
    pub top: u8,
    pub page: u8,
    pub clock_bits: u32,
    pub exit_bits: Option<u32>,
    pub move_bits: u32,
    pub detail_bits: Option<u32>,
    pub detail_exit_bits: Option<u32>,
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
            count: 0,
            selected: 0,
            top: 0,
            page,
            clock_bits: 0,
            exit_bits: None,
            move_bits: 0,
            detail_bits: None,
            detail_exit_bits: None,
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
    pub fn accepts_input(self) -> bool {
        self.clock() >= 9.0
            && self.exit_bits.is_none()
            && self.scroll.is_none()
            && self.page_bits.is_none()
            && self.detail_exit_bits.is_none()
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
            &mut self.page_bits,
        ]
        .into_iter()
        .flatten()
        {
            *clock = (f32::from_bits(*clock) + delta).to_bits();
        }
        if self
            .detail_exit_bits
            .is_some_and(|clock| f32::from_bits(clock) >= 9.0)
        {
            self.detail_exit_bits = None;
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
        let list = PersonalList::new(skills, personal.command_page, &interpreter.flags);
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
        if !(1..40).contains(&skill) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Personal skill ID outside list",
            ));
        }
        let character = u32::from(
            self.game_mode
                .menu
                .status_personal
                .ok_or_else(|| io::Error::other("Personal skill window absent"))?
                .character,
        );
        let mut state = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?
            .state
            .clone();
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
        let mut effects = self
            .special_effects
            .clone()
            .ok_or_else(|| io::Error::other("Personal skill effects absent"))?;
        let old: Vec<_> = effects
            .for_character(character, 0)
            .into_iter()
            .flat_map(|owner| owner.elements.iter())
            .filter(|e| e.id & 0xf000 == 0xc000)
            .map(|e| e.id)
            .collect();
        for id in old {
            effects.abort_field_id(&mut state, character, id)?;
        }
        let rank = bits(&state.flags, 1800 + 3 * u32::from(skill - 1), 3).min(5);
        let progress = bits(&state.flags, 4000 + 8 * u32::from(skill - 1), 8).min(160);
        state
            .people
            .get_mut(character)
            .ok_or_else(|| io::Error::other("Personal skill character absent"))?
            .prefix_mut()[0x58..0x5b]
            .copy_from_slice(&[skill, rank, progress]);
        effects.install_character_skill(&mut state, character)?;
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("Personal skill seed absent"))?;
        interpreter.flags = state.flags.clone();
        seed.state = state;
        self.special_effects = Some(effects);
        Ok(())
    }
    pub(super) fn run_camp_status_list(
        &mut self,
        interpreter: &mut Interpreter,
        pressed: u16,
        directions: u16,
        fresh: u16,
    ) -> io::Result<()> {
        let Some(mut list) = self.game_mode.menu.status_personal.and_then(|p| p.list) else {
            return Ok(());
        };
        if !list.accepts_input() {
            return Ok(());
        }
        let mut sound = None;
        if list.detail_bits.is_some() {
            if pressed & (pad::CIRCLE | pad::SQUARE) != 0 {
                list.detail_bits = None;
                list.detail_exit_bits = Some(0);
                sound = Some(CampSound::Cancel);
            }
        } else if pressed & pad::CIRCLE != 0 {
            list.exit_bits = Some(0);
            sound = Some(CampSound::Cancel);
        } else if list.skills && pressed & pad::CROSS != 0 {
            if let Some(id) = list.id() {
                self.equip_camp_skill(interpreter, id)?;
                list.exit_bits = Some(0);
                sound = Some(CampSound::Ok);
            } else {
                sound = Some(CampSound::Warning);
            }
        } else if !list.skills && pressed & pad::SQUARE != 0 && list.id().is_some() {
            list.detail_bits = Some(0);
            sound = Some(CampSound::Ok);
        } else if !list.skills && pressed & (pad::L1 | pad::R1) != 0 {
            let clock = list.clock_bits;
            list = PersonalList::new(false, 1 - list.page, &interpreter.flags);
            list.clock_bits = clock;
            list.page_bits = Some(0);
            sound = Some(CampSound::WinMove);
        } else {
            // The native cursor-stop navigation is shared with equipment.
            let mut cursor = super::camp_equipment::PersonalEquipment::navigation(
                list.count,
                list.selected,
                list.top,
            );
            let moved = if directions & pad::DOWN != 0 {
                cursor.move_row(true, fresh & pad::DOWN != 0)
            } else if directions & pad::UP != 0 {
                cursor.move_row(false, fresh & pad::UP != 0)
            } else if pressed & pad::R2 != 0 {
                cursor.page(true, true)
            } else if pressed & pad::L2 != 0 {
                cursor.page(false, true)
            } else {
                false
            };
            if moved {
                list.selected = cursor.selected;
                list.top = cursor.top;
                list.scroll = cursor.scroll;
                list.move_bits = 6f32.to_bits();
                sound = Some(CampSound::Cursor);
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
        if let Some(sound) = sound {
            self.play_camp_sound(sound);
        }
        Ok(())
    }
}
