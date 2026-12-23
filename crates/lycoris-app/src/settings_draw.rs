//! The config background, tapered cursor and windows, with the windows' text
//! laid by the game's own camp text path.
//! Archive ids are zero-based: extracted _menu/0006 is PAF archive 5.
use crate::{
    live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS},
    save_load_surface::SaveLoadSurface,
    settings_japanese::JapaneseGlyphs,
    settings_screens::{
        COMMENT_LINES, COMMENT_PITCH, FrameWindow, MenuLayout, OPTION_ROWS, ScreenText,
        SettingsFrame, WindowKind,
    },
    speaker_room::SpeakerRoom,
};
use lycoris_core::GameBuild;
use lycoris_engine::message::{
    MessageAsset, MessagePacket,
    layout::{LaidPage, SpacingTable},
};
use lycoris_formats::{
    font::{Font, Limits as FontLimits},
    paf,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, Placement, TextureKey, TextureRef},
    paf_draw,
    view::DisplayMode,
};
use std::{collections::BTreeMap, io, path::Path};

const CONFIG_ARCHIVE: u32 = 5;
const BACKGROUND: usize = 0x1B0;
const CURSOR: usize = 0x1AE;
/// The top menu window (title, six rows, End).
const TOP_MENU: usize = 0x1B2;
/// The option window (title, five options, comment, markers).
const OPTION_WINDOW: usize = 0x1B8;
const CONFIG_TEXTURE_SLOT: u16 = 19;
const CONFIG_TEXTURE_MEMBER: usize = 42;
/// The config windows' message data number.
pub(crate) const CONFIG_MESSAGES: u16 = 9;
const TEXT_KEY: u64 = 0xC53B_0000_0000_0000;
/// Object 8's 512-wide comment box at scale 0.7, less the brush margin.
const COMMENT_WIDTH: i32 = 440;
/// Glyph atlases kept; text keys are content hashes, so this only bounds memory.
const MAX_TEXT_IMAGES: usize = 512;

pub(crate) struct SettingsArtwork {
    background: paf::Paf,
    cursor: paf::Paf,
    top: paf::Paf,
    option: paf::Paf,
    texture: paf::TexturePageImage,
    images: Vec<OverlayImage>,
    text_images: Vec<OverlayImage>,
    font: Font,
    japanese: Option<std::sync::Arc<JapaneseGlyphs>>,
    japanese_packets: BTreeMap<u16, String>,
    messages: BTreeMap<u16, MessageAsset>,
    layout: MenuLayout,
    text: Option<BitmapText>,
    /// The text atlas being built off the frame: the Smooth font's cells take
    /// longer to draw than a frame lasts.
    text_build: Option<std::thread::JoinHandle<BitmapTextImage>>,
    /// Whether the text was drawn for upscaled textures.
    text_sharp: bool,
    /// The disc's character roster, for [`ScreenText::Name`].
    roster: Option<lycoris_session_assets::item_window::CharaNameWords>,
    surface: Option<SaveLoadSurface>,
    /// The cut speaker room Speaker Settings stands in; `None` when the
    /// source lacks it, and then the window draws on the parchment.
    room: Option<SpeakerRoom>,
    /// The session's overlay assets: with the Smooth text font on, every
    /// text here is drawn with it, as the game's own windows are.
    glyphs: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    /// The font's pad button glyphs in one strip, made when first drawn.
    pad_glyphs: Option<(
        egui::TextureHandle,
        [Option<[usize; 4]>; PAD_GLYPH_COUNT as usize],
    )>,
    /// Single glyphs drawn outside the windows, by Shift-JIS code, each with
    /// its ink's first and last texel column; `None` for one the font lacks.
    symbols: BTreeMap<u16, Option<(egui::TextureHandle, [usize; 2])>>,
    /// The save/load wait marker's running figure; `None` when the disc's
    /// save window art could not be drawn.
    runner: Option<crate::save_load_draw::WaitRunner>,
    /// Its poses as textures, run poses first and the end pose last, made
    /// when first drawn.
    runner_textures: Vec<egui::TextureHandle>,
}

/// The save/load wait marker's running figure, ready to draw.
pub(crate) struct WaitRunnerArt {
    /// `[x0, y0, x1, y1]` plane units about the figure's anchor.
    pub(crate) area: [f32; 4],
    /// Each run pose's texture and the clock it starts at.
    pub(crate) poses: Vec<(f32, egui::TextureId)>,
    /// The run poses' loop, in frames.
    pub(crate) period: f32,
    /// How far the figure runs each frame, in plane units.
    pub(crate) step: f32,
    pub(crate) end: egui::TextureId,
}
/// The font's pad button glyphs, in the order of their words from
/// [`PAD_GLYPH_FIRST`]: ○ × □ △ R1 R2 L1 L2.
pub(crate) const PAD_GLYPH_FIRST: u16 = 0xC010;
pub(crate) const PAD_GLYPH_COUNT: u16 = 8;
/// The GS colour that leaves a glyph's own colours as they are.
const NEUTRAL_COLOUR: u32 = 0x8080_8080;
/// Speaker Settings over the room: the title where the floor's own title
/// sat, as an anchor from its object. The floor's prompts say the rest.
#[derive(Clone, Copy)]
struct RoomAnchors {
    title: [i16; 2],
}
/// Half the drawn title's width (before the 16:9 squeeze), to centre it on
/// the floor's banner, and the distance from the title object's y to the
/// text's middle; measured from the drawn title.
const ROOM_TITLE_HALF: [f32; 2] = [138.0, 38.0];
impl SettingsArtwork {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let source = open_source(path, DEFAULT_READ_LIMIT)?;
        Self::load(source.as_ref())
    }
    fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let build = lycoris_formats::build::identify(source)?.build;
        if !matches!(build, GameBuild::Usa | GameBuild::Japan) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Settings artwork requires a supported release of the game",
            ));
        }
        let archive = paf::read_archive(source, CONFIG_ARCHIVE, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("Config PAF archive 5 is absent"))?;
        let member = |id: usize, what: &str| {
            archive
                .member(id, &paf::Limits::default())?
                .ok_or_else(|| io::Error::other(format!("Config {what} PAF {id:#x} is absent")))
        };
        let background = member(BACKGROUND, "background")?;
        let cursor = member(CURSOR, "tapered cursor")?;
        let top = member(TOP_MENU, "top menu")?;
        let option = member(OPTION_WINDOW, "option window")?;
        let texture = lycoris_session_assets::item_window::read_texture_page(
            source,
            0,
            CONFIG_TEXTURE_MEMBER,
        )?;
        let roster = lycoris_session_assets::item_window::CharaNameWords::load(source, build).ok();
        // Disc rows use their own packets; a source without them falls
        // back to the English wording of the built-in text.
        let mut messages = BTreeMap::new();
        if let Ok(rmf) =
            lycoris_session_assets::item_window::read_message_data(source, CONFIG_MESSAGES)
        {
            for packet in 0..=33 {
                if let Some(asset) =
                    lycoris_session_assets::message_asset_from_rmf(&rmf, packet, build)?
                {
                    messages.insert(packet, asset);
                }
            }
        }
        let layout = menu_layout(&top, &option);
        let runner = crate::save_load_draw::wait_runner(source, build)
            .map_err(|error| eprintln!("Event Skip running figure unavailable: {error}"))
            .ok();
        let room = SpeakerRoom::open(source)
            .map_err(|error| eprintln!("Speaker Settings room unavailable: {error}"))
            .ok();
        let font = Font::load(source, build, &FontLimits::default())?;
        let japanese = if build == GameBuild::Japan {
            JapaneseGlyphs::load(source, &font)
                .map(std::sync::Arc::new)
                .map_err(|error| eprintln!("Japanese Settings glyphs unavailable: {error}"))
                .ok()
        } else {
            None
        };
        let mut japanese_packets = BTreeMap::new();
        if let Some(jp) = &japanese {
            let style = crate::item_window_draw::camp_text_style([1.0, 1.0]);
            for (&index, asset) in &messages {
                if let Ok(packet) = MessagePacket::parse(0, &asset.packet, style, MAX_TOKENS)
                    && let Some(text) = jp.packet_text(&packet)
                {
                    japanese_packets.insert(index, text);
                }
            }
        }
        Ok(Self {
            background,
            cursor,
            top,
            option,
            texture,
            images: Vec::new(),
            text_images: Vec::new(),
            font,
            japanese,
            japanese_packets,
            messages,
            layout,
            text: None,
            text_build: None,
            text_sharp: false,
            roster,
            surface: None,
            room,
            glyphs: None,
            pad_glyphs: None,
            symbols: BTreeMap::new(),
            runner,
            runner_textures: Vec::new(),
        })
    }
    /// Follow the session's text font. A change redraws every text.
    pub(crate) fn set_glyphs(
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
            self.text = None;
            self.text_build = None;
            self.text_images.clear();
        }
        self.prepare_text();
    }
    /// Starts building the text atlas on a worker unless it exists or is
    /// on its way, so the first page that draws text finds it ready.
    fn prepare_text(&mut self) {
        // Upscaled textures were turned on or off since the text was drawn:
        // it is drawn again, from the other kind of glyph.
        let sharp = crate::upscaled::active().is_some();
        if sharp != self.text_sharp {
            self.text_sharp = sharp;
            self.text = None;
            self.text_build = None;
            self.text_images.clear();
        }
        if self.text.is_some() || self.text_build.is_some() {
            return;
        }
        let font = self.font.clone();
        let japanese = self.japanese.clone();
        let glyphs = self.glyphs.clone();
        self.text_build = std::thread::Builder::new()
            .name("lycoris-settings-text".into())
            .spawn(move || {
                let raster = glyphs
                    .as_deref()
                    .and_then(crate::live_message::OverlayAssets::glyph_raster);
                BitmapText::build(&font, raster.as_ref(), japanese.as_deref())
            })
            .ok();
    }
    pub(crate) fn layout(&self) -> &MenuLayout {
        &self.layout
    }
    pub(crate) fn japanese(&self) -> bool {
        self.japanese.is_some()
    }
    /// Use the same atlas and filtering for original Japanese packets and
    /// translated labels. Leave unsupported packets in the artwork pass.
    pub(crate) fn window_text(&self, text: &ScreenText) -> ScreenText {
        let decoded = match text {
            ScreenText::Packet(index) => self.japanese_packets.get(index).cloned(),
            ScreenText::Name { character, .. } if self.names(*character) => self
                .japanese
                .as_ref()
                .zip(self.roster.as_ref())
                .and_then(|(jp, roster)| jp.name(&roster.words(*character))),
            _ => None,
        };
        decoded
            .map(ScreenText::Plain)
            .unwrap_or_else(|| text.clone())
    }
    pub(crate) fn host_words(&self) -> bool {
        self.font.fixed_pitch()
    }
    /// Whether the disc's roster names this character, so a
    /// [`ScreenText::Name`] is drawn here in the disc's spelling.
    pub(crate) fn names(&self, character: u16) -> bool {
        self.roster
            .as_ref()
            .is_some_and(|roster| !roster.words(character).is_empty())
    }
    /// The room's listener and Flau's starting place (x, z), when the room
    /// is drawn at all.
    pub(crate) fn room_places(&self) -> Option<([f32; 2], [f32; 2])> {
        let room = self.room.as_ref()?;
        Some((room.listener(), room.flau_home()))
    }
    pub(crate) fn render(
        &mut self,
        render: &egui_wgpu::RenderState,
        mode: DisplayMode,
        canvas: [u32; 2],
        page: [u32; 2],
        cursor_target: Option<[f32; 2]>,
        frame: &SettingsFrame,
    ) -> io::Result<egui::TextureId> {
        // The source geometry occupies a 640x448 plane. This adaptation uses
        // that plane for both display aspects; the host fits the requested
        // `canvas`. Under Fit to window the target is the larger `page` the
        // picture fills, with that canvas centred in it as the plane, so the
        // parchment reaches the window's edges.
        let placement = Placement::centred_plane(page, canvas)?;
        if self
            .surface
            .as_ref()
            .is_none_or(|surface| surface.placement() != placement)
        {
            if let Some(mut old) = self.surface.take() {
                old.retire(render);
            }
            self.surface = Some(SaveLoadSurface::with_placement(render, placement)?);
        }
        // The room shows while a Speaker Settings window is up, at its alpha.
        let shown = frame
            .windows
            .iter()
            .filter_map(|window| window.room.map(|room| (room, window.alpha)))
            .max_by_key(|(_, alpha)| *alpha);
        let room = match (shown, self.room.as_mut()) {
            (Some((shown, alpha)), Some(room)) => {
                let owner = crate::scene_pass::ordered_alpha_admission::for_render(render);
                match room.picture(&owner, shown.angles, shown.flau, shown.focus) {
                    Ok(image) => Some((image.clone(), alpha)),
                    Err(error) => {
                        eprintln!("Speaker Settings room failed: {error}");
                        self.room = None;
                        None
                    }
                }
            }
            _ => None,
        };
        let items = self.compose(
            cursor_target,
            frame,
            mode,
            room.as_ref().map(|(image, alpha)| (image.key, *alpha)),
        )?;
        let images = self
            .images
            .iter()
            .chain(&self.text_images)
            .chain(room.as_ref().map(|(image, _)| image))
            .cloned()
            .collect::<Vec<_>>();
        self.surface
            .as_mut()
            .unwrap()
            .render(render, &items, &images)?;
        self.surface
            .as_ref()
            .and_then(SaveLoadSurface::texture_id)
            .ok_or_else(|| io::Error::other("Settings surface retired"))
    }
    /// The plane's overlay items in submission order: parchment, windows, cursor.
    /// In 16:9 the objects carrying the wide-scale bit are squeezed so the
    /// stretched picture keeps their shape: background prims 1 and 2 by their
    /// PAF attribute, every option-window object, and the top menu's text.
    fn compose(
        &mut self,
        cursor_target: Option<[f32; 2]>,
        frame: &SettingsFrame,
        mode: DisplayMode,
        room: Option<(TextureKey, u8)>,
    ) -> io::Result<Vec<OverlayItem>> {
        let mut back = Vec::new();
        let mut sequence = 0;
        let count = self.background.evaluate(0.0, [0, 0]).primitives.len();
        for index in 0..count {
            let start = back.len();
            emit_primitive(
                &self.background,
                &self.texture,
                &mut self.images,
                &mut back,
                index,
                [0, 0],
                None,
                &mut sequence,
            )?;
            crate::camp_dynamic_draw::widen_native_primitive(
                &mut back[start..],
                mode,
                &self.background,
                index,
            );
        }
        // The deepest prims are the camp back's parchment pair (prims 0 and
        // 3, depth 1000; archive 5 member 18's geometry). Under Fit to
        // window they tile out to the page's edges as the Camp's do, and the
        // brush art over them stays centred.
        let deepest = back.iter().map(|item| item.priority).max();
        let (mut items, art): (Vec<_>, Vec<_>) = back
            .into_iter()
            .partition(|item| Some(item.priority) == deepest);
        crate::camp_menu_draw::join_turned_panels(&mut items, 0, &mut sequence);
        crate::camp_menu_draw::tile_full_screen(
            &mut items,
            0,
            crate::camp_menu_draw::TileSeam::Turn,
            &mut sequence,
        );
        items.extend(art);
        if let Some((key, alpha)) = room {
            // Over the whole background (prims at depth 1000..998), under
            // every window. The picture already has the display's aspect.
            let mut item = lycoris_render::overlay::plane_quad(
                lycoris_render::overlay::PlaneRect {
                    x: -320,
                    y: -240,
                    width: 640,
                    height: 480,
                },
                [(u32::from(alpha.min(128)) << 24) | 0x0080_8080; 4],
                Some(TextureRef {
                    key,
                    uv: [0.0, 0.0, 1.0, 1.0],
                }),
                998,
                sequence,
            );
            item.kind = lycoris_render::overlay::OverlayKind::ScriptSprite {
                points: [
                    [-320.0f64, -240.0],
                    [320.0, -240.0],
                    [-320.0, 240.0],
                    [320.0, 240.0],
                ]
                .map(|point| point.map(f64::to_bits)),
                tfx: 0,
                tcc: 1,
                filter: 3,
                alpha_fix: None,
                window: None,
            };
            items.push(item);
            sequence += 1;
        }
        if self.text_images.len() > MAX_TEXT_IMAGES {
            self.text_images.clear();
        }
        let anchors = room.and_then(|_| self.room_anchors(mode));
        for window in &frame.windows {
            let start = items.len();
            self.window(window, anchors, &mut items, &mut sequence)?;
            crate::camp_dynamic_draw::widen_plane_items(&mut items[start..], mode);
        }
        if frame.show_version
            && let Some(window) = frame
                .windows
                .last()
                .filter(|w| w.end.is_some() && w.alpha > 0)
        {
            // Use End's typeface, colour and fade. Anchor the smaller line
            // at the lower left of the 640x480 plane after widescreen scaling.
            let start = items.len();
            self.words(
                &self.top.clone(),
                self.layout.top_rows.len() + 1,
                plain_words(&self.font, crate::VERSION_LABEL),
                window.alpha,
                [0, 0],
                &mut items,
                &mut sequence,
            )?;
            let glyphs = &mut items[start..];
            crate::camp_dynamic_draw::widen_plane_items(glyphs, mode);
            let left = glyphs
                .iter()
                .map(|g| g.rect[0])
                .fold(f64::INFINITY, f64::min);
            let bottom = glyphs
                .iter()
                .map(|g| g.rect[1] + g.rect[3])
                .fold(f64::NEG_INFINITY, f64::max);
            let scale = f64::from(crate::settings_screens::VERSION_SCALE);
            for glyph in glyphs {
                let [x, y, w, h] = glyph.rect;
                glyph.rect = [
                    -308.0 + (x - left) * scale,
                    232.0 + (y - bottom) * scale,
                    w * scale,
                    h * scale,
                ];
            }
        }
        if let Some([x, y]) = cursor_target.filter(|_| room.is_none()) {
            // The target position uses the selected text x and bottom minus five.
            // The cursor's source UV, origin, scale and colours stay untouched.
            let reached = self.cursor.evaluate(0.0, [0, 0]);
            let position = reached
                .primitives
                .first()
                .and_then(|p| p.position)
                .ok_or_else(|| io::Error::other("Config cursor has no authored position"))?;
            let translate = [
                ((x - 320.0).round_ties_even() as i16).wrapping_sub(position[0]),
                ((y - 224.0).round_ties_even() as i16).wrapping_sub(position[1]),
            ];
            emit(
                &self.cursor,
                &self.texture,
                &mut self.images,
                &mut items,
                translate,
                &mut sequence,
            )?;
        }
        lycoris_render::overlay::submission_order(&mut items);
        Ok(items)
    }
    /// Title and comment anchors for Speaker Settings over the room. The
    /// window's objects are squeezed in 16:9 afterwards, so each target is
    /// unsqueezed here; the room picture itself is not squeezed.
    fn room_anchors(&self, mode: DisplayMode) -> Option<RoomAnchors> {
        let [title_x, title_y] = self.room.as_ref()?.title_point().ok().flatten()?;
        let squeeze = if mode == DisplayMode::SixteenNine {
            mode.overlay_horizontal_scale()
        } else {
            1.0
        };
        let objects = self.option.evaluate(0.0, [0, 0]).primitives;
        let at = |index: usize| -> Option<[f32; 2]> {
            let [x, y] = objects.get(index)?.position?;
            Some([f32::from(x) + 320.0, f32::from(y) + 224.0])
        };
        let anchor = |object: [f32; 2], target: [f32; 2]| -> [i16; 2] {
            let x = 320.0 + (target[0] - 320.0) / squeeze;
            [
                (x - object[0]).round() as i16,
                (target[1] - object[1]).round() as i16,
            ]
        };
        Some(RoomAnchors {
            title: anchor(
                at(0)?,
                [
                    title_x - ROOM_TITLE_HALF[0] * squeeze,
                    title_y - ROOM_TITLE_HALF[1],
                ],
            ),
        })
    }
    /// One window: the top menu's or an option window's objects, at the alpha
    /// their open/exit animations have reached. Speaker Settings over the room
    /// shows no rows: the cursor points at the speaker and the comment names it.
    fn window(
        &mut self,
        window: &FrameWindow,
        anchors: Option<RoomAnchors>,
        items: &mut Vec<OverlayItem>,
        sequence: &mut u32,
    ) -> io::Result<()> {
        if window.alpha == 0 {
            return Ok(());
        }
        let fade = |alpha: u32| (alpha * u32::from(window.alpha.min(128)) / 128) as u8;
        let option = window.kind == WindowKind::Option;
        let room = anchors.filter(|_| option && window.room.is_some());
        let plate = if option {
            self.option.clone()
        } else {
            self.top.clone()
        };
        if option && room.is_none() {
            // Object 17: the faint blob behind the comment (alpha 18 open).
            emit_primitive(
                &plate,
                &self.texture,
                &mut self.images,
                items,
                16,
                [0, 0],
                Some(fade(18)),
                sequence,
            )?;
        }
        // Mods' rows stand further left than the window's own (row_shift).
        let shift = window.row_shift as i16;
        if option {
            // Objects 11..15: the stored value's brush underline.
            for (row, alpha) in window
                .markers
                .iter()
                .enumerate()
                .take(window.rows.len().min(OPTION_ROWS))
                .filter(|_| room.is_none())
            {
                if *alpha > 0 {
                    emit_primitive(
                        &plate,
                        &self.texture,
                        &mut self.images,
                        items,
                        10 + row,
                        [shift, 0],
                        Some(fade(u32::from(*alpha))),
                        sequence,
                    )?;
                }
            }
        }
        self.text(
            &plate,
            0,
            &window.title,
            fade(128),
            room.map_or([0, 0], |room| room.title),
            false,
            items,
            sequence,
        )?;
        let limit = if room.is_some() {
            0
        } else if option {
            OPTION_ROWS
        } else {
            self.layout.top_slots()
        };
        for (row, entry) in window.rows.iter().take(limit).enumerate() {
            let alpha = fade(if entry.dim { 56 } else { 128 });
            self.text(
                &plate,
                1 + row,
                &entry.text,
                alpha,
                [shift, 0],
                false,
                items,
                sequence,
            )?;
            if let Some(value) = &entry.value {
                self.text(
                    &plate,
                    1 + row,
                    &ScreenText::Plain(value.clone()),
                    alpha,
                    [(window.value_offset as i16).saturating_add(shift), 0],
                    false,
                    items,
                    sequence,
                )?;
            }
        }
        // Rows beyond the visible ones: SJIS triangles by the edge rows.
        let shown = window.rows.len().min(limit);
        for (more, row, code) in [
            (window.more[0], 0, 0xA381u16),
            (window.more[1], shown.saturating_sub(1), 0xA581),
        ] {
            if more && let Some(word) = self.font.glyph_for_shift_jis(code) {
                self.words(
                    &plate,
                    1 + row,
                    vec![word],
                    fade(128),
                    [shift - 26, 0],
                    items,
                    sequence,
                )?;
            }
        }
        if option {
            if let Some(comment) = window.comment.as_ref().filter(|_| room.is_none()) {
                self.text(&plate, 7, comment, fade(128), [0, 0], true, items, sequence)?;
            }
        } else if let Some(end) = &window.end {
            self.text(
                &plate,
                self.layout.top_rows.len() + 1,
                end,
                fade(128),
                [0, 0],
                false,
                items,
                sequence,
            )?;
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        plate: &paf::Paf,
        index: usize,
        text: &ScreenText,
        alpha: u8,
        anchor: [i16; 2],
        comment: bool,
        items: &mut Vec<OverlayItem>,
        sequence: &mut u32,
    ) -> io::Result<()> {
        if alpha == 0 {
            return Ok(());
        }
        if let ScreenText::Packet(packet) = text
            && let Some(asset) = self.messages.get(packet).cloned()
        {
            // Camp message text keeps the PAF colour.
            let pose = text_pose(plate, index, alpha);
            let Some(scale) = pose_scale(&pose, index) else {
                return Ok(());
            };
            let style = crate::item_window_draw::camp_text_style(scale);
            let metrics = SpacingTable::new(&self.font);
            let mut laid = MessagePacket::parse(0, &asset.packet, style, MAX_TOKENS)?
                .simple_page_with_style([0; 2], style, &metrics);
            if comment {
                lycoris_engine::message::camp_windows::change_lines_pitch(
                    &mut laid,
                    COMMENT_PITCH as i32,
                );
            }
            let key = text_key(&(*packet, index, scale.map(f32::to_bits)));
            return self.draw(
                &pose,
                index,
                laid,
                asset.local_tiles.as_deref(),
                key,
                anchor,
                items,
                sequence,
            );
        }
        // A character's name in the disc's own spelling and font.
        if let ScreenText::Name { character, .. } = text
            && !comment
            && self.names(*character)
        {
            let words = self
                .roster
                .as_ref()
                .map(|roster| roster.words(*character))
                .unwrap_or_default();
            return self.words(plate, index, words, alpha, anchor, items, sequence);
        }
        if self.host_words() {
            return Ok(());
        }
        let words = plain_words(&self.font, text.english());
        if !comment {
            return self.words(plate, index, words, alpha, anchor, items, sequence);
        }
        let pose = text_pose(plate, index, alpha);
        let Some(scale) = pose_scale(&pose, index) else {
            return Ok(());
        };
        let style = crate::item_window_draw::camp_text_style(scale);
        let metrics = SpacingTable::new(&self.font);
        let width = |words: &[u16]| -> io::Result<i32> {
            Ok(crate::item_window_draw::lay_words(words, style, &metrics)?.extent[0])
        };
        // Comments wrap at word boundaries into the comment's lines.
        let mut lines: Vec<Vec<u16>> = Vec::new();
        for paragraph in text.english().split('\n') {
            let mut line: Vec<u16> = Vec::new();
            for word in paragraph.split(' ').filter(|word| !word.is_empty()) {
                let word = plain_words(&self.font, word);
                let mut candidate = line.clone();
                if !candidate.is_empty() {
                    candidate.push(1);
                }
                candidate.extend_from_slice(&word);
                if !line.is_empty() && width(&candidate)? > COMMENT_WIDTH {
                    lines.push(std::mem::replace(&mut line, word));
                } else {
                    line = candidate;
                }
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        for (number, line) in lines.into_iter().take(COMMENT_LINES).enumerate() {
            let at = [
                anchor[0],
                anchor[1] + (number as f32 * COMMENT_PITCH) as i16,
            ];
            self.words(plate, index, line, alpha, at, items, sequence)?;
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn words(
        &mut self,
        plate: &paf::Paf,
        index: usize,
        words: Vec<u16>,
        alpha: u8,
        anchor: [i16; 2],
        items: &mut Vec<OverlayItem>,
        sequence: &mut u32,
    ) -> io::Result<()> {
        if words.is_empty() {
            return Ok(());
        }
        let pose = text_pose(plate, index, alpha);
        let Some(scale) = pose_scale(&pose, index) else {
            return Ok(());
        };
        let metrics = SpacingTable::new(&self.font);
        let laid = crate::item_window_draw::lay_words(
            &words,
            crate::item_window_draw::camp_text_style(scale),
            &metrics,
        )?;
        let key = text_key(&(&words, scale.map(f32::to_bits)));
        self.draw(&pose, index, laid, None, key, anchor, items, sequence)
    }
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        pose: &paf::Paf,
        index: usize,
        laid: LaidPage,
        local: Option<&lycoris_formats::font::TilePage>,
        key: u64,
        anchor: [i16; 2],
        items: &mut Vec<OverlayItem>,
        sequence: &mut u32,
    ) -> io::Result<()> {
        let mut diagnostics = Vec::new();
        let raster = self
            .glyphs
            .as_deref()
            .and_then(crate::live_message::OverlayAssets::glyph_raster);
        // Pad glyphs keep their own colours; the rest take the object's.
        let mut laid = laid;
        let message_colour = if laid
            .lines
            .iter()
            .any(|line| line.glyphs.iter().any(|glyph| is_pad_word(glyph.word)))
            && let Some(object) = crate::item_window_draw::primitives(pose)
                .get(index)
                .map(|primitive| primitive.colour)
        {
            for glyph in laid.lines.iter_mut().flat_map(|line| &mut line.glyphs) {
                glyph.colour = if is_pad_word(glyph.word) {
                    NEUTRAL_COLOUR
                } else {
                    object
                };
            }
            Some(NEUTRAL_COLOUR)
        } else {
            None
        };
        crate::camp_dynamic_draw::draw_laid_with_local(
            items,
            &mut self.text_images,
            &self.font,
            local,
            raster.as_ref(),
            pose,
            index,
            anchor,
            laid,
            key,
            message_colour,
            crate::item_window_draw::camp_text_bank(),
            sequence,
            &mut diagnostics,
        )?;
        Ok(())
    }
    pub(crate) fn bitmap_text(&mut self, ctx: &egui::Context) -> &BitmapText {
        let (build, font, glyphs) = (&mut self.text_build, &self.font, &self.glyphs);
        self.text.get_or_insert_with(|| {
            // Waits only if the worker hasn't finished; without one, builds here.
            let image = build
                .take()
                .and_then(|build| build.join().ok())
                .unwrap_or_else(|| {
                    let raster = glyphs
                        .as_deref()
                        .and_then(crate::live_message::OverlayAssets::glyph_raster);
                    BitmapText::build(font, raster.as_ref(), self.japanese.as_deref())
                });
            BitmapText::upload(ctx, image, self.japanese.is_some())
        })
    }
    /// Draw the pad glyph `word` in a cell `height` tall at `position`, in its
    /// own colours. `false` when the font has no such glyph.
    pub(crate) fn paint_pad_glyph(
        &mut self,
        painter: &egui::Painter,
        position: egui::Pos2,
        word: u16,
        height: f32,
        alpha: u8,
    ) -> bool {
        self.paint_pad_glyph_wide(painter, position, word, height, None, alpha)
    }
    /// [`Self::paint_pad_glyph`] with the cell drawn `width` wide.
    pub(crate) fn paint_pad_glyph_wide(
        &mut self,
        painter: &egui::Painter,
        position: egui::Pos2,
        word: u16,
        height: f32,
        width: Option<f32>,
        alpha: u8,
    ) -> bool {
        let Some(index) = word
            .checked_sub(PAD_GLYPH_FIRST)
            .filter(|index| *index < PAD_GLYPH_COUNT)
        else {
            return false;
        };
        let font = &self.font;
        let (texture, inks) = pad_glyph_sheet(&mut self.pad_glyphs, font, painter.ctx());
        if inks[usize::from(index)].is_none() {
            return false;
        }
        let step = 1.0 / f32::from(PAD_GLYPH_COUNT);
        // Cells draw at half width, as the English text's do, unless the
        // caller names a width.
        let width = width.unwrap_or(if font.fixed_pitch() {
            height
        } else {
            height * 0.5
        });
        painter.image(
            texture.id(),
            egui::Rect::from_min_size(position, egui::vec2(width, height)),
            egui::Rect::from_min_max(
                egui::pos2(f32::from(index) * step, 0.0),
                egui::pos2(f32::from(index + 1) * step, 1.0),
            ),
            egui::Color32::from_white_alpha(alpha),
        );
        true
    }
    /// The texel bounds `[left, top, right, bottom]` of the ink of the pad
    /// glyph `word` in its 32-texel cell, or `None` when the font has none.
    pub(crate) fn pad_glyph_ink(&mut self, ctx: &egui::Context, word: u16) -> Option<[usize; 4]> {
        let index = word
            .checked_sub(PAD_GLYPH_FIRST)
            .filter(|index| *index < PAD_GLYPH_COUNT)?;
        pad_glyph_sheet(&mut self.pad_glyphs, &self.font, ctx).1[usize::from(index)]
    }
    /// The save/load wait marker's running figure, or `None` when the disc's
    /// art could not be drawn.
    pub(crate) fn wait_runner(&mut self, ctx: &egui::Context) -> Option<WaitRunnerArt> {
        let runner = self.runner.as_ref()?;
        if self.runner_textures.is_empty() {
            let pictures = runner
                .poses
                .iter()
                .map(|(_, picture)| picture)
                .chain([&runner.end]);
            for (index, picture) in pictures.enumerate() {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [picture.width as usize, picture.height as usize],
                    &picture.rgba,
                );
                self.runner_textures.push(ctx.load_texture(
                    format!("event-skip-runner-{index}"),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        let ids = self.runner_textures.iter().map(egui::TextureHandle::id);
        let mut ids = ids.collect::<Vec<_>>();
        let end = ids.pop()?;
        Some(WaitRunnerArt {
            area: runner.area.map(|value| value as f32),
            poses: runner
                .poses
                .iter()
                .map(|(clock, _)| *clock)
                .zip(ids)
                .collect(),
            period: runner.period,
            step: runner.step,
            end,
        })
    }
    /// The width a glyph cell `height` tall is drawn at.
    pub(crate) fn glyph_cell_width(&self, height: f32) -> f32 {
        if self.font.fixed_pitch() {
            height
        } else {
            height * 0.5
        }
    }
    /// The font's glyph for the Shift-JIS `code` (low byte first) and its
    /// ink's texel columns, made when first asked for.
    fn symbol(
        &mut self,
        ctx: &egui::Context,
        code: u16,
    ) -> Option<&(egui::TextureHandle, [usize; 2])> {
        let font = &self.font;
        self.symbols
            .entry(code)
            .or_insert_with(|| {
                let image = bitmap_glyph(font, font.glyph_for_shift_jis(code)?)?;
                let ink = ink_bounds(&image.pixels)?;
                let pixels = image
                    .pixels
                    .iter()
                    .take(32 * 32)
                    .map(|pixel| {
                        egui::Color32::from_rgba_unmultiplied(
                            pixel[0], pixel[1], pixel[2], pixel[3],
                        )
                    })
                    .collect::<Vec<_>>();
                if pixels.len() != 32 * 32 {
                    return None;
                }
                let texture = ctx.load_texture(
                    format!("native-settings-symbol-{code:04x}"),
                    egui::ColorImage::new([32, 32], pixels),
                    egui::TextureOptions::LINEAR,
                );
                Some((texture, [ink[0], ink[2]]))
            })
            .as_ref()
    }
    /// The width the ink of the glyph for `code` takes in a cell `height`
    /// tall, or `None` when the font has no such glyph.
    pub(crate) fn symbol_width(
        &mut self,
        ctx: &egui::Context,
        code: u16,
        height: f32,
    ) -> Option<f32> {
        let texel = self.glyph_cell_width(height) / 32.0;
        self.symbol(ctx, code)
            .map(|(_, ink)| (ink[1] - ink[0]) as f32 * texel)
    }
    /// Draw the ink of the glyph for `code` in a cell `height` tall with its
    /// left edge at `position`, tinted `tint`. `false` when the font has no
    /// such glyph.
    pub(crate) fn paint_symbol_wide(
        &mut self,
        painter: &egui::Painter,
        position: egui::Pos2,
        code: u16,
        height: f32,
        cell_width: f32,
        tint: egui::Color32,
    ) -> bool {
        let texel = cell_width / 32.0;
        let Some((texture, ink)) = self.symbol(painter.ctx(), code) else {
            return false;
        };
        painter.image(
            texture.id(),
            egui::Rect::from_min_size(
                position,
                egui::vec2((ink[1] - ink[0]) as f32 * texel, height),
            ),
            egui::Rect::from_min_max(
                egui::pos2(ink[0] as f32 / 32.0, 0.0),
                egui::pos2(ink[1] as f32 / 32.0, 1.0),
            ),
            tint,
        );
        true
    }
    pub(crate) fn retire(&mut self, render: &egui_wgpu::RenderState) {
        if let Some(mut surface) = self.surface.take() {
            surface.retire(render);
        }
    }
}

/// The window's pool at its open pose, with one text object's alpha set.
/// Row objects as authored: the top menu is title, rows, then End last
/// (8 primitives on the USA disc, more on a modded one); option rows are
/// objects 2..6.
fn menu_layout(top: &paf::Paf, option: &paf::Paf) -> MenuLayout {
    let at = |plate: &paf::Paf| -> Vec<Option<[f32; 2]>> {
        plate
            .evaluate(0.0, [0, 0])
            .primitives
            .iter()
            .map(|primitive| {
                primitive
                    .position
                    .map(|[x, y]| [f32::from(x) + 320.0, f32::from(y) + 224.0])
            })
            .collect()
    };
    let mut layout = MenuLayout::default();
    let boxes = |plate: &paf::Paf| -> Vec<f32> {
        crate::item_window_draw::primitives(plate)
            .iter()
            .map(|primitive| 32.0 * primitive.scale[1])
            .collect()
    };
    layout.top_boxes = boxes(top);
    layout.option_boxes = boxes(option);
    let top = at(top);
    if let Some(Some(title)) = top.first() {
        layout.top_title = *title;
    }
    let option_objects = at(option);
    if let Some(Some(title)) = option_objects.first() {
        layout.option_title = *title;
    }
    if let Some(Some(comment)) = option_objects.get(7) {
        layout.comment_at = *comment;
    }
    if top.len() >= 3
        && let Some(rows) = top[1..top.len() - 1]
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
        && let Some(end) = top[top.len() - 1]
    {
        layout.top_rows = rows;
        layout.end_at = end;
    }
    if let Some(rows) = at(option)
        .get(1..=OPTION_ROWS)
        .and_then(|rows| rows.iter().copied().collect::<Option<Vec<_>>>())
    {
        layout.option_rows = rows;
    }
    layout
}
fn text_pose(plate: &paf::Paf, index: usize, alpha: u8) -> paf::Paf {
    let mut pool = plate.evaluate(0.0, [0, 0]);
    if let Some(colours) = pool
        .primitives
        .get_mut(index)
        .and_then(|primitive| primitive.colours.as_mut())
    {
        for colour in colours {
            *colour = (*colour & 0x00FF_FFFF) | (u32::from(alpha.min(128)) << 24);
        }
    }
    pool.snapshot()
}
fn pose_scale(pose: &paf::Paf, index: usize) -> Option<[f32; 2]> {
    crate::item_window_draw::primitives(pose)
        .get(index)
        .map(|primitive| primitive.scale)
}
fn text_key(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    TEXT_KEY | ((hasher.finish() & 0xFFFF_FFFF) << 8)
}
/// Built-in text in the source font's Latin glyphs; `01` is a space.
fn plain_words(font: &Font, text: &str) -> Vec<u16> {
    text.chars()
        .filter_map(|ch| match ch {
            ' ' => Some(1),
            ch if ch.is_ascii_graphic() => source_word(font, ch as u8),
            _ => pad_word(font, ch),
        })
        .collect()
}

fn is_pad_word(word: u16) -> bool {
    (PAD_GLYPH_FIRST..PAD_GLYPH_FIRST + PAD_GLYPH_COUNT).contains(&word)
}

/// Both Settings renderers use the font's controller art when available.
/// The corresponding Shift-JIS symbols are the fallback on a partial font.
fn pad_word(font: &Font, ch: char) -> Option<u16> {
    let (index, symbol) = match ch {
        '○' => (0, 0x9B81),
        '×' => (1, 0x7E81),
        '□' => (2, 0xA081),
        '△' => (3, 0xA281),
        _ => return None,
    };
    let word = PAD_GLYPH_FIRST + index;
    font.glyph_tile(word, 1)
        .map(|_| word)
        .or_else(|| font.glyph_for_shift_jis(symbol))
}

fn emit(
    plate: &paf::Paf,
    texture: &paf::TexturePageImage,
    images: &mut Vec<OverlayImage>,
    items: &mut Vec<OverlayItem>,
    translate: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let count = plate.evaluate(0.0, [0, 0]).primitives.len();
    for index in 0..count {
        emit_primitive(
            plate, texture, images, items, index, translate, None, sequence,
        )?;
    }
    Ok(())
}

/// One textured primitive; `alpha` replaces its authored corner alpha.
#[allow(clippy::too_many_arguments)]
fn emit_primitive(
    plate: &paf::Paf,
    texture: &paf::TexturePageImage,
    images: &mut Vec<OverlayImage>,
    items: &mut Vec<OverlayItem>,
    index: usize,
    translate: [i16; 2],
    alpha: Option<u8>,
    sequence: &mut u32,
) -> io::Result<()> {
    let evaluated = plate.evaluate(0.0, [0, 0]);
    let Some(primitive) = evaluated.primitives.get(index) else {
        return Ok(());
    };
    let Some(word) = primitive.page() else {
        return Ok(());
    };
    let slot = word.texture_slot(0, CONFIG_TEXTURE_SLOT);
    if slot != CONFIG_TEXTURE_SLOT {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Config PAF uses unowned texture slot {slot}"),
        ));
    }
    let binding = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: 0xC53A_0000_0000_0000
            | (u64::from(binding.clut_block) << 16)
            | (u64::from(binding.psm) << 8)
            | u64::from(binding.csa),
        revision: 1,
    };
    let dimensions = if let Some(image) = images.iter().find(|image| image.key == key) {
        image.dimensions
    } else {
        let rgba = texture.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let dimensions = rgba.dimensions;
        images.push(OverlayImage::new(key, &rgba)?);
        dimensions
    };
    let mut overrides = vec![
        paf_draw::PrimitiveOverride {
            hide: true,
            ..Default::default()
        };
        evaluated.primitives.len()
    ];
    overrides[index] = paf_draw::PrimitiveOverride {
        show: true,
        page: Some(paf_draw::PageRef { key, dimensions }),
        corner_colours: alpha.and_then(|alpha| {
            primitive.colours.map(|corners| {
                corners.map(|colour| (colour & 0x00FF_FFFF) | (u32::from(alpha.min(128)) << 24))
            })
        }),
        ..Default::default()
    };
    let draw = paf_draw::SequenceDraw {
        paf: plate,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        priority: primitive
            .depth
            .and_then(|depth| u16::try_from(depth).ok())
            .unwrap_or(995),
        colour: None,
        scale: None,
        translate,
    };
    let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &overrides)?;
    *sequence = paf_draw::next_sequence(*sequence, &composed);
    items.extend(composed.items);
    Ok(())
}

struct BitmapGlyph {
    pad: bool,
    uv: egui::Rect,
    advance: f32,
    size: [f32; 2],
    offset: [f32; 2],
    ink: egui::Rect,
}
impl BitmapGlyph {
    fn tint(&self, colour: egui::Color32) -> egui::Color32 {
        if self.pad {
            egui::Color32::from_white_alpha(colour.a())
        } else {
            colour
        }
    }
}
pub(crate) struct BitmapText {
    texture: egui::TextureHandle,
    glyphs: BTreeMap<char, BitmapGlyph>,
    japanese: bool,
}
/// A text atlas before upload.
struct BitmapTextImage {
    name: &'static str,
    size: [usize; 2],
    pixels: Vec<egui::Color32>,
    glyphs: BTreeMap<char, BitmapGlyph>,
}
impl BitmapText {
    fn upload(ctx: &egui::Context, image: BitmapTextImage, japanese: bool) -> Self {
        let texture = ctx.load_texture(
            image.name,
            egui::ColorImage::new(image.size, image.pixels),
            egui::TextureOptions::LINEAR,
        );
        Self {
            texture,
            glyphs: image.glyphs,
            japanese,
        }
    }
    fn build(
        font: &Font,
        raster: Option<&crate::live_message::GlyphRaster<'_>>,
        jp: Option<&JapaneseGlyphs>,
    ) -> BitmapTextImage {
        // Smooth: the Tekton cells the game's own text uses, in the camp
        // text colours. A font that cannot supply them leaves the disc's.
        if let Some(raster) = raster.filter(|_| !font.fixed_pitch()) {
            match Self::build_outline(font, raster) {
                Ok(text) => return text,
                Err(error) => eprintln!("settings.text-font: Smooth text unavailable: {error}"),
            }
        } else if !font.fixed_pitch() && crate::upscaled::active().is_some() {
            // With upscaled textures the disc's own glyphs are redrawn sharp.
            match Self::build_fields(font) {
                Ok(text) => return text,
                Err(error) => eprintln!("settings.text-font: sharp text unavailable: {error}"),
            }
        }
        let mut cells: Vec<_> = (b'!'..=b'~')
            .filter_map(|byte| {
                let ch = char::from(byte);
                jp.and_then(|glyphs| glyphs.word(ch))
                    .or_else(|| source_word(font, byte))
                    .map(|word| (ch, word))
            })
            .collect();
        if let Some(jp) = jp {
            cells.extend(
                jp.chars()
                    .filter(|(ch, _)| !ch.is_ascii())
                    .map(|(ch, word)| (ch, pad_word(font, ch).unwrap_or(word))),
            );
        }
        let columns = if jp.is_some() { 32 } else { 16 };
        let (width, height) = (columns * 32, cells.len().div_ceil(columns).max(1) * 32);
        let mut pixels = vec![egui::Color32::TRANSPARENT; width * height];
        let mut glyphs = BTreeMap::new();
        // The Japanese Latin tiles are square, with taller ink and no
        // spacing table. Keep their source shapes while fitting the same
        // authored English cap height/baseline as the USA config font.
        let japanese = font.fixed_pitch();
        let (tile_height, tile_width, baseline) = if japanese {
            let bounds = source_word(font, b'H')
                .and_then(|word| bitmap_glyph(font, word))
                .and_then(|image| ink_bounds(&image.pixels));
            let (top, cap_height) =
                bounds.map_or((5.0, 25.0), |b| (b[1] as f32, (b[3] - b[1]) as f32));
            let scale = 18.0 / cap_height.max(1.0);
            (scale, 28.0 / 32.0 * scale, (8.0 - top * scale) / 32.0)
        } else {
            (1.0, 0.5, 0.0)
        };
        for (index, (ch, word)) in cells.into_iter().enumerate() {
            let image = match jp {
                Some(jp) => jp.glyph_image(font, word),
                None => bitmap_glyph(font, word),
            };
            let Some(rgba) = image else {
                continue;
            };
            let Some(ink) = ink_bounds(&rgba.pixels) else {
                continue;
            };
            let left = index % columns * 32;
            let top = index / columns * 32;
            for y in 0..32 {
                for x in 0..32 {
                    let pixel = rgba.pixels[y * 32 + x];
                    pixels[(top + y) * width + left + x] = egui::Color32::from_rgba_unmultiplied(
                        pixel[0], pixel[1], pixel[2], pixel[3],
                    );
                }
            }
            let pad = is_pad_word(word);
            let (bounds, advance, size, offset) = if pad {
                ([0, 0, 32, 32], 1.0, [1.0, 1.0], [0.0, 0.0])
            } else if japanese && !ch.is_ascii() {
                // Preserve the bearings of narrow marks and small kana.
                ([0, 0, 32, 32], 28.0 / 32.0, [1.0, 1.0], [0.0, 0.0])
            } else if japanese {
                let width = (ink[2] - ink[0]) as f32;
                let height = (ink[3] - ink[1]) as f32;
                (
                    ink,
                    (width + 2.0) / 32.0 * tile_width,
                    [width / 32.0 * tile_width, height / 32.0 * tile_height],
                    [0.0, baseline + ink[1] as f32 / 32.0 * tile_height],
                )
            } else {
                let Some(slot) = font.resolve(word, 1) else {
                    continue;
                };
                let advance = font
                    .spacing_byte(slot.page, slot.half, slot.index)
                    .map(|n| f32::from(n) / 32.0)
                    .unwrap_or((ink[2] + 1).min(32) as f32 / 32.0);
                (
                    [0, 0, 32, 32],
                    advance * tile_width,
                    [tile_width, tile_height],
                    [0.0, 0.0],
                )
            };
            glyphs.insert(
                ch,
                BitmapGlyph {
                    pad,
                    uv: egui::Rect::from_min_max(
                        egui::pos2(
                            (left + bounds[0]) as f32 / width as f32,
                            (top + bounds[1]) as f32 / height as f32,
                        ),
                        egui::pos2(
                            (left + bounds[2]) as f32 / width as f32,
                            (top + bounds[3]) as f32 / height as f32,
                        ),
                    ),
                    advance,
                    size,
                    offset,
                    ink: if japanese {
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]))
                    } else {
                        egui::Rect::from_min_max(
                            egui::pos2(
                                ink[0] as f32 / 32.0 * tile_width,
                                ink[1] as f32 / 32.0 * tile_height,
                            ),
                            egui::pos2(
                                ink[2] as f32 / 32.0 * tile_width,
                                ink[3] as f32 / 32.0 * tile_height,
                            ),
                        )
                    },
                },
            );
        }
        BitmapTextImage {
            name: "native-settings-source",
            size: [width, height],
            pixels,
            glyphs,
        }
    }
    /// The English path's layout (whole cells at half width, the source
    /// spacing table's advances) with the raster's colour cells in place of
    /// the 32-texel tiles, `cell_scale` times finer.
    fn build_outline(
        font: &Font,
        raster: &crate::live_message::GlyphRaster<'_>,
    ) -> io::Result<BitmapTextImage> {
        use lycoris_render::font_glyphs::{AtlasRequest, CellFormat, font_page_atlas_scaled};
        Self::build_cells(
            font,
            raster.cell_scale,
            "native-settings-smooth-latin",
            |tiles, clut, bank, index| {
                let request = AtlasRequest {
                    bank,
                    first: index,
                    count: 1,
                    columns: 1,
                    key: TextureKey { id: 0, revision: 0 },
                    cell_scale: raster.cell_scale,
                    format: CellFormat::Colour,
                };
                // Locked per glyph: the game's own text shares this font.
                let mut outline = raster
                    .font
                    .lock()
                    .map_err(|_| io::Error::other("the Smooth font's lock was poisoned"))?;
                let (cell, _) = font_page_atlas_scaled(tiles, clut, &request, Some(&mut outline))?;
                Ok(cell.pixels.to_vec())
            },
        )
    }
    /// The same layout with the disc's own glyphs redrawn from their
    /// distance fields, as the game's text is with upscaled textures. A tile
    /// with no fill keeps its texels, enlarged.
    fn build_fields(font: &Font) -> io::Result<BitmapTextImage> {
        use lycoris_render::font_glyphs::{BankPalette, tile_colour_cell};
        /// Texels per cell unit: the settings text is drawn large.
        const SCALE: [u32; 2] = [4, 8];
        Self::build_cells(
            font,
            SCALE,
            "native-settings-sharp-latin",
            |tiles, clut, bank, index| {
                let palette = BankPalette::from_clut(clut, bank)?;
                if let Some(cell) = tiles
                    .tile(index)
                    .and_then(|tile| tile_colour_cell(tile, SCALE, palette))
                {
                    return Ok(cell);
                }
                let tile = tiles.image(
                    index,
                    clut,
                    bank,
                    lycoris_formats::fis::AlphaScale::GsStored,
                )?;
                let (across, down) = (SCALE[0] as usize, SCALE[1] as usize);
                Ok((0..32 * down)
                    .flat_map(|y| (0..32 * across).map(move |x| (x / across, y / down)))
                    .map(|(x, y)| tile.pixels[y * 32 + x])
                    .collect())
            },
        )
    }
    /// The English path's layout with one cell a glyph from `cell_of`, which
    /// is given the glyph's page, the font's colours, its bank and its tile.
    fn build_cells(
        font: &Font,
        cell_scale: [u32; 2],
        name: &'static str,
        cell_of: impl Fn(
            &lycoris_formats::font::TilePage,
            &lycoris_formats::font::Clut,
            usize,
            usize,
        ) -> io::Result<Vec<[u8; 4]>>,
    ) -> io::Result<BitmapTextImage> {
        const COLUMNS: usize = 16;
        const ROWS: usize = 6;
        let clut = font
            .clut()
            .ok_or_else(|| io::Error::other("the source font carries no CLUT"))?;
        let [across, down] = cell_scale;
        let (cell_w, cell_h) = (32 * across as usize, 32 * down as usize);
        let (width, height) = (COLUMNS * cell_w, ROWS * cell_h);
        let mut pixels = vec![egui::Color32::TRANSPARENT; width * height];
        let mut glyphs = BTreeMap::new();
        for (index, byte) in (b'!'..=b'~').enumerate() {
            let Some(word) = source_word(font, byte) else {
                continue;
            };
            let Some(slot) = font.resolve(word, 1) else {
                continue;
            };
            let Some(tiles) = font.page(slot.page, slot.half) else {
                continue;
            };
            let bank = lycoris_formats::font::glyph_clut_bank(
                slot,
                crate::item_window_draw::camp_text_bank(),
            );
            let cell = cell_of(tiles, clut, bank, slot.index)?;
            if cell.len() != cell_w * cell_h {
                return Err(io::Error::other("a glyph cell has the wrong size"));
            }
            let mut ink = [cell_w, cell_h, 0, 0];
            let left = index % COLUMNS * cell_w;
            let top = index / COLUMNS * cell_h;
            for y in 0..cell_h {
                for x in 0..cell_w {
                    let [r, g, b, a] = cell[y * cell_w + x];
                    // GS alpha: 0x80 is opaque.
                    let alpha = (u16::from(a) * 255 / 128).min(255) as u8;
                    if alpha != 0 {
                        ink = [
                            ink[0].min(x),
                            ink[1].min(y),
                            ink[2].max(x + 1),
                            ink[3].max(y + 1),
                        ];
                    }
                    pixels[(top + y) * width + left + x] =
                        egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
                }
            }
            if ink[2] <= ink[0] {
                continue;
            }
            let (tile_width, tile_height) = (0.5, 1.0);
            let advance = font
                .spacing_byte(slot.page, slot.half, slot.index)
                .map(|n| f32::from(n) / 32.0)
                .unwrap_or((ink[2] as f32 / across as f32 + 1.0).min(32.0) / 32.0);
            glyphs.insert(
                char::from(byte),
                BitmapGlyph {
                    pad: false,
                    uv: egui::Rect::from_min_max(
                        egui::pos2(left as f32 / width as f32, top as f32 / height as f32),
                        egui::pos2(
                            (left + cell_w) as f32 / width as f32,
                            (top + cell_h) as f32 / height as f32,
                        ),
                    ),
                    advance: advance * tile_width,
                    size: [tile_width, tile_height],
                    offset: [0.0, 0.0],
                    ink: egui::Rect::from_min_max(
                        egui::pos2(
                            ink[0] as f32 / cell_w as f32 * tile_width,
                            ink[1] as f32 / cell_h as f32 * tile_height,
                        ),
                        egui::pos2(
                            ink[2] as f32 / cell_w as f32 * tile_width,
                            ink[3] as f32 / cell_h as f32 * tile_height,
                        ),
                    ),
                },
            );
        }
        Ok(BitmapTextImage {
            name,
            size: [width, height],
            pixels,
            glyphs,
        })
    }
    fn supported(&self, text: &str) -> bool {
        text.chars()
            .all(|ch| ch == ' ' || self.glyphs.contains_key(&ch))
    }
    // Fit translated headings to their original column. Keep a minimum
    // legible size for arbitrary names, then use the usual ellipsis.
    fn fit_height(&self, text: &str, height: f32, width: f32) -> f32 {
        if !self.japanese {
            return height;
        }
        let length = self.width(text, height);
        if length > width && length > 0.0 {
            height * (width / length).max(0.62)
        } else {
            height
        }
    }
    pub(crate) fn width(&self, text: &str, height: f32) -> f32 {
        text.chars()
            .map(|ch| {
                if ch == ' ' {
                    height * 0.25
                } else {
                    self.glyphs
                        .get(&ch)
                        .map_or(height * 0.33, |glyph| glyph.advance * height)
                }
            })
            .sum()
    }
    fn truncate(&self, text: &str, height: f32, max_width: f32) -> String {
        if self.width(text, height) <= max_width + 0.01 {
            return text.into();
        }
        let suffix = "...";
        let budget = max_width - self.width(suffix, height);
        let mut result = String::new();
        for ch in text.chars() {
            let next = format!("{result}{ch}");
            if self.width(&next, height) > budget {
                break;
            }
            result.push(ch);
        }
        result.push_str(suffix);
        result
    }
    pub(crate) fn measure(
        &self,
        painter: &egui::Painter,
        text: &str,
        height: f32,
        max_width: f32,
    ) -> egui::Rect {
        if !self.supported(text) {
            return fallback_measure(painter, text, height, max_width);
        }
        let height = self.fit_height(text, height, max_width);
        let mut bounds = egui::Rect::NOTHING;
        let mut x = 0.0;
        for ch in self.truncate(text, height, max_width).chars() {
            if ch == ' ' {
                x += height * 0.25;
                continue;
            }
            if let Some(glyph) = self.glyphs.get(&ch) {
                let origin = egui::vec2(x + glyph.offset[0] * height, glyph.offset[1] * height);
                bounds = bounds.union(egui::Rect::from_min_max(
                    egui::pos2(glyph.ink.min.x * height, glyph.ink.min.y * height) + origin,
                    egui::pos2(glyph.ink.max.x * height, glyph.ink.max.y * height) + origin,
                ));
                x += glyph.advance * height;
            }
        }
        if bounds.is_positive() {
            bounds
        } else {
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::ZERO)
        }
    }
    pub(crate) fn paint(
        &self,
        painter: &egui::Painter,
        position: egui::Pos2,
        text: &str,
        height: f32,
        max_width: f32,
        colour: egui::Color32,
    ) -> egui::Rect {
        if !self.supported(text) {
            return fallback_text(painter, position, text, height, max_width, colour, false);
        }
        let bounds = self
            .measure(painter, text, height, max_width)
            .translate(position.to_vec2());
        let height = self.fit_height(text, height, max_width);
        let text = self.truncate(text, height, max_width);
        let mut x = position.x;
        for ch in text.chars() {
            if ch == ' ' {
                x += height * 0.25;
                continue;
            }
            if let Some(glyph) = self.glyphs.get(&ch) {
                painter.image(
                    self.texture.id(),
                    egui::Rect::from_min_size(
                        egui::pos2(
                            x + glyph.offset[0] * height,
                            position.y + glyph.offset[1] * height,
                        ),
                        egui::vec2(height * glyph.size[0], height * glyph.size[1]),
                    ),
                    glyph.uv,
                    glyph.tint(colour),
                );
                x += glyph.advance * height;
            }
        }
        bounds
    }
    /// Break Japanese at character boundaries, keeping closing marks with
    /// the preceding character and short Latin words and numbers together.
    fn japanese_lines<'a>(&self, text: &'a str, height: f32, width: f32) -> Vec<&'a str> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut rest = paragraph.trim();
            while !rest.is_empty() {
                let mut used = 0.0;
                let mut end = rest.len();
                let mut boundary = 0;
                let mut prev = ' ';
                for (i, ch) in rest.char_indices() {
                    if !("、。！？）」』・ー：".contains(ch)
                        || "（「『".contains(prev)
                        || prev.is_ascii_alphanumeric() && ch.is_ascii_alphanumeric())
                    {
                        boundary = i;
                    }
                    used += self.width(&rest[i..i + ch.len_utf8()], height);
                    if i != 0 && used > width {
                        end = if boundary != 0 { boundary } else { i };
                        break;
                    }
                    prev = ch;
                }
                lines.push(rest[..end].trim_end());
                rest = rest[end..].trim_start();
            }
        }
        lines
    }
    pub(crate) fn lines(
        &self,
        painter: &egui::Painter,
        position: egui::Pos2,
        text: &str,
        height: f32,
        max_width: f32,
        max_lines: usize,
        colour: egui::Color32,
    ) {
        if !self.supported(&text.replace('\n', "")) {
            fallback_lines(
                painter, position, text, height, max_width, max_lines, colour, false,
            );
            return;
        }
        if !text.is_ascii() {
            let mut size = height;
            let mut lines = self.japanese_lines(text, size, max_width);
            while lines.len() > max_lines && size > height * 0.8 {
                size *= 0.95;
                lines = self.japanese_lines(text, size, max_width);
            }
            for (index, line) in lines.into_iter().take(max_lines).enumerate() {
                self.paint(
                    painter,
                    position + egui::vec2(0.0, index as f32 * height),
                    line,
                    size,
                    max_width,
                    colour,
                );
            }
            return;
        }
        let words = text.split_whitespace().collect::<Vec<_>>();
        let mut at = 0;
        for line in 0..max_lines {
            if at == words.len() {
                break;
            }
            let mut part = String::new();
            while at < words.len() {
                let next = if part.is_empty() {
                    words[at].to_owned()
                } else {
                    format!("{part} {}", words[at])
                };
                if !part.is_empty() && self.width(&next, height) > max_width {
                    break;
                }
                part = next;
                at += 1;
                if self.width(&part, height) > max_width {
                    break;
                }
            }
            if line + 1 == max_lines && at < words.len() {
                part.push_str("...");
            }
            self.paint(
                painter,
                position + egui::vec2(0.0, line as f32 * height),
                &part,
                height,
                max_width,
                colour,
            );
        }
    }
}
/// The pad glyphs side by side in one texture, with each one's ink bounds,
/// made when first asked for.
fn pad_glyph_sheet<'a>(
    sheet: &'a mut Option<(
        egui::TextureHandle,
        [Option<[usize; 4]>; PAD_GLYPH_COUNT as usize],
    )>,
    font: &Font,
    ctx: &egui::Context,
) -> &'a (
    egui::TextureHandle,
    [Option<[usize; 4]>; PAD_GLYPH_COUNT as usize],
) {
    sheet.get_or_insert_with(|| {
        let width = 32 * usize::from(PAD_GLYPH_COUNT);
        let mut pixels = vec![egui::Color32::TRANSPARENT; width * 32];
        let mut inks = [None; PAD_GLYPH_COUNT as usize];
        for cell in 0..PAD_GLYPH_COUNT {
            let Some(image) = bitmap_glyph(font, PAD_GLYPH_FIRST + cell) else {
                continue;
            };
            inks[usize::from(cell)] = ink_bounds(&image.pixels);
            for (at, pixel) in image.pixels.iter().enumerate().take(32 * 32) {
                pixels[at / 32 * width + usize::from(cell) * 32 + at % 32] =
                    egui::Color32::from_rgba_unmultiplied(pixel[0], pixel[1], pixel[2], pixel[3]);
            }
        }
        let texture = ctx.load_texture(
            "native-settings-pad-glyphs",
            egui::ColorImage::new([width, 32], pixels),
            egui::TextureOptions::LINEAR,
        );
        (texture, inks)
    })
}
pub(crate) fn bitmap_glyph(font: &Font, word: u16) -> Option<lycoris_formats::fis::RgbaImage> {
    let slot = font.resolve(word, 1)?;
    font.glyph_image(
        word,
        1,
        lycoris_formats::font::glyph_clut_bank(slot, crate::item_window_draw::camp_text_bank()),
        lycoris_formats::fis::AlphaScale::Host8Bit,
    )
    .ok()
}
pub(crate) fn ink_bounds(pixels: &[[u8; 4]]) -> Option<[usize; 4]> {
    let mut bounds = [32, 32, 0, 0];
    for (index, pixel) in pixels.iter().enumerate() {
        if pixel[3] == 0 {
            continue;
        }
        let x = index % 32;
        let y = index / 32;
        bounds[0] = bounds[0].min(x);
        bounds[1] = bounds[1].min(y);
        bounds[2] = bounds[2].max(x + 1);
        bounds[3] = bounds[3].max(y + 1);
    }
    (bounds[2] > bounds[0] && bounds[3] > bounds[1]).then_some(bounds)
}
pub(crate) fn source_word(font: &Font, byte: u8) -> Option<u16> {
    let code = match byte {
        b'A'..=b'Z' => 0x6082 + u16::from(byte - b'A') * 0x100,
        b'a'..=b'z' => 0x8182 + u16::from(byte - b'a') * 0x100,
        b'0'..=b'9' => 0x4F82 + u16::from(byte - b'0') * 0x100,
        b'.' => 0x4481,
        b',' => 0x4381,
        b':' => 0x4681,
        b';' => 0x4781,
        b'?' => 0x4881,
        b'!' => 0x4981,
        b'(' => 0x6981,
        b')' => 0x6A81,
        b'[' => 0x6D81,
        b']' => 0x6E81,
        b'/' => 0x5E81,
        b'\\' => 0x5F81,
        b'-' => 0x7C81,
        b'+' => 0x7B81,
        b'=' => 0x8181,
        b'<' => 0x8381,
        b'>' => 0x8481,
        b'_' => 0x5181,
        b'%' => 0x9381,
        b'&' => 0x9581,
        b'*' => 0x9681,
        b'#' => 0x9481,
        b'@' => 0x9781,
        b'\'' => 0x6681,
        _ => return font.glyph_for_shift_jis(u16::from(byte)),
    };
    font.glyph_for_shift_jis(code)
}

fn fallback_layout(
    painter: &egui::Painter,
    text: &str,
    height: f32,
    max_width: f32,
    colour: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
    let font = egui::FontId::proportional(height * 0.64);
    let mut text = readable_host_text(painter.ctx(), &font, text);
    if painter
        .layout_no_wrap(text.clone(), font.clone(), colour)
        .size()
        .x
        > max_width
    {
        let mut prefix = String::new();
        for ch in text.chars() {
            let candidate = format!("{prefix}{ch}...");
            if painter
                .layout_no_wrap(candidate, font.clone(), colour)
                .size()
                .x
                > max_width
            {
                break;
            }
            prefix.push(ch);
        }
        prefix.push_str("...");
        text = prefix;
    }
    painter.layout_no_wrap(text, font, colour)
}
pub(crate) fn fallback_measure(
    painter: &egui::Painter,
    text: &str,
    height: f32,
    max_width: f32,
) -> egui::Rect {
    let galley = fallback_layout(painter, text, height, max_width, egui::Color32::WHITE);
    egui::Rect::from_min_size(egui::pos2(0.0, height * 0.21), galley.size())
}
/// Reuse the same glyph layout for the white edge and the foreground so
/// wrapping, truncation and hit boxes stay identical.
fn paint_galley(
    painter: &egui::Painter,
    position: egui::Pos2,
    galley: std::sync::Arc<egui::Galley>,
    height: f32,
    colour: egui::Color32,
    outlined: bool,
) {
    if outlined {
        let edge = (height * 0.035).max(1.0 / painter.ctx().pixels_per_point());
        for (x, y) in [
            (-1.0, 0.0),
            (1.0, 0.0),
            (0.0, -1.0),
            (0.0, 1.0),
            (-0.7, -0.7),
            (0.7, -0.7),
            (-0.7, 0.7),
            (0.7, 0.7),
        ] {
            painter.galley_with_override_text_color(
                position + egui::vec2(x, y) * edge,
                galley.clone(),
                egui::Color32::WHITE,
            );
        }
    }
    painter.galley(position, galley, colour);
}
pub(crate) fn fallback_text(
    painter: &egui::Painter,
    position: egui::Pos2,
    text: &str,
    height: f32,
    max_width: f32,
    colour: egui::Color32,
    outlined: bool,
) -> egui::Rect {
    let galley = fallback_layout(painter, text, height, max_width, colour);
    let position = position + egui::vec2(0.0, height * 0.21);
    let bounds = egui::Rect::from_min_size(position, galley.size());
    paint_galley(painter, position, galley, height, colour, outlined);
    bounds
}
pub(crate) fn fallback_lines(
    painter: &egui::Painter,
    position: egui::Pos2,
    text: &str,
    height: f32,
    max_width: f32,
    max_lines: usize,
    colour: egui::Color32,
    outlined: bool,
) {
    let font = egui::FontId::proportional(height * 0.64);
    let galley = painter.layout(
        readable_host_text(painter.ctx(), &font, text),
        font,
        colour,
        max_width,
    );
    let clip =
        egui::Rect::from_min_size(position, egui::vec2(max_width, height * max_lines as f32));
    paint_galley(
        &painter.with_clip_rect(clip.intersect(painter.clip_rect())),
        position + egui::vec2(0.0, height * 0.21),
        galley,
        height,
        colour,
        outlined,
    );
}

/// External paths/device names may exceed both the game's Latin atlas and the
/// host fallback font. Preserve unsupported code points as readable escapes
/// instead of rendering identical replacement boxes for distinct names. This
/// does not change the stored path or add a Japanese menu-font dependency.
fn readable_host_text(ctx: &egui::Context, font: &egui::FontId, text: &str) -> String {
    use std::fmt::Write;
    ctx.fonts_mut(|fonts| {
        let mut result = String::with_capacity(text.len());
        for ch in text.chars() {
            if matches!(ch, '\n' | '\t') || (!ch.is_control() && fonts.has_glyph(font, ch)) {
                result.push(ch);
            } else {
                let _ = write!(result, "\\u{{{:X}}}", ch as u32);
            }
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn japanese_disc_covers_the_settings_catalogue() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso/game-japan.iso");
        if !path.is_file() {
            return;
        }
        let art = SettingsArtwork::open(&path).unwrap();
        assert!(art.japanese());
        assert_eq!(art.japanese_packets.len(), 34);
        assert_eq!(
            art.window_text(&ScreenText::Packet(26)),
            ScreenText::plain("ボイス＋テキスト")
        );
        let image = BitmapText::build(&art.font, None, art.japanese.as_deref());
        // A plain geometric symbol also passes character coverage. Check the
        // actual pixels and the tint used for a partially faded help line.
        let ink = egui::Color32::from_rgba_unmultiplied(59, 43, 33, 105);
        for (index, ch) in ['○', '×', '□', '△'].into_iter().enumerate() {
            let glyph = &image.glyphs[&ch];
            assert_eq!(
                glyph.tint(ink),
                egui::Color32::from_white_alpha(105),
                "{ch}"
            );
            let expected = bitmap_glyph(&art.font, PAD_GLYPH_FIRST + index as u16).unwrap();
            let [width, height] = image.size;
            let left = (glyph.uv.min.x * width as f32).round() as usize;
            let top = (glyph.uv.min.y * height as f32).round() as usize;
            for (i, &[r, g, b, a]) in expected.pixels.iter().enumerate() {
                assert_eq!(
                    image.pixels[(top + i / 32) * width + left + i % 32],
                    egui::Color32::from_rgba_unmultiplied(r, g, b, a),
                    "{ch} pixel {i}"
                );
            }
        }
        assert_eq!(image.glyphs[&'＋'].tint(ink), ink);
        let atlas = BitmapText::upload(&egui::Context::default(), image, true);
        assert!(atlas.supported(&crate::JAPANESE_VERSION_LABEL));
        assert_eq!(
            crate::JAPANESE_VERSION_LABEL
                .strip_prefix(crate::JAPANESE_TITLE)
                .unwrap(),
            crate::VERSION_LABEL.strip_prefix(crate::TITLE).unwrap()
        );
        for text in art.japanese_packets.values() {
            assert!(text.lines().all(|line| atlas.supported(line)), "{text}");
        }
        let doc = include_str!("settings_text_ja.toml")
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        for (section, table) in doc.iter() {
            for (key, entry) in table.as_table().unwrap().iter() {
                let mut text = entry.as_str().unwrap().to_owned();
                while let Some(start) = text.find('{') {
                    let end = text[start..].find('}').unwrap() + start;
                    text.replace_range(start..=end, "123");
                }
                for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
                    assert!(atlas.glyphs.contains_key(&ch), "{section}.{key}: {ch}");
                }
                if key.ends_with("_help") {
                    let lines = atlas.japanese_lines(&text, 24.0, 440.0);
                    assert!(lines.len() <= COMMENT_LINES, "{section}.{key}: {lines:?}");
                    assert!(lines.iter().all(|line| atlas.width(line, 24.0) <= 440.0));
                }
            }
        }
    }

    #[test]
    fn external_names_keep_supported_text_and_distinguish_missing_glyphs() {
        let ctx = egui::Context::default();
        let font = egui::FontId::proportional(16.0);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let ctx = ui.ctx();
            assert_eq!(
                readable_host_text(ctx, &font, "Audio - café"),
                "Audio - café"
            );
            let first = readable_host_text(ctx, &font, "C:\\Games\\\u{10fffd}.iso");
            let second = readable_host_text(ctx, &font, "C:\\Games\\\u{10fffe}.iso");
            assert_ne!(first, second);
            assert!(first.contains("\\u{10FFFD}"));
            assert!(ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, &first)));
            assert_eq!(
                readable_host_text(ctx, &font, "a\nb\t\u{1}"),
                "a\nb\t\\u{1}"
            );
        });
        output.textures_delta.clear();
    }
}
