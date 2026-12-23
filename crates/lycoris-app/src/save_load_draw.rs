//! Save/Load source PAF3 (runtime17), texture31/35 in slots17/18.
//! Geometry comes only from PAF. Storage and animation clocks are caller-owned.
use crate::{
    camp_dynamic_draw, camp_menu_draw, item_window_draw,
    live_message::{
        BankedSlot, GlyphRaster, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS, build_atlases,
        build_chunked_atlases, page_slots,
    },
};
use lycoris_core::GameBuild;
use lycoris_engine::message::{
    MessageAsset, MessagePacket,
    camp_windows::first_glyph_sprite,
    layout::{Dimensions, DrawKind, LaidPage, PageStyle, SpacingTable, glyph_box},
    save_load_window::{LoadChoice, Mode, SaveLoadWindow, SlotKind, State},
};
use lycoris_formats::{
    font::{Font, TilePage},
    paf,
    source::AssetSource,
};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, TextureKey},
    paf_draw,
    text_layout::AtlasSet,
    view::DisplayMode,
};
use lycoris_session_assets::item_window::{FaceIcons, read_message_data, read_texture_page};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError},
    },
};

/// Settings → Game: save rows name the location each save stands in.
static LOCATION_NAMES: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_location_names(on: bool) {
    LOCATION_NAMES.store(on, Ordering::Relaxed);
}

pub(crate) fn location_names() -> bool {
    LOCATION_NAMES.load(Ordering::Relaxed)
}

/// Location names read at once; later rows wait for a free read.
const LOCATION_READS: usize = 4;
/// The CLUT bank a place line's glyphs draw in.
const PLACE_BANK: usize = 2;

/// Field maps whose own name a save row can show.
fn named_map(map: u32) -> bool {
    (1..=999).contains(&map)
}

/// What a ready row's place line shows while location names are on.
enum PlaceLine<'a, T> {
    /// The map's name is still being read: the line stays empty.
    Loading,
    Location(&'a T),
    /// No readable name: the save point's own name.
    SavePoint,
}

fn place_line<T>(names: &BTreeMap<u32, Option<T>>, map: u32) -> PlaceLine<'_, T> {
    if !named_map(map) {
        return PlaceLine::SavePoint;
    }
    match names.get(&map) {
        None => PlaceLine::Loading,
        Some(None) => PlaceLine::SavePoint,
        Some(Some(name)) => PlaceLine::Location(name),
    }
}

#[derive(Debug, Clone)]
pub struct RowMetadata {
    pub slot: u8,
    pub playtime: u32,
    pub level: u8,
    pub progress: u16,
    pub flags: u8,
    pub party: [u32; 5],
    pub kind: SlotKind,
    /// The field map the save stands on.
    pub map: u32,
}
/// Reached source animation clocks; there is no implicit completed-entry clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnimationClocks {
    pub background: f32,
    pub list: f32,
    pub confirmation: f32,
}
pub struct SaveLoadPage {
    members: BTreeMap<u16, paf::Paf>,
    aliases: BTreeMap<u16, i16>,
    pages: [paf::TexturePageImage; 3],
    menu: Vec<u8>,
    places: Vec<u8>,
    faces: FaceIcons,
    prompt_overrides: BTreeMap<u16, Vec<u8>>,
    locations: LocationNames,
}
/// Each save's own location name, read in the background while the setting
/// is on and kept for as long as the list is.
#[derive(Default)]
struct LocationNames {
    /// The game the names are read from, and its font.
    game: Option<(PathBuf, GameBuild, Arc<Font>)>,
    reader: Option<LocationReader>,
    /// Names by map; `None` when the map has no readable name.
    names: BTreeMap<u32, Option<LocationName>>,
    /// The setting as the last poll saw it.
    shown: bool,
}
struct LocationReader {
    /// Maps whose name to read.
    requests: SyncSender<u32>,
    results: Mutex<Receiver<(u32, Result<LocationName, String>)>>,
    /// Maps asked for and not answered yet.
    pending: BTreeSet<u32>,
    stopped: bool,
}
impl LocationReader {
    /// Each name is read, laid in `style` and given its atlases on the
    /// reader's thread, so drawing it later only places quads.
    fn start(path: PathBuf, build: GameBuild, font: Arc<Font>, style: Option<PageStyle>) -> Self {
        let (requests, results) = item_window_draw::spawn_source_reader(
            path,
            LOCATION_READS,
            move |source, map: &u32| {
                let asset = item_window_draw::load_map_name_packet(source, build, *map, 0)?;
                Ok(LocationName::prepare(&font, asset, style))
            },
        );
        Self {
            requests,
            results: Mutex::new(results),
            pending: BTreeSet::new(),
            stopped: false,
        }
    }
    /// Takes the names read since the last call. True when any arrived.
    fn collect(&mut self, names: &mut BTreeMap<u32, Option<LocationName>>) -> bool {
        let results = self
            .results
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        let mut arrived = false;
        loop {
            match results.try_recv() {
                Ok((map, result)) => {
                    self.pending.remove(&map);
                    names.insert(map, result.ok());
                    arrived = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.stopped = true;
                    break;
                }
            }
        }
        if self.stopped {
            for map in std::mem::take(&mut self.pending) {
                names.insert(map, None);
                arrived = true;
            }
        }
        arrived
    }
}
/// A loaded location name, its layout for the place style it last drew in
/// and the shared game-glyph runs it draws from.
struct LocationName {
    asset: Arc<MessageAsset>,
    laid: Mutex<Option<(Dimensions, Option<LaidName>)>>,
    /// `None` when the name inks nothing or its atlases could not be built.
    atlases: Option<NameAtlases>,
}
#[derive(Clone)]
struct LaidName {
    page: LaidPage,
    /// First glyph sprite's left edge to the rightmost inked texel.
    ink: i32,
}
/// The shared game-glyph runs a laid name's glyphs draw from.
struct NameAtlases {
    slots: Vec<BankedSlot>,
    set: AtlasSet,
    images: Vec<OverlayImage>,
}
impl LocationName {
    /// The name laid and measured in `style`, with its glyph runs.
    fn prepare(font: &Font, asset: Arc<MessageAsset>, style: Option<PageStyle>) -> Self {
        let laid = style.map(|style| (style.dimensions, lay_location(font, &asset, style)));
        let atlases = laid.as_ref().and_then(|(_, name)| {
            let page = &name.as_ref()?.page;
            let slots = page_slots(page, page.drawn, PLACE_BANK);
            let (set, images) =
                build_chunked_atlases(font, asset.local_tiles.as_deref(), &slots).ok()?;
            Some(NameAtlases { slots, set, images })
        });
        Self {
            asset,
            laid: Mutex::new(laid),
            atlases,
        }
    }
    /// The name laid in `style`; laid and measured again only when the
    /// style's glyph box changes. `None` when it draws nothing.
    fn laid(&self, font: &Font, style: PageStyle) -> Option<LaidName> {
        let mut cached = self.laid.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((dimensions, laid)) = &*cached
            && *dimensions == style.dimensions
        {
            return laid.clone();
        }
        let laid = lay_location(font, &self.asset, style);
        *cached = Some((style.dimensions, laid.clone()));
        laid
    }
}
impl SaveLoadPage {
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 3, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("Save/Load PAF3 absent"))?;
        let table = archive.kods()?;
        let mut members = BTreeMap::new();
        let mut aliases = BTreeMap::new();
        for id in [
            2u16, 4, 6, 8, 10, 12, 30, 32, 34, 40, 42, 44, 46, 48, 50, 60, 62, 64, 70, 72, 74, 76,
            80, 82, 84,
        ] {
            members.insert(
                id,
                archive
                    .member(usize::from(id), &paf::Limits::default())?
                    .ok_or_else(|| io::Error::other(format!("Save/Load PAF3 member{id} absent")))?,
            );
            aliases.insert(
                id,
                if table.has_second_table {
                    table.raw(usize::from(id), true)? as i16
                } else {
                    0
                },
            );
        }
        Ok(Self {
            members,
            aliases,
            pages: [
                read_texture_page(source, 0, 31)?,
                read_texture_page(source, 0, 35)?,
                read_texture_page(source, 1, 1)?,
            ],
            menu: read_message_data(source, 4)?,
            places: load_save_places(build)?,
            faces: FaceIcons::load(source)?,
            prompt_overrides: BTreeMap::new(),
            locations: LocationNames::default(),
        })
    }
    /// The game at `path` that location names are read from, once the
    /// setting is on, and the font they draw with.
    pub fn set_game(&mut self, path: &Path, build: GameBuild, font: Arc<Font>) {
        self.locations.game = Some((path.to_path_buf(), build, font));
    }
    /// With location names on, takes the names read since the last call and
    /// asks for the ones `rows` still need: the rows on screen first, then
    /// the nearest. Never waits for a read. True when the list should redraw.
    pub fn poll_location_names(
        &mut self,
        rows: &[RowMetadata],
        visual: &SaveLoadVisualState,
        window: &SaveLoadWindow,
    ) -> bool {
        let on = location_names();
        let locations = &mut self.locations;
        let mut redraw = on != locations.shown;
        locations.shown = on;
        if !on {
            return redraw;
        }
        if let Some(reader) = &mut locations.reader {
            redraw |= reader.collect(&mut locations.names);
        }
        let names = &mut locations.names;
        let unread = |row: &RowMetadata| {
            row.kind == SlotKind::Ready && named_map(row.map) && !names.contains_key(&row.map)
        };
        if !rows.iter().any(|row| unread(row)) {
            return redraw;
        }
        if locations.reader.is_none() {
            let Some((path, build, font)) = &locations.game else {
                return redraw;
            };
            locations.reader = Some(LocationReader::start(
                path.clone(),
                *build,
                font.clone(),
                settled_place_style(&self.members),
            ));
        }
        let Some(reader) = &mut locations.reader else {
            return redraw;
        };
        if reader.stopped {
            // The reader is gone: the names it never read stay empty.
            let missing: Vec<u32> = rows
                .iter()
                .filter(|&row| unread(row))
                .map(|row| row.map)
                .collect();
            for map in missing {
                names.insert(map, None);
            }
            return true;
        }
        if reader.pending.len() >= LOCATION_READS {
            return redraw;
        }
        let shown = list_slots(Some(visual), window);
        let distance = |slot: u8| {
            shown
                .iter()
                .flatten()
                .map(|visible| visible.abs_diff(slot))
                .min()
                .unwrap_or(u8::MAX)
        };
        let mut wanted: Vec<(u8, u8, u32)> = rows
            .iter()
            .filter(|&row| unread(row) && !reader.pending.contains(&row.map))
            .map(|row| (distance(row.slot), row.slot, row.map))
            .collect();
        wanted.sort_unstable();
        for (_, _, map) in wanted {
            if reader.pending.len() >= LOCATION_READS {
                break;
            }
            if reader.pending.contains(&map) {
                continue;
            }
            match reader.requests.try_send(map) {
                Ok(()) => {
                    reader.pending.insert(map);
                }
                Err(TrySendError::Full(_)) => break,
                Err(TrySendError::Disconnected(_)) => {
                    reader.stopped = true;
                    break;
                }
            }
        }
        redraw
    }
    /// What a ready row on `map` shows in its place line with location names on.
    /// A page no reader can ever answer for keeps the save point's name.
    fn place_line(&self, map: u32) -> PlaceLine<'_, LocationName> {
        if self.locations.game.is_none() {
            return PlaceLine::SavePoint;
        }
        place_line(&self.locations.names, map)
    }
    /// Card/platform wording edits, supplied as source-font RMF packets. Keeps
    /// message data 4's local glyph tile ownership.
    pub fn set_prompt_packet(&mut self, id: u16, packet: Vec<u8>) {
        self.prompt_overrides.insert(id, packet);
    }
    /// Platform wording changes. Glyphs still come from the game's font and
    /// packets keep their header, terminator and padding.
    pub fn adapt_platform_text(&mut self, font: &Font) -> io::Result<()> {
        let replacements = crate::save_load_text::adapt_prompts(&self.menu, font)?;
        self.prompt_overrides.extend(replacements);
        Ok(())
    }
    fn plate(&self, id: u16, animation: u16, clock: f32) -> paf::Paf {
        let mut p = self.members[&id].clone();
        item_window_draw::replay_paf_animation(&mut p, &self.members[&animation], clock);
        p
    }
    fn offset(&self, id: u16, mode: DisplayMode) -> [i16; 2] {
        [
            if mode.overlay_horizontal_scale() != 1.0 {
                self.aliases[&id]
            } else {
                0
            },
            0,
        ]
    }
}
/// The decoded RMF1 location names the field overlay (disc file 28) keeps
/// SLZ-compressed, built in per release.
fn load_save_places(build: lycoris_core::GameBuild) -> io::Result<Vec<u8>> {
    let places: &[u8] = match build {
        lycoris_core::GameBuild::Usa => crate::embedded::SAVE_PLACES_USA,
        lycoris_core::GameBuild::Japan => crate::embedded::SAVE_PLACES_JAPAN,
        _ => return Err(io::Error::other("Invalid game source")),
    };
    Ok(places.to_vec())
}

fn window_attribute_seed(mode: DisplayMode) -> u32 {
    paf::ATTRIBUTE_HIDDEN
        | if mode == DisplayMode::SixteenNine {
            paf::ATTRIBUTE_WIDE_SCALE
        } else {
            0
        }
}
fn widen_window_primitive(
    items: &mut [OverlayItem],
    mode: DisplayMode,
    plate: &paf::Paf,
    index: usize,
) {
    let reached = plate.evaluate(0.0, [0, 0]);
    if reached
        .primitives
        .get(index)
        .is_some_and(|p| p.attribute(window_attribute_seed(mode)) & paf::ATTRIBUTE_WIDE_SCALE != 0)
    {
        camp_dynamic_draw::widen_plane_items(items, mode);
    }
}
fn emit(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    plate: &paf::Paf,
    id: u16,
    skip: &[usize],
    shown: &[usize],
    mode: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let evaluated = plate.evaluate(0.0, [0, 0]);
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if skip.contains(&(index + 1)) {
            continue;
        }
        let mut over = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            evaluated.primitives.len()
        ];
        let mut binding = paf_draw::PrimitiveOverride {
            show: shown.contains(&(index + 1)),
            ..Default::default()
        };
        if let Some(word) = primitive.page() {
            let slot = word.texture_slot(0, 18);
            let source = match slot {
                1 => &page.pages[2],
                17 => &page.pages[0],
                18 => &page.pages[1],
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!(
                            "Save/Load PAF{id} object{} unowned texture slot{slot}",
                            index + 1
                        ),
                    ));
                }
            };
            let b = word.binding(paf::PSMT8H);
            let key = TextureKey {
                id: 0xC52A_0000_0000_0000
                    | (u64::from(slot) << 32)
                    | (u64::from(b.clut_block) << 16)
                    | (u64::from(b.psm) << 8)
                    | u64::from(b.csa),
                revision: 1,
            };
            let dimensions = if let Some(image) = images.iter().find(|i| i.key == key) {
                image.dimensions
            } else {
                let rgba = source.rgba(&b, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
                let size = rgba.dimensions;
                images.push(OverlayImage::new(key, &rgba)?);
                size
            };
            binding.page = Some(paf_draw::PageRef { key, dimensions });
        }
        over[index] = binding;
        let draw = paf_draw::SequenceDraw {
            paf: plate,
            clock: 0.0,
            offset: [0, 0],
            seed: window_attribute_seed(mode),
            priority: primitive
                .depth
                .and_then(|n| u16::try_from(n).ok())
                .unwrap_or(995),
            colour: None,
            scale: None,
            translate: page.offset(id, mode),
        };
        let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &over)?;
        *sequence = paf_draw::next_sequence(*sequence, &composed);
        let start = items.len();
        items.extend(composed.items);
        widen_window_primitive(&mut items[start..], mode, plate, index);
    }
    Ok(())
}
fn sjis(font: &Font, bytes: &[u8]) -> io::Result<Vec<u16>> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let first = bytes[i];
        i += 1;
        let code = if first >= 0x80 {
            let second = *bytes
                .get(i)
                .ok_or_else(|| io::Error::other("truncated Save/Load SJIS"))?;
            i += 1;
            u16::from(first) | (u16::from(second) << 8)
        } else {
            u16::from(first)
        };
        result.push(if code == 0x4081 {
            1
        } else {
            font.glyph_for_shift_jis(code).ok_or_else(|| {
                io::Error::other(format!("Save/Load source glyph {code:04x} missing"))
            })?
        });
    }
    Ok(result)
}
fn wide_number(font: &Font, value: u32, width: u8, zero: bool) -> io::Result<Vec<u16>> {
    let mut words = lycoris_engine::message::talk::proper_number_words(font, value as i32, width)
        .ok_or_else(|| io::Error::other("Save/Load source digit missing"))?;
    if zero {
        let digit = font
            .glyph_for_shift_jis(0x4f82)
            .ok_or_else(|| io::Error::other("Save/Load zero glyph missing"))?;
        for word in &mut words {
            if *word == 1 {
                *word = digit;
            }
        }
    }
    Ok(words)
}
// Host upload identity belongs to each text object, not its current packet
// or glyph subset. build_atlases increments this base per bank/page/half;
// reserve 65536 IDs so neighboring owners cannot replace one another.
fn text_atlas_owner(window: u16, object: usize) -> io::Result<u64> {
    let object = u16::try_from(object)
        .map_err(|_| io::Error::other("Save/Load text object exceeds atlas namespace"))?;
    Ok(0xC52B_0000_0000_0000 | (u64::from(window) << 32) | (u64::from(object) << 16))
}
#[allow(clippy::too_many_arguments)]
fn words(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    object: usize,
    offset: [i16; 2],
    text: &[u16],
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let primitive = item_window_draw::primitives(plate)
        .get(object - 1)
        .cloned()
        .ok_or_else(|| io::Error::other("Save/Load words object absent"))?;
    let laid = item_window_draw::lay_words(
        text,
        item_window_draw::camp_text_style(primitive.scale),
        &SpacingTable::new(font),
    )?;
    let mut offset = offset;
    if (16..=20).contains(&object) {
        use lycoris_engine::message::{
            camp_windows::first_glyph_sprite,
            layout::{DrawKind, glyph_box},
        };
        if let (Some([first, _]), Some(last)) = (
            first_glyph_sprite(&laid),
            laid.lines
                .iter()
                .flat_map(|l| &l.glyphs)
                .filter(|g| g.kind == DrawKind::Glyph)
                .max_by_key(|g| g.x),
        ) {
            let shift = (f32::from(primitive.size[0]) * primitive.scale[0]
                - (last.x + glyph_box(last.dimensions)[0] - first) as f32)
                as i32;
            offset[0] = offset[0]
                .checked_add(
                    i16::try_from(shift)
                        .map_err(|_| io::Error::other("Save/Load right align overflow"))?,
                )
                .ok_or_else(|| io::Error::other("Save/Load right align overflow"))?;
        }
    }
    let start = items.len();
    camp_dynamic_draw::draw_laid(
        items,
        images,
        font,
        raster,
        plate,
        object - 1,
        offset,
        laid,
        text_atlas_owner(40, object)?,
        sequence,
        diagnostics,
    )?;
    widen_window_primitive(&mut items[start..], mode, plate, object - 1);
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn packet(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    owner: u16,
    object: usize,
    offset: [i16; 2],
    rmf: &[u8],
    replacement: Option<&[u8]>,
    id: u16,
    pitch: Option<i32>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let asset = lycoris_session_assets::message_asset_from_rmf(rmf, id, font.build())?
        .ok_or_else(|| io::Error::other(format!("Save/Load RMF packet{id} absent")))?;
    let primitive = item_window_draw::primitives(plate)
        .get(object - 1)
        .cloned()
        .ok_or_else(|| io::Error::other("Save/Load text object absent"))?;
    let style = item_window_draw::camp_text_style(primitive.scale);
    let parsed = MessagePacket::parse(
        usize::from(id),
        replacement.unwrap_or(&asset.packet),
        style,
        MAX_TOKENS,
    )?;
    let mut laid = parsed.simple_page_with_style([0, 0], style, &SpacingTable::new(font));
    if let Some(pitch) = pitch {
        lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, pitch);
    }
    let start = items.len();
    camp_dynamic_draw::draw_laid_with_local(
        items,
        images,
        font,
        asset.local_tiles.as_deref(),
        raster,
        plate,
        object - 1,
        offset,
        laid,
        text_atlas_owner(owner, object)?,
        None,
        2,
        sequence,
        diagnostics,
    )?;
    widen_window_primitive(&mut items[start..], mode, plate, object - 1);
    Ok(())
}
/// A location name in a row's place line, in the line's own style, squeezed
/// horizontally to end 8 px before the row's leftmost face. False when the
/// name draws nothing.
#[allow(clippy::too_many_arguments)]
fn location_place(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    row: usize,
    faces: usize,
    offset: [i16; 2],
    name: &LocationName,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<bool> {
    let object = 21 + row;
    let primitives = item_window_draw::primitives(plate);
    let (Some(place), Some(face)) = (
        primitives.get(object - 1),
        primitives.get([26, 31, 36, 41][faces.clamp(1, 4) - 1] + row - 1),
    ) else {
        return Ok(false);
    };
    let style = item_window_draw::camp_text_style(place.scale);
    let Some(LaidName { page: laid, ink }) = name.laid(font, style) else {
        return Ok(false);
    };
    let start = items.len();
    camp_dynamic_draw::draw_laid_with(
        items,
        images,
        plate,
        object - 1,
        offset,
        laid,
        None,
        false,
        PLACE_BANK,
        sequence,
        diagnostics,
        |laid| {
            let slots = page_slots(laid, laid.drawn, PLACE_BANK);
            let local = name.asset.local_tiles.as_deref();
            // With upscaled textures the runs kept from when the name was
            // laid may be the tiles drawn while their fields were not ready.
            let kept = |atlases: &NameAtlases| {
                atlases.slots == slots
                    && (crate::upscaled::active().is_none()
                        || atlases.images.iter().all(|image| image.sdf.is_some()))
            };
            match (&name.atlases, raster) {
                (Some(atlases), None) if kept(atlases) => {
                    Ok((atlases.set.clone(), atlases.images.clone()))
                }
                (_, None) => build_chunked_atlases(font, local, &slots),
                (_, Some(_)) => build_atlases(font, local, &slots, 0, raster),
            }
        },
    )?;
    let left = items[start..]
        .iter()
        .map(|item| item.rect[0])
        .fold(f64::INFINITY, f64::min);
    let face_left = f64::from(i32::from(face.position[0]) + i32::from(offset[0]));
    let squeeze = ((face_left - 8.0 - left) / f64::from(ink)).clamp(0.0, 1.0);
    for item in &mut items[start..] {
        item.rect[0] = left + (item.rect[0] - left) * squeeze;
        item.rect[2] *= squeeze;
    }
    widen_window_primitive(&mut items[start..], mode, plate, object - 1);
    Ok(items.len() > start)
}
/// A location name laid in a place line's `style`, with its ink width.
/// `None` when it cannot be laid or inks nothing.
fn lay_location(font: &Font, asset: &MessageAsset, style: PageStyle) -> Option<LaidName> {
    let packet = relative_sizes(&asset.packet, style, font.build()).ok()?;
    let page = MessagePacket::parse(0, &packet, style, MAX_TOKENS)
        .ok()?
        .simple_page_with_style([0, 0], style, &SpacingTable::new(font));
    let ink = ink_width(font, asset.local_tiles.as_deref(), &page).filter(|ink| *ink > 0)?;
    Some(LaidName { page, ink })
}
/// The style a row's place line lays text in once the list has come in.
fn settled_place_style(members: &BTreeMap<u16, paf::Paf>) -> Option<PageStyle> {
    let mut list = members.get(&40)?.clone();
    let entry = members.get(&42)?;
    item_window_draw::replay_paf_animation(&mut list, entry, f32::from(entry.duration));
    let place = item_window_draw::primitives(&list).get(20)?.scale;
    Some(item_window_draw::camp_text_style(place))
}
/// The slots the list's five row objects show: four rows and, while the
/// list scrolls, the row coming in.
fn list_slots(visual: Option<&SaveLoadVisualState>, window: &SaveLoadWindow) -> [Option<u8>; 5] {
    visual
        .and_then(|v| v.scroll.as_ref().map(|(_, _, slots)| *slots))
        .unwrap_or([
            Some(window.first_visible_slot()),
            Some(window.first_visible_slot() + 1),
            Some(window.first_visible_slot() + 2),
            Some(window.first_visible_slot() + 3),
            None,
        ])
}
/// Map names size some glyphs for the camp map screen's style; restates
/// those sizes relative to `style` so the name keeps one size.
fn relative_sizes(packet: &[u8], style: PageStyle, build: GameBuild) -> io::Result<Vec<u8>> {
    let base = match build {
        GameBuild::Japan => [0x0E66u32, 0x1000],
        _ => [0x0B33, 0x1666],
    };
    let target = [
        u32::from(style.dimensions.width),
        u32::from(style.dimensions.height),
    ];
    let mut out = packet.to_vec();
    for token in &MessagePacket::parse(0, packet, style, MAX_TOKENS)?.tokens {
        if token.opcode() != Some(0x03) || token.subcode() != Some(0x20) {
            continue;
        }
        for (axis, at) in [2, 4].into_iter().enumerate() {
            if let (Some(size), Some(bytes)) = (
                token.half(at),
                out.get_mut(token.offset + at..token.offset + at + 2),
            ) {
                let size = u32::from(size) * target[axis] / base[axis];
                bytes.copy_from_slice(&(size.min(0xFFFF) as u16).to_le_bytes());
            }
        }
    }
    Ok(out)
}
/// First glyph sprite's left edge to the rightmost inked texel.
fn ink_width(font: &Font, local: Option<&TilePage>, laid: &LaidPage) -> Option<i32> {
    let [first, _] = first_glyph_sprite(laid)?;
    laid.lines
        .iter()
        .flat_map(|line| &line.glyphs)
        .filter(|glyph| glyph.kind == DrawKind::Glyph)
        .filter_map(|glyph| {
            let slot = font.resolve(glyph.word, glyph.font_page)?;
            let page = if slot.source == 2 {
                local?
            } else {
                font.page(slot.page, slot.half)?
            };
            let texels = page.indices(slot.index)?;
            let column = (0..32).rev().find(|column| {
                (0..32).any(|row| texels.get(row * 32 + column).is_some_and(|t| *t != 0))
            })?;
            let width = glyph_box(glyph.dimensions)[0];
            Some(glyph.x + ((column as i32 + 1) * width + 31) / 32 - first)
        })
        .max()
}
/// Source plates and row content. Cursor motion, scrollbar and transient row
/// scroll ownership remain explicit diagnostics until their host controllers are attached.
#[allow(clippy::too_many_arguments)]
fn compose_inner(
    visual: Option<&SaveLoadVisualState>,
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    rows: &[RowMetadata],
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    mode: DisplayMode,
    clocks: AnimationClocks,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let start = items.len();
    let mut sequence = 0x2a000;
    let back = page.plate(10, 12, clocks.background);
    // Objects 1/2 are the camp back's parchment pair (archive 5 member 18's
    // geometry on slot 18); in Fit to window they tile out to the canvas.
    let rest: Vec<usize> = (3..=usize::from(back.primitive_count)).collect();
    let parchment = items.len();
    emit(
        items,
        images,
        page,
        &back,
        10,
        &rest,
        &[],
        mode,
        &mut sequence,
    )?;
    camp_menu_draw::join_turned_panels(items, parchment, &mut sequence);
    camp_menu_draw::tile_full_screen(
        items,
        parchment,
        camp_menu_draw::TileSeam::Turn,
        &mut sequence,
    );
    // The card-number object 5 is removed by the no-card workflow.
    emit(
        items,
        images,
        page,
        &back,
        10,
        &[1, 2, 4, 5, 7],
        &[],
        mode,
        &mut sequence,
    )?;
    let title = if window.mode() == Mode::Save { 26 } else { 27 };
    packet(
        items,
        images,
        font,
        raster,
        &back,
        10,
        4,
        page.offset(10, mode),
        &page.menu,
        page.prompt_overrides.get(&title).map(Vec::as_slice),
        title,
        None,
        mode,
        &mut sequence,
        diagnostics,
    )?;
    if let Some(prompt) = window.prompt_id() {
        packet(
            items,
            images,
            font,
            raster,
            &back,
            10,
            7,
            page.offset(10, mode),
            &page.menu,
            page.prompt_overrides.get(&prompt).map(Vec::as_slice),
            prompt,
            Some(28),
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    if !matches!(window.state(), State::Reading) {
        let mut list = page.plate(40, 42, clocks.list);
        if let Some((member, clock, _)) = visual.and_then(|v| v.scroll.as_ref()) {
            item_window_draw::replay_paf_animation(&mut list, &page.members[member], *clock);
        }
        if let Some(row) = visual.and_then(|v| v.highlight_row) {
            apply_selected_row_colours(&mut list, row)?;
        }
        if let Some(state) = visual.filter(|v| v.phase == Some(5)) {
            item_window_draw::replay_paf_animation(&mut list, &page.members[&44], state.exit_clock);
        }
        let row_slots = list_slots(visual, window);
        let named_places = location_names();
        let mut skip: Vec<usize> = (6..=45).chain(51..=55).collect();
        // The menu data update explicitly writes hidden bit 31 from the
        // completed flag. Setup inherits a hidden sprite seed; merely omitting
        // the badge from `skip` cannot make the authored object visible.
        let mut shown = Vec::new();
        for row in 0..5 {
            if rows.iter().any(|r| {
                Some(r.slot) == row_slots[row] && r.kind == SlotKind::Ready && r.flags & 0x80 != 0
            }) {
                shown.push(46 + row);
            } else {
                skip.push(46 + row);
            }
        }
        emit(
            items,
            images,
            page,
            &list,
            40,
            &skip,
            &shown,
            mode,
            &mut sequence,
        )?;
        for (index, slot) in row_slots.into_iter().enumerate() {
            let Some(slot) = slot else {
                continue;
            };
            let row = rows
                .iter()
                .find(|r| r.slot == slot)
                .ok_or_else(|| io::Error::other(format!("Save/Load metadata slot{slot} absent")))?;
            let offset = page.offset(40, mode);
            let mut number = sjis(font, &[0x82, 0x6d, 0x82, 0x8f, 0x81, 0x44])?;
            number.extend(wide_number(font, u32::from(slot), 2, false)?);
            words(
                items,
                images,
                font,
                raster,
                &list,
                6 + index,
                offset,
                &number,
                mode,
                &mut sequence,
                diagnostics,
            )?;
            if row.kind != SlotKind::Ready {
                packet(
                    items,
                    images,
                    font,
                    raster,
                    &list,
                    40,
                    21 + index,
                    offset,
                    &page.menu,
                    None,
                    if row.kind == SlotKind::Empty { 30 } else { 39 },
                    None,
                    mode,
                    &mut sequence,
                    diagnostics,
                )?;
                continue;
            }
            words(
                items,
                images,
                font,
                raster,
                &list,
                11 + index,
                offset,
                &sjis(
                    font,
                    if font.build() == lycoris_core::GameBuild::Japan {
                        &[
                            0x82, 0x6f, 0x82, 0x6b, 0x82, 0x60, 0x82, 0x78, 0x82, 0x73, 0x82, 0x68,
                            0x82, 0x6c, 0x82, 0x64,
                        ]
                    } else {
                        &[
                            0x82, 0x6f, 0x82, 0x8c, 0x82, 0x81, 0x82, 0x99, 0x82, 0x89, 0x82, 0x8e,
                            0x82, 0x87, 0x81, 0x40, 0x82, 0x73, 0x82, 0x89, 0x82, 0x8d, 0x82, 0x85,
                        ]
                    },
                )?,
                mode,
                &mut sequence,
                diagnostics,
            )?;
            let mut level = sjis(
                font,
                if font.build() == lycoris_core::GameBuild::Japan {
                    &[0x82, 0x6b, 0x82, 0x96]
                } else {
                    &[0x82, 0x6b, 0x82, 0x96, 0x82, 0x8c, 0x81, 0x40]
                },
            )?;
            level.extend(wide_number(font, u32::from(row.level), 2, false)?);
            words(
                items,
                images,
                font,
                raster,
                &list,
                51 + index,
                offset,
                &level,
                mode,
                &mut sequence,
                diagnostics,
            )?;
            let colon = sjis(font, &[0x81, 0x46])?;
            let mut time = wide_number(font, row.playtime / 3600, 3, false)?;
            time.extend(&colon);
            time.extend(wide_number(font, (row.playtime / 60) % 60, 2, true)?);
            time.extend(&colon);
            time.extend(wide_number(font, row.playtime % 60, 2, true)?);
            words(
                items,
                images,
                font,
                raster,
                &list,
                16 + index,
                offset,
                &time,
                mode,
                &mut sequence,
                diagnostics,
            )?;
            let count = row
                .party
                .iter()
                .take(4)
                .take_while(|p| **p & 0x00ff_ffff != 0)
                .count();
            // With location names on, the save's own location: the line
            // stays empty while the name loads, and a map with no readable
            // name keeps the save point's name.
            let place = if named_places {
                page.place_line(row.map)
            } else {
                PlaceLine::SavePoint
            };
            let located = match place {
                PlaceLine::Loading => true,
                PlaceLine::SavePoint => false,
                PlaceLine::Location(name) => {
                    let start = items.len();
                    let image_start = images.len();
                    let drawn = location_place(
                        items,
                        images,
                        font,
                        raster,
                        &list,
                        index,
                        count,
                        offset,
                        name,
                        mode,
                        &mut sequence,
                        diagnostics,
                    )
                    .unwrap_or(false);
                    if !drawn {
                        items.truncate(start);
                        images.truncate(image_start);
                    }
                    drawn
                }
            };
            if !located {
                packet(
                    items,
                    images,
                    font,
                    raster,
                    &list,
                    40,
                    21 + index,
                    offset,
                    &page.places,
                    None,
                    row.progress,
                    None,
                    mode,
                    &mut sequence,
                    diagnostics,
                )?;
            }
            for (column, packed) in row.party[..count].iter().rev().enumerate() {
                let character = u16::try_from(packed & 0x00ff_ffff).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Save/Load portrait character exceeds owned face API",
                    )
                })?;
                let face_index = [26, 31, 36, 41][column] + index - 1;
                let start = items.len();
                camp_dynamic_draw::draw_face_icon(
                    items,
                    images,
                    &page.faces,
                    &list,
                    face_index,
                    offset,
                    character,
                    (packed >> 24) as u8,
                    &mut sequence,
                    diagnostics,
                )?;
                widen_window_primitive(&mut items[start..], mode, &list, face_index);
            }
        }
    }
    if matches!(
        window.state(),
        State::Confirm { .. } | State::ConfirmClosing { .. }
    ) {
        let mut ask = page.plate(30, 32, clocks.confirmation);
        if let Some(state) = visual.filter(|v| v.phase == Some(8)) {
            item_window_draw::replay_paf_animation(
                &mut ask,
                &page.members[&34],
                state.completed_exit_clock,
            );
        }
        emit(
            items,
            images,
            page,
            &ask,
            30,
            &[4, 5],
            &[],
            mode,
            &mut sequence,
        )?;
        for (object, id) in [(4, 32), (5, 33)] {
            packet(
                items,
                images,
                font,
                raster,
                &ask,
                30,
                object,
                page.offset(30, mode),
                &page.menu,
                page.prompt_overrides.get(&id).map(Vec::as_slice),
                id,
                None,
                mode,
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    if matches!(
        window.state(),
        State::CompletedLoad { .. } | State::CompletedLoadClosing { .. }
    ) {
        let mut ask = page.plate(80, 82, clocks.confirmation);
        if let Some(state) = visual.filter(|v| v.phase == Some(7)) {
            item_window_draw::replay_paf_animation(
                &mut ask,
                &page.members[&84],
                state.completed_exit_clock,
            );
        }
        emit(
            items,
            images,
            page,
            &ask,
            80,
            &[3, 4, 5],
            &[],
            mode,
            &mut sequence,
        )?;
        for (object, id) in [(3, 35), (4, 34), (5, 36)] {
            packet(
                items,
                images,
                font,
                raster,
                &ask,
                80,
                object,
                page.offset(80, mode),
                &page.menu,
                None,
                id,
                None,
                mode,
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    if let Some(visual) = visual {
        draw_visuals(
            items,
            images,
            page,
            window,
            visual,
            clocks,
            mode,
            &mut sequence,
        )?;
        diagnostics.push(
            "[overlay.save-load-visual-unverified] portrait-cache transition remains unowned"
                .into(),
        );
    } else {
        diagnostics.push("[overlay.save-load-controllers-absent] use compose_with_state for cursor/scrollbar/scroll rows".into());
    }
    Ok(items.len() - start)
}

/// Kept source cursor state. Advance exactly once per accepted engine tick;
/// compose functions only read it. The caller supplies accepted row-scroll starts
/// because a clipped page jump can have the same index delta as a row scroll.
#[derive(Debug, Clone, Default)]
pub struct SaveLoadVisualState {
    orbit: lycoris_engine::cursor_orbit::CampOrbit,
    cursor: Option<[f32; 2]>,
    cursor_from: [f32; 2],
    cursor_to: [f32; 2],
    cursor_elapsed: f32,
    point: Option<(bool, u8)>,
    line_clock: f32,
    highlight_row: Option<u8>,
    scroll: Option<(u16, f32, [Option<u8>; 5])>,
    scroll_index: Option<u8>,
    scroll_current: f32,
    scroll_target: f32,
    scroll_rate: f32,
    scroll_slide: Option<f32>,
    scroll_anim: u16,
    scroll_clock: f32,
    scroll_paused: bool,
    scroll_changed: bool,
    /// The save/load IO wait marker: its clock, and whether its end pose
    /// shows. It goes when the result message does.
    wait_marker: Option<(f32, bool)>,
    clocks: AnimationClocks,
    phase: Option<u8>,
    settled: bool,
    exit_clock: f32,
    completed_exit_clock: f32,
    mode: Option<DisplayMode>,
    previous_first: Option<u8>,
    accepted_navigation: u16,
}
impl SaveLoadVisualState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn note_input(&mut self, pressed: u16, repeated: u16) {
        self.accepted_navigation = pressed | repeated;
    }
    pub fn clocks(&self) -> AnimationClocks {
        self.clocks
    }
    pub fn settled(&self) -> bool {
        self.settled && !self.cursor_moving() && !self.row_scroll_moving()
    }
    pub fn set_display_mode(&mut self, mode: DisplayMode) {
        self.mode = Some(mode);
    }
    pub fn advance(
        &mut self,
        page: &SaveLoadPage,
        window: &SaveLoadWindow,
        delta_frames: f32,
    ) -> io::Result<()> {
        if !delta_frames.is_finite() || delta_frames < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Save/Load frame step",
            ));
        }
        if let Some(previous) = self.previous_first {
            let first = window.first_visible_slot();
            if self.accepted_navigation & 0x0300 == 0
                && self.accepted_navigation & 0x0050 != 0
                && previous.abs_diff(first) == 1
            {
                self.begin_row_scroll(previous, first, window.selected_slot())?;
            }
        }
        self.previous_first = Some(window.first_visible_slot());
        self.accepted_navigation = 0;
        let phase = match window.state() {
            State::Reading => 0,
            State::Select => 1,
            State::Confirm { .. } => 2,
            State::ConfirmClosing { .. } => 8,
            State::CompletedLoad { .. } => 6,
            State::CompletedLoadClosing { .. } => 7,
            State::Busy => 3,
            State::Success | State::Error(_) => 4,
            State::Exit => 5,
        };
        if self.phase.is_none() {
            self.clocks = AnimationClocks::default();
        }
        self.wait_marker = match (phase, self.wait_marker) {
            (3, Some((clock, false))) => Some((clock + delta_frames, false)),
            (3, _) => Some((0.0, false)),
            (4, Some((clock, _))) => Some((clock, true)),
            _ => None,
        };
        if self.phase != Some(phase) {
            if phase == 1 && self.phase == Some(0) {
                self.clocks.list = 0.0;
            }
            if phase == 2 || phase == 6 {
                self.clocks.confirmation = 0.0;
            }
            if phase == 7 || phase == 8 {
                self.completed_exit_clock = 0.0;
                self.point = None;
            }
            if phase == 5 {
                self.exit_clock = 0.0;
                self.point = None;
                self.scroll = None;
            }
            self.phase = Some(phase);
        }
        let advance = |id, clock| advance_visual_track(&page.members[&id], clock, delta_frames);
        let background = advance(12, self.clocks.background);
        self.clocks.background = background.clock;
        let list = advance(42, self.clocks.list);
        if phase != 0 && phase != 5 {
            self.clocks.list = list.clock;
        }
        let ask = advance(
            if phase == 6 || phase == 7 { 82 } else { 32 },
            self.clocks.confirmation,
        );
        if phase == 2 || phase == 6 {
            self.clocks.confirmation = ask.clock;
        }
        self.settled = if phase == 5 {
            let exit = advance(44, self.exit_clock);
            self.exit_clock = exit.clock;
            exit.finished
        } else if phase == 7 || phase == 8 {
            let exit = advance(if phase == 7 { 84 } else { 34 }, self.completed_exit_clock);
            self.completed_exit_clock = exit.clock;
            exit.finished
        } else {
            background.finished
                && (phase == 0 || list.finished)
                && (!(phase == 2 || phase == 6) || ask.finished)
        };
        advance_visual_state(
            self,
            page,
            window,
            self.clocks,
            self.mode.unwrap_or(DisplayMode::FourThree),
            delta_frames,
            self.settled,
        )
    }

    pub fn cursor_moving(&self) -> bool {
        self.point.is_some() && self.cursor_elapsed < 6.0
    }
    pub fn row_scroll_moving(&self) -> bool {
        self.scroll.is_some()
    }
    /// Call only after the model accepted Up/Down at a visible row edge.
    pub fn begin_row_scroll(
        &mut self,
        previous_first: u8,
        new_first: u8,
        new_selected: u8,
    ) -> io::Result<()> {
        let member = if new_first == previous_first + 1 {
            48
        } else if previous_first == new_first + 1 {
            50
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "row-scroll top delta must be one",
            ));
        };
        if self.scroll.is_some() {
            return Err(io::Error::other("row-scroll start while scrolling"));
        }
        self.scroll = Some((
            member,
            0.0,
            [
                Some(previous_first),
                Some(previous_first + 1),
                Some(previous_first + 2),
                Some(previous_first + 3),
                Some(new_selected),
            ],
        ));
        Ok(())
    }
}

/// Optional verification journal of the menu ticks actually accepted. It does not
/// drive input or clocks, and is disabled unless a fresh output path is given.
pub(crate) fn trace_tick(
    owner: &str,
    tick: u64,
    held: Option<u16>,
    pressed: Option<u16>,
    repeated: Option<u16>,
    window: &SaveLoadWindow,
    state: &SaveLoadVisualState,
) {
    use std::{
        io::Write,
        sync::{Mutex, OnceLock},
        time::Instant,
    };
    struct Trace {
        file: std::fs::File,
        start: Instant,
        rows: u32,
    }
    static TRACE: OnceLock<Option<Mutex<Trace>>> = OnceLock::new();
    let Some(trace)=TRACE.get_or_init(|| {
        let path=std::env::var_os("LYCORIS_SAVE_LOAD_PROBE")?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file)=>{
                let _=writeln!(file,"owner,tick,wall_us,held,pressed,repeated,state,slot,first,cursor_x,cursor_y,cursor_moving,row_track,row_clock,marker_position,marker_target,marker_rate,marker_track,marker_clock,marker_slide,line_clock");
                Some(Mutex::new(Trace {file,start:Instant::now(),rows:0}))
            },
            Err(error)=>{eprintln!("save-load.probe unavailable path={path:?}: {error}");None}
        }
    }) else {return};
    let Ok(mut trace) = trace.lock() else { return };
    if trace.rows >= 65536 {
        return;
    }
    let wall = trace.start.elapsed().as_micros();
    let mask = |v: Option<u16>| v.map(|v| v.to_string()).unwrap_or_default();
    let point = state.cursor.unwrap_or([f32::NAN; 2]);
    let row = state
        .scroll
        .as_ref()
        .map(|(id, clock, _)| (*id, *clock))
        .unwrap_or((0, 0.));
    let _ = writeln!(
        trace.file,
        "{owner},{tick},{wall},{},{},{},\"{:?}\",{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        mask(held),
        mask(pressed),
        mask(repeated),
        window.state(),
        window.selected_slot(),
        window.first_visible_slot(),
        point[0],
        point[1],
        state.cursor_moving(),
        row.0,
        row.1,
        state.scroll_current,
        state.scroll_target,
        state.scroll_rate,
        state.scroll_anim,
        state.scroll_clock,
        state.scroll_slide.unwrap_or(f32::NAN),
        state.line_clock
    );
    let _ = trace.file.flush();
    trace.rows += 1;
    if trace.rows == 65536 {
        eprintln!("save-load.probe reached65536 rows; recording stopped");
    }
}
// A zero step is the host's phase-observation operation, not a Run.
// Paf::advance intentionally handles a real Run crossing either clock boundary;
// calling that helper at (0,0) would incorrectly complete a newly started track.
fn advance_visual_track(track: &paf::Paf, clock: f32, step: f32) -> paf::Advance {
    let mode = paf::LoopMode::from_flags((track.attribute >> 8) as u8);
    if step == 0.0 {
        paf::Advance {
            clock,
            reversed: false,
            finished: matches!(mode, paf::LoopMode::Stop) && clock >= f32::from(track.duration),
        }
    } else {
        track.advance(clock, step, mode)
    }
}
fn selected_target(
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    clocks: AnimationClocks,
    mode: DisplayMode,
) -> io::Result<Option<(bool, u8, paf::Primitive, [i16; 2])>> {
    let (ask, row, id, animation, clock, object) = match window.state() {
        State::Confirm { yes, .. } => (
            true,
            if *yes { 0 } else { 1 },
            30,
            32,
            clocks.confirmation,
            if *yes { 6 } else { 7 },
        ),
        State::CompletedLoad { choice } => {
            let row = match choice {
                LoadChoice::Continue => 0,
                LoadChoice::StrongFromStart => 1,
                LoadChoice::Cancel => 2,
            };
            (
                true,
                row + 2,
                80,
                82,
                clocks.confirmation,
                6 + usize::from(row),
            )
        }
        State::Select => (
            false,
            window.selected_slot() - window.first_visible_slot(),
            40,
            42,
            clocks.list,
            21 + usize::from(window.selected_slot() - window.first_visible_slot()),
        ),
        _ => return Ok(None),
    };
    let plate = page.plate(id, animation, clock);
    let primitive = plate
        .evaluate(0.0, [0, 0])
        .primitives
        .get(object - 1)
        .cloned()
        .ok_or_else(|| io::Error::other("Save/Load cursor source target absent"))?;
    Ok(Some((ask, row, primitive, page.offset(id, mode))))
}
fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value < target {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}
/// The cursor's six-frame zero-tangent Hermite, and the scrollbar's index and
/// work steps. `window_settled` includes actual PAF/state-transition completion.
#[allow(clippy::too_many_arguments)]
pub fn advance_visual_state(
    state: &mut SaveLoadVisualState,
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    clocks: AnimationClocks,
    mode: DisplayMode,
    step: f32,
    window_settled: bool,
) -> io::Result<()> {
    if !step.is_finite() || step < 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Save/Load visual step must be finite and nonnegative",
        ));
    }
    if let Some((member, clock, _)) = &mut state.scroll {
        *clock += step;
        if *clock >= f32::from(page.members[member].duration) {
            state.scroll = None;
        }
    }
    if let Some((ask, row, p, offset)) = selected_target(page, window, clocks, mode)? {
        let position = p
            .position
            .ok_or_else(|| io::Error::other("Save/Load cursor target has no position"))?;
        let size = p
            .size
            .ok_or_else(|| io::Error::other("Save/Load cursor target has no size"))?;
        let scale = p.scale.unwrap_or([1.0, 1.0]);
        let target = [
            f32::from(position[0]) + f32::from(offset[0]),
            f32::from(position[1]) + f32::from(offset[1]) + f32::from(size[1]) * scale[1] - 5.0,
        ];
        if state.point != Some((ask, row)) {
            state.cursor_from = state.cursor.unwrap_or(target);
            state.cursor_to = target;
            state.cursor_elapsed = if state.cursor.is_some() { 0.0 } else { 6.0 };
            state.point = Some((ask, row));
            state.line_clock = 0.0;
        }
        if state.cursor_elapsed < 6.0 {
            state.cursor_elapsed = (state.cursor_elapsed + step).min(6.0);
            let t = state.cursor_elapsed / 6.0;
            let h = t * t * (3.0 - 2.0 * t);
            state.cursor = Some([
                state.cursor_from[0] + (state.cursor_to[0] - state.cursor_from[0]) * h,
                state.cursor_from[1] + (state.cursor_to[1] - state.cursor_from[1]) * h,
            ]);
        } else {
            state.cursor = Some(target);
            let line = &page.members[&8];
            state.line_clock = advance_visual_track(line, state.line_clock, step).clock;
        }
    }

    if step > 0.0 {
        state.orbit.run(state.cursor, state.point.is_some());
    }
    if matches!(window.state(), State::Select) && !state.cursor_moving() {
        state.highlight_row = Some(window.selected_slot() - window.first_visible_slot());
    }
    let list = page.plate(40, 42, clocks.list);
    let prims = item_window_draw::primitives(&list);
    let (Some(top), Some(bottom), Some(_anchor)) = (prims.first(), prims.get(23), prims.get(56))
    else {
        return Err(io::Error::other("Save/Load scroll anchors absent"));
    };
    let range = i32::from(bottom.position[1]) - i32::from(top.position[1]) + 1;
    let marker = item_window_draw::primitives(&page.members[&64]);
    let marker = marker
        .get(1)
        .ok_or_else(|| io::Error::other("Save/Load scrollbar marker absent"))?;
    let hidden = -10.0 - f32::from(marker.size[0]);
    let slide = state.scroll_slide.get_or_insert(hidden);
    let selected = window.selected_slot();
    let target = range as f32 / 98.0 * f32::from(selected - 1);
    if state.scroll_index != Some(selected) || state.scroll_target != target {
        state.scroll_target = target;
        state.scroll_rate = state
            .scroll_rate
            .max((target - state.scroll_current).abs() / 10.0);
        if *slide == hidden {
            state.scroll_current = target;
        }
        // Setting the index: the first index starts state 2; each accepted
        // selection arms the latch and unpauses the kept track.
        if state.scroll_index.is_none() {
            state.scroll_anim = 62;
            state.scroll_clock = 0.0;
        }
        state.scroll_changed = true;
        state.scroll_paused = false;
        state.scroll_index = Some(selected);
    }
    let shown = matches!(
        window.state(),
        State::Select
            | State::Confirm { .. }
            | State::ConfirmClosing { .. }
            | State::CompletedLoad { .. }
            | State::CompletedLoadClosing { .. }
    );
    if !shown || window_settled {
        *slide = approach(*slide, if shown { 0.0 } else { hidden }, 4.0 * step);
    }
    // The work step selects member 60+2 while moving down, 60+0 while moving
    // up, and 60+4 at a settled end. Setting the state does not restart a
    // track while its state is unchanged.
    let animation = if state.scroll_current < state.scroll_target {
        Some(62)
    } else if state.scroll_current > state.scroll_target {
        Some(60)
    } else if selected == 1 || selected == 99 {
        Some(64)
    } else {
        None
    };
    if let Some(animation) = animation
        && state.scroll_anim != animation
    {
        state.scroll_anim = animation;
        state.scroll_clock = 0.0;
        state.scroll_paused = false;
    }
    if animation == Some(64) {
        state.scroll_changed = true;
    }
    state.scroll_current = approach(
        state.scroll_current,
        state.scroll_target,
        state.scroll_rate * step,
    );
    if state.scroll_current == state.scroll_target {
        state.scroll_rate = 0.0;
    }
    // The work step consumes the latch or pauses. Motion of the scroll position
    // does not keep the PAF running. A zero-step host observation is not a Run.
    if step > 0.0 {
        if !state.scroll_changed {
            state.scroll_paused = true;
        }
        state.scroll_changed = false;
        if !state.scroll_paused {
            let track = &page.members[&state.scroll_anim];
            state.scroll_clock = advance_visual_track(track, state.scroll_clock, step).clock;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn compose(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    rows: &[RowMetadata],
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    mode: DisplayMode,
    clocks: AnimationClocks,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    compose_inner(
        None,
        items,
        images,
        page,
        window,
        rows,
        font,
        raster,
        mode,
        clocks,
        diagnostics,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn compose_with_state(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    rows: &[RowMetadata],
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    mode: DisplayMode,
    _clocks: AnimationClocks,
    diagnostics: &mut Vec<String>,
    state: &SaveLoadVisualState,
) -> io::Result<usize> {
    compose_inner(
        Some(state),
        items,
        images,
        page,
        window,
        rows,
        font,
        raster,
        mode,
        state.clocks,
        diagnostics,
    )
}

fn apply_selected_row_colours(plate: &mut paf::Paf, selected: u8) -> io::Result<()> {
    if selected >= 5 || plate.primitive_count < 5 {
        return Err(io::Error::other(
            "Save/Load selected background outside row pool",
        ));
    }
    let records = (0..5u16)
        .map(|row| {
            let colour = if row == u16::from(selected) {
                0x80dc_beb4u32
            } else {
                0x8080_8080
            };
            let operand = (0..4).flat_map(|_| colour.to_le_bytes()).collect();
            paf::Record {
                offset: 0,
                primitive: row,
                unknown: 0,
                mask: 1 << 20,
                bytes: 24,
                commands: vec![paf::Command {
                    slot: 10,
                    field: paf::Field::CornerColours,
                    kind: paf::CommandKind::Absolute,
                    operand,
                }],
            }
        })
        .collect();
    plate.blocks.push(paf::FrameBlock {
        offset: 0,
        timestamp: 0,
        record_count: 5,
        back_words: 0,
        forward_words: 0,
        records,
        consumed: 132,
    });
    Ok(())
}
// The controllers write the sprite position after the PAF has run; a missing
// position command is therefore valid source data, not a zero origin.
fn with_controller_position(
    plate: &paf::Paf,
    index: usize,
    position: [f32; 2],
) -> io::Result<paf::Paf> {
    if index >= usize::from(plate.primitive_count) || position.iter().any(|v| !v.is_finite()) {
        return Err(io::Error::other("Save/Load controller position invalid"));
    }
    let mut positioned = plate.clone();
    // The cursor and the scrollbar use cvt.w.s, then store the signed halfword.
    // Truncation shifts moving decorations.
    let operand = position
        .into_iter()
        .flat_map(|v| (v.round_ties_even() as i32 as i16).to_le_bytes())
        .collect();
    positioned.blocks.push(paf::FrameBlock {
        offset: 0,
        timestamp: 0,
        record_count: 1,
        back_words: 0,
        forward_words: 0,
        consumed: 24,
        records: vec![paf::Record {
            offset: 0,
            primitive: index as u16,
            unknown: 0,
            mask: 1 << 4,
            bytes: 12,
            commands: vec![paf::Command {
                slot: 2,
                field: paf::Field::Position,
                kind: paf::CommandKind::Absolute,
                operand,
            }],
        }],
    });
    Ok(positioned)
}
/// The save/load wait marker's running figure alone, drawn once for a host
/// to show: each pose of its run and its end pose, all in one plane area
/// about the figure's anchor, with straight alpha.
pub(crate) struct WaitRunner {
    /// `[x0, y0, x1, y1]` plane units about the anchor, every pose's area.
    pub(crate) area: [f64; 4],
    /// Each run pose with the clock it starts at, in order.
    pub(crate) poses: Vec<(f32, crate::touch_bar_art::Picture)>,
    /// The run poses' loop, in frames.
    pub(crate) period: f32,
    /// How far the run carries the figure each frame, in plane units.
    pub(crate) step: f32,
    pub(crate) end: crate::touch_bar_art::Picture,
}

/// Setup 70 with loop 74 (the poses) and track 72 (the run); 76 is the end.
pub(crate) fn wait_runner(source: &dyn AssetSource, build: GameBuild) -> io::Result<WaitRunner> {
    const SCALE: f64 = 8.0;
    let page = SaveLoadPage::load(source, build)?;
    let at = |track: u16, clock: f32| {
        let mut marker = page.members[&70].clone();
        item_window_draw::replay_paf_animation(&mut marker, &page.members[&track], clock);
        marker
    };
    let draw = |marker: &paf::Paf| -> io::Result<(Vec<OverlayItem>, Vec<OverlayImage>)> {
        let (mut items, mut images, mut sequence) = (Vec::new(), Vec::new(), 0x18000);
        draw_object(
            &mut items,
            &mut images,
            &page,
            marker,
            1,
            [0.0, 0.0],
            None,
            None,
            DisplayMode::FourThree,
            &mut sequence,
        )?;
        Ok((items, images))
    };
    let x = |marker: &paf::Paf| -> io::Result<f32> {
        item_window_draw::primitives(marker)
            .get(1)
            .map(|sprite| f32::from(sprite.position[0]))
            .ok_or_else(|| io::Error::other("Save/Load wait marker figure absent"))
    };
    let step = x(&at(72, 1.0))? - x(&at(72, 0.0))?;
    let period = f32::from(page.members[&74].duration.max(1));
    let mut drawn = Vec::new();
    let mut last = None;
    for clock in 0..page.members[&74].duration.max(1) {
        let (marker, clock) = (at(74, f32::from(clock)), f32::from(clock));
        let pose = item_window_draw::primitives(&marker)
            .get(1)
            .and_then(|sprite| sprite.page)
            .map(|page| format!("{page:?}"));
        let uv = format!("{:?}", marker.evaluate(0.0, [0, 0]).primitives.get(1));
        if last.as_ref() != Some(&(pose.clone(), uv.clone())) {
            drawn.push((clock, draw(&marker)?));
            last = Some((pose, uv));
        }
    }
    let end = draw(&at(76, 0.0))?;
    let mut area: Option<[f64; 4]> = None;
    for (items, _) in drawn.iter().map(|(_, pose)| pose).chain([&end]) {
        if let Some(b) = crate::touch_bar_art::bounds(items) {
            area = Some(area.map_or(b, |a| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            }));
        }
    }
    let area = area.ok_or_else(|| io::Error::other("Save/Load wait marker draws nothing"))?;
    let picture = |(items, images): &(Vec<OverlayItem>, Vec<OverlayImage>)| {
        straight_alpha(
            &crate::touch_bar_art::rasterize_over(items, images, area, SCALE, false, [0; 3])?,
            &crate::touch_bar_art::rasterize_over(items, images, area, SCALE, false, [255; 3])?,
        )
    };
    let poses = drawn
        .iter()
        .map(|(clock, pose)| Ok((*clock, picture(pose)?)))
        .collect::<io::Result<Vec<_>>>()?;
    let end = picture(&end)?;
    // The area ends at the lowest inked row of any pose: the figure's feet.
    let inked = poses
        .iter()
        .map(|(_, picture)| picture)
        .chain([&end])
        .filter_map(|picture| {
            let width = picture.width as usize * 4;
            picture
                .rgba
                .chunks_exact(width.max(4))
                .rposition(|row| row.chunks_exact(4).any(|pixel| pixel[3] > 0))
        })
        .max()
        .ok_or_else(|| io::Error::other("Save/Load wait marker has no ink"))?;
    let rows = inked + 1;
    let crop = |picture: crate::touch_bar_art::Picture| crate::touch_bar_art::Picture {
        rgba: picture.rgba[..rows * picture.width as usize * 4].to_vec(),
        height: rows as u32,
        width: picture.width,
    };
    let poses = poses
        .into_iter()
        .map(|(clock, picture)| (clock, crop(picture)))
        .collect();
    let area = [area[0], area[1], area[2], area[1] + rows as f64 / SCALE];
    Ok(WaitRunner {
        area,
        poses,
        period,
        step,
        end: crop(end),
    })
}

/// The picture with straight alpha, from the same drawing over black and
/// over white.
fn straight_alpha(
    black: &crate::touch_bar_art::Picture,
    white: &crate::touch_bar_art::Picture,
) -> io::Result<crate::touch_bar_art::Picture> {
    if black.rgba.len() != white.rgba.len() {
        return Err(io::Error::other(
            "Save/Load wait marker pictures differ in size",
        ));
    }
    let rgba = black
        .rgba
        .chunks_exact(4)
        .zip(white.rgba.chunks_exact(4))
        .flat_map(|(b, w)| {
            let cover = (0..3)
                .map(|i| 255 - i32::from(w[i]) + i32::from(b[i]))
                .max()
                .unwrap_or(0);
            let alpha = cover.clamp(0, 255);
            let colour = |i: usize| {
                if alpha == 0 {
                    0
                } else {
                    (i32::from(b[i]) * 255 / alpha).clamp(0, 255) as u8
                }
            };
            [colour(0), colour(1), colour(2), alpha as u8]
        })
        .collect();
    Ok(crate::touch_bar_art::Picture {
        width: black.width,
        height: black.height,
        rgba,
    })
}

fn draw_object(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    plate: &paf::Paf,
    index: usize,
    position: [f32; 2],
    scale: Option<[f32; 2]>,
    priority: Option<u16>,
    mode: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let positioned = with_controller_position(plate, index, position)?;
    let plate = &positioned;
    let evaluated = plate.evaluate(0.0, [0, 0]);
    let p = evaluated
        .primitives
        .get(index)
        .ok_or_else(|| io::Error::other("Save/Load source visual object absent"))?;
    let word = p
        .page()
        .ok_or_else(|| io::Error::other("Save/Load source visual page absent"))?;
    let slot = word.texture_slot(0, 18);
    let source = match slot {
        1 => &page.pages[2],
        17 => &page.pages[0],
        18 => &page.pages[1],
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Save/Load cursor texture{slot} unowned"),
            ));
        }
    };
    let b = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: 0xC52A_0000_0000_0000
            | (u64::from(slot) << 32)
            | (u64::from(b.clut_block) << 16)
            | (u64::from(b.psm) << 8)
            | u64::from(b.csa),
        revision: 1,
    };
    let dimensions = if let Some(i) = images.iter().find(|i| i.key == key) {
        i.dimensions
    } else {
        let rgba = source.rgba(&b, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let size = rgba.dimensions;
        images.push(OverlayImage::new(key, &rgba)?);
        size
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
        scale,
        ..Default::default()
    };
    let draw = paf_draw::SequenceDraw {
        paf: plate,
        clock: 0.0,
        offset: [0, 0],
        seed: window_attribute_seed(mode),
        priority: priority.unwrap_or(p.depth.unwrap_or(995) as u16),
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &overrides)?;
    *sequence = paf_draw::next_sequence(*sequence, &composed);
    let start = items.len();
    items.extend(composed.items);
    widen_window_primitive(&mut items[start..], mode, plate, index);
    Ok(())
}
fn draw_visuals(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &SaveLoadPage,
    window: &SaveLoadWindow,
    state: &SaveLoadVisualState,
    clocks: AnimationClocks,
    mode: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    if let Some((clock, ended)) = state.wait_marker {
        // Setup 70 plays loops 72 and 74 together; the end pose is 76.
        let mut marker = page.members[&70].clone();
        if ended {
            item_window_draw::replay_paf_animation(&mut marker, &page.members[&76], 0.0);
        } else {
            for id in [72, 74] {
                let track = &page.members[&id];
                let period = f32::from(track.duration.max(1));
                item_window_draw::replay_paf_animation(&mut marker, track, clock % period);
            }
        }
        let prims = item_window_draw::primitives(&marker);
        if let Some(sprite) = prims.get(1) {
            let offset = page.offset(70, mode);
            draw_object(
                items,
                images,
                page,
                &marker,
                1,
                [
                    f32::from(sprite.position[0]) + f32::from(offset[0]),
                    f32::from(sprite.position[1]) + f32::from(offset[1]),
                ],
                None,
                None,
                mode,
                sequence,
            )?;
        }
    }
    if let Some((_, _, target, offset)) = selected_target(page, window, clocks, mode)? {
        let feather_depth = page.members[&2]
            .evaluate(0.0, [0, 0])
            .primitives
            .first()
            .and_then(|p| p.depth)
            .ok_or_else(|| io::Error::other("Save/Load feather depth absent"))?;
        crate::cursor_orbit_draw::draw(
            items,
            &state.orbit.orbit,
            feather_depth.wrapping_add(1) as u16,
            mode,
            sequence,
        );
        if !state.cursor_moving() {
            let line = page.plate(4, 8, state.line_clock);
            let source = line.evaluate(0.0, [0, 0]);
            let p = source
                .primitives
                .first()
                .ok_or_else(|| io::Error::other("Save/Load line absent"))?;
            let size = p
                .size
                .ok_or_else(|| io::Error::other("Save/Load line size absent"))?;
            let target_size = target.size.unwrap_or([0, 0]);
            let target_scale = target.scale.unwrap_or([1.0, 1.0]);
            let position = target.position.unwrap_or([0, 0]);
            if size.contains(&0) {
                return Err(io::Error::other("Save/Load line divisor is zero"));
            }
            draw_object(
                items,
                images,
                page,
                &line,
                0,
                [
                    f32::from(position[0]) + f32::from(offset[0]),
                    f32::from(position[1]) + f32::from(offset[1]),
                ],
                Some([
                    f32::from(target_size[0]) * target_scale[0] / f32::from(size[0]),
                    f32::from(target_size[1]) * target_scale[1] / f32::from(size[1]),
                ]),
                Some(target.depth.unwrap_or(995).saturating_sub(1) as u16),
                mode,
                sequence,
            )?;
        }
        if let Some(position) = state.cursor {
            draw_object(
                items,
                images,
                page,
                &page.members[&2],
                0,
                position,
                None,
                None,
                mode,
                sequence,
            )?;
        }
    }
    if state.scroll_index.is_some() {
        let list = page.plate(40, 42, clocks.list);
        let p = item_window_draw::primitives(&list);
        let top = &p[0];
        let anchor = &p[56];
        let marker = page.plate(
            64,
            if state.scroll_anim == 0 {
                64
            } else {
                state.scroll_anim
            },
            state.scroll_clock,
        );
        let m = item_window_draw::primitives(&marker);
        let hidden = -10.0 - f32::from(m[1].size[0]);
        let slide = state.scroll_slide.unwrap_or(hidden);
        if slide != hidden {
            let offset = page.offset(40, mode);
            let quarter = (f32::from(top.size[1]) * top.scale[1]) as i32 >> 2;
            let x = (f32::from(anchor.position[0]) + f32::from(anchor.size[0]) * anchor.scale[0]
                - 10.0)
                .round_ties_even() as i32;
            draw_object(
                items,
                images,
                page,
                &marker,
                1,
                [
                    x as f32 + slide + f32::from(offset[0]),
                    f32::from(top.position[1]) - quarter as f32
                        + state.scroll_current
                        + f32::from(offset[1]),
                ],
                None,
                Some(anchor.depth.saturating_add(2) as u16),
                mode,
                sequence,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/save_load_draw/platform_text_tests.rs"]
mod platform_text_tests;
