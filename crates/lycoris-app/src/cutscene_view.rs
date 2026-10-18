//! The Cutscenes workspace: browser, transport, inspectors and the runtime
//! that ties the three playback threads together.
//!
//! Plan section 4 fixes the contents: an "Event/script browser with names where
//! known", "Play, pause, stop, restart, tick stepping and seeking",
//! "Script camera/free-camera inspection, 4:3/16:9 controls and subtitles",
//! "Optional actor, script, audio and timing inspectors" and "Fullscreen
//! viewing without research panels". No name table exists for events, so the
//! browser shows event and script numbers and says so rather than inventing
//! titles.
//!
//! Plan section 4 also states "Initially permit only one active real-time
//! playback session": [`PlaybackRuntime`] is a single `Option` on the workspace
//! and starting one stops the previous, so no second simulation or audio stream
//! can be running behind another tab.
/// Ticks of publication the mailbox retains under the audio clock: the
/// device's played position lags the newest Run by the service's priming lead
/// plus the endpoint's output buffer. The retained history covers two seconds.
pub const AUDIO_SELECTION_DEPTH_TICKS: usize = 120;

use crate::{
    audio_lane::{AudioLane, AudioLaneStatus, AudioOptions},
    config::{AppSettings, AudioSettings},
    metrics::{self, Stage, StageTimings},
    picture_worker::PictureWorker,
    playback::{
        AudioTimeline, FRAME_BUFFER_SETS, FrameBufferSets, PacketSlot, PictureSelector,
        PlayRequest, PlaybackPhase, SelectionBasis, SessionSource, SilentTimeline, SnapshotMailbox,
        TransportCommand,
    },
    presentation::{CameraMode, Presenter},
    session_profile::{InitializerChoice, InitializerState, SessionProfiles},
    simulation_worker::{
        AudioAttachment, FirstPicturePolicy, SimulationStatus, SimulationWorker, record_run_stages,
    },
};
use egui::Ui;
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{session::ReplayTranscript, world::PlaybackPolicy};
use lycoris_render::view::DisplayMode;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

/// Event files listed by the browser. The disk-186 table holds far more than
/// this in principle; the bound keeps the scan cancellable and its memory
/// stated.
const MAX_EVENT_FILES: usize = 4096;

// ---------------------------------------------------------------------------
// The runtime: three threads and the main thread's presenter
// ---------------------------------------------------------------------------

static PLAYBACK_SESSIONS_STARTED: AtomicUsize = AtomicUsize::new(0);

/// Bounded control state for the game shell; no report/history vectors.
pub struct GameControlStatus {
    pub generation: lycoris_core::SessionGeneration,
    pub epoch: u64,
    pub motor_publication: Option<crate::simulation_worker::MotorPublication>,
    pub native_vibration: Option<bool>,
    pub native_battle_camera_mode: Option<u8>,
    pub input_context: lycoris_engine::pad::InputContext,
    pub battle_transition_sequence: u64,
    pub battle_unavailable: bool,
    pub(crate) preview_field_recovery: Option<Arc<crate::preview_recovery::PreviewFieldRecovery>>,
    pub title_flags: lycoris_engine::boot::TitleScriptFlags,
    pub title_field_task_readiness: Option<u8>,
    pub native_title_reset: Option<lycoris_engine::world::application_reset::TitleResetReceipt>,
    pub native_title_after_reset_prepared: bool,
    pub native_reset_display_masked: bool,
    pub settings_request: Option<lycoris_engine::world::game_mode::CampSettingsRequest>,
    pub phase: PlaybackPhase,
    pub unsupported_pause: Option<String>,
    pub tick: Tick,
    /// Displayed map sampled from the World at this completed boundary.
    pub boundary_map: Option<u32>,
    pub boundary_map_tick: Option<Tick>,
    pub preparation_pending: bool,
    pub first_picture_pending: Option<Tick>,
}

/// One active real-time playback session. Owns its simulation/picture workers
/// and queues; dropping it shuts them down and joins them.
pub struct PlaybackRuntime {
    pub request: PlayRequest,
    simulation: SimulationWorker,
    picture: PictureWorker,
    slot: Arc<PacketSlot>,
    sets: Arc<FrameBufferSets>,
    mailbox: Arc<SnapshotMailbox>,
    audio: AudioLane,
    /// The laid dialogue page of every Run whose window was open, keyed by
    /// tick, so the presenter can draw the page of the picture it selected
    /// rather than of the newest Run (`crate::live_message::LiveOverlayChannel`).
    overlay: Arc<crate::live_message::LiveOverlayChannel>,
    started: Instant,
    startup: metrics::StartupTrace,
    startup_report: Option<metrics::StartupReport>,
    preloaded_epoch: Option<u64>,
    admitted_epoch: Option<u64>,
    painted_epoch: Option<u64>,
    /// Last (epoch, tick) whose picture was actually painted.
    presented: Option<(u64, u64)>,
    preparation_pressure_sample: Instant,
    preparation_audio_faults: u64,
}

impl PlaybackRuntime {
    /// Pause first, then capture on the audio control queue so the journal is stable.
    pub fn capture_audio_holds(
        &self,
    ) -> Result<Vec<lycoris_audio::playback_service::HostAudioHold>, String> {
        if self.audio.has_foreign_history() {
            return Err(
                "retained title audio history is not portable in this visual session's lycostate"
                    .into(),
            );
        }
        let Some(audio) = self.audio.seeker() else {
            return Ok(Vec::new());
        };
        audio.pause();
        audio.host_holds().map_err(|error| error.to_string())
    }
    /// A runtime with the audio lane attached as `options` asks.
    ///
    /// The lane is built **first**, because the audio service must be running
    /// before the first Run publishes into it: a service started late runs
    /// behind the picture by however long it took to start, and the whole point
    /// of the clock is that the offset is the stated priming lead and nothing
    /// else. `AudioLane::attach_to_output` therefore does its asset probe and its device
    /// open here, inside the startup trace, and both are measured.
    pub fn start_with_audio(
        request: PlayRequest,
        build: GameBuild,
        options: &AudioOptions,
        movie: crate::movie_view::MovieBridge,
    ) -> Self {
        Self::start_with_audio_output(
            request,
            build,
            options,
            movie,
            crate::media_output::MediaOutputClient::detached(),
        )
    }

    /// GUI playback receives the shell's one endpoint, shared with manual and
    /// script-owned movie playback.
    pub fn start_with_audio_output(
        request: PlayRequest,
        build: GameBuild,
        options: &AudioOptions,
        movie: crate::movie_view::MovieBridge,
        media_output: crate::media_output::MediaOutputClient,
    ) -> Self {
        Self::start_with_admission(
            request,
            build,
            options,
            FirstPicturePolicy::WaitForPresenter,
            movie,
            media_output,
            None,
            Vec::new(),
            crate::playback::VisualRestoreMode::Host,
            None,
        )
    }

    /// Fresh visual/script session sharing the retained global sound owner.
    pub fn start_with_retained_audio(
        request: PlayRequest,
        build: GameBuild,
        options: &AudioOptions,
        movie: crate::movie_view::MovieBridge,
        media_output: crate::media_output::MediaOutputClient,
        audio: AudioLane,
    ) -> Self {
        Self::start_with_admission(
            request,
            build,
            options,
            FirstPicturePolicy::WaitForPresenter,
            movie,
            media_output,
            None,
            Vec::new(),
            crate::playback::VisualRestoreMode::Host,
            Some(audio),
        )
    }

    /// Build a fresh runtime and reconstruct a portable saved boundary on its worker.
    pub fn start_with_lycostate(
        request: PlayRequest,
        build: GameBuild,
        options: &AudioOptions,
        movie: crate::movie_view::MovieBridge,
        media_output: crate::media_output::MediaOutputClient,
        transcript: ReplayTranscript,
        audio_holds: Vec<lycoris_audio::playback_service::HostAudioHold>,
        visual_mode: crate::playback::VisualRestoreMode,
    ) -> Self {
        Self::start_with_admission(
            request,
            build,
            options,
            FirstPicturePolicy::WaitForPresenter,
            movie,
            media_output,
            Some(transcript),
            audio_holds,
            visual_mode,
            None,
        )
    }

    fn start_with_admission(
        request: PlayRequest,
        build: GameBuild,
        options: &AudioOptions,
        first_picture_policy: FirstPicturePolicy,
        movie: crate::movie_view::MovieBridge,
        media_output: crate::media_output::MediaOutputClient,
        restore: Option<ReplayTranscript>,
        audio_holds: Vec<lycoris_audio::playback_service::HostAudioHold>,
        visual_mode: crate::playback::VisualRestoreMode,
        retained_audio: Option<AudioLane>,
    ) -> Self {
        let started = Instant::now();
        // The duration provider and audible route must use the same captured
        // source, including a viewer start and a historical snapshot restore.
        let mut options = options.clone();
        options
            .primary_voice_source
            .clone_from(&request.primary_voice_source);
        match crate::audio_language::policy_for_primary_source(
            &request.game_path,
            request.primary_voice_source.as_deref(),
        ) {
            Ok(policy) => options.primary_movie_policy = policy,
            Err(error) => eprintln!(
                "playback primary source revalidation failed: {error}; retaining validated movie policy {:?}",
                options.primary_movie_policy,
            ),
        }
        movie.set_primary_movie_policy(options.primary_movie_policy);
        // The budget split comes from process state, not from a literal:
        // see [`PLAYBACK_SESSIONS_STARTED`].
        let repeat = PLAYBACK_SESSIONS_STARTED.fetch_add(1, Ordering::Relaxed) > 0;
        let mut startup = metrics::StartupTrace::new(0.0, repeat, "cutscenes");
        // `PlaybackSession` restarts its own generation at 1
        // (`playback-pipeline.md` §2), so that is the token the first
        // publications carry and the token the service must start under.
        // The probe and the device open are a startup stage of their own, so
        // the trace attributes them rather than folding them into selection.
        let _ = startup.stage("audio_preparation", 0.0);
        let audio = retained_audio
            .unwrap_or_else(|| AudioLane::attach_to_output(&request, &options, 1, media_output));
        let _ = startup.stage("selection_and_control", started.elapsed().as_secs_f64());
        // Audio output can lag the simulation by both the service's priming
        // lead and the device's output buffer. Retain two seconds of snapshot
        // leases so the presenter can select the picture matching played audio.
        // Leases share the existing history instead of copying snapshots.
        // MailboxStats::starved_full reports devices that exceed this capacity.
        let depth = if audio.master() {
            FRAME_BUFFER_SETS + AUDIO_SELECTION_DEPTH_TICKS
        } else {
            FRAME_BUFFER_SETS
        };
        let mailbox = Arc::new(SnapshotMailbox::new(depth));
        let sets = Arc::new(FrameBufferSets::new(FRAME_BUFFER_SETS));
        let overlay = Arc::new(crate::live_message::LiveOverlayChannel::new());
        let attachment = AudioAttachment {
            retained_title_sound: audio.retained_title_sound(),
            sender: audio.sender(),
            seek: audio.seeker(),
        };
        let loading =
            crate::picture_worker::LoadingService::spawn(request.game_path.clone(), build);
        let simulation = match restore {
            Some(transcript) => SimulationWorker::spawn_with_preparation(
                request.clone(),
                Arc::clone(&mailbox),
                attachment,
                Some(Arc::clone(&overlay)),
                first_picture_policy,
                movie,
                Some(transcript),
                audio_holds,
                visual_mode,
                loading.preparation.clone(),
            ),
            None => SimulationWorker::spawn_with_preparation(
                request.clone(),
                Arc::clone(&mailbox),
                attachment,
                Some(Arc::clone(&overlay)),
                first_picture_policy,
                movie,
                None,
                Vec::new(),
                crate::playback::VisualRestoreMode::Host,
                loading.preparation.clone(),
            ),
        };
        let published = Arc::clone(&mailbox);
        // Plan section 6 gates the picture/audio phase, so a silent fallback
        // would make that gate unfalsifiable: the audio clock is attached only
        // when a real endpoint was opened, and every report says which basis
        // selection used. `audio_lane.rs`'s module comment states the policy.
        let timeline: Box<dyn AudioTimeline> = match audio.timeline() {
            Some(timeline) => Box::new(timeline),
            None => Box::new(SilentTimeline),
        };
        let timeline = Arc::new(std::sync::Mutex::new(timeline));
        let slot = Arc::new(PacketSlot::with_clock(
            Arc::clone(&sets),
            Arc::clone(&timeline),
            simulation.status_handle(),
            PictureSelector::default(),
        ));
        let picture = PictureWorker::spawn(
            loading,
            request.world_clock_start_ticks,
            mailbox,
            Arc::clone(&slot),
            PictureSelector::default(),
            timeline,
            simulation.status_handle(),
            request.accuracy_preview,
            simulation.accuracy_fault_sender(),
        );
        Self {
            request,
            simulation,
            picture,
            slot,
            sets,
            mailbox: published,
            audio,
            overlay,
            started,
            startup,
            startup_report: None,
            preloaded_epoch: None,
            admitted_epoch: None,
            painted_epoch: None,
            presented: None,
            preparation_pressure_sample: Instant::now(),
            preparation_audio_faults: 0,
        }
    }

    /// Join the only producer before transferring its sound service. Shutdown does
    /// not issue Stop's device pause; no old publisher survives the join.
    pub fn take_audio_for_menu(&mut self) -> std::io::Result<(AudioLane, Option<i32>)> {
        let retained_sound = self.simulation.take_title_sound()?;
        let mut audio = std::mem::replace(
            &mut self.audio,
            AudioLane::detached("audio owner transferred to title menu".into()),
        );
        audio.retain_title_sound(retained_sound);
        audio.continue_from_next_tick()?;
        let bank = audio.published_bgm_bank()?;
        Ok((audio, bank))
    }

    /// Applied after Pause at a completed Run boundary. Only IOP sound sources
    /// continue; the existing hold journal preserves snapshot reconstruction.
    pub(crate) fn settings_music_hold(
        &self,
    ) -> Result<Option<crate::audio_lane::SettingsMusicHold>, String> {
        self.simulation
            .settings_music()
            .map_err(|error| error.to_string())?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("Camp music handoff failed: {error}"))?
    }

    /// Everything the audio lane did. Call [`Self::finish_audio`] first for the
    /// service worker's own totals and its per-tick records.
    pub fn audio_status(&self) -> AudioLaneStatus {
        self.audio.status()
    }

    /// The counters the Cutscenes/Audio inspector shows every frame. Separate
    /// from [`Self::audio_status`] because that one clones every retained
    /// clock sample and this one is read once per painted frame.
    pub fn audio_counters(&self) -> crate::audio_lane::AudioCounters {
        self.audio.counters()
    }

    /// The published-page channel the presenter reads for the tick it draws.
    #[must_use]
    pub fn overlay_channel(&self) -> Arc<crate::live_message::LiveOverlayChannel> {
        Arc::clone(&self.overlay)
    }

    pub fn sample_presented_audio(&mut self, tick: u64) {
        self.audio.sample_picture(tick);
    }

    /// Backpressure affects optional host work only. Never alter an audio
    /// cursor, native loading flag, input edge or simulation clock here.
    pub fn preparation_feedback(&mut self, frame: Duration) {
        let service = self.picture.preparation_service();
        let diagnostic = metrics::cadence_probe::enabled();
        if service.is_none() && !diagnostic {
            return;
        }
        if frame > Duration::from_micros(33_340)
            && let Some(service) = &service
        {
            service.hold_speculation(Duration::from_millis(250));
        }
        if self.preparation_pressure_sample.elapsed() >= Duration::from_millis(250) {
            let diagnostics = self.audio.counters().diagnostics;
            let faults = diagnostics.device_underrun_frames
                + diagnostics.device_gap_frames
                + diagnostics.starvation_frames_bgm
                + diagnostics.producer_stalls;
            if faults > self.preparation_audio_faults
                && let Some(service) = &service
            {
                service.hold_speculation(Duration::from_millis(500));
                service.trace("audio-pressure", 0, faults - self.preparation_audio_faults);
            }
            // The same low-frequency observation is available with preloading
            // off. Keep the distinct counters separate: a producer stall is
            // not an endpoint underrun or invented silence.
            if diagnostic {
                metrics::cadence_probe::record(
                    "audio_diag",
                    &format!(
                        "{},{},{},{},{},{},{},{},{},{},{},{}",
                        self.admitted_epoch.unwrap_or(0),
                        diagnostics.device_underrun_frames,
                        diagnostics.device_underrun_chunks,
                        diagnostics.device_gap_frames,
                        diagnostics.starvation_frames_bgm,
                        diagnostics.producer_stalls,
                        diagnostics.late_se,
                        diagnostics.late_bgm,
                        diagnostics.late_voice,
                        diagnostics.blocks_submitted,
                        diagnostics.timeline_frames_submitted,
                        diagnostics.assets_late,
                    ),
                );
            }
            self.preparation_audio_faults = faults;
            self.preparation_pressure_sample = Instant::now();
        }
    }

    /// Stop the audio worker and collect its report. Idempotent.
    pub fn finish_audio(&mut self) {
        self.audio.finish();
    }

    /// Mark natural simulation completion; let already published audio drain.
    pub fn complete_audio(&mut self) {
        self.audio.complete();
    }

    /// True once natural audio completion has reached the device's drain fence.
    pub fn audio_drained(&self) -> bool {
        self.audio.is_drained()
    }

    pub fn capture_normal_save(
        &self,
    ) -> Result<Receiver<Result<lycoris_engine::normal_save::SaveGame, String>>, String> {
        self.simulation
            .capture_normal_save()
            .map_err(|error| error.to_string())
    }

    pub fn save_load_event(
        &self,
        event: lycoris_engine::session::SaveLoadHostEvent,
    ) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .save_load_event(event)
            .map_err(|error| error.to_string())
    }
    pub fn save_load_status(
        &self,
    ) -> (
        lycoris_core::Tick,
        Option<lycoris_engine::message::window_manager::SaveLoadRuntime>,
        u16,
    ) {
        let handle = self.simulation.status_handle();
        let status = handle.lock().unwrap_or_else(|error| error.into_inner());
        (
            status.tick,
            status.save_load.clone(),
            status.native_save_bgm_state,
        )
    }

    pub fn settings_request(
        &self,
    ) -> Option<lycoris_engine::world::game_mode::CampSettingsRequest> {
        let handle = self.simulation.status_handle();
        let status = handle.lock().unwrap_or_else(|error| error.into_inner());
        // Camp's native fade can finish in the same Run that admits its
        // child. Let the existing presenter handshake paint that black
        // endpoint before an opaque host menu replaces the caller picture.
        // The simulation runs ahead of the screen: also wait until the
        // admitting Run's picture is painted, so the fade's tail is not left
        // queued behind the host menu and replayed on return.
        let epoch = self.simulation.epoch();
        status.settings_request.filter(|request| {
            self.presented
                .is_some_and(|(shown, tick)| shown == epoch && tick >= request.opened_tick)
                && status.transition_picture_pending.is_none()
                && status.first_picture_pending.is_none()
                && status.capture_hold_pending.is_none()
        })
    }

    pub fn complete_settings(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
    ) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .complete_settings(request, outcome)
            .map_err(|error| error.to_string())
    }

    pub fn complete_settings_with_vibration(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
    ) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .complete_settings_with_vibration(request, outcome, vibration)
            .map_err(|error| error.to_string())
    }
    pub fn complete_settings_with_native_options(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
        battle_camera_homing: Option<bool>,
    ) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .complete_settings_with_native_options(
                request,
                outcome,
                vibration,
                battle_camera_homing,
            )
            .map_err(|error| error.to_string())
    }
    pub fn encode_native_save(
        &self,
        request: lycoris_engine::normal_save_native::NativeSaveRequest,
    ) -> Result<Receiver<Result<Vec<u8>, String>>, String> {
        self.simulation
            .encode_native_save(request)
            .map_err(|error| error.to_string())
    }

    pub fn prepare_normal_save(
        &self,
    ) -> Result<Receiver<Result<lycoris_engine::normal_save::SaveGame, String>>, String> {
        self.simulation
            .prepare_normal_save()
            .map_err(|error| error.to_string())
    }

    pub fn capture_lycostate(&self) -> Result<Receiver<Result<ReplayTranscript, String>>, String> {
        if self.audio.has_foreign_history() {
            return Err(
                "retained title audio history is not portable in this visual session's lycostate"
                    .into(),
            );
        }
        self.simulation
            .capture_lycostate()
            .map_err(|error| error.to_string())
    }

    /// Redraw the current retained picture after a renderer settings change.
    pub fn refresh_picture(&self) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .refresh_picture()
            .map_err(|error| error.to_string())
    }

    /// Fail the exact picture admission hold instead of leaving a state
    /// capture or restore waiting for an upload that was already refused.
    pub(crate) fn fail_first_picture(
        &self,
        epoch: u64,
        tick: u64,
        message: String,
    ) -> Result<(), String> {
        self.simulation
            .finish_first_picture(epoch, Tick(tick), Err(message))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn fail_native_picture(
        &self,
        epoch: u64,
        tick: u64,
        message: String,
    ) -> Result<(), String> {
        self.simulation
            .fail_native_picture(epoch, Tick(tick), message)
            .map_err(|error| error.to_string())
    }

    pub fn status(&self) -> SimulationStatus {
        self.simulation.status()
    }

    /// The controlled character and its camp face selector, for the window icon.
    pub fn controlled_face(&self) -> Option<(u16, u8)> {
        let handle = self.simulation.status_handle();
        let status = handle.lock().unwrap_or_else(|error| error.into_inner());
        status.controlled_face
    }

    /// Small control-plane read for the game loop. Do not copy the viewer's
    /// growing diagnostic history on every input event or scheduler wake.
    pub fn game_status(&self) -> GameControlStatus {
        let handle = self.simulation.status_handle();
        let status = handle.lock().unwrap_or_else(|error| error.into_inner());
        GameControlStatus {
            generation: status.generation,
            epoch: status.epoch,
            motor_publication: status.motor_publication,
            native_vibration: status.native_vibration,
            native_battle_camera_mode: status.native_battle_camera_mode,
            input_context: status.input_context,
            battle_transition_sequence: status.battle_transition_sequence,
            battle_unavailable: status.battle_unavailable,
            preview_field_recovery: status.preview_field_recovery.clone(),
            title_flags: status.title_flags,
            title_field_task_readiness: status.title_field_task_readiness,
            native_title_reset: status.native_title_reset,
            native_title_after_reset_prepared: status.native_title_after_reset_prepared,
            native_reset_display_masked: status.native_reset_display_masked,
            settings_request: status.settings_request,
            phase: status.phase.clone(),
            unsupported_pause: status.unsupported_pause.clone(),
            tick: status.tick,
            boundary_map: status.boundary_map,
            boundary_map_tick: status.boundary_map_tick,
            preparation_pending: status.preparation_pending,
            first_picture_pending: status.first_picture_pending,
        }
    }

    /// Copy-only, nonblocking state for the window's presentation scheduler.
    /// Full status snapshots remain for UI/report frames, not the 1 ms wake
    /// opportunity loop.
    pub fn presentation_status(&self) -> Option<crate::simulation_worker::PresentationStatus> {
        self.simulation.presentation_status()
    }

    pub fn session_result(&self) -> Option<Arc<lycoris_engine::game_state::ReadySessionSeed>> {
        self.simulation.status().session_result
    }

    pub fn live_state(&self) -> Option<(u64, Arc<lycoris_engine::game_state::ReadySessionSeed>)> {
        let handle = self.simulation.status_handle();
        let status = handle.lock().ok()?;
        status
            .live_state
            .clone()
            .map(|state| (status.live_state_tick.0, state))
    }

    /// Stop is boundary-applied. Wait briefly for the worker to publish its
    /// persistent result before ownership is dropped; the caller still decides
    /// whether to Continue or Commit it.
    pub fn stop_and_result(&self) -> Option<Arc<lycoris_engine::game_state::ReadySessionSeed>> {
        let before = self.session_result();
        let _ = self.send(TransportCommand::Stop);
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while Instant::now() < deadline {
            let status = self.status();
            if matches!(
                status.phase,
                PlaybackPhase::Stopped | PlaybackPhase::Failed { .. }
            ) {
                return status.session_result.or(before);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.session_result().or(before)
    }

    pub fn picture_status(&self) -> crate::picture_worker::PictureStatus {
        self.picture.status()
    }

    pub fn epoch(&self) -> u64 {
        self.simulation.epoch()
    }

    pub fn slot(&self) -> &Arc<PacketSlot> {
        &self.slot
    }

    /// Free frame-buffer sets, preparation stalls and pictures the main thread
    /// never collected. The report prints all three.
    pub fn frame_stats(&self) -> (usize, u64, u64) {
        (
            self.sets.free_sets(),
            self.sets.stalls(),
            self.slot.dropped(),
        )
    }

    /// What the snapshot mailbox did: offers, takes and superseded leases.
    pub fn mailbox_stats(&self) -> crate::playback::MailboxStats {
        self.mailbox.stats()
    }

    pub fn send(&self, command: TransportCommand) -> Result<(), String> {
        if self.audio.has_foreign_history()
            && matches!(
                command,
                TransportCommand::Seek(_) | TransportCommand::Restart
            )
        {
            return Err("retained title audio history cannot be reconstructed by this visual session's replay".into());
        }
        self.simulation
            .send(command)
            .map_err(|error| error.to_string())
    }

    pub fn skip_movie(&self) -> Result<(), String> {
        self.simulation
            .skip_movie()
            .map_err(|error| error.to_string())
    }

    pub fn set_wide_display(&self, on: bool) -> Result<(), String> {
        self.simulation
            .set_wide_display(on)
            .map_err(|error| error.to_string())
    }

    pub fn set_dialogue_mode(
        &self,
        mode: lycoris_engine::game_state::DialogueMode,
    ) -> Result<(), String> {
        self.simulation
            .set_dialogue_mode(mode)
            .map_err(|error| error.to_string())
    }

    pub fn set_sound_output(&self, mode: u8) -> Result<(), String> {
        self.simulation
            .set_sound_output(mode)
            .map_err(|error| error.to_string())
    }

    pub fn set_battle_camera_homing(
        &self,
        epoch: u64,
        homing: bool,
    ) -> Result<Receiver<Result<(), String>>, String> {
        self.simulation
            .set_battle_camera_homing(epoch, homing)
            .map_err(|error| error.to_string())
    }

    /// Seconds since the runtime was created, for the startup trace.
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn poll(&mut self, presented_tick: Option<u64>) {
        self.poll_inner(presented_tick.map(|tick| (self.simulation.epoch(), tick)));
    }

    /// Window acknowledgement pairs the painted texture's epoch with its tick.
    /// A transport action during UI construction cannot admit an older image.
    pub fn poll_presented(&mut self, epoch: u64, tick: u64) {
        self.presented = Some((epoch, tick));
        self.poll_inner(Some((epoch, tick)));
    }

    fn poll_inner(&mut self, presented: Option<(u64, u64)>) {
        if self.admitted_epoch != Some(self.simulation.epoch()) {
            let status = self.simulation.status();
            // **The preload is a consequence of preparation *completing*, not
            // of a frame catching `preparation_pending` while it is still
            // true.** It used to sit inside the arm below, which made it a
            // function of how long preparation took: an event whose session
            // was built in under one frame — 516/1 and 757/2 — could reach a
            // poll that no longer observed the flag, never request its
            // character packages, and then wait out first-picture admission on
            // a tick-1 actor whose package nothing had asked for. The
            // condition is now the fact it always meant: this epoch has a
            // session, and its packages have not been asked for yet.
            if status.session_state.is_some() && self.preloaded_epoch != Some(status.epoch) {
                let characters: Vec<(u32, lycoris_core::DiskIndex)> = status
                    .preparation
                    .character_disks
                    .iter()
                    .map(|disk| {
                        // The loading service labels a package by the global
                        // entity id (the same key `actor.character` carries
                        // when the picture worker requests it), not by
                        // `classify`'s group-relative slot.
                        (
                            lycoris_formats::datacenter::entity_for_disk(*disk).unwrap_or_default(),
                            *disk,
                        )
                    })
                    .collect();
                self.picture.preload(&characters);
                // The maps preparation named, recorded as discovered and queued
                // before the first Run: a map the session displays that is not
                // in this list is the unexpected dependency plan section 3
                // turns into explicit buffering.
                let mut maps = status.preparation.map_ids.clone();
                for map in &status.visual_map_ids {
                    if !maps.contains(map) {
                        maps.push(*map);
                    }
                }
                self.picture.preload_maps(
                    &maps,
                    PictureWorker::map_controls(self.request.world_clock_start_ticks),
                );
                self.preloaded_epoch = Some(status.epoch);
                crate::picture_worker::admission_trace::record(
                    "runtime",
                    &format!(
                        "epoch {} preload: {} character package(s) {:?}, {} map(s) {:?} \
                             (preparation_pending {})",
                        status.epoch,
                        characters.len(),
                        characters
                            .iter()
                            .map(|(entity, disk)| (*entity, disk.0))
                            .collect::<Vec<_>>(),
                        status.preparation.map_ids.len(),
                        status.preparation.map_ids,
                        status.preparation_pending,
                    ),
                );
                let now = self.now();
                let _ = self.startup.stage("visual_asset_preparation", now);
            }
            if status.preparation_pending {
                let completion = match self.picture.preload_status() {
                    Ok(false) => None,
                    Ok(true) => Some(Ok(())),
                    Err(message) => Some(Err(message)),
                };
                if let Some(result) = completion
                    && self
                        .simulation
                        .finish_preparation(status.epoch, result.clone())
                        .is_ok()
                {
                    self.admitted_epoch = Some(status.epoch);
                    let now = self.now();
                    crate::picture_worker::admission_trace::record(
                        "runtime",
                        &format!(
                            "epoch {} preparation admitted at {now:.3} s ({})",
                            status.epoch,
                            match &result {
                                Ok(()) => "every preloaded dependency is readable".to_owned(),
                                Err(message) => format!("failed: {message}"),
                            }
                        ),
                    );
                    let _ = self.startup.stage("prepared_playback", now);
                }
            }
        }
        // The audio clock against the simulation's own executed tick, once per
        // polled frame. The clock read is a lock-free cell — it advances
        // nothing and cannot block the worker that writes it — and the tick is
        // taken out of the shared status by field, never by cloning the whole
        // status: this runs on the main thread once per frame, and a clone
        // would put the growing diagnostic vectors inside the interval it is
        // measuring against.
        if self.audio.attached() {
            let executed = self
                .simulation
                .status_handle()
                .lock()
                .map(|status| status.runs_executed)
                .unwrap_or_default();
            self.audio.sample(executed);
            if metrics::cadence_probe::enabled()
                && let Some(sample) = self.audio.last_sample()
            {
                metrics::cadence_probe::record(
                    "clk",
                    &format!(
                        "{},{},{:.3},{},{}",
                        sample.simulation_tick,
                        sample.audio_tick,
                        sample.drift_ticks,
                        u8::from(sample.playing),
                        sample.lead_frames,
                    ),
                );
            }
        }
        let admitted_picture = presented.filter(|(epoch, tick)| {
            self.simulation.status_handle().lock().is_ok_and(|status| {
                let initial_seek_picture = *tick == 0
                    && (status.first_picture_pending == Some(Tick(0))
                        || status.capture_hold_pending == Some(Tick(0)));
                status.epoch == *epoch
                    && status.tick.0 >= *tick
                    && (*tick > 0 || initial_seek_picture)
                    && status.session_state.is_some()
            })
        });
        // A save capture can re-arm this exact-picture hold in the same
        // epoch. The pending epoch/tick below is the acknowledgment authority.
        if let Some((epoch, tick)) = admitted_picture {
            let pending = self
                .simulation
                .status_handle()
                .lock()
                .ok()
                .and_then(|status| status.first_picture_pending);
            if pending == Some(Tick(tick))
                && self
                    .simulation
                    .finish_first_picture(epoch, Tick(tick), Ok(()))
                    .is_ok()
            {
                crate::picture_worker::admission_trace::record(
                    "runtime",
                    &format!(
                        "epoch {epoch} first picture painted at tick {tick} ({:.3} s)",
                        self.now()
                    ),
                );
                self.painted_epoch = Some(epoch);
                let now = self.now();
                let _ = self.startup.stage("audio_priming", now);
            }
        }
        // The capture hold's release. The session stopped at this tick so the
        // presenter could not be handed a newer one; the painted picture is the
        // acknowledgement that the tick was actually drawn — the same boundary
        // `mark_painted` records a swap at — so time starts again here.
        if let Some((epoch, tick)) = admitted_picture
            && self
                .simulation
                .status_handle()
                .lock()
                .is_ok_and(|status| status.capture_hold_pending == Some(Tick(tick)))
        {
            let _ = self.simulation.finish_capture_hold(epoch, Tick(tick));
        }
        if let Some((epoch, tick)) = admitted_picture
            && self.simulation.status_handle().lock().is_ok_and(|status| {
                status
                    .transition_picture_pending
                    .is_some_and(|(pending, _)| pending == Tick(tick))
            })
        {
            let _ = self
                .simulation
                .finish_transition_picture(epoch, Tick(tick), Ok(()));
        }
        if self.startup_report.is_none()
            && let Some((_, tick)) = admitted_picture
            && (!self.audio.master() || self.audio.clock_running())
        {
            let now = self.now();
            // `synchronized` is true only when the audio clock is what picture
            // selection reads — an opened endpoint, a running service. The
            // legacy rule is that a silent or unsynchronized startup can never
            // pass synchronized acceptance, and it is kept exactly.
            self.startup
                .picture(tick, self.audio.master() && self.audio.clock_running(), now);
            self.startup_report = Some(self.startup.report(now));
        }
    }

    pub fn startup_report(&self) -> Option<&metrics::StartupReport> {
        self.startup_report.as_ref()
    }

    pub fn cancel_startup(&mut self) {
        let now = self.now();
        self.startup.cancel(now);
        self.startup_report = Some(self.startup.report(now));
    }
}

// ---------------------------------------------------------------------------
// Report assembly
// ---------------------------------------------------------------------------

/// Everything a `--play` run writes out.
pub struct RunReport {
    pub report: metrics::PlaybackReport,
    pub timings: StageTimings,
    pub cpu: Option<metrics::CpuReport>,
    pub tail: Option<metrics::TailReport>,
    pub startup: Option<metrics::StartupReport>,
    pub lines: Vec<String>,
    pub json: serde_json::Value,
}

impl RunReport {
    /// One line naming what the run measured and whether the gates it can
    /// evaluate were met. Anything unmeasured is named as unmeasured; an
    /// unmeasured gate never passes.
    pub fn summary(&self) -> String {
        format!(
            "{} · {} Runs of {} requested · combined p95 {} ms ({}) · interval p95 {} ms · \
             startup {} · stage rows {}",
            self.report.event,
            self.report.runs_executed,
            self.report.ticks_requested,
            self.cpu
                .as_ref()
                .and_then(|cpu| cpu.p95_ms)
                .map_or("unmeasured".to_owned(), |value| format!("{value:.3}")),
            match self.cpu.as_ref() {
                Some(cpu) if cpu.passed => "passed",
                Some(cpu) if !cpu.complete => "incomplete, cannot pass",
                Some(cpu) if !cpu.calibrated => "uncalibrated, cannot pass",
                Some(_) => "over budget",
                None => "no joined window",
            },
            self.timings
                .presentation_interval
                .p95_ms()
                .map_or("unmeasured".to_owned(), |value| format!("{value:.3}")),
            self.startup
                .as_ref()
                .map_or("not traced".to_owned(), |startup| format!(
                    "{:.3} s, {}",
                    startup.seconds,
                    if startup.passed {
                        "passed"
                    } else {
                        "not passed"
                    }
                )),
            self.tail.as_ref().map_or(0, |tail| tail.windows.len()),
        )
    }
}

/// The basis that selected the run's pictures, by count and not by last look.
///
/// `gate-runs.md` §3 lead 2 recorded five of ten audio-on runs reporting
/// `wall-clock` while `audio.master` and `audio_synchronized` were true in the
/// same report. The disagreement is a reporting artefact and not a selection
/// one: `PictureStatus::selection` held whatever the **last** prepared picture
/// used, and once the service has stopped `AudioClockHandle::position_frames`
/// answers `None`, so the last pictures of every audio-on run are selected on
/// the wall clock. Whether the run's final picture landed before or after the
/// stop is a race, which is exactly why the five did not sort by speed. A count
/// cannot race: `mixed` is stated when both bases really did select pictures.
fn selection_basis(picture: &crate::picture_worker::PictureStatus) -> &'static str {
    match (picture.selected_by_audio, picture.selected_by_wall_clock) {
        (0, 0) => "none",
        (0, _) => SelectionBasis::WallClock.code(),
        (_, 0) => SelectionBasis::AudioTimeline.code(),
        (audio, wall) if audio >= wall.saturating_mul(4) => SelectionBasis::AudioTimeline.code(),
        (audio, wall) if wall >= audio.saturating_mul(4) => SelectionBasis::WallClock.code(),
        _ => "mixed",
    }
}

/// Actual policy captured from the session. Catalog defaults remain separately
/// identified; a start that created no session has no policy to report.
fn playback_policy_json(policy: Option<&PlaybackPolicy>) -> serde_json::Value {
    let Some(policy) = policy else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "accuracy": format!("{:?}", policy.accuracy).to_lowercase(),
        "unowned_condition_handler_result": policy.unowned_condition_handler_result,
        "unowned_loading_bits_hold": policy.unowned_loading_bits_hold,
        "unresolved_host_triggers_hold": policy.unresolved_host_triggers_hold,
        "message_auto_advance": policy.message_auto_advance,
        "time_transition_frames": policy.time_transition_frames,
        "current_character": policy.current_character,
        "world_clock_start_ticks": policy.world_clock_start_ticks,
        "world_clock_running": policy.world_clock_running,
        "change_map_runs_map_script": policy.change_map_runs_map_script,
        "slot_zero_load_enters_settled": policy.slot_zero_load_enters_settled,
        "preload_trigger_map": policy.preload_trigger_map,
        "starting_map_override": policy.starting_map_override,
        "default_armour_modeling_type": policy.default_armour_modeling_type,
        "starting_equipment": policy.starting_equipment,
        "widescreen": policy.widescreen,
        "frame_scale": policy.frame_scale,
        "voice_timing": policy.voice_timing,
        "map_load_completes_immediately": policy.map_load_completes_immediately,
        "particle_fast_seed": policy.particle_fast_seed,
        "particle_authored_map_frames": policy.particle_authored_map_frames,
        "particle_unsupported_tree_skip": policy.particle_unsupported_tree_skip,
        "knobs": PlaybackPolicy::knobs().iter().map(|knob| serde_json::json!({
            "name": knob.name, "reason": knob.reason, "default": knob.default,
        })).collect::<Vec<_>>(),
        "note": "actual session policy values captured at startup, not engine behaviour; retained after stop for this report; knobs lists catalog defaults and reasons, not overrides",
    })
}

/// Join what the three stages measured into one report.
///
/// The joined window is presentation's: the ticks it actually presented, its
/// swap-to-swap GUI stamps and the picture cost of each. `correlated_cpu_report`
/// then joins those against the simulation's own `(tick, ms)` rows, so a Run
/// whose picture was never presented does not enter the gate and a picture with
/// no matching Run is a **rejection** rather than a reduced denominator.
///
/// The audio figures sit **beside** the pipeline's, never inside them: the four
/// service counters are independent of the picture counters
/// (`audio-family-audit.md` finding 3), and a report that summed them would be
/// unreadable in both directions.
#[allow(clippy::too_many_arguments)]
pub fn build_report(
    request: &PlayRequest,
    simulation: &SimulationStatus,
    picture: &crate::picture_worker::PictureStatus,
    presenter: &Presenter,
    backend: &str,
    adapter: &str,
    startup: Option<&metrics::StartupReport>,
    frames: (usize, u64, u64),
    mailbox: crate::playback::MailboxStats,
    extra_notes: Vec<String>,
    audio: &AudioLaneStatus,
) -> RunReport {
    let mut timings = presenter.timings.clone();
    // The engine's per-phase hooks fill the three per-Run rows exclusively.
    // Only a status that carries no stage rows at all falls back to charging
    // the whole Run to one row with `RUN_STAGE_NOTE` attached.
    if !record_run_stages(&mut timings, simulation) {
        for sample in simulation.run_samples.samples() {
            timings.record(Stage::ScriptWorld, *sample);
        }
    }
    for sample in picture.samples.samples() {
        timings.record(Stage::PicturePreparation, *sample);
    }
    for sample in simulation.debt_samples.samples() {
        timings.debt_ticks.record(*sample);
    }
    let (ticks, gui_seconds, picture_ms) = presenter.joined_window();
    let cpu = metrics::correlated_cpu_report(
        ticks,
        gui_seconds,
        picture_ms,
        &simulation.run_rows,
        0,
        false,
        metrics::COMBINED_BUDGET_MS,
    )
    .ok();
    let tail = cpu
        .as_ref()
        .and_then(|cpu| metrics::cpu_tail_report(cpu, 120).ok());

    let run_and_picture =
        metrics::picture_work_cpu_samples(picture_ms, presenter.joined_submission_ms())
            .and_then(|picture_work| {
                metrics::combined_run_picture_report(
                    ticks,
                    &picture_work,
                    &simulation.run_rows,
                    0,
                    simulation.calibration.calibrated(),
                    metrics::COMBINED_BUDGET_MS,
                )
            })
            .ok();
    let mut run_stages: Vec<(String, metrics::RunStageReport)> = Vec::new();
    if let Some(full) =
        metrics::run_stage_report(&simulation.stage_rows, None, simulation.calibration)
    {
        run_stages.push(("full_run".to_owned(), full));
    }
    let (free_sets, stalls, uncollected) = frames;
    let mut notes = vec![
        // The pacing mode, stated from what the run did rather than from the
        // flag that asked for it. A fast-forwarded run is a *capture* run: its
        // interval, cadence, debt and swap figures cover an unpaced span and
        // are not a pacing measurement, which is said here rather than left to
        // be inferred from a suspiciously short wall time.
        if simulation.fast_forward_runs == 0 {
            "playback.fast_forward: not used; every Run was paced by the fixed-step clock"
                .to_owned()
        } else {
            format!(
                "playback.fast_forward: ticks 0..{} unpaced ({} Run(s) executed without the \
                 fixed-step clock), then the fixed step resumed at zero debt and paced every \
                 remaining Run. The unpaced Runs are the same Runs in the same order publishing \
                 the same snapshots — pacing is host policy and reaches no script, RNG draw or \
                 published byte — but the interval, cadence, debt and swap figures below cover \
                 that span and are NOT a pacing measurement.",
                simulation.fast_forward_until, simulation.fast_forward_runs,
            )
        },
        format!(
            "playback.capture_hold: {} hold(s) released by a painted picture, {} expired after \
             {} s without one. A hold stops host time at the tick a capture was asked for so that \
             tick is the newest published one and cannot be superseded by a newer picture; it \
             adds, drops and reorders no Run, and the picture it waits for is the same picture \
             uninterrupted playback would have drawn at that tick.",
            simulation.capture_holds_released,
            simulation.capture_holds_expired,
            crate::simulation_worker::CAPTURE_HOLD_TIMEOUT_SECONDS,
        ),
        format!(
            "Picture selection basis: {} ({} picture(s) selected on the audio timeline, {} on the \
             wall clock; the last was {}). A run whose service has stopped publishes no position, \
             so its final pictures fall back to the wall clock — quoting the last basis alone is \
             what made `gate-runs.md` §3 lead 2 read `wall-clock` beside `audio.master: true`. {}",
            selection_basis(picture),
            picture.selected_by_audio,
            picture.selected_by_wall_clock,
            picture
                .selection
                .map(|basis| basis.code())
                .unwrap_or("none"),
            picture.audio_description
        ),
        format!(
            "Audio synchronisation policy: the fixed-step clock masters the simulation and every \
             Run executes at the established rate whatever the device does; the audio clock \
             masters picture selection, and only when a real endpoint was opened. Here it {}. The \
             constant offset between the two is the service's priming lead, and the measured \
             difference is reported as clock drift, never corrected.",
            if audio.master {
                "did: selection read the audio clock"
            } else if audio.attached {
                "did not: the service ran with no audible endpoint, so selection stayed on the \
                 wall clock"
            } else {
                "did not: no audio service was attached"
            },
        ),
        "Combined Run+picture gate is reported UNCALIBRATED: the GUI lane is a wall-clock swap \
         interval, not the thread-CPU delta the legacy report differenced. An uncalibrated window \
         can never pass, which is the ported refusal rule."
            .to_owned(),
        format!(
            "CPU proxy for every per-Run stage figure: {}. {}",
            metrics::CPU_PROXY,
            simulation.calibration.statement(),
        ),
        "Picture preparation is reported separately and is never a term in the legacy CPU ratio: \
         legacy-cpu-baseline.md section 4 records that its legacy half is unrecoverable, not \
         merely unrecorded."
            .to_owned(),
        format!(
            "Snapshot mailbox: {} leases offered, {} taken by the picture worker, {} superseded before selection, {} still queued, {} poll(s) found nothing eligible at capacity (the selector's tick lagged the newest publication by more than the depth). Every one of those Runs executed; a superseded lease is a picture the presenter never saw, not a dropped Run.",
            mailbox.offered,
            mailbox.taken,
            mailbox.superseded,
            mailbox.queued,
            mailbox.starved_full,
        ),
        format!(
            "Camera: {}. Message: {}.",
            presenter.last_camera().unwrap_or("none presented"),
            presenter.last_message().unwrap_or("none presented"),
        ),
        format!(
            "Last tick-tagged presentation: {}.",
            presenter
                .counters
                .last_tick()
                .map_or("none".to_owned(), |tick| tick.to_string()),
        ),
        format!(
            "Loading service: {} packages requested, {} loaded, {} unavailable, {} evicted; {} \
             map job(s) requested, {} prepared, {} unavailable, {} evicted, {} not named by the \
             PreparedEvent dependency list; {} active bytes (peak {}) against the {} MiB cache, \
             {} job(s) still queued. Both job kinds run on the one bounded coordinator and share \
             the one budget.",
            picture.loading.requested,
            picture.loading.loaded,
            picture.loading.failed,
            picture.loading.evicted,
            picture.loading.maps_requested,
            picture.loading.maps_loaded,
            picture.loading.maps_failed,
            picture.loading.maps_evicted,
            picture.loading.maps_undiscovered,
            picture.loading.active_bytes,
            picture.loading.peak_bytes,
            crate::picture_worker::PACKAGE_CACHE_BYTES / (1024 * 1024),
            picture.loading.queued,
        ),
        format!(
            "Map scene: {} of {} picture(s) carried a map ({} without one), {} picture(s) buffered \
             on a map that was not prepared yet; mean {} draw items per picture with a map. Last: \
             {}. Presenter: {}. Shadow pass: {}. The map is one package at model_index {} with \
             `receiver` from its own terrain, so it paints before the actors inside bucket 0 and \
             `PaintList::shadow_resolve_index` sits between them.",
            picture.map_pictures,
            picture.prepared,
            picture.prepared.saturating_sub(picture.map_pictures),
            picture.map_buffering,
            if picture.map_pictures == 0 {
                "n/a".to_owned()
            } else {
                format!(
                    "{:.1}",
                    picture.map_items_total as f64 / picture.map_pictures as f64
                )
            },
            match (picture.map_scene.as_deref(), picture.map_animation_frame) {
                (Some(scene), Some(frame)) => format!(
                    "{scene} · map animation frame background+0x718 {frame} (set values, debug) · live light rate {}",
                    picture.map_live_lights.as_deref().unwrap_or("not sampled")
                ),
                (Some(scene), None) => format!(
                    "{scene} · map animation frame none, so every non-WLD_ light keeps create tree's authored light+0x22C"
                ),
                (None, _) => "no map was prepared".to_owned(),
            },
            format!(
                "{} of {} collected picture(s) carried a map; last {}",
                presenter.map_pictures().0,
                presenter.map_pictures().0 + presenter.map_pictures().1,
                presenter
                    .last_map()
                    .unwrap_or("none was presented with a map"),
            ),
            presenter.map_shadows().map_or(
                "no map scene is uploaded".to_owned(),
                |(volumes, selected, groups)| format!(
                    "{volumes} prepared volume(s), {selected} selected caster(s), {} of {} RLF2 \
                     groups attached; retained volumes: {}",
                    groups.0,
                    groups.1,
                    presenter.shadow_volume_stats().map_or(
                        "no shadowed picture yet".to_owned(),
                        |stats| format!(
                            "{} batches, {} unchanged, {} rewritten, {} grown, {} allocated, {} \
                             evicted, {} retained GPU vertex bytes, {} retained CPU bytes; last \
                             frame {} changed, {} write calls, {} initializations, {} uploaded bytes",
                            stats.batches,
                            stats.unchanged,
                            stats.rewritten,
                            stats.grown,
                            stats.allocated,
                            stats.evicted,
                            stats.retained_bytes,
                            stats.retained_cpu_bytes,
                            stats.frame_changed,
                            stats.frame_write_calls,
                            stats.frame_initializations,
                            stats.frame_uploaded_bytes
                        )
                    )
                )
            ),
            crate::map_view::MAP_MODEL_INDEX,
        ),
        format!(
            "Frame buffers: {FRAME_BUFFER_SETS} sets ({free_sets} free at the end), {stalls} \
             acquisitions found none free, {} preparation stalls, {} prepared pictures superseded \
             after CPU preparation when a newer eligible snapshot was already waiting, \
             {uncollected} prepared pictures superseded before collection, {} uploads, {} retired \
             layouts, {} stale packets, {} refused rebuilds, {} packets rendered nothing under a \
             refused layout.",
            picture.buffer_stalls,
            picture.superseded_after_preparation,
            presenter.uploads(),
            presenter.retired_layouts(),
            presenter.stale_packets(),
            presenter.refusals().0,
            presenter.refusals().1,
        ),
        format!(
            "Actors: {} drawn of {} published in the last picture, {} of {} over the run (mean {} \
             drawn per picture). A published actor with no loaded package or with its no-render \
             bit set is counted and not drawn.",
            picture.actors_drawn,
            picture.actors_published,
            picture.actors_drawn_total,
            picture.actors_published_total,
            if picture.prepared == 0 {
                "n/a".to_owned()
            } else {
                format!(
                    "{:.2}",
                    picture.actors_drawn_total as f64 / picture.prepared as f64
                )
            },
        ),
        format!(
            "Layout generations: {} of {} pictures reused the previous generation ({}), {} \
             replaced it, {} generations in all. A generation is topology — the ordered (model \
             index, disk, tree segment) of the placements that resolved — so a picture whose \
             actors only moved or were re-posed keeps it.",
            picture.layout_reused,
            picture.layout_reused + picture.layout_replaced,
            picture
                .layout_reuse_rate
                .map_or("n/a".to_owned(), |rate| format!("{rate:.4}")),
            picture.layout_replaced,
            picture.layout_generation,
        ),
        format!(
            "Published pose: {} pose(s) bridged onto a tree, {} track(s) published, {} bound to a node, {} named none ({}); {} per-axis rotation lane(s) published, {} track(s) converted through max euler and {} left unconverted for want of an axis-2 channel; {} placement(s) published a pitch or a roll. Prepared paint lists: {} reused, {} built — the paint list reads a pose only through visibility and the colour rate, so a tick that only moved an actor reuses it.",
            picture.poses_applied,
            picture.pose_tracks,
            picture.pose_tracks_bound,
            picture.pose_tracks_unbound,
            if picture.pose_unbound_names.is_empty() {
                "none named".to_owned()
            } else {
                format!(
                    "{}{}",
                    picture.pose_unbound_names.join(", "),
                    if picture.pose_unbound_names_overflow == 0 {
                        String::new()
                    } else {
                        format!(
                            " and {} further distinct name(s)",
                            picture.pose_unbound_names_overflow
                        )
                    }
                )
            },
            picture.pose_rotation_axis_lanes,
            picture.pose_rotation_axis_applied,
            picture.pose_rotation_axis_unconverted,
            picture.placements_not_yaw_only,
            picture.paint_reused,
            picture.paint_built,
        ),
        format!(
            "Face and look: {} polygon object+0x7D0 UV-shift lane(s) on {} track(s) (FAS types 249..260 with eye control process's pair over lanes 0/1); {} set morph value weight(s) bound to MorphObject; {} head-look joint(s) turned by inverse kinematics and {} actor(s) whose package carries no LOOK node.",
            picture.pose_uv_shift_lanes,
            picture.pose_uv_shift_tracks,
            picture.pose_morph_weights,
            picture.pose_head_look_joints,
            picture.pose_head_look_without_look_node,
        ),
        format!(
            "Upload policy: {}. {} upload(s) a content change forced, {} picture(s) drawn with \
             geometry uploaded for an earlier tick's placements and poses. The presenter's own \
             count agrees with the worker's: {} of {} collected picture(s) kept their layout \
             generation, and the last one it drew held {} of {} published actors.",
            presenter.pose_upload.label(),
            presenter.content_uploads(),
            presenter.stale_content(),
            presenter.layout_reuse().0,
            presenter.layout_reuse().1,
            presenter.last_actors().0,
            presenter.last_actors().1,
        ),
        format!("Content rewrites: {}", presenter.rewrite_summary()),
    ];
    notes.extend(presenter.notes().iter().cloned());
    notes.extend(picture.diagnostics.iter().cloned());
    notes.extend(simulation.diagnostics.iter().cloned());
    notes.extend(extra_notes);
    for seek in &simulation.seek_reports {
        notes.push(format!(
            "Seek to {}: restored checkpoint {}, replayed {} Runs, digest {}{}",
            seek.target,
            seek.from_checkpoint,
            seek.replayed,
            if seek.digest.is_empty() {
                "(none)"
            } else {
                &seek.digest
            },
            if seek.cancelled { ", cancelled" } else { "" },
        ));
    }
    let report = metrics::PlaybackReport {
        schema: "lycoris.playback-run.v1",
        event: request.label(),
        backend: backend.to_owned(),
        adapter: adapter.to_owned(),
        ticks_requested: request.ticks.unwrap_or_default(),
        runs_executed: simulation.runs_executed,
        final_tick: simulation.tick.0,
        session_state: simulation.unsupported_pause.as_ref().map_or_else(
            || simulation.phase.label(),
            |message| format!("accuracy paused: {message}"),
        ),
        peak_debt_ticks: simulation.peak_debt_ticks,
        final_debt_ticks: simulation.debt_ticks,
        counters: presenter.counters,
        picture_supersedes: simulation.superseded_snapshots,
        publication_refusals: simulation.publication_refusals,
        buffering_events: simulation
            .buffering_events
            .saturating_add(picture.buffering_pictures),
        history_peak_entries: simulation.history.peak_entries,
        history_peak_bytes: simulation.history.peak_bytes,
        checkpoints_retained: simulation.checkpoints,
        checkpoint_bytes: simulation.checkpoint_bytes,
        selection_basis: selection_basis(picture).to_owned(),
        notes,
    };
    let mut json = metrics::report_json(
        &report,
        &timings,
        cpu.as_ref(),
        tail.as_ref(),
        startup,
        &run_stages,
        run_and_picture.as_ref(),
    );
    // The pacing mode as a machine-readable fact, beside the note above.
    json["playback"]["fast_forward"] = serde_json::json!({
        "unpaced_until_tick": simulation.fast_forward_until,
        "unpaced_runs": simulation.fast_forward_runs,
        "used": simulation.fast_forward_runs > 0,
    });
    json["playback"]["capture_hold"] = serde_json::json!({
        "released_by_painted_picture": simulation.capture_holds_released,
        "expired": simulation.capture_holds_expired,
        "timeout_seconds": crate::simulation_worker::CAPTURE_HOLD_TIMEOUT_SECONDS,
    });
    json["memory"]["parsed_clip_cache"] =
        metrics::parsed_clip_cache_json(simulation.parsed_clip_cache);
    json["memory"]["particle_cache"] = metrics::particle_cache_json(simulation.particle_cache);
    json["policy"] = playback_policy_json(simulation.playback_policy.as_deref());
    json["playback"]["unsupported_pause"] =
        serde_json::json!(simulation.unsupported_pause.as_deref());
    let (overlay_pictures, overlay_items, overlay_windows, overlay_pages) =
        presenter.overlay_counters();
    if let Some(object) = json.as_object_mut() {
        object.insert("audio".to_owned(), metrics::audio_report_json(audio));
        // The 2-D pass's own figures, beside the picture counters and never
        // inside them: a picture is composited after it is drawn, so an
        // overlay that drew nothing is still a presented picture.
        object.insert(
            "overlay".to_owned(),
            serde_json::json!({
                "composited_pictures": overlay_pictures,
                "items_drawn": overlay_items,
                "presented_ticks_with_an_open_window": overlay_windows,
                "of_those_with_a_published_page": overlay_pages,
                "obi_band_pictures": presenter.overlay_obi_counters().0,
                "obi_band_quads": presenter.overlay_obi_counters().1,
                "last": presenter.last_overlay(),
                "last_message": presenter.last_message(),
                "open_window_tick_spans": presenter.overlay_spans().open_windows
                    .iter().map(|span| serde_json::json!([span.0, span.1])).collect::<Vec<_>>(),
                "published_page_tick_spans": presenter.overlay_spans().published_pages
                    .iter().map(|span| serde_json::json!([span.0, span.1])).collect::<Vec<_>>(),
                "note": "composited_pictures counts presented pictures whose 2-D pass ran; a tick with an open window and no published page draws its name plate and its fades and states the absence. The tick spans are bounded and are the first ones the run produced, not the whole list; the counters above are complete.",
            }),
        );
    }
    let mut lines = metrics::report_lines(
        &report,
        &timings,
        cpu.as_ref(),
        &run_stages,
        run_and_picture.as_ref(),
    );
    if let Some(cache) = simulation.particle_cache {
        lines.push(format!(
            "NOTE Map particle source cache: {} map lookups, {} active bytes, {} evictable \
             bytes; active shared packs cannot be evicted. World/history/checkpoint \
             charges may overlap; these figures are not additive RSS.",
            cache.maps, cache.active_bytes, cache.evictable_bytes,
        ));
    }
    if let Some(cache) = simulation.parsed_clip_cache {
        lines.push(format!(
            "NOTE Parsed animation cache: {} clips, {} retained bytes of {} allowance, \
             {} raw-parse fallbacks, {} allocation refusals; additional parsed storage only, \
             excluding raw clip bytes and other provider caches.",
            cache.clips,
            cache.retained_bytes,
            cache.budget_bytes,
            cache.fallbacks,
            cache.allocation_refusals,
        ));
    }
    lines.push(format!(
        "NOTE Loader CPU material preparation: {} decoded, {} deferred, {} immutable bytes, \
         {} pixels; material bytes are already included in the 512 MiB active-cache accounting.",
        picture.loading.materials_decoded,
        picture.loading.materials_deferred,
        picture.loading.material_bytes,
        picture.loading.material_pixels,
    ));
    lines.push(format!(
        "NOTE Overlay: {overlay_pictures} presented picture(s) composited a 2-D pass drawing {overlay_items} item(s); {overlay_windows} presented tick(s) had an open message window and {overlay_pages} of those had a published laid page (spans {:?}); {} picture(s) carried letterbox's band, {} band quad(s) in total (the package's own obi_Top/obi_Under quads unless a NOTE says it could not be read). Last: {}",
        presenter.overlay_spans().open_windows,
        presenter.overlay_obi_counters().0,
        presenter.overlay_obi_counters().1,
        presenter.last_overlay().unwrap_or("none"),
    ));
    lines.extend(metrics::audio_report_lines(audio));
    for note in &report.notes {
        lines.push(format!("NOTE {note}"));
    }
    RunReport {
        report,
        timings,
        cpu,
        tail,
        startup: startup.cloned(),
        lines,
        json,
    }
}

/// Write a run report beside its peers.
pub fn save_report(report: &RunReport, directory: &Path, stem: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    let json_path = directory.join(format!("{stem}.json"));
    std::fs::write(
        &json_path,
        format!("{}\n", serde_json::to_string_pretty(&report.json)?),
    )?;
    let text_path = directory.join(format!("{stem}.log"));
    std::fs::write(&text_path, format!("{}\n", report.lines.join("\n")))?;
    Ok(json_path)
}

// ---------------------------------------------------------------------------
// The event/script browser index
// ---------------------------------------------------------------------------

/// One event file and the scripts it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub file: u32,
    pub scripts: Vec<usize>,
}

impl EventRow {
    /// Case-insensitive match over the event number and any script number, so
    /// `757`, `757/2` and `2` all select rows.
    pub fn matches(&self, term: &str) -> bool {
        let term = term.trim();
        if term.is_empty() {
            return true;
        }
        if let Some((file, script)) = term.split_once('/') {
            let file = file.trim().parse::<u32>().ok();
            let script = script.trim().parse::<usize>().ok();
            return file.is_none_or(|file| file == self.file)
                && script.is_none_or(|script| self.scripts.contains(&script));
        }
        self.file.to_string().contains(term)
            || self.scripts.iter().any(|script| script.to_string() == term)
    }
}

#[derive(Debug, Default)]
struct IndexState {
    rows: Vec<EventRow>,
    scanned: usize,
    total: usize,
    finished: bool,
    error: Option<String>,
}

/// The bounded, cancellable event-index scan.
pub struct EventIndex {
    state: Arc<Mutex<IndexState>>,
    cancel: Arc<AtomicBool>,
    running: bool,
}

impl Default for EventIndex {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(IndexState::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            running: false,
        }
    }
}

impl EventIndex {
    pub fn start(&mut self, path: PathBuf) {
        self.cancel.store(true, Ordering::Release);
        self.state = Arc::new(Mutex::new(IndexState::default()));
        self.cancel = Arc::new(AtomicBool::new(false));
        self.running = true;
        let state = Arc::clone(&self.state);
        let cancel = Arc::clone(&self.cancel);
        let _ = std::thread::Builder::new()
            .name("lycoris-event-index".to_owned())
            .spawn(move || {
                let outcome = (|| -> std::io::Result<Vec<EventRow>> {
                    let (mut source, _, _) = SessionSource::open(&path)?;
                    let rows = source.event_index(false, MAX_EVENT_FILES)?;
                    Ok(rows
                        .into_iter()
                        .map(|(file, scripts)| EventRow { file, scripts })
                        .collect())
                })();
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(mut state) = state.lock() {
                    match outcome {
                        Ok(rows) => {
                            state.scanned = rows.len();
                            state.total = rows.len();
                            state.rows = rows;
                        }
                        Err(error) => state.error = Some(error.to_string()),
                    }
                    state.finished = true;
                }
            });
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.running = false;
        if let Ok(mut state) = self.state.lock() {
            state.finished = true;
            state.error = Some("the event scan was cancelled".to_owned());
        }
    }

    pub fn rows(&self) -> Vec<EventRow> {
        self.state
            .lock()
            .map(|state| state.rows.clone())
            .unwrap_or_default()
    }

    pub fn finished(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.finished)
            .unwrap_or(true)
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().ok().and_then(|state| state.error.clone())
    }

    pub fn is_running(&self) -> bool {
        self.running && !self.finished()
    }
}

// ---------------------------------------------------------------------------
// The workspace
// ---------------------------------------------------------------------------

/// Which inspector section is open. Plan section 4 names four.
///
/// The inspector is research tooling and a release build has none of it, so
/// the selection is retained but unread there.
#[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inspector {
    Actors,
    Script,
    Audio,
    Timing,
    Profile,
}

impl Inspector {
    pub const ALL: [Self; 5] = [
        Self::Actors,
        Self::Script,
        Self::Audio,
        Self::Timing,
        Self::Profile,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Actors => "Actors",
            Self::Script => "Script",
            Self::Audio => "Audio",
            Self::Timing => "Timing",
            Self::Profile => "Profile",
        }
    }
}

/// The Cutscenes workspace's own selection, transport and panel state.
///
/// It holds **no** GPU resource: the presenter does, and `sync` on the main
/// thread is what touches the device — the same rule `map_view` follows.
///
/// A release build compiles the inspector, the session-seed panel and the audio
/// settings panel out; the few fields only those panels read stay declared, so
/// the two builds keep one struct and one `Default`.
#[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]
pub struct CutsceneState {
    pub source: Option<PathBuf>,
    pub build: GameBuild,
    pub index: EventIndex,
    pub selection: Option<usize>,
    pub script: usize,
    pub search: String,
    pub seed: u32,
    /// Editable `[cfg+0x830]` saved-world input for the next Play.
    pub current_character: u16,
    /// Editable saved-world input for the next Play. The cutscene event does
    /// not own this word; the ordinary viewer exposes it as day and time.
    pub clock_day: i32,
    pub clock_hour: u8,
    pub clock_minute: u8,
    pub mode: u8,
    pub tick_limit: String,
    pub step: u32,
    pub seek_target: u64,
    /// [`PlayRequest::fast_forward`] for the next Play, set only by
    /// `--play-fast-forward`. An interactive Play leaves it `None` and is paced
    /// exactly as it always was.
    pub fast_forward: Option<u64>,
    /// [`PlayRequest::capture_hold`] for the next Play, set only by
    /// `--play-capture`. An interactive Play captures nothing and holds nowhere.
    pub capture_hold: Option<u64>,
    /// Ordered post-egui diagnostic captures for the next automated Play.
    pub window_capture_holds: Vec<u64>,
    /// Paced lead before each post-egui diagnostic capture.
    pub window_capture_fast_forward_lead: Option<u64>,
    /// Next-Play choices scoped to an event, so browsing another script cannot
    /// accidentally reuse the previous event's starting-map override.
    pub starting_maps: std::collections::BTreeMap<(u32, u32), u32>,

    pub debug_block: bool,
    /// `--play-input TICK:KEY`, in tick order: session buttons a measured run
    /// delivers by itself so a live chooser can be **exercised** rather than
    /// reasoned about. Empty for every interactive Play.
    pub scripted_input: Vec<ScriptedPress>,
    /// `FILE/SCRIPT` of the session the transport last started, for the pages
    /// that name what is playing. Empty before the first Play.
    playing_label: String,
    /// How many of [`Self::scripted_input`] have been sent.
    scripted_input_sent: usize,
    /// One line per delivered press: what was asked for, and the executed tick
    /// it was actually sent at. Printed by `--play`'s report.
    pub scripted_input_log: Vec<String>,
    pub inspector: Inspector,
    pub fullscreen: bool,
    /// The release UI's Audio section (output device, volume, dual-language
    /// recording) is folded under a toggle on the settings line; this is it.
    pub show_audio_settings: bool,
    pub presenter: Presenter,
    pub runtime: Option<PlaybackRuntime>,
    /// The source-qualified base, optional continued result, and explicit
    /// named viewer-profile lifecycle for the next Play.
    pub profiles: SessionProfiles,
    profile_editor_character: u16,
    profile_party: [u16; 5],
    profile_money: u32,
    profile_outfit_item: u16,
    profile_weapon_item: u16,
    profile_accessory_item: u16,
    profile_quantity: u8,
    profile_play_after_init: bool,
    pub failures: Vec<String>,
    /// Set when the transport queue refused a command.
    pub transport_note: Option<String>,
    /// What the audio lane of the next started runtime is asked to do.
    ///
    /// It is **on** by default, derived from [`Self::settings`]: the console
    /// plays sound and so does the legacy viewer, which opens its device
    /// unconditionally on every Play (`model_viewer.py:7591`) with no enable
    /// flag at all. `--play-audio` still overwrites this for a measured run.
    pub audio: AudioOptions,
    /// The persisted settings the audio lane is built from. Loaded by
    /// [`Self::load_settings`]; a workspace that never loads them keeps the
    /// defaults and says so.
    pub settings: AppSettings,
    /// The native picker for the three SAC reference tables, while it is open.
    tables_picker: Option<crate::source_picker::SourcePicker>,
    /// The dual-language recording mode's second-voice-source picker.
    voice_source_2_picker: Option<crate::source_picker::SourcePicker>,
    /// The editable text of the second voice source path, so a path can be
    /// typed or pasted as well as browsed for.
    voice_source_2_text: String,
    /// The message overlay's per-source assets, loaded beside the session.
    overlay_assets: Arc<Mutex<OverlayAssetState>>,
    movie_bridge: crate::movie_view::MovieBridge,
    /// Clone of the shell-owned output route. Unit tests that construct this
    /// workspace directly retain the detached default and get a private
    /// headless endpoint only if they start playback.
    media_output: crate::media_output::MediaOutputClient,
}

/// One `--play-input TICK:KEY` press.
///
/// A verification-only input path: it exists so a run can *exercise* a live
/// chooser instead of asserting that its wiring looks right, and it can express
/// nothing a player at the keyboard could not press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptedPress {
    /// The executed tick at or after which the press is sent.
    pub tick: u64,
    pub input: lycoris_engine::message::WindowInput,
}

/// Parse `--play-input` values: `TICK:KEY`, comma-separated and repeatable.
///
/// KEY is the four the keyboard binds — `up`, `down`, `confirm` (Enter) and
/// `cancel` (Escape) — because those are the four `WindowInput` carries.
pub fn parse_scripted_input(specs: &[String]) -> Result<Vec<ScriptedPress>, String> {
    use lycoris_engine::message::WindowInput;
    let mut out: Vec<ScriptedPress> = Vec::new();
    for spec in specs {
        for part in spec.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (tick, key) = part
                .split_once(':')
                .ok_or_else(|| format!("--play-input expects TICK:KEY, got {part:?}"))?;
            let tick: u64 = tick
                .trim()
                .parse()
                .map_err(|_| format!("--play-input: {tick:?} is not a tick"))?;
            let input = match key.trim().to_ascii_lowercase().as_str() {
                "up" | "arrowup" => WindowInput::Up,
                "down" | "arrowdown" => WindowInput::Down,
                "previous-tab" | "pageup" | "l1" => WindowInput::PreviousTab,
                "next-tab" | "pagedown" | "r1" => WindowInput::NextTab,
                "confirm" | "enter" | "return" => WindowInput::Confirm,
                "cancel" | "escape" | "esc" => WindowInput::Cancel,
                other => {
                    return Err(format!(
                        "--play-input: {other:?} is not a session button; use up, down, confirm \
                         or cancel"
                    ));
                }
            };
            out.push(ScriptedPress { tick, input });
        }
    }
    out.sort_by_key(|press| press.tick);
    Ok(out)
}

/// The message overlay's assets, as the loader thread leaves them.
#[derive(Default)]
pub enum OverlayAssetState {
    #[default]
    Idle,
    Loading,
    Ready(Arc<crate::live_message::OverlayAssets>),
    Failed(String),
}

impl OverlayAssetState {
    /// The one line the Audio inspector shows for the overlay's own assets.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "dialogue overlay: no source attached yet".to_owned(),
            Self::Loading => "dialogue overlay: reading the font, roster names and 2-D page".into(),
            Self::Ready(assets) => format!("dialogue overlay: ready ({})", assets.notes.join("; ")),
            Self::Failed(reason) => format!(
                "dialogue overlay: not available ({reason}); the picture is drawn without its message and the reason is this line, not an empty window"
            ),
        }
    }
}

impl Default for CutsceneState {
    fn default() -> Self {
        Self {
            source: None,
            build: GameBuild::Unknown,
            index: EventIndex::default(),
            selection: None,
            script: 1,
            search: String::new(),
            // `rng::boot_seed` derives the console's own from an EE timer at
            // boot; there is no defensible constant, so the viewer states the
            // one it used and lets it be changed.
            seed: 1,
            current_character: crate::playback::DEFAULT_CURRENT_CHARACTER,
            clock_day: 0,
            clock_hour: 13,
            clock_minute: 0,
            mode: 1,
            tick_limit: String::new(),
            step: 1,
            seek_target: 0,
            fast_forward: None,
            capture_hold: None,
            window_capture_holds: Vec::new(),
            window_capture_fast_forward_lead: None,
            starting_maps: std::collections::BTreeMap::new(),
            debug_block: false,
            scripted_input: Vec::new(),
            playing_label: String::new(),
            scripted_input_sent: 0,
            scripted_input_log: Vec::new(),
            inspector: Inspector::Timing,
            fullscreen: false,
            show_audio_settings: false,
            // A cutscene player shows the cutscene's own camera. The free
            // camera stays one click away in the transport strip, and a Run
            // that published no `CameraFrame` falls back to it and says so.
            presenter: Presenter::with_script_camera(),
            runtime: None,
            profiles: SessionProfiles::default(),
            profile_editor_character: 1,
            profile_party: [1, 0, 0, 0, 0],
            profile_money: 0,
            profile_outfit_item: 338,
            profile_weapon_item: 81,
            profile_accessory_item: 584,
            profile_quantity: 1,
            profile_play_after_init: false,
            failures: Vec::new(),
            transport_note: None,
            audio: AudioOptions::from_settings(&AudioSettings::default()),
            settings: AppSettings::default(),
            tables_picker: None,
            voice_source_2_picker: None,
            voice_source_2_text: String::new(),
            overlay_assets: Arc::new(Mutex::new(OverlayAssetState::Idle)),
            movie_bridge: crate::movie_view::MovieBridge::default(),
            media_output: crate::media_output::MediaOutputClient::detached(),
        }
    }
}

impl CutsceneState {
    pub fn set_media_output(&mut self, media_output: crate::media_output::MediaOutputClient) {
        self.media_output = media_output;
    }

    pub fn set_movie_bridge(&mut self, bridge: crate::movie_view::MovieBridge) {
        self.movie_bridge = bridge;
    }
    pub fn attach_source(&mut self, path: PathBuf, build: GameBuild) {
        self.stop();
        self.build = build;
        self.profiles.attach_source(path.clone(), build);
        self.index.start(path.clone());
        self.start_overlay_assets(&path);
        self.source = Some(path);
        self.selection = None;
    }

    /// Read the persisted settings and rebuild the audio lane's options.
    ///
    /// Called once by the shell. A workspace that never calls it keeps the
    /// defaults — audio on, no tables, unity volume — and the settings panel
    /// says the file was not read.
    pub fn load_settings(&mut self) {
        self.settings = AppSettings::load();
        self.apply_settings();
    }

    /// Rebuild [`Self::audio`] from [`Self::settings`]. The lane is built when
    /// a session starts, so a change here takes effect at the next Play; the
    /// panel says so rather than pretending a running device was retuned.
    pub fn apply_settings(&mut self) {
        self.audio = AudioOptions::from_settings(&self.settings.audio);
        self.presenter
            .set_texture_filter(self.settings.texture_filter);
        self.presenter
            .set_texture_filtering(self.settings.texture_filtering);
        self.presenter.depth_of_field_enabled = self.settings.depth_of_field.enabled();
    }

    /// Start the overlay assets for `path` on their own thread.
    ///
    /// They are a **read of the source**, so they belong beside the loading
    /// service and not on the UI thread: `OverlayAssets::load_with_font` opens the
    /// source, identifies the build from its own evidence and decodes the font
    /// container, the character parameter records and one 2-D texture page.
    fn start_overlay_assets(&mut self, path: &Path) {
        let slot = Arc::clone(&self.overlay_assets);
        if let Ok(mut state) = slot.lock() {
            *state = OverlayAssetState::Loading;
        }
        let path = path.to_path_buf();
        // The message-font request travels with the load: resolving it needs
        // the release the source identifies as, which `OverlayAssets` reads on
        // this same thread.
        let font_request = self.settings.message_font.clone();
        if std::thread::Builder::new()
            .name("lycoris-overlay-assets".to_owned())
            .spawn(move || {
                let outcome =
                    crate::live_message::OverlayAssets::load_with_font(&path, &font_request);
                if let Ok(mut state) = slot.lock() {
                    *state = match outcome {
                        Ok(assets) => OverlayAssetState::Ready(Arc::new(assets)),
                        Err(error) => OverlayAssetState::Failed(error.to_string()),
                    };
                }
            })
            .is_err()
            && let Ok(mut state) = self.overlay_assets.lock()
        {
            *state = OverlayAssetState::Failed("the loader thread could not start".to_owned());
        }
    }

    /// The overlay assets, once the loader thread has them.
    fn overlay_assets(&self) -> Option<Arc<crate::live_message::OverlayAssets>> {
        match &*self.overlay_assets.lock().ok()? {
            OverlayAssetState::Ready(assets) => Some(Arc::clone(assets)),
            _ => None,
        }
    }

    fn message_font_line(&mut self, ui: &mut Ui) {
        use lycoris_render::font_glyphs::MessageFont;
        let assets = self.overlay_assets();
        let refusal = assets
            .as_ref()
            .and_then(|assets| lycoris_render::font_glyphs::switchable(assets.build).err());
        let status = assets
            .as_ref()
            .map(|assets| assets.message_font_status.clone())
            .unwrap_or_else(|| "message font: no source loaded".to_owned());
        ui.label("Message font");
        let mut chosen = self.settings.message_font.mode;
        // The cuts the owner actually has, by their own file names. The
        // default is the one the fit against disc file 26 picked; a face the
        // user named with --message-font-file still wins over all of them.
        let installed = lycoris_render::font_glyphs::available_cuts();
        let mut cut = self
            .settings
            .message_font
            .cut
            .unwrap_or(lycoris_render::font_glyphs::DEFAULT_CUT);
        ui.add_enabled_ui(refusal.is_none(), |ui| {
            for mode in MessageFont::ALL {
                ui.selectable_value(&mut chosen, mode, mode.label());
            }
            if chosen == MessageFont::TektonPro {
                if installed.is_empty() {
                    ui.weak("no cut found");
                } else {
                    egui::ComboBox::from_id_salt("message-font-cut")
                        .selected_text(cut.label())
                        .show_ui(ui, |ui| {
                            for (available, path) in &installed {
                                ui.selectable_value(&mut cut, *available, available.label())
                                    .on_hover_text(format!(
                                        "{}\nhorizontal scale {:.4}, outline grown {:+.2} cell \
                                         units, fill IoU against 0026 {:.3}",
                                        path.display(),
                                        available.x_scale(),
                                        available.grow(),
                                        available.fit().iou,
                                    ));
                            }
                        });
                }
            }
        });
        if let Some(reason) = &refusal {
            ui.weak("Japanese release").on_hover_text(reason.clone());
        } else if chosen != self.settings.message_font.mode
            || (chosen == MessageFont::TektonPro && Some(cut) != self.settings.message_font.cut)
        {
            self.settings.message_font.mode = chosen;
            if chosen == MessageFont::TektonPro {
                self.settings.message_font.cut = Some(cut);
            }
            self.settings.save();
            if let Some(path) = self.source.clone() {
                self.start_overlay_assets(&path);
            }
        }
        ui.small(status);
    }

    /// The one line the Audio inspector shows for the overlay's assets.
    fn overlay_label(&self) -> String {
        self.overlay_assets.lock().map_or_else(
            |_| "dialogue overlay: state unavailable".to_owned(),
            |state| state.label(),
        )
    }

    fn sync_controls_from_profile(&mut self) {
        let Some(ready) = self.profiles.profile_ready() else {
            return;
        };
        self.current_character = ready.state.config.current_character();
        self.profile_editor_character = self.current_character.max(1);
        self.profile_party = ready.state.config.party();
        let clock = ready.state.config.world_clock();
        let raw = clock.counters[usize::from(clock.selected & 1)];
        let parts = lycoris_engine::world::clock::TimeParts::split(raw);
        self.clock_day = parts.day;
        self.clock_hour = u8::try_from(parts.hour).unwrap_or(0);
        self.clock_minute = u8::try_from(parts.minute).unwrap_or(0);
        self.profile_money = ready
            .state
            .people
            .get(u32::from(self.profile_editor_character))
            .map_or(0, lycoris_engine::personal::PersonalData::money);
    }

    fn observe_runtime_result(&mut self) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let status = runtime.status();
        if self.profiles.is_initialized()
            && let PlaybackPhase::Failed { message } = &status.phase
            && (message.contains("session seed source revision does not match")
                || message.contains("session seed game build does not match"))
        {
            self.profiles
                .invalidate_after_runtime_source_mismatch(message);
            return;
        }
        if let Some(result) = status.session_result {
            self.profiles.observe_result(result);
        }
    }

    fn poll_profile_import(&mut self, ctx: &egui::Context) {
        let Some(result) = self.profiles.poll_import() else {
            if self.profiles.import_picker.is_some()
                || matches!(self.profiles.initializer_state(), InitializerState::Loading)
            {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            return;
        };
        match result {
            Ok(false) => {}
            Ok(true) => {
                self.sync_controls_from_profile();
                if std::mem::take(&mut self.profile_play_after_init) {
                    self.play();
                }
            }
            Err(error) => self
                .failures
                .push(format!("Import extracted title save: {error}")),
        }
    }

    fn initializer_window(&mut self, ctx: &egui::Context) {
        if !self.profiles.prompt_open {
            return;
        }
        let mut open = true;
        let state = self.profiles.initializer_state();
        let mut initialize = None;
        let mut begin_import = false;
        egui::Window::new("Initialize persistent event state")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    "Choose the source-qualified state cloned into Play. No event starts until you initialize it.",
                );
                ui.separator();
                ui.radio_value(
                    &mut self.profiles.choice,
                    InitializerChoice::FreshDefaults,
                    "Fresh defaults (recommended)",
                )
                .on_hover_text(
                    "Copies source character parameters, applies the proved event 800/2 opening state, and selects Jack, his party, and the title clock. The selected cutscene owns its map.",
                );
                ui.radio_value(
                    &mut self.profiles.choice,
                    InitializerChoice::Import,
                    "Import validated extracted title payload",
                )
                .on_hover_text("Accepts only the extracted current-format version-5 title payload. This is an import, not a viewer-profile save.");
                ui.radio_value(
                    &mut self.profiles.choice,
                    InitializerChoice::BlankResearch,
                    "Blank research state",
                )
                .on_hover_text("Explicit all-zero research input; it is not a normal game default.");
                ui.separator();
                match &state {
                    InitializerState::Loading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(state.label());
                        });
                    }
                    InitializerState::Failed(_) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, state.label());
                    }
                    _ => {
                        ui.small(state.label());
                    }
                }
                ui.horizontal(|ui| {
                    if self.profiles.choice == InitializerChoice::Import {
                        if ui.button("Choose extracted title payload…").clicked() {
                            begin_import = true;
                        }
                        if self.profiles.import_picker.is_some() {
                            ui.spinner();
                        }
                    } else if ui
                        .add_enabled(
                            matches!(state, InitializerState::Ready(_)),
                            egui::Button::new("Initialize and Play"),
                        )
                        .clicked()
                    {
                        initialize = Some(self.profiles.choice);
                    }
                    if ui.button("Cancel").clicked() {
                        self.profile_play_after_init = false;
                        self.profiles.prompt_open = false;
                    }
                });
            });
        if !open {
            self.profile_play_after_init = false;
            self.profiles.prompt_open = false;
        }
        if begin_import && let Err(error) = self.profiles.begin_import() {
            self.failures
                .push(format!("Import extracted title save: {error}"));
        }
        if let Some(choice) = initialize {
            match self.profiles.initialize(choice) {
                Ok(()) => {
                    self.sync_controls_from_profile();
                    if std::mem::take(&mut self.profile_play_after_init) {
                        self.play();
                    }
                }
                Err(error) => self.failures.push(format!("Initialize profile: {error}")),
            }
        }
    }

    #[cfg(any(debug_assertions, feature = "debug-ui"))]
    fn profile_panel(&mut self, ui: &mut Ui) {
        ui.label(self.profiles.status.clone());
        for line in self.profiles.provenance_lines() {
            ui.small(line);
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.profiles.has_result(), egui::Button::new("Continue from result"))
                .on_hover_text("Use the paused/completed runtime copy for the next Play without changing the base profile.")
                .clicked()
                && let Err(error) = self.profiles.continue_from_result()
            {
                self.failures.push(format!("Continue from result: {error}"));
            }
            if ui
                .add_enabled(self.profiles.has_result(), egui::Button::new("Commit to profile"))
                .on_hover_text("Replace the in-memory base viewer profile with the captured runtime result.")
                .clicked()
            {
                match self.profiles.commit_result() {
                    Ok(()) => self.sync_controls_from_profile(),
                    Err(error) => self.failures.push(format!("Commit to profile: {error}")),
                }
            }
            if ui.button("Use base profile").clicked() {
                self.profiles.discard_continuation();
            }
        });
        ui.small(
            "Stop and natural event completion capture a result; neither commits it automatically.",
        );
        ui.separator();
        ui.label("Named viewer profile");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.profiles.profile_name)
                    .desired_width(150.0)
                    .hint_text("profile name"),
            );
            if ui.button("Save viewer profile").clicked()
                && let Err(error) = self.profiles.save_named()
            {
                self.failures.push(format!("Save viewer profile: {error}"));
            }
            if ui.button("Load viewer profile").clicked() {
                match self.profiles.load_named() {
                    Ok(_) => self.sync_controls_from_profile(),
                    Err(error) => self.failures.push(format!("Load viewer profile: {error}")),
                }
            }
        });
        let names = self.profiles.named_profiles();
        if !names.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.small("Available:");
                for name in names {
                    if ui.small_button(&name).clicked() {
                        self.profiles.profile_name = name;
                    }
                }
            });
        }
        ui.separator();
        if !self.profiles.is_initialized() {
            ui.weak("Press Play and initialize persistent state before editing it.");
            return;
        }
        ui.label("Character and party (next Play)");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.profile_editor_character)
                    .range(1..=304)
                    .prefix("personal ID "),
            );
            if ui.button("Edit character").clicked()
                && let Some(ready) = self.profiles.profile_ready()
                && let Some(person) = ready
                    .state
                    .people
                    .get(u32::from(self.profile_editor_character))
            {
                self.profile_money = person.money();
            }
            if ui.button("Set current character").clicked() {
                match self
                    .profiles
                    .edit_current_character(self.profile_editor_character)
                {
                    Ok(()) => self.current_character = self.profile_editor_character,
                    Err(error) => self.failures.push(format!("Current character: {error}")),
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Party");
            for (index, member) in self.profile_party.iter_mut().enumerate() {
                ui.add(
                    egui::DragValue::new(member)
                        .range(0..=304)
                        .prefix(format!("{}: ", index + 1)),
                );
            }
            if ui.button("Apply party").clicked()
                && let Err(error) = self.profiles.edit_party(self.profile_party)
            {
                self.failures.push(format!("Party: {error}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Money");
            ui.add(egui::DragValue::new(&mut self.profile_money).range(0..=99_999_999));
            if ui.button("Apply Money").clicked()
                && let Err(error) = self
                    .profiles
                    .edit_money(self.profile_editor_character, self.profile_money)
            {
                self.failures.push(format!("Money: {error}"));
            }
        });
        ui.small("Money is exposed through the proved character parameter 006 accessor. Other debug parameter labels remain hidden until their runtime accessors are owned.");
        ui.separator();
        ui.label("Source-validated equipment already in this character's native inventory bank");
        match self.profiles.equipment_lines(self.profile_editor_character) {
            Ok(lines) if lines.is_empty() => {
                ui.weak("This character has no kind-1/2/3 items in the selected profile.");
            }
            Ok(lines) => {
                for line in lines {
                    ui.small(line);
                }
            }
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, error.to_string());
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.profile_quantity)
                    .range(0..=255)
                    .prefix("quantity "),
            );
            ui.add(
                egui::DragValue::new(&mut self.profile_weapon_item)
                    .range(1..=1023)
                    .prefix("weapon item "),
            );
            if ui.button("Apply weapon").clicked()
                && let Err(error) = self.profiles.edit_equipment(
                    self.profile_editor_character,
                    self.profile_weapon_item,
                    1,
                    self.profile_quantity,
                )
            {
                self.failures.push(format!("Weapon: {error}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.profile_outfit_item)
                    .range(1..=1023)
                    .prefix("outfit item "),
            );
            if ui.button("Apply outfit").clicked()
                && let Err(error) = self.profiles.edit_equipment(
                    self.profile_editor_character,
                    self.profile_outfit_item,
                    2,
                    self.profile_quantity,
                )
            {
                self.failures.push(format!("Outfit: {error}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.profile_accessory_item)
                    .range(1..=1023)
                    .prefix("accessory item "),
            );
            if ui.button("Apply accessory").clicked()
                && let Err(error) = self.profiles.edit_equipment(
                    self.profile_editor_character,
                    self.profile_accessory_item,
                    3,
                    self.profile_quantity,
                )
            {
                self.failures.push(format!("Accessory: {error}"));
            }
        });
        ui.small("Item kind, equippable flag, model entity/selector and source model are checked. An absent item is refused because the console's special/normal bank predicate is still unresolved.");
        if !self.profiles.edit_notes.is_empty() {
            ui.collapsing("Profile edit provenance", |ui| {
                for note in &self.profiles.edit_notes {
                    ui.small(note);
                }
            });
        }
    }

    fn filtered(&self) -> Vec<EventRow> {
        let rows = self.index.rows();
        if self.search.trim().is_empty() {
            return rows;
        }
        rows.into_iter()
            .filter(|row| row.matches(&self.search))
            .collect()
    }

    /// Select the browser row for `file` and its `script`, as a click would.
    ///
    /// Returns false while the event index has not listed the file yet, so a
    /// caller polls rather than racing the index thread.
    pub fn select_event(&mut self, file: u32, script: usize) -> bool {
        let rows = self.filtered();
        let Some(index) = rows.iter().position(|row| row.file == file) else {
            return false;
        };
        self.selection = Some(index);
        self.script = script;
        true
    }

    /// What the event index refused, if anything.
    #[must_use]
    pub fn index_error(&self) -> Option<String> {
        self.index.error()
    }

    /// `--play-gui` cannot answer a modal. It names a deterministic capture
    /// request, so use the same recommended Fresh defaults choice the modal presents
    /// and wait until its source-qualified tables are ready.
    pub fn initialize_fresh_for_automation(&mut self) -> Result<bool, String> {
        if self.profiles.is_initialized() {
            return Ok(true);
        }
        match self.profiles.initializer_state() {
            InitializerState::Loading => Ok(false),
            InitializerState::Ready(_) => {
                self.profiles
                    .initialize(InitializerChoice::FreshDefaults)
                    .map_err(|error| error.to_string())?;
                self.sync_controls_from_profile();
                Ok(true)
            }
            InitializerState::Failed(message) => Err(message),
            InitializerState::Idle => Err("session initializer has no attached source".to_owned()),
        }
    }

    pub fn request(&self) -> Option<PlayRequest> {
        let path = self.source.clone()?;
        let primary_voice_source =
            crate::audio_language::resolve_primary_source(&path, &self.settings.audio)
                .ok()?
                .primary_voice_source;
        let rows = self.filtered();
        let row = rows.get(self.selection?)?;
        let mut session_seed = self.profiles.seed_for_play().ok()?;
        if let Some(ready) = session_seed.ready_mut() {
            // These are the workspace's visible next-Play controls. The seed
            // clone is private to this request; the base viewer profile is not
            // mutated by request construction.
            ready
                .state
                .config
                .set_current_character(self.current_character);
            let mut clock = ready.state.config.world_clock();
            clock.counters[usize::from(clock.selected & 1)] = crate::playback::world_clock_ticks(
                self.clock_day,
                self.clock_hour,
                self.clock_minute,
            );
            ready.state.config.set_world_clock(clock);
        }
        Some(PlayRequest {
            accuracy_preview: self.settings.accuracy_preview,
            game_path: path,
            file: row.file,
            script: self.script as u32,
            mode: self.mode,
            seed: self.seed,
            fast_seed: None,
            current_character: self.current_character,
            widescreen: self.presenter.display == DisplayMode::SixteenNine,
            dialogue_mode: self.settings.dialogue_mode,
            sound_output: self.settings.audio.output_mode.native_mode(),
            world_clock_start_ticks: crate::playback::world_clock_ticks(
                self.clock_day,
                self.clock_hour,
                self.clock_minute,
            ),
            ticks: self.tick_limit.trim().parse::<u64>().ok(),
            // A browser-started session has no verification witness: the seek
            // equality check belongs to `--play`, which names the tick.
            witness: None,
            fast_forward: self.fast_forward,
            capture_hold: self.capture_hold,
            window_capture_holds: self.window_capture_holds.clone(),
            window_capture_fast_forward_lead: self.window_capture_fast_forward_lead,
            // The Settings row: an event a map's own trigger launches starts on
            // that map, settled, with the trigger's stand position applied
            // (`lycoris_engine::trigger_entry`).
            preload_trigger_map: self.settings.preload_trigger_map,
            starting_map: self
                .starting_maps
                .get(&(row.file, self.script as u32))
                .copied()
                .filter(|_| self.settings.preload_trigger_map),
            // The Settings > Audio dual-language rows.
            primary_voice_source,
            voice_source_2: self.settings.audio.voice_source_2.clone(),
            dual_voice_wait: self.settings.audio.dual_voice_wait,
            session_seed: Some(session_seed),
            field_entry: None,
            normal_playtime: None,
            title_save_available: None,
            title_resume_flags: None,

            debug_block: self.debug_block,
            // This request comes from the viewer's own Play button, so a
            // window it opens is on screen with `poll_window_keys` bound to
            // it: the message box and the choice balloon wait for the player,
            // as the console does.
            player_attached: true,
            // An interactive Play never overrides the wait: the window is on
            // screen with the four keys bound to it.
            window_auto_confirm: None,
            message_auto_advance: false,
        })
    }

    /// Start (or restart) the one permitted real-time session.
    pub fn play(&mut self) {
        if !self.profiles.request_play() {
            self.profile_play_after_init = true;
            return;
        }
        let Some(request) = self.request() else {
            self.failures.push(
                "select an event/script and a valid source-qualified profile before playing"
                    .to_owned(),
            );
            return;
        };
        self.playing_label = request.label();
        if self
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.request == request)
        {
            self.command(TransportCommand::Play);
            return;
        }
        let options = match self.audio_options_for_request(&request) {
            Ok(options) => options,
            Err(error) => {
                self.failures.push(error);
                return;
            }
        };
        // One active session: the previous runtime is dropped, which joins both
        // its workers before the new ones start.
        self.stop();
        let mut runtime = PlaybackRuntime::start_with_audio_output(
            request,
            self.build,
            &options,
            self.movie_bridge.clone(),
            self.media_output.clone(),
        );
        self.presenter.reset_measurements();
        self.presenter
            .set_overlay(self.overlay_assets(), Some(runtime.overlay_channel()));
        match runtime.send(TransportCommand::Play) {
            Ok(()) => {}
            Err(error) => self.failures.push(error),
        }
        runtime.poll(None);
        self.runtime = Some(runtime);
    }

    /// Start one named request, bypassing the browser selection. This is what
    /// `--play` uses so a measured run plays exactly the event named on the
    /// command line, with no dependence on an index scan finishing first.
    pub fn play_specific(&mut self, request: PlayRequest, build: GameBuild) {
        let options = match self.audio_options_for_request(&request) {
            Ok(options) => options,
            Err(error) => {
                self.failures.push(error);
                return;
            }
        };
        self.playing_label = request.label();
        self.stop();
        self.presenter.reset_measurements();
        self.build = build;
        if self.source.as_ref() != Some(&request.game_path) {
            self.start_overlay_assets(&request.game_path);
        }
        self.source = Some(request.game_path.clone());
        let mut runtime = PlaybackRuntime::start_with_audio_output(
            request,
            build,
            &options,
            self.movie_bridge.clone(),
            self.media_output.clone(),
        );
        self.presenter
            .set_overlay(self.overlay_assets(), Some(runtime.overlay_channel()));
        if let Err(error) = runtime.send(TransportCommand::Play) {
            self.failures.push(error);
        }
        runtime.poll(None);
        self.runtime = Some(runtime);
    }

    fn audio_options_for_request(&self, request: &PlayRequest) -> Result<AudioOptions, String> {
        let mut options = self.audio.clone();
        options
            .primary_voice_source
            .clone_from(&request.primary_voice_source);
        options.primary_movie_policy = crate::audio_language::policy_for_primary_source(
            &request.game_path,
            request.primary_voice_source.as_deref(),
        )
        .map_err(|error| format!("primary audio source cannot start: {error}"))?;
        Ok(options)
    }

    fn poll_scripted_input(&mut self) {
        if self.scripted_input_sent >= self.scripted_input.len() {
            return;
        }
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let tick = runtime.status().tick.0;
        let mut due = Vec::new();
        while let Some(press) = self.scripted_input.get(self.scripted_input_sent).copied() {
            if tick < press.tick {
                break;
            }
            self.scripted_input_sent += 1;
            self.scripted_input_log.push(format!(
                "--play-input {}:{} queued at executed tick {tick}",
                press.tick,
                press.input.name(),
            ));
            due.push(press.input);
        }
        for input in due {
            self.command(TransportCommand::Window(input));
        }
    }

    fn poll_window_keys(&mut self, ui: &mut Ui) {
        use lycoris_engine::message::WindowInput;
        if ui.ctx().memory(|memory| memory.focused()).is_some() {
            return;
        }
        const BINDINGS: [(egui::Key, WindowInput); 6] = [
            (egui::Key::ArrowUp, WindowInput::Up),
            (egui::Key::ArrowDown, WindowInput::Down),
            (egui::Key::PageUp, WindowInput::PreviousTab),
            (egui::Key::PageDown, WindowInput::NextTab),
            (egui::Key::Enter, WindowInput::Confirm),
            (egui::Key::Escape, WindowInput::Cancel),
        ];
        let mut pressed = Vec::new();
        ui.input_mut(|input| {
            for (key, action) in BINDINGS {
                // Escape already leaves fullscreen at the winit level
                // (`main.rs`), so it is not also a cancel there.
                if key == egui::Key::Escape && self.fullscreen {
                    continue;
                }
                if input.consume_key(egui::Modifiers::NONE, key) {
                    pressed.push(action);
                }
            }
        });
        for action in pressed {
            self.command(TransportCommand::Window(action));
        }
    }

    pub fn live_state(&self) -> Option<(u64, Arc<lycoris_engine::game_state::ReadySessionSeed>)> {
        self.runtime.as_ref()?.live_state()
    }

    /// `FILE/SCRIPT` of the session the transport last started.
    #[must_use]
    pub fn playing_label(&self) -> String {
        self.playing_label.clone()
    }

    pub fn command(&mut self, command: TransportCommand) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        if let Err(error) = runtime.send(command) {
            self.transport_note = Some(error);
        } else {
            self.transport_note = None;
        }
    }

    pub fn skip_movie(&mut self) {
        if let Some(runtime) = self.runtime.as_ref()
            && let Err(error) = runtime.skip_movie()
        {
            self.transport_note = Some(error);
        }
    }

    pub fn set_display(&mut self, display: DisplayMode) {
        if self.presenter.display == display {
            return;
        }
        self.presenter.display = display;
        if let Some(runtime) = self.runtime.as_ref()
            && let Err(error) = runtime.set_wide_display(display == DisplayMode::SixteenNine)
        {
            self.transport_note = Some(error);
        }
    }

    pub fn restart(&mut self) {
        if !self.profiles.request_play() {
            self.profile_play_after_init = true;
            return;
        }
        self.stop();
        self.play();
    }

    /// Stop and release the session. GPU retirement happens in `sync`, which is
    /// the only place that holds a device.
    pub fn stop(&mut self) {
        if let Some(mut runtime) = self.runtime.take() {
            // A startup that never reached an advancing picture is cancelled,
            // not left open: a cancelled startup can never pass acceptance, and
            // that is exactly what the report must say about it.
            if runtime.startup_report().is_none() {
                runtime.cancel_startup();
            }
            if let Some(result) = runtime.stop_and_result() {
                self.profiles.observe_result(result);
            }
            drop(runtime);
        }
    }

    pub fn status(&self) -> Option<SimulationStatus> {
        self.runtime.as_ref().map(PlaybackRuntime::status)
    }

    // ------------------------------------------------------------------ UI

    /// The event/script browser.
    pub fn browser(&mut self, ui: &mut Ui) {
        if self.source.is_none() {
            ui.weak("Choose a source in the header to list events.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(160.0)
                    .hint_text("event or event/script"),
            );
            if self.index.is_running() {
                ui.add(egui::Spinner::new());
                if ui.button("Cancel").clicked() {
                    self.index.cancel();
                }
            }
        });
        if let Some(error) = self.index.error() {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        let rows = self.filtered();
        ui.weak(format!(
            "{} event files with at least one script. Numbers only: no event name table exists in \
             the shipped data.",
            rows.len()
        ));
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, row) in rows.iter().enumerate() {
                    let selected = self.selection == Some(index);
                    let label = format!(
                        "Event {} · {} script{}",
                        row.file,
                        row.scripts.len(),
                        if row.scripts.len() == 1 { "" } else { "s" }
                    );
                    if ui.selectable_label(selected, label).clicked() {
                        self.selection = Some(index);
                        self.script = row.scripts.iter().copied().find(|s| *s != 0).unwrap_or(1);
                    }
                    if selected {
                        ui.indent(("scripts", index), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for script in &row.scripts {
                                    if *script == 0 {
                                        continue;
                                    }
                                    if ui
                                        .selectable_label(
                                            self.script == *script,
                                            format!("{script}"),
                                        )
                                        .clicked()
                                    {
                                        self.script = *script;
                                    }
                                }
                            });
                        });
                    }
                }
            });
    }

    /// Source-derived starting-map choices for the next Play.
    fn starting_map_line(&mut self, ui: &mut Ui) {
        if !self.settings.preload_trigger_map {
            return;
        }
        let rows = self.filtered();
        let Some(row) = self.selection.and_then(|selection| rows.get(selection)) else {
            return;
        };
        let key = (row.file, self.script as u32);
        let Some(entry) = lycoris_session_assets::trigger_maps::table().get(key.0, key.1) else {
            return;
        };
        if !entry.requires_preload() {
            return;
        }
        let automatic = lycoris_engine::trigger_entry::entry_map(entry);
        let mut choice = self.starting_maps.get(&key).copied();
        let before = choice;
        ui.label("Starting map");
        let automatic_label = automatic.map_or_else(
            || "Automatic".to_owned(),
            |map| format!("Automatic · map {map}"),
        );
        egui::ComboBox::from_id_salt("event_starting_map")
            .selected_text(
                choice.map_or_else(|| automatic_label.clone(), |map| format!("Map {map}")),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, None, &automatic_label);
                for map in &entry.candidates {
                    ui.selectable_value(&mut choice, Some(*map), format!("Map {map}"));
                }
            });
        if choice != before {
            match choice {
                Some(map) => {
                    self.starting_maps.insert(key, map);
                }
                None => {
                    self.starting_maps.remove(&key);
                }
            }
        }
        ui.small("applies on Play");
    }

    /// The transport strip, directly below the viewing area.
    pub fn transport(&mut self, ui: &mut Ui) {
        self.observe_runtime_result();
        self.poll_profile_import(ui.ctx());
        self.initializer_window(ui.ctx());
        let status = self.status();
        // The Aspect control writes the live configuration bit, which reaches
        // the running session; it is collected here and applied after the
        // closure releases `self`.
        let mut aspect_request: Option<DisplayMode> = None;
        ui.horizontal_wrapped(|ui| {
            let playing = status
                .as_ref()
                .is_some_and(|status| matches!(status.phase, PlaybackPhase::Playing));
            let accuracy_paused = status
                .as_ref()
                .is_some_and(|status| status.unsupported_pause.is_some());
            if ui
                .add_enabled(
                    !accuracy_paused,
                    egui::Button::new(if playing { "Pause" } else { "Play" }),
                )
                .clicked()
            {
                if playing {
                    self.command(TransportCommand::Pause);
                } else {
                    self.play();
                }
            }
            if ui.button("Stop").clicked() {
                self.stop();
            }
            if ui.button("Restart").clicked() {
                self.restart();
            }
            ui.separator();
            ui.add_enabled(
                !accuracy_paused,
                egui::DragValue::new(&mut self.step)
                    .range(1..=600)
                    .prefix("×"),
            );
            if ui
                .add_enabled(!accuracy_paused, egui::Button::new("Step"))
                .clicked()
            {
                self.command(TransportCommand::Step(self.step));
            }
            ui.separator();
            let tick = status.as_ref().map(|status| status.tick.0).unwrap_or(0);
            let highest = status
                .as_ref()
                .map(|status| status.runs_executed.max(tick).max(self.seek_target))
                .unwrap_or(0)
                .max(1);
            ui.label("Seek");
            ui.add_enabled(
                !accuracy_paused,
                egui::Slider::new(&mut self.seek_target, 0..=highest)
                    .clamping(egui::SliderClamping::Always),
            );
            if ui
                .add_enabled(!accuracy_paused, egui::Button::new("Go"))
                .clicked()
            {
                self.command(TransportCommand::Seek(Tick(self.seek_target)));
            }
            if let Some(PlaybackPhase::Seeking { target, reached }) =
                status.as_ref().map(|status| status.phase.clone())
            {
                let span = target.0.max(1) as f32;
                ui.add(
                    egui::ProgressBar::new(reached.0 as f32 / span)
                        .desired_width(120.0)
                        .text(format!("seek {} / {}", reached.0, target.0)),
                );
                if ui.button("Cancel seek").clicked() {
                    self.command(TransportCommand::CancelSeek);
                }
            }
        });
        let mut current_changed = false;
        let mut clock_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Current character");
            current_changed = ui
                .add(
                    egui::DragValue::new(&mut self.current_character)
                        .range(1..=304)
                        .prefix("id "),
                )
                .changed();
            ui.small("1 = Jack; applies on Play");
            ui.separator();
            ui.label("World time");
            clock_changed |= ui
                .add(
                    egui::DragValue::new(&mut self.clock_day)
                        .range(0..=364)
                        .prefix("day "),
                )
                .changed();
            clock_changed |= ui
                .add(
                    egui::DragValue::new(&mut self.clock_hour)
                        .range(0..=23)
                        .suffix(" h"),
                )
                .changed();
            clock_changed |= ui
                .add(
                    egui::DragValue::new(&mut self.clock_minute)
                        .range(0..=59)
                        .suffix(" m"),
                )
                .changed();
            ui.small("applies on Play");
            ui.separator();
            ui.label("Camera");
            ui.selectable_value(
                &mut self.presenter.camera_mode,
                CameraMode::Script,
                "Script",
            );
            ui.selectable_value(&mut self.presenter.camera_mode, CameraMode::Free, "Free");
            ui.separator();
            ui.label("Aspect");
            // The engine's option, not the presenter's alone: see
            // `Self::set_display`.
            let mut display = self.presenter.display;
            ui.selectable_value(&mut display, DisplayMode::FourThree, "4:3")
                .on_hover_text(
                    "set config wide display: the live configuration bit the running session's camera and message plane re-read every tick.",
                );
            ui.selectable_value(&mut display, DisplayMode::SixteenNine, "16:9")
                .on_hover_text(
                    "set config wide display: calc system camera zoom widens the shot and the 2-D message plane is squeezed by gpCPrimGrp+0x118; the picture is anamorphic, never letterboxed.",
                );
            aspect_request = (display != self.presenter.display).then_some(display);
            ui.separator();
            if ui
                .toggle_value(&mut self.presenter.depth_of_field_enabled, "Depth of field")
                .on_hover_text(
                    "Soften out-of-focus areas using enhanced depth of field. Off disables the blur.",
                )
                .changed()
            {
                self.settings.depth_of_field = if self.presenter.depth_of_field_enabled {
                    crate::config::DepthOfFieldSetting::On
                } else {
                    crate::config::DepthOfFieldSetting::Off
                };
                self.settings.save();
            }
            ui.separator();
            if ui
                .toggle_value(
                    &mut self.settings.preload_trigger_map,
                    "Start events from their map",
                )
                .on_hover_text(
                    "Load the event’s starting map before playback, including events launched by map or character interactions. For events with several valid maps, use Starting map to choose. Turning this off starts with no inherited map.",
                )
                .changed()
            {
                self.settings.save();
            }
            ui.separator();
            if ui.toggle_value(&mut self.settings.accuracy_preview, "Continue unsupported behavior (preview)").on_hover_text("Explicit inspection mode. The normal strict mode pauses when executed behavior lacks a native implementation.").changed() {
                self.settings.save();
            }
            ui.separator();
            self.message_font_line(ui);
            ui.separator();
            ui.toggle_value(&mut self.show_audio_settings, "Audio")
                .on_hover_text(
                    "Output device, volume, and dual-language recording: a second voice \n                     source (the other release's disc) played on a second output device.",
                );
            ui.separator();
            ui.toggle_value(&mut self.fullscreen, "Fullscreen viewing")
                .on_hover_text(
                    "Show the cutscene picture alone, letterboxed to its own aspect, with no \
                     other GUI. F11 toggles it and F11 or Escape returns. It is the same \
                     presenter texture the windowed view draws.",
                );
            ui.separator();
            // The run-state read-out — phase, executed Runs and the scheduler's
            // debt — is research. A release build shows the tick beside the
            // picture instead (`crate::hud`) and this line is not in it.
            #[cfg(any(debug_assertions, feature = "debug-ui"))]
            match &status {
                Some(status) => {
                    ui.weak(format!(
                        "{} · tick {} · {} Runs · debt {:.2} ticks",
                        status.phase.label(),
                        status.tick.0,
                        status.runs_executed,
                        status.debt_ticks
                    ));
                }
                None => {
                    ui.weak("no active session").on_hover_text(
                        "Only one real-time playback session is permitted; starting one here \
                         stops any other.",
                    );
                }
            }
            if let Some(message) = status.as_ref().and_then(|status| status.unsupported_pause.as_deref()) {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Accuracy pause: {message}"));
            }
            if let Some(note) = &self.transport_note {
                ui.colored_label(egui::Color32::LIGHT_RED, note);
            }
        });
        // Keep this optional control out of the shared settings strip: a
        // narrow remainder there makes the font controls grow vertically and
        // takes that height away from the cutscene picture.
        ui.horizontal_wrapped(|ui| self.starting_map_line(ui));
        if self.show_audio_settings && !self.fullscreen {
            ui.group(|ui| self.audio_settings_panel(ui));
        }
        if let Some(display) = aspect_request {
            self.set_display(display);
        }
        if current_changed && self.profiles.is_initialized() {
            match self.profiles.edit_current_character(self.current_character) {
                Ok(()) => self.profile_editor_character = self.current_character,
                Err(error) => self.failures.push(format!("Current character: {error}")),
            }
        }
        if clock_changed
            && self.profiles.is_initialized()
            && let Err(error) = self
                .profiles
                .edit_world_clock(crate::playback::world_clock_ticks(
                    self.clock_day,
                    self.clock_hour,
                    self.clock_minute,
                ))
        {
            self.failures.push(format!("World time: {error}"));
        }
    }

    /// The viewing area.
    pub fn central(&mut self, ui: &mut Ui) {
        let Some(texture) = self.presenter.texture() else {
            ui.add_space(28.0);
            if let Some(runtime) = self.runtime.as_ref()
                && (runtime.status().preparation_pending
                    || matches!(runtime.status().phase, PlaybackPhase::Preparing))
            {
                let loading = runtime.picture_status().loading;
                let total = loading.requested.saturating_add(loading.maps_requested);
                let done = loading.loaded.saturating_add(loading.maps_loaded);
                ui.heading("Preparing playback");
                if total == 0 {
                    ui.spinner();
                    ui.label("Preparing event assets");
                } else {
                    ui.add(
                        egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                            .text(format!("Loaded {done} of {total} visual assets")),
                    );
                }
                if ui.button("Cancel preparation").clicked() {
                    self.stop();
                }
                return;
            }
            ui.heading("No picture");
            ui.label(self.presenter.state().label());
            ui.label(
                "Select an event and press Play. Simulation runs on its own thread at the engine \
                 tick rate; redrawing this window never advances it.",
            );
            return;
        };
        // `Presenter::label` is the per-picture research line -- "tick N ·
        // layout L · map M · P placements · T triangles · actors
        // 1#4v0@(x,y,z)y..." -- and it is drawn directly above the picture.
        // The placement count, the triangle count and the actor list the owner
        // asked to be gone are all in it, so a release build does not have it
        // at all; what stands beside the picture there is `crate::hud`.
        #[cfg(any(debug_assertions, feature = "debug-ui"))]
        if !self.fullscreen {
            ui.label(self.presenter.label());
        }
        let target = crate::geometry_view::CaptureTarget::default();
        let aspect = lycoris_render::view::frame_aspect(
            self.presenter.display,
            lycoris_render::view::Presentation::Display,
            [target.width as f32, target.height as f32],
        );
        let available = ui.available_size();
        // The offscreen target is 16:9 and the presenter letterboxes the
        // console's picture inside it (`letterbox_viewport`); showing the
        // whole texture in a box of the display aspect squeezed that inner
        // picture to 1:1. `picture_placement` samples only the letterboxed
        // rectangle, so the widget's aspect and the picture's agree.
        //
        // Placement is `crate::picture_placement` — the one rule every picture
        // kind uses, so the movie an event cuts to lands in exactly the same
        // rectangle as this picture. Which *area* the picture is given is
        // layout: fullscreen viewing hands it the whole panel, so the bars are
        // equal on all four sides; windowed hands it the full width and its
        // own height, so the read-out below the picture keeps its room.
        let content =
            crate::picture_placement::content_rect(target.width, target.height, aspect).ok();
        let area = if self.fullscreen {
            available
        } else {
            egui::vec2(
                available.x,
                crate::picture_placement::fit(available, aspect).y,
            )
        };
        let response = crate::picture_placement::show(
            ui,
            texture,
            [target.width, target.height],
            area,
            aspect,
            content,
            egui::Sense::click_and_drag(),
        );
        self.poll_window_keys(ui);
        // `--play-input`, read on the same frame and sent down the same
        // transport command as the keys above.
        self.poll_scripted_input();
        if self.presenter.camera_mode == CameraMode::Free {
            if response.dragged() {
                let delta = response.drag_delta();
                self.presenter.free_camera.yaw =
                    (self.presenter.free_camera.yaw - delta.x * 0.4).clamp(-180.0, 180.0);
                self.presenter.free_camera.pitch =
                    (self.presenter.free_camera.pitch + delta.y * 0.4).clamp(-89.0, 89.0);
            }
            if response.hovered() {
                let scroll = ui.input(|input| input.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.presenter.free_camera.zoom =
                        (self.presenter.free_camera.zoom * (1.0 + scroll * 0.002)).clamp(0.1, 8.0);
                }
            }
            if response.double_clicked() {
                self.presenter.free_camera = Default::default();
            }
        }

        #[cfg(any(debug_assertions, feature = "debug-ui"))]
        if !self.fullscreen {
            ui.small(self.presenter.state().label());
        }
    }

    /// The persisted audio settings: the enable, the BGM tables, mute and
    /// volume, with the one status line that says whether the tables the
    /// setting names are the ones the receipt identifies.
    ///
    /// Tables are loaded from the selected game source. This panel optionally
    /// selects locally extracted files; [`crate::config::verify_tables`] checks
    /// their identities before playback can use them.
    fn audio_settings_panel(&mut self, ui: &mut Ui) {
        self.poll_tables_picker(ui);
        self.poll_voice_source_2_picker(ui);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .checkbox(&mut self.settings.audio.enabled, "Enable audio")
                .changed();
            changed |= ui.checkbox(&mut self.settings.audio.mute, "Mute").changed();
            ui.label("Volume");
            changed |= ui
                .add(
                    egui::Slider::new(&mut self.settings.audio.volume, 0.0..=1.0)
                        .fixed_decimals(2)
                        .clamping(egui::SliderClamping::Always),
                )
                .changed();
        });

        ui.horizontal_wrapped(|ui| {
            ui.label("Output device");
            egui::ComboBox::from_id_salt("audio_output_device")
                .selected_text(self.settings.audio.device_label())
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.settings.audio.device, None, "System default")
                        .changed();
                    match lycoris_audio::device::output_device_names() {
                        Ok(names) => {
                            for name in names {
                                changed |= ui
                                    .selectable_value(
                                        &mut self.settings.audio.device,
                                        Some(name.clone()),
                                        &name,
                                    )
                                    .changed();
                            }
                        }
                        Err(error) => {
                            ui.label(format!("the endpoint list could not be read: {error}"));
                        }
                    }
                });
        });
        ui.small(
            "Audio is set up when a session starts, so a change here takes effect at the next Play.",
        );
        changed |= self.dual_language_rows(ui);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose BGM tables…").clicked() {
                self.open_tables_picker();
            }
            if self.settings.audio.tables.is_some() && ui.button("Clear").clicked() {
                self.settings.audio.tables = None;
                changed = true;
            }
            if self.tables_picker.is_some() {
                ui.add(egui::Spinner::new());
            }
        });
        let line = self.settings.audio.tables_line();
        let verified = self
            .settings
            .audio
            .tables
            .as_ref()
            .is_some_and(|paths| crate::config::verify_tables(paths).verified());
        if verified {
            ui.label(line);
        } else {
            ui.colored_label(egui::Color32::LIGHT_YELLOW, line);
        }
        if let Some(paths) = self.settings.audio.tables.as_ref() {
            for (path, identity) in paths.iter().zip(crate::config::SAC_TABLES) {
                ui.small(format!("{}: {}", identity.label, path.display()));
            }
        } else {
            ui.small(
                "Pick the three reference tables in sac-decode order: pass1 (4400 bytes), idct (4144) and pass3 (2208). These external reference payloads are supplied separately.",
            );
        }
        ui.small(self.settings.status.clone());
        if changed {
            self.settings.save();
            self.apply_settings();
        }
    }

    /// The dual-language recording rows: a second voice asset source, the
    /// second output endpoint, and the dual wait.
    ///
    /// The owner records one take with OBS and wants English on track 1 and
    /// Japanese on track 2. The session runs in English and drives all timing;
    /// only the kind-3 dialogue voice comes from the second source, so the two
    /// lanes' BGM and SE are the same rendered blocks. The wait is **off by
    /// default**: holding a page for the longer of two clips is a deliberate
    /// departure from console timing.
    fn dual_language_rows(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.separator();
        ui.label("Dual-language recording (English track 1, Japanese track 2)");
        if self.voice_source_2_text.is_empty()
            && let Some(path) = self.settings.audio.voice_source_2.as_ref()
        {
            self.voice_source_2_text = path.display().to_string();
        }
        let mut browse = false;
        let mut clear = false;
        let mut committed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Second voice source");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.voice_source_2_text)
                    .hint_text("the other release: a folder or an ISO")
                    .desired_width(360.0),
            );
            committed = response.lost_focus();
            browse = ui.button("Browse...").clicked();
            if self.settings.audio.voice_source_2.is_some() {
                clear = ui.button("Clear").clicked();
            }
            if self.voice_source_2_picker.is_some() {
                ui.add(egui::Spinner::new());
            }
        });
        if committed {
            let text = self.voice_source_2_text.trim().to_owned();
            let chosen = (!text.is_empty()).then(|| std::path::PathBuf::from(text));
            if chosen != self.settings.audio.voice_source_2 {
                self.settings.audio.voice_source_2 = chosen;
                changed = true;
            }
        }
        if browse {
            self.open_voice_source_2_picker();
        }
        if clear {
            self.settings.audio.voice_source_2 = None;
            self.settings.audio.dual_voice_wait = false;
            self.voice_source_2_text.clear();
            changed = true;
        }
        // The second endpoint. No host default here: a second lane with no
        // endpoint is still rendered and exported, it is simply not played.
        ui.horizontal_wrapped(|ui| {
            ui.label("Second output device");
            egui::ComboBox::from_id_salt("audio_output_device_2")
                .selected_text(self.settings.audio.device_2_label())
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.settings.audio.device_2, None, "None")
                        .changed();
                    match lycoris_audio::device::output_device_names() {
                        Ok(names) => {
                            for name in names {
                                changed |= ui
                                    .selectable_value(
                                        &mut self.settings.audio.device_2,
                                        Some(name.clone()),
                                        &name,
                                    )
                                    .changed();
                            }
                        }
                        Err(error) => {
                            ui.label(format!("the endpoint list could not be read: {error}"));
                        }
                    }
                });
        });
        let armed = self.settings.audio.voice_source_2.is_some();
        let mut wait = self.settings.audio.dual_voice_wait && armed;
        ui.add_enabled_ui(armed, |ui| {
            if ui
                .checkbox(&mut wait, "Hold each voiced page until both clips end")
                .changed()
            {
                changed = true;
            }
        });
        self.settings.audio.dual_voice_wait = wait && armed;
        let line = self.settings.audio.dual_voice_line();
        if armed {
            ui.label(line);
        } else {
            ui.small(line);
        }
        ui.small(
            "The same line is looked up on both discs, so nothing is translated. Music and sound effects are rendered once and mixed into both outputs, so the two tracks differ only in the voices. Holding for both clips departs from the console's timing and is off by default.",
        );
        changed
    }

    /// Open the native picker for the second voice source.
    fn open_voice_source_2_picker(&mut self) {
        if self.voice_source_2_picker.is_some() {
            return;
        }
        let initial = self
            .settings
            .audio
            .voice_source_2
            .clone()
            .or_else(|| self.source.clone())
            .unwrap_or_default();
        match crate::source_picker::SourcePicker::open(
            &initial,
            crate::source_picker::SourceKind::Iso,
        ) {
            Ok(picker) => self.voice_source_2_picker = Some(picker),
            Err(error) => self
                .failures
                .push(format!("second voice source picker: {error}")),
        }
    }

    /// Take the second voice source the native picker returned.
    fn poll_voice_source_2_picker(&mut self, ui: &Ui) {
        let Some(result) = self
            .voice_source_2_picker
            .as_mut()
            .and_then(crate::source_picker::SourcePicker::poll)
        else {
            if self.voice_source_2_picker.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            return;
        };
        self.voice_source_2_picker = None;
        match result {
            Ok(None) => {}
            Ok(Some(path)) => {
                self.voice_source_2_text = path.display().to_string();
                self.settings.audio.voice_source_2 = Some(path);
                self.settings.save();
                self.apply_settings();
            }
            Err(error) => self
                .failures
                .push(format!("second voice source picker: {error}")),
        }
    }

    /// Open the native multi-select picker for the three tables.
    fn open_tables_picker(&mut self) {
        if self.tables_picker.is_some() {
            return;
        }
        let initial = self
            .settings
            .audio
            .tables
            .as_ref()
            .and_then(|paths| paths.first().cloned())
            .or_else(|| self.source.clone())
            .unwrap_or_default();
        match crate::source_picker::SourcePicker::open(
            &initial,
            crate::source_picker::SourceKind::AudioTables,
        ) {
            Ok(picker) => self.tables_picker = Some(picker),
            Err(error) => self.failures.push(format!("BGM tables picker: {error}")),
        }
    }

    /// Poll the picker. Exactly three files are a set; anything else is a
    /// stated refusal, because the decoder needs all three in a fixed order.
    fn poll_tables_picker(&mut self, ui: &Ui) {
        let Some(result) = self
            .tables_picker
            .as_mut()
            .and_then(crate::source_picker::SourcePicker::poll_many)
        else {
            if self.tables_picker.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            return;
        };
        self.tables_picker = None;
        match result {
            Ok(paths) if paths.is_empty() => {}
            Ok(paths) => match <[PathBuf; 3]>::try_from(paths) {
                Ok(three) => {
                    // The dialog returns the selection in the directory's own
                    // order, which is not the decoder's, so the three are put
                    // into pass1/idct/pass3 order by their own byte lengths —
                    // the lengths the receipt records and the reader requires.
                    let mut three = three;
                    three.sort_by_key(|path| {
                        std::fs::metadata(path).map(|data| data.len()).unwrap_or(0)
                    });
                    // 2208 < 4144 < 4400: ascending length is pass3, idct,
                    // pass1, so the decoder's order is the reverse.
                    three.reverse();
                    self.settings.audio.tables = Some(three);
                    self.settings.save();
                    self.apply_settings();
                }
                Err(paths) => self.failures.push(format!(
                    "BGM tables: {} file(s) were chosen and the decoder needs exactly three (pass1, idct, pass3)",
                    paths.len()
                )),
            },
            Err(error) => self.failures.push(format!("BGM tables picker: {error}")),
        }
    }

    /// The optional actor/script/audio/timing inspectors.
    /// The research inspector: actors, script counters, audio counters,
    /// timing and the running session's seed. It is the debug tooling the
    /// release builds omit, so it is not compiled into a release
    /// binary at all; `shell::Shell::show` does not open a panel for this
    /// workspace there either.
    #[cfg(any(debug_assertions, feature = "debug-ui"))]
    pub fn inspector(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for inspector in Inspector::ALL {
                ui.selectable_value(&mut self.inspector, inspector, inspector.label());
            }
        });
        ui.separator();
        if self.inspector == Inspector::Audio {
            self.audio_settings_panel(ui);
            ui.separator();
        }
        if self.inspector == Inspector::Profile {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.profile_panel(ui));
            return;
        }
        let Some(runtime) = self.runtime.as_ref() else {
            ui.weak("No active session.");
            return;
        };
        let status = runtime.status();
        let picture = runtime.picture_status();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match self.inspector {
                Inspector::Actors => {
                    ui.label(format!(
                        "{} created · {} removed · {} animation switches",
                        status.world.actors_created,
                        status.world.actors_removed,
                        status.world.animation_switches
                    ));
                    ui.label(format!(
                        "Loading: {} requested, {} loaded, {} unavailable, {} active bytes",
                        picture.loading.requested,
                        picture.loading.loaded,
                        picture.loading.failed,
                        picture.loading.active_bytes
                    ));
                    ui.label(self.presenter.state().label());
                }
                Inspector::Script => {
                    ui.label(
                        self.presenter
                            .last_camera()
                            .unwrap_or("no picture presented yet")
                            .to_owned(),
                    );
                    ui.label(format!(
                        "{} requests seen · {} executed · {} diagnosed",
                        status.world.requests_seen,
                        status.world.requests_executed,
                        status.world.requests_diagnosed
                    ));
                    ui.label(format!(
                        "nested starts: {} resolved, {} unresolved · triggers answered {}",
                        status.world.nested_starts_resolved,
                        status.world.nested_starts_unresolved,
                        status.world.triggers_answered
                    ));
                    ui.label(format!(
                        "preparation: {} maps, {} characters, {} animations, {} unresolved{}",
                        status.preparation.maps,
                        status.preparation.characters,
                        status.preparation.animations,
                        status.preparation.unresolved,
                        if status.preparation.truncated {
                            " (discovery truncated)"
                        } else {
                            ""
                        }
                    ));
                    ui.monospace(format!("digest {}", status.last_digest));
                }
                Inspector::Audio => {
                    let counters = runtime.audio_counters();
                    ui.label(format!(
                        "device: {} at {} Hz ({}){}{}",
                        counters.device,
                        counters.device_rate,
                        counters.state,
                        if counters.muted { " · muted" } else { "" },
                        if counters.master {
                            " · the audio clock masters picture selection"
                        } else {
                            " · picture selection is on the wall clock"
                        }
                    ));
                    ui.label(counters.summary());
                    if let Some(drift) = counters.drift_ticks {
                        ui.label(format!(
                            "audio clock against the executed tick: {drift:.3} tick(s); the simulation is never slaved to it"
                        ));
                    }
                    ui.label(picture.audio_description.clone());
                    ui.label(format!(
                        "picture selection basis: {}",
                        picture
                            .selection
                            .map(|basis| basis.code())
                            .unwrap_or("none")
                    ));
                    ui.separator();
                    ui.label(
                        self.presenter
                            .last_message()
                            .unwrap_or("no message publication presented yet")
                            .to_owned(),
                    );
                    let (pictures, items, windows, pages) = self.presenter.overlay_counters();
                    ui.label(format!(
                        "overlay: {pictures} composited picture(s), {items} item(s) drawn; {windows} presented tick(s) had an open window and {pages} of those had a published page"
                    ));
                    if let Some(last) = self.presenter.last_overlay() {
                        ui.small(last.to_owned());
                    }
                    ui.small(format!(
                        "{} published page(s) retained for picture selection",
                        runtime.overlay_channel().retained()
                    ));
                    ui.small(self.overlay_label());
                }
                Inspector::Timing => {
                    ui.label(self.presenter.counters.bench_line());
                    ui.label(format!(
                        "debt {:.3} ticks (peak {:.3}) · publication refused {} · superseded \
                         snapshots {}",
                        status.debt_ticks,
                        status.peak_debt_ticks,
                        status.publication_refusals,
                        status.superseded_snapshots
                    ));
                    ui.label(format!(
                        "history {} entries / {} bytes (peak {}) · checkpoints {} / {} bytes",
                        status.history_entries,
                        status.history_bytes,
                        status.history.peak_bytes,
                        status.checkpoints,
                        status.checkpoint_bytes
                    ));
                    ui.label(format!(
                        "picture preparation p95 {} ms · upload/submit p95 {} ms · interval p95 {} ms",
                        picture
                            .samples
                            .p95_ms()
                            .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
                        self.presenter
                            .timings
                            .stage(Stage::UploadSubmit)
                            .and_then(metrics::StageSamples::p95_ms)
                            .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
                        self.presenter
                            .timings
                            .presentation_interval
                            .p95_ms()
                            .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
                    ));
                    if let Some(startup) = runtime.startup_report() {
                        ui.label(format!(
                            "startup {:.3} s (budget {:.1} s){} · {}",
                            startup.seconds,
                            startup.budget_seconds,
                            if startup.over_budget { " OVER" } else { "" },
                            if startup.passed { "passed" } else { "not passed" },
                        ));
                    }
                    ui.collapsing("Diagnostics drawer", |ui| {
                        for note in self.presenter.notes() {
                            ui.small(note);
                        }
                        for note in &picture.diagnostics {
                            ui.small(note);
                        }
                        for note in &status.diagnostics {
                            ui.small(note);
                        }
                        if let Some(refusal) = &status.last_refusal {
                            ui.small(refusal);
                        }
                    });
                }
                Inspector::Profile => unreachable!("profile inspector returned before runtime borrow"),
            });
    }
}

/// Main-thread GPU work for the Cutscenes workspace.
///
/// Called from the redraw, outside the UI closure, exactly as `viewport::sync`
/// and `map_view::sync` are: the workspace state never holds a device.
pub fn stage_ahead(state: &mut CutsceneState, render: Option<&egui_wgpu::RenderState>) -> bool {
    let Some(render) = render else {
        return false;
    };
    if !state.presenter.overlay_ready()
        && let Some(assets) = state.overlay_assets()
    {
        let channel = state
            .runtime
            .as_ref()
            .map(crate::cutscene_view::PlaybackRuntime::overlay_channel);
        state.presenter.set_overlay(Some(assets), channel);
    }
    let Some(runtime) = state.runtime.as_ref() else {
        return false;
    };
    state.presenter.stage_ahead(render, runtime.slot())
}

pub fn staged_due_picture(state: &CutsceneState) -> Option<(u64, lycoris_core::Tick)> {
    let runtime = state.runtime.as_ref()?;
    state.presenter.staged_due_tick(runtime.slot())
}

pub fn sync(
    state: &mut CutsceneState,
    render: Option<&egui_wgpu::RenderState>,
    retain_unpainted: bool,
) -> bool {
    let Some(render) = render else {
        return false;
    };
    // The overlay assets arrive on their own thread, so a session that started
    // before they were ready picks them up at the first frame after they land.
    if !state.presenter.overlay_ready()
        && let Some(assets) = state.overlay_assets()
    {
        let channel = state
            .runtime
            .as_ref()
            .map(crate::cutscene_view::PlaybackRuntime::overlay_channel);
        state.presenter.set_overlay(Some(assets), channel);
    }
    let Some(runtime) = state.runtime.as_mut() else {
        state.presenter.retire(Some(render));
        return false;
    };
    let epoch = runtime.epoch();
    let picture_ready = (retain_unpainted
        && state.presenter.epoch() == epoch
        && state.presenter.picture_pending_paint())
        || state.presenter.promote_ahead(render, runtime.slot())
        || (!state.presenter.has_staged_picture()
            && state.presenter.present(render, runtime.slot(), epoch));
    if let Some(id) = state.presenter.take_dissolve_capture_ready() {
        let _ = runtime.send(crate::playback::TransportCommand::DissolveCaptureReady { epoch, id });
    }
    if let Some(id) = state.presenter.take_battle_capture_ready() {
        let _ = runtime.send(crate::playback::TransportCommand::BattleCaptureReady { epoch, id });
    }
    if let crate::presentation::PresentationState::Failed { message } = state.presenter.state() {
        let pending = runtime
            .simulation
            .status_handle()
            .lock()
            .ok()
            .and_then(|status| status.first_picture_pending);
        if let Some(tick) = pending {
            let _ = runtime
                .simulation
                .finish_first_picture(epoch, tick, Err(message.clone()));
        }
    }
    // The window commits startup/picture phase after painting a mesh that
    // actually references the selected texture. Upload alone is insufficient.
    runtime.poll(None);
    picture_ready
}

#[cfg(test)]
#[path = "../tests/unit/cutscene_view/tests.rs"]
mod tests;
