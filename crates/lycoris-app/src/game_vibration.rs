//! UI-owned eligibility and selected-endpoint fencing. No simulation clock lives here.
use super::*;
use lycoris_input_windows::{MotorCapability, MotorOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MotorDomain {
    installation: u64,
    generation: u64,
    epoch: u64,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MotorDecision {
    zero_first: bool,
    submit: Option<MotorOutput>,
}
#[derive(Debug, Default)]
pub(super) struct MotorGate {
    domain: Option<MotorDomain>,
    latest_tick: Option<u64>,
    submitted: Option<(u64, lycoris_engine::vibration::MotorPair, u64)>,
    zeroed: bool,
}
impl MotorGate {
    fn decide(
        &mut self,
        domain: Option<MotorDomain>,
        publication: Option<crate::simulation_worker::MotorPublication>,
        eligible: bool,
        endpoint_revision: u64,
    ) -> MotorDecision {
        let changed = self.domain != domain;
        if changed {
            self.domain = domain;
            self.latest_tick = None;
            self.submitted = None;
            self.zeroed = false;
        }
        let admitted = publication.filter(|p| {
            eligible
                && p.eligible
                && domain.is_some_and(|d| d.generation == p.generation.0 && d.epoch == p.epoch)
                && self
                    .latest_tick
                    .is_none_or(|tick| p.completed_tick.0 >= tick)
        });
        let Some(publication) = admitted else {
            self.submitted = None;
            let zero_first = !self.zeroed;
            self.zeroed = true;
            return MotorDecision {
                zero_first,
                submit: None,
            };
        };
        let tick = publication.completed_tick.0;
        self.latest_tick = Some(tick);
        let identity = (tick, publication.pair, endpoint_revision);
        if self.submitted == Some(identity) {
            return MotorDecision::default();
        }
        let zero_first = changed
            || self
                .submitted
                .is_some_and(|(_, _, revision)| revision != endpoint_revision);
        self.submitted = Some(identity);
        self.zeroed = publication.pair == lycoris_engine::vibration::MotorPair::default();
        MotorDecision {
            zero_first,
            submit: Some(map_motors(publication.pair)),
        }
    }
    fn mute(&mut self) {
        self.submitted = None;
        self.zeroed = true;
    }
    fn retire(&mut self) {
        *self = Self {
            zeroed: true,
            ..Self::default()
        };
    }
    fn failed(&mut self) {
        self.submitted = None;
        self.zeroed = false;
    }
}
fn map_motors(pair: lycoris_engine::vibration::MotorPair) -> MotorOutput {
    MotorOutput {
        low_frequency: u16::from(pair.large) * 257,
        high_frequency: if pair.small { u16::MAX } else { 0 },
    }
}
impl Game {
    pub(super) fn stop_motor_output(&mut self, retire: bool) {
        if let Some(manager) = &mut self.controllers {
            if let Err(error) = manager.stop_motors() {
                self.controller_error = Some(error.to_string());
            }
        }
        if retire {
            self.motor_gate.retire();
        } else {
            self.motor_gate.mute();
        }
    }
    pub(super) fn sync_motor_output(&mut self) {
        let status = self
            .runtime
            .as_ref()
            .map(cutscene_view::PlaybackRuntime::game_status);
        let domain = status.as_ref().map(|s| MotorDomain {
            installation: self.runtime_generation,
            generation: s.generation.0,
            epoch: s.epoch,
        });
        let publication = status.as_ref().and_then(|s| s.motor_publication);
        let eligible = self.focused
            && !self.paused
            && self.error.is_none()
            && self.settings_session.is_none()
            && self.settings_finishing.is_none()
            && self.settings_completion.is_none()
            && !self.state_io.busy_for_settings()
            && !self.state_io.automatic_snapshot_pending()
            && self.pending_source_setup.is_none()
            && self.deferred_boot_picture.is_empty()
            && self.title_load_menu.is_none()
            && self.field_save_menu.is_none()
            && self
                .controllers
                .as_ref()
                .is_some_and(|m| m.motor_capability() == MotorCapability::XInputTwoMotor)
            && status.as_ref().is_some_and(|s| {
                s.phase == PlaybackPhase::Playing
                    && s.unsupported_pause.is_none()
                    && !s.preparation_pending
                    && s.first_picture_pending.is_none()
            });
        let revision = self
            .controllers
            .as_ref()
            .map_or(0, InputManager::motor_endpoint_revision);
        let decision = self
            .motor_gate
            .decide(domain, publication, eligible, revision);
        let Some(manager) = &mut self.controllers else {
            return;
        };
        let result = (|| {
            if decision.zero_first {
                manager.stop_motors()?;
            }
            if let Some(output) = decision.submit {
                manager.set_motors(output)?;
            }
            Ok::<_, lycoris_input_windows::InputError>(())
        })();
        if let Err(error) = result {
            self.motor_gate.failed();
            self.controller_error = Some(error.to_string());
        }
    }
    pub(super) fn native_vibration_available(&self) -> bool {
        self.camp_settings_request.is_some()
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.game_status().native_vibration.is_some())
            && self
                .controllers
                .as_ref()
                .is_some_and(|m| m.motor_capability() == MotorCapability::XInputTwoMotor)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use lycoris_core::{SessionGeneration, Tick};
    fn domain(installation: u64, epoch: u64) -> MotorDomain {
        MotorDomain {
            installation,
            generation: 1,
            epoch,
        }
    }
    fn pair(epoch: u64, tick: u64, large: u8) -> crate::simulation_worker::MotorPublication {
        crate::simulation_worker::MotorPublication {
            generation: SessionGeneration(1),
            epoch,
            completed_tick: Tick(tick),
            pair: lycoris_engine::vibration::MotorPair {
                small: false,
                large,
            },
            eligible: true,
        }
    }
    #[test]
    fn epoch_focus_seek_and_same_tick_reconnect_fence_output() {
        let mut gate = MotorGate::default();
        let output = map_motors(pair(1, 10, 200).pair);
        assert_eq!(
            output,
            MotorOutput {
                low_frequency: 51400,
                high_frequency: 0
            }
        );
        assert_eq!(
            gate.decide(Some(domain(1, 1)), Some(pair(1, 10, 200)), true, 1),
            MotorDecision {
                zero_first: true,
                submit: Some(output)
            }
        );
        assert_eq!(
            gate.decide(Some(domain(1, 1)), Some(pair(1, 10, 200)), true, 1),
            MotorDecision::default()
        );
        assert!(gate.decide(Some(domain(1, 1)), None, false, 1).zero_first);
        assert_eq!(
            gate.decide(Some(domain(1, 1)), Some(pair(1, 10, 200)), true, 1)
                .submit,
            Some(output)
        );
        assert!(
            gate.decide(Some(domain(1, 1)), Some(pair(1, 9, 255)), true, 1)
                .submit
                .is_none()
        );
        assert_eq!(
            gate.decide(Some(domain(1, 1)), Some(pair(1, 10, 200)), true, 2)
                .submit,
            Some(output)
        );
        assert!(
            gate.decide(Some(domain(1, 2)), Some(pair(1, 11, 255)), true, 2)
                .zero_first
        );
        assert!(
            gate.decide(Some(domain(1, 2)), Some(pair(1, 11, 255)), true, 2)
                .submit
                .is_none()
        );
        assert_eq!(
            gate.decide(Some(domain(1, 2)), Some(pair(2, 0, 192)), true, 2)
                .submit,
            Some(MotorOutput {
                low_frequency: 49344,
                high_frequency: 0
            })
        );
        gate.retire();
        assert!(
            gate.decide(Some(domain(2, 2)), Some(pair(1, 10, 255)), true, 2)
                .submit
                .is_none()
        );
        assert!(gate.decide(None, None, false, 2).zero_first);
    }
}
