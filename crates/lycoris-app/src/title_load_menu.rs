//! Title Continue host controller. The game's menu state/art; ordinary persistent saves.
use crate::{
    save_load_draw::{self, RowMetadata, SaveLoadPage, SaveLoadVisualState},
    save_load_io::{Operation, Output, SaveLoadIo},
    save_load_surface::SaveLoadSurface,
};
use lycoris_engine::{
    message::save_load_window::{self, Mode, Request, SaveLoadWindow, SlotKind, State},
    normal_save::{SaveGame, SaveStore, SlotStatus},
    pad::Ps2PadState,
};
use lycoris_formats::{
    font::{Font, Limits},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{io, path::Path};

pub enum Action {
    Cancel,
    Loaded(
        SaveGame,
        lycoris_engine::message::save_load_window::LoadChoice,
    ),
}
pub struct TitleLoadMenu {
    model: SaveLoadWindow,
    page: SaveLoadPage,
    font: std::sync::Arc<Font>,
    visual: SaveLoadVisualState,
    rows: Vec<RowMetadata>,
    io: SaveLoadIo,
    sequence: u64,
    pending_close: Option<Action>,
    opening: Option<crate::save_load_fade::OpenFade>,
    closing: Option<(Action, crate::save_load_fade::CloseFade)>,
    fade_corners: Option<[u32; 4]>,
    /// The session's overlay assets: with the Smooth text font on, the
    /// screen's text is drawn with it, as the game's own windows are.
    glyphs: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    loaded: Option<SaveGame>,
    pad: Ps2PadState,
    /// Stick directions folded into the previous tick's held word.
    stick_directions: u16,
    /// The stick words the previous pad read stored.
    stick_words: [i32; 4],
    repeat: lycoris_engine::world::pad::PadState,
    surface: Option<SaveLoadSurface>,
    dirty: bool,
    audio: Option<crate::audio_lane::AudioLane>,
    audio_tick: u64,
    captured_bgm_bank: Option<i32>,
    pause_bgm_pending: bool,
    display_mode: lycoris_render::view::DisplayMode,
    pub diagnostics: Vec<String>,
}
impl TitleLoadMenu {
    pub fn open(path: &Path, store: SaveStore) -> io::Result<Self> {
        let source = open_source(path, DEFAULT_READ_LIMIT)
            .map_err(|error| io::Error::new(error.kind(), "Invalid game source"))?;
        let build = lycoris_formats::build::identify(source.as_ref())
            .map_err(|error| io::Error::new(error.kind(), "Invalid game source"))?
            .build;
        if !matches!(
            build,
            lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Japan
        ) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Invalid game source",
            ));
        }
        let font = std::sync::Arc::new(Font::load(source.as_ref(), build, &Limits::default())?);
        let mut page = SaveLoadPage::load(source.as_ref(), build)?;
        page.adapt_platform_text(&font)?;
        page.set_game(path, build, font.clone());
        let mut io = SaveLoadIo::new(store);
        io.start(1, Operation::Catalog)?;
        let opening = crate::save_load_fade::OpenFade::new()?;
        let fade_corners = opening.corners();
        Ok(Self {
            model: SaveLoadWindow::new(Mode::Load, 1)?,
            page,
            font,
            visual: SaveLoadVisualState::new(),
            rows: Vec::new(),
            io,
            sequence: 1,
            pending_close: None,
            opening: Some(opening),
            closing: None,
            fade_corners,
            glyphs: None,
            loaded: None,
            pad: Ps2PadState::default(),
            stick_directions: 0,
            stick_words: [0; 4],
            repeat: Default::default(),
            surface: None,
            dirty: true,
            audio: None,
            audio_tick: 0,
            captured_bgm_bank: None,
            pause_bgm_pending: false,
            display_mode: lycoris_render::view::DisplayMode::FourThree,
            diagnostics: Vec::new(),
        })
    }
    pub fn attach_audio(
        &mut self,
        path: &Path,
        options: &crate::audio_lane::AudioOptions,
        output: crate::media_output::MediaOutputClient,
    ) {
        let mut lane =
            crate::audio_lane::AudioLane::attach_source_to_output(path, options, 0, output);
        let started = lycoris_session_assets::SourceAssets::open(path)
            .and_then(|(mut assets, _, _)| lane.start_menu_sound(&mut assets));
        if let Err(error) = started {
            eprintln!("title-load.audio menu sound error={error}");
        }
        self.audio = Some(lane);
    }
    pub fn attach_retained_audio(
        &mut self,
        audio: crate::audio_lane::AudioLane,
        bank: Option<i32>,
    ) {
        self.audio = Some(audio);
        self.captured_bgm_bank = bank;
        self.pause_bgm_pending = true;
    }
    pub fn take_return_audio(&mut self) -> io::Result<Option<crate::audio_lane::AudioLane>> {
        let mut audio = self.audio.take();
        if let Some(lane) = &mut audio {
            lane.continue_from_local_tick(1)?;
        }
        Ok(audio)
    }
    pub fn set_paused(&self, paused: bool) -> io::Result<()> {
        if let Some(audio) = &self.audio {
            audio.set_title_sound_paused(paused)?;
        }
        Ok(())
    }
    pub fn queue_pad(&mut self, pad: Ps2PadState) {
        self.pad.accumulate_sample(pad);
    }
    /// Called by the title's 60Hz Run owner, never by redraw.
    pub fn tick(&mut self) -> io::Result<Option<Action>> {
        let entry_pause = std::mem::take(&mut self.pause_bgm_pending);
        let action = self.tick_inner()?;
        let mut publication = menu_audio_publication(self.audio_tick, self.model.take_sounds());
        use lycoris_engine::world::audio::{AudioRequestKind, AudioRequestRecord};
        let control = if entry_pause {
            self.captured_bgm_bank
                .map(|bank| AudioRequestKind::BgmPause { bank, fade: 60 })
        } else if matches!(&action, Some(Action::Cancel)) {
            self.captured_bgm_bank
                .map(|bank| AudioRequestKind::BgmPlay { bank })
        } else {
            None
        };
        if let Some(kind) = control {
            if entry_pause {
                publication.requests.insert(
                    0,
                    AudioRequestRecord {
                        tick: self.audio_tick,
                        generation: 0,
                        order: 0,
                        kind,
                    },
                );
                for (order, record) in publication.requests.iter_mut().enumerate() {
                    record.order = order;
                }
            } else {
                publication.requests.push(AudioRequestRecord {
                    tick: self.audio_tick,
                    generation: 0,
                    order: publication.requests.len(),
                    kind,
                });
            }
            eprintln!(
                "title-load.audio control tick={} {:?}",
                self.audio_tick, kind
            );
        }
        if let Some(audio) = self.audio.as_ref() {
            // A retained owner already owns KEEP0; legacy lanes declare it.
            audio.publish_title_sound(&publication)?;
            for request in &publication.requests {
                if let lycoris_engine::world::audio::AudioRequestKind::SePlay { id, .. } =
                    request.kind
                {
                    eprintln!(
                        "title-load.audio submitted tick={} bank=0 id={} volume=112 pan=64",
                        self.audio_tick, id
                    );
                }
            }
        } else if !publication.requests.is_empty() {
            eprintln!(
                "title-load.audio unavailable tick={} requests={}",
                self.audio_tick,
                publication.requests.len()
            );
        }
        self.audio_tick += 1;
        if action.is_some()
            && let Some(lane) = &mut self.audio
        {
            if !matches!(&action, Some(Action::Cancel)) {
                lane.complete();
            }
            eprintln!("title-load.audio close {}", lane.counters().summary());
        }
        Ok(action)
    }
    fn tick_inner(&mut self) -> io::Result<Option<Action>> {
        if self.closing.as_ref().is_some_and(|(_, fade)| fade.ready()) {
            return Ok(self.closing.take().map(|(action, _)| action));
        }
        if let Some((_, fade)) = &mut self.closing {
            fade.advance(1.0)?;
            self.fade_corners = fade.corners();
            self.dirty = true;
            return Ok(None);
        }
        // winLoading's fade in, from the title's black, as the windows come
        // in.
        if let Some(opening) = &mut self.opening {
            opening.advance(1.0)?;
            self.fade_corners = opening.corners();
            if opening.finished() {
                self.opening = None;
            }
        }
        if let Some(completion) = self.io.poll() {
            if completion.sequence != self.sequence {
                return Err(io::Error::other("stale title load IO completion"));
            }
            match completion.result {
                Ok(Output::Catalog(catalog)) => {
                    let mut kinds = [SlotKind::Empty; 99];
                    self.rows = (1..=99)
                        .map(|slot| RowMetadata {
                            slot,
                            playtime: 0,
                            level: 0,
                            progress: 0,
                            flags: 0,
                            party: [0; 5],
                            kind: SlotKind::Empty,
                            map: 0,
                        })
                        .collect();
                    let mut saves = Vec::new();
                    for entry in catalog {
                        match entry {
                            SlotStatus::Ready(s) if (1..=99).contains(&s.slot) => {
                                saves.push(s.stamp());
                                kinds[usize::from(s.slot - 1)] = SlotKind::Ready;
                                self.rows[usize::from(s.slot - 1)] = RowMetadata {
                                    slot: s.slot,
                                    playtime: s.playtime,
                                    level: s.level,
                                    progress: s.progress,
                                    flags: s.flags,
                                    party: s.party,
                                    kind: SlotKind::Ready,
                                    map: s.map,
                                };
                            }
                            SlotStatus::Damaged { slot, .. } if (1..=99).contains(&slot) => {
                                kinds[usize::from(slot - 1)] = SlotKind::Damaged;
                                self.rows[usize::from(slot - 1)].kind = SlotKind::Damaged;
                            }
                            _ => {}
                        }
                    }
                    self.model.set_catalog(kinds)?;
                    self.model.set_completed_slots(std::array::from_fn(|i| {
                        self.rows[i].flags & 0x80 != 0
                    }));
                    // No game is running here, so the newest save is chosen.
                    if let Some(slot) = save_load_window::opening_slot(&saves, None) {
                        self.model.open_on(slot);
                    }
                }
                Ok(Output::Loaded(save)) => {
                    self.loaded = Some(save);
                    self.model.complete(Ok(()))?;
                }
                Ok(_) => return Err(io::Error::other("unexpected title load write completion")),
                Err(error) => {
                    if self.model.state() == &State::Reading {
                        self.model.reading_failed(error.to_string())?;
                    } else {
                        self.model.complete(Err(error.to_string()))?;
                    }
                }
            }
        }
        self.visual.advance(&self.page, &self.model, 1.0)?;
        // While this window is open the pad read folds the left stick into the
        // held directions before its edge test. Its sign-flip zeroing reads
        // this Run's copy of the retained sample against the previous Run's
        // stored words.
        let mut read = self.pad;
        read.zero_sign_flips(self.stick_words);
        self.stick_words = read.native_analog_words();
        let directions = read.native_direction_bits();
        let pressed = std::mem::take(&mut self.pad.pressed) | (directions & !self.stick_directions);
        self.stick_directions = directions;
        self.pad.released = 0;
        let held = self.pad.held | directions;

        let repeated = self.repeat.window_repeat_edges(held, pressed);
        self.visual.note_input(pressed, repeated);
        let was_reading = self.model.state() == &State::Reading;
        if let Some(request) =
            self.model
                .input(lycoris_engine::message::save_load_window::Input {
                    pressed,
                    repeated,
                    animation_settled: self.visual.settled(),
                })?
        {
            match request {
                Request::Load { slot } => {
                    self.sequence += 1;
                    self.io.start(self.sequence, Operation::Load { slot })?;
                }
                Request::Cancel => {
                    self.pending_close = Some(Action::Cancel);
                }
                Request::Save { .. } => {
                    return Err(io::Error::other("title Load requested a save"));
                }
            }
        }
        if !was_reading && self.model.state() == &State::Reading {
            self.sequence += 1;
            self.io.start(self.sequence, Operation::Catalog)?;
        }
        self.visual.advance(&self.page, &self.model, 0.0)?;
        save_load_draw::trace_tick(
            "title",
            self.audio_tick,
            Some(held),
            Some(pressed),
            Some(repeated),
            &self.model,
            &self.visual,
        );
        self.dirty = true;
        if self.model.state() == &State::Exit
            && let Some(save) = self.loaded.take()
        {
            self.pending_close = Some(Action::Loaded(save, self.model.load_choice()));
        }
        // Wait for the list to frame out before starting the final fade.
        if self.visual.settled()
            && let Some(action) = self.pending_close.take()
        {
            self.begin_close(action)?;
        }
        Ok(None)
    }
    fn begin_close(&mut self, action: Action) -> io::Result<()> {
        let fade = crate::save_load_fade::CloseFade::new()?;
        self.fade_corners = fade.corners();
        self.opening = None;
        self.closing = Some((action, fade));
        Ok(())
    }
    /// Host presentation barrier: synchronous field preparation may retire
    /// this menu only after its completed fade was actually painted.
    pub fn awaiting_close_paint(&self) -> bool {
        self.closing
            .as_ref()
            .is_some_and(|(_, fade)| fade.awaiting_paint())
    }
    pub fn acknowledge_painted(&mut self) {
        if let Some((_, fade)) = &mut self.closing {
            let was_ready = fade.ready();
            fade.painted();
            if !was_ready && fade.ready() {
                crate::metrics::cadence_probe::record(
                    "load_close_painted",
                    &self.audio_tick.to_string(),
                );
            }
        }
    }
    pub fn set_display_mode(&mut self, mode: lycoris_render::view::DisplayMode) {
        if self.display_mode != mode {
            self.display_mode = mode;
            self.dirty = true;
        }
        self.visual.set_display_mode(mode);
    }
    /// Follow the session's text font; a change redraws the screen.
    pub fn set_glyphs(
        &mut self,
        glyphs: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    ) {
        let same = match (&self.glyphs, &glyphs) {
            (None, None) => true,
            (Some(old), Some(new)) => std::sync::Arc::ptr_eq(old, new),
            _ => false,
        };
        if !same {
            self.glyphs = glyphs;
            self.dirty = true;
        }
    }
    pub fn render(
        &mut self,
        render: &egui_wgpu::RenderState,
        mode: lycoris_render::view::DisplayMode,
        canvas: [u32; 2],
        frame: [u32; 2],
    ) -> io::Result<egui::TextureId> {
        self.set_display_mode(mode);
        if self
            .page
            .poll_location_names(&self.rows, &self.visual, &self.model)
        {
            self.dirty = true;
        }
        // Source alias offsets and per-primitive wide squeeze are already
        // applied by compose. Map that native plane to the entire fitted
        // `canvas`; a centered 4:3 plane here would apply a second aspect
        // correction. Under Fit to window the target is the larger `frame`
        // the picture fills, with that canvas centred in it as the plane, so
        // the page's tiled parchment and fades reach the window's edges.
        let placement = lycoris_render::overlay::Placement::centred_plane(frame, canvas)?;
        if self
            .surface
            .as_ref()
            .is_none_or(|surface| surface.placement() != placement)
        {
            if let Some(mut old) = self.surface.take() {
                old.retire(render);
            }
            self.surface = Some(SaveLoadSurface::with_placement(render, placement)?);
            self.dirty = true;
        }
        if self.dirty {
            let mut items = Vec::new();
            let mut images = Vec::new();
            self.diagnostics.clear();
            let raster = self
                .glyphs
                .as_deref()
                .and_then(crate::live_message::OverlayAssets::glyph_raster);
            save_load_draw::compose_with_state(
                &mut items,
                &mut images,
                &self.page,
                &self.model,
                &self.rows,
                &self.font,
                raster.as_ref(),
                self.display_mode,
                self.visual.clocks(),
                &mut self.diagnostics,
                &self.visual,
            )?;
            if let Some(corners) = self.fade_corners {
                items.push(lycoris_render::overlay::fade_quad(corners, u32::MAX));
            }
            lycoris_render::overlay::submission_order(&mut items);
            self.surface
                .as_mut()
                .unwrap()
                .render(render, &items, &images)?;
            if let Some((_, fade)) = &mut self.closing {
                fade.rendered();
            }
            self.dirty = false;
        }
        self.surface
            .as_ref()
            .unwrap()
            .texture_id()
            .ok_or_else(|| io::Error::other("load menu surface retired"))
    }
    pub fn retire(&mut self, render: &egui_wgpu::RenderState) {
        if let Some(mut surface) = self.surface.take() {
            surface.retire(render);
        }
    }
}

/// Publish only the model's own events, in submission order, on the standalone menu clock.
fn menu_audio_publication(
    tick: u64,
    sounds: Vec<lycoris_engine::message::save_load_window::Sound>,
) -> lycoris_engine::world::audio::AudioPublication {
    use lycoris_engine::world::audio::{
        AudioPublication, AudioRequestKind, AudioRequestRecord, SeParams,
    };
    AudioPublication {
        tick,
        generation: 0,
        sync: 1.0,
        requests: sounds
            .into_iter()
            .enumerate()
            .map(|(order, sound)| AudioRequestRecord {
                tick,
                generation: 0,
                order,
                kind: AudioRequestKind::SePlay {
                    bank: 0,
                    id: sound.id(),
                    packed: 0,
                    positional: false,
                    in_world: false,
                    spatial: None,
                    params: SeParams {
                        p5: 0,
                        p6: 112,
                        p7: 64,
                        p8: 0,
                    },
                },
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "../tests/unit/title_load_menu/tests.rs"]
mod tests;
