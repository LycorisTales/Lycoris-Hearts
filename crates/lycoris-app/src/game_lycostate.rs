//! Debug state UI: simulation freezes before any native modal dialog opens.
use super::*;
use crate::lycostate::{LycoState, SessionSnapshot};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const AUTOMATIC_CAPTURE_TIMEOUT: Duration = Duration::from_secs(12);
pub(super) const SAVE_EXIT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct AutomaticStateArtifact {
    pub(super) path: PathBuf,
    pub(super) tick: u64,
    pub(super) digest: String,
    pub(super) boundary: crate::playtest_log::BoundaryContext,
}

pub(super) struct AutomaticStateResult {
    pub(super) id: u64,
    pub(super) result: Result<AutomaticStateArtifact, String>,
}

struct AutomaticCapture {
    id: u64,
    path: PathBuf,
    max_bytes: u64,
    epoch: u64,
    generation: u64,
    was_running: bool,
    started: Instant,
    previous_message: Option<String>,
}

struct AutomaticWrite {
    id: u64,
    result: Receiver<Result<AutomaticStateArtifact, String>>,
}

struct PreparedAutomaticWrite {
    capture: AutomaticCapture,
    snapshot: SessionSnapshot,
    request: PlayRequest,
    media: FrozenMedia,
    wait_for_resume: bool,
    prepared_at: Instant,
    boundary: crate::playtest_log::BoundaryContext,
}

/// Host media frozen with a capture, as JSON values.
struct FrozenMedia {
    json: serde_json::Value,
}

/// The saved boundary a load expects its restored session to report.
struct RestoringState {
    tick: u64,
    digest: String,
}

type CheckedState = (LycoState, PlayRequest, lycoris_core::GameBuild);

/// How long a finished save or load (or its error) stays on screen.
const STATE_RESULT_HOLD: Duration = Duration::from_secs(6);
const PAUSE_HINT: &str = "Paused · Use the Pause action to resume";

pub(super) struct StateIo {
    manual_pause: bool,
    busy: bool,
    was_paused: bool,
    pub(super) message: Option<String>,
    /// A finished result and when it leaves the screen. Progress messages
    /// stay while their operation runs; only a result is timed.
    result_until: Option<(String, Instant)>,
    startup: Option<PathBuf>,
    resume_startup: bool,
    automatic: Option<(PathBuf, u64)>,
    automatic_destination: Option<PathBuf>,
    last_path: Option<PathBuf>,
    capture: Option<Receiver<Result<SessionSnapshot, String>>>,
    frozen: Option<SessionSnapshot>,
    save_request: Option<PlayRequest>,
    save_media: Option<FrozenMedia>,
    picker: Option<source_picker::SourcePicker>,
    saving: bool,
    read: Option<Receiver<Result<CheckedState, String>>>,
    after_settings: Option<Box<CheckedState>>,
    write: Option<Receiver<Result<PathBuf, String>>>,
    restoring: Option<RestoringState>,
    restoring_title_picture: bool,
    automatic_capture: Option<AutomaticCapture>,
    automatic_write: Option<AutomaticWrite>,
    automatic_result: Option<AutomaticStateResult>,
    automatic_resume: Option<(u64, u64)>,
    automatic_prepared_write: Option<PreparedAutomaticWrite>,
}
impl StateIo {
    pub(super) fn new(
        startup: Option<PathBuf>,
        resume_startup: bool,
        automatic: Option<(PathBuf, u64)>,
    ) -> Self {
        Self {
            manual_pause: false,
            busy: false,
            was_paused: false,
            message: None,
            result_until: None,
            startup,
            resume_startup,
            automatic,
            automatic_destination: None,
            last_path: None,
            capture: None,
            frozen: None,
            save_request: None,
            save_media: None,
            picker: None,
            saving: false,
            read: None,
            after_settings: None,
            write: None,
            restoring: None,
            restoring_title_picture: false,
            automatic_capture: None,
            automatic_write: None,
            automatic_result: None,
            automatic_resume: None,
            automatic_prepared_write: None,
        }
    }
    /// A manual save holds play from its capture until the file write
    /// starts; the write itself runs beside play, as an automatic one does.
    pub(super) fn paused(&self) -> bool {
        self.manual_pause || (self.busy && self.automatic_capture.is_none() && self.write.is_none())
    }
    /// Show the outcome of a save or load for [`STATE_RESULT_HOLD`].
    fn show_result(&mut self, message: String) {
        self.result_until = Some((message.clone(), Instant::now() + STATE_RESULT_HOLD));
        self.message = Some(message);
    }
    /// Take a result whose time is up off the screen; a game still paused
    /// keeps the pause hint. True when the message changed.
    fn expire_result(&mut self, now: Instant) -> bool {
        let Some((text, until)) = &self.result_until else {
            return false;
        };
        if now < *until {
            return false;
        }
        let shown = self.message.as_deref() == Some(text.as_str());
        self.result_until = None;
        if shown {
            self.message = self.manual_pause.then(|| PAUSE_HINT.into());
        }
        shown
    }
    /// A manual or automatic state operation is in flight.
    pub(super) fn busy(&self) -> bool {
        self.busy
    }
    pub(super) fn busy_for_settings(&self) -> bool {
        self.busy || self.startup.is_some()
    }
    /// Automatic snapshots hold host time and media without clearing input or
    /// changing the user's Pause selection. Compression is outside this hold.
    pub(super) fn automatic_snapshot_pending(&self) -> bool {
        self.automatic_capture.is_some()
    }
    pub(super) fn automatic_active(&self) -> bool {
        self.automatic_capture.is_some()
            || self.automatic_write.is_some()
            || self.automatic_result.is_some()
            || self.automatic_resume.is_some()
            || self.automatic_prepared_write.is_some()
    }
    /// Warm-up Paused is not a transport owner: title startup can still have
    /// Play queued. Only an explicit user/accuracy pause admits a paused save.
    pub(super) fn automatic_boundary_ready(
        &self,
        phase: &PlaybackPhase,
        accuracy_paused: bool,
        title_picture_pending: bool,
    ) -> bool {
        (matches!(phase, PlaybackPhase::Paused) && (self.manual_pause || accuracy_paused))
            || (!title_picture_pending
                && matches!(
                    phase,
                    PlaybackPhase::Playing | PlaybackPhase::Buffering { .. }
                ))
    }
}
impl Game {
    pub(super) fn toggle_state_pause(&mut self) {
        self.stop_motor_output(false);
        if self.state_io.busy {
            return;
        }
        self.state_io.manual_pause = !self.state_io.manual_pause;
        self.state_io.message = self.state_io.manual_pause.then(|| PAUSE_HINT.into());
        self.ui_redraw_pending = true;
    }
    pub(super) fn begin_state_save(&mut self) {
        self.stop_motor_output(false);
        if self.state_io.busy || self.state_io.automatic_active() {
            return;
        }
        let Some(runtime) = &self.runtime else {
            self.state_io
                .show_result("No running game to save yet.".into());
            return;
        };
        match runtime.capture_lycostate() {
            Ok(reply) => {
                self.state_io.was_paused = self.state_io.manual_pause;
                self.state_io.busy = true;
                self.state_io.saving = true;
                self.state_io.capture = Some(reply);
                self.state_io.save_request = Some(runtime.request.clone());
                self.state_io.message = Some("Pausing to capture state…".into());
                self.movies.sync_script_phase(Some(&PlaybackPhase::Paused));
            }
            Err(error) => self
                .state_io
                .show_result(format!("Could not capture state: {error}")),
        }
        self.ui_redraw_pending = true;
    }
    pub(super) fn begin_state_load(&mut self) {
        self.stop_motor_output(true);
        if self.state_io.busy || self.state_io.automatic_active() {
            return;
        }
        self.state_io.was_paused = self.state_io.manual_pause;
        self.state_io.busy = true;
        self.state_io.saving = false;
        self.pause_if_needed();
        let initial = self
            .state_io
            .last_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("save.lycostate"));
        match source_picker::SourcePicker::open(&initial, source_picker::SourceKind::LycoStateLoad)
        {
            Ok(picker) => {
                self.state_io.picker = Some(picker);
                self.state_io.message = Some("Choose a state to load…".into());
            }
            Err(error) => self.finish_state_io(format!("Could not open state picker: {error}")),
        }
        self.ui_redraw_pending = true;
    }
    fn finish_state_io(&mut self, message: String) {
        if self.state_io.automatic_capture.is_some() {
            self.finish_automatic_state_capture(message);
            return;
        }
        eprintln!("lycostate: {message}");
        self.state_io.busy = false;
        self.state_io.manual_pause = self.state_io.was_paused;
        self.state_io.capture = None;
        self.state_io.frozen = None;
        self.state_io.save_request = None;
        self.state_io.save_media = None;
        self.state_io.picker = None;
        self.state_io.show_result(message);
        self.ui_redraw_pending = true;
        self.pause_if_needed();
    }
    fn read_state_path(&mut self, path: PathBuf) {
        self.state_io.busy = true;
        self.state_io.last_path = Some(path.clone());
        self.state_io.message = Some("Checking saved state…".into());
        self.pause_if_needed();
        let source = self.source.clone();
        let (tx, rx) = mpsc::channel();
        self.state_io.read = Some(rx);
        std::thread::spawn(move || {
            let result = (|| {
                let state = crate::lycostate::read(&path)?;
                let (request, build) = state.restore_request(source.as_deref())?;
                Ok((state, request, build))
            })()
            .map_err(|error: std::io::Error| error.to_string());
            let _ = tx.send(result);
        });
    }
    pub(super) fn poll_state_io(&mut self) {
        if self.state_io.expire_result(Instant::now()) {
            self.ui_redraw_pending = true;
        }
        self.poll_automatic_state_write();
        self.poll_automatic_state_resume();
        if let Some(error) = self.automatic_capture_error() {
            self.finish_automatic_state_capture(error);
        }
        if !self.state_io.busy
            && !self.state_io.automatic_active()
            && self.settings_session.is_none()
            && self.field_mode
            && let Some((_, tick)) = &self.state_io.automatic
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.game_status().tick.0 >= *tick)
        {
            let (path, _) = self.state_io.automatic.take().unwrap();
            self.state_io.automatic_destination = Some(path);
            self.begin_state_save();
        }
        if self.window.is_some()
            && let Some(path) = self.state_io.startup.take()
        {
            self.read_state_path(path);
        }
        if let Some(result) = self
            .state_io
            .capture
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("Capture worker disconnected".into())),
            })
        {
            self.state_io.capture = None;
            match result {
                Ok(snapshot) => {
                    let different_generation = self
                        .state_io
                        .automatic_capture
                        .as_ref()
                        .is_some_and(|capture| {
                            capture.generation != 0 && capture.generation != snapshot.generation
                        });
                    if different_generation {
                        self.finish_automatic_state_capture(
                            "The playback generation changed before the automatic snapshot; no state was written.".into(),
                        );
                    } else {
                        if let Some(capture) = &mut self.state_io.automatic_capture {
                            capture.generation = snapshot.generation;
                        }
                        self.state_io.frozen = Some(snapshot);
                    }
                }
                Err(error) => self.finish_state_io(format!("Could not save state: {error}")),
            }
        }
        if self.state_io.frozen.is_some() && self.state_io.picker.is_none() {
            self.open_frozen_state_picker();
        }
        if let Some(result) = self
            .state_io
            .picker
            .as_mut()
            .and_then(source_picker::SourcePicker::poll)
        {
            self.state_io.picker = None;
            match result {
                Ok(Some(path)) if self.state_io.saving => self.write_frozen_state(path),
                Ok(Some(path)) => self.read_state_path(path),
                Ok(None) => self.finish_state_io("State dialog cancelled.".into()),
                Err(error) => self.finish_state_io(format!("State dialog failed: {error}")),
            }
        }
        if let Some(result) = self
            .state_io
            .write
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("State file worker disconnected".into()))
                }
            })
        {
            self.state_io.write = None;
            match result {
                Ok(path) => {
                    self.state_io.last_path = Some(path.clone());
                    self.finish_state_io(format!("Saved {}", path.display()));
                }
                Err(error) => self.finish_state_io(format!("Could not save state: {error}")),
            }
        }
        if let Some(result) = self
            .state_io
            .read
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("State file worker disconnected".into()))
                }
            })
        {
            self.state_io.read = None;
            match result {
                Ok(checked) => {
                    // Keep the menu on cancellation or a bad file. Once the
                    // state checks out, finish the old Camp request against
                    // its own runtime before replacing that runtime.
                    if self.settings_session.is_some() {
                        self.handle_settings_action(
                            crate::native_settings::NativeSettingsAction::Close(
                                crate::settings_service::CloseIntent::Back,
                            ),
                        );
                    }
                    self.state_io.after_settings = Some(Box::new(checked));
                }
                Err(error) => self.finish_state_io(format!("Could not load state: {error}")),
            }
        }
        if self.settings_finishing.is_none()
            && self.settings_completion.is_none()
            && let Some(checked) = self.state_io.after_settings.take()
        {
            let (state, request, build) = *checked;
            if self.settings_session.is_some() {
                self.finish_state_io("Could not close Settings to load the state.".into());
            } else if let Err(error) = self.install_saved_state(state, request, build) {
                self.finish_state_io(format!("Could not load state: {error}"));
            }
        }
        self.poll_restored_state();
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct HostState {
    field_mode: bool,
    boot: String,
    logo_frames: u16,
    logo_visible: bool,
    fade: Option<(bool, u16, u16)>,
    black: f32,
    endpoint: Option<bool>,
    widescreen: bool,
    #[serde(default)]
    title_picture_pending: bool,
    #[serde(default)]
    native_title_reset_boot: bool,
    media: serde_json::Value,
}
impl Game {
    fn host_state(&self, media: serde_json::Value) -> HostState {
        let (boot, logo_frames, _) = self.boot.snapshot();
        HostState {
            field_mode: self.field_mode,
            boot: format!("{boot:?}"),
            logo_frames,
            logo_visible: self.logo_visible,
            fade: self.fade,
            black: self.black,
            endpoint: self
                .endpoint
                .map(|e| matches!(e, TitleEndpoint::ContinueSelectionRequired)),
            widescreen: self.settings.aspect_ratio.wide_display(),
            title_picture_pending: self.title_picture_epoch.is_some(),
            native_title_reset_boot: self.native_title_reset_boot,
            media,
        }
    }
    fn write_frozen_state(&mut self, mut path: PathBuf) {
        path.set_extension("lycostate");
        let (Some(snapshot), Some(request), Some(media)) = (
            self.state_io.frozen.take(),
            self.state_io.save_request.take(),
            self.state_io.save_media.take(),
        ) else {
            self.finish_state_io("Captured state is missing.".into());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.state_io.write = Some(rx);
        self.state_io.message = Some("Writing saved state…".into());
        self.ui_redraw_pending = true;
        std::thread::spawn(move || {
            let result = (|| {
                let state = LycoState::capture(&request, snapshot, media.json)?;
                crate::lycostate::write(&path, &state)?;
                Ok(path.clone())
            })()
            .map_err(|error: std::io::Error| format!("{}: {error}", path.display()));
            let _ = tx.send(result);
        });
        self.pause_if_needed();
    }
    fn install_saved_state(
        &mut self,
        mut state: LycoState,
        mut request: PlayRequest,
        build: lycoris_core::GameBuild,
    ) -> Result<(), String> {
        let snapshot = state.take_session_snapshot();
        let saved_tick = snapshot.tick;
        let host: HostState =
            serde_json::from_value(state.media().clone()).map_err(|e| e.to_string())?;
        drop(state);
        // Explicit command-line verification continues *after* the recorded
        // boundary. It must not inject input or picture holds before it.
        // Normal interactive F8 restores still retire any prior test schedule.
        let scripted_continuation = self.state_io.resume_startup && host.field_mode;
        if scripted_continuation {
            self.field_pad.retain(|(tick, _, _)| *tick > saved_tick);
            request.capture_hold = None;
            request.window_capture_holds = self
                .captures
                .iter()
                .map(|capture| capture.tick)
                .filter(|tick| *tick > saved_tick)
                .collect();
            request.window_capture_fast_forward_lead = None;
            eprintln!(
                "lycostate: explicit verification continuation after tick {saved_tick}: {} input edges, {} exact capture holds",
                self.field_pad.len(),
                request.window_capture_holds.len()
            );
        }
        let mut media: MediaEnvelope =
            serde_json::from_value(host.media).map_err(|e| e.to_string())?;
        let boot = match host.boot.as_str() {
            "Init" => BootState::Init,
            "ReturnTitle" => BootState::ReturnTitle,
            "LogoFadeIn" => BootState::LogoFadeIn,
            "LogoHold" => BootState::LogoHold,
            "LogoFadeOut" => BootState::LogoFadeOut,
            "LogoRelease" => BootState::LogoRelease,
            "LoadTitle" => BootState::LoadTitle,
            "ChangeTitle" => BootState::ChangeTitle,
            "TitleScript" => BootState::TitleScript,
            "TitleFadeOut" => BootState::TitleFadeOut,
            "Endpoint" => BootState::Endpoint,
            _ => return Err("Invalid saved title controller".into()),
        };
        let overlay = crate::live_message::OverlayAssets::load_with_font(
            &request.game_path,
            &self.playback_settings.message_font,
        )
        .map_err(|e| e.to_string())?;
        // A development snapshot resumes its recorded spoken samples and
        // timing together; current listening preferences remain configured
        // for the next fresh session. Validate before retiring the caller.
        let mut audio_options =
            audio_lane::AudioOptions::from_settings(&self.playback_settings.audio);
        let active_language = crate::audio_language::identify_language(&request.game_path)
            .ok()
            .or(crate::audio_language::AudioLanguage::from_build(build));
        // The snapshot names its other-language source by path. A state from
        // another machine names a path that is not here: this machine's own
        // other-language source stands in when it speaks the same language,
        // else the loaded game's voices do. The state still loads.
        let spoken = |path: &std::path::Path| {
            let language =
                crate::audio_language::identify_language(path).map_err(|e| e.to_string())?;
            let validated =
                crate::audio_language::validate_alternate_source(&request.game_path, path)
                    .map_err(|e| e.to_string())?;
            if validated.coverage.complete() {
                Ok((
                    language,
                    validated
                        .coverage
                        .movie_policy
                        .for_plan(&request.primary_voice_plan),
                ))
            } else {
                Err(validated.coverage.unresolved.join("; "))
            }
        };
        let mut restored_language = active_language;
        if let Some(path) = request.primary_voice_source.clone() {
            let found = spoken(&path).map(|found| (path.clone(), found)).or_else(|reason| {
                let local = self
                    .playback_settings
                    .audio
                    .alternate_voice_source
                    .clone()
                    .filter(|local| *local != path);
                match local.and_then(|local| spoken(&local).ok().map(|found| (local, found))) {
                    Some(found) => {
                        eprintln!(
                            "lycostate: the snapshot's spoken source {} is unavailable ({reason}); using {}",
                            path.display(),
                            found.0.display()
                        );
                        Ok(found)
                    }
                    None => Err(reason),
                }
            });
            match found {
                Ok((path, (language, movie_policy))) => {
                    request.primary_voice_source = Some(path);
                    restored_language = Some(language);
                    audio_options.primary_movie_policy = movie_policy;
                }
                Err(reason) => {
                    eprintln!(
                        "lycostate: the snapshot's spoken source {} is unavailable ({reason}); the loaded game's voices are used",
                        path.display()
                    );
                    request.primary_voice_source = None;
                    request.primary_voice_plan = Default::default();
                }
            }
        }
        audio_options.recording.clone_from(&request.recording);
        // Validate the media leaves before retiring the current session.
        let mut presenter = game_presenter(self.settings.aspect_ratio);
        presenter.stage_persistence_media(media.persistence.take(), saved_tick)?;
        presenter.set_texture_filter(self.playback_settings.texture_filter);
        presenter.set_texture_filtering(self.playback_settings.texture_filtering);
        presenter.depth_of_field_enabled = self.playback_settings.depth_of_field.enabled();
        presenter.black_bars = self.playback_settings.black_bars;
        let mut movies = movie_view::MovieWorkspace::default();
        movies.set_media_output(self.media.client());
        movies.require_picture_paint_ack();
        movies.attach_source(request.game_path.clone());
        movies.set_primary_movie_policy(audio_options.primary_movie_policy);
        movies.stage_media_restore(media.movie)?;
        if let Some(window) = &self.window {
            presenter
                .import_dissolve_media(window.surface.render_state(), media.dissolve.as_ref())?;
            presenter
                .import_battle_in_media(window.surface.render_state(), media.battle_in.as_ref())?;
        }
        self.stop_motor_output(true);
        self.completed_camp_settings = None;
        self.camp_settings_request = None;
        self.runtime.take();
        self.publish_playtest_boundary();
        if let Some(window) = &self.window {
            self.presenter.retire(Some(window.surface.render_state()));
        }
        self.presenter = presenter;
        self.movies = movies;
        self.source = Some(request.game_path.clone());
        self.field_mode = host.field_mode;
        self.native_title_reset_boot = host.native_title_reset_boot;
        self.native_title_reset_consumed = None;
        self.native_title_reset_resume_start = false;
        self.endpoint = host.endpoint.map(|value| {
            if value {
                TitleEndpoint::ContinueSelectionRequired
            } else {
                TitleEndpoint::NewGame
            }
        });
        self.boot = BootController::from_snapshot(boot, host.logo_frames, self.endpoint);
        self.logo_visible = host.logo_visible;
        self.fade = host.fade;
        self.black = host.black;
        // The saved aspect belongs to the historical replay. Host display,
        // devices, bindings and other preferences remain owned by settings.
        self.deferred_boot_picture.clear();
        self.title_picture_epoch = None;
        self.state_io.restoring_title_picture = host.title_picture_pending;
        self.error = None;
        self.smoke_field = false;
        if !scripted_continuation {
            self.field_pad.clear();
        }
        self.scripted_cross = None;
        self.last_movie_picture = None;
        self.pad = Ps2PadState::default();
        self.pad_delivery = PadDelivery::default();
        if let (Some(active), Some(effective)) = (active_language, restored_language) {
            let configured = self
                .playback_settings
                .audio
                .primary_language
                .unwrap_or(active);
            let effective_choice = if configured == effective {
                self.playback_settings.audio.primary_language
            } else {
                Some(effective)
            };
            if let Some(service) = &mut self.settings_service {
                service.set_effective_primary_language(effective_choice);
            }
            self.playback_settings.audio.primary_language = effective_choice;
            self.settings_audio_status = Some(format!(
                "Restored session plays {} with its recorded voice timing. Configured {} applies to the next fresh game session.",
                effective.label(),
                configured.label()
            ));
        }
        let restoring = RestoringState {
            tick: snapshot.tick,
            digest: snapshot.digest.clone(),
        };
        let runtime = cutscene_view::PlaybackRuntime::start_with_lycostate(
            request,
            build,
            &audio_options,
            self.movies.bridge(),
            self.media.client(),
            snapshot,
        );
        self.presenter
            .set_overlay(Some(Arc::new(overlay)), Some(runtime.overlay_channel()));
        runtime.set_texture_filtering(self.presenter.texture_filtering);
        if scripted_continuation
            && !self.field_pad.is_empty()
            && let Err(error) = runtime.set_scripted_pad(self.field_pad.clone())
        {
            eprintln!("lycostate: verification pad schedule not installed: {error}");
        }
        self.settings_refresh_picture = None;
        self.settings_picture_refresh = None;
        self.runtime_generation = self.runtime_generation.saturating_add(1);
        self.runtime = Some(runtime);
        self.publish_playtest_boundary();
        self.state_io.restoring = Some(restoring);
        self.state_io.message = Some("Restoring saved session…".into());
        self.ui_redraw_pending = true;
        Ok(())
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct MediaEnvelope {
    #[serde(default)]
    persistence: Option<crate::picture_media::PersistenceDrawMediaState>,
    dissolve: Option<presentation::DissolveMediaState>,
    #[serde(default)]
    battle_in: Option<presentation::BattleInMediaState>,
    movie: Option<movie_view::MovieMediaState>,
}
impl Game {
    pub(super) fn begin_automatic_state_save(
        &mut self,
        id: u64,
        path: PathBuf,
        max_bytes: u64,
    ) -> Result<(), String> {
        if self.state_io.busy || self.state_io.automatic_active() {
            return Err("Another saved-state operation is still active.".into());
        }
        if self.settings_session.is_some()
            || self.title_load_menu.is_some()
            || self.field_save_menu.is_some()
        {
            return Err("The game is inside a host menu; no portable snapshot was taken.".into());
        }
        if self.state_io.startup.is_some() || self.window.is_none() {
            return Err("The game window or startup state is not ready for a snapshot.".into());
        }
        if self.error.is_some() {
            return Err("The game has failed; no automatic snapshot was taken.".into());
        }
        if !self.field_mode && self.boot.state() != BootState::TitleScript {
            return Err("There is no active field or title-script boundary to capture.".into());
        }
        if max_bytes == 0 {
            return Err("The playtest capture byte budget is exhausted.".into());
        }
        let runtime = self
            .runtime
            .as_ref()
            .ok_or("There is no playback session to capture.")?;
        let status = runtime.status();
        if status.preparation_pending
            || status.first_picture_pending.is_some()
            || status.settings_request.is_some()
            || !self.state_io.automatic_boundary_ready(
                &status.phase,
                status.unsupported_pause.is_some(),
                !self.field_mode && self.title_picture_epoch.is_some(),
            )
        {
            return Err(format!(
                "The playback boundary is unavailable for an automatic snapshot: {:?}.",
                status.phase
            ));
        }
        let reply = runtime.capture_lycostate()?;
        let capture = AutomaticCapture {
            id,
            path,
            max_bytes,
            epoch: runtime.epoch(),
            generation: status.generation.0,
            was_running: matches!(
                status.phase,
                PlaybackPhase::Playing | PlaybackPhase::Buffering { .. }
            ),
            started: Instant::now(),
            previous_message: self.state_io.message.take(),
        };
        self.state_io.save_request = Some(runtime.request.clone());
        self.state_io.capture = Some(reply);
        self.state_io.automatic_capture = Some(capture);
        self.state_io.busy = true;
        self.state_io.saving = true;
        self.state_io.message = Some("Capturing a playtest checkpoint…".into());
        self.movies.sync_script_phase(Some(&PlaybackPhase::Paused));
        self.ui_redraw_pending = true;
        Ok(())
    }

    pub(super) fn take_automatic_state_result(&mut self) -> Option<AutomaticStateResult> {
        self.state_io.automatic_result.take()
    }

    /// Once a manual write has started, allow it to finish replacing the file.
    /// No more frame callbacks will poll the result after the window closes.
    pub(super) fn finish_state_write_on_exit(&mut self) {
        let Some(write) = self.state_io.write.take() else {
            return;
        };
        let result = write
            .recv_timeout(SAVE_EXIT_TIMEOUT)
            .unwrap_or_else(|error| Err(format!("state file worker: {error}")));
        match result {
            Ok(path) => self.state_io.last_path = Some(path),
            Err(error) => {
                self.error
                    .get_or_insert_with(|| format!("Could not save state: {error}"));
            }
        }
    }

    /// The exit path cannot paint a pending snapshot. Completed media is written
    /// on its existing worker; unfinished snapshot/write work is reported honestly.
    pub(super) fn finish_automatic_state_on_exit(&mut self) {
        if self.state_io.automatic_capture.is_some() {
            self.finish_automatic_state_capture(
                "The game closed before the session and media snapshot completed; no state was written.".into(),
            );
        }
        let resume_deadline = Instant::now() + Duration::from_secs(1);
        while self.state_io.automatic_prepared_write.is_some() && Instant::now() < resume_deadline {
            self.poll_prepared_automatic_state_write();
            if self.state_io.automatic_prepared_write.is_some() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if let Some(prepared) = self.state_io.automatic_prepared_write.take() {
            self.state_io.automatic_result = Some(AutomaticStateResult {
                id: prepared.capture.id,
                result: Err("The game closed before playback confirmed its automatic snapshot was released; no state was written.".into()),
            });
        }
        if let Some(write) = self.state_io.automatic_write.take() {
            let result = match write.result.recv_timeout(SAVE_EXIT_TIMEOUT) {
                Ok(result) => result,
                Err(mpsc::RecvTimeoutError::Timeout) => Err(
                    "The game closed while the automatic state file worker was unfinished; capture completion is unconfirmed.".into(),
                ),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Err("The automatic state file worker disconnected before completion.".into())
                }
            };
            self.state_io.automatic_result = Some(AutomaticStateResult {
                id: write.id,
                result,
            });
        }
    }

    fn automatic_capture_error(&self) -> Option<String> {
        let capture = self.state_io.automatic_capture.as_ref()?;
        if capture.started.elapsed() >= AUTOMATIC_CAPTURE_TIMEOUT {
            return Some(format!(
                "The automatic snapshot timed out after {} seconds while waiting for its session snapshot or exact picture/media; no state was written.",
                AUTOMATIC_CAPTURE_TIMEOUT.as_secs()
            ));
        }
        let Some(runtime) = &self.runtime else {
            return Some(
                "The playback session ended before the automatic snapshot; no state was written."
                    .into(),
            );
        };
        if runtime.epoch() != capture.epoch {
            return Some(
                "The playback runtime changed before the automatic snapshot; no state was written."
                    .into(),
            );
        }
        match runtime.game_status().phase {
            PlaybackPhase::Failed { message } => Some(format!(
                "Playback failed before the automatic snapshot: {message}; no state was written."
            )),
            PlaybackPhase::Stopped | PlaybackPhase::Completed => {
                Some("Playback left the captured boundary before the automatic snapshot; no state was written.".into())
            }
            _ => None,
        }
    }

    fn release_automatic_snapshot(&mut self, capture: &AutomaticCapture) -> Result<bool, String> {
        self.state_io.busy = false;
        self.state_io.capture = None;
        self.state_io.frozen = None;
        self.state_io.save_request = None;
        self.state_io.save_media = None;
        self.state_io.message = capture.previous_message.clone();
        self.ui_redraw_pending = true;
        let Some(runtime) = &self.runtime else {
            return Ok(false);
        };
        let status = runtime.game_status();
        let same_runtime =
            runtime.epoch() == capture.epoch && runtime.status().generation.0 == capture.generation;
        if same_runtime {
            self.next_tick = Instant::now();
        }
        if automatic_resume_allowed(
            capture.was_running,
            same_runtime,
            self.state_io.manual_pause,
            self.settings_session.is_some() || self.error.is_some(),
            status.unsupported_pause.is_some(),
            &status.phase,
        ) {
            if let Err(error) = runtime.send(TransportCommand::Play) {
                self.state_io.automatic_resume = Some((capture.epoch, capture.generation));
                return Err(format!(
                    "The automatic snapshot could not resume its playback: {error}"
                ));
            }
            self.movies.sync_script_phase(Some(&PlaybackPhase::Playing));
            return Ok(true);
        }
        Ok(false)
    }

    fn poll_automatic_state_resume(&mut self) {
        let Some((epoch, generation)) = self.state_io.automatic_resume else {
            return;
        };
        let Some(runtime) = &self.runtime else {
            self.state_io.automatic_resume = None;
            return;
        };
        let status = runtime.game_status();
        if runtime.epoch() != epoch
            || runtime.status().generation.0 != generation
            || status.unsupported_pause.is_some()
            || matches!(
                status.phase,
                PlaybackPhase::Failed { .. }
                    | PlaybackPhase::Stopped
                    | PlaybackPhase::Completed
                    | PlaybackPhase::Preparing
                    | PlaybackPhase::Idle
            )
        {
            self.state_io.automatic_resume = None;
            return;
        }
        if self.state_io.manual_pause || self.settings_session.is_some() || self.error.is_some() {
            self.state_io.automatic_resume = None;
            return;
        }
        if runtime.send(TransportCommand::Play).is_ok() {
            self.state_io.automatic_resume = None;
            self.movies.sync_script_phase(Some(&PlaybackPhase::Playing));
        }
    }

    fn finish_automatic_state_capture(&mut self, mut error: String) {
        let Some(capture) = self.state_io.automatic_capture.take() else {
            return;
        };
        if let Err(resume_error) = self.release_automatic_snapshot(&capture) {
            error.push_str(&format!(" {resume_error}"));
        }
        eprintln!("playtest capture: {error}");
        self.state_io.automatic_result = Some(AutomaticStateResult {
            id: capture.id,
            result: Err(error),
        });
    }

    fn write_automatic_frozen_state(&mut self) {
        let Some(capture) = self.state_io.automatic_capture.as_ref() else {
            return;
        };
        let Some(runtime) = &self.runtime else {
            self.finish_automatic_state_capture(
                "The playback session disappeared before writing its snapshot.".into(),
            );
            return;
        };
        let status = runtime.status();
        if runtime.epoch() != capture.epoch || status.generation.0 != capture.generation {
            self.finish_automatic_state_capture("The runtime or playback generation changed while snapshot media was frozen; no state was written.".into());
            return;
        }
        let (Some(snapshot), Some(request), Some(mut media)) = (
            self.state_io.frozen.take(),
            self.state_io.save_request.take(),
            self.state_io.save_media.take(),
        ) else {
            self.finish_automatic_state_capture(
                "The automatic snapshot is missing its session snapshot, launch request, or host media."
                    .into(),
            );
            return;
        };
        let mut boundary = self.playtest_boundary_context();
        boundary.tick = Some(snapshot.tick);
        if status.boundary_map_tick.map(|tick| tick.0) != Some(snapshot.tick) {
            boundary.map = None;
            boundary.map_tick = None;
        }
        media.json["playtest_capture"] = serde_json::json!({
            "request_id": capture.id,
            "epoch": capture.epoch,
            "generation": snapshot.generation,
            "tick": snapshot.tick,
            "digest": snapshot.digest,
            "current_event": status.current_event,
            "boundary_context": boundary,
            "boundary_map": boundary.map,
            "boundary_map_tick": boundary.map_tick,
            "timing": "next_safe_boundary",
        });
        let Some(capture) = self.state_io.automatic_capture.take() else {
            return;
        };
        // Release transport and media before hashing sources, compression,
        // file creation, or any other state-file work begins.
        let wait_for_resume = match self.release_automatic_snapshot(&capture) {
            Ok(resuming) => resuming,
            Err(error) => {
                self.state_io.automatic_result = Some(AutomaticStateResult {
                    id: capture.id,
                    result: Err(error),
                });
                return;
            }
        };
        self.state_io.automatic_prepared_write = Some(PreparedAutomaticWrite {
            capture,
            snapshot,
            request,
            media,
            wait_for_resume,
            prepared_at: Instant::now(),
            boundary,
        });
        self.poll_prepared_automatic_state_write();
    }

    fn poll_prepared_automatic_state_write(&mut self) {
        let Some(prepared) = &self.state_io.automatic_prepared_write else {
            return;
        };
        let resumed_or_stopped = !prepared.wait_for_resume
            || self.state_io.manual_pause
            || self.settings_session.is_some()
            || self.error.is_some()
            || self.runtime.as_ref().is_none_or(|runtime| {
                if runtime.epoch() != prepared.capture.epoch {
                    return true;
                }
                let status = runtime.game_status();
                status.unsupported_pause.is_some()
                    || matches!(
                        status.phase,
                        PlaybackPhase::Playing
                            | PlaybackPhase::Buffering { .. }
                            | PlaybackPhase::Failed { .. }
                            | PlaybackPhase::Stopped
                            | PlaybackPhase::Completed
                    )
            });
        if !resumed_or_stopped {
            if prepared.prepared_at.elapsed() >= AUTOMATIC_CAPTURE_TIMEOUT {
                let Some(prepared) = self.state_io.automatic_prepared_write.take() else {
                    return;
                };
                self.state_io.automatic_result = Some(AutomaticStateResult {
                    id: prepared.capture.id,
                    result: Err("Playback did not confirm its automatic snapshot pause was released within 12 seconds; no state file was written.".into()),
                });
            }
            return;
        }
        let Some(prepared) = self.state_io.automatic_prepared_write.take() else {
            return;
        };
        let PreparedAutomaticWrite {
            capture,
            snapshot,
            request,
            media,
            boundary,
            ..
        } = prepared;
        let id = capture.id;
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("lycoris-playtest-state".into())
            .spawn(move || {
                let result = (|| -> std::io::Result<AutomaticStateArtifact> {
                    let tick = snapshot.tick;
                    let digest = snapshot.digest.clone();
                    let state = LycoState::capture(&request, snapshot, media.json)?;
                    write_automatic_state(&capture.path, &state, capture.max_bytes)?;
                    Ok(AutomaticStateArtifact {
                        path: capture.path,
                        tick,
                        digest,
                        boundary,
                    })
                })()
                .map_err(|error| error.to_string());
                let _ = tx.send(result);
            });
        match worker {
            Ok(_) => self.state_io.automatic_write = Some(AutomaticWrite { id, result: rx }),
            Err(error) => {
                self.state_io.automatic_result = Some(AutomaticStateResult {
                    id,
                    result: Err(format!(
                        "The automatic state file worker could not start: {error}"
                    )),
                })
            }
        }
    }

    fn poll_automatic_state_write(&mut self) {
        self.poll_prepared_automatic_state_write();
        let completed = self.state_io.automatic_write.as_ref().and_then(|write| {
            match write.result.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("The automatic state file worker disconnected.".into()))
                }
            }
        });
        if let Some(result) = completed {
            let Some(write) = self.state_io.automatic_write.take() else {
                return;
            };
            self.state_io.automatic_result = Some(AutomaticStateResult {
                id: write.id,
                result,
            });
            self.ui_redraw_pending = true;
        }
    }
}

fn automatic_resume_allowed(
    was_running: bool,
    same_epoch: bool,
    manual_pause: bool,
    host_blocked: bool,
    accuracy_paused: bool,
    phase: &PlaybackPhase,
) -> bool {
    was_running
        && same_epoch
        && !manual_pause
        && !host_blocked
        && !accuracy_paused
        && matches!(
            phase,
            PlaybackPhase::Playing | PlaybackPhase::Paused | PlaybackPhase::Buffering { .. }
        )
}

/// Publish a valid standard state once, without an overwrite or a partial
/// destination. Its fresh staging directory is the only cleanup scope.
fn write_automatic_state(
    path: &std::path::Path,
    state: &LycoState,
    max_bytes: u64,
) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Automatic state path has no parent"))?;
    if path.try_exists()? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Automatic state path already exists; it will not be replaced",
        ));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_nanos();
    let directory = parent.join(format!(
        ".playtest-state-{}-{stamp}-{}",
        std::process::id(),
        STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory)?;
    let staged = directory.join("state.lycostate");
    let result = crate::lycostate::write(&staged, state)
        .and_then(|()| publish_automatic_state(&staged, path, max_bytes));
    // No recursive deletion: an unexpected file keeps its directory intact.
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_dir(&directory);
    result
}

fn publish_automatic_state(
    staged: &std::path::Path,
    path: &std::path::Path,
    max_bytes: u64,
) -> std::io::Result<()> {
    let bytes = std::fs::metadata(staged)?.len();
    if bytes > max_bytes {
        return Err(std::io::Error::other(format!(
            "Automatic state uses {bytes} bytes, exceeding its remaining {max_bytes}-byte budget"
        )));
    }
    std::fs::hard_link(staged, path).map_err(|error| std::io::Error::new(error.kind(), format!("Could not atomically create the automatic state file (destination must be new and filesystem must support hard links): {error}")))
}

#[cfg(test)]
#[path = "../tests/unit/game_lycostate/tests.rs"]
mod automatic_state_tests;

impl Game {
    fn open_frozen_state_picker(&mut self) {
        let Some(snapshot) = &self.state_io.frozen else {
            return;
        };
        let target = snapshot.tick;
        if !self.movies.script_picture_pending_or_owned()
            && self.presenter.uploaded_tick() != Some(target)
            && !self.native_reset_retained_cut(target)
        {
            if let Some(error) = self.presenter.picture_failure(target) {
                let message = format!("Could not capture state: picture {target} failed: {error}");
                if let Some(runtime) = &self.runtime {
                    let _ =
                        runtime.fail_first_picture(self.presenter.epoch(), target, message.clone());
                }
                if self.state_io.automatic_capture.is_none() {
                    self.state_io.was_paused = true;
                }
                self.finish_state_io(message);
                return;
            }
            self.ui_redraw_pending = true;
            return;
        }
        if self.state_io.automatic_capture.is_some()
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.game_status().first_picture_pending.is_some())
        {
            self.ui_redraw_pending = true;
            return;
        }
        // A picture rendered ahead of the cut has advanced the persistence
        // history and the effect passes past it; return it so they are the
        // cut's own.
        if let (Some(runtime), Some(window)) = (&self.runtime, &self.window) {
            self.presenter
                .cancel_ahead(window.surface.render_state(), runtime.slot());
        }
        let result = (|| -> Result<FrozenMedia, String> {
            let window = self.window.as_ref().ok_or("No game window")?;
            let dissolve = self
                .presenter
                .export_dissolve_media(window.surface.render_state())?;
            let movie = self.movies.capture_media_state()?;
            let battle_in = self
                .presenter
                .export_battle_in_media(window.surface.render_state())?;
            if self.state_io.automatic_capture.is_some()
                && self.movies.script_picture_pending_or_owned()
                && movie.is_none()
            {
                return Err("The active script movie has no portable presented media snapshot; no movie frame was fabricated.".into());
            }
            // The AA history is not saved: a full-resolution image (44.6 MB
            // at 5160x2160) that only let the first picture after a load
            // blend with the one before it. A load starts the AA pass fresh.
            let envelope = MediaEnvelope {
                persistence: self
                    .presenter
                    .export_persistence_media(window.surface.render_state(), target)?,
                dissolve,
                battle_in,
                movie,
            };
            let media = serde_json::to_value(envelope).map_err(|e| e.to_string())?;
            Ok(FrozenMedia {
                json: serde_json::to_value(self.host_state(media)).map_err(|e| e.to_string())?,
            })
        })();
        match result {
            Err(error) => self.finish_state_io(format!("Could not capture state: {error}")),
            Ok(media) => {
                self.state_io.save_media = Some(media);
                if self.state_io.automatic_capture.is_some() {
                    self.write_automatic_frozen_state();
                    return;
                }
                if let Some(path) = self.state_io.automatic_destination.take() {
                    self.write_frozen_state(path);
                    return;
                }
                let initial = self.state_io.last_path.clone().unwrap_or_else(|| {
                    std::env::current_dir()
                        .unwrap_or_default()
                        .join(format!("state-{target}.lycostate"))
                });
                match source_picker::SourcePicker::open(
                    &initial,
                    source_picker::SourceKind::LycoStateSave,
                ) {
                    Ok(picker) => {
                        self.state_io.picker = Some(picker);
                        self.state_io.message = Some("Paused · Choose where to save…".into());
                        self.ui_redraw_pending = true;
                    }
                    Err(error) => {
                        self.finish_state_io(format!("Could not open state picker: {error}"))
                    }
                }
            }
        }
    }
    fn poll_restored_state(&mut self) {
        if self.state_io.restoring.is_none() {
            return;
        }
        let Some(runtime) = &self.runtime else {
            return;
        };
        let status = runtime.game_status();
        match status.phase {
            PlaybackPhase::Failed { message } => {
                self.state_io.restoring = None;
                self.state_io.was_paused = true;
                self.finish_state_io(format!("State restoration failed: {message}"));
            }
            PlaybackPhase::Paused if !status.preparation_pending => {
                if let Err(error) = self
                    .movies
                    .begin_staged_media_restore(&self.playback_settings)
                {
                    self.state_io.restoring = None;
                    self.state_io.was_paused = true;
                    self.finish_state_io(format!("Could not restore movie: {error}"));
                    return;
                }
                if let Some(error) = self.movies.take_media_restore_error() {
                    self.state_io.restoring = None;
                    self.state_io.was_paused = true;
                    self.finish_state_io(format!("Could not restore movie: {error}"));
                    return;
                }
                if self.movies.media_restore_pending() {
                    self.ui_redraw_pending = true;
                    return;
                }
                if !self.movies.script_picture_pending_or_owned()
                    && self.presenter.uploaded_tick() != Some(status.tick.0)
                {
                    if let Some(error) = self.presenter.picture_failure(status.tick.0) {
                        let message = format!(
                            "State restoration failed: picture {} failed: {error}",
                            status.tick.0
                        );
                        let _ = runtime.fail_first_picture(
                            self.presenter.epoch(),
                            status.tick.0,
                            message.clone(),
                        );
                        self.state_io.restoring = None;
                        self.state_io.was_paused = true;
                        self.state_io.resume_startup = false;
                        self.finish_state_io(message);
                        return;
                    }
                    self.ui_redraw_pending = true;
                    return;
                }
                // Upload is not the presentation acknowledgement. Resuming
                // here could race the worker's first-picture timeout and
                // accidentally start the seed session after a failed restore.
                if status.first_picture_pending.is_some() {
                    self.ui_redraw_pending = true;
                    return;
                }
                let saved = self.state_io.restoring.take();
                self.title_picture_epoch =
                    std::mem::take(&mut self.state_io.restoring_title_picture)
                        .then_some(runtime.epoch());
                let resume = std::mem::take(&mut self.state_io.resume_startup)
                    && status.unsupported_pause.is_none();
                self.state_io.was_paused = !resume;
                let digest = runtime.status().last_digest;
                match saved {
                    Some(saved) if saved.tick == status.tick.0 && saved.digest == digest => {
                        eprintln!("lycostate: verified tick {} digest {digest}", status.tick.0);
                    }
                    Some(saved) => eprintln!(
                        "lycostate: restored tick {} digest {digest} differs from the saved tick {} digest {}",
                        status.tick.0, saved.tick, saved.digest
                    ),
                    None => eprintln!("lycostate: restored tick {} digest {digest}", status.tick.0),
                }
                // Reapply the host choice only after the restored session has
                // published its saved boundary, so loading never changes it.
                if let Err(error) =
                    runtime.set_wide_display(self.settings.aspect_ratio.wide_display())
                {
                    self.state_io.was_paused = true;
                    self.finish_state_io(format!("Could not restore display preference: {error}"));
                    return;
                }
                if let Err(error) = runtime.set_dialogue_mode(self.playback_settings.dialogue_mode)
                {
                    self.state_io.was_paused = true;
                    self.finish_state_io(format!("Could not restore dialogue preference: {error}"));
                    return;
                }
                self.finish_state_io(if resume {
                    "State loaded".into()
                } else {
                    format!("State loaded · {PAUSE_HINT}")
                });
            }
            _ => {}
        }
    }
}
