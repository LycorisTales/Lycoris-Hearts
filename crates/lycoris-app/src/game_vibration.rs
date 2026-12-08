//! UI-side decision of whether vibration may run, sent only to the selected
//! controller. No simulation clock lives here.
use super::*;
use crate::settings_service::SettingsCaller;
use lycoris_input_windows::MotorOutput;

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
/// DualSense HD haptics: the selected pad's audio endpoint replaces its HID
/// rumble report. A failed open (Bluetooth, no endpoint, several pads) is
/// retried slowly, and output falls back to nothing rather than to rumble,
/// because rumble reports would disable the haptics the user chose.
#[derive(Default)]
pub(super) struct HapticRoute {
    output: Option<lycoris_input_windows::HapticOutput>,
    retry_after: Option<std::time::Instant>,
    pub(super) status: Option<String>,
    /// Whether the game's world sounds reach the actuators: the same
    /// condition as the motors.
    sound_gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl HapticRoute {
    const RETRY: std::time::Duration = std::time::Duration::from_secs(3);
    fn ensure(&mut self) -> bool {
        if self.output.is_some() {
            return true;
        }
        let now = std::time::Instant::now();
        if self.retry_after.is_some_and(|after| now < after) {
            return false;
        }
        // The world-sound share of the game's sound, read as it plays.
        let gate = std::sync::Arc::clone(&self.sound_gate);
        let sound: lycoris_input_windows::haptics::SoundSource =
            Box::new(move |out, rate, lead| {
                if gate.load(std::sync::atomic::Ordering::Acquire) {
                    lycoris_audio::haptic_tap::HapticTap::shared().read(out, rate, lead);
                } else {
                    out.fill([0.0; 2]);
                }
            });
        match lycoris_input_windows::HapticOutput::open(sound) {
            Ok(output) => {
                // Hand the actuators back from any earlier rumble report.
                match lycoris_input_windows::arm_dualsense_haptics() {
                    Ok(armed) => eprintln!("haptics: {} open, {armed} pad(s) armed", output.name),
                    Err(error) => {
                        eprintln!("haptics: {} open, arming failed: {error}", output.name)
                    }
                }
                self.status = Some(format!("HD Haptics on {}", output.name));
                self.output = Some(output);
                self.retry_after = None;
                true
            }
            Err(error) => {
                let status = error.to_string();
                if self.status.as_deref() != Some(status.as_str()) {
                    eprintln!("haptics: DualSense HD Haptics unavailable: {status}");
                }
                self.status = Some(status);
                self.retry_after = Some(now + Self::RETRY);
                false
            }
        }
    }
    fn set(&self, output: MotorOutput, strength: u8, feel: lycoris_engine::vibration::MotorFeel) {
        use lycoris_engine::vibration::MotorSource;
        use lycoris_input_windows::haptics::HapticProfile;
        if let Some(haptics) = &self.output {
            haptics.set(lycoris_input_windows::haptics::HapticTarget {
                large: (output.low_frequency >> 8) as u8,
                small: output.high_frequency != 0,
                strength: f32::from(strength) / 100.0,
                profile: match feel.source {
                    MotorSource::None => HapticProfile::Plain,
                    MotorSource::Character => HapticProfile::Character,
                    MotorSource::Background => HapticProfile::Background,
                    MotorSource::Script => HapticProfile::Script,
                    MotorSource::Direct => HapticProfile::Direct,
                },
                balance: f32::from(feel.balance) / 127.0,
            });
        }
    }
    fn gate_sound(&self, open: bool) {
        self.sound_gate
            .store(open, std::sync::atomic::Ordering::Release);
    }
    fn close(&mut self) {
        self.output = None;
        self.retry_after = None;
    }
}
/// Choosing vibration On buzzes inside the menu (motor 0, 10 frames, strength
/// 192). Host Settings pauses the game, so the host plays that buzz itself and
/// the close applies the option without repeating it.
#[derive(Default)]
pub(super) struct VibrationPreview {
    last: Option<bool>,
    until: Option<std::time::Instant>,
}
const PREVIEW: std::time::Duration = std::time::Duration::from_micros(166_667);
fn map_motors(pair: lycoris_engine::vibration::MotorPair) -> MotorOutput {
    MotorOutput {
        low_frequency: u16::from(pair.large) * 257,
        high_frequency: if pair.small { u16::MAX } else { 0 },
    }
}
impl Game {
    pub(super) fn stop_motor_output(&mut self, retire: bool) {
        self.haptics.set(MotorOutput::ZERO, 0, Default::default());
        // A pad pulled mid-write fails here; that is not a player-facing error.
        if let Some(manager) = &mut self.controllers
            && let Err(error) = manager.stop_motors()
        {
            eprintln!("controller.motor_stop_failed: {error}");
        }
        if retire {
            self.motor_gate.retire();
        } else {
            self.motor_gate.mute();
        }
    }
    /// The selected pad is a DualSense and the user chose HD Haptics.
    fn haptics_selected(&self) -> bool {
        self.settings.dualsense_feedback == crate::game_settings::DualSenseFeedback::Haptics
            && self
                .settings
                .selected_device
                .as_ref()
                .and_then(|id| self.devices.iter().find(|device| &device.id == id))
                .is_some_and(|device| device.kind == lycoris_input_windows::DeviceKind::DualSense)
    }
    pub(super) fn sync_motor_output(&mut self) {
        self.sync_game_motor_output();
        self.sync_vibration_preview();
    }
    fn sync_vibration_preview(&mut self) {
        let draft = self
            .settings_session
            .as_ref()
            .filter(|_| self.native_vibration_available())
            .map(|session| session.draft.game.vibration);
        let now = std::time::Instant::now();
        // Closing Settings ends the buzz now rather than zeroing whatever
        // the resumed game writes a few frames later.
        if draft.is_none() && self.vibration_preview.until.take().is_some() {
            self.play_preview(MotorOutput::ZERO);
        }
        if draft == Some(true) && self.vibration_preview.last == Some(false) {
            self.vibration_preview.until = Some(now + PREVIEW);
            self.play_preview(MotorOutput {
                low_frequency: 192 * 257,
                high_frequency: 0,
            });
        }
        self.vibration_preview.last = draft;
        if self
            .vibration_preview
            .until
            .is_some_and(|until| now >= until)
        {
            self.vibration_preview.until = None;
            self.play_preview(MotorOutput::ZERO);
        }
    }
    fn play_preview(&mut self, output: MotorOutput) {
        if self.haptics_selected() && self.haptics.ensure() {
            // The game plays this buzz as a direct sequence.
            let feel = lycoris_engine::vibration::MotorFeel {
                source: lycoris_engine::vibration::MotorSource::Direct,
                balance: 0,
            };
            self.haptics
                .set(output, self.settings.haptic_strength, feel);
        } else if let Some(manager) = &mut self.controllers
            && manager.motor_capability().rumble()
            && let Err(error) = manager.set_motors(output)
        {
            eprintln!("controller.motor_preview_failed: {error}");
        }
    }
    fn sync_game_motor_output(&mut self) {
        let haptics_selected = self.haptics_selected();
        if let Some(manager) = &mut self.controllers {
            manager.set_hid_rumble(!haptics_selected);
        }
        let haptics = if haptics_selected {
            self.haptics.ensure()
        } else {
            self.haptics.close();
            false
        };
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
        let feel = publication.map(|p| p.feel).unwrap_or_default();
        let eligible = (self.focused || self.settings.background_input)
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
            && (haptics
                || self
                    .controllers
                    .as_ref()
                    .is_some_and(|m| m.motor_capability().rumble()))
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
        if haptics {
            // World sounds follow the motors' condition and the game's own
            // Vibration option.
            self.haptics.gate_sound(
                eligible
                    && status
                        .as_ref()
                        .and_then(|s| s.native_vibration)
                        .unwrap_or(false),
            );
            if decision.zero_first {
                self.haptics.set(MotorOutput::ZERO, 0, Default::default());
            }
            if let Some(output) = decision.submit {
                self.haptics
                    .set(output, self.settings.haptic_strength, feel);
            }
            return;
        }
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
            eprintln!("controller.motor_write_failed: {error}");
        }
    }
    /// The config menu serves both the camp and the new-game setup. Its
    /// vibration row is never gated by the pad, so a missing motor device
    /// only affects output, not the option.
    pub(super) fn native_vibration_available(&self) -> bool {
        self.settings_session
            .as_ref()
            .is_some_and(|session| session.caller() == SettingsCaller::NewGame)
            || (self.camp_settings_request.is_some()
                && self
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.game_status().native_vibration.is_some()))
    }
    /// Why HD Haptics are chosen but silent, for the Settings row.
    pub(super) fn haptics_unavailable(&self) -> Option<&str> {
        (self.haptics_selected() && self.haptics.output.is_none())
            .then(|| self.haptics.status.as_deref().unwrap_or("not opened yet"))
    }
    pub(super) fn rumble_device_selected(&self) -> bool {
        (self.haptics_selected() && self.haptics.output.is_some())
            || self
                .controllers
                .as_ref()
                .is_some_and(|m| m.motor_capability().rumble())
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
            feel: Default::default(),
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
