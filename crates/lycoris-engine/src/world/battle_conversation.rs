//! Native battle conversation operations over the existing script, RMF,
//! audio and bust-up owners. No disc reads or invented completion receipts.
use super::*;
use crate::combat::{
    conversation::{
        ConversationFrame, ConversationHost, ConversationManager, SpeakerFacts,
        overlaps_forbidden_area,
    },
    runtime::{BattleEffect, BattlePhase, BattleReply},
};
use crate::interpreter::Interpreter;

fn absent(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

struct ConversationBridge<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    interpreter: Option<&'a mut Interpreter>,
    random: Option<&'a mut crate::rng::EngineRandom>,
}

impl ConversationBridge<'_> {
    fn identity(&self, speaker: ActorId) -> Option<crate::message::SpeakerEntry> {
        let actor = self.world.actors.get(speaker)?;
        Some(crate::message::SpeakerEntry {
            character: actor.number as u16,
            variant: actor.packed as u16,
        })
    }
    /// Radi+164 +830, the current hero's character number.
    fn current_character(&self) -> u32 {
        self.world
            .session_seed
            .as_ref()
            .map_or(u32::from(self.world.policy.current_character), |seed| {
                u32::from(seed.state.config.current_character())
            })
    }
}

impl ConversationHost for ConversationBridge<'_> {
    fn speaker(&self, actor: ActorId) -> Option<SpeakerFacts> {
        let character = self.world.battle.character(actor)?;
        Some(SpeakerFacts {
            team: character.team,
            attached: self
                .world
                .battle
                .plugins
                .get(&actor)
                .is_some_and(|plugin| plugin.attached),
            // Base Action300.GetProhibitConversationMode (USA39F290)
            // always returns1; only Standard301 reads its private byte2CF.
            prohibit_mode: if self.world.battle.plugins.get(&actor)?.ids[2] == 0x301 {
                character.action.prohibit_conversation
            } else {
                1
            },
            action_status: character.action.public_status(),
            ailment: character.ailment,
            hp_percent: character.hp_percent(),
            tactics_starting: character.action.tactic.is_some(),
            fake_death: character.action.fake_death,
            targeting_non_effect: self
                .world
                .battle
                .characters
                .iter()
                .filter(|candidate| !candidate.effect && candidate.target == Some(actor))
                .count(),
            last_bustup_base_signal: character.action.last_bustup_base_signal,
            current_hero: character.order.character == self.current_character()
                && character.order.instance as u8 == 0,
        })
    }
    fn team_zero_non_effect(&self) -> Vec<ActorId> {
        self.world
            .battle
            .characters
            .iter()
            .filter(|character| character.team == 0 && !character.effect)
            .map(|character| character.actor)
            .collect()
    }
    fn random(&mut self, upper: u32) -> io::Result<u32> {
        if let Some(random) = self.random.as_deref_mut() {
            return Ok(random.draw_modulo(upper));
        }
        Ok(self
            .interpreter
            .as_mut()
            .ok_or_else(|| absent("battle conversation requires the shared script RNG"))?
            .random
            .draw_modulo(upper))
    }
    fn forbidden_area(&self) -> io::Result<bool> {
        let Some(hero) = self
            .world
            .battle
            .characters
            .iter()
            .find(|character| character.controlled_hero)
        else {
            return Ok(false);
        };
        let camera =
            self.world.camera_system.frame.as_ref().ok_or_else(|| {
                absent("battle conversation projection has no actual camera frame")
            })?;
        let draw = self
            .world
            .global_visual
            .native_dimensions()
            .ok_or_else(|| {
                absent(
                    "battle conversation projection has no source-qualified native draw dimensions",
                )
            })?
            .draw
            .map(f32::from);
        for id in [Some(hero.actor), hero.target].into_iter().flatten() {
            let actor = self
                .world
                .actors
                .get(id)
                .ok_or_else(|| absent("battle conversation projection actor was deleted"))?;
            // USA3BCAB0: native object+20, with an actual null object becoming
            // zero. Actor placement is not substituted for a missing object.
            let position = actor
                .display_world
                .map_or([0.0; 3], |world| world.position.as_array());
            let height = actor
                .collision_present
                .then_some(actor.camera_walk)
                .flatten()
                .map_or(0.0, |volume| volume.height);
            let raised = [position[0], position[1] - 0.5 * height, position[2]];
            if overlaps_forbidden_area([
                project_native_point(camera, position, draw)?,
                project_native_point(camera, raised, draw)?,
            ]) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn rmf_exit(&mut self) -> io::Result<()> {
        self.world.release_talk_window(self.assets);
        self.world.sync_talk_window_owner();
        Ok(())
    }
    fn start_script(&mut self, speaker: ActorId, id: u16) -> io::Result<Option<usize>> {
        let identity = self
            .identity(speaker)
            .ok_or_else(|| absent("battle conversation script speaker is absent"))?;
        let interpreter = self
            .interpreter
            .as_deref_mut()
            .ok_or_else(|| absent("battle conversation script has no interpreter owner"))?;
        let outcome = interpreter.set_script_number(
            &mut WorldHost {
                world: self.world,
                assets: self.assets,
            },
            13,
            0,
            identity.character,
            identity.variant,
            0.0,
        )?;
        if let Some(index) = outcome.slot
            && index < crate::interpreter::SLOT_COUNT
            && let Some(slot) = interpreter.slot_mut(index)
            && slot.live()
        {
            slot.values.local[0] = u32::from(id);
        }
        Ok(outcome.slot)
    }
    fn script_live(&self, speaker: ActorId, slot: usize) -> bool {
        let Some(identity) = self.identity(speaker) else {
            return false;
        };
        self.interpreter.as_ref().is_some_and(|interpreter| {
            interpreter.slots().iter().skip(slot).any(|candidate| {
                candidate.live()
                    && candidate.mode() == 13
                    && candidate.script_number == 0
                    && candidate.defaults.character == identity.character
                    && candidate.defaults.variant == identity.variant
            })
        })
    }
    fn stop_script(&mut self, slot: usize) -> io::Result<()> {
        let interpreter = self
            .interpreter
            .as_deref_mut()
            .ok_or_else(|| absent("battle conversation stop has no interpreter owner"))?;
        if interpreter.slot(slot).is_some_and(|slot| slot.mode() == 13) {
            interpreter.stop_script_slot(
                &mut WorldHost {
                    world: self.world,
                    assets: self.assets,
                },
                slot,
            )?;
        }
        Ok(())
    }
    fn display_portrait(&mut self, speaker: ActorId, flags: u8, fade: f32) -> io::Result<()> {
        let identity = self
            .identity(speaker)
            .ok_or_else(|| absent("battle portrait speaker is absent"))?;
        // CreateClone USA28A564 draws the clone's flares from the shared
        // stream when the tree is cloned.
        let random = self
            .interpreter
            .as_deref_mut()
            .map(|interpreter| &mut interpreter.random);
        let clone = self.world.attach_bustup_clone(identity, 0, flags, random);
        if self.world.messages.bustup.disp(
            self.world.tick,
            identity,
            0,
            1,
            flags,
            fade,
            0x3bcf90,
            clone,
        ) {
            self.world.battle.presentation.conversation_fence_in();
        }
        if let Some(clone) = self
            .world
            .messages
            .bustup
            .search(identity)
            .and_then(|(_, bustup)| bustup.clone)
        {
            for id in self.world.auto_rate_targets(clone, true, false) {
                if let Some(actor) = self.world.actors.get_mut(id) {
                    actor.auto_rate.play_transparency(0, 1, 0.0, None, 1.0);
                    actor.auto_rate.play_colour_rate(14, 1, 0.0, None, [1.0; 3]);
                }
            }
        }
        self.world.drain_bustup_clones();
        Ok(())
    }
    fn erase_portrait(&mut self, speaker: ActorId, fade: f32) -> io::Result<()> {
        if let Some(identity) = self.identity(speaker)
            && let Some((index, _)) = self.world.messages.bustup.search(identity)
        {
            self.world.messages.bustup.erase_start(index, 0.0, fade);
        }
        // USA3BD8AC requests FenceOut even if BustupSearch returned null.
        self.world.battle.presentation.conversation_fence_out(fade);
        Ok(())
    }
    fn portrait_exists(&self, speaker: ActorId) -> bool {
        self.identity(speaker)
            .is_some_and(|identity| self.world.messages.bustup.search(identity).is_some())
    }
}

/// TransPers(false), resident USA0x30B0F0: camera projection followed by
/// subtraction of GS2048 and logical640x480 scaling by the actual draw buffer.
/// Native does not cull negative view Z before the rectangle comparison.
pub(super) fn project_native_point(
    camera: &crate::camera_runtime::CameraFrame,
    point: [f32; 3],
    draw: [f32; 2],
) -> io::Result<[f32; 2]> {
    project_native_point_with_scale(camera, point, draw, 1.0)
}

/// TransPers(true) supplies CPrimitiveGroup+118 as horizontal_scale.
pub(super) fn project_native_point_with_scale(
    camera: &crate::camera_runtime::CameraFrame,
    point: [f32; 3],
    draw: [f32; 2],
    horizontal_scale: f32,
) -> io::Result<[f32; 2]> {
    if draw.iter().any(|value| !value.is_finite() || *value <= 0.0)
        || !horizontal_scale.is_finite()
        || horizontal_scale <= 0.0
    {
        return Err(absent(
            "battle conversation draw buffer dimensions are unqualified",
        ));
    }
    let view: [f32; 3] = std::array::from_fn(|row| {
        let translation = -((camera.world[0][row] * camera.world[0][3]
            + camera.world[1][row] * camera.world[1][3])
            + camera.world[2][row] * camera.world[2][3]);
        ((camera.world[0][row] * point[0] + camera.world[1][row] * point[1])
            + camera.world[2][row] * point[2])
            + translation
    });
    if view.iter().any(|value| !value.is_finite())
        || [
            camera.scale_x,
            camera.scale_y,
            camera.shake_3f0,
            camera.shake_3f4,
        ]
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err(absent(
            "battle conversation projection has a non-finite view point",
        ));
    }
    // TransPers30B220 invokes VU0 entry0 (USA327328..60): transform the
    // homogeneous point, DIV Q=1/w, then MULq. DIV saturates at signed
    // zero/denormal w. Preserve GS2048 inside the numerator: cancelling it
    // algebraically before division gives the wrong point when view Z is zero.
    let reciprocal = native_projection_reciprocal(view[2]);
    // True-path30B258/28C computes width/(drawWidth*+118) before the
    // bounded EE multiply30B370. Dividing an already saturated X afterward
    // both changes rounding and reintroduces infinity in SixteenNine.
    let factors = [
        native_projection_bound(640.0 / native_projection_mul(draw[0], horizontal_scale)),
        native_projection_bound(480.0 / draw[1]),
    ];
    let projected = std::array::from_fn(|axis| {
        let scale = [camera.scale_x, camera.scale_y][axis];
        let shake = [camera.shake_3f0, camera.shake_3f4][axis];
        let numerator = native_projection_bound(
            native_projection_mul(view[axis], scale)
                + native_projection_mul(view[2], 2048.0 - shake),
        );
        native_projection_mul(
            native_projection_bound(native_projection_mul(numerator, reciprocal) - 2048.0),
            factors[axis],
        )
    });
    if projected.iter().any(|value| !value.is_finite()) {
        return Err(absent(
            "battle conversation projection exceeds native finite coordinates",
        ));
    }
    Ok(projected)
}

// EE/VU use finite saturation and flush exponent-zero inputs. Keep this
// local to the native screen projection; it does not alter the PC renderer.
// USA VU0 DIV327348, MULq327358; PCSX2 VUops.cpp _vuDIV/vuDouble.
pub(super) fn native_projection_bound(value: f32) -> f32 {
    if value.is_infinite() {
        f32::MAX.copysign(value)
    } else if value.is_subnormal() {
        0.0f32.copysign(value)
    } else {
        value
    }
}
pub(super) fn native_projection_mul(a: f32, b: f32) -> f32 {
    native_projection_bound(native_projection_bound(a) * native_projection_bound(b))
}
pub(super) fn native_projection_reciprocal(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 == 0 {
        f32::MAX.copysign(value)
    } else {
        native_projection_bound(1.0 / value)
    }
}

impl World {
    fn with_battle_conversation<T>(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        action: impl FnOnce(&mut ConversationManager, &mut ConversationBridge<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut manager = std::mem::take(&mut self.battle.conversation);
        let result = action(
            &mut manager,
            &mut ConversationBridge {
                world: self,
                assets,
                interpreter,
                random: None,
            },
        );
        self.battle.conversation = manager;
        result
    }

    pub(crate) fn battle_request_conversation(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        speaker: ActorId,
        id: u16,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            manager.add_request(host, speaker, id).map(|_| ())
        })
    }

    pub(crate) fn battle_delete_showing_conversation(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        forced: bool,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            manager.delete_showing(host, forced)
        })
    }

    pub(crate) fn battle_clear_banter(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            manager.delete_all(host)
        })
    }

    /// Parameter MakeVoice executes AddRequest immediately on the shared RNG.
    /// This does not start a script; a later Conversation::Run owns that call.
    pub(crate) fn battle_request_conversation_with_random(
        &mut self,
        assets: &mut dyn EventAssets,
        speaker: ActorId,
        id: u16,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        let mut manager = std::mem::take(&mut self.battle.conversation);
        let result = manager
            .add_request(
                &mut ConversationBridge {
                    world: self,
                    assets,
                    interpreter: None,
                    random: Some(random),
                },
                speaker,
                id,
            )
            .map(|_| ());
        self.battle.conversation = manager;
        result
    }

    pub(crate) fn battle_conversation_showing_time(&self) -> f32 {
        self.battle.conversation.showing_time
    }

    /// USA396B70..396C24 withdraws the four waiting reply IDs on the issuer's
    /// same-team list before inserting the actual authored order line.
    pub(crate) fn battle_tactics_announcement(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        sender: ActorId,
        line: u16,
    ) -> io::Result<i32> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            let Some(team) = host
                .world
                .battle
                .character(sender)
                .map(|character| character.team)
            else {
                return Ok(-1);
            };
            let recipients: Vec<_> = host
                .world
                .battle
                .characters
                .iter()
                .filter(|character| team != 15 && character.team == team)
                .map(|character| character.actor)
                .collect();
            for recipient in recipients {
                for id in [0xcc, 0xca, 0xda, 0xcb] {
                    manager.delete_waiting(host, recipient, id)?;
                }
            }
            manager.add_request(host, sender, line)
        })
    }

    pub(crate) fn battle_cancel_tactics_announcement(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        sender: ActorId,
        line: u16,
    ) -> io::Result<()> {
        self.battle_delete_waiting_conversation(assets, interpreter, sender, line)
    }

    /// ExecuteTactics interrupts a showing order line before inserting the
    /// selected recipient's actual reply. Other showing conversations keep
    /// their native priority and interruption policy.
    pub(crate) fn battle_tactics_reply(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        sender: ActorId,
        line: u16,
    ) -> io::Result<i32> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            if manager.showing().is_some_and(|request| {
                crate::combat::conversation::ConversationParam::tactics(request.id)
            }) {
                manager.delete_showing(host, false)?;
            }
            manager.add_request(host, sender, line)
        })
    }

    pub(crate) fn battle_tactics_reply_eligible(
        &mut self,
        assets: &mut dyn EventAssets,
        recipient: ActorId,
    ) -> io::Result<bool> {
        let frame = ConversationFrame {
            tactics_window_open: self.battle.presentation.tactics_window_open(),
            ..ConversationFrame::default()
        };
        let manager = std::mem::take(&mut self.battle.conversation);
        let result = manager.can_show(
            &ConversationBridge {
                world: self,
                assets,
                interpreter: None,
                random: None,
            },
            &crate::combat::conversation::ConversationRequest {
                speaker: recipient,
                id: 0xcc,
                script_slot: None,
                waiting: true,
                portrait_countdown: 0,
            },
            frame,
        );
        self.battle.conversation = manager;
        result
    }
    pub(crate) fn battle_conversation_character_deleted(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        speaker: ActorId,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            manager.character_deleted(host, speaker)
        })
    }
    /// USA DoExDieForce chooses one team0, non-effect, non-hero member for D1.
    pub(crate) fn battle_party_down_conversation(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            let eligible: Vec<_> = host
                .world
                .battle
                .characters
                .iter()
                .filter(|character| {
                    character.team == 0 && !character.effect && !character.controlled_hero
                })
                .map(|character| character.actor)
                .collect();
            if !eligible.is_empty() {
                let index = host.random(eligible.len() as u32)? as usize;
                manager.add_request(host, eligible[index], 0xd1)?;
            }
            Ok(())
        })
    }
    pub(crate) fn battle_delete_waiting_conversation(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        speaker: ActorId,
        id: u16,
    ) -> io::Result<()> {
        self.with_battle_conversation(assets, interpreter, |manager, host| {
            manager.delete_waiting(host, speaker, id)
        })
    }

    pub(crate) fn battle_conversation_lifecycle_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        effect: &BattleEffect,
        sync: f32,
    ) -> io::Result<Option<BattleReply>> {
        match *effect {
            BattleEffect::SetConversationEnding(ending) => {
                self.battle.conversation.set_ending(ending)
            }
            BattleEffect::DeleteConversationRequests => {
                self.with_battle_conversation(assets, interpreter, |manager, host| {
                    manager.delete_all(host)
                })?;
            }
            BattleEffect::BattleWinMessage(subject) => {
                if let Some(speaker) = subject.and_then(|id| self.battle.identity(id)) {
                    let elapsed = self.battle.elapsed;
                    self.with_battle_conversation(assets, interpreter, |manager, host| {
                        manager.add_win_message(host, speaker, elapsed).map(|_| ())
                    })?;
                }
            }
            BattleEffect::RunConversation => {
                let phase = self
                    .battle
                    .observed_phase
                    .or_else(|| self.battle.runtime.as_ref().map(|runtime| runtime.phase()));
                let frame = ConversationFrame {
                    sync,
                    paused: self.in_game_pause.holds_simulation(),
                    tactics_list_open: self.battle.presentation.tactics_list_open(),
                    tactics_window_open: self.battle.presentation.tactics_window_open(),
                    formation_pause: self
                        .battle
                        .formations
                        .managers
                        .iter()
                        .any(|manager| manager.pause_active),
                    camp_active: self.application.task_readiness(3) == 4,
                    volty_break: matches!(
                        phase,
                        Some(
                            BattlePhase::VoltyBreakStart
                                | BattlePhase::VoltyBreakLoop
                                | BattlePhase::VoltyBreakEnd
                        )
                    ),
                    battle_loop: phase == Some(BattlePhase::BattleLoop),
                    battle_elapsed: self.battle.elapsed,
                };
                self.with_battle_conversation(assets, interpreter, |manager, host| {
                    manager.process(host, frame)
                })?;
            }
            BattleEffect::LoadBattleVoice { character, slot } => {
                // LoadBattleVoiceFile USA2DE740 stores number+10000; instance
                // selects the speaker, never the character's bank alias.
                if slot >= 7 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "battle voice native slot exceeds six",
                    ));
                }
                let alias = character.number.wrapping_add(10000);
                self.battle.sources.voices.insert(slot, character);
                if self.audio.battle_bank_aliases[usize::from(slot)] != Some(alias) {
                    if self.audio_requests.len() >= self.limits.audio_requests {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "battle voice publication budget exceeded",
                        ));
                    }
                    let request = AudioRequestKind::LoadBank {
                        slot: i32::from(slot) + 1,
                        alias,
                    };
                    if !self.audio.apply(&request) {
                        return Err(absent("battle voice bank request has no audio owner"));
                    }
                    self.push_audio_request(request);
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(BattleReply::Done))
    }
}
