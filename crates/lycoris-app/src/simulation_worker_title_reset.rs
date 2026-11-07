//! Host preparation for the source Reset1 title route. The running session,
//! audio lane, logical clock and ownership epoch remain the same.
use super::*;

impl Worker {
    pub(super) fn publish_native_title_reset_status(&self) {
        let receipt = self
            .session
            .as_ref()
            .and_then(PlaybackSession::native_title_reset);
        let prepared = self
            .session
            .as_ref()
            .is_some_and(PlaybackSession::native_title_after_reset_prepared);
        let masked = self
            .session
            .as_ref()
            .is_some_and(PlaybackSession::native_reset_display_masked);
        self.update(|status| {
            status.native_title_reset = receipt;
            status.native_title_after_reset_prepared = prepared;
            status.native_reset_display_masked = masked;
        });
    }

    pub(super) fn prepare_native_reset_title(&mut self) {
        self.outside_the_run_window();
        self.playing = false;
        self.step_budget = 0;
        self.resync = true;
        if let Some(audio) = self.audio.control.as_ref() {
            audio.pause();
        }
        self.preparing_native_title = true;
        self.update(|status| status.preparation_pending = true);
        self.set_phase(PlaybackPhase::Preparing);
        self.poll_native_title_preparation();
    }

    pub(super) fn poll_native_title_preparation(&mut self) {
        if !self.preparing_native_title {
            return;
        }
        let result = self
            .session
            .as_mut()
            .ok_or_else(|| io::Error::other("native Reset1 has no retained session"))
            .and_then(PlaybackSession::prepare_native_title_after_reset);
        match result {
            Ok(()) => {
                self.preparing_native_title = false;
                self.resync = true;
                self.publish_native_title_reset_status();
                self.update(|status| status.preparation_pending = false);
                // Source warming is not a Run or title-script startup.
                self.set_phase(PlaybackPhase::Completed);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => {
                self.preparing_native_title = false;
                self.update(|status| status.preparation_pending = false);
                self.set_phase(PlaybackPhase::Failed {
                    message: error.to_string(),
                });
            }
        }
    }

    pub(super) fn start_native_reset_title(&mut self, save_available: bool) -> bool {
        self.outside_the_run_window();
        let result = self
            .session
            .as_mut()
            .ok_or_else(|| io::Error::other("native Reset1 has no retained session"))
            .and_then(|session| session.start_native_title_after_reset(save_available));
        match result {
            Ok(()) => {
                // The old field EOF is not an audio terminal boundary. The
                // genuine reset publications already stopped its old sounds.
                self.finish_audio_on_completion = false;
                self.native_title_admission_pending = true;
                self.update(|status| status.finished = false);
                true
            }
            Err(error) => {
                self.set_phase(PlaybackPhase::Failed {
                    message: error.to_string(),
                });
                false
            }
        }
    }
}
