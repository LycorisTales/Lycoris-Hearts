//! Mod feature `kh2-combo`: starting a combo motion on the action state.
use super::{ActionEffect, ActionParameters, ActionSource, ActionState, refused};
use std::io;

impl ActionState {
    /// Starts attack `id` now, playing battle motion `motion`: from idle as a new combo, or mid-swing as an
    /// accepted chain. The motion keeps action kind 4, so attack start/finish,
    /// the chain step and the results see an ordinary attack.
    pub fn kh2_start_attack(
        &mut self,
        id: u8,
        motion: u8,
        cancel: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.item_state != 0 || self.backstep_state != 0 {
            return Err(refused("item or back step in progress"));
        }
        if self.prohibit_attack {
            self.link_refusal = 1;
            return Err(refused("formation prohibits attack"));
        }
        let chaining = self.kind == 4;
        if !chaining && self.attack_phase != 0 {
            return Err(refused("an attack approach is running"));
        }
        // A chain blends like the combo branch does; a first hit uses the
        // transition's own compensation.
        let compensation = if chaining {
            source.compensation_frame(self.chain_step.wrapping_sub(1), self.chain_step)
        } else {
            -1.0
        };
        let mut effects = Vec::new();
        if !self.kh2_start(
            4,
            motion,
            compensation,
            cancel,
            parameters,
            source,
            &mut effects,
        ) {
            return Err(refused("attack motion cannot start"));
        }
        self.attack_index = id;
        self.attack_volty = false;
        self.chain_requested = false;
        self.combo_accept = false;
        if !chaining {
            effects.push(ActionEffect::SnapPosture);
        }
        Ok(effects)
    }

    /// Starts a defensive motion (roll, guard, block) once, as action kind 6:
    /// no attack bookkeeping, root motion moves the character.
    pub fn kh2_start_move(
        &mut self,
        motion: u8,
        cancel: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        // A cancel may cut a swing's tail; leaving the attack kind finishes it.
        let cutting_attack = cancel && self.kind == 4;
        if self.item_state != 0
            || self.backstep_state != 0
            || (self.attack_phase != 0 && !cutting_attack)
        {
            return Err(refused("another action is running"));
        }
        let mut effects = Vec::new();
        if !self.kh2_start(6, motion, -1.0, cancel, parameters, source, &mut effects) {
            return Err(refused("motion cannot start"));
        }
        Ok(effects)
    }

    /// Ends a defensive or landing move into idle, as its cancel window lets
    /// walking in.
    pub fn kh2_end_move(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.kind != 6 {
            return Err(refused("no move to end"));
        }
        let saved = (self.interrupt_kind_override, self.priority_floor);
        self.interrupt_kind_override = Some(1);
        self.priority_floor = None;
        let result = self.do_idle(false, parameters, source);
        self.interrupt_kind_override = saved.0;
        if result.is_err() {
            self.priority_floor = saved.1;
        }
        result
    }

    /// `start_motion`, letting a KH2 cancel window cut in as if from idle.
    #[allow(clippy::too_many_arguments)]
    fn kh2_start(
        &mut self,
        kind: u8,
        motion: u8,
        compensation: f32,
        cancel: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
        effects: &mut Vec<ActionEffect>,
    ) -> bool {
        let saved = (self.interrupt_kind_override, self.priority_floor);
        if cancel {
            self.interrupt_kind_override = Some(1);
            self.priority_floor = None;
        }
        let started = self.start_motion(kind, motion, compensation, parameters, source, effects);
        if cancel {
            self.interrupt_kind_override = saved.0;
            if !started {
                self.priority_floor = saved.1;
            }
        }
        started
    }
}
