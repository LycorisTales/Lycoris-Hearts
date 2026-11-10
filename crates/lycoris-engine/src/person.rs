use crate::interpreter::ScriptSlot;
use std::{collections::BTreeMap, sync::Arc};
pub const PERSON_COUNT: usize = 0x131;
/// DataCenter+0x50 holds 0x200 selection entries (RunScdListScr 3836EC).
pub const SELECTION_CAPACITY: usize = 0x200;
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScheduleAssets {
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    pub selection: BTreeMap<u32, Arc<[u8]>>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    pub lists: BTreeMap<(u16, u16), Arc<[u8]>>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Person {
    pub number: u16,
    pub phase: u16,
    pub list: u16,
    pub previous_list: u16,
    pub list_owner: u16,
    pub priority: u8,
    pub model: u8,
    pub map: u16,
    pub flags: [u8; 4],
    pub reaction: i8,
    pub action_script: i16,
    pub animation_sets: [i16; 3],
    pub includes: [u32; 2],
    pub include_animations: [u16; 2],
    pub percent_bounds: [u16; 2],
    pub reaction_restore_yaw: f32,
    pub reaction_timer: u32,
    pub reaction_motion: u8,
    pub through_state: u8,
    pub through_ticks: u32,
    pub attributes: u8,
    pub actor_ready_tick: u64,
    pub follow: u16,
    pub current_time: u32,
    pub start_time: u32,
    pub end_time: u32,
    pub last_clock: u32,
    pub schedule: Option<ScriptSlot>,
    pub schedule_executing: bool,
    pub revision: u64,
}
impl Person {
    pub fn new(number: u16) -> Self {
        Self {
            number,
            phase: 0,
            list: 0,
            previous_list: 0,
            list_owner: 0,
            priority: 0,
            model: 0,
            map: 0,
            flags: [0; 4],
            reaction: -1,
            action_script: 0,
            animation_sets: [0; 3],
            includes: [0; 2],
            include_animations: [0; 2],
            percent_bounds: [0, 10000],
            reaction_restore_yaw: 0.0,
            reaction_timer: 0,
            reaction_motion: 0,
            through_state: 0,
            through_ticks: 0,
            attributes: 0,
            actor_ready_tick: 0,
            follow: 0,
            current_time: 0,
            start_time: 0,
            end_time: 0,
            last_clock: 0,
            schedule: None,
            schedule_executing: false,
            revision: 0,
        }
    }

    pub fn percent(&self) -> u32 {
        if self.current_time >= self.end_time {
            return 10000;
        }
        let interval = self.end_time.wrapping_sub(self.start_time);
        if interval == 0 {
            return 0;
        }
        let remaining = self.end_time.wrapping_sub(self.current_time);
        let result = 10000i64 - (remaining as u64 * 10000 / interval as u64) as i64;
        (result as i32).clamp(0, 10000) as u32
    }

    pub fn set_percent(&mut self, percent: u32) {
        self.current_time = self.start_time.wrapping_add(
            self.end_time
                .wrapping_sub(self.start_time)
                .wrapping_mul(percent)
                / 10000,
        );
    }

    pub fn set_allow(&mut self, allow: i32, interrupt: i32, through: i32) {
        if allow >= 0 {
            self.flags[0] = (self.flags[0] & !3) | (allow as u8 & 3);
        }
        if interrupt >= 0 {
            self.flags[1] = (self.flags[1] & !8) | ((interrupt as u8 & 1) << 3);
        }
        if through >= 0 {
            self.flags[1] = (self.flags[1] & !16) | ((through as u8 & 1) << 4);
        }
    }
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub person: u16,
    pub slot: Option<usize>,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PersonManager {
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub assets: Option<Arc<ScheduleAssets>>,
    pub people: Vec<Person>,
    pub selection: Vec<Selection>,
    pub map_requests: Vec<(u16, u32)>,
    pub rebuild_stage: u8,
    pub common_slot: Option<usize>,
    pub initialized: bool,
    pub requested_refresh: bool,

    pub cohort: u8,
    /// USA EnablePersonManager(false) 283270 at CGame::TaskEnd removes
    /// submanager 0x11 until the next Step0 (384FAC). Records stay alive and
    /// gpCharaManager+0x54 stays set; only the 0x11 lookups see it absent.
    pub retired: bool,
}
impl Default for PersonManager {
    fn default() -> Self {
        Self {
            assets: None,
            people: (0..PERSON_COUNT).map(|i| Person::new(i as u16)).collect(),
            selection: Vec::new(),
            map_requests: Vec::new(),
            rebuild_stage: 0,
            common_slot: None,
            initialized: false,
            requested_refresh: false,
            cohort: 0,
            retired: false,
        }
    }
}
impl PersonManager {
    pub fn get(&self, number: u16) -> Option<&Person> {
        self.people.get(number as usize)
    }
    pub fn get_mut(&mut self, number: u16) -> Option<&mut Person> {
        self.people.get_mut(number as usize)
    }
    /// The schedule-selection list is DataCenter+0x50, 0x200 entries of
    /// (person, slot). A finished entry is zeroed in place (RunScdListScr
    /// 3835B8/383604..383610), and both writers put a person into the first
    /// entry whose person word is 0 (SetScheduleListNumber 389160..389184,
    /// MakeAllCharaSchedule 3839E8..383A0C), leaving the slot word alone; a
    /// full list drops the person. Here a hole is person 0.
    pub fn push_selection(&mut self, person: u16) {
        if let Some(entry) = self.selection.iter_mut().find(|entry| entry.person == 0) {
            entry.person = person;
        } else if self.selection.len() < SELECTION_CAPACITY {
            self.selection.push(Selection { person, slot: None });
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.map_requests.capacity() * std::mem::size_of::<(u16, u32)>()
            + self.people.capacity() * std::mem::size_of::<Person>()
            + self.selection.capacity() * std::mem::size_of::<Selection>()
            + crate::person_progress::retained_assets_bytes(self)
    }
}

pub(crate) fn run_selection(
    world: &mut crate::world::World,
    assets: &mut dyn crate::world::EventAssets,
    interpreter: &mut crate::interpreter::Interpreter,
) -> std::io::Result<bool> {
    use crate::world::WorldHost;
    if world.persons.assets.is_none() {
        world.persons.assets = assets.person_schedule_assets()?;
    }
    if world.persons.assets.is_none() {
        return Ok(false);
    }

    world.initialize_person_records();
    if world.persons.requested_refresh {
        world.persons.requested_refresh = false;
        world.persons.initialized = true;
        world.persons.rebuild_stage = 2;
        // MakeAllCharaSchedule stage 1 (383780..383884) leaves the
        // DataCenter+0x50 list as it is.
        for number in 1..PERSON_COUNT as u16 {
            let p = world.persons.get_mut(number).unwrap();
            p.previous_list = p.list;

            if let Some(id) = world.actors.find(u32::from(number), 0) {
                world.detach_person_actor_for_refresh(assets, interpreter, id)?;
            }
            crate::person_progress::release_private_schedule(world, assets, interpreter, number)?;
            world.release_person_assets(assets, number, Some(interpreter), false)?;
            if world.persons.get(number).unwrap().flags[2] & 64 != 0 {
                if let Some(record) = world
                    .session_seed
                    .as_mut()
                    .and_then(|s| s.state.people.get_mut(number as u32))
                {
                    record.prefix_mut()[0x7c..0x7e].fill(0);
                }
            }
        }
        for p in &mut world.persons.people {
            p.list = 0;
            p.list_owner = 0;
            p.priority = 0;
            p.schedule = None;
            p.follow = 0;
            p.includes = [0; 2];
            p.include_animations = [0; 2];
            p.flags[2] &= !1;
        }
        for n in 1..PERSON_COUNT {
            world.sync_person_record(n as u16);
        }
        return Ok(true);
    }
    if world
        .map
        .time_transition
        .as_ref()
        .is_some_and(|t| t.sub_state < 6)
    {
        return Ok(world.persons.rebuild_stage != 0);
    }
    match world.persons.rebuild_stage {
        2 => {
            // USA3838FC..38390C: ShuffleLiveFlags, then Revival(0).
            world.shuffle_chara_put_live_flags(assets, interpreter)?;
            world.revive_chara_put_live_flags(assets, interpreter, 0)?;
            let mut host = WorldHost { world, assets };
            interpreter.set_script_number(&mut host, 11, 1000, 0, 0, 0.0)?;
            let slot = interpreter
                .set_script_number(&mut host, 11, 0, 0, 0, 0.0)?
                .slot;
            host.world.persons.common_slot = slot;
            host.world.persons.rebuild_stage = 3;
        }
        3 => {
            if world
                .persons
                .common_slot
                .is_some_and(|i| interpreter.slot(i).is_some_and(|s| s.live()))
            {
                return Ok(true);
            }
            // 3839D0..383A18: persons 1..0x130 each take the first free
            // entry.
            for number in 1..PERSON_COUNT {
                world.persons.push_selection(number as u16);
            }
            world.persons.rebuild_stage = 4;
        }
        4 => {
            // CGame::RunScdListScr 383500..38371C, in entry order. A
            // finished entry becomes a hole in place; the call returns 1
            // while any entry holds a running slot or was just given one.
            let mut waiting = false;
            let mut i = 0;
            while i < world.persons.selection.len() {
                let entry = world.persons.selection[i].clone();
                let index = i;
                i += 1;
                // 383540..383544: an empty entry is skipped.
                if entry.person == 0 {
                    continue;
                }
                if let Some(slot) = entry.slot {
                    // 3835C8..383618: the slot's mode nibble 11 keeps it.
                    if interpreter
                        .slot(slot)
                        .is_some_and(|s| s.live() && s.mode() == 11)
                    {
                        waiting = true;
                        continue;
                    }
                    // 383604..383610: both words zeroed, then the
                    // DeleteOneCharacter check (383620..3836E4).
                    world.persons.selection[index] = Selection {
                        person: 0,
                        slot: None,
                    };
                    world.finish_person_selection(assets, interpreter, entry.person)?;
                    continue;
                }
                // 383558..3835C4: no free slot from 24 returns 1 at once.
                let Some(slot) = interpreter.empty_slot(24) else {
                    waiting = true;
                    break;
                };
                let mut host = WorldHost { world, assets };
                let result = interpreter.install_script_number(
                    &mut host,
                    Some(slot),
                    11,
                    entry.person as u32,
                    entry.person,
                    0,
                    0.0,
                )?;
                if let Some(slot) = result.slot {
                    // 3835A0: +4 = the slot.
                    host.world.persons.selection[index].slot = Some(slot);
                    waiting = true;
                } else {
                    // 3835B0..3835B8: +0 = 0, then the deletion check.
                    host.world.persons.selection[index] = Selection {
                        person: 0,
                        slot: None,
                    };
                    host.world
                        .finish_person_selection(host.assets, interpreter, entry.person)?;
                }
            }
            // Holes at the end are the same as no entries: the first free
            // entry stays where it was.
            while world
                .persons
                .selection
                .last()
                .is_some_and(|entry| entry.person == 0)
            {
                world.persons.selection.pop();
            }
            // MakeAllCharaSchedule 383A38..383A50: a 0 return clears +0x20
            // and moves to stage 5.
            if !waiting {
                world.persons.common_slot = None;
                world.persons.rebuild_stage = 5;
            }
        }
        5 => {
            world.persons.rebuild_stage = 0;
            world.persons.common_slot = None;
        }
        _ => {}
    }
    Ok(world.persons.rebuild_stage != 0)
}

pub(crate) fn next_step(
    world: &mut crate::world::World,
    assets: &mut dyn crate::world::EventAssets,
    interpreter: &mut crate::interpreter::Interpreter,
    number: u16,
) -> std::io::Result<()> {
    use crate::world::WorldHost;
    let p = world.persons.get_mut(number).unwrap();
    p.action_script = 0;
    p.reaction = -1;
    p.flags[0] &= 3;
    p.flags[1] &= !0x1e;
    let Some(mut slot) = p.schedule.take() else {
        return Ok(());
    };
    p.schedule_executing = true;
    let revision = p.revision;
    let result = interpreter.step_animation(&mut WorldHost { world, assets }, &mut slot);
    let mode = world.persons.get(number).unwrap().flags[0] >> 4;
    let active = interpreter.slots().iter().any(|s| {
        s.live() && s.defaults.character == number && s.defaults.variant == 0 && s.mode() == mode
    });
    let p = world.persons.get_mut(number).unwrap();
    if active {
        p.flags[2] |= 2;
    }
    p.schedule_executing = false;
    if p.revision != revision {
        return result.map(|_| ());
    }
    p.start_time = p.end_time;
    p.set_percent(0);
    let boundary = match (&slot.payload, slot.cursor.0) {
        (Some(bytes), Some(offset)) => {
            let bytes = bytes
                .get(offset..offset + 4)
                .ok_or_else(|| std::io::Error::other("schedule boundary truncated"))?;
            let word = u32::from_le_bytes(bytes.try_into().unwrap());
            match lycoris_formats::schedule::marker(offset, word) {
                Some(marker) => Some(marker),
                // A step that failed stops short of its marker; report that
                // failure, not the marker it never reached.
                None => {
                    return Err(match result {
                        Err(error) => error,
                        Ok(_) => std::io::Error::other(
                            "native schedule error 20000: missing time marker",
                        ),
                    });
                }
            }
        }
        _ => None,
    };
    p.end_time = boundary.map_or(u32::MAX, |m| m.ticks);
    if let Some(m) = boundary {
        p.flags[1] = (p.flags[1] & !1) | u8::from(m.restart_flag);
    }
    if p.flags[3] & 8 != 0 {
        p.flags[3] &= !8;
        if p.percent() < 100 {
            p.current_time = p
                .start_time
                .wrapping_add(p.end_time.wrapping_sub(p.start_time) / 100);
        }
    }
    p.schedule = Some(slot);
    crate::person_progress::update_percent_bounds(world, assets, number, 0)?;
    world.sync_person_record(number);
    result.map(|_| ())
}

/// Advance person-owned schedule scripts. Called by the field person manager.
pub fn run(
    world: &mut crate::world::World,
    assets: &mut dyn crate::world::EventAssets,
    interpreter: &mut crate::interpreter::Interpreter,
) -> std::io::Result<()> {
    if run_selection(world, assets, interpreter)? {
        return Ok(());
    }

    if world.time_transition_persons_halted() || interpreter.flags.get(562) {
        return Ok(());
    }
    world.refresh_person_script_ownership(interpreter);
    world.persons.cohort = (world.persons.cohort + 1) & 3;
    for number in 1..PERSON_COUNT as u16 {
        if !act_run_due(&world.persons, number, world.person_current_map()) {
            continue;
        }
        let p = world.persons.get(number).unwrap();
        if p.list == 0 {
            continue;
        }
        // USA ActRun 38B30C..38B31C: +0x332 bit 0 calls
        // CheckScheduleListChange 38B220 before the +0x7C test. Bit 0 is
        // only set with a list (SetScheduleListNumber 389250, Step0
        // 3851A8), so testing the list first cannot differ.
        if p.flags[2] & 1 != 0 {
            let payload = world
                .persons
                .assets
                .as_ref()
                .and_then(|a| a.lists.get(&(number, p.list)))
                .cloned();
            let p = world.persons.get_mut(number).unwrap();
            // 38B254: +0x02 = 0 in the delay slot, whether or not
            // LoadStatusScdListData reports the list loaded (bit 2).
            p.phase = 0;
            // 38B250: not loaded returns; ActRun goes on with this phase.
            if let Some(payload) = payload {
                // 38B264..38B2B0: +0x258 = GetScdListData, +0x25C = 0,
                // +0x260 = the person, +0x250 low nibble 0xF, bit 0
                // cleared, +0x340 = 0 and +0x70 = 0. +0x33C is not written.
                let mut slot = ScriptSlot::empty(crate::interpreter::SLOT_COUNT);
                slot.defaults.status = 15;
                slot.defaults.character = number;
                slot.payload = Some(payload);
                slot.cursor = crate::script::Cursor(Some(lycoris_formats::evd::ENTRY_OFFSET));
                p.schedule = Some(slot);
                p.flags[2] &= !1;
                p.last_clock = 0;
                p.current_time = 0;
            }
        }
        if world.persons.get(number).is_some_and(|p| p.phase < 32) {
            world.check_person_through(number);
        }
        crate::person_progress::run_person(world, assets, interpreter, number)?;
        // USA ActRun 38B2D0 has no CheckMapInOut 389430. Its only callers are
        // SettingMap 274AA4, Command_c1 2DAFBC, AllCheckMapInOut 389340/389384
        // and RestartScheduleList 38A53C/38A550/38A678, so an actor an event
        // script creates off the person's schedule map is never deleted here.
        let reaction_phase = world.persons.get(number).unwrap().phase >= 16;
        world.run_person_actor_entry(assets, interpreter, number)?;
        if reaction_phase {
            world.run_person_reaction(assets, interpreter, number)?;
        }
        world.sync_person_record(number);
    }
    Ok(())
}

pub(crate) fn act_run_due(manager: &PersonManager, number: u16, displayed: u16) -> bool {
    let Some(person) = manager.get(number) else {
        return false;
    };
    let lower = 77 * u16::from(manager.cohort) + 1;
    person.map == displayed || person.flags[3] & 6 != 0 || (number >= lower && number < lower + 77)
}

#[cfg(test)]
#[path = "../tests/unit/person/cohort_tests.rs"]
mod cohort_tests;

#[cfg(test)]
#[path = "../tests/unit/person/startup_tests.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "../tests/unit/person/run_tests.rs"]
mod run_tests;

#[cfg(test)]
#[path = "../tests/unit/person/schedule_change_tests.rs"]
mod schedule_change_tests;
