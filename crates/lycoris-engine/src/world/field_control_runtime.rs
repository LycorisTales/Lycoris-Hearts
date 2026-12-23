//! Field pad control in the field game task, after the scene step.
use super::{EventAssets, World};
use crate::{
    animation_driver::{EzProcessor, EzResolution, FieldLasting},
    complement::EzRequest,
    fall_control::ee,
    field_control::{
        FieldIntent, constrain_motion, field_playback_rate, hero_speed_percent, select_intent,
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

    /// Stores the hero's area code as the warp location and answers it; it is
    /// script global 35, so the caller publishes it to the live interpreter.
    pub(crate) fn where_is_hero(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: crate::actors::ActorId,
    ) -> io::Result<Option<u32>> {
        let (Some(map), Some(position)) = (
            self.map.displayed,
            self.actors
                .get(hero)
                .map(|actor| actor.placement.position.as_array()),
        ) else {
            return Ok(None);
        };
        let Some(pack) = assets.map_display_pack(map)? else {
            return Ok(None);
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
        let code = super::map_display::where_is(&pack, position, &worlds);
        if let Some(code) = code
            && let Some(seed) = self.session_seed.as_mut()
        {
            seed.state.set_warp_location_code(code);
        }
        Ok(code)
    }

    pub(crate) fn run_field_control(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        pad: Ps2PadState,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        // The pad's held and edge words are cleared while the debug free camera
        // owns its debug flag. The analog radius and connected state are still
        // read; keep those lanes.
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
        // A newly pressed Circle removes Cross from the new-press word before
        // every later test, so the kick cannot start in that frame.
        let pad = if pad.pressed & crate::pad::CIRCLE != 0 {
            Ps2PadState {
                pressed: pad.pressed & !crate::pad::CROSS,
                ..pad
            }
        } else {
            pad
        };
        self.application.field_game.change_map = false;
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

        // The field game runs no step while a game mode change is pending.
        if self.game_mode.pending != 0 {
            return Ok(());
        }
        // Step 5: after a camp request, the next frame that sees the mode over
        // (pending mode != 3 for state 1, != 4 for state 2) preloads the party
        // equipment, sets `flags_176` bit 5 and returns to step 2. No step 2
        // that frame.
        if self.application.field_game.step5_state != 0 {
            let mode = if self.application.field_game.step5_state == 1 {
                3
            } else {
                4
            };
            if self.application.field_game.step5_state <= 2 && self.game_mode.pending != mode {
                // Preloading the party equipment preloads the party's weapons
                // (the equipment manager exists in the field).
                self.preload_field_party_weapons(assets)?;
                self.application.flags_176 |= 0x20;
                self.application.field_game.step5_state = 0;
            }
            return Ok(());
        }
        // No character slot, config flag 0 or 99, or the talk/action lock
        // returns at once. The lock is set when looking around starts a talk
        // and rebuilt from the live mode 12/13 scripts: `talk_action_running`.
        if invalidated
            || self.talk_action_running
            || self.persons.rebuild_stage != 0
            || self.map.time_transition.is_some()
        {
            return Ok(());
        }
        let Some(id) = self
            .actors
            .find_any_variant(u32::from(self.policy.current_character))
        else {
            return Ok(());
        };
        // Field step 3 raises `flags_176` bit 3 after a settled map attachment.
        if self.map.displayed.is_some() && self.map.transition.is_none() {
            self.application.flags_176 |= 0x08;
        }

        // The hero counts as falling when it has a move class whose fall
        // control is in its jumping or falling section. That gates the camp
        // buttons and the heading request.
        let falling = self
            .actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| fall.section != 0);

        // New-press & 0x1800, `flags_176` bit 3, not falling, no fade working in
        // slot 0 and the talk idle. No pending-mode test: a busy game mode
        // change refuses after the SE and the posture writes have run.
        if pad.connected
            && pad.pressed & (crate::pad::TRIANGLE | crate::pad::R1) != 0
            && !falling
            && self.application.installed
            && self.application.flags_176 & 0x08 != 0
            && self.map.displayed.is_some()
            && self.map.transition.is_none()
            && self.fade.get(0).is_none_or(|fade| fade.working() == 0)
            && !self.talk.runtime.window_open()
        {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.rotate.freeze_current();
            }
            self.application.flags_176 &= !0x18;
            if let Some(code) = self.where_is_hero(assets, id)? {
                interpreter.values.global[crate::game_state::WARP_LOCATION_GLOBAL] = code;
            }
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
                in_world: false,
                spatial: None,
                params: super::audio::SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0,
                },
            });
            // An accepted game mode change stores config event flag 0 = 1;
            // every refusal stores 0. Control returns either way.
            let accepted = self.game_mode.request(mode, &mut self.application, 0)
                == super::game_mode::ModeRequest::Accepted;
            interpreter.flags.set(0, accepted);
            // Step 5 is entered with state 1 (Triangle) or 2.
            self.application.field_game.step5_state = if mode == 3 { 1 } else { 2 };
            return Ok(());
        }

        // The kick branch needs a land collision class and playing motion 8
        // (low 24 bits). It returns before the clock message below is sent.
        if self.actors.get(id).is_some_and(|actor| {
            actor.collision_present
                && actor
                    .anim
                    .running()
                    .is_some_and(|clip| clip.index & 0x00ff_ffff == 8)
        }) {
            // Change map before the next test.
            self.application.field_game.change_map = true;
            // The kick's flag is config flag 0 | flag 99, false here after the
            // entry test.
            self.run_field_kick(assets, id, pad, false, Some(&mut *interpreter))?;
            return Ok(());
        }
        // Held word & 0x400 sends clock message 0xB, else 0xC, after the kick
        // branch.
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
        // From here the field game always reaches the tail map change unless
        // looking around starts a talk; the asset-missing returns below keep
        // that request.
        self.application.field_game.change_map = true;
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
        // The pad's polar pair, radius and angle (EE mul/add, sqrt.s, the 90
        // clamp, atan2f), each zero without the analog byte.
        let (angle, radius) = super::stick_rotate::stick_polar(pad.native_stick_position());
        let [look_x, look_z] = camera_look_xz(
            self.camera.position.as_array(),
            self.camera.target.as_array(),
        );
        let camera_yaw = field_camera_yaw(look_x, look_z);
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

        // A falling hero takes the same no-heading branch as neutral input,
        // with the posture freeze.
        let mut heading = intent;
        heading.heading_requested &= !falling;
        self.request_field_heading(id, heading, current_motion);
        // The two field-game timers count down.
        self.application.field_game.count_down(sync);
        let talk_started = self.run_actor_interaction(assets, id, pad, Some(&mut *interpreter))?;

        // The kick-start gate. With it passed but no kick motion, control still
        // skips to the rate tail and the frame keeps its own rate.
        let kick_gate = !talk_started
            && pad.connected
            && self.field_kick_pressed(pad)
            && !self
                .session_seed
                .as_ref()
                .is_some_and(|seed| seed.state.flags.get(892))
            && self
                .fade
                .get(0)
                .is_none_or(|fade| crate::fade::FadeEffect::working(fade) == 0)
            && self.application.field_game.kick_wait == 0.0;
        let kicked = self.run_field_kick(assets, id, pad, talk_started, Some(&mut *interpreter))?;
        // Mod feature `kh2-combo`: Jack's growth moves with a Keyblade, on
        // the kick's gate.
        if self.kh2_keyblade_equipped() {
            let allowed = !talk_started
                && !kicked
                && pad.connected
                && !self.field_has_modal_window()
                && !self
                    .session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(892))
                && self
                    .fade
                    .get(0)
                    .is_none_or(|fade| crate::fade::FadeEffect::working(fade) == 0)
                && self.application.field_game.kick_wait == 0.0;
            self.kh2_field_control(assets, id, pad, intent.yaw, radius, allowed)?;
        }
        if kicked {
            // Rate 1.0 and the posture freeze.
            if let Some(actor) = self.actors.get_mut(id) {
                actor.rotate.freeze_current();
            }
            intent.rate = 1.0;
        } else if self.kh2_field_busy() {
            // A KH2 air clip or landing plays at its own rate: the walk's
            // speed would end it early.
            intent.rate = 1.0;
        } else if talk_started {
            // Motion 1, group 0; the rate stays.
            self.animation.move_end_differ_bits(&mut self.actors, id);
            select_talk_stop(&mut intent);
        } else if !kick_gate {
            // A passed kick gate without a kick motion keeps the rate
            // select_intent left.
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
        // Mod feature `kh2-combo`: the walk or idle blends in once a KH2 clip
        // on Jack ends.
        let kh2_return = self.kh2_field_return_blend(id);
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
                    .or(kh2_return)
                    .or_else(|| previous_lasting.is_none().then_some(10.)),
            });
            actor.anim.set_play_speed(intent.rate);
        }
        self.change_field_zone(assets, id)?;
        // Change map unless looking around started a talk.
        self.application.field_game.change_map = !talk_started;
        Ok(())
    }

    fn change_field_zone(
        &mut self,
        assets: &mut dyn EventAssets,
        id: crate::actors::ActorId,
    ) -> io::Result<()> {
        // With a collision class, the land collision's second camera byte; one
        // other than slot 0's changes the background zone (0, zone, 0.0).
        if let Some(actor) = self.actors.get(id).filter(|actor| actor.collision_present) {
            let zone = (actor.floor.land_camera >> 8) as u8;
            if zone != self.map.visibility.zone(0) {
                self.map.visibility.change_zone(0, zone);
                // A shown type-1 "Zone" object also takes colour rate (1,1,1,1)
                // and its recompute, the slot-0 programmable colour store. Alpha
                // 0.0 sends a hidden one down the path that writes no colour.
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

    /// Runs between the step dispatch and the persons' actions. Above the 120%
    /// speed-up rate (Feather Earring), the hero's ground class receives one
    /// P_smoke01 request each time the smoke timer reaches `K - |velocity.xz|`;
    /// the ground effect emits it on the next frame.
    pub(crate) fn run_hero_speed_smoke(
        &mut self,
        sync: f32,
        interpreter: &Interpreter,
    ) -> io::Result<()> {
        // The character-class lookup (9900, 0, null, 0xff) resolves the abstraction.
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
        // The collision velocity with Y cleared, VU0 length (`vaddq.x` 0 + Q),
        // `c.le.s` 0; `neg.s` speed `add.s` base, `c.lt.s` timer < that, then
        // `add.s` the sync count.
        use crate::fall_control::ee;
        let speed = crate::vu0::add(
            0.0,
            crate::movement::length3([velocity[0], 0.0, velocity[2]]),
        );
        if ee::le(speed, 0.0) {
            return Ok(());
        }
        let base: f32 = match rate {
            190.. => 20.0,
            160.. => 18.0,
            _ => 24.0,
        };
        if ee::lt(self.hero_speed_smoke_timer, ee::add(ee::neg(speed), base)) {
            self.hero_speed_smoke_timer = ee::add(self.hero_speed_smoke_timer, sync);
            return Ok(());
        }
        self.hero_speed_smoke_timer = 0.0;
        // The request bit is set only through an allocated ground class.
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

/// The camera's look-at direction: column 2 of the camera's world matrix,
/// which the look-at build makes the normalized eye-to-target direction
/// (column 3 is the eye). The roll only turns columns 0 and 1, so column 2 is
/// `look_at_world`'s forward column for any roll. Returns its x and z. A
/// coincident eye and target (no direction to normalize) keeps the raw zero
/// difference.
pub(super) fn camera_look_xz(eye: [f32; 3], target: [f32; 3]) -> [f32; 2] {
    match crate::camera_runtime::look_at_world(eye, target, 0.0) {
        Ok(matrix) => [matrix[0][2], matrix[2][2]],
        Err(_) => [target[0] - eye[0], target[2] - eye[2]],
    }
}

/// fmodf(3pi/2 - atan2f(look.z, look.x), 2pi), plus 2pi when below zero.
fn field_camera_yaw(look_x: f32, look_z: f32) -> f32 {
    const THREE_HALF_PI: f32 = f32::from_bits(0x4096_cbe4);
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    let yaw = super::fall_ground::fmodf(
        ee::sub(THREE_HALF_PI, super::fall_ground::atan2f(look_z, look_x)),
        TAU,
    );
    if ee::lt(yaw, 0.0) {
        ee::add(yaw, TAU)
    } else {
        yaw
    }
}

fn select_talk_stop(intent: &mut FieldIntent) {
    intent.motion = 1;
    intent.group = 0;
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_control_runtime/tests.rs"]
mod tests;
