//! The title's Enix-logo route after the game's own reset, from an event's GameMode 5
//! (field tag 3) or a game over (battle tag 4). The completed session remains
//! the title session, with the same absolute clocks.
use super::*;

pub(super) fn reset_picture_accepted(
    runtime_epoch: u64,
    presenter_epoch: u64,
    completed_tick: u64,
    receipt_tick: u64,
    uploaded_tick: Option<u64>,
    pending_paint: bool,
    preparation_pending: bool,
    first_picture_pending: bool,
) -> bool {
    runtime_epoch == presenter_epoch
        && completed_tick == receipt_tick
        && uploaded_tick == Some(receipt_tick)
        && !pending_paint
        && !preparation_pending
        && !first_picture_pending
}

/// The Lycoris splash covers the first title warm-up after a source is
/// attached, and only that one. Every later boot back to Init (the title's
/// idle loop to the Enix logo, a cancelled endpoint, Settings' return to
/// title) has faded to black and stays black until the logo. The game's own
/// reset masks the display the same way.
pub(super) fn startup_splash_visible(
    title_warmed_up: bool,
    native_title_reset_boot: bool,
    boot: BootState,
    boot_picture_deferred: bool,
) -> bool {
    !title_warmed_up
        && !native_title_reset_boot
        && (boot == BootState::Init || boot_picture_deferred)
}

/// A game reset from play always starts the Enix logo from the start. Only a
/// portable state captured during a reset's own logo/title boot (never in
/// field mode) keeps its restored Boot phase. A stale reset flag carried into
/// the field must not resume a title script straight past the logo.
pub(super) fn reset_restarts_boot(native_title_reset_boot: bool, field_mode: bool) -> bool {
    !native_title_reset_boot || field_mode
}

/// Whether the boot controller should still treat the title script as running.
/// After a game reset the kept session reads `Completed` (its old event
/// ended and title preparation is not a Run) until the first Run after the
/// host's `StartTitleAfterReset` starts script 256. That Run publishes
/// `Playing` before it clears the reset confirmation, so an unconsumed
/// confirmation bridges the gap; without it the boot would fade the new title
/// out and restart the logo.
pub(super) fn title_script_running(
    phase: &PlaybackPhase,
    native_title_reset_boot: bool,
    reset_receipt_pending: bool,
) -> bool {
    !matches!(
        phase,
        PlaybackPhase::Completed | PlaybackPhase::Failed { .. }
    ) || (native_title_reset_boot
        && reset_receipt_pending
        && !matches!(phase, PlaybackPhase::Failed { .. }))
}

impl Game {
    /// A logo overlays the already accepted reset picture. Its CPU cut and
    /// kept GPU history stay valid even though reporting hides that image.
    pub(super) fn native_reset_retained_cut(&self, target: u64) -> bool {
        self.native_title_reset_boot
            && self.runtime.as_ref().is_some_and(|runtime| {
                let status = runtime.game_status();
                status.native_title_reset.is_some_and(|receipt| {
                    receipt.tick == target
                        && status.tick.0 == target
                        && self.native_title_reset_consumed
                            == Some((status.epoch, receipt.requested_tick))
                })
            })
    }
    fn native_title_save_available(&self) -> Result<bool, String> {
        self.normal_save_store()
            .and_then(|store| store.list_slots())
            .map(|slots| {
                slots.iter().any(|slot| match slot {
                    lycoris_engine::normal_save::SlotStatus::Ready(slot) => {
                        (1..=99).contains(&slot.slot)
                    }
                    lycoris_engine::normal_save::SlotStatus::Damaged { slot, .. } => {
                        (1..=99).contains(slot)
                    }
                })
            })
            .map_err(|error| format!("Could not inspect saved games: {error}"))
    }

    pub(super) fn start_reset_title_script(&mut self) -> Result<(), String> {
        let save_available = self.native_title_save_available()?;
        let runtime = self
            .runtime
            .as_ref()
            .ok_or("native title reset lost its playback owner")?;
        runtime.send(TransportCommand::StartTitleAfterReset { save_available })?;
        self.native_title_reset_resume_start = false;
        Ok(())
    }

    /// Consume only the actually painted old-session cut. A CPU completion
    /// alone must not retire a queued game paint from that session.
    pub(super) fn poll_native_title_reset(&mut self) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let status = runtime.game_status();
        if status.native_reset_display_masked && !self.native_title_reset_boot {
            self.black = 1.0;
            self.fade = None;
        }
        let Some(receipt) = status.native_title_reset else {
            return;
        };
        let key = (status.epoch, receipt.requested_tick);
        if self.native_title_reset_consumed == Some(key) {
            if self.native_title_reset_resume_start
                && status.native_title_after_reset_prepared
                && !self.paused
                && !self.state_io.busy_for_settings()
            {
                if let Err(error) = self.start_reset_title_script() {
                    self.error = Some(error);
                }
            }
            return;
        }
        if self.state_io.busy_for_settings()
            || !reset_picture_accepted(
                status.epoch,
                self.presenter.epoch(),
                status.tick.0,
                receipt.tick,
                self.presenter.uploaded_tick(),
                self.presenter.picture_pending_paint(),
                status.preparation_pending,
                status.first_picture_pending.is_some(),
            )
        {
            return;
        }
        if !receipt.continues_through_logo() {
            self.error = Some(format!(
                "Returning to the title from game-mode tag {} needs the title screen's memory-card load route, which is not ported",
                receipt.game_mode_tag
            ));
            return;
        }
        if let Err(error) = self.presenter.retire_for_native_reset(
            self.window
                .as_ref()
                .map(|window| window.surface.render_state()),
        ) {
            self.error = Some(error);
            return;
        }
        self.native_title_reset_consumed = Some(key);
        // A portable save taken during the logo keeps its actual Boot phase.
        // A fresh fatal result starts the Enix logo, not `ReturnTitle`.
        if reset_restarts_boot(self.native_title_reset_boot, self.field_mode) {
            self.stop_motor_output(true);
            self.boot = BootController::default();
            self.logo_visible = false;
            self.black = 1.0;
            self.fade = None;
            self.endpoint = None;
            self.field_mode = false;
            self.smoke_field = false;
            self.title_flags_before_cleanup = None;
            self.title_resume_flags = None;
            self.deferred_boot_picture.clear();
            self.keyboard = 0;
            self.held_keys.clear();
            self.input_release_gate.block();
            self.pad = Ps2PadState::default();
            self.pad_delivery = PadDelivery::default();
            self.next_tick = Instant::now();
        } else {
            self.native_title_reset_resume_start = self.boot.state() == BootState::TitleScript;
        }
        self.native_title_reset_boot = true;
        self.title_picture_epoch = None;
        self.ui_redraw_pending = true;
        if let Some(runtime) = &self.runtime
            && let Err(error) = runtime.send(TransportCommand::PrepareTitleAfterReset)
        {
            self.error = Some(error);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/game_native_reset.rs"]
mod tests;
