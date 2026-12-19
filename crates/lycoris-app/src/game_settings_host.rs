//! Host adapters for the shared settings session. Drawing emits commands only.
use super::*;
use crate::native_settings::{NativeSettingsAction, NativeSettingsPicker};
use crate::settings_service::{
    CloseIntent, CloseRequest, SettingId, SettingsBundle, SettingsCaller, SettingsEffects,
    SettingsOutcome,
};
use crate::settings_text as words;
use std::{io, path::Path};

pub(super) struct AudioSourceValidation {
    active: PathBuf,
    path: PathBuf,
    edit: Option<SettingId>,
    reply: Receiver<io::Result<crate::audio_language::ValidatedAudioSource>>,
}

#[cfg(test)]
impl AudioSourceValidation {
    pub(super) fn for_test(
        active: PathBuf,
        path: PathBuf,
        reply: Receiver<io::Result<crate::audio_language::ValidatedAudioSource>>,
    ) -> Self {
        Self {
            active,
            path,
            edit: Some(SettingId::AlternateAudioSource),
            reply,
        }
    }
}

/// Speaker Settings' BGM fade, per 60 Hz menu tick: 30 ticks either way.
const MUSIC_DUCK_STEP: f32 = 1.0 / 30.0;

/// The most 60 Hz menu ticks one frame catches up; a longer stall is dropped.
const SETTINGS_CATCH_UP_TICKS: u32 = 4;

/// Tracks which `egui::Key` each held PS2 controller bit was pressed as, so
/// swapping the Confirm/Cancel layout while a button is held still releases
/// the original `egui::Key` (matching [`super::menu_input::KeyboardNavigation`]).
#[derive(Default)]
pub(super) struct ControllerNavigation {
    held: Vec<(u16, egui::Key)>,
}

impl ControllerNavigation {
    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    pub(super) fn update(&mut self, events: &mut Vec<egui::Event>, held: u16) {
        let mut released = Vec::new();
        self.held.retain(|&(bit, key)| {
            if held & bit == 0 {
                released.push(key);
                false
            } else {
                true
            }
        });
        for key in released {
            if !self.held.iter().any(|&(_, active)| active == key) {
                events.push(Self::key_event(key, false));
            }
        }
        for (bit, key) in [
            (16, egui::Key::ArrowUp),
            (64, egui::Key::ArrowDown),
            (128, egui::Key::ArrowLeft),
            (32, egui::Key::ArrowRight),
            (lycoris_engine::pad::confirm_button(), egui::Key::Enter),
            (lycoris_engine::pad::cancel_button(), egui::Key::Escape),
            (1024, egui::Key::PageUp),
            (2048, egui::Key::PageDown),
            // L2 and R2: a list longer than its window pages, as the Camp's do.
            (256, egui::Key::Home),
            (512, egui::Key::End),
            // Triangle: Speaker Settings opens and plays Flau's voice with it.
            (4096, egui::Key::Tab),
            // Select: Speaker Settings puts the speakers back.
            (1, egui::Key::Backspace),
        ] {
            if held & bit != 0 && !self.held.iter().any(|&(active_bit, _)| active_bit == bit) {
                if !self.held.iter().any(|&(_, active_key)| active_key == key) {
                    events.push(Self::key_event(key, true));
                }
                self.held.push((bit, key));
            }
        }
    }

    pub(super) fn clear(&mut self, events: &mut Vec<egui::Event>) {
        self.update(events, 0);
    }

    pub(super) fn reset(&mut self) {
        self.held.clear();
    }
}

/// A held pad button in Settings repeats as the Camp's cursor word does
/// (`PadState::window_repeat_edges`): thirteen 60 Hz samples after the
/// press, then every fourth. Up, Down, L2 and R2 repeat; the host polls at
/// the display's rate, so the clock is wall time.
#[derive(Default)]
pub(super) struct NavigationRepeat {
    held: u16,
    next: Option<std::time::Instant>,
}

impl NavigationRepeat {
    const KEYS: [(u16, egui::Key); 4] = [
        (16, egui::Key::ArrowUp),
        (64, egui::Key::ArrowDown),
        (256, egui::Key::Home),
        (512, egui::Key::End),
    ];
    const DELAY: std::time::Duration = std::time::Duration::from_micros(13 * 1_000_000 / 60);
    const INTERVAL: std::time::Duration = std::time::Duration::from_micros(4 * 1_000_000 / 60);

    pub(super) fn run(
        &mut self,
        events: &mut Vec<egui::Event>,
        held: u16,
        now: std::time::Instant,
    ) {
        let held = Self::KEYS
            .iter()
            .fold(0, |word, (bit, _)| word | (held & bit));
        if held == 0 || held != self.held {
            self.held = held;
            self.next = (held != 0).then(|| now + Self::DELAY);
            return;
        }
        if self.next.is_some_and(|next| now >= next) {
            self.next = Some(now + Self::INTERVAL);
            for (bit, key) in Self::KEYS {
                if held & bit != 0 {
                    events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: true,
                        modifiers: Default::default(),
                    });
                }
            }
        }
    }
}

fn font_equal(
    first: &crate::live_message::MessageFontRequest,
    second: &crate::live_message::MessageFontRequest,
) -> bool {
    first.mode == second.mode
        && first.cut == second.cut
        && first.path == second.path
        && first.cell_scale == second.cell_scale
}

struct HostEffects<'a> {
    game: &'a mut Game,
    force_apply: bool,
    font: Option<(
        crate::live_message::MessageFontRequest,
        Arc<crate::live_message::OverlayAssets>,
    )>,
    #[cfg(test)]
    test_effect: Option<Box<dyn FnMut(HostEffectStep, &SettingsBundle) -> io::Result<()> + 'a>>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostEffectStep {
    Dialogue,
    WideDisplay,
    Font,
    Controller,
}

impl<'a> HostEffects<'a> {
    fn new(game: &'a mut Game) -> Self {
        Self {
            game,
            force_apply: false,
            font: None,
            #[cfg(test)]
            test_effect: None,
        }
    }

    fn with_effective_known(mut self, known: bool) -> Self {
        self.force_apply = !known;
        self
    }

    #[cfg(test)]
    fn test_step(
        &mut self,
        step: HostEffectStep,
        target: &SettingsBundle,
    ) -> Option<io::Result<()>> {
        self.test_effect.as_mut().map(|effect| effect(step, target))
    }

    fn set_dialogue(&mut self, target: &SettingsBundle) -> io::Result<()> {
        #[cfg(test)]
        if let Some(result) = self.test_step(HostEffectStep::Dialogue, target) {
            return result;
        }
        if let Some(runtime) = &self.game.runtime {
            runtime
                .set_dialogue_mode(target.app.dialogue_mode)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    /// A live Audio Language change: the running session records the new
    /// spoken-audio source at its next Run boundary and reads speech from it
    /// from then on. Without a session it is resolved again when the next one
    /// starts.
    fn set_voice_language(&mut self, target: &SettingsBundle) -> io::Result<()> {
        let Some(path) = self.game.source.clone() else {
            return Ok(());
        };
        let language = crate::audio_language::resolve_primary_source(&path, &target.app.audio)?;
        if let Some(runtime) = &mut self.game.runtime {
            runtime
                .set_primary_voice_source(
                    language.primary_voice_source.clone(),
                    language.plan.clone(),
                )
                .map_err(io::Error::other)?;
        }
        self.game
            .movies
            .set_primary_movie_policy(language.movie_policy);
        let cast = lycoris_formats::voice_cast::cast().rows().len();
        eprintln!(
            "settings.audio-language live: effective={} mix={} source={} ({} of {cast} speakers from it)",
            language.effective.label(),
            target.app.audio.voice_mix.setting(),
            language
                .primary_voice_source
                .as_deref()
                .map_or_else(|| "active game".into(), |path| path.display().to_string()),
            (0..cast)
                .filter(|row| language.primary_voice_source.is_some()
                    && language.plan.row_uses_other(*row))
                .count(),
        );
        self.game.settings_alternate_audio = language.alternate;
        Ok(())
    }

    fn set_wide_display(&mut self, target: &SettingsBundle) -> io::Result<()> {
        #[cfg(test)]
        if let Some(result) = self.test_step(HostEffectStep::WideDisplay, target) {
            return result;
        }
        if let Some(runtime) = &self.game.runtime {
            runtime
                .set_wide_display(target.game.aspect_ratio.wide_display())
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn set_sound_output(&mut self, target: &SettingsBundle) -> io::Result<()> {
        if let Some(runtime) = &self.game.runtime {
            runtime
                .set_sound_output(target.app.audio.output_mode.native_mode())
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn set_speaker_angles(&mut self, target: &SettingsBundle) -> io::Result<()> {
        if let Some(runtime) = &self.game.runtime {
            runtime
                .set_speaker_angles(target.app.audio.speaker_radians())
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn set_font(&mut self, target: &SettingsBundle) -> io::Result<()> {
        #[cfg(test)]
        if let Some(result) = self.test_step(HostEffectStep::Font, target) {
            return result;
        }
        // New Game Settings still draws the loaded game's text after the
        // title runtime has stopped. Only the overlay channel needs a runtime.
        let Some(path) = self.game.source.as_deref() else {
            return Ok(());
        };
        let assets = match self.font.take() {
            Some((request, assets)) if font_equal(&request, &target.app.message_font) => assets,
            _ => Arc::new(crate::live_message::OverlayAssets::load_with_font(
                path,
                &target.app.message_font,
            )?),
        };
        let channel = self
            .game
            .runtime
            .as_ref()
            .map(|runtime| runtime.overlay_channel());
        self.game.presenter.set_overlay(Some(assets), channel);
        Ok(())
    }

    fn select_controller(&mut self, target: &SettingsBundle) -> io::Result<()> {
        #[cfg(test)]
        if let Some(result) = self.test_step(HostEffectStep::Controller, target) {
            return result;
        }
        if let Some(manager) = &mut self.game.controllers {
            manager
                .select_device(target.game.selected_device.clone())
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn complete_step(
        result: io::Result<()>,
        name: &str,
        best_effort: bool,
        errors: &mut Vec<String>,
    ) -> io::Result<()> {
        if let Err(error) = result {
            if !best_effort {
                return Err(error);
            }
            errors.push(format!("{name}: {error}"));
        }
        Ok(())
    }

    fn apply_target(
        &mut self,
        target: &SettingsBundle,
        force: bool,
        best_effort: bool,
    ) -> io::Result<()> {
        let mut errors = Vec::new();
        let resolution_changed = self.game.playback_settings.resolution != target.app.resolution;
        let redraw_picture = force
            || resolution_changed
            || self.game.playback_settings.texture_filter != target.app.texture_filter
            || self.game.playback_settings.texture_filtering != target.app.texture_filtering
            || self.game.playback_settings.depth_of_field != target.app.depth_of_field
            || self.game.playback_settings.black_bars != target.app.black_bars
            || self.game.settings.aspect_ratio != target.game.aspect_ratio
            || !font_equal(
                &self.game.playback_settings.message_font,
                &target.app.message_font,
            );
        Self::complete_step(
            self.game
                .media
                .client()
                .set_live_settings(&target.app.audio),
            "audio output",
            best_effort,
            &mut errors,
        )?;
        if self.game.playback_settings.audio.device != target.app.audio.device {
            Self::complete_step(
                self.game
                    .media
                    .client()
                    .switch_device(target.app.audio.device.as_deref()),
                "audio output device",
                best_effort,
                &mut errors,
            )?;
        }
        if force || self.game.playback_settings.audio.output_mode != target.app.audio.output_mode {
            Self::complete_step(
                self.set_sound_output(target),
                "native sound output",
                best_effort,
                &mut errors,
            )?;
        }
        if force
            || self.game.playback_settings.audio.speaker_angles != target.app.audio.speaker_angles
        {
            Self::complete_step(
                self.set_speaker_angles(target),
                "speaker settings",
                best_effort,
                &mut errors,
            )?;
        }
        if self.game.playback_settings.audio.primary_language != target.app.audio.primary_language
            || self.game.playback_settings.audio.voice_mix != target.app.audio.voice_mix
            || self.game.playback_settings.audio.voice_custom_japanese
                != target.app.audio.voice_custom_japanese
            || self.game.playback_settings.audio.alternate_voice_source
                != target.app.audio.alternate_voice_source
        {
            Self::complete_step(
                self.set_voice_language(target),
                "audio language",
                best_effort,
                &mut errors,
            )?;
        }
        if force || self.game.playback_settings.dialogue_mode != target.app.dialogue_mode {
            Self::complete_step(
                self.set_dialogue(target),
                "native dialogue",
                best_effort,
                &mut errors,
            )?;
        }
        if force || self.game.settings.aspect_ratio != target.game.aspect_ratio {
            Self::complete_step(
                self.set_wide_display(target),
                "native display",
                best_effort,
                &mut errors,
            )?;
        }
        if force
            || !font_equal(
                &self.game.playback_settings.message_font,
                &target.app.message_font,
            )
        {
            Self::complete_step(
                self.set_font(target),
                "message font",
                best_effort,
                &mut errors,
            )?;
        }
        // Fit to window sizes the picture from the window every frame.
        if (force || resolution_changed) && !crate::geometry_view::fit_window() {
            crate::geometry_view::set_picture_target(
                target.app.resolution.size(),
                crate::geometry_view::CaptureTarget::picture().sample_count,
            );
        }
        self.game
            .presenter
            .set_texture_filter(target.app.texture_filter);
        self.game
            .presenter
            .set_texture_filtering(target.app.texture_filtering);
        if let Some(runtime) = &self.game.runtime {
            runtime.set_texture_filtering(target.app.texture_filtering);
        }
        self.game.presenter.depth_of_field_enabled = target.app.depth_of_field.enabled();
        self.game.presenter.black_bars = target.app.black_bars;
        crate::save_load_draw::set_location_names(target.app.save_place_names.location());
        crate::data_feed::configure(target.app.data_feed);
        self.game.presenter.keep_events_framed = target.game.keep_events_framed;
        // Only the fallback for host UI with no picture: a shown picture keeps
        // the aspect its packet was drawn for, and the engine's switch above
        // reaches the next packet at its next Run.
        self.game.presenter.display = target.game.aspect_ratio.display_mode();
        // Fit to window changes only the picture's canvas; the engine bit
        // above is 16:9 for it.
        crate::geometry_view::set_fit_window(target.game.aspect_ratio.fit_window());
        if force || self.game.settings.selected_device != target.game.selected_device {
            Self::complete_step(
                self.select_controller(target),
                "controller selection",
                best_effort,
                &mut errors,
            )?;
            self.game.input_release_gate.block();
            self.game.controller_applications.clear();
        }
        if force || self.game.settings.binding_revision != target.game.binding_revision {
            self.game.input_release_gate.block();
        }
        self.game.settings = target.game.clone();
        self.game.playback_settings = target.app.clone();
        if let Some(window) = &self.game.window {
            apply_window_mode(&window.window, &target.game);
        }
        self.game.ui_redraw_pending = true;
        if redraw_picture && let Some(runtime) = &self.game.runtime {
            self.game.settings_refresh_picture =
                Some((runtime.epoch(), runtime.game_status().tick.0));
            let result = runtime
                .refresh_picture()
                .map_err(io::Error::other)
                .map(|reply| {
                    self.game.settings_picture_refresh = Some(reply);
                });
            Self::complete_step(result, "paused picture", best_effort, &mut errors)?;
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other(errors.join("; ")))
        }
    }
}
impl SettingsEffects for HostEffects<'_> {
    fn preflight(&mut self, previous: &SettingsBundle, target: &SettingsBundle) -> io::Result<()> {
        if !font_equal(&previous.app.message_font, &target.app.message_font) {
            let active_replacement =
                target.app.message_font.mode == lycoris_render::font_glyphs::MessageFont::TektonPro;
            let changed_path = target.app.message_font.path != previous.app.message_font.path;
            if let Some(path) = &target.app.message_font.path
                && (active_replacement || changed_path)
            {
                // The explicit file must be readable; the renderer's ordinary
                // missing-font fallback must not turn an edit into a no-op.
                let bytes = std::fs::read(path)?;
                lycoris_render::font_glyphs::GlyphFont::from_bytes(
                    bytes,
                    path,
                    target.app.message_font.cut,
                )?;
            }
            if let Some(path) = &self.game.source {
                let assets = crate::live_message::OverlayAssets::load_with_font(
                    path,
                    &target.app.message_font,
                )?;
                if assets.message_font != target.app.message_font.mode {
                    return Err(io::Error::other(assets.message_font_status));
                }
                self.font = Some((target.app.message_font.clone(), Arc::new(assets)));
            }
        }
        Ok(())
    }

    fn apply(&mut self, target: &SettingsBundle) -> io::Result<()> {
        self.apply_target(target, self.force_apply, false)
    }
    fn rollback(&mut self, previous: &SettingsBundle) -> io::Result<()> {
        self.font = None;
        // A failed backend operation may already have mutated actual state
        // before the cached GameSettings/AppSettings were assigned. Restore
        // every effect, and keep restoring independent effects after errors.
        self.apply_target(previous, true, true)
    }
}

impl Game {
    pub(super) fn activate_pending_settings(
        &mut self,
    ) -> Result<(), crate::settings_service::SettingsError> {
        let Some(mut service) = self.settings_service.take() else {
            return Ok(());
        };
        let known = service.effective_is_known;
        let result = service
            .promote_pending_with_effects(&mut HostEffects::new(self).with_effective_known(known));
        self.settings_service = Some(service);
        result
    }

    fn settings_world_tick(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(0, |runtime| runtime.game_status().tick.0)
    }

    pub(super) fn native_battle_camera_available(&self) -> bool {
        // The title's initial setting runs the same top menu window; its
        // Battle Camera row is never gated.
        self.settings_session
            .as_ref()
            .is_some_and(|session| session.caller() == SettingsCaller::NewGame)
            || self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.game_status().native_battle_camera_mode.is_some())
    }

    pub(super) fn open_settings(&mut self, caller: SettingsCaller) {
        if self.settings_session.is_some() || self.state_io.busy_for_settings() {
            return;
        }
        self.refresh_settings_output_status();
        self.stop_motor_output(false);
        let new_game = caller == SettingsCaller::NewGame;
        // New Game edits the title's live config like Battle Camera below;
        // the zeroed boot config leaves byte0 bit0 (vibration) clear.
        let native_vibration = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.game_status().native_vibration)
            .or(new_game.then_some(false));
        let vibration_available = self.native_vibration_available() || new_game;
        // New Game edits the title's live config: a kept one after a
        // reset, otherwise the zeroed boot config.
        let native_battle_camera_mode = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.game_status().native_battle_camera_mode)
            .or(new_game.then_some(0));
        let battle_camera_available = native_battle_camera_mode.is_some();
        if let Some(service) = &mut self.settings_service {
            service.set_capability(SettingId::BattleCamera, if battle_camera_available {
                crate::settings_service::SettingCapability::live()
            } else {
                crate::settings_service::SettingCapability::unsupported("Battle Camera is available while a game with native configuration is active.")
            });
            service.set_capability(SettingId::Vibration, if vibration_available {
                crate::settings_service::SettingCapability::live()
            } else {
                crate::settings_service::SettingCapability::unsupported(
                    "Vibration is set from Camp → Config or New Game setup, as in the original.")
            });
        }
        let Some(service) = &self.settings_service else {
            return;
        };
        let mut session = service.begin_session(caller);
        if let Some(mode) = native_battle_camera_mode {
            session.bind_native_battle_camera(mode);
            if !new_game && let Some(runtime) = &self.runtime {
                session.bind_native_battle_camera_epoch(runtime.epoch());
            }
        }
        if let Some(enabled) = native_vibration {
            session.bind_native_vibration(enabled);
        }
        if !service.status.is_empty() && service.status.contains("failed") {
            session.error = service.status.clone();
        }
        self.settings_session = Some(session);
        self.settings_audio_paused = false;
        self.settings_return_verified = false;
        // Transfer before modal Pause can pause the kept title audio.
        let title_audio = (caller == SettingsCaller::NewGame)
            .then(|| self.retained_title_audio.take())
            .flatten()
            .map(|(audio, _)| audio);
        // The sound driver's sources continue even while settings assets are loading.
        // Keep queued title sounds supplied across this host preparation gap.
        let _title_preparation = title_audio
            .as_ref()
            .and_then(audio_lane::AudioLane::control_handle)
            .map(|audio| audio.host_work());
        // Freeze the caller before asset/device preparation, which can take
        // longer than one Run. The first visible menu frame is already modal.
        self.pause_if_needed();
        let caller_music = if caller == SettingsCaller::Camp {
            match self
                .runtime
                .as_ref()
                .map(|runtime| runtime.settings_music_hold())
                .transpose()
            {
                Ok(hold) => hold.flatten(),
                Err(error) => {
                    self.settings_session.as_mut().unwrap().error = format!("Camp music: {error}");
                    None
                }
            }
        } else {
            None
        };
        if let Err(error) = self.native_settings.set_source(self.source.as_deref()) {
            self.settings_session.as_mut().unwrap().error =
                format!("Could not load the original settings artwork: {error}");
        }
        self.settings_audio_devices =
            lycoris_audio::device::output_device_names().unwrap_or_default();
        self.settings_font_cuts = lycoris_render::font_glyphs::available_cuts()
            .into_iter()
            .map(|(cut, _)| cut)
            .collect();
        if caller == SettingsCaller::Camp {
            self.native_settings.open_from_camp();
        } else {
            self.native_settings.open();
        }
        self.controls_editor = ControlsEditor::new();
        self.controls_editor.observe_keys(&self.held_keys);
        self.settings_tick = 0;
        self.settings_close_intent = CloseIntent::End;
        self.editor_events.clear();
        self.editor_keyboard.clear(&mut self.editor_events);
        self.editor_held.clear(&mut self.editor_events);
        self.editor_repeat = Default::default();
        self.settings_scripted_held.clear(&mut self.editor_events);
        self.input_release_gate.enter_settings();
        self.keyboard = 0;
        self.pad = Ps2PadState::default();
        self.pad_delivery = PadDelivery::default();
        self.ui_redraw_pending = true;
        if !self.settings_captures.is_empty()
            && let Some(window) = &mut self.window
            && let Err(error) = window
                .surface
                .begin_modal_verification_captures(&self.settings_captures)
        {
            self.settings_session.as_mut().unwrap().error = error;
        }
        self.pause_if_needed();
        if let Some(path) = self
            .settings_session
            .as_ref()
            .and_then(|session| session.draft.app.audio.alternate_voice_source.clone())
        {
            self.begin_audio_source_validation(path, None);
        } else {
            self.settings_alternate_audio = None;
            self.settings_audio_status = None;
        }
        if let Some(source) = self.source.as_deref() {
            self.settings_audio = if let Some(audio) = title_audio {
                match crate::settings_audio::SettingsAudio::from_title_audio(audio, source) {
                    Ok(audio) => Some(audio),
                    Err(error) => {
                        self.settings_session.as_mut().unwrap().error =
                            format!("Title audio: {error}");
                        None
                    }
                }
            } else {
                Some(crate::settings_audio::SettingsAudio::open(
                    source,
                    &audio_lane::AudioOptions::from_settings(&self.playback_settings.audio),
                    self.media.client(),
                    caller == SettingsCaller::NewGame,
                ))
            };
            if let Some(audio) = &mut self.settings_audio {
                audio.retain_caller_music(caller_music);
            }
            // Camp's own confirmation stays on the caller lane through
            // its outgoing fade and the music hold. Opening this child must
            // not replay it; this lane owns subsequent settings input cues.
        }
        // The fade setter has already produced its creation-frame sample.
        // Advance the child's next UI/audio tick on the following 60 Hz boundary.
        self.settings_audio_next_tick = Instant::now() + Duration::from_nanos(16_666_667);
        eprintln!(
            "settings.open caller={caller:?} world_tick={} aspect={:?} fullscreen={}",
            self.settings_world_tick(),
            self.settings.aspect_ratio,
            self.settings.fullscreen
        );
        if self.settings_open_in_movie {
            eprintln!(
                "verification.settings-movie stage=open picture={:?} {}",
                self.movies.picture_stamp(),
                self.movies.diagnostic_line()
            );
        }
    }

    /// A hot-plug switch. Inside Settings it is the Controller row's own
    /// choice, saved with the menu; outside, it is saved at once.
    pub(super) fn follow_controller(&mut self, device: &ControllerDeviceView) {
        if let Some(session) = &mut self.settings_session {
            if self
                .controls_editor
                .select_device(&mut session.draft.game, Some(device))
            {
                self.handle_settings_action(NativeSettingsAction::Edited(
                    SettingId::ControllerDevice,
                ));
            }
        } else if let Some(service) = &mut self.settings_service {
            match service.follow_connected_controller(device) {
                Ok(true) => self.settings = service.effective().game.clone(),
                Ok(false) => return,
                Err(error) => {
                    eprintln!("controller.follow_failed: {error}");
                    return;
                }
            }
        } else if !self.settings.follow_connected_controller(device) {
            return;
        }
        eprintln!("controller.follow: {}", device.id);
        self.keyboard = 0;
        self.input_release_gate.block();
        self.controller_applications.clear();
        self.controls_editor.require_release();
    }
    /// Speaker Settings: the BGM fades to silence over half a second while
    /// the room is up, and back in after; it keeps playing underneath.
    fn step_settings_music_duck(&mut self) {
        let target = if self.native_settings.room_shown() {
            0.0
        } else {
            1.0
        };
        self.set_settings_music_duck(if self.settings_music_duck < target {
            (self.settings_music_duck + MUSIC_DUCK_STEP).min(target)
        } else {
            (self.settings_music_duck - MUSIC_DUCK_STEP).max(target)
        });
    }
    pub(super) fn set_settings_music_duck(&mut self, scale: f32) {
        if scale == self.settings_music_duck {
            return;
        }
        self.settings_music_duck = scale;
        if let Err(error) = self.media.client().set_music_duck(scale) {
            eprintln!("settings.audio stage=music-duck error={error}");
        }
    }
    pub(super) fn handle_settings_action(&mut self, action: NativeSettingsAction) {
        use NativeSettingsAction as A;
        if self.settings_session.is_none() {
            return;
        }
        if let A::Sound(sound) = action {
            if let Some(audio) = &mut self.settings_audio {
                audio.queue(sound);
            }
            return;
        }
        if let A::RoomVoice(relative) = action {
            // Flau speaks from her place round the listener, panned between
            // the speaker angles being set, at full level whatever the distance.
            let speakers = self
                .settings_session
                .as_ref()
                .map(|session| session.draft.app.audio.speaker_radians());
            if let (Some(audio), Some(speakers)) = (&mut self.settings_audio, speakers) {
                match lycoris_engine::world::spatial_audio::stereo_volume(
                    0, relative, 0.0, 1.0e6, speakers,
                ) {
                    Ok(volume) => audio.queue_voice(volume),
                    Err(error) => eprintln!("settings.audio stage=flau-voice error={error}"),
                }
            }
            return;
        }
        if self.settings_finishing.is_some() || self.settings_completion.is_some() {
            return;
        }
        if matches!(action, A::Close(CloseIntent::Back))
            && self.settings_audio_validation.take().is_some()
        {
            // Dropping this receiver cancels the pending edit. A slow source
            // read may finish in the background, but can no longer alter the
            // draft or hold the user inside the menu.
            if let Some(session) = &mut self.settings_session {
                session.set_blocking_operation(None);
                session.error = "ISO check cancelled.".into();
            }
            self.settings_audio_status = None;
            self.ui_redraw_pending = true;
            return;
        }
        if let A::Pick(picker) = action {
            self.open_settings_picker(picker);
            return;
        }
        if matches!(action, A::RefreshAudioOutputs) {
            match lycoris_audio::device::output_device_names() {
                Ok(devices) => self.settings_audio_devices = devices,
                Err(error) => self.settings_session.as_mut().unwrap().error = error.to_string(),
            }
            return;
        }
        if matches!(action, A::OpenModsFolder) {
            if let Err(error) = crate::mods_page::open_folder() {
                eprintln!("settings.mods stage=open-folder error={error}");
                if let Some(session) = self.settings_session.as_mut() {
                    session.error = self
                        .native_settings
                        .error_message("The mods folder could not be opened: {error}", error);
                }
            }
            self.ui_redraw_pending = true;
            return;
        }
        if matches!(action, A::RestartForMods) {
            // The switches are written first: a failed write keeps Settings
            // open on the prompt. Then Settings closes as for Change Game
            // and, once it has, the current game loads again from the
            // beginning (`Game::follow_change_game`), its mods resolved anew.
            if let Err(error) = crate::mods_page::apply_pending() {
                eprintln!("settings.mods stage=apply error={error}");
                if let Some(session) = self.settings_session.as_mut() {
                    session.error = self
                        .native_settings
                        .error_message("The mod changes could not be saved: {error}", error);
                }
                self.ui_redraw_pending = true;
                return;
            }
            self.handle_settings_action(A::Close(CloseIntent::Back));
            self.restart_game_requested = self.settings_session.is_none()
                || self.settings_finishing.is_some()
                || self.settings_completion.is_some();
            return;
        }
        if matches!(action, A::BlockInputUntilRelease) {
            self.input_release_gate.block();
            return;
        }
        if let A::ApplyUpscaled(change) = action {
            self.apply_upscaled(change);
            return;
        }
        if matches!(action, A::ChangeGame) {
            // Settings closes keeping its edits; Back, because from New Game
            // End would start a new game. Once it has finished closing the
            // game unloads for the startup screen's list
            // (`Game::follow_change_game`). A blocked close changes nothing.
            self.handle_settings_action(A::Close(CloseIntent::Back));
            self.change_game_requested = self.settings_session.is_none()
                || self.settings_finishing.is_some()
                || self.settings_completion.is_some();
            return;
        }
        let Some(mut service) = self.settings_service.take() else {
            return;
        };
        let Some(mut session) = self.settings_session.take() else {
            self.settings_service = Some(service);
            return;
        };
        let known = service.effective_is_known;
        let mut close = None;
        let operation = match action {
            A::Edited(id) => {
                if id == SettingId::AlternateAudioSource
                    && session.draft.app.audio.alternate_voice_source.is_none()
                {
                    self.settings_alternate_audio = None;
                    self.settings_audio_status = None;
                }
                session.mark_edited(id);
                // Confirm applies at once, as the option windows do;
                // fullscreen has no keep-or-revert countdown.
                let result = service.preview(
                    &mut session,
                    &mut HostEffects::new(self).with_effective_known(known),
                );
                eprintln!(
                    "settings.preview id={} world_tick={} aspect={:?} fullscreen={} result={}",
                    id.stable_id(),
                    self.settings_world_tick(),
                    self.settings.aspect_ratio,
                    self.settings.fullscreen,
                    if result.is_ok() { "ok" } else { "error" }
                );
                self.log_settings_effects();
                result
            }
            A::KeepDisplay => {
                session.confirm_display();
                Ok(())
            }
            A::RevertDisplay => service.revert_display(
                &mut session,
                &mut HostEffects::new(self).with_effective_known(known),
            ),
            A::ResetAll => {
                session.reset_all();
                self.controls_editor
                    .restore_controls_defaults(&mut session.draft.game, &self.devices);
                service.preview(
                    &mut session,
                    &mut HostEffects::new(self).with_effective_known(known),
                )
            }
            A::Close(intent) => {
                if self.controls_editor.capturing()
                    || self.controls_editor.pending_conflict().is_some()
                    || (intent == CloseIntent::End && self.controls_editor.waiting_for_release())
                    || self.settings_audio_validation.is_some()
                    || self.settings_picture_refresh.is_some()
                    || self.settings_picker.is_some()
                    || self.settings_completion.is_some()
                {
                    session.error =
                        "Finish or cancel the current input or file selection first.".into();
                } else {
                    self.settings_close_intent = intent;
                    close = Some(session.request_close(intent));
                }
                Ok(())
            }
            A::ChooseClose(choice) => {
                close = Some(session.choose_close(choice));
                Ok(())
            }
            _ => Ok(()),
        };
        let mut completed = None;
        if operation.is_ok()
            && let Some(request) = close
        {
            match request {
                CloseRequest::Save(outcome) => {
                    if service
                        .save(
                            &mut session,
                            &mut HostEffects::new(self).with_effective_known(known),
                        )
                        .is_ok()
                    {
                        completed = Some(outcome);
                    }
                }
                CloseRequest::Discard(outcome) => {
                    if service
                        .discard(
                            &mut session,
                            &mut HostEffects::new(self).with_effective_known(known),
                        )
                        .is_ok()
                    {
                        completed = Some(outcome);
                    }
                }
                CloseRequest::Finish(outcome) => {
                    if service.effective_is_known && service.persisted_is_known {
                        completed = Some(outcome);
                    } else if self.settings_close_intent == CloseIntent::Back {
                        let result = service.discard(
                            &mut session,
                            &mut HostEffects::new(self).with_effective_known(known),
                        );
                        if result.is_ok()
                            && service.effective_is_known
                            && service.persisted_is_known
                        {
                            completed = Some(outcome);
                        } else if result.is_ok() {
                            session.error = "Settings recovery is incomplete. Back retries restoring the opening effects and saved preferences.".into();
                        }
                    } else {
                        session.error = "Settings recovery is incomplete. Use Back to restore the opening effects and retry recovery before leaving.".into();
                    }
                }
                CloseRequest::Blocked(reason) => session.error = reason,
                CloseRequest::Stay => {}
            }
        }
        self.settings_service = Some(service);
        self.settings_session = Some(session);
        if let Some(outcome) = completed {
            self.finish_settings(outcome);
        }
        self.ui_redraw_pending = true;
    }

    fn finish_settings(&mut self, outcome: SettingsOutcome) {
        self.set_settings_music_duck(1.0);
        if self.settings_finishing.is_none() && !self.native_settings.close_ready() {
            if let Some(audio) = &mut self.settings_audio {
                audio.close();
            }
            self.native_settings.begin_close();
            self.settings_finishing = Some(outcome);
            if let Some(session) = &mut self.settings_session {
                session.set_blocking_operation(Some("Finishing settings…".into()));
            }
            return;
        }
        if let Some((epoch, request)) = self.camp_settings_request {
            if self.settings_completion.is_some() {
                return;
            }
            let result = self
                .runtime
                .as_ref()
                .filter(|runtime| runtime.epoch() == epoch)
                .ok_or_else(|| "The camp settings caller is no longer available.".to_owned())
                .and_then(|runtime| {
                    runtime.complete_settings_with_native_options(
                        request,
                        match self.settings_close_intent {
                            CloseIntent::End => {
                                lycoris_engine::world::game_mode::CampSettingsOutcome::End
                            }
                            CloseIntent::Back => {
                                lycoris_engine::world::game_mode::CampSettingsOutcome::Back
                            }
                        },
                        // Like Battle Camera: Save then Back keeps the saved
                        // value, and a discarded edit leaves draft == opened.
                        self.settings_session
                            .as_ref()
                            .filter(|s| s.native_vibration_changed())
                            .map(|session| {
                                lycoris_engine::world::game_mode::NativeVibrationOption {
                                    enabled: session.draft.game.vibration,
                                    // The host already played the decide buzz
                                    // when the row turned On (VibrationPreview).
                                    confirmation: false,
                                }
                            }),
                        // Save has already refreshed the host draft baseline. Compare
                        // with the opening value, including Back -> Save.
                        self.settings_session
                            .as_ref()
                            .filter(|session| session.native_battle_camera_changed())
                            .map(|session| session.draft.game.battle_camera_homing),
                    )
                });
            match result {
                Ok(reply) => self.settings_completion = Some((outcome, reply)),
                Err(error) => {
                    self.native_settings.cancel_close();
                    if let Some(session) = &mut self.settings_session {
                        session.error = error;
                    }
                }
            }
            return;
        }
        if let Some(homing) = self
            .settings_session
            .as_ref()
            .filter(|session| session.caller() != SettingsCaller::NewGame)
            .filter(|session| session.native_battle_camera_changed())
            .map(|session| session.draft.game.battle_camera_homing)
        {
            // A session opened outside Camp (the verification entry) has no
            // Camp request. Queue the same config write as a replayable
            // Sync input and wait until it is accepted in the current epoch.
            if self.settings_completion.is_some() {
                return;
            }
            let epoch = self
                .settings_session
                .as_ref()
                .and_then(|session| session.native_battle_camera_epoch());
            let result = self
                .runtime
                .as_ref()
                .zip(epoch)
                .filter(|(runtime, epoch)| runtime.epoch() == *epoch)
                .ok_or_else(|| "The settings game is no longer available.".to_owned())
                .and_then(|(runtime, epoch)| {
                    runtime
                        .set_battle_camera_homing(epoch, homing)
                        .map_err(|error| error.to_string())
                });
            match result {
                Ok(reply) => self.settings_completion = Some((outcome, reply)),
                Err(error) => {
                    self.native_settings.cancel_close();
                    if let Some(session) = &mut self.settings_session {
                        session.error = error;
                    }
                }
            }
            return;
        }
        if let Some(window) = &mut self.window
            && let Err(error) = window.surface.end_modal_verification_captures()
        {
            self.native_settings.cancel_close();
            if let Some(session) = &mut self.settings_session {
                session.error = error;
            }
            return;
        }
        let Some(session) = self.settings_session.take() else {
            return;
        };
        eprintln!(
            "settings.close caller={:?} intent={:?} outcome={outcome:?} world_tick={} aspect={:?} fullscreen={}",
            session.caller(),
            self.settings_close_intent,
            self.settings_world_tick(),
            self.settings.aspect_ratio,
            self.settings.fullscreen
        );
        self.log_settings_effects();
        if self.settings_open_in_movie {
            eprintln!(
                "verification.settings-movie stage=close picture={:?} {}",
                self.movies.picture_stamp(),
                self.movies.diagnostic_line()
            );
        }
        self.settings_picker = None;
        self.keyboard = 0;
        self.editor_events.clear();
        self.editor_keyboard.clear(&mut self.editor_events);
        self.editor_held.clear(&mut self.editor_events);
        self.settings_scripted_held.clear(&mut self.editor_events);
        self.input_release_gate.block();
        self.pad = Ps2PadState::default();
        self.pad_delivery = PadDelivery::default();
        match outcome {
            SettingsOutcome::StartNewGame => {
                self.endpoint = None;
                self.new_game_battle_camera_homing = Some(session.draft.game.battle_camera_homing);
                self.new_game_vibration = Some(session.draft.game.vibration);
                self.enter_field(lycoris_engine::game_state::SeedSource::NewGame);
            }
            SettingsOutcome::ReturnToTitle => {
                self.endpoint = None;
                self.title_resume_flags = self.title_flags_before_cleanup.take();
                self.boot = BootController::return_from_load_menu();
                self.logo_visible = false;
                self.fade = None;
                self.black = 1.0;
                self.deferred_boot_picture.clear();
                self.next_tick = Instant::now();
            }
            SettingsOutcome::ReturnToCaller => {
                // The Camp music hold's tail still has to play once the caller
                // resumes; pictures lead it instead of freezing.
                if session.caller() == SettingsCaller::Camp
                    && let Some(runtime) = &self.runtime
                {
                    runtime.grant_picture_lead();
                }
            }
        }
        self.pause_if_needed();
        self.settings_return_probe = Some(Instant::now() + Duration::from_millis(250));
    }

    /// Settings already pauses the world, so a system suspension won't
    /// produce a second world-pause edge to stop the menu and caller music.
    pub(super) fn sync_settings_audio_pause(&mut self, now: Instant) -> bool {
        let pause_menu = self.suspended
            || (self.state_io.paused()
                && self.settings_finishing.is_none()
                && self.settings_completion.is_none());
        if self.settings_session.is_some() && self.settings_audio_paused != pause_menu {
            if let Some(audio) = &self.settings_audio
                && let Err(error) = audio.set_paused(pause_menu)
                && let Some(session) = &mut self.settings_session
            {
                session.error = format!("Settings audio: {error}");
            }
            self.settings_audio_paused = pause_menu;
            self.settings_audio_next_tick = now + Duration::from_nanos(16_666_667);
        }
        pause_menu
    }

    pub(super) fn poll_settings(&mut self) {
        let now = Instant::now();
        let refreshed =
            self.settings_picture_refresh
                .as_ref()
                .and_then(|reply| match reply.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err("Picture refresh worker stopped".into()))
                    }
                });
        if let Some(result) = refreshed {
            self.settings_picture_refresh = None;
            self.ui_redraw_pending = true;
            if let Err(error) = result {
                if let Some(session) = &mut self.settings_session {
                    session.error = format!("Could not redraw the paused game: {error}");
                } else {
                    self.error = Some(error);
                }
            }
        }
        if self.settings_return_probe.is_some_and(|due| now >= due) {
            self.settings_return_probe = None;
            eprintln!(
                "settings.return world_tick={} paused={} debug_paused={} field={} phase={:?}",
                self.settings_world_tick(),
                self.paused,
                self.state_io.paused(),
                self.field_mode,
                self.runtime
                    .as_ref()
                    .map(|runtime| runtime.game_status().phase)
            );
            self.settings_return_verified = true;
            if self.settings_open_in_movie {
                eprintln!(
                    "verification.settings-movie stage=return picture={:?} {}",
                    self.movies.picture_stamp(),
                    self.movies.diagnostic_line()
                );
            }
        }
        // The game beneath Settings is already paused. F6 and state dialogs
        // pause the menu itself, but a checked load needs its exit fade.
        let pause_menu = self.sync_settings_audio_pause(now);
        if self.settings_session.is_some() && !pause_menu {
            self.refresh_settings_output_status();
            // A stall longer than a few ticks (switching the text font
            // rebuilds every glyph) is dropped, not caught up. The audio
            // service renders a tick only once it is published, so it stalled
            // with Settings; publishing the missed ticks in a burst would put
            // the service that far behind every later sound for good. Short
            // hitches, a 30 fps frame included, still catch up.
            let tick = Duration::from_nanos(16_666_667);
            if now > self.settings_audio_next_tick + tick * SETTINGS_CATCH_UP_TICKS {
                self.settings_audio_next_tick = now;
            }
            for _ in 0..SETTINGS_CATCH_UP_TICKS {
                if now < self.settings_audio_next_tick {
                    break;
                }
                self.native_settings.advance_ui(1.0);
                self.step_settings_music_duck();
                if let Some(audio) = &mut self.settings_audio {
                    if let Err(error) = audio.tick() {
                        if let Some(session) = &mut self.settings_session {
                            session.error = format!("Settings audio: {error}");
                        }
                        audio.finish();
                    }
                }
                self.settings_audio_next_tick += tick;
            }
        }
        if self.settings_finishing.is_some()
            && self.native_settings.close_ready()
            && self
                .settings_audio
                .as_ref()
                .is_none_or(|audio| audio.is_drained())
        {
            if let Some(mut audio) = self.settings_audio.take() {
                audio.finish();
            }
            if let Some(session) = &mut self.settings_session {
                session.set_blocking_operation(None);
            }
            let outcome = self.settings_finishing.take().unwrap();
            self.finish_settings(outcome);
        }
        let completion =
            self.settings_completion
                .as_ref()
                .and_then(|(_, reply)| match reply.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err("The settings completion channel closed.".into()))
                    }
                });
        if let Some(result) = completion {
            let (outcome, _) = self.settings_completion.take().unwrap();
            match result {
                Ok(()) => {
                    if let Some(session) = &mut self.settings_session {
                        session.acknowledge_native_battle_camera();
                    }
                    self.completed_camp_settings = self
                        .camp_settings_request
                        .take()
                        .map(|(epoch, request)| (epoch, request));
                    self.finish_settings(outcome);
                }
                Err(error) => {
                    self.native_settings.cancel_close();
                    if let Some(session) = &mut self.settings_session {
                        session.error = error;
                    }
                }
            }
        }
        if self.settings_session.is_none()
            && let Some((epoch, request)) = self.runtime.as_ref().and_then(|runtime| {
                runtime
                    .settings_request()
                    .map(|request| (runtime.epoch(), request))
            })
            && self.completed_camp_settings != Some((epoch, request))
        {
            self.camp_settings_request = Some((epoch, request));
            self.open_settings(SettingsCaller::Camp);
        }
        if self.settings_open_verification
            && self.settings_session.is_none()
            && !self.state_io.busy_for_settings()
            && (!self.settings_open_in_movie
                || (self.movies.script_picture_pending_or_owned()
                    && self.movies.picture_stamp().is_some()))
            && (self.source.is_none()
                || (self.field_mode && self.presenter.uploaded_tick().is_some_and(|tick| tick > 0))
                || (!self.smoke_field
                    && self.boot.state() == BootState::TitleScript
                    && self.presenter.uploaded_tick().is_some_and(|tick| tick > 0)))
        {
            self.settings_open_verification = false;
            self.open_settings(if self.source.is_none() {
                SettingsCaller::Startup
            } else {
                SettingsCaller::Application
            });
        }
        self.poll_settings_picker();
        self.poll_audio_source_validation();
        if let Some(session) = &mut self.settings_session {
            self.controls_editor.observe_keys(&self.held_keys);
            let before = session.draft.game.binding_revision;
            let changed = self
                .controls_editor
                .poll_capture(&mut session.draft.game, &self.devices);
            if changed || before != session.draft.game.binding_revision {
                self.handle_settings_action(NativeSettingsAction::Edited(
                    SettingId::ControlBindings,
                ));
            }
        }
        if self.settings_service.is_some() && self.settings_session.is_some() {
            let mut service = self.settings_service.take().unwrap();
            let mut session = self.settings_session.take().unwrap();
            let known = service.effective_is_known;
            let _ = service.expire_display(
                &mut session,
                Instant::now(),
                &mut HostEffects::new(self).with_effective_known(known),
            );
            self.settings_service = Some(service);
            self.settings_session = Some(session);
        }
    }

    pub(super) fn persist_startup_preferences(&mut self) {
        let Some(mut service) = self.settings_service.take() else {
            return;
        };
        let mut session = service.begin_session(SettingsCaller::Startup);
        session.draft.game.remember_boot_source = self.settings.remember_boot_source;
        session.draft.game.boot_source = if self.settings.remember_boot_source {
            self.settings.boot_source.clone()
        } else {
            None
        };
        session
            .draft
            .game
            .recent_sources
            .clone_from(&self.settings.recent_sources);
        session.mark_edited(SettingId::RememberGameSource);
        session.mark_edited(SettingId::BootSource);
        session.mark_edited(SettingId::RecentSources);
        let known = service.effective_is_known;
        let result = service.save(
            &mut session,
            &mut HostEffects::new(self).with_effective_known(known),
        );
        if let Err(error) = result {
            self.controller_error = Some(format!("Could not remember the startup choice: {error}"));
        }
        self.settings_service = Some(service);
    }

    /// Turn Upscaled Textures off and save it, as when the player stops
    /// the preparation the setting started.
    pub(super) fn persist_upscaled_off(&mut self) {
        let Some(mut service) = self.settings_service.take() else {
            return;
        };
        let mut session = service.begin_session(SettingsCaller::Application);
        session.draft.app.upscaled_textures = config::UpscaledTextures::Off;
        session.mark_edited(SettingId::UpscaledTextures);
        let known = service.effective_is_known;
        let result = service.save(
            &mut session,
            &mut HostEffects::new(self).with_effective_known(known),
        );
        if let Err(error) = result {
            eprintln!("upscaled textures: the setting could not be turned off: {error}");
        }
        self.settings_service = Some(service);
        self.upscale_seen = self.playback_settings.upscaled_textures;
    }

    /// Carry out an Upscaled Textures change. One that restarts the loaded
    /// game closes Settings, and the game loads again once it has closed
    /// (`Game::follow_upscaled_textures`).
    fn apply_upscaled(&mut self, change: crate::settings_screens::UpscaledChange) {
        use crate::{
            native_settings::NativeSettingsAction as A, settings_screens::UpscaledChange as C,
        };
        self.ui_redraw_pending = true;
        self.upscale_disk = None;
        let cache = self
            .source
            .as_deref()
            .and_then(|path| crate::upscaled::cache_dir(path).ok());
        let restarts = change.restarts(self.source.is_some());
        let refuse = |game: &mut Self, message: String| {
            eprintln!("settings.upscaled change={change:?} error={message}");
            if let Some(session) = game.settings_session.as_mut() {
                session.error = message;
            }
        };
        let fresh = change == C::Rebuild;
        // A bake with no room for it is refused here, where it can be said.
        if restarts
            && matches!(change, C::On | C::Rebuild)
            && let Some(cache) = &cache
            && (fresh || !crate::upscaled::is_complete(cache))
        {
            let room = crate::upscaled::room(cache, fresh);
            if let (false, Some(free)) = (room.enough(), room.free) {
                let gigabytes = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                refuse(
                    self,
                    format!(
                        "Not enough free disk space: about {:.1} GB is needed and {:.1} GB is free.",
                        gigabytes(room.needed),
                        gigabytes(free)
                    ),
                );
                return;
            }
        }
        // A game drawing from the cache unloads before it is deleted
        // (`Game::attach_now`).
        if change == C::Remove
            && let Some(cache) = cache
        {
            if restarts {
                self.upscale_remove_pending = Some(cache);
            } else if let Err(error) = self.start_upscale_removal(cache) {
                let message = self
                    .native_settings
                    .error_message("The upscaled textures could not be removed: {error}", error);
                refuse(self, message);
                return;
            }
        }
        if let Some(session) = self.settings_session.as_mut() {
            session.draft.app.upscaled_textures = if matches!(change, C::On | C::Rebuild) {
                config::UpscaledTextures::On
            } else {
                config::UpscaledTextures::Off
            };
        }
        self.handle_settings_action(A::Edited(SettingId::UpscaledTextures));
        if !restarts {
            return;
        }
        if let Some(path) = &self.source {
            self.upscale_declined.remove(path);
        }
        self.handle_settings_action(A::Close(CloseIntent::Back));
        // A blocked close changes nothing, as for Change Game.
        let closing = self.settings_session.is_none()
            || self.settings_finishing.is_some()
            || self.settings_completion.is_some();
        self.upscale_reload = closing;
        if !closing {
            self.upscale_remove_pending = None;
        }
        self.upscale_prepare = closing && matches!(change, C::On | C::Rebuild);
        self.upscale_rebuild = closing && fresh;
    }

    fn open_settings_picker(&mut self, picker: NativeSettingsPicker) {
        use NativeSettingsPicker as P;
        if self.settings_picker.is_some() {
            return;
        }
        let kind = match picker {
            P::AlternateAudioIso => source_picker::SourceKind::Iso,
            P::MessageFont => source_picker::SourceKind::MessageFont,
        };
        match source_picker::SourcePicker::open(
            self.source.as_deref().unwrap_or(Path::new("")),
            kind,
        ) {
            Ok(dialog) => self.settings_picker = Some((picker, dialog)),
            Err(error) => self.settings_session.as_mut().unwrap().error = error.to_string(),
        }
        self.input_release_gate.block();
    }

    fn poll_settings_picker(&mut self) {
        let result = self
            .settings_picker
            .as_mut()
            .and_then(|(_, picker)| picker.poll());
        let Some(result) = result else {
            return;
        };
        let (kind, _) = self.settings_picker.take().unwrap();
        self.input_release_gate.block();
        let Some(session) = &mut self.settings_session else {
            return;
        };
        let path = match result {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                session.error = error.to_string();
                return;
            }
        };
        use NativeSettingsPicker as P;
        let id = match kind {
            P::AlternateAudioIso => {
                self.begin_audio_source_validation(path, Some(SettingId::AlternateAudioSource));
                return;
            }
            P::MessageFont => {
                session.draft.app.message_font.path = Some(path);
                SettingId::MessageFontPath
            }
        };
        self.handle_settings_action(NativeSettingsAction::Edited(id));
    }

    fn refresh_settings_output_status(&mut self) {
        let client = self.media.client();
        let Ok(endpoint) = client.endpoint() else {
            return;
        };
        let mut status = words::with_japanese(self.native_settings.japanese(), || {
            let configured = self
                .settings_session
                .as_ref()
                .and_then(|session| session.draft.app.audio.device.as_deref())
                .unwrap_or_else(|| words::localize("System default"));
            let description = if endpoint.description.is_empty() {
                words::localize("Not opened yet")
            } else {
                &endpoint.description
            };
            words::localize("Configured: {configured}. Active output: {description}.")
                .replace("{configured}", configured)
                .replace("{description}", description)
        });
        if let Some(note) = endpoint.note {
            status.push(' ');
            status.push_str(&note);
        }
        self.settings_output_status = Some(status);
        if endpoint.device_rate != 0
            && let Ok(device) = client.effective_device_name()
            && let Some(service) = &mut self.settings_service
        {
            service.set_effective_audio_device(device);
        }
    }

    fn begin_audio_source_validation(&mut self, path: PathBuf, edit: Option<SettingId>) {
        let Some(active) = self.source.clone() else {
            if let Some(session) = &mut self.settings_session {
                session.error = self
                    .native_settings
                    .host_text("voice_language.game_required");
            }
            return;
        };
        let (send, reply) = std::sync::mpsc::channel();
        let validation_active = active.clone();
        let validation_path = path.clone();
        let task = std::thread::Builder::new()
            .name("settings-audio-validation".into())
            .spawn(move || {
                let result = crate::audio_language::validate_alternate_source(
                    &validation_active,
                    &validation_path,
                );
                let _ = send.send(result);
            });
        if let Err(error) = task {
            if let Some(session) = &mut self.settings_session {
                session.error = error.to_string();
            }
            return;
        }
        self.settings_audio_status =
            Some(self.native_settings.host_text("voice_language.checking"));
        self.settings_alternate_audio = None;
        self.settings_audio_validation = Some(AudioSourceValidation {
            active,
            path,
            edit,
            reply,
        });
        if edit.is_some()
            && let Some(session) = &mut self.settings_session
        {
            session.set_blocking_operation(self.settings_audio_status.clone());
        }
    }

    fn poll_audio_source_validation(&mut self) {
        let result =
            self.settings_audio_validation
                .as_ref()
                .and_then(|job| match job.reply.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err(io::Error::other("Audio validation worker stopped")))
                    }
                });
        let Some(result) = result else {
            return;
        };
        let job = self.settings_audio_validation.take().unwrap();
        if self.source.as_ref() != Some(&job.active) {
            return;
        }
        let active = self.loaded_voice_language();
        let Some(session) = &mut self.settings_session else {
            return;
        };
        if job.edit.is_some() {
            session.set_blocking_operation(None);
        }
        match result {
            Ok(source) => {
                let complete = source.coverage.complete();
                eprintln!(
                    "settings.audio-source language={} complete={} dialogue={} battle={} file={} unresolved={:?}",
                    source.language.label(),
                    complete,
                    source.coverage.dialogue_aliases,
                    source.coverage.battle_voice_aliases,
                    source.coverage.file_sound_aliases,
                    source.coverage.unresolved
                );
                self.settings_alternate_audio = Some(source);
                self.settings_audio_status = (!complete)
                    .then(|| self.native_settings.host_text("voice_language.incomplete"));
                if job.edit == Some(SettingId::AlternateAudioSource) {
                    session.draft.app.audio.alternate_voice_source = Some(job.path);
                }
                if let Some(id) = job.edit {
                    self.handle_settings_action(NativeSettingsAction::Edited(id));
                }
            }
            Err(error) => {
                eprintln!(
                    "settings.audio-source rejected {}: {error}",
                    job.path.display()
                );
                use crate::audio_language::AudioLanguage;
                let key = match (error.kind(), active) {
                    (io::ErrorKind::InvalidInput, Some(AudioLanguage::English)) => {
                        "voice_language.japanese_missing"
                    }
                    (io::ErrorKind::InvalidInput, Some(AudioLanguage::Japanese)) => {
                        "voice_language.english_missing"
                    }
                    _ => "voice_language.invalid",
                };
                self.settings_audio_status = Some(self.native_settings.host_text(key));
            }
        }
        self.ui_redraw_pending = true;
    }

    fn log_settings_effects(&self) {
        eprintln!(
            "settings.effective world_tick={} filter={:?} sampling={:?} dof={} audio_enabled={} mute={} volume={} input_context={:?} pad=0x{:04x} media={}",
            self.settings_world_tick(),
            self.presenter.texture_filter,
            self.presenter.texture_filtering,
            self.presenter.depth_of_field_enabled,
            self.playback_settings.audio.enabled,
            self.playback_settings.audio.mute,
            self.playback_settings.audio.volume,
            self.input_context,
            self.pad.held,
            self.media.client().diagnostic_line()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated_game() -> Game {
        let args = Args::try_parse_from(["LycorisTales", "--smoke-frames", "1"]).unwrap();
        Game::with_settings(
            args,
            SettingsService::from_settings(
                GameSettings::default(),
                config::AppSettings::default(),
                SettingsOverrides::default(),
            ),
        )
    }

    struct ObservedBackend {
        actual: SettingsBundle,
        steps: Vec<HostEffectStep>,
        fail_controller: bool,
        fail_dialogue_restore: bool,
    }

    fn observed_effects<'a>(
        game: &'a mut Game,
        observed: &Arc<std::sync::Mutex<ObservedBackend>>,
    ) -> HostEffects<'a> {
        let observed = Arc::clone(observed);
        let mut effects = HostEffects::new(game);
        effects.test_effect = Some(Box::new(move |step, target| {
            use lycoris_engine::game_state::DialogueMode;
            let mut backend = observed.lock().unwrap();
            backend.steps.push(step);
            if step == HostEffectStep::Dialogue
                && target.app.dialogue_mode == DialogueMode::VoiceAndText
                && backend.fail_dialogue_restore
            {
                return Err(io::Error::other("native dialogue restore refused"));
            }
            match step {
                HostEffectStep::Dialogue => {
                    backend.actual.app.dialogue_mode = target.app.dialogue_mode
                }
                HostEffectStep::WideDisplay => {
                    backend.actual.game.aspect_ratio = target.game.aspect_ratio
                }
                HostEffectStep::Font => {
                    backend.actual.app.message_font = target.app.message_font.clone()
                }
                HostEffectStep::Controller => {
                    // Device opening can fail after the old selection was
                    // already replaced, as in InputManager::select_device.
                    backend.actual.game.selected_device = target.game.selected_device.clone();
                    if target.game.selected_device.is_some() && backend.fail_controller {
                        backend.fail_controller = false;
                        return Err(io::Error::other("selected controller could not open"));
                    }
                }
            }
            Ok(())
        }));
        effects
    }

    fn partial_effect_draft(service: &SettingsService) -> crate::settings_service::SettingsSession {
        let mut session = service.begin_session(SettingsCaller::Application);
        session.draft.game.aspect_ratio = AspectRatio::Standard4x3;
        session.draft.game.selected_device = Some("failed-controller".into());
        session.draft.app.dialogue_mode = lycoris_engine::game_state::DialogueMode::TextOnly;
        session.draft.app.message_font.mode = lycoris_render::font_glyphs::MessageFont::TektonPro;
        session
    }

    #[test]
    fn partial_apply_restores_actual_backends_before_shadow_preferences_changed() {
        let mut game = isolated_game();
        let mut service = game.settings_service.take().unwrap();
        let opening = service.effective().clone();
        let observed = Arc::new(std::sync::Mutex::new(ObservedBackend {
            actual: opening.clone(),
            steps: Vec::new(),
            fail_controller: true,
            fail_dialogue_restore: false,
        }));
        let mut session = partial_effect_draft(&service);
        let error = service
            .preview(&mut session, &mut observed_effects(&mut game, &observed))
            .unwrap_err();
        assert!(error.effective_is_known);
        assert!(service.effective_is_known);
        assert_eq!(service.effective(), &opening);
        assert_eq!(service.persisted(), &opening);
        assert_eq!(game.settings, opening.game);
        assert_eq!(game.playback_settings, opening.app);
        let backend = observed.lock().unwrap();
        assert_eq!(backend.actual, opening);
        assert_eq!(
            backend.steps,
            [
                HostEffectStep::Dialogue,
                HostEffectStep::WideDisplay,
                HostEffectStep::Font,
                HostEffectStep::Controller,
                HostEffectStep::Dialogue,
                HostEffectStep::WideDisplay,
                HostEffectStep::Font,
                HostEffectStep::Controller,
            ]
        );
        assert!(session.dirty());
    }

    #[test]
    fn failed_restore_continues_other_effects_and_unknown_retry_forces_apply() {
        let mut game = isolated_game();
        let mut service = game.settings_service.take().unwrap();
        let opening = service.effective().clone();
        let observed = Arc::new(std::sync::Mutex::new(ObservedBackend {
            actual: opening.clone(),
            steps: Vec::new(),
            fail_controller: true,
            fail_dialogue_restore: true,
        }));
        let mut session = partial_effect_draft(&service);
        let error = service
            .preview(&mut session, &mut observed_effects(&mut game, &observed))
            .unwrap_err();
        assert!(!error.effective_is_known);
        assert!(!service.effective_is_known);
        assert!(error.recovery_error.is_some());
        {
            let mut backend = observed.lock().unwrap();
            assert_eq!(
                backend.actual.app.dialogue_mode,
                lycoris_engine::game_state::DialogueMode::TextOnly
            );
            assert_eq!(backend.actual.game.aspect_ratio, opening.game.aspect_ratio);
            assert!(font_equal(
                &backend.actual.app.message_font,
                &opening.app.message_font
            ));
            assert_eq!(
                backend.actual.game.selected_device,
                opening.game.selected_device
            );
            backend.fail_dialogue_restore = false;
        }
        // The cached preferences already equal the opening target. Unknown
        // state must still reissue every effect to repair the actual backend.
        session.draft = opening.clone();
        assert_eq!(
            game.playback_settings.dialogue_mode,
            opening.app.dialogue_mode
        );
        let known = service.effective_is_known;
        service
            .preview(
                &mut session,
                &mut observed_effects(&mut game, &observed).with_effective_known(known),
            )
            .unwrap();
        assert!(service.effective_is_known);
        assert_eq!(observed.lock().unwrap().actual, opening);
    }

    fn deliver_navigation(game: &mut Game) {
        let mut output = game.ctx.run_ui(
            egui::RawInput {
                events: std::mem::take(&mut game.editor_events),
                ..Default::default()
            },
            |_| {},
        );
        output.textures_delta.clear();
    }

    fn complete_close_after_surface_paint(game: &mut Game) {
        assert!(game.settings_finishing.is_some());
        assert!(game.settings_audio.is_none());
        game.native_settings.advance_ui(15.0);
        // Elapsed fade time and an acknowledgement without an emitted frame
        // cannot release the caller, even when there is no audio owner.
        game.native_settings.acknowledge_painted();
        game.poll_settings();
        assert!(game.settings_session.is_some());
        assert!(!game.native_settings.close_ready());
        paint_settings(game);
        game.poll_settings();
    }

    fn paint_settings(game: &mut Game) {
        let ctx = game.ctx.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: std::mem::take(&mut game.editor_events),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 540.0),
                )),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    game.native_settings.show(
                        ui,
                        game.settings_session.as_mut().unwrap(),
                        &mut game.controls_editor,
                        &[],
                        crate::native_settings::NativeSettingsContext::default(),
                    );
                });
            },
        );
        assert!(!output.shapes.is_empty());
        output.textures_delta.clear();
        assert!(!game.native_settings.close_ready());
        game.native_settings.acknowledge_painted();
    }

    #[test]
    fn suspending_in_settings_pauses_the_menu_and_preserves_a_manual_pause() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Camp);
        let start = Instant::now();
        for i in 1..=3 {
            let now = start + Duration::from_secs(i * 40);
            game.suspended = true;
            assert!(game.sync_settings_audio_pause(now));
            assert!(game.settings_audio_paused && game.paused);
            game.suspended = false;
            let resume = now + Duration::from_secs(30);
            assert!(!game.sync_settings_audio_pause(resume));
            assert!(game.settings_audio_next_tick > resume);
            assert!(!game.settings_audio_paused && game.paused);
        }
        game.keyboard_shortcuts(KeyCode::F6, "F6".into());
        game.suspended = true;
        game.sync_settings_audio_pause(Instant::now());
        game.suspended = false;
        assert!(game.sync_settings_audio_pause(Instant::now()));
    }

    #[test]
    fn camp_shortcuts_pause_only_the_menu_and_preserve_fullscreen_across_edits() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Camp);
        assert!(game.paused);
        game.keyboard_shortcuts(KeyCode::F6, "F6".into());
        game.poll_settings();
        assert!(game.state_io.paused() && game.settings_audio_paused);
        game.keyboard_shortcuts(KeyCode::F6, "F6".into());
        game.poll_settings();
        assert!(!game.state_io.paused() && !game.settings_audio_paused);
        assert!(game.paused, "the world stays stopped under Settings");

        if crate::game_settings::WINDOW_MODE_SETTING {
            let before = game.settings.fullscreen;
            game.keyboard_shortcuts(KeyCode::F11, "F11".into());
            assert_ne!(game.settings.fullscreen, before);
            let session = game.settings_session.as_mut().unwrap();
            assert_eq!(session.draft.game.fullscreen, !before);
            assert!(!session.dirty());
            session.draft.app.audio.mute = !session.draft.app.audio.mute;
            game.handle_settings_action(NativeSettingsAction::Edited(SettingId::AudioMute));
            assert_ne!(game.settings.fullscreen, before);
            game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
            complete_close_after_surface_paint(&mut game);
            assert_ne!(game.settings.fullscreen, before);
            assert_eq!(
                game.settings_service
                    .as_ref()
                    .unwrap()
                    .persisted()
                    .game
                    .fullscreen,
                before
            );
        }
    }

    #[test]
    fn state_shortcuts_reach_camp_but_binding_capture_owns_the_keys() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Camp);
        for (key, action) in [
            ("F5", ApplicationAction::SaveState),
            ("F9", ApplicationAction::LoadState),
        ] {
            assert_eq!(
                game.settings
                    .resolve_keyboard(InputContext::Menus, &[key.into()])
                    .applications,
                [action]
            );
            assert!(game.shortcut_allowed(action));
        }
        game.keyboard_shortcuts(KeyCode::F5, "F5".into());
        assert_eq!(
            game.state_io.message.as_deref(),
            Some("No running game to save yet.")
        );
        assert!(game.settings_session.is_some());
        game.controls_editor.begin_capture(
            crate::game_settings::BindingEditTarget::Advanced("pause".into()),
            crate::game_settings::BindingSource::Keyboard,
            false,
        );
        for action in [
            ApplicationAction::Pause,
            ApplicationAction::Fullscreen,
            ApplicationAction::SaveState,
            ApplicationAction::LoadState,
        ] {
            assert!(!game.shortcut_allowed(action));
        }
    }

    #[test]
    fn held_stick_moves_and_repeats_after_camp_entry_without_releasing_confirm_into_the_menu() {
        use lycoris_engine::pad::{CROSS, DOWN};
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Camp);
        assert!(!game.controls_editor.waiting_for_release());
        let stick = [0.0, 1.0];
        let axes = [0.0, 1.0, 0.0, 0.0];
        game.input_release_gate.observe(0, CROSS, axes);
        assert!(game.input_release_gate.allows_movement());
        assert_eq!(game.input_release_gate.filter_controller_held(CROSS), 0);
        paint_settings(&mut game);
        assert_eq!(game.native_settings.controller_navigation(DOWN, stick).0, 0);
        game.native_settings.advance_ui(15.0);
        paint_settings(&mut game);
        paint_settings(&mut game);
        let (held, _) = game.native_settings.controller_navigation(0, stick);
        assert_eq!(held, DOWN);
        let start = Instant::now();
        game.editor_held.update(&mut game.editor_events, held);
        game.editor_repeat.run(&mut game.editor_events, held, start);
        paint_settings(&mut game);
        assert!(
            game.ctx
                .input(|input| input.key_pressed(egui::Key::ArrowDown))
        );
        game.editor_repeat.run(
            &mut game.editor_events,
            held,
            start + NavigationRepeat::DELAY,
        );
        paint_settings(&mut game);
        assert!(
            game.ctx
                .input(|input| input.key_pressed(egui::Key::ArrowDown))
        );
        game.input_release_gate.observe(0, 0, axes);
        assert!(game.input_release_gate.allows(), "stick still down");
        assert_eq!(game.input_release_gate.filter_controller_held(CROSS), CROSS);
    }

    #[test]
    fn keyboard_and_controller_confirm_release_across_close_and_reopen() {
        for keyboard in [true, false] {
            let mut game = isolated_game();
            game.open_settings(SettingsCaller::Application);
            game.controls_editor = ControlsEditor::new();
            deliver_navigation(&mut game);
            if keyboard {
                game.held_keys.push("KeyZ".into());
                let held = game
                    .settings
                    .resolve_keyboard(InputContext::Menus, &game.held_keys)
                    .held;
                game.editor_keyboard.update(
                    &mut game.editor_events,
                    "KeyZ",
                    true,
                    false,
                    Some(held),
                );
            } else {
                game.editor_held.update(&mut game.editor_events, 16384);
            }
            deliver_navigation(&mut game);
            assert!(game.ctx.input(|input| input.key_down(egui::Key::Enter)));
            game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
            complete_close_after_surface_paint(&mut game);
            assert!(game.settings_session.is_none());
            deliver_navigation(&mut game);
            assert!(!game.ctx.input(|input| input.key_down(egui::Key::Enter)));
            if keyboard {
                assert_eq!(game.held_keys, ["KeyZ"]);
            }

            game.open_settings(SettingsCaller::Application);
            deliver_navigation(&mut game);
            assert!(!game.ctx.input(|input| input.key_down(egui::Key::Enter)));
            assert!(!game.input_release_gate.allows());
            if keyboard {
                assert_eq!(game.held_keys, ["KeyZ"]);
                game.editor_keyboard.update(
                    &mut game.editor_events,
                    "KeyZ",
                    true,
                    true,
                    Some(16384),
                );
                assert!(game.editor_events.is_empty());
                game.held_keys.clear();
                game.editor_keyboard.update(
                    &mut game.editor_events,
                    "KeyZ",
                    true,
                    false,
                    Some(16384),
                );
            } else {
                game.editor_held.update(&mut game.editor_events, 16384);
            }
            deliver_navigation(&mut game);
            assert!(game.ctx.input(|input| input.key_pressed(egui::Key::Enter)));
        }
    }

    #[test]
    fn new_game_font_preview_refreshes_without_a_title_runtime() {
        use lycoris_render::font_glyphs::{MessageFont, resolve_cut};

        let Some(source) = std::env::var_os("LYCORIS_USA_ISO") else {
            eprintln!("skipped: supply LYCORIS_USA_ISO to test the New Game font preview");
            return;
        };
        let Some(font) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT")
            .map(PathBuf::from)
            .or_else(|| resolve_cut(None).map(|(_, path)| path))
        else {
            eprintln!("skipped: no installed or explicitly supplied Tekton font");
            return;
        };

        let mut game = isolated_game();
        game.source = Some(source.into());
        let service = game.settings_service.as_ref().unwrap();
        let mut session = service.begin_session(SettingsCaller::NewGame);
        session.draft.app.message_font.path = Some(font);
        game.settings_session = Some(session);
        assert!(game.runtime.is_none());
        for mode in [MessageFont::TektonPro, MessageFont::GameGlyphs] {
            let session = game.settings_session.as_mut().unwrap();
            session.draft.app.message_font.mode = mode;
            game.handle_settings_action(NativeSettingsAction::Edited(SettingId::MessageFont));
            let session = game.settings_session.as_ref().unwrap();
            assert!(session.error.is_empty(), "{}", session.error);
            let overlay = game.presenter.overlay_assets().unwrap();
            assert_eq!(overlay.message_font, mode);
            assert_eq!(
                overlay.glyph_raster().is_some(),
                mode == MessageFont::TektonPro
            );
        }
    }

    #[test]
    fn failed_end_keeps_new_game_settings_open_and_preserves_preferences() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::NewGame);
        game.controls_editor = ControlsEditor::new();
        game.settings_session
            .as_mut()
            .unwrap()
            .draft
            .app
            .audio
            .volume = 2.0;
        game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::End));
        let session = game.settings_session.as_ref().unwrap();
        assert!(!session.error.is_empty());
        assert!(!game.field_mode);
        assert_eq!(
            game.settings_service
                .as_ref()
                .unwrap()
                .persisted()
                .app
                .audio
                .volume,
            1.0
        );
    }

    #[test]
    fn display_changes_apply_without_confirmation_and_back_keeps_them() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Application);
        game.controls_editor = ControlsEditor::new();
        game.settings_session
            .as_mut()
            .unwrap()
            .draft
            .game
            .aspect_ratio = AspectRatio::Standard4x3;
        game.handle_settings_action(NativeSettingsAction::Edited(SettingId::AspectRatio));
        assert_eq!(game.settings.aspect_ratio, AspectRatio::Standard4x3);
        game.settings_session
            .as_mut()
            .unwrap()
            .draft
            .game
            .fullscreen = true;
        game.handle_settings_action(NativeSettingsAction::Edited(SettingId::Fullscreen));
        assert!(
            game.settings_session
                .as_ref()
                .unwrap()
                .display_confirmation()
                .is_none(),
            "Decide applies at once, with no keep-or-revert countdown"
        );
        assert!(game.settings.fullscreen);
        // The title's initial setting reverts nothing on Cancel: Back saves like End.
        game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
        complete_close_after_surface_paint(&mut game);
        assert!(game.settings_session.is_none());
        assert_eq!(game.settings.aspect_ratio, AspectRatio::Standard4x3);
        assert!(game.settings.fullscreen);
    }

    #[test]
    fn back_keeps_presenter_and_listener_settings_like_end() {
        use crate::materials::{TextureFilter, TextureFiltering};
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Application);
        game.controls_editor = ControlsEditor::new();
        let session = game.settings_session.as_mut().unwrap();
        session.draft.app.texture_filter = TextureFilter::Nearest;
        session.draft.app.texture_filtering = TextureFiltering::Mipmapped;
        session.draft.app.depth_of_field = config::DepthOfFieldSetting::Off;
        session.draft.app.audio.mute = true;
        session.draft.app.audio.volume = 0.25;
        for id in [
            SettingId::TextureFilter,
            SettingId::TextureSampling,
            SettingId::DepthOfField,
            SettingId::AudioMute,
            SettingId::AudioVolume,
        ] {
            game.handle_settings_action(NativeSettingsAction::Edited(id));
        }
        assert_eq!(game.presenter.texture_filter, TextureFilter::Nearest);
        assert_eq!(
            game.presenter.texture_filtering,
            TextureFiltering::Mipmapped
        );
        assert!(!game.presenter.depth_of_field_enabled);
        assert!(game.media.client().effective_config().unwrap().mute);
        game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
        complete_close_after_surface_paint(&mut game);
        assert!(game.settings_session.is_none());
        assert_eq!(game.presenter.texture_filter, TextureFilter::Nearest);
        assert_eq!(
            game.presenter.texture_filtering,
            TextureFiltering::Mipmapped
        );
        assert!(!game.presenter.depth_of_field_enabled);
        let audio = game.media.client().effective_config().unwrap();
        assert!(audio.mute);
        assert_eq!(audio.volume, audio_lane::volume_scale(0.25));
    }

    #[test]
    fn voice_iso_row_uses_its_help_until_a_check_needs_attention() {
        use crate::native_settings::NativeSettingsContext;
        use crate::settings_screens::{OptionId, option_window};
        use crate::settings_text::text;

        let mut game = isolated_game();
        game.normal_save_build = Some(lycoris_core::GameBuild::Usa);
        game.open_settings(SettingsCaller::NewGame);
        let iso_row = |game: &Game| {
            let context = NativeSettingsContext {
                active_audio_language: game.loaded_voice_language(),
                english_voice_available: true,
                audio_language_status: game.settings_audio_status.as_deref(),
                ..Default::default()
            };
            let session = game.settings_session.as_ref().unwrap();
            let menu = option_window(OptionId::VoiceLanguage, session, &[], &context);
            menu.rows.into_iter().last().unwrap()
        };
        for (loaded, missing) in [
            (crate::audio_language::AudioLanguage::Japanese, "English"),
            (crate::audio_language::AudioLanguage::English, "Japanese"),
        ] {
            game.active_voice_language = Some(loaded);
            assert_eq!(
                iso_row(&game).comment.english(),
                crate::settings_text::fill(
                    "voice_language.locate_iso_help",
                    &[("language", missing)]
                )
            );
        }
        let active = PathBuf::from("active.iso");
        game.source = Some(active.clone());
        let (send, reply) = std::sync::mpsc::channel();
        game.settings_audio_validation = Some(AudioSourceValidation {
            active,
            path: PathBuf::from("also-english.iso"),
            edit: Some(SettingId::AlternateAudioSource),
            reply,
        });
        send.send(Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "same language",
        )))
        .unwrap();
        game.poll_audio_source_validation();
        assert_eq!(
            iso_row(&game).comment.english(),
            text("voice_language.japanese_missing")
        );
        assert!(
            game.settings_session
                .as_ref()
                .unwrap()
                .draft
                .app
                .audio
                .alternate_voice_source
                .is_none()
        );
    }

    #[test]
    fn back_cancels_pending_audio_validation_without_accepting_the_source() {
        let mut game = isolated_game();
        game.open_settings(SettingsCaller::Application);
        game.controls_editor = ControlsEditor::new();
        let (send, reply) = std::sync::mpsc::channel();
        game.settings_audio_validation = Some(AudioSourceValidation {
            active: PathBuf::from("active.iso"),
            path: PathBuf::from("pending.iso"),
            edit: Some(SettingId::AlternateAudioSource),
            reply,
        });
        game.settings_session
            .as_mut()
            .unwrap()
            .set_blocking_operation(Some("Validating audio".into()));
        game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
        assert!(game.settings_audio_validation.is_none());
        assert!(
            game.settings_session
                .as_ref()
                .unwrap()
                .draft
                .app
                .audio
                .alternate_voice_source
                .is_none()
        );
        assert!(send.send(Err(io::Error::other("late result"))).is_err());
        game.handle_settings_action(NativeSettingsAction::Close(CloseIntent::Back));
        complete_close_after_surface_paint(&mut game);
        assert!(game.settings_session.is_none());
    }

    #[test]
    fn swapping_confirm_button_and_backing_out_keeps_left_stick_navigation() {
        use lycoris_engine::pad::{CIRCLE, CROSS, DOWN};
        for (build, initial_confirm) in [
            (Some(lycoris_core::GameBuild::Japan), CIRCLE),
            (Some(lycoris_core::GameBuild::Usa), CROSS),
        ] {
            let mut game = isolated_game();
            game.normal_save_build = build;
            game.sync_confirm_buttons();
            game.open_settings(SettingsCaller::Application);
            game.controls_editor = ControlsEditor::new();
            game.native_settings.advance_ui(15.0);
            paint_settings(&mut game);
            paint_settings(&mut game);

            // Press the current confirm button and swap the layout before release.
            game.editor_held
                .update(&mut game.editor_events, initial_confirm);
            deliver_navigation(&mut game);
            assert!(game.ctx.input(|input| input.key_down(egui::Key::Enter)));

            game.settings.confirm_swapped = true;
            game.sync_confirm_buttons();

            // Holding the same physical button across the swap must not trigger Escape,
            // and releasing it must release Enter cleanly.
            game.editor_held
                .update(&mut game.editor_events, initial_confirm);
            deliver_navigation(&mut game);
            assert!(!game.ctx.input(|input| input.key_down(egui::Key::Escape)));
            game.editor_held.update(&mut game.editor_events, 0);
            deliver_navigation(&mut game);
            assert!(!game.ctx.input(|input| input.key_down(egui::Key::Enter)));

            // Backing out disarms input until all keys are up; releasing the new
            // cancel button (the old confirm button) must re-arm left-stick navigation.
            game.native_settings.open();
            game.native_settings.advance_ui(15.0);
            paint_settings(&mut game);
            game.editor_held
                .update(&mut game.editor_events, initial_confirm);
            deliver_navigation(&mut game);
            assert!(game.ctx.input(|input| input.key_down(egui::Key::Escape)));
            game.editor_held.update(&mut game.editor_events, 0);
            paint_settings(&mut game);
            paint_settings(&mut game);

            let (held, _) = game.native_settings.controller_navigation(0, [0.0, 1.0]);
            assert_eq!(held, DOWN, "left stick locked out for {build:?}");
        }
        lycoris_engine::pad::set_confirm_layout(false, false);
    }
}
