//! Person commands from debug r_scrcmd_person.cpp / r_fieldnpc.cpp.
use super::{EventAssets, World};
use crate::{commands::DecodedCommand, interpreter::ScriptValueAccess};
use std::io;
impl World {
    pub(crate) fn initialize_person_records(&mut self) {
        if self.persons.initialized {
            return;
        }
        self.persons.initialized = true;
        let Some(seed) = &mut self.session_seed else {
            return;
        };
        for person in &mut self.persons.people {
            let Some(record) = seed.state.people.get_mut(u32::from(person.number)) else {
                continue;
            };
            let bytes = record.prefix_mut();
            person.list = u16::from_le_bytes([bytes[0x70], bytes[0x71]]);
            person.previous_list = u16::from_le_bytes([bytes[0x72], bytes[0x73]]);
            person.list_owner = u16::from_le_bytes([bytes[0x74], bytes[0x75]]);
            person.priority = bytes[0x76];
            person.model = bytes[0x77];
            person.map = u16::from_le_bytes([bytes[0x78], bytes[0x79]]);
        }
        // Hydrated records are armed as their initial step would; the
        // field-start callers re-arm again on every later initial step.
        self.rearm_person_schedules();
    }

    /// Runs on every field start after the hero loads: each person with a
    /// schedule list has its schedule list number set again (attribute bit 0
    /// set, the two follow words cleared), then its last clock and current
    /// time are zeroed and its state gets 0x40. The zero clock makes the
    /// person's first schedule run restart the list, whose map in/out check
    /// creates its actor on the new map; nothing else does at a field start.
    pub(crate) fn rearm_person_schedules(&mut self) {
        // The same field start re-adds submanager 0x11 first.
        self.persons.retired = false;
        for index in 0..self.persons.people.len() {
            let person = &mut self.persons.people[index];
            if person.list == 0 {
                continue;
            }
            person.flags[2] |= 1;
            person.attributes |= 64;
            person.current_time = 0;
            person.last_clock = 0;
            let number = person.number;
            if let Some(record) = self
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(u32::from(number)))
            {
                record.prefix_mut()[0x68..0x6e].fill(0);
            }
        }
    }

    /// The field task's end disables the person manager, which removes the
    /// person submanager and deletes the character slot of persons 1..=0x130.
    /// Records stay alive; their actor phase is cleared so the next field
    /// start's map in/out check recreates the actor.
    pub(crate) fn release_person_character_slots(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        for number in 1..305u16 {
            if self.persons.get(number).is_none() {
                continue;
            }
            self.delete_person_character_slot(assets, Some(&mut *interpreter), number)?;
            self.sync_person_record(number);
        }
        // Until the next field start, commands 0xC0/0xC3/0xF0 find no person
        // submanager (0x11).
        self.persons.retired = true;
        Ok(())
    }

    /// Releasing a character whose packed word is zero and whose number,
    /// through the global abstraction, is below 0x131 deletes its person's
    /// character slot. Between the field task's end and the next start there
    /// is no person submanager, but the task end has already cleared every
    /// person and none runs, so the slot is already clear there.
    pub(super) fn person_character_released(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: crate::actors::ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        if actor.packed != 0 {
            return Ok(());
        }
        // Only 9900..=9911 are rewritten; anything above keeps its number.
        let number = if actor.number < 9912 {
            self.resolve_inventory_character(actor.number)?
        } else {
            actor.number
        };
        if number >= 0x131 {
            return Ok(());
        }
        self.delete_person_character_slot(assets, interpreter, number as u16)
    }

    /// Deletes a person's character slot.
    fn delete_person_character_slot(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        number: u16,
    ) -> io::Result<()> {
        use crate::commands::actor_semantics::{ActorRef, Call};
        let Some(p) = self.persons.get_mut(number) else {
            return Ok(());
        };
        p.phase = 0;
        p.reaction = 0;
        p.percent_bounds = [0; 2];
        p.through_ticks = 0;
        p.through_state = 0;
        // Releasing the includes deletes each live include and
        // clears its resolved variant byte.
        for index in 0..2 {
            let packed = self.persons.get(number).unwrap().includes[index];
            if packed == 0 {
                continue;
            }
            let (character, variant) = (packed & 0xffff, (packed >> 16) & 255);
            if let Some(id) = self.actors.find(character, variant) {
                self.person_actor_calls_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    vec![Call::DeleteCharacter {
                        actor: ActorRef {
                            index: id.index,
                            number: character,
                            variant,
                        },
                        flags: 0,
                    }],
                )?;
            }
            self.persons.get_mut(number).unwrap().includes[index] = packed & 0xff00_ffff;
        }
        Ok(())
    }
    pub(crate) fn detach_person_actor_for_refresh(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
        id: crate::actors::ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        self.person_actor_calls_with_scripts(
            assets,
            Some(interpreter),
            vec![crate::commands::actor_semantics::Call::DetachData {
                actor: crate::commands::actor_semantics::ActorRef {
                    index: id.index,
                    number: actor.number,
                    variant: actor.packed & 255,
                },
                mode: 2,
            }],
        )
    }

    pub(crate) fn release_person_assets(
        &mut self,
        assets: &mut dyn EventAssets,
        number: u16,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        detach_actor: bool,
    ) -> io::Result<()> {
        use crate::commands::actor_semantics::{ActorRef, Call};
        let Some(person) = self.persons.get(number) else {
            return Ok(());
        };
        let includes = person.includes;
        let mut calls = Vec::new();
        for old in includes {
            if old != 0 {
                if let Some(id) = self.actors.find(old & 0xffff, (old >> 16) & 255) {
                    calls.push(Call::DeleteCharacter {
                        actor: ActorRef {
                            index: id.index,
                            number: old & 0xffff,
                            variant: (old >> 16) & 255,
                        },
                        flags: 0,
                    });
                }
            }
        }
        if let Some(id) = self.actors.find(number as u32, 0).filter(|_| detach_actor) {
            calls.push(Call::DetachData {
                actor: ActorRef {
                    index: id.index,
                    number: number as u32,
                    variant: 0,
                },
                mode: 2,
            });
        }
        self.person_actor_calls_with_scripts(assets, interpreter, calls)
    }
    pub(crate) fn finish_person_selection(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
        number: u16,
    ) -> io::Result<()> {
        let p = self.persons.get(number).unwrap();
        if p.previous_list != 0 && p.list == 0 {
            if let Some(id) = self.actors.find(number as u32, 0) {
                self.person_actor_calls_with_scripts(
                    assets,
                    Some(interpreter),
                    vec![crate::commands::actor_semantics::Call::DeleteCharacter {
                        actor: crate::commands::actor_semantics::ActorRef {
                            index: id.index,
                            number: number as u32,
                            variant: 0,
                        },
                        flags: 1,
                    }],
                )?;
                self.persons.get_mut(number).unwrap().map = 0;
                self.sync_person_record(number);
            }
        }
        Ok(())
    }
    pub(crate) fn sync_person_record(&mut self, number: u16) {
        let Some(p) = self.persons.get(number) else {
            return;
        };
        let Some(record) = self
            .session_seed
            .as_mut()
            .and_then(|s| s.state.people.get_mut(number as u32))
        else {
            return;
        };
        let bytes = record.prefix_mut();
        bytes[0x64..0x68].copy_from_slice(&p.current_time.to_le_bytes());
        for (offset, value) in [
            (0x70, p.list),
            (0x72, p.previous_list),
            (0x74, p.list_owner),
            (0x78, p.map),
        ] {
            bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        bytes[0x76] = p.priority;
        // 0x77 is the armour byte itself: its writers store it there, and
        // the copy taken at hydration never writes it back.
    }
    pub(crate) fn person_command(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: crate::commands::request::RequestOrigin,
        c: &DecodedCommand,
        values: Option<&mut ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        self.person_command_preaccepted(assets, origin, c, values, false, None)
    }
    pub(crate) fn person_command_preaccepted(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: crate::commands::request::RequestOrigin,
        c: &DecodedCommand,
        mut values: Option<&mut ScriptValueAccess<'_>>,
        preaccepted: bool,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        // C0 and C3 do nothing without submanager 0x11 (battle). C1, C4, C6 and
        // C7 test the character manager's person table instead, which is set
        // once and never cleared, so they still run.
        if matches!(c.opcode, 0xc0 | 0xc3) && self.persons.retired {
            self.executed();
            return Ok(());
        }
        self.initialize_person_records();
        let explicit = c.argument & 1 != 0;
        let raw = if explicit {
            c.word(0)?
        } else {
            self.slot_defaults.0 as u32 | ((self.slot_defaults.1 as u32) << 16)
        };
        // Script abstract character numbers with the caller's script data; the
        // person lookup then resolves a surviving 99xx again.
        let (number, variant) =
            self.resolve_script_character_in(values.as_deref(), raw & 0xffff, (raw >> 16) & 255)?;
        let number = self.resolve_inventory_character(number)? as u16;
        let offset = usize::from(explicit);
        if self.persons.get(number).is_none() {
            self.executed();
            return Ok(());
        }
        match c.opcode {
            0xc0 => {
                let word = c.word(offset)?;
                let list = word as u16;
                let priority = (word >> 16) as u8;
                let old = self.persons.get(number).unwrap();
                let transition = self.map.time_transition.is_some();
                if !preaccepted
                    && (priority < old.priority || (transition && priority == old.priority))
                {
                    // Attribute bit 6 is cleared whatever setting the schedule
                    // list returned, a rejection included.
                    self.persons.get_mut(number).unwrap().attributes &= !64;
                    self.executed();
                    return Ok(());
                }
                let previous_owner = old.list_owner;
                // The previous owner takes the first free data-center follow
                // entry of 0x200.
                if transition && previous_owner != 0 && previous_owner != number {
                    self.persons.push_selection(previous_owner);
                }
                if self.persons.assets.is_none() {
                    self.persons.assets = assets.person_schedule_assets()?;
                }
                let available = list == 0
                    || self
                        .persons
                        .assets
                        .as_ref()
                        .is_some_and(|a| a.lists.contains_key(&(number, list)));
                self.release_person_assets(assets, number, interpreter.as_deref_mut(), true)?;
                let p = self.persons.get_mut(number).unwrap();
                p.list = 0;
                p.list_owner = 0;
                p.priority = 0;
                p.schedule = None;
                p.includes = [0; 2];
                p.include_animations = [0; 2];
                p.follow = 0;
                p.flags[2] &= !1;
                if available && list != 0 {
                    p.list = list;
                    p.list_owner = self.slot_defaults.0;
                    p.priority = priority;
                    p.flags[2] |= 1;
                }
                p.revision = p.revision.wrapping_add(1);
                if let Some(record) = self
                    .session_seed
                    .as_mut()
                    .and_then(|s| s.state.people.get_mut(number as u32))
                {
                    record.prefix_mut()[0x68..0x6e].fill(0);
                }
                // A person already on screen gets the new list's action data
                // right after its main data detach (2).
                if available
                    && list != 0
                    && let Some(id) = self.actors.find(u32::from(number), 0)
                {
                    self.person_actor_calls_with_scripts(
                        assets,
                        interpreter,
                        vec![crate::commands::actor_semantics::Call::LoadActionData {
                            actor: crate::commands::actor_semantics::ActorRef {
                                index: id.index,
                                number: u32::from(number),
                                variant: 0,
                            },
                            action: list,
                        }],
                    )?;
                }
                // A failed schedule list load returns -1 before the
                // follow-clear loop.
                if available {
                    for p in &mut self.persons.people {
                        if p.follow == number {
                            p.follow = 0;
                        }
                    }
                }
                // Command 0xC0 clears attribute bit 6 after setting the list.
                self.persons.get_mut(number).unwrap().attributes &= !64;
            }
            0xc1 => {
                let mut map = if c.argument & 2 != 0 {
                    c.word(offset)? & 0xffff
                } else {
                    0
                };
                if c.argument & 6 == 6 {
                    map = values
                        .as_deref_mut()
                        .ok_or_else(|| io::Error::other("person map requires script values"))?
                        .get(map as i32)?;
                }
                if c.argument & 0x80 != 0 {
                    if number != self.policy.current_character {
                        map = 9999;
                    } else if self.map.displayed != Some(map) {
                        self.background_load(
                            assets,
                            origin,
                            crate::background::BackgroundLoad {
                                slot: 1,
                                map,
                                option: false,
                            },
                        )?;
                        super::map_change::change_map(self, 1, 0x7f);
                        self.pending_map_wait = Some(crate::wait::TriggerRecord {
                            loading: Default::default(),
                            kind: 9,
                            argument: 0,
                            flags: 0,
                            payload: 0,
                        });
                    }
                }
                let p = self.persons.get_mut(number).unwrap();
                if map == 9999 {
                    p.flags[2] |= 16;
                } else {
                    p.flags[2] &= !16;
                    p.map = map as u16;
                }
                self.persons.map_requests.push((number, 3));
            }
            0xc3 => self.persons.get_mut(number).unwrap().set_allow(
                (c.argument >> 6) as i32,
                ((c.argument >> 2) & 3) as i32 - 1,
                ((c.argument >> 4) & 3) as i32 - 1,
            ),
            0xc4 => {
                if variant != 0 {
                    self.executed();
                    return Ok(());
                }
                let a = c.word(offset)?;
                let b = c.word(offset + 1)?;
                let p = self.persons.get_mut(number).unwrap();
                for (i, v) in [a as u16, (a >> 16) as u16, b as u16]
                    .into_iter()
                    .enumerate()
                {
                    if v != 0xffff {
                        p.animation_sets[i] = v as i16;
                    }
                }
                let model = (b >> 16) as u8;
                if model != 0 {
                    p.model = model;
                }
                p.flags[2] = (p.flags[2] & !32) | ((c.argument >> 7) << 5);
                // The modelling entry is the personal armour byte.
                if model != 0
                    && let Some(record) = self
                        .session_seed
                        .as_mut()
                        .and_then(|seed| seed.state.people.get_mut(u32::from(number)))
                {
                    record.set_armor_model(model);
                }
            }
            0xc6 => {
                if c.argument == 0 || number == 0 {
                    return Ok(());
                }
                let follow = if c.argument & 4 != 0 {
                    0
                } else {
                    let raw = if c.argument & 2 != 0 {
                        c.word(offset)? & 0xffff
                    } else {
                        self.slot_defaults.0 as u32
                    };
                    // Script abstraction with the caller's script data and a
                    // zero variant; the checks below read that result directly.
                    self.resolve_script_character_in(values.as_deref(), raw, 0)?
                        .0 as u16
                };
                // An invalid follow target is a silent -1.
                if c.argument & 4 == 0 && (follow == 0 || follow >= 305 || follow == number) {
                    self.executed();
                    return Ok(());
                }
                self.persons.get_mut(number).unwrap().follow = follow;
            }
            0xc7 => {
                let index = (c.argument >> 6) as usize;
                if index < 2 {
                    let (include, animation) = if c.argument & 2 != 0 {
                        // The character id goes through script abstraction with
                        // the caller's script data; only the number is stored.
                        let word = c.word(offset)?;
                        let (character, _) = self.resolve_script_character_in(
                            values.as_deref(),
                            word & 0xffff,
                            (word >> 16) & 255,
                        )?;
                        let attributes = c.word(offset + 1)?;
                        (
                            (character & 0xffff) | ((attributes & 255) << 24),
                            (attributes >> 16) as u16,
                        )
                    } else {
                        (0, 0)
                    };
                    let old = self.persons.get(number).unwrap().includes[index];
                    if old != 0 {
                        if let Some(id) = self.actors.find(old & 0xffff, (old >> 16) & 255) {
                            self.person_actor_calls(
                                assets,
                                vec![crate::commands::actor_semantics::Call::DeleteCharacter {
                                    actor: crate::commands::actor_semantics::ActorRef {
                                        index: id.index,
                                        number: old & 0xffff,
                                        variant: (old >> 16) & 255,
                                    },
                                    flags: 0,
                                }],
                            )?;
                        }
                    }
                    let p = self.persons.get_mut(number).unwrap();
                    p.includes[index] = include;
                    p.include_animations[index] = animation;
                }
            }
            _ => {
                self.unowned_family("person", c);
                return Ok(());
            }
        }
        self.sync_person_record(number);
        self.executed();
        Ok(())
    }
}
