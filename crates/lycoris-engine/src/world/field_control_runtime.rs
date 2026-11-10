//! Retail field pad control in the CGame task after SceneAfter.
use super::{EventAssets, World};
use crate::{
    animation_driver::{EzProcessor, EzResolution, FieldLasting},
    complement::EzRequest,
    field_control::{
        FieldIntent, camera_base_yaw, constrain_motion, field_playback_rate, hero_speed_percent,
        select_intent,
    },
    interpreter::Interpreter,
    movement::EzMotionRequest,
    pad::Ps2PadState,
};
use std::io;

impl World {
    pub(crate) fn start_field_script(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        start: super::PendingScriptStart,
    ) -> io::Result<crate::interpreter::StartOutcome> {
        if matches!(start.mode, 0x0c | 0x0d) {
            self.capture_reaction_battle_flags(start.character, start.variant, &interpreter.flags);
        }
        interpreter.set_script_number(
            &mut super::WorldHost {
                world: self,
                assets,
            },
            start.mode,
            start.script,
            start.character,
            start.variant,
            0.0,
        )
    }

    pub(crate) fn dispatch_pending_script_starts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        for start in std::mem::take(&mut self.pending_script_starts) {
            self.start_field_script(assets, interpreter, start)?;
        }
        Ok(())
    }
    pub(crate) fn field_has_modal_window(&self) -> bool {
        use crate::message::window::WindowProcessState;
        self.battle.presentation.results.is_some()
            || self.messages.windows.processes().iter().any(|window| {
                !window.finished()
                    && !matches!(
                        window.state,
                        WindowProcessState::Clock(_)
                            | WindowProcessState::MapName(_)
                            | WindowProcessState::NameDisp(_)
                    )
            })
    }
    pub(crate) fn field_has_modal_owner(&self) -> bool {
        self.talk.runtime.window_open() || self.field_has_modal_window()
    }

    pub(crate) fn where_is_hero(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: crate::actors::ActorId,
    ) -> io::Result<()> {
        let (Some(map), Some(position)) = (
            self.map.displayed,
            self.actors
                .get(hero)
                .map(|actor| actor.placement.position.as_array()),
        ) else {
            return Ok(());
        };
        let Some(pack) = assets.map_display_pack(map)? else {
            return Ok(());
        };
        let mut worlds = Vec::with_capacity(pack.nodes.len());
        for node in &pack.nodes {
            worlds.push(assets.background_node_matrix(
                pack.map,
                &node.name,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &self.map.object_animation.frames,
                &mut self.map.background_pose,
            )?);
        }
        if let Some(code) = super::map_display::where_is(&pack, position, &worlds)
            && let Some(seed) = self.session_seed.as_mut()
        {
            seed.state.config.set_warp_location_code(code);
        }
        Ok(())
    }

    pub(crate) fn run_field_control(
        &mut self,
        assets: &mut dyn EventAssets,
        _sync: f32,
        pad: Ps2PadState,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        // step1_01 CharacterControlByJoyPad3BC8E0 clears held and edge while
        // CDebugFreeCameraTask owns gDebugFlag bit23. Native analog radius
        // and connected state are still read at3BCD58; preserve those lanes.
        #[cfg(feature = "step2-debug")]
        let pad = if self.debug_runtime.native_flags & crate::debug_actions::FREE_CAMERA_FLAG != 0 {
            Ps2PadState {
                held: 0,
                pressed: 0,
                ..pad
            }
        } else {
            pad
        };
        // CGame::CharacterControlByJoyPad USA387FCC..387FE0: a newly pressed
        // Circle removes Cross from the new-press word before every later
        // test, so the kick (3889E4) cannot start in that Run.
        let pad = if pad.pressed & crate::pad::CIRCLE != 0 {
            Ps2PadState {
                pressed: pad.pressed & !crate::pad::CROSS,
                ..pad
            }
        } else {
            pad
        };
        let invalidated = interpreter.flags.get(0) || interpreter.flags.get(99);
        let clock_invalidated = invalidated || self.talk_action_running;
        let lucky = self.lottery_lucky_effect();
        self.messages.windows.set_field_window_session(
            lucky,
            self.map.world_clock.current(),
            !clock_invalidated,
            clock_invalidated,
        );
        if self
            .messages
            .windows
            .get(crate::message::clock_window::CLOCK_WINDOW_ID)
            .is_none()
        {
            self.messages.windows.send(
                self.tick,
                crate::message::clock_window::CLOCK_WINDOW_ID,
                crate::message::window::message::START,
                None,
            );
        }

        if invalidated || self.persons.rebuild_stage != 0 || self.map.time_transition.is_some() {
            return Ok(());
        }
        let Some(id) = self
            .actors
            .find_any_variant(u32::from(self.policy.current_character))
        else {
            return Ok(());
        };
        // Field Step3 raises Radi+0x176 bit3 after a settled map attachment.
        if self.map.displayed.is_some() && self.map.transition.is_none() {
            self.application.flags_176 |= 0x08;
        }

        if pad.connected
            && pad.pressed & (crate::pad::TRIANGLE | crate::pad::R1) != 0
            && !self.talk_action_running
            && self.application.installed
            && self.application.flags_176 & 0x08 != 0
            && self.game_mode.pending == 0
            && self.map.displayed.is_some()
            && self.map.transition.is_none()
            && self.fade.get(0).is_none_or(|fade| fade.working() == 0)
            && !self.talk.runtime.window_open()
        {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.rotate.freeze_current();
            }
            self.application.flags_176 &= !0x18;
            self.where_is_hero(assets, id)?;
            let mode = if pad.pressed & crate::pad::TRIANGLE != 0 {
                3
            } else {
                4
            };

            self.push_audio_request(super::audio::AudioRequestKind::SePlay {
                bank: 0,
                id: 5,
                packed: 0x5000_0000,
                positional: false,
                spatial: None,
                params: super::audio::SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0,
                },
            });
            if self.game_mode.request(mode, &mut self.application, 0)
                == super::game_mode::ModeRequest::Accepted
            {
                interpreter.flags.set(0, true);
                return Ok(());
            }
        }
        let clock_message =
            if pad.connected && pad.held & crate::message::clock_window::CLOCK_PAD_BIT != 0 {
                11
            } else {
                12
            };
        self.messages.windows.send(
            self.tick,
            crate::message::clock_window::CLOCK_WINDOW_ID,
            clock_message,
            None,
        );

        let talk_active = self.field_has_modal_owner();
        if self
            .actors
            .get(id)
            .is_some_and(|actor| actor.anim.running().is_some_and(|clip| clip.index == 8))
        {
            self.run_field_kick(
                assets,
                id,
                pad,
                talk_active || self.talk_action_running,
                Some(&mut *interpreter),
            )?;
            return Ok(());
        }
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let previous_lasting = actor.animation.field_lasting;

        let current_motion = actor
            .anim
            .running()
            .map_or(0, |clip| clip.index & 0x00ff_ffff);
        let animation_counter = actor.anim.counter();
        let effect_2074 = self
            .special_effects
            .as_ref()
            .and_then(|effects| effects.for_character(actor.number, actor.packed))
            .is_some_and(|effects| effects.contains(0x2074, u32::MAX));
        let Some(file) = actor.file else {
            return Ok(());
        };
        let Some((slot, set)) = actor
            .animation_sets
            .iter()
            .enumerate()
            .find_map(|(slot, value)| value.filter(|set| set >> 10 == 1).map(|set| (slot, set)))
        else {
            self.note_once(
                "session.field.motion_set_missing",
                "Field pad movement requires the hero's actual kind1 animation set".into(),
                None,
            );
            return Ok(());
        };
        let Some(option1) = assets.field_motion_presence(file.disk, set, 1)? else {
            return Ok(());
        };
        let Some(option2) = assets.field_motion_presence(file.disk, set, 2)? else {
            return Ok(());
        };

        self.request_ez_motion(
            assets,
            id,
            EzMotionRequest {
                request: 1,
                play_speed: 1.,
                flags: 6,
            },
        )?;
        let [x, y] = pad.native_stick_position();
        let radius = (x * x + y * y).sqrt().min(90.);
        let angle = y.atan2(x);
        let look_x = self.camera.target.x - self.camera.position.x;
        let look_z = self.camera.target.z - self.camera.position.z;
        let camera_yaw = camera_base_yaw(look_x, look_z);
        let held = if pad.connected { pad.held } else { 0 };
        let mut intent = select_intent(
            camera_yaw,
            angle,
            radius,
            pad.connected,
            held,
            option1,
            option2,
        );
        let (flag334, flag890) = self.session_seed.as_ref().map_or((false, false), |seed| {
            (seed.state.flags.get(334), seed.state.flags.get(890))
        });
        constrain_motion(&mut intent, effect_2074, flag334, flag890);

        let talk_owned = talk_active || self.talk_action_running;
        if !talk_owned {
            self.request_field_heading(id, intent, current_motion);
        }
        let talk_started = if talk_owned {
            false
        } else {
            self.run_actor_interaction(assets, id, pad, Some(&mut *interpreter))?
        };
        let talk_stop = talk_owned || talk_started;

        if self.run_field_kick(assets, id, pad, talk_stop, Some(&mut *interpreter))? {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.rotate.freeze_current();
            }
            return Ok(());
        }
        if talk_stop {
            self.animation.move_end_differ_bits(&mut self.actors, id);
            select_talk_stop(&mut intent);
            if talk_owned {
                intent.rate = 1.0;
            }
        } else {
            let hero_percent = self.session_seed.as_ref().map_or(100, |seed| {
                let configured = seed.state.config.hero_speed_setting();
                hero_speed_percent(
                    configured,
                    seed.state.flags.get(0),
                    seed.state.flags.get(507),
                )
            });
            intent.rate =
                field_playback_rate(intent, current_motion, animation_counter, hero_percent);
        }
        if let Some(actor) = self.actors.get_mut(id) {
            let resolution = EzResolution {
                processor: EzProcessor::Field,
                motion: intent.motion,
                group: intent.group,
                index: u32::from(intent.motion) + 30 * u32::from(intent.group),
                set,
                slot: u8::try_from(slot)
                    .map_err(|_| io::Error::other("field animation slot exceeds byte"))?,
            };
            actor.animation.field_lasting = Some(FieldLasting {
                resolution,
                request: EzRequest {
                    request: 1,
                    flags: 6,
                    pending_blend: None,
                    play_speed: 1.,
                },
                pending_blend: actor
                    .animation
                    .field_lasting
                    .and_then(|state| state.pending_blend)
                    .or_else(|| previous_lasting.is_none().then_some(10.)),
            });
            actor.anim.set_play_speed(intent.rate);
        }
        // step1_01 388BAC..388BD4: with a collision class, GetCharaLandAtari
        // 290810 is collision+0x10, so its +9 is the land camera word's
        // second byte; one other than slot 0's +8 calls ChangeBgZone(0, zone,
        // 0.0).
        if let Some(actor) = self.actors.get(id).filter(|actor| actor.collision_present) {
            let zone = (actor.floor.land_camera >> 8) as u8;
            if zone != self.map.visibility.zone(0) {
                self.map.visibility.change_zone(0, zone);
                // 273D60..273DA4: a shown type-1 "Zone" object also takes
                // +0x570 = (1,1,1,1) and its +0x8C recompute, the slot-0 store
                // of SetProgrammableColorRate 307070. Alpha 0.0 sends a hidden
                // one down 273D00..273D18, which writes no colour.
                if let Some(map) = self.map.data_map()
                    && let Some(pack) = assets.map_display_pack(map)?
                {
                    self.map.object_display.attach(std::sync::Arc::clone(&pack));
                    for (node, object) in pack.auto_rate.nodes.iter().enumerate() {
                        if object.node_type == 1
                            && crate::background::zone_object(&object.name)
                                .is_some_and(|digits| crate::background::zone_shows(digits, zone))
                            && let Some(rate) = self.map.object_display.rates.get_mut(node)
                        {
                            rate.store_colour_value(0, [1.0; 4]);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// USA CGame::HeroProcess385CB0, between the Step dispatch and
    /// RunPersonsAct. Above the120% speed-up rate (Feather Earring), the
    /// hero's ground class receives one P_smoke01 request (+F0 bit2) each
    /// time CGame+2C reaches `K - |Collision+40.xz|`; ChrGroundEffectRun
    /// 295C60 emits it on the next Run.
    pub(crate) fn run_hero_speed_smoke(
        &mut self,
        sync: f32,
        interpreter: &Interpreter,
    ) -> io::Result<()> {
        // GetCharacterClass2(9900, 0, null, 0xff) resolves the abstraction.
        let Some(id) = self
            .actors
            .find(u32::from(self.policy.current_character), 0)
        else {
            return Ok(());
        };
        let Some(velocity) = self
            .actors
            .get(id)
            .filter(|actor| actor.collision_present)
            .map(|actor| actor.floor.previous_velocity)
        else {
            return Ok(());
        };
        let configured = self
            .session_seed
            .as_ref()
            .map_or(0, |seed| seed.state.config.hero_speed_setting());
        let rate = hero_speed_percent(
            configured,
            interpreter.flags.get(0),
            interpreter.flags.get(507),
        );
        if rate < 121 {
            self.hero_speed_smoke_timer = 0.0;
            return Ok(());
        }
        let speed = crate::movement::length3([velocity[0], 0.0, velocity[2]]);
        if speed <= 0.0 {
            return Ok(());
        }
        let base: f32 = match rate {
            190.. => 20.0,
            160.. => 18.0,
            _ => 24.0,
        };
        if self.hero_speed_smoke_timer < -speed + base {
            self.hero_speed_smoke_timer += sync;
            return Ok(());
        }
        self.hero_speed_smoke_timer = 0.0;
        // 385E30 sets +F0 bit2 only through an allocated ground class.
        self.battle_navigator_ground_pulse(id)
    }

    fn request_field_heading(
        &mut self,
        id: crate::actors::ActorId,
        intent: FieldIntent,
        current_motion: u32,
    ) {
        let default_speed = self.actors.get(id).and_then(|actor| {
            let source = match actor.clone_of {
                Some(master) => self.actors.get(master)?,
                None => actor,
            };
            source.default_rotation_speed
        });
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        if intent.heading_requested && !matches!(current_motion, 8 | 9) {
            actor
                .rotate
                .set_chara_posture_smooth(crate::placement::Posture {
                    yaw: intent.yaw,
                    ..crate::placement::Posture::default()
                });
            actor.rotate.set_speed_limit(-1., 0., default_speed);
        } else {
            actor.rotate.freeze_current();
        }
    }
}

fn select_talk_stop(intent: &mut FieldIntent) {
    intent.motion = 1;
    intent.group = 0;
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_control_runtime/tests.rs"]
mod tests;
