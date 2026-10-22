//! Same-MainLoop continuation of ResetParameter(reason1) (USA and Japan).
//! Immutable sources warm while the host runs the native Enix-logo route.
//! OpeningTitleInit383800 admits script256 at the next recorded real Run;
//! it never republishes an initial picture or replaces the running clocks.
use super::*;
use crate::{
    boot::{TITLE_MAP, TITLE_SCRIPT},
    world::{application::TaskArtifact, application_reset::TitleResetReceipt},
};

#[derive(Clone)]
pub(super) struct PreparedResetTitle {
    requested_tick: u64,
    tasks: [TaskArtifact; 3],
    script: Arc<[u8]>,
}

impl PlaybackSession {
    /// Prepare title resources without changing the completed World or Tick.
    /// The app's logo/fade owner can wait for this genuine source admission.
    pub fn prepare_native_title_after_reset(&mut self) -> io::Result<()> {
        self.resolve_deferred_digest();
        let receipt = self.world.native_title_reset().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "there is no unconsumed native title reset",
            )
        })?;
        if !receipt.continues_through_logo() {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "SC03",
                format!(
                    "native title continuation covers Reset1's Enix-logo route; reason {} with game-mode tag {} is CTitle's MemoryCardLoadField route",
                    receipt.reason, receipt.game_mode_tag
                ),
                self.tick().0,
            )
            .into_error());
        }
        if self
            .prepared_reset_title
            .as_ref()
            .is_some_and(|prepared| prepared.requested_tick == receipt.requested_tick)
        {
            return Ok(());
        }
        if !self.assets.prepare_map_load(u32::from(TITLE_MAP))? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "native title map990 is still preparing",
            ));
        }
        let mut task = |number| {
            self.assets.prepare_process_task(number)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("native title task{number} source is unavailable"),
                )
            })
        };
        let tasks = [task(1)?, task(3)?, task(2)?];
        let script = self
            .assets
            .map_script(u32::from(TITLE_MAP), u32::from(TITLE_SCRIPT))?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "native title map990 script256 is unavailable",
                )
            })?;
        Script::parse_slice(&script, self.interpreter.limits.script_bytes, 65535)?;
        self.prepared_reset_title = Some(PreparedResetTitle {
            requested_tick: receipt.requested_tick,
            tasks,
            script,
        });
        Ok(())
    }

    /// Host-observed save availability is admitted with OpeningTitleInit.
    /// This latch is journaled at the following Run for seek/portable replay.
    pub fn start_native_title_after_reset(&mut self, save_available: bool) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.pending_title_after_reset.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native title admission is already pending",
            ));
        }
        self.prepare_native_title_after_reset()?;
        self.pending_title_after_reset = Some(save_available);
        Ok(())
    }

    pub fn native_title_after_reset_prepared(&self) -> bool {
        self.world.native_title_reset().is_some_and(|receipt| {
            self.prepared_reset_title
                .as_ref()
                .is_some_and(|prepared| prepared.requested_tick == receipt.requested_tick)
        })
    }

    pub fn native_reset_display_masked(&self) -> bool {
        self.world
            .application
            .reset
            .is_some_and(|reset| reset.display_masked && reset.title_started_tick.is_none())
    }

    pub(super) fn recorded_title_after_reset(&self, tick: u64) -> Option<bool> {
        (self.transcript_replay || self.silent || self.replaying_recorded_inputs)
            .then(|| {
                self.movie_boundaries
                    .binary_search_by_key(&tick, |record| record.tick)
                    .ok()
                    .and_then(|index| self.movie_boundaries[index].title_after_reset)
            })
            .flatten()
    }

    pub(super) fn has_recorded_title_continuation(&self) -> bool {
        self.world.native_title_reset().is_some()
            && self
                .recorded_title_after_reset(self.tick().0.saturating_add(1))
                .is_some()
    }

    pub(super) fn admit_native_title_after_reset(
        &mut self,
        save_available: bool,
    ) -> io::Result<()> {
        self.prepare_native_title_after_reset()?;
        let PreparedResetTitle {
            tasks: [title, camp, field],
            script,
            ..
        } = self
            .prepared_reset_title
            .as_ref()
            .ok_or_else(|| {
                io::Error::other("native reset title resources disappeared after preparation")
            })?
            .clone();
        let receipt: TitleResetReceipt = self.world.native_title_reset().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "there is no unconsumed native title reset",
            )
        })?;
        let title_row = self
            .world
            .application
            .records
            .iter()
            .position(|row| row.number == 1 && row.status == 1);
        if title_row.is_none()
            || self
                .world
                .application
                .records
                .iter()
                .any(|row| row.status != 0 && row.number != 1)
        {
            return Err(io::Error::other(
                "native reset title task registration was displaced",
            ));
        }
        // CTitle.TitleInit383FB8 preloads Camp3(flags2), then field2(flags3).
        if self.world.application.set_process_task(3, 2).is_none()
            || self.world.application.set_process_task(2, 3).is_none()
        {
            return Err(io::Error::other(
                "native title preload registration refused",
            ));
        }
        let start_tick = self
            .tick()
            .0
            .checked_add(1)
            .ok_or_else(|| io::Error::other("native title tick overflow"))?;
        self.world.set_tick(start_tick);
        self.world
            .enter_native_title_map(self.assets.as_mut(), u32::from(TITLE_MAP))?;
        if !self.world.install_title_application_task(title)
            || !self.world.publish_camp_application_artifact(camp)
            || !self.world.application.publish_artifact(field)
            || !self.world.application.publish_source_loaded(2)
        {
            return Err(io::Error::other(
                "native title task/preload publication refused",
            ));
        }
        self.interpreter.flags.set(928, save_available);
        let outcome = self.interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut self.world,
                assets: self.assets.as_mut(),
            },
            script,
            3,
            u32::from(TITLE_SCRIPT),
            0,
            0,
            0.0,
        )?;
        if outcome.failed && !outcome.completed_during_install {
            return Err(io::Error::other(
                "native OpeningTitleInit script256 admission failed",
            ));
        }
        let reset = self
            .world
            .application
            .reset
            .as_mut()
            .ok_or_else(|| io::Error::other("native title reset owner disappeared"))?;
        if reset.receipt != Some(receipt) {
            return Err(io::Error::other(
                "native title receipt changed during admission",
            ));
        }
        reset.title_started_tick = Some(start_tick);
        reset.display_masked = false;
        self.state = SessionState::Running;
        self.collect_visual_map_dependencies();
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/session_title_reset.rs"]
mod tests;
