//! Retail field pad control in the CGame task after SceneAfter.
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
        sync: f32,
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

        // CGame::Run 385390..3853A8 runs no Step while Radi+0x1AC (the
        // pending game mode, ChangeGameMode 2C2F68) is nonzero.
        if self.game_mode.pending != 0 {
            return Ok(());
        }
        // CGame::Step5 383A90: after a camp request (+0x14 = 5) the next Run
        // that sees the mode over (Radi+0x1AC != 3 for state 1, != 4 for
        // state 2) calls PreLoad_PartyEquipment(true), sets Radi+0x176 bit5
        // and returns to Step2 (+0x18 = 0, +0x14 = 2). No Step2 that Run.
        if self.application.field_game.step5_state != 0 {
            let mode = if self.application.field_game.step5_state == 1 {
                3
            } else {
                4
            };
            if self.application.field_game.step5_state <= 2 && self.game_mode.pending != mode {
                // PreLoad_PartyEquipment(true) 3833E0 → PreLoad_PartyWeapons
                // 296490 (the equipment manager exists in the field).
                self.preload_field_party_weapons(assets)?;
                self.application.flags_176 |= 0x20;
                self.application.field_game.step5_state = 0;
            }
            return Ok(());
        }
        // CharacterControlByJoyPad 387EE0..387F2C: no character slot, config
        // flag 0 or 99, or CGame+0x34 bit0 returns at once. Bit0 is the
        // talk/action lock CheckAround sets (387DDC..387E00) and
        // RunPersonsAct rebuilds from the live mode 12/13 scripts
        // (38C0A8..38C0C8, 38C450..38C4EC): the port's `talk_action_running`.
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
        // Field Step3 raises Radi+0x176 bit3 after a settled map attachment.
        if self.map.displayed.is_some() && self.map.transition.is_none() {
            self.application.flags_176 |= 0x08;
        }

        // CharacterControlByJoyPad 387F78..387F9C: sp+0x140 is set when the
        // hero has a move class whose byte +0x1E4 is nonzero. That byte is
        // CCharacterFallControl (move+0x160) +0x84, the section ChangeSection
        // 2B24F4 stores: the hero is jumping or falling. It gates the camp
        // buttons (388008) and the heading request (3887D0).
        let falling = self
            .actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| fall.section != 0);

        // 387FE8..388044: new-press & 0x1800, Radi+0x176 bit3, not falling,
        // IsWorkingFade(0) == 0 and gpTalk+0xB5 == -1. No pending-mode test:
        // a busy ChangeGameMode refuses inside 2C2E50 after the SE and the
        // posture writes have run.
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
            // CRadiScene::ChangeGameMode 2C2E50: an accepted request stores
            // config event flag 0 = 1 (2C2F80..2C2F94); every refusal stores
            // it 0 (2C2E88, 2C2EE8, 2C2F38). 388150 returns either way.
            let accepted = self.game_mode.request(mode, &mut self.application, 0)
                == super::game_mode::ModeRequest::Accepted;
            interpreter.flags.set(0, accepted);
            // 3880C8 CGame+0x14 = 5; 388104/388148 +0x18 = 1 (Triangle) or 2.
            self.application.field_game.step5_state = if mode == 3 { 1 } else { 2 };
            return Ok(());
        }

        // 388158..388198: the kick branch needs GetCharaLandAtari 290810 (a
        // collision class) and motion +0xC0 & 0xFFFFFF == 8. It returns at
        // 388338 before the clock message below is sent.
        if self.actors.get(id).is_some_and(|actor| {
            actor.collision_present
                && actor
                    .anim
                    .running()
                    .is_some_and(|clip| clip.index & 0x00ff_ffff == 8)
        }) {
            // 3881A8..3881C8: ChangeMap before the +0x98 test.
            self.application.field_game.change_map = true;
            // KickProcess 387160's bool is flag 0 | flag 99 (388300..388334),
            // false here after the entry test.
            self.run_field_kick(assets, id, pad, false, Some(&mut *interpreter))?;
            return Ok(());
        }
        // 388340..38837C: held word (Radi+0x528) & 0x400 sends clock message
        // 0xB, else 0xC, after the kick branch.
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
        // From here retail always reaches the tail ChangeMap (388C10) unless
        // CheckAround starts a talk; the port's asset-missing returns below
        // keep that request.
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
        // 388428..3884AC read the ReadPad polar pair, pad+0x40 radius and
        // pad+0x30 angle (ReadPad 2BE190..2BE23C: EE mul/add, sqrt.s, the 90
        // clamp, atan2f 121678), each zero without the analog byte +0x5A.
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

        // 3887D0..3887E0: a falling hero (sp+0x140) takes the same
        // no-heading branch as neutral input, 3888A8's posture freeze.
        let mut heading = intent;
        heading.heading_requested &= !falling;
        self.request_field_heading(id, heading, current_motion);
        // 3888E8..388944: CGame+0x28, then +0x24, count down.
        self.application.field_game.count_down(sync);
        let talk_started = self.run_actor_interaction(assets, id, pad, Some(&mut *interpreter))?;

        // 3889E4..388A60: the kick-start gate. With it passed but no kick
        // motion (+0x334 → +0x10 bit1), 388A60 still branches to 388B80 and
        // the Run keeps its own rate.
        let kick_gate = !talk_started
            && pad.connected
            && pad.pressed & crate::pad::CROSS != 0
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
        if kicked {
            // 388A84..388AC8: f21 = 1.0 and the posture freeze, then 388B80.
            if let Some(actor) = self.actors.get_mut(id) {
                actor.rotate.freeze_current();
            }
            intent.rate = 1.0;
        } else if talk_started {
            // 388B70: motion 1, group 0; the rate stays.
            self.animation.move_end_differ_bits(&mut self.actors, id);
            select_talk_stop(&mut intent);
        } else if !kick_gate {
            // 388AD8..388B6C. A passed kick gate without a kick motion
            // (388A60 → 388B80) keeps the rate select_intent left.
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
        self.change_field_zone(assets, id)?;
        // 388C04..388C14: ChangeMap unless CheckAround started a talk.
        self.application.field_game.change_map = !talk_started;
        Ok(())
    }

    fn change_field_zone(
        &mut self,
        assets: &mut dyn EventAssets,
        id: crate::actors::ActorId,
    ) -> io::Result<()> {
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
        // CGame::HeroProcess (step1_01) 385D1C..385DC8: the collision
        // velocity +0x40 with Y cleared, VU0 length (`vaddq.x` 0 + Q),
        // `c.le.s` 0; `neg.s` speed `add.s` base, `c.lt.s` timer < that, then
        // `add.s` gfSyncCount (385E54).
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

/// CCamera::GetCameraLookAt 1B47C0: lanes 8, 0x18 and 0x28 of
/// CHierarchicalObject::GetMatrix 1B3E40 (camera +0x90), i.e. column 2.
/// MakeCameraMatrix 1B4E20 builds that matrix with MakeLookAtMatrix 1E8980,
/// whose column 2 is the normalized eye-to-target direction and whose column
/// 3 is the eye (+0x9C/+0xAC/+0xBC); the roll only turns columns 0 and 1, so
/// column 2 is `look_at_world`'s forward column for any roll. Returns its x and
/// z. A coincident eye and target (no direction to normalize) keeps the raw
/// zero difference.
pub(super) fn camera_look_xz(eye: [f32; 3], target: [f32; 3]) -> [f32; 2] {
    match crate::camera_runtime::look_at_world(eye, target, 0.0) {
        Ok(matrix) => [matrix[0][2], matrix[2][2]],
        Err(_) => [target[0] - eye[0], target[2] - eye[2]],
    }
}

/// CharacterControlByJoyPad 3883D0..388424: fmodf(3pi/2 - atan2f(look.z,
/// look.x), 2pi) (sub.s at 3883F8, fmodf 1216A8), plus 2pi (add.s 388420)
/// when below zero.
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
