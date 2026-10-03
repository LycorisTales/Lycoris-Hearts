//! Source-qualified music work at explicit session boundaries.
use super::*;
use crate::bgm_service::{
    BgmBarrierKind, BgmCreditJournal, BgmCreditKind, BgmCreditSpan, BgmDispatch, BgmRunCommit,
    BgmServicePort,
};
use std::sync::Arc;

impl PlaybackSession {
    pub fn bgm_service_port(&self) -> Option<Arc<dyn BgmServicePort>> {
        self.bgm_service.clone()
    }

    /// Physical attachment identity is independent of the saved session lineage.
    pub fn bgm_attachment(&self) -> u64 {
        self.bgm_attachment
    }

    /// Show the current entry state without rewinding or reattaching its
    /// independent music owner. No script, Run or audio clock advances.
    pub fn publish_initial_picture(&mut self) -> io::Result<SeekReport> {
        if self.tick().0 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry picture requires tick zero",
            ));
        }
        self.refresh_initial_checkpoint();
        self.history.retire();
        let held_cut = self.world.bgm_work.clone();
        // The base picture digest describes the entry before held credits;
        // bgm_current_digest appends the exact saved held source head once.
        if let Some(origin) = self
            .checkpoints
            .nearest_at_or_before(0)
            .and_then(|checkpoint| checkpoint.world.bgm_work.as_ref())
        {
            self.world.bgm_work = Some(origin.clone());
        }
        let result: io::Result<()> = (|| {
            let initial_report = RunReport {
                tick: 0,
                active: self.interpreter.active_slots(),
                ..RunReport::default()
            };
            self.world
                .refresh_camp_presentations(Some(&self.interpreter.flags))?;
            self.world
                .restore_background_globals(self.assets.as_mut())?;
            self.world
                .validate_background_environment(self.assets.as_mut())?;
            let snapshot = self.publish(0.0, &initial_report, None)?;
            let pending_audio = snapshot.audio.requests.clone();
            let digest = self
                .interpreter
                .signal_digest(self.world.seeded_digest(snapshot.digest()));
            self.world.audio_requests = pending_audio;
            self.history.append(snapshot).map_err(|error| {
                io::Error::other(format!("initial picture publication refused: {error:?}"))
            })?;
            self.last_digest = digest;
            self.bgm_last_run_credit = 0;
            Ok(())
        })();
        self.world.bgm_work = held_cut;
        result?;
        Ok(SeekReport {
            target: Tick(0),
            from: Tick(0),
            replayed: 0,
            digest: self.bgm_current_digest(),
            generation: self.generation,
        })
    }

    /// Arm the exact attachment that the next checkpoint restore will consume.
    /// The host uses this before arming its canonical audio reconstruction.
    pub fn reserve_bgm_attachment(&mut self) -> io::Result<u64> {
        if self.bgm_service.is_none() {
            return Ok(0);
        }
        self.freeze_bgm_for_host()?;
        if let Some(attachment) = self.bgm_reserved_attachment {
            return Ok(attachment);
        }
        let attachment = self
            .bgm_attachment
            .checked_add(1)
            .ok_or_else(|| io::Error::other("BGM attachment epoch overflow"))?;
        self.bgm_reserved_attachment = Some(attachment);
        Ok(attachment)
    }

    fn has_pending_host_inputs(&self) -> bool {
        self.pending_movie_input != MovieInput::default()
            || self.pending_movie_feedback.is_some()
            || self.pending_pad_state.is_some()
            || self.pending_dissolve_capture.is_some()
            || self.pending_wide_display.is_some()
            || self.pending_dialogue_mode.is_some()
            || self.pending_settings_completion.is_some()
            || !self.pending_window_inputs.is_empty()
            || !self.pending_save_load_events.is_empty()
            || self.pending_normal_save
            || self.pending_native_save.is_some()
    }

    fn replaying_bgm_history(&self) -> bool {
        self.transcript_replay
            || self.silent
            || (self.replaying_recorded_inputs
                && !self.has_pending_host_inputs()
                && !self.bgm_branch_pending)
    }

    pub(super) fn prepare_and_stage_bgm_run(&mut self) -> io::Result<()> {
        let Some(port) = self.bgm_service.clone() else {
            return Ok(());
        };
        self.bgm_branch_pending = !self.transcript_replay
            && !self.silent
            && self.replaying_recorded_inputs
            && self.has_pending_host_inputs();
        // Immutable preparation is allowed to block. The independent held
        // service still owns its last accepted head during this entire scope.
        let mut prepared = Vec::new();
        for music in port.prepared_demands()? {
            let admission = self.assets.prepare_bgm_source(music)?.ok_or_else(|| {
                self.bgm_dependency(format!("BGM source {music} has no qualified preparation"))
            })?;
            prepared.push(admission);
        }
        self.replay_bgm_held_credits()?;
        let base = port.freeze(BgmBarrierKind::Run)?;
        self.bgm_run_base = Some(base.clone());
        // The immutable cache is not readiness. Only this joined boundary
        // makes a newly prepared admission eligible for the ordinary credit.
        for admission in prepared {
            port.bind_prepared(admission)?;
        }
        let tick = self
            .tick()
            .0
            .checked_add(1)
            .ok_or_else(|| io::Error::other("BGM Run tick overflow"))?;
        let credit = base.clock().next(BgmCreditKind::BeforeRun, tick)?;
        if let Some(recorded) = &self.bgm_replay_credits
            && self.replaying_bgm_history()
            && recorded.credit(credit.serial) != Some(credit)
        {
            if self.transcript_replay || (self.silent && recorded.credit(credit.serial).is_some()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "BGM replay lacks the exact next ordinary clock credit",
                ));
            }
            // An in-process continuation may pass the recorded tip or admit
            // new held time. That forks the clock; a cold transcript cannot.
            self.bgm_branch_pending = true;
        }
        let staged = port
            .stage_before_run(credit)
            .map_err(|error| match port.failure() {
                Some(reason) => {
                    self.bgm_dependency(format!("native music source service: {reason}"))
                }
                None => error,
            })?;
        self.world.bgm_work = Some(staged.candidate.clone());
        self.bgm_staged_run = Some(staged);
        self.bgm_control_step = None;
        let callbacks = &self.bgm_staged_run.as_ref().unwrap().candidate.callbacks;
        if let Some(reason) = callbacks.iter().find_map(|row| match &row.kind {
            crate::bgm_control::BgmReceiptKind::Unsupported { reason } => Some(reason.clone()),
            _ => None,
        }) {
            return Err(self.bgm_dependency(format!("native music source: {reason}")));
        }
        if let Some(controller) = self.world.audio.native_bgm.as_mut() {
            controller
                .observe(callbacks)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        }
        Ok(())
    }

    pub(super) fn run_native_bgm_sound(&mut self, sync: f32) -> io::Result<()> {
        let Some(cut) = &self.world.bgm_work else {
            return Ok(());
        };
        let boundary = cut.source_boundary(self.world.tick());
        // Native CRadiSound samples the selected WorldClock counter at Sound,
        // after this Run's clock/script writers. It is an input to this call;
        // WorldClock retains and hashes the source rather than a cached sample.
        let selected_clock_word = self.world.map.world_clock.current() as u32;
        if let Some(controller) = self.world.audio.native_bgm.as_mut() {
            self.bgm_control_step = Some(
                controller
                    .run_sound_with_clock(sync, boundary, selected_clock_word)
                    .map_err(|error| {
                        self.bgm_dependency(format!("native Sound dependency: {error}"))
                    })?,
            );
            self.world.mirror_native_bgm_control();
        }
        Ok(())
    }

    pub(super) fn commit_native_bgm_run(
        &mut self,
        audio: &mut crate::world::AudioPublication,
    ) -> io::Result<()> {
        let Some(port) = self.bgm_service.clone() else {
            return Ok(());
        };
        let staged = self
            .bgm_staged_run
            .as_ref()
            .ok_or_else(|| io::Error::other("native BGM Run has no staged credit"))?;
        let step = match self.bgm_control_step.take() {
            Some(step) => step,
            None => self
                .world
                .audio
                .native_bgm
                .as_mut()
                .ok_or_else(|| io::Error::other("native BGM control owner is absent"))?
                .take_step(),
        };
        let committed = port.commit_run(BgmRunCommit {
            from: staged.from,
            ee_tick: self.world.tick(),
            controller: step.snapshot,
            consumed_receipt: staged
                .candidate
                .callbacks
                .last()
                .map_or(staged.candidate.consumed_receipt, |row| row.serial),
            commands: step.commands.into(),
            effects: step.effects.into(),
        })?;
        self.bgm_last_run_credit = committed.frozen.cut.accepted_credit;
        self.world.bgm_work = Some(committed.frozen);
        if let Some(sink) = &self.bgm_replay_sink
            && let Err(error) = sink(&committed.batch)
        {
            // Physical reconstruction refusal cannot roll back a committed
            // logical Run. The enclosing seek/replay transaction handles it.
            self.bgm_replay_delivery_error = Some(error.to_string());
        }
        audio.bgm_dispatch = BgmDispatch::NativeCommitted(committed.batch);
        // Publication copied the controller after Sound. The full source head
        // is folded separately by World's seeded digest before checkpointing.
        audio.state = self.world.audio.clone();
        self.bgm_staged_run = None;
        if self.bgm_branch_pending {
            self.bgm_replay_credits = None;
            self.bgm_branch_pending = false;
        }
        Ok(())
    }

    pub(super) fn finish_native_bgm_run(&mut self) -> io::Result<()> {
        if let (Some(port), Some(cut)) = (&self.bgm_service, &self.world.bgm_work)
            && let Err(error) = port.resume(cut.cut)
        {
            // The Run, digest and checkpoint already committed. Return that
            // accepted outcome and refuse only the next boundary; reporting a
            // failed Run here would invite a duplicate simulation retry.
            let reason = error.to_string();
            self.bgm_host_error = Some(reason.clone());
            self.halt_for_accuracy(crate::accuracy::UnsupportedBehavior::new(
                "SC17",
                format!("BGM service resume after committed Run: {reason}"),
                self.tick().0,
            ));
        }
        self.bgm_run_base = None;
        Ok(())
    }

    pub fn bgm_service_failure(&self) -> Option<&str> {
        self.bgm_host_error.as_deref()
    }

    pub(super) fn abort_native_bgm_run(&mut self) -> io::Result<()> {
        if let (Some(port), Some(base)) = (&self.bgm_service, self.bgm_run_base.take()) {
            port.abort_run(base.cut)?;
            self.world.bgm_work = Some(base);
        }
        self.bgm_staged_run = None;
        self.bgm_control_step = None;
        self.bgm_branch_pending = false;
        Ok(())
    }

    pub(super) fn bgm_dependency(&self, detail: String) -> io::Error {
        crate::accuracy::UnsupportedBehavior::new("SC17", detail, self.tick().0.saturating_add(1))
            .into_error()
    }

    pub(super) fn export_bgm_credits(&self) -> Vec<BgmCreditSpan> {
        // The port's immutable accepted journal contains this absorbed prefix;
        // failure is an invariant violation handled by the checked exporter.
        let Some(cut) = &self.world.bgm_work else {
            return Vec::new();
        };
        self.bgm_service
            .as_ref()
            .expect("a retained native BGM cut has a service owner")
            .journal_through(cut.cut.accepted_credit)
            .expect("an absorbed BGM cut belongs to the retained accepted journal")
    }

    pub(super) fn install_bgm_replay_credits(
        &mut self,
        spans: &[BgmCreditSpan],
        target: u64,
    ) -> io::Result<()> {
        let journal = BgmCreditJournal::from_spans(spans.to_vec(), target)?;
        if self.bgm_service.is_none() && !spans.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "saved native BGM has no qualified local provider",
            ));
        }
        self.bgm_replay_credits = self.bgm_service.as_ref().map(|_| journal);
        Ok(())
    }

    pub(super) fn replay_bgm_held_credits(&mut self) -> io::Result<()> {
        if !self.replaying_bgm_history() {
            return Ok(());
        }
        let (Some(port), Some(journal)) =
            (self.bgm_service.clone(), self.bgm_replay_credits.as_ref())
        else {
            return Ok(());
        };
        loop {
            let cut = port.freeze(BgmBarrierKind::Checkpoint)?;
            let clock = cut.clock();
            if !self.transcript_replay
                && !self.silent
                && clock.accepted_serial > 0
                && journal.credit(clock.accepted_serial).is_none_or(|row| {
                    row.ee_tick != clock.ee_tick
                        || row.iop_frame != clock.iop_frame
                        || (row.kind == BgmCreditKind::Held) != (clock.held_at_tick > 0)
                })
            {
                self.bgm_branch_pending = true;
                self.world.bgm_work = Some(cut);
                break;
            }
            let Some(credit) = journal.credit(cut.cut.accepted_credit.saturating_add(1)) else {
                self.world.bgm_work = Some(cut);
                break;
            };
            if credit.kind != BgmCreditKind::Held || credit.ee_tick != self.tick().0 {
                self.world.bgm_work = Some(cut);
                break;
            }
            port.resume(cut.cut)?;
            port.admit_credit(credit)?;
            self.deliver_bgm_replay_holds(&port)?;
        }
        Ok(())
    }

    pub(super) fn bgm_current_digest(&self) -> String {
        let Some(cut) = &self.world.bgm_work else {
            return self.last_digest.clone();
        };
        if cut.cut.accepted_credit == self.bgm_last_run_credit {
            return self.last_digest.clone();
        }
        let mut hash = lycoris_core::sha256::Sha256::new();
        hash.update(b"lycoris-held-bgm-cut-v68\0");
        hash.update(self.last_digest.as_bytes());
        hash.update(&self.bgm_last_run_credit.to_le_bytes());
        cut.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
        hash.finish_hex()
    }

    /// Production saves first join the finite source lease and capture its
    /// exact accepted held cut. The caller resumes through the method below.
    pub fn export_replay_transcript_checked(&mut self) -> io::Result<ReplayTranscript> {
        if let Some(port) = self.bgm_service.clone() {
            let cut = port.freeze(BgmBarrierKind::Save)?;
            port.journal_through(cut.cut.accepted_credit)?;
            self.world.bgm_work = Some(cut);
        }
        if self.tick().0 == 0 && self.last_digest.is_empty() {
            self.publish_initial_picture()?;
        }
        Ok(self.export_replay_transcript())
    }

    pub fn resume_bgm_after_export(&self) -> io::Result<()> {
        if let (Some(port), Some(cut)) = (&self.bgm_service, &self.world.bgm_work) {
            port.resume(cut.cut)?;
        }
        Ok(())
    }

    /// Absorb the last complete source cut without cloning the replay history.
    /// The host stops its held-clock driver before taking this barrier.
    pub fn freeze_bgm_for_host(&mut self) -> io::Result<()> {
        if let Some(port) = &self.bgm_service {
            self.world.bgm_work = Some(port.freeze(BgmBarrierKind::Hold)?);
        }
        Ok(())
    }

    pub(super) fn prepare_bgm_seek(&mut self) -> io::Result<()> {
        let Some(port) = &self.bgm_service else {
            return Ok(());
        };
        let cut = port.freeze(BgmBarrierKind::Seek)?;
        let serial = cut.cut.accepted_credit;
        if self
            .bgm_replay_credits
            .as_ref()
            .is_none_or(|journal| journal.clock().accepted_serial < serial)
        {
            self.bgm_replay_credits = Some(BgmCreditJournal::from_spans(
                port.journal_through(serial)?,
                self.tick().0,
            )?);
        }
        self.world.bgm_work = Some(cut);
        Ok(())
    }

    /// Incremental reconstruction consumer. Historical output must be consumed
    /// silently at each cut; it is never accumulated into an unbounded PCM log.
    pub fn set_bgm_reconstruction_sink(
        &mut self,
        sink: Option<
            Arc<dyn Fn(&crate::bgm_service::BgmCommittedBatch) -> io::Result<()> + Send + Sync>,
        >,
    ) {
        self.bgm_replay_sink = sink;
        self.bgm_replay_delivery_error = None;
    }

    pub(super) fn check_bgm_replay_delivery(&mut self) -> io::Result<()> {
        match self.bgm_replay_delivery_error.take() {
            Some(error) => Err(io::Error::other(format!(
                "native BGM reconstruction delivery: {error}"
            ))),
            None => Ok(()),
        }
    }

    fn deliver_bgm_replay_holds(&self, port: &Arc<dyn BgmServicePort>) -> io::Result<()> {
        use crate::bgm_service::{BgmBatchAck, BgmBatchDisposition};
        while let Some(batch) = port.peek_batch()? {
            let disposition = if let Some(sink) = &self.bgm_replay_sink {
                sink(&batch)?;
                BgmBatchDisposition::Accepted
            } else {
                // Headless reconstruction still executes every logical read.
                BgmBatchDisposition::Discarded
            };
            port.ack_batch(BgmBatchAck {
                session_generation: batch.session_generation,
                service_serial: batch.service_serial,
                disposition,
            })?;
        }
        Ok(())
    }

    pub(super) fn restore_bgm_checkpoint(&mut self) -> io::Result<()> {
        if self.bgm_reserved_attachment.is_none()
            && self.bgm_replay_sink.is_none()
            && self
                .world
                .bgm_work
                .as_ref()
                .is_some_and(|cut| cut.cut.accepted_credit == 0)
            && let Some(port) = &self.bgm_service
            && port.cut()?.accepted_credit == 0
            && port.failure().is_none()
        {
            // Showing the untouched entry picture has no historical source
            // stream to discard and must not silently rebind host audio.
            self.bgm_last_run_credit = 0;
            return Ok(());
        }
        self.restore_bgm_checkpoint_with_journal(None)
    }

    pub(super) fn restore_bgm_checkpoint_with_journal(
        &mut self,
        journal: Option<&[BgmCreditSpan]>,
    ) -> io::Result<()> {
        let (Some(port), Some(cut)) = (&self.bgm_service, self.world.bgm_work.clone()) else {
            return Ok(());
        };
        // A cancelled replay can follow a fully accepted, resumed Run. Join
        // that head without replacing the World cut being restored.
        port.freeze(BgmBarrierKind::Seek)?;
        let attachment = self
            .bgm_reserved_attachment
            .take()
            .map(Ok)
            .unwrap_or_else(|| {
                self.bgm_attachment
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("BGM attachment epoch overflow"))
            })?;
        let accepted = cut.cut.accepted_credit;
        match journal {
            Some(spans) => port.restore_with_journal(
                cut,
                attachment,
                spans.to_vec(),
                crate::bgm_service::BgmRestoreDelivery::Discard,
            )?,
            None => port.restore(cut, attachment)?,
        }
        self.bgm_attachment = attachment;
        self.bgm_last_run_credit = accepted;
        self.bgm_host_error = None;
        self.bgm_run_base = None;
        self.bgm_staged_run = None;
        self.bgm_control_step = None;
        self.bgm_branch_pending = false;
        Ok(())
    }

    pub fn seek_with_bgm(
        &mut self,
        tick: Tick,
        cancel: impl FnMut(u64) -> bool,
        observer: impl Fn(&crate::bgm_service::BgmCommittedBatch) -> io::Result<()>
        + Send
        + Sync
        + 'static,
    ) -> io::Result<SeekReport> {
        let previous = self.bgm_replay_sink.replace(Arc::new(observer));
        self.bgm_replay_delivery_error = None;
        let result = self.seek(tick, cancel);
        self.bgm_replay_sink = previous;
        result
    }
}
