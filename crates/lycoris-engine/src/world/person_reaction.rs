use super::{EventAssets, PendingScriptStart, World, WorldHost};
use crate::{interpreter::Interpreter, placement::Posture};
use std::io;

fn allowance(flags: u8) -> u8 {
    (flags & 3).max((flags >> 2) & 3)
}
fn ownership(mode: u8) -> u8 {
    if mode == 13 { 4 } else { 8 }
}

impl World {
    /// Schedule-owned actors share one authored reaction slot globally. Requests
    /// are drained in the session's same-Run script-start phase.
    pub(crate) fn request_person_reaction(
        &mut self,
        assets: &mut dyn EventAssets,
        number: u16,
        mode: u8,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<bool> {
        if !matches!(mode, 12 | 13) {
            return Ok(false);
        }
        let Some(person) = self.persons.get(number) else {
            return Ok(false);
        };
        let Some(id) = self.actors.find(number as u32, 0) else {
            return Ok(false);
        };
        let actor = self.actors.get(id).unwrap();
        if person.flags[1] & 64 != 0
            || allowance(person.flags[0]) == 3
            || actor.event_leave_hold
            || actor.reaction_disabled
            || self.talk_action_running
            || self.persons.people.iter().any(|p| p.flags[2] & 12 != 0)
            || self
                .pending_script_starts
                .iter()
                .any(|p| matches!(p.mode, 12 | 13))
        {
            return Ok(false);
        }
        let action = person.list;
        let member = if mode == 13 { 4 } else { 5 };
        if self
            .action_script_for_selection(assets, number, 0, action, member, None)?
            .is_none()
        {
            return Ok(false);
        }
        let synchronous = interpreter.is_some();
        if let Some(interpreter) = interpreter {
            self.capture_reaction_battle_flags(number, 0, &interpreter.flags);
            let outcome = interpreter.set_script_number(
                &mut WorldHost {
                    world: self,
                    assets,
                },
                mode,
                0,
                number,
                0,
                0.0,
            )?;
            if outcome.failed {
                return Ok(false);
            }

            if allowance(self.persons.get(number).unwrap().flags[0]) == 3 {
                if let Some(slot) = outcome.slot {
                    interpreter.stop_script_slot(
                        &mut WorldHost {
                            world: self,
                            assets,
                        },
                        slot,
                    )?;
                }
                return Ok(false);
            }
        }
        if mode == 12 {
            let Some(actor) = self.actors.get(id) else {
                return Ok(false);
            };
            let field = actor
                .animation
                .field_immediate
                .map(|(_, field)| field)
                .or(actor.animation.field_lasting);
            if let (Some(file), Some(field)) = (actor.file, field) {
                if assets.field_action_present(file.disk, field.resolution.set, 9)? == Some(true) {
                    self.request_ez_motion(
                        assets,
                        id,
                        crate::movement::EzMotionRequest {
                            request: 7,
                            play_speed: 1.0,
                            flags: 5,
                        },
                    )?;
                }
            }
        }
        self.persons.get_mut(number).unwrap().flags[2] |= ownership(mode);
        if !synchronous {
            self.pending_script_starts.push(PendingScriptStart {
                mode,
                script: 0,
                character: number,
                variant: 0,
            });
        }
        Ok(true)
    }

    fn exit_person_reaction_message(&mut self, assets: &mut dyn EventAssets) {
        let mut channel = super::audio::VoiceChannel {
            tick: self.tick,
            generation: self.audio_generation,
            voice_timing: self.policy.voice_timing,
            dual_voice_wait: self.policy.dual_voice_wait,
            voice_slot_release: self.policy.voice_slot_release_runs,
            voice_load: self.policy.voice_load_runs,
            state: &mut self.audio,
            assets,
            requests: &mut self.audio_requests,
            notes: &mut self.audio_notes,
            speaker_pans: &[],
        };
        self.talk.runtime.rmf_exit(&mut channel);
        self.talk.runtime.take_events(&mut self.talk.events);
        self.drain_message_events();
        for message in [5, 1, 12] {
            self.obi_send(message);
        }
    }

    pub(crate) fn refresh_person_script_ownership(&mut self, interpreter: &Interpreter) {
        if self.time_transition_persons_halted() || interpreter.flags.get(562) {
            return;
        }
        for person in &mut self.persons.people {
            person.flags[2] &= !14;
        }
        let mut modal = false;
        for (mode, number, variant) in interpreter
            .slots()
            .iter()
            .filter(|s| s.live())
            .map(|s| (s.mode(), s.defaults.character, s.defaults.variant))
            .chain(
                self.pending_script_starts
                    .iter()
                    .map(|s| (s.mode, s.character, s.variant)),
            )
        {
            if matches!(mode, 12 | 13) {
                modal = true;
            }
            if variant != 0 || number == 0 {
                continue;
            }
            if let Some(person) = self.persons.get_mut(number) {
                person.flags[2] |= match mode {
                    2 | 4 => 2,
                    12 => 8,
                    13 => 4,
                    _ => 0,
                };
            }
        }
        self.talk_action_running = modal;
    }

    pub(crate) fn run_person_reaction(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        number: u16,
    ) -> io::Result<()> {
        let p = self.persons.get(number).unwrap();
        let phase = p.phase;
        let mut owners = p.flags[2] & 12;
        let allowed = allowance(p.flags[0]);
        let Some(id) = self.actors.find(number as u32, 0) else {
            return Ok(());
        };
        if phase == 16 && owners != 0 && allowed == 3 {
            let stop: Vec<_> = interpreter
                .slots()
                .iter()
                .filter(|s| {
                    s.live() && s.defaults.character == number && matches!(s.mode(), 12 | 13)
                })
                .map(|s| s.index)
                .collect();
            for index in stop {
                interpreter.stop_script_slot(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    index,
                )?;
            }
            self.pending_script_starts.retain(|s| {
                !(s.character == number && s.variant == 0 && matches!(s.mode, 12 | 13))
            });
            self.persons.get_mut(number).unwrap().flags[2] &= !12;
            return Ok(());
        }
        if phase == 16 && owners != 0 {
            let actor = self.actors.get(id).unwrap();
            let old_yaw = actor.placement.posture.yaw;
            let mut restore_motion = 0;
            if actor.movement.index() >= 0 {
                let index = actor.movement.index() as usize;
                restore_motion = actor
                    .movement
                    .points()
                    .get(index)
                    .map_or(0, |p| p.motion & 15);
                if restore_motion == 0
                    && actor.movement.index() == actor.movement.last()
                    && index > 0
                {
                    restore_motion = actor.movement.points()[index - 1].motion & 15;
                }
            } else if actor.movement.running()
                && actor
                    .animation
                    .field_lasting
                    .is_some_and(|f| f.resolution.motion == 2)
            {
                restore_motion = 3;
            }
            self.persons.get_mut(number).unwrap().reaction_motion = restore_motion;
            if allowed == 0 {
                pause_schedule(
                    interpreter,
                    number,
                    self.persons.get(number).unwrap().action_script,
                    true,
                );
                let input = self.move_tick_input(id);
                let outcome = self
                    .actors
                    .get_mut(id)
                    .unwrap()
                    .movement
                    .move_pause(1, &input);
                self.drain_move_pause(assets, id, outcome)?;
                self.actors.get_mut(id).unwrap().anim.reaction_differ_bits();
                if restore_motion != 0 && owners & 4 != 0 {
                    let actor = self.actors.get(id).unwrap();
                    let field = actor.animation.field_lasting;
                    let talk_motion = if restore_motion == 12 {
                        11
                    } else if let (Some(file), Some(field)) = (actor.file, field) {
                        if assets.field_action_present(file.disk, field.resolution.set, 10)?
                            == Some(true)
                        {
                            8
                        } else {
                            1
                        }
                    } else {
                        1
                    };
                    self.request_ez_motion(
                        assets,
                        id,
                        crate::movement::EzMotionRequest {
                            request: talk_motion,
                            play_speed: 1.0,
                            flags: 4,
                        },
                    )?;
                }
                if let Some(hero) = self
                    .actors
                    .find(u32::from(self.policy.current_character), 0)
                {
                    let hero = self.actors.get(hero).unwrap().placement.position.as_array();
                    let actor = self.actors.get_mut(id).unwrap();
                    let yaw = crate::movement::look_at(actor.placement.position.as_array(), hero).1;
                    actor.rotate.set_chara_posture_smooth(Posture {
                        pitch: 0.0,
                        yaw,
                        roll: 0.0,
                    });
                }
            }
            if allowed < 2 {
                use crate::head_look::{
                    CaptureOffset, HeadLookCommand, HeadLookRequest, LookTarget,
                };
                self.actors
                    .get_mut(id)
                    .unwrap()
                    .head_look
                    .apply(&HeadLookCommand {
                        pitch_offset: None,
                        yaw_offset: None,
                        request: HeadLookRequest::Capture {
                            target: LookTarget::Character {
                                character: 9900,
                                variant: 0,
                                name: None,
                                offset: CaptureOffset::default(),
                            },
                            postprocess: 1,
                            duration: 20.0,
                        },
                    });
            }
            let p = self.persons.get_mut(number).unwrap();
            p.reaction_restore_yaw = old_yaw;
            p.reaction_timer = 0;
            p.phase = 32 + allowed as u16;
            return Ok(());
        }
        if matches!(phase, 32..=34) {
            self.persons.get_mut(number).unwrap().flags[1] |= 32;
            let actor = self.actors.get(id).unwrap();
            let p = self.persons.get(number).unwrap();
            if actor.event_leave_hold
                || actor.reaction_disabled
                || p.flags[1] & 64 != 0
                || (phase == 32 && allowed != 0)
            {
                self.exit_person_reaction_message(assets);
                let stop: Vec<_> = interpreter
                    .slots()
                    .iter()
                    .filter(|s| {
                        s.live() && s.defaults.character == number && matches!(s.mode(), 12 | 13)
                    })
                    .map(|s| s.index)
                    .collect();
                for index in stop {
                    interpreter.stop_script_slot(
                        &mut WorldHost {
                            world: self,
                            assets,
                        },
                        index,
                    )?;
                }
                self.persons.get_mut(number).unwrap().flags[2] &= !12;
                owners = 0;
            }
            if owners != 0 {
                return Ok(());
            }
            if phase == 32 {
                let yaw = self.persons.get(number).unwrap().reaction_restore_yaw;
                self.actors
                    .get_mut(id)
                    .unwrap()
                    .rotate
                    .set_chara_posture_smooth(Posture {
                        pitch: 0.0,
                        yaw,
                        roll: 0.0,
                    });
            }
            if phase < 34 {
                self.actors
                    .get_mut(id)
                    .unwrap()
                    .head_look
                    .set_head_angle(0.0, 0.0, 1);
            }
            let p = self.persons.get_mut(number).unwrap();
            p.phase = match phase {
                32 => 37,
                33 => 38,
                _ => 16,
            };
            p.reaction = -1;
            p.reaction_timer = 0;
            p.flags[1] &= !32;
            // The end of a person's talk reaction: the talk lockout = 48.0,
            // then the kick lockout = 48.0.
            self.application.field_game.talk_reaction_ended();
        } else if phase == 37 {
            self.persons.get_mut(number).unwrap().reaction_timer += 1;

            if self.actors.get(id).unwrap().rotate.rotation_pending() {
                return Ok(());
            }
            pause_schedule(
                interpreter,
                number,
                self.persons.get(number).unwrap().action_script,
                false,
            );
            let input = self.move_tick_input(id);
            let outcome = self
                .actors
                .get_mut(id)
                .unwrap()
                .movement
                .move_pause(0, &input);
            self.drain_move_pause(assets, id, outcome)?;
            let motion = self.persons.get(number).unwrap().reaction_motion;
            if motion != 0 {
                self.ez_animation_unbilled(
                    assets,
                    id,
                    crate::complement::EzRequest {
                        request: motion,
                        play_speed: 1.0,
                        flags: 7,
                        pending_blend: Some(10.0),
                    },
                )?;
            }
            self.persons.get_mut(number).unwrap().phase = 38;
        } else if phase == 38 {
            let p = self.persons.get_mut(number).unwrap();
            p.reaction_timer += 1;
            if p.reaction_timer > 10 {
                p.phase = 16;
                let look = &mut self.actors.get_mut(id).unwrap().head_look;
                if look.target == [0.0, 0.0] {
                    look.flags &= !crate::head_look::flags::IK_ENABLED;
                }
            }
        }
        Ok(())
    }
}

fn pause_schedule(interpreter: &mut Interpreter, number: u16, script: i16, pause: bool) {
    if script <= 0 {
        return;
    }
    let index = [2, 4].into_iter().find_map(|mode| {
        interpreter
            .slots()
            .iter()
            .find(|s| {
                s.live()
                    && s.defaults.character == number
                    && s.defaults.variant == 0
                    && s.mode() == mode
                    && s.script_number == script as u32
            })
            .map(|s| s.index)
    });
    if let Some(slot) = index.and_then(|index| interpreter.slot_mut(index)) {
        slot.pause_mask = (slot.pause_mask & !8) | if pause { 8 } else { 0 };
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/person_reaction/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/person_reaction/helpers.rs"]
mod test_helpers;
