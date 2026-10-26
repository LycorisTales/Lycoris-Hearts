//! Native window0F: an ordinary MODEL1/slot3 actor, not a generated digit sprite.
use super::*;
use crate::{
    combat::countdown::{self, CountdownState, CountdownWindow},
    commands::actor_semantics::{ActorRef, Call},
    complement::AnimationRequest,
    interpreter::Interpreter,
};

impl World {
    pub(super) fn battle_window_message_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        number: u16,
        message: u32,
    ) -> io::Result<i32> {
        // Window 4's Start finishes a showing banter line through the script
        // owner (analysis winInit 3E1B70 -> DeleteShowing 3BDA20).
        let result = match number {
            countdown::WINDOW => self.battle_countdown_window_message(assets, interpreter, message),
            4 => self.battle_analysis_window_message_with_scripts(assets, interpreter, message),
            _ => return self.battle_window_message(number, message),
        };
        self.window_list_changed();
        result
    }

    pub(super) fn battle_countdown_script_command(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.messages.last_opcode = Some(0x1b);
        let dispatch = crate::message::WindowDispatch::decode(command, self.slot_defaults)?;
        for send in dispatch.sends() {
            let existed = self.battle.presentation.countdown.is_some();
            // OnSetParameter ignores its pointer and parameter kind entirely.
            self.battle_window_message_with_scripts(
                assets,
                Some(interpreter),
                countdown::WINDOW,
                send.message as u32,
            )?;
            let writes_value = match send.message {
                1 => !existed && self.battle.presentation.countdown.is_some(),
                5 | 13 => true,
                _ => !existed,
            };
            if writes_value {
                interpreter
                    .values
                    .set(18, self.messages.obi_window_result as u32, None);
            }
        }
        self.talk.stats.requests_applied = self.talk.stats.requests_applied.saturating_add(1);
        self.executed();
        Ok(())
    }

    fn countdown_reply(&mut self, value: i32) {
        self.messages.obi_window_result = value;
        self.messages.windows.result = value;
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.global_values[18] = value as u32;
        }
    }

    pub(super) fn battle_countdown_window_message(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        message: u32,
    ) -> io::Result<i32> {
        if message == 1 {
            // StartWindowProcess3019F0 uses IsOverlayRunning(4,true).
            // An existing process is returned before that constructor gate.
            if self.battle.presentation.countdown.is_some()
                || self.application.task_readiness(4) != 4
            {
                return Ok(0);
            }
            self.battle.presentation.countdown = Some(CountdownWindow::default());
            self.countdown_reply(0);
            return Ok(1);
        }
        let Some(mut window) = self.battle.presentation.countdown.take() else {
            // Common SendMessage301348 writes R18=-1 only for absent non-Start.
            self.countdown_reply(-1);
            return Ok(0);
        };
        let result = (|| {
            if message == 2 {
                self.delete_battle_countdown_actor(assets, interpreter, &mut window)?;
                return Ok(1);
            }
            match message {
                3 | 4 => {
                    let shown = message == 3;
                    if let Some(id) = self.actors.find(countdown::CHARACTER, window.variant)
                        && let Some(actor) = self.actors.get_mut(id)
                    {
                        // OnShow/OnHide changes character+0A and the current
                        // model's no-render flag; it does not halt the motion.
                        actor.render.no_render = !shown;
                    }
                    window.show(shown);
                }
                5 => self.countdown_reply(0),
                7 => window.set_parameter(),
                8 => window.stop(true),
                9 => window.stop(false),
                11 => window.frame_in(),
                // Command1B / PushWindowStatus supplies native parameter-kind1.
                13 => self.countdown_reply(window.status()),
                _ => return Ok(0),
            }
            Ok(1)
        })();
        if message != 2 || result.is_err() {
            self.battle.presentation.countdown = Some(window);
        }
        result
    }

    fn delete_battle_countdown_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        window: &mut CountdownWindow,
    ) -> io::Result<()> {
        // Delete3F1460 returns immediately at state0. In particular, native
        // AttachData failure clears the state before requesting facade deletion.
        if window.state != CountdownState::Dormant {
            if let Some(id) = self.actors.find(countdown::CHARACTER, window.variant) {
                self.remove_actor_with_scripts(assets, interpreter, id)?;
            }
            window.deleted();
        }
        Ok(())
    }

    /// Called exactly once at the ordinary Message stage. Global value30 was
    /// written by the preceding BattleMain pass; this owner never advances it.
    pub(crate) fn run_battle_countdown_window(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(mut window) = self.battle.presentation.countdown.take() else {
            return Ok(());
        };
        let result = self.run_battle_countdown_state(assets, interpreter, &mut window);
        match result {
            Ok(true) => {
                if let Err(error) =
                    self.delete_battle_countdown_actor(assets, Some(interpreter), &mut window)
                {
                    self.battle.presentation.countdown = Some(window);
                    return Err(error);
                }
                self.window_list_changed();
                Ok(())
            }
            result => {
                self.battle.presentation.countdown = Some(window);
                result.map(|_| ())
            }
        }
    }

    fn run_battle_countdown_state(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        window: &mut CountdownWindow,
    ) -> io::Result<bool> {
        match window.state {
            CountdownState::Dormant => {}
            CountdownState::Create => {
                window.variant =
                    self.actors
                        .empty_variant(countdown::CHARACTER, window.variant, 255)?;
                let origin = RequestOrigin {
                    tick: self.tick,
                    slot: 0,
                    mode: 0,
                    script: 0,
                };
                let mut created = None;
                if !self.apply_call_with_scripts(
                    assets,
                    origin,
                    0x20,
                    Call::CreateCharacter {
                        number: countdown::CHARACTER,
                        variant: window.variant,
                        mask: 255,
                    },
                    &mut created,
                    None,
                    Some(interpreter),
                )? {
                    window.state = CountdownState::Dormant;
                    return Ok(true);
                }
                let id = created.ok_or_else(|| {
                    io::Error::other("countdown creation succeeded without its actor")
                })?;
                let reference = ActorRef {
                    index: id.index,
                    number: countdown::CHARACTER,
                    variant: window.variant,
                };
                for call in [
                    Call::SetCharaCollisionAttribute {
                        actor: reference,
                        mask: u32::MAX,
                        value: 0,
                    },
                    Call::SetCharacterAttribute {
                        actor: reference,
                        index: 2,
                        value: 0,
                    },
                ] {
                    self.apply_call_with_scripts(
                        assets,
                        origin,
                        0x20,
                        call,
                        &mut created,
                        None,
                        Some(interpreter),
                    )?;
                }
                if self.load_shared_actor_model_with_scripts(
                    assets,
                    Some(interpreter),
                    id,
                    countdown::MODEL,
                    0,
                    false,
                )? < 0
                    || !self.load_shared_actor_animation_with_scripts(
                        assets,
                        Some(interpreter),
                        id,
                        3,
                        countdown::ANIMATION,
                    )?
                {
                    return Ok(true);
                }
                window.state = CountdownState::Load;
            }
            CountdownState::Load => {
                // Stop and a missing FrameIn both wait without destruction.
                if window.stopped() || !window.framing() {
                    return Ok(false);
                }
                let id = self.actors.find(countdown::CHARACTER, window.variant);
                if let Some(actor) = id.and_then(|id| self.actors.get(id)) {
                    let action = self
                        .action_bindings
                        .get(&actor.id)
                        .is_some_and(|b| b.pending);
                    if (actor.shared_model_load.unwrap_or(0) | if action { 2 } else { 0 }) & 0x3ff
                        != 0
                    {
                        return Ok(false);
                    }
                }
                let Some(id) = id else {
                    window.state = CountdownState::Dormant;
                    return Ok(true);
                };
                // Load3F17EC passes no-render=0 without reading shown bit0.
                // A Hide issued before creation changes only facade status;
                // native attachment does not reapply that earlier Hide.
                if !self.attach_actor_model_handler_with_scripts(
                    assets,
                    Some(interpreter),
                    id,
                    false,
                )? {
                    // Native AttachData returns -1 for null/already-attached.
                    window.state = CountdownState::Dormant;
                    return Ok(true);
                }
                let actor = self
                    .actors
                    .get_mut(id)
                    .ok_or_else(|| io::Error::other("countdown attached actor disappeared"))?;
                // EzLasting(0,0,0) precedes SwitchMotionDirect even when the
                // selected slot's authored motion is absent.
                actor.animation.field_lasting = None;
                let present = match actor.animation.loaded_sources[3].as_ref() {
                    Some(source) => {
                        let table = lycoris_formats::kods::Kods::parse(source, 0)?;
                        table.count > 2 && table.internal_address(2)?.is_some()
                    }
                    None => false,
                };
                if present {
                    self.animation.park_direct(
                        &mut self.actors,
                        id,
                        AnimationRequest {
                            slot: 3,
                            index: 1,
                            behaviour: 1,
                            repeats: 0,
                            play_speed: 1.0,
                            ..Default::default()
                        },
                    );
                }
                if let Some(actor) = self.actors.get_mut(id)
                    && actor.fall.is_some()
                {
                    // Native MovePosition(kind1) passes the two supplied
                    // vectors directly to AutoRate, not the current root pose.
                    actor
                        .movement
                        .move_position([0.0, 100.0, 0.0], [0.0; 3], 15.0, 1.0);
                }
                window.state = CountdownState::Run;
            }
            CountdownState::Run => {
                let Some(id) = self.actors.find(countdown::CHARACTER, window.variant) else {
                    window.state = CountdownState::Finish;
                    return Ok(false);
                };
                if let Some(actor) = self.actors.get_mut(id)
                    && actor.anim.data_attached()
                {
                    actor.animation.halt_flags_90 = u8::from(window.stopped());
                    if !window.stopped() {
                        actor.anim.request_frame(CountdownWindow::frame(
                            interpreter.values.global[countdown::VALUE],
                        ));
                    }
                }
            }
            CountdownState::Finish => return Ok(true),
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_countdown.rs"]
mod tests;
