//! Field Window19 host service. The worker alone owns menu state and pad input.
use crate::{
    cutscene_view::PlaybackRuntime,
    save_load_draw::{self, RowMetadata, SaveLoadPage, SaveLoadVisualState},
    save_load_io::{Operation, Output, SaveLoadIo, native_save_timestamp_utc},
    save_load_surface::SaveLoadSurface,
};
use lycoris_engine::{
    game_state::{CONFIG_BYTES, ConfigState},
    message::{
        save_load_window::{LoadChoice, Mode, SlotKind},
        window_manager::{SaveLoadHostRequestKind, SaveLoadRuntime},
    },
    normal_save::{SaveDecision, SaveGame, SaveOutcome, SaveStore, SlotStatus},
    normal_save_native::NativeSaveRequest,
    session::SaveLoadHostEvent,
};
use lycoris_formats::{
    font::{Font, Limits},
    save::SaveEncoding,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{
    io,
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
};

type Reply<T> = Receiver<Result<T, String>>;
fn receive<T>(receiver: &Reply<T>) -> io::Result<Option<Result<T, String>>> {
    match receiver.try_recv() {
        Ok(value) => Ok(Some(value)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "field save worker disconnected",
        )),
    }
}

/// The field map a native save image stands on; 0 when its config block
/// cannot be read. Read whatever the place-name setting is, so switching it
/// while the list is open names the new row too.
fn saved_field_map(image: &[u8]) -> u32 {
    use lycoris_formats::save::CONFIG_OFFSET;
    image
        .get(CONFIG_OFFSET..CONFIG_OFFSET + CONFIG_BYTES)
        .and_then(|config| ConfigState::from_bytes(config).ok())
        .map_or(0, |config| u32::from(config.field_map_and_stand().0))
}
pub struct FieldSaveMenu {
    page: SaveLoadPage,
    font: std::sync::Arc<Font>,
    visual: SaveLoadVisualState,
    rows: Vec<RowMetadata>,
    io: SaveLoadIo,
    model: Option<SaveLoadRuntime>,
    bgm: u16,
    last_tick: Option<u64>,
    prepared: bool,
    prepare: Option<Reply<SaveGame>>,
    acks: Vec<Reply<()>>,
    encoding: Option<(u64, u8, SaveDecision, Reply<Vec<u8>>)>,
    extras: lycoris_engine::normal_save::SlotExtras,
    last_request: Option<u64>,
    saved_row: Option<RowMetadata>,
    io_kind: Option<SaveLoadHostRequestKind>,
    animation_sent: Option<u64>,
    pending_close: Option<(u64, i32)>,
    opening: Option<crate::save_load_fade::OpenFade>,
    closing: Option<(u64, i32, crate::save_load_fade::CloseFade)>,
    close_sent: bool,
    closed: bool,
    seen: bool,
    loaded: Option<SaveGame>,
    fade_corners: Option<[u32; 4]>,
    /// The session's overlay assets: with the Smooth text font on, the
    /// screen's text is drawn with it, as the game's own windows are.
    glyphs: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    surface: Option<SaveLoadSurface>,
    dirty: bool,
    display_mode: lycoris_render::view::DisplayMode,
    pub diagnostics: Vec<String>,
}
impl FieldSaveMenu {
    pub fn new(path: &Path, store: SaveStore, bgm: u16) -> io::Result<Self> {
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
        let opening = crate::save_load_fade::OpenFade::new()?;
        let fade_corners = opening.corners();
        Ok(Self {
            page,
            font,
            visual: SaveLoadVisualState::new(),
            rows: Vec::new(),
            io: SaveLoadIo::new(store),
            model: None,
            bgm,
            last_tick: None,
            prepared: false,
            prepare: None,
            acks: Vec::new(),
            encoding: None,
            last_request: None,
            saved_row: None,
            io_kind: None,
            animation_sent: None,
            pending_close: None,
            opening: Some(opening),
            closing: None,
            close_sent: false,
            closed: false,
            seen: false,
            extras: Default::default(),
            loaded: None,
            fade_corners,
            glyphs: None,
            surface: None,
            dirty: true,
            display_mode: lycoris_render::view::DisplayMode::FourThree,
            diagnostics: Vec::new(),
        })
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    fn event(&mut self, runtime: &PlaybackRuntime, event: SaveLoadHostEvent) -> io::Result<()> {
        self.acks
            .push(runtime.save_load_event(event).map_err(io::Error::other)?);
        Ok(())
    }
    pub fn poll(
        &mut self,
        runtime: &PlaybackRuntime,
    ) -> io::Result<Option<(SaveGame, LoadChoice)>> {
        for index in (0..self.acks.len()).rev() {
            if let Some(result) = receive(&self.acks[index])? {
                self.acks.swap_remove(index);
                result.map_err(io::Error::other)?;
            }
        }
        if let Some(receiver) = &self.prepare
            && let Some(result) = receive(receiver)?
        {
            self.prepare = None;
            let save = result.map_err(io::Error::other)?;
            self.extras = lycoris_engine::normal_save::SlotExtras::from_state(
                &save.state,
                crate::mods_load::slot_mod_list(),
            );
            self.prepared = true;
        }
        if let Some((sequence, slot, decision, receiver)) = &self.encoding
            && let Some(result) = receive(receiver)?
        {
            let (sequence, slot, decision) = (*sequence, *slot, *decision);
            self.encoding = None;
            match result {
                Ok(bytes) => {
                    let image = lycoris_formats::save::TitleSave::decode(&bytes)?;
                    let b = image.bytes();
                    let word = |offset| {
                        u32::from_le_bytes(
                            b[offset..offset + 4]
                                .try_into()
                                .expect("validated save extent"),
                        )
                    };
                    self.saved_row = Some(RowMetadata {
                        slot,
                        playtime: word(0x54),
                        level: b[0x5b],
                        progress: u16::from_le_bytes([b[0x58], b[0x59]]),
                        flags: b[0x5a],
                        party: std::array::from_fn(|i| word(0x5c + i * 4)),
                        kind: SlotKind::Ready,
                        map: saved_field_map(b),
                    });
                    self.io.start(
                        sequence,
                        Operation::SaveNative {
                            slot,
                            bytes,
                            decision,
                            extras: self.extras.clone(),
                        },
                    )?;
                }
                Err(error) => self.event(
                    runtime,
                    SaveLoadHostEvent::Io {
                        sequence,
                        result: Err(error),
                    },
                )?,
            }
        }
        if let Some(done) = self.io.poll() {
            if self.last_request != Some(done.sequence) {
                return Err(io::Error::other("stale field save IO completion"));
            }
            let kind = self
                .io_kind
                .take()
                .ok_or_else(|| io::Error::other("field save IO has no request kind"))?;
            let event=match (kind,done.result){
                (SaveLoadHostRequestKind::ReadCatalog,Ok(Output::Catalog(catalog)))=>{
                    let mut kinds=[SlotKind::Empty;99];
                    let mut completed=[false;99];
                    let mut saves=Vec::new();
                    self.rows=(1..=99).map(|slot|RowMetadata{slot,playtime:0,level:0,progress:0,flags:0,party:[0;5],kind:SlotKind::Empty,map:0}).collect();
                    for entry in catalog {match entry {
                        SlotStatus::Ready(s) if (1..=99).contains(&s.slot)=>{
                            saves.push(s.stamp());
                            let i=usize::from(s.slot-1);kinds[i]=SlotKind::Ready;completed[i]=s.flags&0x80!=0;
                            self.rows[i]=RowMetadata{slot:s.slot,playtime:s.playtime,level:s.level,progress:s.progress,flags:s.flags,party:s.party,kind:SlotKind::Ready,map:s.map};
                        },SlotStatus::Damaged{slot,..} if (1..=99).contains(&slot)=>{
                            kinds[usize::from(slot-1)]=SlotKind::Damaged;self.rows[usize::from(slot-1)].kind=SlotKind::Damaged;
                        },_=>{}}
                    }
                    SaveLoadHostEvent::Catalog{sequence:done.sequence,result:Ok(kinds),completed,saves}
                },
                (SaveLoadHostRequestKind::ReadCatalog,Err(error))=>SaveLoadHostEvent::Catalog{sequence:done.sequence,result:Err(error.to_string()),completed:[false;99],saves:Vec::new()},
                (SaveLoadHostRequestKind::Load{..},Ok(Output::Loaded(save)))=>{self.loaded=Some(save);SaveLoadHostEvent::Io{sequence:done.sequence,result:Ok(())}},
                (SaveLoadHostRequestKind::Save{..},Ok(Output::Saved(outcome)))=>SaveLoadHostEvent::Io{sequence:done.sequence,result:match outcome{
                    SaveOutcome::Saved=>{if let Some(row)=self.saved_row.take(){let index=usize::from(row.slot-1);
                        if let Some(target)=self.rows.get_mut(index){*target=row;}}
                        Ok(())},SaveOutcome::NeedsOverwrite=>Err("The slot became occupied before saving. Select it again to confirm overwrite.".into()),
                    SaveOutcome::Cancelled=>Err("Save was cancelled before publication.".into())}},
                (_,Err(error))=>SaveLoadHostEvent::Io{sequence:done.sequence,result:Err(error.to_string())},
                _=>return Err(io::Error::other("field save IO reply kind mismatch")),
            };
            self.event(runtime, event)?;
        }
        let (tick, model, _) = runtime.save_load_status();
        let Some(model) = model else {
            if self.seen && self.close_sent && self.acks.is_empty() {
                self.closed = true;
                return if let Some((_, result, _)) = self
                    .closing
                    .as_ref()
                    .filter(|(_, result, _)| matches!(result, 2 | 3))
                {
                    let choice = if *result == 3 {
                        LoadChoice::StrongFromStart
                    } else {
                        LoadChoice::Continue
                    };
                    Ok(self.loaded.take().map(|save| (save, choice)))
                } else {
                    Ok(None)
                };
            }
            return Ok(None);
        };
        self.seen = true;
        if model.result != 0
            && self.close_sent
            && (!matches!(model.result, 2 | 3) || model.caller_ready)
        {
            self.closed = true;
            return if matches!(model.result, 2 | 3) {
                let choice = if model.result == 3 {
                    LoadChoice::StrongFromStart
                } else {
                    LoadChoice::Continue
                };
                Ok(self.loaded.take().map(|save| (save, choice)))
            } else {
                Ok(None)
            };
        }
        if model.result != 0 && self.close_sent {
            return Ok(None);
        }
        if !self.prepared && self.prepare.is_none() {
            if model.model.mode() == Mode::Save {
                self.prepare = Some(runtime.prepare_normal_save().map_err(io::Error::other)?);
            } else {
                self.prepared = true;
            }
        }
        if let Some(previous) = self.last_tick
            && tick.0 < previous
        {
            return Err(io::Error::other(
                "field save coordinator requires recreation after a restore",
            ));
        }
        let delta = self.last_tick.map_or(0, |previous| tick.0 - previous);
        self.last_tick = Some(tick.0);
        // The loading window's fade in, from the caller's black, as the windows
        // come in; the close fade takes over if it starts first.
        if self.closing.is_none()
            && let Some(opening) = &mut self.opening
        {
            opening.advance(delta as f32)?;
            self.fade_corners = opening.corners();
            if opening.finished() {
                self.opening = None;
            }
        }
        // Reconstruct accepted row-edge navigation only from authoritative
        // cursor/page movement. Physical pad ownership remains in the worker.
        if let Some(previous) = &self.model {
            let old = previous.model.first_visible_slot();
            let new = model.model.first_visible_slot();
            if old.abs_diff(new) == 1
                && model
                    .model
                    .selected_slot()
                    .abs_diff(previous.model.selected_slot())
                    == 1
            {
                self.visual
                    .note_input(if new > old { 0x40 } else { 0x10 }, 0);
            }
        }
        self.visual
            .advance(&self.page, &model.model, delta as f32)?;
        self.dirty = true;
        if delta > 0 {
            save_load_draw::trace_tick(
                "field",
                tick.0,
                None,
                None,
                None,
                &model.model,
                &self.visual,
            );
        }
        if self.prepared
            && let Some(request) = model.pending
            && self.last_request != Some(request.sequence)
        {
            if self.io.pending_sequence().is_some() || self.encoding.is_some() {
                return Err(io::Error::other("field save request overlaps pending IO"));
            }
            match request.kind {
                SaveLoadHostRequestKind::ReadCatalog => {
                    self.io.start(request.sequence, Operation::Catalog)?;
                    self.io_kind = Some(request.kind);
                }
                SaveLoadHostRequestKind::Save { slot, overwrite } => {
                    let request_data = NativeSaveRequest {
                        slot,
                        timestamp: native_save_timestamp_utc()?,
                        encoding: SaveEncoding::Native,
                        bgm_state: self.bgm,
                    };
                    self.encoding = Some((
                        request.sequence,
                        slot,
                        if overwrite {
                            SaveDecision::ConfirmOverwrite
                        } else {
                            SaveDecision::SaveIfEmpty
                        },
                        runtime
                            .encode_native_save(request_data)
                            .map_err(io::Error::other)?,
                    ));
                    self.io_kind = Some(request.kind);
                }
                SaveLoadHostRequestKind::Load { slot } => {
                    if model.model.mode() != Mode::Load {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "field Save window requested Load",
                        ));
                    }
                    self.io.start(request.sequence, Operation::Load { slot })?;
                    self.io_kind = Some(request.kind);
                }
                SaveLoadHostRequestKind::Close { result } => {
                    self.pending_close = Some((request.sequence, result))
                }
            }
            self.last_request = Some(request.sequence);
        }
        // The close waits for the list and frame-out controllers before
        // starting the 12-frame fade. Keep the original request identity while
        // the menu visual owns that wait.
        let mut fade_started = false;
        if self.visual.settled()
            && let Some((sequence, result)) = self.pending_close.take()
        {
            self.closing = Some((sequence, result, crate::save_load_fade::CloseFade::new()?));
            self.opening = None;
            fade_started = true;
        }
        if let Some((sequence, _, fade)) = &mut self.closing {
            // The delta just consumed belongs to frame-out, not the new fade.
            fade.advance(if fade_started { 0.0 } else { delta as f32 })?;
            self.fade_corners = fade.corners();
            if fade.ready() && !self.close_sent {
                let sequence = *sequence;
                self.event(runtime, SaveLoadHostEvent::Close { sequence })?;
                self.close_sent = true;
            }
        } else if model.pending.is_none()
            && self.acks.is_empty()
            && self.visual.settled()
            && self.animation_sent != Some(model.animation_sequence)
        {
            self.event(
                runtime,
                SaveLoadHostEvent::Animation {
                    sequence: model.animation_sequence,
                    settled: true,
                },
            )?;
            self.animation_sent = Some(model.animation_sequence);
        }
        self.model = Some(model);
        Ok(None)
    }
    pub fn set_display_mode(&mut self, mode: lycoris_render::view::DisplayMode) {
        if self.display_mode != mode {
            self.display_mode = mode;
            self.dirty = true;
        }
        self.visual.set_display_mode(mode);
    }
    pub fn acknowledge_painted(&mut self) {
        if let Some((_, _, fade)) = &mut self.closing {
            fade.painted();
        }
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
        if let Some(model) = &self.model
            && self
                .page
                .poll_location_names(&self.rows, &self.visual, &model.model)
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
            if let Some(model) = &self.model {
                save_load_draw::compose_with_state(
                    &mut items,
                    &mut images,
                    &self.page,
                    &model.model,
                    &self.rows,
                    &self.font,
                    raster.as_ref(),
                    self.display_mode,
                    self.visual.clocks(),
                    &mut self.diagnostics,
                    &self.visual,
                )?;
            }
            if let Some(corners) = self.fade_corners {
                items.push(lycoris_render::overlay::fade_quad(corners, u32::MAX));
            }
            lycoris_render::overlay::submission_order(&mut items);
            self.surface
                .as_mut()
                .unwrap()
                .render(render, &items, &images)?;
            self.dirty = false;
            if let Some((_, _, fade)) = &mut self.closing {
                fade.rendered();
            }
        }
        self.surface
            .as_ref()
            .unwrap()
            .texture_id()
            .ok_or_else(|| io::Error::other("field save surface retired"))
    }
    pub fn retire(&mut self, render: &egui_wgpu::RenderState) {
        if let Some(mut surface) = self.surface.take() {
            surface.retire(render);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/field_save_menu/tests.rs"]
mod tests;
