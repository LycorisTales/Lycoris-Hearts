use super::{EventAssets, World, WorldHost};
use crate::{
    commands::{
        actor_semantics::{ActorRef, Call, Effect, ModellingSelector, WorldMutation},
        request::RequestOrigin,
    },
    interpreter::Interpreter,
    placement::{Posture, Vector3},
};
use std::io;

impl World {
    pub(crate) fn person_current_map(&self) -> u16 {
        if self.map.transition.is_some_and(|t| t.state >= 5) {
            self.map.slots.slots()[0].map
        } else {
            self.map.displayed.unwrap_or(0) as u16
        }
    }

    pub(super) fn person_attachment_reference(
        &self,
        code: u32,
        default: u16,
    ) -> Option<(u16, u16)> {
        let index = code.checked_sub(9970)? as usize;
        if index >= 2 {
            return None;
        }
        let number = self.resolve_inventory_character(u32::from(default)).ok()?;
        let packed = if self.persons.initialized && number < 305 {
            self.persons
                .get(number as u16)
                .map_or(0, |p| p.includes[index])
        } else {
            0
        };
        let variant = ((packed >> 16) & 255) as u16;
        // An unresolved variant returns character zero.
        Some((if variant == 0 { 0 } else { packed as u16 }, variant))
    }

    pub(crate) fn all_person_map_membership(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        flags: u32,
        ordered: bool,
    ) -> io::Result<()> {
        if !self.persons.initialized {
            return Ok(());
        }
        if ordered {
            for priority in (0..=5).rev() {
                for number in 1..305 {
                    if self
                        .persons
                        .get(number)
                        .is_some_and(|p| p.priority == priority)
                    {
                        self.run_person_map_membership(assets, interpreter, number, flags)?;
                    }
                }
            }
        } else {
            for number in 1..305 {
                self.run_person_map_membership(assets, interpreter, number, flags)?;
            }
        }
        Ok(())
    }

    pub(super) fn person_actor_calls(
        &mut self,
        assets: &mut dyn EventAssets,
        calls: Vec<Call>,
    ) -> io::Result<()> {
        self.person_actor_calls_with_scripts(assets, None, calls)
    }
    pub(super) fn person_actor_calls_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        calls: Vec<Call>,
    ) -> io::Result<()> {
        let origin = RequestOrigin {
            tick: self.tick(),
            slot: crate::interpreter::SLOT_COUNT,
            mode: 15,
            script: 0,
        };
        let mutation = WorldMutation {
            target: None,
            effects: calls.into_iter().map(Effect::Call).collect(),
            requests: Vec::new(),
            words_consumed: 0,
        };
        if let Some(interpreter) = interpreter {
            self.apply_mutation_with_scripts(assets, origin, 0xc1, mutation, interpreter)
        } else {
            self.apply_mutation(assets, origin, 0xc1, mutation, None)
        }
    }

    fn person_actor_ref(&self, number: u32, variant: u32) -> ActorRef {
        ActorRef {
            index: self.actors.find(number, variant).map_or(0, |id| id.index),
            number,
            variant,
        }
    }

    pub(crate) fn check_person_through(&mut self, number: u16) {
        let Some(p) = self.persons.get(number) else {
            return;
        };
        if p.through_state >= 128 {
            let state = p.through_state.wrapping_add(1);
            self.persons.get_mut(number).unwrap().through_state = state;
            if state >= 157 {
                self.end_person_through(number);
            }
            return;
        }
        let Some(id) = self.actors.find(number as u32, 0) else {
            return;
        };
        let actor = self.actors.get(id).unwrap();
        if actor.event_leave_hold
            || actor.reaction_disabled
            || !actor.movement.running()
            || actor.movement.flags() & crate::movement::move_flags::PAUSED != 0
        {
            return;
        }
        let distance = actor.movement.remaining();
        let previous = f32::from_bits(p.through_ticks);
        if previous != 0.0 && distance >= previous - 1.0 {
            let threshold = if actor.movement.index() < 0 { 7 } else { 30 };
            let state = p.through_state.wrapping_add(1);
            let collision = actor.floor.attribute;
            let p = self.persons.get_mut(number).unwrap();
            p.through_state = state;
            if state >= threshold {
                p.through_state = 128;
                p.attributes = (p.attributes & !3)
                    | ((collision & 1) as u8)
                    | ((((collision >> 2) & 1) as u8) << 1);
                self.actors.get_mut(id).unwrap().floor.attribute &= !5;
            }
        } else {
            let p = self.persons.get_mut(number).unwrap();
            if previous == 0.0 || distance < previous {
                p.through_ticks = distance.to_bits();
            }
            p.through_state = 0;
        }
    }

    pub(crate) fn end_person_through(&mut self, number: u16) {
        let Some(p) = self.persons.get(number) else {
            return;
        };
        if p.through_state >= 128 {
            let value = p.attributes as u32 & 1;
            if let Some(actor) = self
                .actors
                .find(number as u32, 0)
                .and_then(|id| self.actors.get_mut(id))
            {
                actor.floor.attribute = (actor.floor.attribute & !5) | value;
            }
        }
        let p = self.persons.get_mut(number).unwrap();
        p.through_ticks = 0;
        p.through_state = 0;
    }
    /// flags 1 permits entry, flags 2 permits departure. Traversal suppresses
    /// both until the private schedule has reached the current clock boundary.
    pub(crate) fn run_person_map_membership(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        number: u16,
        flags: u32,
    ) -> io::Result<()> {
        let Some(p) = self.persons.get(number) else {
            return Ok(());
        };
        if (p.schedule.is_none() && !p.schedule_executing) || p.flags[3] & 1 != 0 {
            return Ok(());
        }
        let displayed = self.person_current_map();
        if flags & 1 != 0 && p.flags[2] & 16 != 0 {
            self.persons.get_mut(number).unwrap().map = displayed;
        }
        let p = self.persons.get(number).unwrap().clone();
        let target = self.person_actor_ref(number as u32, 0);
        let existing = self.actors.find(number as u32, 0);
        if p.map != 0 && p.map == displayed {
            if flags & 1 == 0 || p.phase != 0 {
                return Ok(());
            }
            if existing.is_none() {
                self.person_actor_calls_with_scripts(
                    assets,
                    Some(interpreter),
                    vec![Call::CreateCharacter {
                        number: number as u32,
                        variant: 0,
                        mask: 255,
                    }],
                )?;
                let Some(id) = self.actors.find(number as u32, 0) else {
                    return Ok(());
                };
                let stored = self
                    .session_seed
                    .as_ref()
                    .and_then(|s| s.state.people.get(number as u32))
                    .map(|r| {
                        let b = r.prefix();
                        [
                            i16::from_le_bytes([b[0x68], b[0x69]]),
                            i16::from_le_bytes([b[0x6a], b[0x6b]]),
                            i16::from_le_bytes([b[0x6c], b[0x6d]]),
                            i16::from_le_bytes([b[0x6e], b[0x6f]]),
                        ]
                    })
                    .unwrap_or([0; 4]);
                if let Some(actor) = self.actors.get_mut(id) {
                    actor.placement.position =
                        Vector3::new(stored[0] as f32, stored[1] as f32, stored[2] as f32);
                    actor.placement.posture =
                        Posture::from_yaw(stored[3] as f32 * std::f32::consts::TAU / 4096.0);
                    actor.rotate.set_chara_posture(actor.placement.posture);
                }
                if stored[..3].iter().any(|v| *v != 0) {
                    self.persons.get_mut(number).unwrap().flags[3] &= !6;
                }
                if let Some(record) = self
                    .session_seed
                    .as_mut()
                    .and_then(|s| s.state.people.get_mut(number as u32))
                {
                    record.prefix_mut()[0x68..0x70].fill(0);
                }
            }
            let mut calls = Vec::new();
            if p.flags[2] & 32 == 0 {
                // The modelling entry is the personal armour byte; the person
                // copy stands in only without a personal record. Zero loads
                // selector 1.
                let entry = self
                    .session_seed
                    .as_ref()
                    .and_then(|seed| seed.state.people.get(u32::from(number)))
                    .map_or(p.model, crate::personal::PersonalData::armor_model);
                let model = if entry == 0 { 1 } else { entry };
                calls.push(Call::LoadModelingData {
                    actor: target,
                    modelling: ModellingSelector::Literal(model),
                    second: u8::from(p.animation_sets[0] == 0),
                    attach: false,
                });
                for (index, (slot, kind)) in [(0, 0x400), (1, 0x800), (3, 0x1400)]
                    .into_iter()
                    .enumerate()
                {
                    let set = p.animation_sets[index] as u16;
                    if set != 0 {
                        calls.push(Call::LoadAnimationData {
                            actor: target,
                            slot,
                            set: set | kind,
                        });
                    }
                }
            }
            calls.push(Call::LoadActionData {
                actor: target,
                action: p.list,
            });
            self.person_actor_calls_with_scripts(assets, Some(interpreter), calls)?;
            if p.flags[2] & 32 == 0 {
                self.load_person_includes(assets, interpreter, number)?;
            }
            let ready = self
                .tick()
                .saturating_add(self.policy.loading_wait_runs as u64);
            let p = self.persons.get_mut(number).unwrap();
            p.flags[1] = (p.flags[1] | 32) & !64;
            p.phase = 1;
            p.actor_ready_tick = ready;
        } else if flags & 2 != 0 {
            if p.flags[3] & 6 != 6 {
                self.persons.get_mut(number).unwrap().flags[3] &= !6;
            }
            if let Some(id) = existing {
                if p.flags[2] & 2 != 0 {
                    if p.flags[0] >> 4 == 4 && p.follow == 0 {
                        let actor = self.actors.get(id).unwrap();
                        let mut progress = (actor.movement.progress_percentage() * 100.0) as i32;
                        if progress < 10000 {
                            progress = progress.max(100);
                            if actor
                                .movement
                                .points()
                                .get(actor.movement.index() as usize)
                                .is_some_and(|point| point.point_type == 2)
                            {
                                progress = 10000;
                                self.persons.get_mut(number).unwrap().flags[3] =
                                    (p.flags[3] & !6) | 2;
                            }
                        }
                        let percent = p.percent_bounds[0] as i64
                            + ((p.percent_bounds[1] as i64 - p.percent_bounds[0] as i64)
                                * progress as i64)
                                / 10000;
                        let time = p.start_time as i64
                            + (p.end_time.wrapping_sub(p.start_time) as i64 * percent) / 10000;
                        self.persons.get_mut(number).unwrap().current_time = time as u32;
                    }
                    let input = self.move_tick_input(id);
                    self.actors
                        .get_mut(id)
                        .unwrap()
                        .movement
                        .move_pause(1, &input);
                    let slots: Vec<_> = interpreter
                        .slots()
                        .iter()
                        .take(crate::interpreter::SLOT_COUNT)
                        .filter(|s| {
                            s.live() && s.defaults.character == number && s.defaults.variant == 0
                        })
                        .map(|s| s.index)
                        .collect();
                    for slot in slots {
                        interpreter.stop_script_slot(
                            &mut WorldHost {
                                world: self,
                                assets,
                            },
                            slot,
                        )?;
                    }
                }

                self.person_actor_calls_with_scripts(
                    assets,
                    Some(interpreter),
                    vec![Call::DeleteCharacter {
                        actor: target,
                        flags: 1,
                    }],
                )?;
                let p = self.persons.get_mut(number).unwrap();
                p.flags[1] &= !96;
                p.phase = 0;
            }
            self.end_person_through(number);
        }
        self.sync_person_record(number);
        Ok(())
    }
    fn load_person_includes(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        number: u16,
    ) -> io::Result<()> {
        for index in 0..2 {
            let p = self.persons.get(number).unwrap();
            let packed = p.includes[index];
            let animation = p.include_animations[index];
            if packed == 0 {
                continue;
            }
            let character = packed & 65535;
            let mut variant = (packed >> 16) & 255;
            if variant == 0 {
                variant = self.actors.empty_variant(character, 10, 255)?;
            }
            if self.actors.find(character, variant).is_some() {
                continue;
            }
            self.person_actor_calls_with_scripts(
                assets,
                Some(interpreter),
                vec![Call::CreateCharacter {
                    number: character,
                    variant,
                    mask: 255,
                }],
            )?;
            let target = self.person_actor_ref(character, variant);
            let mut calls = vec![Call::LoadModelingData {
                actor: target,
                modelling: ModellingSelector::Literal((packed >> 24) as u8),
                second: 0,
                attach: false,
            }];
            if animation != 0 {
                calls.push(Call::LoadAnimationData {
                    actor: target,
                    slot: 3,
                    set: animation | 0x1400,
                });
            }
            self.person_actor_calls_with_scripts(assets, Some(interpreter), calls)?;
            self.persons.get_mut(number).unwrap().includes[index] = packed | (variant << 16);
        }
        Ok(())
    }

    pub(crate) fn restart_person_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        number: u16,
    ) -> io::Result<()> {
        let Some(id) = self.actors.find(number as u32, 0) else {
            return Ok(());
        };
        if !self.actors.get(id).is_some_and(|a| a.data_attached) {
            return Ok(());
        }
        let target = self.person_actor_ref(number as u32, 0);
        self.person_actor_calls_with_scripts(
            assets,
            Some(interpreter),
            vec![Call::DeleteCharacter {
                actor: target,
                flags: 0,
            }],
        )?;
        self.persons.get_mut(number).unwrap().phase = 0;
        self.run_person_map_membership(assets, interpreter, number, 1)
    }

    fn person_character_is_loading(&self, id: crate::actors::ActorId) -> bool {
        let Some(actor) = self.actors.get(id) else {
            return false;
        };
        // The load check masks to the model, action, and eight animation
        // owners. Action bindings store bit 1 separately from the shared
        // model/animation load-check word.
        let pending = |actor: &crate::actors::Actor| {
            actor
                .shared_model_load
                .is_some_and(|bits| bits & 0x3ff != 0)
                || self
                    .action_bindings
                    .get(&actor.id)
                    .is_some_and(|binding| binding.pending)
        };
        if pending(actor) {
            return true;
        }
        // The character manager's load test also walks actors whose packed
        // identity names this person as their owner.
        let owner = (actor.number << 8) | (actor.packed & 255);
        actor.number < 305
            && self.actors.iter().any(|related| {
                related.packed & 0x0fff_ff00 == owner & 0x0fff_ff00 && pending(related)
            })
    }

    pub(crate) fn run_person_actor_entry(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        number: u16,
    ) -> io::Result<()> {
        let Some(p) = self.persons.get(number) else {
            return Ok(());
        };
        let phase = p.phase;
        if phase == 1 {
            // The person's action start checks its full load-check owner and
            // both explicit includes.
            let actor_pending = self
                .actors
                .find(u32::from(number), 0)
                .is_some_and(|id| self.person_character_is_loading(id));
            let include_pending = p.includes.iter().any(|packed| {
                *packed != 0
                    && self
                        .actors
                        .find(packed & 65535, (packed >> 16) & 255)
                        .is_some_and(|id| self.person_character_is_loading(id))
            });
            if actor_pending
                || include_pending
                || self.policy.unowned_loading_bits_hold
                || self.tick() < p.actor_ready_tick
                || self.person_current_map() != p.map
            {
                return Ok(());
            }
            self.persons.get_mut(number).unwrap().phase = 2;
        }
        if self.persons.get(number).unwrap().phase == 2 {
            let p = self.persons.get_mut(number).unwrap();
            p.flags[1] &= !96;
            let mode = p.flags[0] >> 4;
            let script = p.action_script;
            let percent = p.percent();
            if script != 0 {
                let result = interpreter.set_script_number(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    mode,
                    script as u32,
                    number,
                    0,
                    (percent / 100) as f32,
                )?;
                if result.slot.is_some() {
                    self.persons.get_mut(number).unwrap().flags[2] |= 2;
                    crate::person_progress::update_percent_bounds(self, assets, number, percent)?;
                }
            }
            self.persons.get_mut(number).unwrap().phase = 3;
            return Ok(());
        }
        if phase == 3
            && self
                .actors
                .find(number as u32, 0)
                .and_then(|id| self.actors.get(id))
                .is_some_and(|a| a.data_attached)
        {
            let p = self.persons.get_mut(number).unwrap();
            p.attributes &= !64;
            p.through_ticks = 0;
            p.through_state = 0;
            p.phase = 16;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/person_actors/tests.rs"]
mod tests;
