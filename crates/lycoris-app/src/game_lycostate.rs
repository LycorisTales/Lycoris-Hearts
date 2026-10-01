//! Debug state UI: simulation freezes before any native modal dialog opens.
use super::*;
use crate::lycostate::LycoState;
use lycoris_engine::session::ReplayTranscript;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct StateIo {
    manual_pause: bool,
    busy: bool,
    was_paused: bool,
    pub(super) message: Option<String>,
    startup: Option<PathBuf>,
    resume_startup: bool,
    automatic: Option<(PathBuf, u64)>,
    automatic_destination: Option<PathBuf>,
    last_path: Option<PathBuf>,
    capture: Option<Receiver<Result<ReplayTranscript, String>>>,
    frozen: Option<ReplayTranscript>,
    save_request: Option<PlayRequest>,
    save_media: Option<serde_json::Value>,
    picker: Option<source_picker::SourcePicker>,
    saving: bool,
    read: Option<Receiver<Result<(LycoState, PlayRequest, lycoris_core::GameBuild), String>>>,
    write: Option<Receiver<Result<PathBuf, String>>>,
    restoring: Option<serde_json::Value>,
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
            write: None,
            restoring: None,
        }
    }
    pub(super) fn paused(&self) -> bool {
        self.manual_pause || self.busy
    }
    pub(super) fn busy_for_settings(&self) -> bool {
        self.busy || self.startup.is_some()
    }
}
impl Game {
    pub(super) fn toggle_state_pause(&mut self) {
        if self.state_io.busy {
            return;
        }
        self.state_io.manual_pause = !self.state_io.manual_pause;
        self.state_io.message = self
            .state_io
            .manual_pause
            .then(|| "Paused · Use the Pause action to resume".into());
        self.ui_redraw_pending = true;
    }
    pub(super) fn begin_state_save(&mut self) {
        if self.state_io.busy || self.settings_session.is_some() {
            return;
        }
        let Some(runtime) = &self.runtime else {
            self.state_io.message = Some("No running game to save yet.".into());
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
            Err(error) => self.state_io.message = Some(format!("Could not capture state: {error}")),
        }
        self.ui_redraw_pending = true;
    }
    pub(super) fn begin_state_load(&mut self) {
        if self.state_io.busy || self.settings_session.is_some() {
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
        eprintln!("lycostate: {message}");
        self.state_io.busy = false;
        self.state_io.manual_pause = self.state_io.was_paused;
        self.state_io.capture = None;
        self.state_io.frozen = None;
        self.state_io.save_request = None;
        self.state_io.save_media = None;
        self.state_io.picker = None;
        self.state_io.message = Some(message);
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
        if !self.state_io.busy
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
                Ok(transcript) => self.state_io.frozen = Some(transcript),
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
                Ok((state, request, build)) => {
                    if let Err(error) = self.install_saved_state(state, request, build) {
                        self.finish_state_io(format!("Could not load state: {error}"));
                    }
                }
                Err(error) => self.finish_state_io(format!("Could not load state: {error}")),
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
            widescreen: self.settings.aspect_ratio == AspectRatio::Wide16x9,
            media,
        }
    }
    fn write_frozen_state(&mut self, mut path: PathBuf) {
        path.set_extension("lycostate");
        let (Some(transcript), Some(request), Some(media)) = (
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
        std::thread::spawn(move || {
            let result = (|| {
                let state = LycoState::capture(&request, transcript, media)?;
                crate::lycostate::write(&path, &state)?;
                Ok(path)
            })()
            .map_err(|error: std::io::Error| error.to_string());
            let _ = tx.send(result);
        });
    }
    fn install_saved_state(
        &mut self,
        state: LycoState,
        mut request: PlayRequest,
        build: lycoris_core::GameBuild,
    ) -> Result<(), String> {
        let transcript = state.transcript().map_err(|e| e.to_string())?;
        let host: HostState =
            serde_json::from_value(state.media().clone()).map_err(|e| e.to_string())?;
        // Explicit command-line verification continues *after* the recorded
        // boundary. It must not inject input or picture holds into replay.
        // Normal interactive F8 restores still retire any prior test schedule.
        let scripted_continuation = self.state_io.resume_startup && host.field_mode;
        if scripted_continuation {
            self.field_pad
                .retain(|(tick, _, _)| *tick > transcript.target_tick);
            request.capture_hold = None;
            request.window_capture_holds = self
                .captures
                .iter()
                .map(|capture| capture.tick)
                .filter(|tick| *tick > transcript.target_tick)
                .collect();
            request.window_capture_fast_forward_lead = None;
            eprintln!(
                "lycostate: explicit verification continuation after tick {}: {} input edges, {} exact capture holds",
                transcript.target_tick,
                self.field_pad.len(),
                request.window_capture_holds.len()
            );
        }
        let media: MediaEnvelope =
            serde_json::from_value(host.media.clone()).map_err(|e| e.to_string())?;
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
        audio_options.primary_voice_source = request.primary_voice_source.clone();
        audio_options.voice_source_2 = request.voice_source_2.clone();
        let active_language = crate::audio_language::AudioLanguage::from_build(build);
        let restored_language = request
            .primary_voice_source
            .as_deref()
            .map(crate::audio_language::identify_language)
            .transpose()
            .map_err(|error| error.to_string())?
            .or(active_language);
        if let Some(path) = request.primary_voice_source.as_deref() {
            let validated =
                crate::audio_language::validate_alternate_source(&request.game_path, path)
                    .map_err(|error| {
                        format!("The snapshot's spoken source is unavailable: {error}")
                    })?;
            if !validated.coverage.complete() {
                return Err(format!(
                    "The snapshot's spoken source has incomplete coverage: {}",
                    validated.coverage.unresolved.join("; ")
                ));
            }
            audio_options.primary_movie_policy = validated.coverage.movie_policy;
        }
        // Validate the media leaves before retiring the current session.
        let mut presenter = game_presenter(self.settings.aspect_ratio);
        presenter.set_texture_filter(self.playback_settings.texture_filter);
        presenter.set_texture_filtering(self.playback_settings.texture_filtering);
        presenter.depth_of_field_enabled = self.playback_settings.depth_of_field.enabled();
        let mut movies = movie_view::MovieWorkspace::default();
        movies.set_media_output(self.media.client());
        movies.require_picture_paint_ack();
        movies.attach_source(request.game_path.clone());
        movies.set_primary_movie_policy(audio_options.primary_movie_policy);
        movies.stage_media_restore(media.movie)?;
        if let Some(window) = &self.window {
            presenter
                .import_dissolve_media(window.surface.render_state(), media.dissolve.as_ref())?;
        }
        self.runtime.take();
        if let Some(window) = &self.window {
            self.presenter.retire(Some(window.surface.render_state()));
        }
        self.presenter = presenter;
        self.movies = movies;
        self.source = Some(request.game_path.clone());
        self.field_mode = host.field_mode;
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
        let runtime = cutscene_view::PlaybackRuntime::start_with_lycostate(
            request,
            build,
            &audio_options,
            self.movies.bridge(),
            self.media.client(),
            transcript,
            media
                .audio_holds
                .into_iter()
                .map(
                    |(tick, frames)| lycoris_audio::playback_service::HostAudioHold {
                        tick,
                        frames,
                    },
                )
                .collect(),
        );
        self.presenter
            .set_overlay(Some(Arc::new(overlay)), Some(runtime.overlay_channel()));
        self.settings_refresh_picture = None;
        self.settings_picture_refresh = None;
        self.runtime = Some(runtime);
        self.state_io.restoring = Some(host.media);
        self.state_io.message = Some("Restoring saved session…".into());
        self.ui_redraw_pending = true;
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MediaEnvelope {
    dissolve: Option<presentation::DissolveMediaState>,
    movie: Option<movie_view::MovieMediaState>,
    #[serde(default)]
    audio_holds: Vec<(u64, u64)>,
}
impl Game {
    fn open_frozen_state_picker(&mut self) {
        let Some(transcript) = &self.state_io.frozen else {
            return;
        };
        let target = transcript.target_tick;
        if !self.movies.script_picture_pending_or_owned()
            && self.presenter.uploaded_tick() != Some(target)
        {
            if let Some(error) = self.presenter.picture_failure(target) {
                let message = format!("Could not capture state: picture {target} failed: {error}");
                if let Some(runtime) = &self.runtime {
                    let _ =
                        runtime.fail_first_picture(self.presenter.epoch(), target, message.clone());
                }
                self.state_io.was_paused = true;
                self.finish_state_io(message);
                return;
            }
            self.ui_redraw_pending = true;
            return;
        }
        let result = (|| -> Result<serde_json::Value, String> {
            let window = self.window.as_ref().ok_or("No game window")?;
            let dissolve = self
                .presenter
                .export_dissolve_media(window.surface.render_state())?;
            let movie = self.movies.capture_media_state()?;
            let audio_holds = self
                .runtime
                .as_ref()
                .ok_or("No playback session")?
                .capture_audio_holds()?
                .into_iter()
                .filter(|hold| hold.tick <= target.saturating_add(1))
                .map(|hold| (hold.tick, hold.frames))
                .collect();
            let media = serde_json::to_value(MediaEnvelope {
                dissolve,
                movie,
                audio_holds,
            })
            .map_err(|e| e.to_string())?;
            serde_json::to_value(self.host_state(media)).map_err(|e| e.to_string())
        })();
        match result {
            Err(error) => self.finish_state_io(format!("Could not capture state: {error}")),
            Ok(media) => {
                self.state_io.save_media = Some(media);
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
                        self.state_io.message =
                            Some(format!("Paused at tick {target} · Choose where to save…"));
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
            PlaybackPhase::Seeking { target, reached } => {
                self.state_io.message = Some(format!(
                    "Restoring state… {} / {} ticks",
                    reached.0, target.0
                ));
                self.ui_redraw_pending = true;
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
                self.state_io.restoring = None;
                let resume = std::mem::take(&mut self.state_io.resume_startup)
                    && status.unsupported_pause.is_none();
                self.state_io.was_paused = !resume;
                eprintln!(
                    "lycostate: verified tick {} digest {}",
                    status.tick.0,
                    runtime.status().last_digest
                );
                // Reapply the host choice only after the replay has verified
                // its historical boundary, so save loading never changes it.
                if let Err(error) =
                    runtime.set_wide_display(self.settings.aspect_ratio == AspectRatio::Wide16x9)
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
                    format!("Loaded tick {} · Running", status.tick.0)
                } else {
                    format!(
                        "Loaded tick {} · Paused · Use the Pause action to resume",
                        status.tick.0
                    )
                });
            }
            _ => {}
        }
    }
}
