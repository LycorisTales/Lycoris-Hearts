//! Source-authored camp Items browse plate and live inventory content.
use lycoris_engine::world::game_mode::{CARD_NAME_TEXT, CARD_SKILL_TEXT, CampText, CampWindowKey};
use std::{collections::BTreeMap, io};

use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{
        MessagePacket,
        layout::SpacingTable,
        window_items::{CampItemRow, CampItemsChild},
    },
    world::{
        camp_items_parent::CampItemsParent,
        game_mode::{
            CampItemsFocus, CampItemsView, CampMenu, CampPage, ITEMS_BACK_EXIT_FRAMES,
            ITEMS_INFO_EXIT_FRAMES, ITEMS_LIST_EXIT_FRAMES, ITEMS_TAB_EXIT_FRAMES,
        },
    },
};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    sprites,
    view::DisplayMode,
};
use lycoris_session_assets::item_window::{ItemDescriptions, ItemIcons, ItemNameWords};

use crate::{
    camp_dynamic_draw,
    camp_menu_draw::{self, CampMenuPage},
    item_window_draw::{self, CampCardPage},
    live_message::{GlyphRaster, MAX_TOKENS},
};

/// Item ids 0x2A1..0x2D2 are kind 4 (books).
const BOOK_COUNT: u16 = 50;

/// One save screen title packet and the tiles its local glyphs draw from.
struct SaveLoadTitle {
    packet: Vec<u8>,
    tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
}

/// Message data 4 packets 26 and 27, the save screen's Save and Load titles
/// (`save_load_draw`).
fn load_save_load_titles(source: &dyn AssetSource, build: GameBuild) -> Option<[SaveLoadTitle; 2]> {
    let menu = lycoris_session_assets::item_window::read_message_data(source, 4).ok()?;
    let title = |packet| {
        lycoris_session_assets::message_asset_from_rmf(&menu, packet, build)
            .ok()
            .flatten()
            .map(|asset| SaveLoadTitle {
                packet: asset.packet.to_vec(),
                tiles: asset.local_tiles.clone(),
            })
    };
    Some([title(26)?, title(27)?])
}

pub struct CampItemsPage {
    members: BTreeMap<u16, paf::Paf>,
    aliases: Vec<i16>,
    names: ItemNameWords,
    descriptions: ItemDescriptions,

    details: ItemDescriptions,
    /// The tactics names (camp message member 1/3).
    tactics_names: ItemDescriptions,

    pictures: BTreeMap<u16, u16>,
    picture_pages: BTreeMap<u16, paf::TexturePageImage>,
    icons: ItemIcons,
    labels: BTreeMap<u16, Vec<u8>>,
    label_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,

    ctrl_info_text: Vec<u8>,
    /// The same packet with its Circle and Cross prompts traded, for a bar
    /// opened with the other confirm button than the disc's own.
    ctrl_info_swapped_text: Vec<u8>,
    /// The disc's own prompts confirm with Circle.
    ctrl_info_circle_confirms: bool,
    ctrl_info_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
    /// The save screen's titles, message data 4 packets 26 ("Save") and 27
    /// ("Load") with their local glyph tiles, for the Save/Load choice of mod
    /// feature `camp-save`. `None` when the feature is off or the disc does
    /// not give them; only that window goes without.
    save_load_titles: Option<[SaveLoadTitle; 2]>,
    /// Book message data 10.., indexed by book; one RMF page per packet. A book
    /// whose data is absent or malformed is `None`.
    books: Vec<Option<ItemDescriptions>>,
}

impl CampItemsPage {
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 5, crate::live_message::MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("camp Items PAF archive 5 absent"))?;
        let limits = paf::Limits::default();
        let kods = archive.kods()?;
        let aliases = (0..kods.count)
            .map(|id| {
                if kods.has_second_table {
                    kods.raw(id, true).map(|v| v as i16)
                } else {
                    Ok(0)
                }
            })
            .collect::<io::Result<Vec<_>>>()?;
        let mut members = BTreeMap::new();
        for id in (70..=141).chain(370..=381).chain([
            4, 5, 6, 8, 350, 352, 516, 518, 520, 522, 524, 758, 759, 760, 761, 470, 472, 474, 2,
            360, 362, 364,
        ]) {
            if let Some(member) = archive.member(id, &limits)? {
                members.insert(id as u16, member);
            }
        }
        for required in [
            4, 6, 8, 70, 350, 352, 72, 74, 82, 84, 86, 88, 92, 102, 104, 106, 108, 110, 112, 114,
            116, 118, 120, 122, 124, 126, 128, 130, 132, 134, 136, 370, 516, 518, 520, 522, 524,
            758, 760,
        ] {
            if !members.contains_key(&required) {
                return Err(io::Error::other(format!(
                    "camp Items PAF member {required} absent"
                )));
            }
        }

        let generic = lycoris_session_assets::item_window::read_message_data(source, 5)?;
        let mut labels = BTreeMap::new();
        let mut label_tiles = None;

        // Packet 32 is the order-get window's message (0x20). 0x36/0x37 are
        // the item warning window's message ids. 0..3 are the ability
        // window's row labels.
        for packet in (0..=3u16)
            .chain(19..=26)
            .chain(28..=32)
            .chain(44..=45)
            .chain(54..=55)
        {
            let asset = lycoris_session_assets::message_asset_from_rmf(&generic, packet, build)?
                .ok_or_else(|| {
                    io::Error::other(format!("camp Items message 5 packet {packet} absent"))
                })?;
            if label_tiles.is_none() {
                label_tiles = asset.local_tiles.clone();
            }
            labels.insert(packet, asset.packet.to_vec());
        }
        let ctrl_info = lycoris_session_assets::message_asset_from_rmf(&generic, 27, build)?
            .ok_or_else(|| io::Error::other("camp message 5 packet 27 absent"))?;
        let parameters = lycoris_assets::item_parameters::PreparedItemParameters::load(
            source,
            2 * 1024 * 1024,
            2 * 1024 * 1024,
            1024,
        )?;
        let table = parameters.table()?;
        let mut pictures = BTreeMap::new();
        let mut picture_pages = BTreeMap::new();
        for item in 0..1024u16 {
            let Ok(record) = table.record(u32::from(item)) else {
                continue;
            };
            let picture = u16::from_le_bytes([record.bytes()[2], record.bytes()[3]]);
            if picture == 0 {
                continue;
            }
            pictures.insert(item, picture);
            if let std::collections::btree_map::Entry::Vacant(entry) = picture_pages.entry(picture)
            {
                entry.insert(lycoris_session_assets::item_window::read_texture_page(
                    source,
                    2,
                    usize::from(picture),
                )?);
            }
        }
        Ok(Self {
            members,
            aliases,
            names: ItemNameWords::load(source, build)?,
            descriptions: ItemDescriptions::load(source, build)?,
            details: ItemDescriptions::load_member(source, build, 1, 10)?,
            tactics_names: ItemDescriptions::load_member(source, build, 1, 3)?,
            pictures,
            picture_pages,
            icons: ItemIcons::load(source)?,
            labels,
            label_tiles,
            ctrl_info_text: ctrl_info.packet.to_vec(),
            ctrl_info_swapped_text: swap_confirm_glyphs(&ctrl_info.packet)?,
            ctrl_info_circle_confirms: build == GameBuild::Japan,
            ctrl_info_tiles: ctrl_info.local_tiles.clone(),
            save_load_titles: crate::mods_state::feature_enabled("camp-save")
                .then(|| load_save_load_titles(source, build))
                .flatten(),
            books: (0..BOOK_COUNT)
                .map(|book| {
                    lycoris_session_assets::item_window::read_message_data(
                        source,
                        lycoris_engine::world::camp_book::BOOK_MESSAGE_BASE + book,
                    )
                    .and_then(|bytes| ItemDescriptions::from_rmf(&bytes, build))
                    .ok()
                })
                .collect(),
        })
    }

    fn label(&self, packet: u16) -> Option<&[u8]> {
        self.labels.get(&packet).map(Vec::as_slice)
    }
    fn label_tiles(&self) -> Option<&lycoris_formats::font::TilePage> {
        self.label_tiles.as_deref()
    }

    fn member(&self, id: u16) -> io::Result<&paf::Paf> {
        self.members
            .get(&id)
            .ok_or_else(|| io::Error::other(format!("camp Items PAF member {id} absent")))
    }

    fn member_for(&self, id: u16, mode: DisplayMode) -> io::Result<(u16, &paf::Paf)> {
        if mode == DisplayMode::SixteenNine {
            let revised = id.saturating_add(1);
            if let Some(member) = self.members.get(&revised)
                && member.duration != u16::MAX
            {
                return Ok((revised, member));
            }
        }
        Ok((id, self.member(id)?))
    }
    fn offset(&self, id: u16, mode: DisplayMode) -> [i16; 2] {
        [
            if mode == DisplayMode::SixteenNine {
                self.aliases.get(usize::from(id)).copied().unwrap_or(0)
            } else {
                0
            },
            0,
        ]
    }
}

/// The Save/Load choice of mod feature `camp-save`, open on the Top rows:
/// the Items page's Use/Discard window (PAF5 member 86 with its entry 88,
/// the highlight objects 2 and 4 left out) moved beside the Load row by
/// [`CAMP_SAVE_LOAD_CHOICE_SHIFT`], with the save screen's Save and Load
/// titles in its text objects 3 and 5. The camp cursor stands on them.
///
/// [`CAMP_SAVE_LOAD_CHOICE_SHIFT`]: lycoris_engine::world::game_mode::CAMP_SAVE_LOAD_CHOICE_SHIFT
#[allow(clippy::too_many_arguments)]
pub fn draw_save_load_choice(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    menu: &CampMenu,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    use lycoris_engine::world::game_mode::CAMP_SAVE_LOAD_CHOICE_SHIFT as SHIFT;
    let Some(choice) = menu
        .save_load_choice
        .filter(|_| menu.active && menu.page == CampPage::Top)
    else {
        return Ok(0);
    };
    let before = items.len();
    let mut sequence = 0x1A800;
    let member = |id| source.member_for(id, mode).map(|(_, plate)| plate);
    let mut panel = member(86)?.clone();
    item_window_draw::replay_paf_animation(&mut panel, member(88)?, choice.clock());
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &panel,
        86,
        &mut sequence,
        55,
        SHIFT,
        mode,
        &[],
        &[2, 4],
        diagnostics,
    )?;
    let Some(titles) = source.save_load_titles.as_ref() else {
        return Ok(items.len() - before);
    };
    let alias = source.offset(86, mode);
    let anchor = [
        alias[0].wrapping_add(SHIFT[0]),
        alias[1].wrapping_add(SHIFT[1]),
    ];
    for ((object, packet), title) in [(3usize, 26u64), (5, 27)].into_iter().zip(titles) {
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &panel,
            object,
            Some(&title.packet),
            title.tiles.as_deref(),
            anchor,
            0xC51A_5800 + packet,
            mode,
            None,
            None,
            None,
            &mut sequence,
            diagnostics,
        )?;
    }
    Ok(items.len() - before)
}

/// The idle control bar: PAF 350's plate and ticker, with PAF 352's lift once
/// the pad is touched.
///
/// `extent_x` is how far the picture extends the composed frame across (1 in
/// 4:3, 16:9 and Fit in a window of the base's shape). The bar is authored to
/// start just past the 4:3 frame's right edge; in a wider picture that point
/// is on screen, so the bar starts at the picture's right edge instead and
/// travels the extra way at its own speed, reaching each authored position
/// that much later. The engine's clock is untouched.
#[allow(clippy::too_many_arguments)]
/// The circle and cross button glyphs.
const CIRCLE_GLYPH: u16 = 0xC010;
const CROSS_GLYPH: u16 = 0xC011;

/// `packet` with every circle glyph drawn as a cross and every cross glyph as
/// a circle.
fn swap_confirm_glyphs(packet: &[u8]) -> io::Result<Vec<u8>> {
    let style = item_window_draw::camp_text_style([1.0, 1.0]);
    let parsed = MessagePacket::parse(0, packet, style, MAX_TOKENS)?;
    let mut swapped = packet.to_vec();
    for token in &parsed.tokens {
        let word = match token.glyph() {
            Some(CIRCLE_GLYPH) => CROSS_GLYPH,
            Some(CROSS_GLYPH) => CIRCLE_GLYPH,
            _ => continue,
        };
        swapped
            .get_mut(token.offset..token.offset + 2)
            .ok_or_else(|| io::Error::other("control-info glyph outside its packet"))?
            .copy_from_slice(&word.to_le_bytes());
    }
    Ok(swapped)
}

pub fn draw_ctrl_info(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    menu: &CampMenu,
    mode: DisplayMode,
    extent_x: f32,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let base = source.member(350)?;
    let exit = source.member(352)?;
    let mut sequence = 0x001C_0000;
    // Each window's packet message as the engine's text pool left it: no
    // slot, no text sprites.
    use lycoris_engine::world::game_mode::CampWindowKey;
    let texts = [
        menu.text.message(CampWindowKey::CtrlInfo, 4),
        menu.text.message(CampWindowKey::CtrlInfoExit, 4),
    ];
    for (window, text) in [menu.ctrl_info, menu.ctrl_info_exit].into_iter().zip(texts) {
        let Some(window) = window else {
            continue;
        };
        if window
            .exit_clock()
            .is_some_and(|clock| clock >= f32::from(exit.duration))
        {
            continue;
        }
        let packet = if window.circle_confirms() == source.ctrl_info_circle_confirms {
            &source.ctrl_info_text
        } else {
            &source.ctrl_info_swapped_text
        };
        // PAF352's relative 0 -> -60 lift (the same on all four objects)
        // lies over the running ticker.
        let lift = window
            .exit_clock()
            .and_then(|clock| {
                exit.evaluate(clock, [0, 0])
                    .primitives
                    .first()
                    .and_then(|primitive| primitive.position)
            })
            .unwrap_or([0, 0]);
        let draw = |items: &mut Vec<OverlayItem>,
                    images: &mut Vec<OverlayImage>,
                    clock: f32,
                    sequence: &mut u32,
                    diagnostics: &mut Vec<String>|
         -> io::Result<()> {
            // PAF350 interpolates its own two keys.
            camp_menu_draw::emit_source_member_at(
                items,
                images,
                textures,
                base,
                350,
                sequence,
                40,
                lift,
                mode,
                &[],
                &[3],
                clock,
                diagnostics,
            )?;
            // draw_packet lays object 4 from its authored pose; shift it by
            // the ticker's travel since then and the exit lift.
            let object4 = |clock: f32| {
                base.evaluate(clock, [0, 0])
                    .primitives
                    .get(3)
                    .and_then(|primitive| primitive.position)
                    .unwrap_or([0, 0])
            };
            let [from, to] = [object4(0.0), object4(clock)];
            let offset = source.offset(350, mode);
            let anchor = [
                offset[0] + (to[0] - from[0]) + lift[0],
                offset[1] + (to[1] - from[1]) + lift[1],
            ];

            let text_start = items.len();

            draw_packet_pooled(
                items,
                images,
                font,
                raster,
                base,
                4,
                Some(packet),
                source.ctrl_info_tiles.as_deref(),
                anchor,
                0xC51A_0027,
                mode,
                None,
                Some(0x8080_8080),
                text.as_ref(),
                sequence,
                diagnostics,
            )
            .map_err(|error| io::Error::other(format!("CtrlInfo packet27: {error}")))?;
            camp_dynamic_draw::widen_plane_items(&mut items[text_start..], mode);
            Ok(())
        };
        // Where the bar's left end starts, and how fast it travels: measured
        // over frames 2 to 10, because the first step is a half one (0.75 of
        // a plane unit, then 1.5 a frame).
        let mut lead = 0.0f32;
        let mut speed = 0.0f64;
        if extent_x > 1.0 {
            let left_at = |clock: f32| -> io::Result<Option<f64>> {
                let (mut scratch, mut scratch_images) = (Vec::new(), Vec::new());
                draw(
                    &mut scratch,
                    &mut scratch_images,
                    clock,
                    &mut 0,
                    &mut Vec::new(),
                )?;
                Ok(left_edge(&scratch))
            };
            if let (Some(start), Some(early), Some(late)) =
                (left_at(0.0)?, left_at(2.0)?, left_at(10.0)?)
                && late < early
            {
                let edge =
                    f64::from(lycoris_render::overlay::PLANE_WIDTH / 2) * f64::from(extent_x);
                speed = (early - late) / 8.0;
                lead = ((edge - start) / speed).max(0.0) as f32;
            }
        }
        // In a wider picture the bar's whole run is that much longer at both
        // ends: it comes in from the picture's right edge and, once its
        // animation is over (its tail just past the 4:3 frame's left edge),
        // keeps its speed until that tail is past the picture's left edge.
        // Then nothing is drawn. The last frame's pose is one frame short of
        // the duration, where the plate's own animation starts over.
        let end = f32::from(base.duration);
        let shown = window.clock() - lead;
        let (pose, shift) = if extent_x > 1.0 && speed > 0.0 {
            if shown >= end + lead {
                continue;
            }
            let last = end - 1.0;
            if shown < 0.0 {
                (0.0, speed * f64::from(-shown))
            } else if shown > last {
                (last, -speed * f64::from(shown - last))
            } else {
                (shown, 0.0)
            }
        } else {
            (window.clock().min(end), 0.0)
        };
        let start = items.len();
        draw(items, images, pose, &mut sequence, diagnostics)?;
        if shift != 0.0 {
            shift_across(&mut items[start..], shift);
        }
    }
    Ok(items.len() - before)
}

/// The least plane x of a list's plane items.
fn left_edge(items: &[OverlayItem]) -> Option<f64> {
    items
        .iter()
        .filter(|item| item.space == lycoris_render::overlay::Space::Plane)
        .map(|item| match item.kind {
            lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } => points
                .iter()
                .map(|point| f64::from_bits(point[0]))
                .fold(f64::INFINITY, f64::min),
            _ => item.rect[0],
        })
        .filter(|x| x.is_finite())
        .reduce(f64::min)
}

/// Move plane items across by `distance` plane units.
fn shift_across(items: &mut [OverlayItem], distance: f64) {
    for item in items {
        if item.space != lycoris_render::overlay::Space::Plane {
            continue;
        }
        item.rect[0] += distance;
        if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[0] = (f64::from_bits(point[0]) + distance).to_bits();
            }
        }
    }
}

const DIMMED_TEXT: u32 = 0x8028_2828;

#[allow(clippy::too_many_arguments)]
fn draw_packet(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    object: usize,
    bytes: Option<&[u8]>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    anchor: [i16; 2],
    key: u64,
    mode: DisplayMode,
    pitch: Option<i32>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_packet_coloured(
        items,
        images,
        font,
        raster,
        plate,
        object,
        bytes,
        local_tiles,
        anchor,
        key,
        mode,
        pitch,
        None,
        sequence,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_packet_coloured(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    object: usize,
    bytes: Option<&[u8]>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    anchor: [i16; 2],
    key: u64,
    mode: DisplayMode,
    pitch: Option<i32>,
    message_colour: Option<u32>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_packet_scaled(
        items,
        images,
        font,
        raster,
        plate,
        object,
        bytes,
        local_tiles,
        anchor,
        key,
        mode,
        pitch,
        message_colour,
        None,
        None,
        sequence,
        diagnostics,
    )
}

/// [`draw_packet_coloured`] for a camp message object the engine ran through
/// the text pool (`pool`: what it left; `None` draws it whole).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_packet_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    object: usize,
    bytes: Option<&[u8]>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    anchor: [i16; 2],
    key: u64,
    mode: DisplayMode,
    pitch: Option<i32>,
    message_colour: Option<u32>,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_packet_scaled(
        items,
        images,
        font,
        raster,
        plate,
        object,
        bytes,
        local_tiles,
        anchor,
        key,
        mode,
        pitch,
        message_colour,
        None,
        pool,
        sequence,
        diagnostics,
    )
}

/// [`draw_packet_coloured`] with the text object's glyph scale replaced
/// when `scale` is given.
#[allow(clippy::too_many_arguments)]
fn draw_packet_scaled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    object: usize,
    bytes: Option<&[u8]>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    anchor: [i16; 2],
    key: u64,
    mode: DisplayMode,
    pitch: Option<i32>,
    message_colour: Option<u32>,
    scale: Option<[f32; 2]>,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let Some(bytes) = bytes else {
        return Ok(0);
    };
    // A message the text pool gave no slot has no sprites; its glyphs with
    // no cell are laid as text output lays them.
    if pool.is_some_and(|text| !text.shown()) {
        return Ok(0);
    }
    let prims = item_window_draw::primitives(plate);
    let Some(primitive) = prims.get(object - 1) else {
        return Ok(0);
    };
    let style = item_window_draw::camp_text_style(scale.unwrap_or(primitive.scale));
    let packet = MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
    let mut laid = match pool {
        Some(text) => packet.simple_page_dropping(
            [0, 0],
            style,
            &SpacingTable::new(font),
            &text.dropped_set(),
        ),
        None => packet.simple_page_with_style([0, 0], style, &SpacingTable::new(font)),
    };
    if let Some(pitch) = pitch {
        lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, pitch);
    }
    let start = items.len();
    let drawn = camp_dynamic_draw::draw_laid_with_local(
        items,
        images,
        font,
        local_tiles,
        raster,
        plate,
        object - 1,
        anchor,
        laid,
        key,
        message_colour,
        item_window_draw::camp_text_bank(),
        sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, object - 1);
    Ok(drawn)
}

fn draw_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    sheet: &paf::TexturePageImage,
    source: &CampItemsPage,
    primitive: &item_window_draw::CardPrimitive,
    anchor: [i16; 2],
    item: u16,
    sequence: &mut u32,
) -> io::Result<()> {
    let Some(icon) = source.icons.icon(item) else {
        return Ok(());
    };
    let binding = paf::PageBinding {
        psm: sheet
            .image(crate::live_message::MAX_PAGE_BYTES)
            .map(|image| u8::try_from(image.psm).unwrap_or(paf::PSMT4HL))
            .unwrap_or(paf::PSMT4HL),
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa: icon.palette,
        nibble: None,
    };
    let rgba = sheet.rgba(
        &binding,
        crate::live_message::MAX_PAGE_BYTES,
        crate::live_message::MAX_PAGE_TEXELS,
        crate::live_message::MAX_PAGE_BYTES,
    )?;
    let key = TextureKey {
        id: 0xC51A_3000 + u64::from(icon.palette),
        revision: 1,
    };
    if !images.iter().any(|held| held.key == key) {
        images.push(OverlayImage::new(key, &rgba)?);
    }
    let uv = sprites::page_uv(icon.source_uv, icon.size, rgba.dimensions)?;
    let rect = sprites::plane_sprite(
        [
            primitive.position[0].saturating_add(anchor[0]),
            primitive.position[1].saturating_add(anchor[1]),
        ],
        [0, 0],
        icon.size,
        [1.0, 1.0],
    )
    .rect;
    let mut quad = overlay::plane_quad(
        rect,
        [primitive.colour; 4],
        Some(TextureRef { key, uv }),
        u16::try_from(primitive.depth).unwrap_or(924),
        *sequence,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    *sequence = sequence.saturating_add(1);
    Ok(())
}

fn detail_picture_alpha(entry_clock: f32) -> Option<u32> {
    (entry_clock >= 3.0).then(|| ((entry_clock - 2.0) * 16.0).clamp(0.0, 128.0) as u32)
}

#[allow(clippy::too_many_arguments)]
fn draw_detail_picture(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    plate: &paf::Paf,
    index: usize,
    page: &paf::TexturePageImage,
    picture: u16,
    alpha: u32,
    translate: [i16; 2],
    mode: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let evaluated = plate.evaluate(0.0, [0, 0]);
    if index >= evaluated.primitives.len() {
        return Ok(());
    }
    let image = page.image(crate::live_message::MAX_PAGE_BYTES)?;
    let psm = u8::try_from(image.psm).unwrap_or(paf::PSMT8H);
    let binding = paf::PageBinding {
        psm,
        tcc: 1,
        tfx: 0,
        four_bit: matches!(psm, 0x14 | 0x24 | 0x2C),
        clut_block: 0,
        csa: 0,
        nibble: None,
    };
    let key = TextureKey {
        id: 0xC51A_7000_0000 + u64::from(picture),
        revision: 1,
    };
    let dimensions = if let Some(held) = images.iter().find(|held| held.key == key) {
        held.dimensions
    } else {
        let rgba = page.rgba(
            &binding,
            crate::live_message::MAX_PAGE_BYTES,
            crate::live_message::MAX_PAGE_TEXELS,
            crate::live_message::MAX_PAGE_BYTES,
        )?;
        let dimensions = rgba.dimensions;
        images.push(OverlayImage::new(key, &rgba)?);
        dimensions
    };
    let mut overrides = vec![
        lycoris_render::paf_draw::PrimitiveOverride {
            hide: true,
            ..Default::default()
        };
        evaluated.primitives.len()
    ];
    overrides[index] = lycoris_render::paf_draw::PrimitiveOverride {
        show: true,
        page: Some(lycoris_render::paf_draw::PageRef { key, dimensions }),
        corner_colours: Some([(alpha << 24) | 0x0080_8080; 4]),
        ..Default::default()
    };
    let draw = lycoris_render::paf_draw::SequenceDraw {
        paf: plate,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        priority: evaluated.primitives[index]
            .depth
            .and_then(|depth| u16::try_from(depth).ok())
            .unwrap_or(864),
        colour: None,
        scale: None,
        translate,
    };
    let composed =
        lycoris_render::paf_draw::sequence_items_with(&draw, None, *sequence, &overrides)?;
    *sequence = lycoris_render::paf_draw::next_sequence(*sequence, &composed);
    let start = items.len();
    items.extend(composed.items);
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    Ok(())
}

/// What the Items windows draw from: the live page, or a deleted page whose
/// windows play their exits from the poses they stood in.
struct ItemsWindows<'a> {
    child: &'a CampItemsChild,
    rows: &'a [CampItemRow],
    usage: (u16, u16),
    parent: Option<&'a CampItemsParent>,
    /// Where the windows' entries stand.
    entry: f32,
    view: &'a CampItemsView,
    focus: Option<CampItemsFocus>,
    /// The change icons' clock; deleting the list deletes them.
    icons: Option<f32>,
    /// The exits' clock once deleted.
    exit: Option<f32>,
    /// The back window's, list's and simple info's text windows.
    keys: [CampWindowKey; 3],
}

impl ItemsWindows<'_> {
    /// The exit clock while a window plays an exit of `frames`, or `None`
    /// before it was deleted; a played-out window is gone.
    fn exit_within(&self, frames: f32) -> Option<Option<f32>> {
        match self.exit {
            None => Some(None),
            Some(clock) if clock < frames => Some(Some(clock)),
            Some(_) => None,
        }
    }
}

/// The list's scroll hand: PAF 364, with 360/362 replayed while it moves,
/// 10 left of the list window's right edge and level with row 3.
#[allow(clippy::too_many_arguments)]
fn draw_list_hand(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    textures: &camp_menu_draw::CampMenuPage,
    source: &CampItemsPage,
    list: &paf::Paf,
    state: &lycoris_engine::world::camp_equipment::EquipmentScrollHand,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let x = f32::from_bits(state.x_bits);
    if x == -42.0 {
        return Ok(());
    }
    let (Ok(base), Ok(cursor)) = (source.member(364), source.member(2)) else {
        return Ok(());
    };
    let mut hand = base.clone();
    if state.animation != 4
        && let Ok(animation) = source.member(360 + u16::from(state.animation))
    {
        item_window_draw::replay_paf_animation(
            &mut hand,
            animation,
            f32::from_bits(state.clock_bits) % 4.0,
        );
    }
    let list_prims = item_window_draw::primitives(list);
    let (Some(window), Some(first)) = (list_prims.get(1), list_prims.get(2)) else {
        return Ok(());
    };
    let position = [
        (f32::from(window.position[0]) + f32::from(window.size[0]) * window.scale[0] - 10.0 + x)
            .trunc() as i16,
        (f32::from(first.position[1])
            - (((f32::from(first.size[1]) * first.scale[1]) as i32) >> 2) as f32
            + f32::from_bits(state.y_bits))
        .trunc() as i16,
    ];
    let alpha = cursor
        .evaluate(0.0, [0, 0])
        .primitives
        .first()
        .and_then(|primitive| primitive.colours)
        .map_or(0x8000_0000, |colours| colours[0] & 0xff00_0000);
    let mut pool = hand.evaluate(0.0, [0, 0]);
    let Some(sprite) = pool.primitives.get_mut(1) else {
        return Ok(());
    };
    sprite.position = Some(position);
    if let Some(colours) = sprite.colours.as_mut() {
        for colour in colours {
            *colour = (*colour & 0x00ff_ffff) | alpha;
        }
    }
    sprite.depth = Some(window.depth + 2);
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &pool.snapshot(),
        70,
        sequence,
        52,
        [0, 0],
        mode,
        &[],
        &[0],
        diagnostics,
    )
}

fn list_plate(
    source: &CampItemsPage,
    windows: &ItemsWindows<'_>,
    exit: Option<f32>,
    mode: DisplayMode,
) -> io::Result<paf::Paf> {
    let mut list = source.member_for(70, mode)?.1.clone();
    item_window_draw::replay_paf_animation(&mut list, source.member(72)?, windows.entry);
    // Both are additive: PAF84 undoes PAF82, so its own replay needs the
    // special bank's end state beneath it.
    if let Some((id, clock)) = windows.view.list_anim() {
        if id == 84 {
            item_window_draw::replay_paf_animation(&mut list, source.member(82)?, f32::MAX);
        }
        item_window_draw::replay_paf_animation(&mut list, source.member(id)?, clock);
    }
    if let Some(clock) = exit {
        item_window_draw::replay_paf_animation(&mut list, source.member(74)?, clock);
    }
    Ok(list)
}

fn tab_plate(
    source: &CampItemsPage,
    windows: &ItemsWindows<'_>,
    tab: u8,
    exit: Option<f32>,
    mode: DisplayMode,
) -> io::Result<(u16, paf::Paf)> {
    let base = 104 + 2 * u16::from(tab);
    let mut plate = source.member_for(base, mode)?.1.clone();
    item_window_draw::replay_paf_animation(&mut plate, source.member(112)?, windows.entry);
    if windows.child.tab.index() == tab {
        item_window_draw::replay_paf_animation(&mut plate, source.member(126)?, f32::MAX);
    }
    let view = windows.view.tabs[usize::from(tab)];
    if view.hidden {
        item_window_draw::replay_paf_animation(&mut plate, source.member(118)?, f32::MAX);
    }
    if view.caught {
        item_window_draw::replay_paf_animation(&mut plate, source.member(120)?, f32::MAX);
    }
    if let Some((id, clock)) = view.anim() {
        item_window_draw::replay_paf_animation(&mut plate, source.member(id)?, clock);
    }
    if let Some(clock) = exit {
        item_window_draw::replay_paf_animation(&mut plate, source.member(114)?, clock);
    }
    Ok((base, plate))
}

#[allow(clippy::too_many_arguments)]
fn draw_change_icons(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    list: &paf::Paf,
    list_shift: [i16; 2],
    clock: f32,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let anchors = item_window_draw::primitives(list);
    for (object, (setup, looped)) in [(49usize, (516u16, 520u16)), (50, (518, 522))] {
        let Some(anchor) = anchors.get(object) else {
            continue;
        };
        let mut icon = source.member(setup)?.clone();
        let loop_anim = source.member(looped)?;
        let period = f32::from(loop_anim.duration.max(1));
        item_window_draw::replay_paf_animation(&mut icon, loop_anim, clock.rem_euclid(period));
        let translate = [
            anchor.position[0].saturating_add(list_shift[0]),
            anchor.position[1].saturating_add(list_shift[1]),
        ];
        // The bank arrows, L1 and R1, for touch.
        crate::touch_camp::tag_prompt(
            if object == 49 {
                lycoris_engine::pad::L1
            } else {
                lycoris_engine::pad::R1
            },
            &icon,
            translate,
            mode,
            true,
        );
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &icon,
            setup,
            sequence,
            911,
            translate,
            mode,
            &[],
            &[],
            diagnostics,
        )?;
    }
    Ok(())
}

/// The back window, the list with its rows, the tabs and the simple info,
/// each while it lives.
#[allow(clippy::too_many_arguments)]
fn draw_windows(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    menu: &CampMenu,
    windows: &ItemsWindows<'_>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let member = |id| source.member_for(id, mode).map(|(_, plate)| plate);
    let (child, rows, usage) = (windows.child, windows.rows, windows.usage);
    let [back_key, list_key, info_key] = windows.keys;
    // The Items windows' messages (back, list and simple info) as the
    // engine's text pool left them, by object number.
    let pooled = |key, object: usize| menu.text.message(key, object);
    let special = child.special_bank;
    if let Some(exit) = windows.exit_within(ITEMS_BACK_EXIT_FRAMES) {
        let mut parent = if let Some(parent) = windows.parent {
            parent.pose().clone()
        } else {
            let mut parent = member(134)?.clone();
            item_window_draw::replay_paf_animation(&mut parent, member(128)?, windows.entry);
            parent
        };
        if let Some(clock) = exit {
            item_window_draw::replay_paf_animation(&mut parent, member(130)?, clock);
        }
        let parent_shift = source.offset(134, mode);
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &parent,
            134,
            sequence,
            51,
            [0, 0],
            mode,
            &[],
            if special { &[0, 1, 2] } else { &[0, 1] },
            diagnostics,
        )?;
        if !special {
            draw_packet_pooled(
                items,
                images,
                font,
                raster,
                &parent,
                1,
                source.label(20),
                source.label_tiles(),
                parent_shift,
                0xC51A_0020,
                mode,
                None,
                None,
                pooled(back_key, 1).as_ref(),
                sequence,
                diagnostics,
            )
            .map_err(|error| io::Error::other(format!("Items packet20 label: {error}")))?;
            if let Some(page11) = textures.page(11) {
                let prims = item_window_draw::primitives(&parent);
                if let Some(number) = prims.get(1) {
                    let start = items.len();
                    camp_dynamic_draw::draw_number(
                        items,
                        images,
                        page11,
                        number,
                        parent_shift,
                        i64::from(usage.0),
                        3,
                        Some(i64::from(usage.1)),
                        sequence,
                    )?;
                    camp_dynamic_draw::widen_native_primitive(
                        &mut items[start..],
                        mode,
                        &parent,
                        1,
                    );
                }
            }
        }
    }

    if let Some(exit) = windows.exit_within(ITEMS_LIST_EXIT_FRAMES) {
        let list = list_plate(source, windows, exit, mode)?;
        let list_shift = source.offset(70, mode);
        let window = child.visible_window(rows.len());

        let suppressed: Vec<usize> = (2..47)
            .filter(|&index| {
                !(38..47).contains(&index)
                    || rows[window.clone()]
                        .get(index - 38)
                        .is_none_or(|row| !row.equipped)
            })
            .chain(std::iter::once(48))
            // Objects 50/51 are the change icons' anchors, created hidden.
            .chain([49, 50])
            .chain(child.special_bank.then_some(51))
            .collect();
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &list,
            70,
            sequence,
            52,
            [0, 0],
            mode,
            &[],
            &suppressed,
            diagnostics,
        )?;
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &list,
            49,
            source.label(if child.special_bank { 45 } else { 44 }),
            source.label_tiles(),
            list_shift,
            0xC51A_0044,
            mode,
            None,
            None,
            pooled(list_key, 0x31).as_ref(),
            sequence,
            diagnostics,
        )
        .map_err(|error| io::Error::other(format!("Items bank title: {error}")))?;
        draw_list_hand(
            items,
            images,
            textures,
            source,
            &list,
            &child.hand,
            mode,
            sequence,
            diagnostics,
        )?;
        // The rows' names, icons and quantities are the list's own objects
        // and stay with it through its exit.
        let prims = item_window_draw::primitives(&list);
        for (slot, row) in rows[window.clone()].iter().enumerate() {
            let dimmed = row.equipped || !(row.can_use || row.can_discard);
            let start = items.len();
            camp_dynamic_draw::draw_pool_words(
                items,
                images,
                font,
                raster,
                &list,
                slot + 2,
                list_shift,
                &source.names.words(row.item),
                pooled(list_key, slot + 3).as_ref(),
                0xC51A_1000 + u64::from(row.item),
                sequence,
                diagnostics,
            )
            .map_err(|error| io::Error::other(format!("Items item {} name: {error}", row.item)))?;
            camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &list, slot + 2);
            if dimmed {
                for glyph in &mut items[start..] {
                    glyph.corners = [DIMMED_TEXT; 4];
                }
            }
            if let (Some(icon), Some(sheet)) = (prims.get(slot + 20), textures.page(12)) {
                let start = items.len();
                draw_icon(
                    items, images, sheet, source, icon, list_shift, row.item, sequence,
                )?;
                camp_dynamic_draw::widen_native_primitive(
                    &mut items[start..],
                    mode,
                    &list,
                    slot + 20,
                );
            }
            if let (Some(number), Some(page11)) = (prims.get(slot + 11), textures.page(11)) {
                let start = items.len();
                camp_dynamic_draw::draw_number(
                    items,
                    images,
                    page11,
                    number,
                    list_shift,
                    i64::from(row.quantity),
                    2,
                    None,
                    sequence,
                )?;
                camp_dynamic_draw::widen_native_primitive(
                    &mut items[start..],
                    mode,
                    &list,
                    slot + 11,
                );
                if dimmed {
                    for digit in &mut items[start..] {
                        digit.corners = [DIMMED_TEXT; 4];
                    }
                }
            }
        }
        if let Some(clock) = windows.icons {
            draw_change_icons(
                items,
                images,
                source,
                textures,
                &list,
                list_shift,
                clock,
                mode,
                sequence,
                diagnostics,
            )?;
        }
    }
    if let Some(exit) = windows.exit_within(ITEMS_TAB_EXIT_FRAMES) {
        for index in 0..4u8 {
            let (base, tab) = tab_plate(source, windows, index, exit, mode)?;
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &tab,
                base,
                sequence,
                53,
                [0, 0],
                mode,
                &[],
                &[],
                diagnostics,
            )?;
        }
    }

    if let Some(exit) = windows.exit_within(ITEMS_INFO_EXIT_FRAMES) {
        let mut info = member(132)?.clone();
        let info_shift = source.offset(132, mode);
        item_window_draw::replay_paf_animation(&mut info, member(100)?, windows.entry);
        if let Some(clock) = exit {
            item_window_draw::replay_paf_animation(&mut info, member(102)?, clock);
        }
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &info,
            132,
            sequence,
            53,
            [0, 0],
            mode,
            &[],
            &[1, 2],
            diagnostics,
        )?;
        if windows.focus == Some(CampItemsFocus::Tabs) {
            let packet = 28 + u16::from(child.tab.index());
            draw_packet_pooled(
                items,
                images,
                font,
                raster,
                &info,
                3,
                source.label(packet),
                source.label_tiles(),
                info_shift,
                0xC51A_0900 + u64::from(packet),
                mode,
                Some(28),
                None,
                pooled(info_key, 3).as_ref(),
                sequence,
                diagnostics,
            )?;
        } else if let Some(row) = rows.get(child.selected_row)
            && row.item != 0
        {
            draw_packet_pooled(
                items,
                images,
                font,
                raster,
                &info,
                3,
                source.descriptions.packet(row.item),
                source.descriptions.local_tiles(),
                info_shift,
                0xC51A_5000 + u64::from(row.item),
                mode,
                Some(28),
                None,
                pooled(info_key, 3).as_ref(),
                sequence,
                diagnostics,
            )?;
        }
    }
    Ok(())
}

/// Every item detail window in the list: the exiting ones (older first; a new
/// one may open while one leaves), then the open one. An exit plays on from
/// where its entry stood when the detail was deleted.
#[allow(clippy::too_many_arguments)]
fn draw_details(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    menu: &CampMenu,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let [older_entry, exit_entry] = menu.items_view.detail_exit_entries();
    let [older_exit, newer_exit] = menu.items_view.detail_exits();
    let exits = [(older_exit, older_entry), (newer_exit, exit_entry)]
        .map(|(exit, entry)| exit.map(|(item, clock)| (item, entry, Some(clock))));
    let open = menu
        .items_detail
        .as_ref()
        .map(|detail| (detail.item, detail.entry_clock(), None));
    let [older_serial, exit_serial] = menu.items_view.detail_exit_serials();
    let keys = [
        CampWindowKey::ItemDetailExit(older_serial.unwrap_or(0)),
        CampWindowKey::ItemDetailExit(exit_serial.unwrap_or(0)),
        CampWindowKey::ItemDetail(menu.items_detail.as_ref().map_or(0, |detail| detail.serial)),
    ];
    for (detail_state, key) in exits.into_iter().chain([open]).zip(keys) {
        let Some(detail_state) = detail_state else {
            continue;
        };
        draw_item_detail_pooled(
            items,
            images,
            source,
            textures,
            Some(detail_state),
            menu.text.window(key),
            mode,
            font,
            raster,
            32,
            sequence,
            diagnostics,
        )?;
    }
    Ok(())
}

/// Draw the source plates and the current eight-row viewport. Row names come
/// from parameter kind 6, quantities from the live personal inventory, and a
/// conditionally admitted detail child from other-data 3's item-description RMF.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    card: Option<&CampCardPage>,
    menu: &CampMenu,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    if menu.active && menu.page == CampPage::PersonalStatus {
        if let Some(list) = menu.status_personal.and_then(|p| p.equipment) {
            return draw_equipment_info(
                items,
                images,
                source,
                textures,
                &list,
                &menu.text,
                mode,
                font,
                raster,
                diagnostics,
            );
        }
        // An older detail still playing its exit draws under the newer one
        // (both stay in the window list).
        let info = menu.status_personal.map(|p| p.info);
        if let Some(info) = info.filter(|info| info.detail.is_some() || info.closing.is_some()) {
            let before = items.len();
            let mut sequence = 0x1A000;
            let keys = [
                CampWindowKey::PersonalDetailClosing,
                CampWindowKey::PersonalDetail,
            ];
            for (detail, key) in [info.closing, info.detail].into_iter().zip(keys) {
                let Some(detail) = detail else {
                    continue;
                };
                draw_item_detail_pooled(
                    items,
                    images,
                    source,
                    textures,
                    Some((detail.item, detail.entry_clock(), detail.exit_clock())),
                    menu.text.window(key),
                    mode,
                    font,
                    raster,
                    32,
                    &mut sequence,
                    diagnostics,
                )?;
            }
            return Ok(items.len() - before);
        }
    }

    if !menu.active {
        return Ok(0);
    }
    let mut sequence = 0x1A000;
    let closing_before = items.len();
    // A deleted Items page's windows play their exits over what follows,
    // under a new Items page too.
    if let Some(closing) = menu.items_closing.as_ref() {
        let windows = ItemsWindows {
            child: &closing.child,
            rows: &closing.rows,
            usage: closing.usage,
            parent: closing.parent.as_ref(),
            entry: closing.entry_clock(),
            view: &closing.view,
            focus: closing.focus,
            icons: None,
            exit: Some(closing.clock()),
            keys: [
                CampWindowKey::ItemBackExit,
                CampWindowKey::ItemListExit,
                CampWindowKey::ItemSimpleInfoExit,
            ],
        };
        draw_windows(
            items,
            images,
            source,
            textures,
            menu,
            &windows,
            mode,
            font,
            raster,
            &mut sequence,
            diagnostics,
        )?;
    }
    if menu.page != CampPage::Items {
        draw_details(
            items,
            images,
            source,
            textures,
            menu,
            mode,
            font,
            raster,
            &mut sequence,
            diagnostics,
        )?;
        return Ok(items.len() - closing_before);
    }
    if menu.items_closing.is_some() {
        // A new Items page is newer than the old page's exits and the camp's
        // windows made between them.
        sequence = sequence.max(camp_menu_draw::CAMP_ITEMS_REOPEN_SEQUENCE);
    }
    let (Some(child), Some(rows), Some(usage)) = (
        menu.items.as_ref(),
        menu.items_rows.as_deref(),
        menu.items_normal_usage,
    ) else {
        diagnostics.push(
            "[overlay.camp-items-facts-missing] native child rows/usage not published".to_owned(),
        );
        return Ok(0);
    };
    let before = items.len();
    let member = |id| source.member_for(id, mode).map(|(_, plate)| plate);
    let windows = ItemsWindows {
        child,
        rows,
        usage,
        parent: menu.items_parent.as_ref(),
        entry: menu.items_list_clock(),
        view: &menu.items_view,
        focus: menu.items_focus,
        icons: menu.items_view.icons_clock(),
        exit: None,
        keys: [
            CampWindowKey::ItemBack,
            CampWindowKey::ItemList,
            CampWindowKey::ItemSimpleInfo,
        ],
    };
    draw_windows(
        items,
        images,
        source,
        textures,
        menu,
        &windows,
        mode,
        font,
        raster,
        &mut sequence,
        diagnostics,
    )?;
    draw_details(
        items,
        images,
        source,
        textures,
        menu,
        mode,
        font,
        raster,
        &mut sequence,
        diagnostics,
    )?;
    let pooled = |key, object: usize| menu.text.message(key, object);
    let list = list_plate(source, &windows, None, mode)?;
    let list_shift = source.offset(70, mode);
    let window = child.visible_window(rows.len());
    let prims = item_window_draw::primitives(&list);
    // The action and its nested children are separate camp windows.
    // Keep the parent browse surface visible beneath their source PAF plates.
    // A deleted window plays its exit PAF from where it stood, under a newer
    // one of its kind.
    if card.is_some() {
        let exits = menu.items_action_exits;
        let live = menu.items_action.zip(menu.items_focus);
        let live_row = child.selected_row.saturating_sub(window.start);
        let actions = [
            exits.action.map(|exit| (exit.window, Some(exit.clock()))),
            live.filter(|(_, focus)| {
                matches!(
                    focus,
                    CampItemsFocus::Action
                        | CampItemsFocus::Count
                        | CampItemsFocus::LastAsk
                        | CampItemsFocus::AskResult
                        | CampItemsFocus::CountResult
                        | CampItemsFocus::ActionResult
                        | CampItemsFocus::Use
                )
            })
            .map(|(action, _)| (action, None)),
        ];
        // The last ask is the count window's child: the count stays drawn,
        // not working, until the action window takes the result.
        let counts = [
            exits
                .count
                .map(|exit| (exit.window, exit.row, Some(exit.clock()))),
            live.filter(|(_, focus)| {
                matches!(
                    focus,
                    CampItemsFocus::Count
                        | CampItemsFocus::LastAsk
                        | CampItemsFocus::AskResult
                        | CampItemsFocus::CountResult
                )
            })
            .map(|(action, _)| (action, live_row, None)),
        ];
        let asks = [
            exits.ask.map(|exit| (exit.window, Some(exit.clock()))),
            live.filter(|(_, focus)| {
                matches!(focus, CampItemsFocus::LastAsk | CampItemsFocus::AskResult)
            })
            .map(|(action, _)| (action, None)),
        ];
        for (action, exit) in actions.into_iter().flatten() {
            let mut panel = member(86)?.clone();
            let action_shift = source.offset(86, mode);
            item_window_draw::replay_paf_animation(&mut panel, member(88)?, action.action_clock());
            if let Some(clock) = exit {
                item_window_draw::replay_paf_animation(&mut panel, member(90)?, clock);
            }
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &panel,
                86,
                &mut sequence,
                55,
                [0, 0],
                mode,
                &[],
                &[2, 4],
                diagnostics,
            )?;
            for (object, packet, allowed) in [
                (
                    3usize,
                    if action.facts.kind == 4 { 23 } else { 21 },
                    action.facts.can_use,
                ),
                (5usize, 22, action.facts.can_discard),
            ] {
                let start = items.len();
                draw_packet_pooled(
                    items,
                    images,
                    font,
                    raster,
                    &panel,
                    object,
                    source.label(packet),
                    source.label_tiles(),
                    action_shift,
                    0xC51A_4000 + u64::from(packet),
                    mode,
                    None,
                    None,
                    pooled(CampWindowKey::ItemAct, object).as_ref(),
                    &mut sequence,
                    diagnostics,
                )?;
                if !allowed {
                    for glyph in &mut items[start..] {
                        glyph.corners = [0x8028_2828; 4];
                    }
                }
            }
        }
        for (action, row, exit) in counts.into_iter().flatten() {
            let mut count = member(370)?.clone();
            // The nested Count setup keeps the selected quantity-row Y; its X
            // is the authored PAF370 value.
            let row_y = prims
                .get(11 + row)
                .ok_or_else(|| io::Error::other("Camp count parent quantity object absent"))?
                .position[1]
                .wrapping_add(list_shift[1]);
            let mut count_shift = source.offset(370, mode);
            count_shift[1] = count_shift[1].wrapping_add(row_y);
            if action.count_paf == 370 {
                let entry = member(370)?.clone();
                item_window_draw::replay_paf_animation(&mut count, &entry, action.count_clock());
            } else {
                let entry = member(370)?.clone();
                item_window_draw::replay_paf_animation(&mut count, &entry, f32::MAX);
                // The PAFs move the live objects: the Left PAF's offset stays
                // while the cursor is on the tens point, Right undoes it, and
                // the Up/Down nudges net to zero on top of either.
                if action.step == 10 || action.count_paf == 378 {
                    let clock = if action.count_paf == 380 {
                        action.count_clock()
                    } else {
                        f32::MAX
                    };
                    item_window_draw::replay_paf_animation(&mut count, member(380)?, clock);
                }
                if action.count_paf != 380 {
                    item_window_draw::replay_paf_animation(
                        &mut count,
                        member(action.count_paf)?,
                        action.count_clock(),
                    );
                }
            }
            if let Some(clock) = exit {
                item_window_draw::replay_paf_animation(&mut count, member(372)?, clock);
            }
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &count,
                370,
                &mut sequence,
                56,
                [0, row_y],
                mode,
                &[],
                &[2],
                diagnostics,
            )?;
            if let (Some(number), Some(page11)) = (
                item_window_draw::primitives(&count).get(2),
                textures.page(11),
            ) {
                let start = items.len();
                camp_dynamic_draw::draw_number(
                    items,
                    images,
                    page11,
                    number,
                    count_shift,
                    i64::from(action.count),
                    2,
                    None,
                    &mut sequence,
                )?;
                camp_dynamic_draw::widen_seeded_primitive(
                    &mut items[start..],
                    mode,
                    &count,
                    2,
                    camp_menu_draw::camp_window_seed(370),
                );
            }
        }
        for (action, exit) in asks.into_iter().flatten() {
            let mut ask = member(136)?.clone();
            let ask_shift = source.offset(136, mode);
            item_window_draw::replay_paf_animation(&mut ask, member(92)?, action.ask_clock());
            if let Some(clock) = exit {
                item_window_draw::replay_paf_animation(&mut ask, member(94)?, clock);
            }
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &ask,
                136,
                &mut sequence,
                57,
                [0, 0],
                mode,
                &[],
                &[3, 4, 6],
                diagnostics,
            )?;
            for (object, packet) in [(4usize, 24u16), (5, 25), (7, 26)] {
                draw_packet(
                    items,
                    images,
                    font,
                    raster,
                    &ask,
                    object,
                    source.label(packet),
                    source.label_tiles(),
                    ask_shift,
                    0xC51A_5000 + u64::from(packet),
                    mode,
                    None,
                    &mut sequence,
                    diagnostics,
                )?;
            }
        }
    }
    if let Some(use_child) = &menu.items_use {
        draw_item_use(
            items,
            images,
            source,
            textures,
            use_child,
            &menu.text,
            mode,
            font,
            raster,
            &mut sequence,
            diagnostics,
        )?;
    }
    diagnostics.push(format!("[overlay.camp-items-source] tab {:?}, rows {}, viewport {:?}, selected {}, usage {}/{}, {} quads",
        child.tab, rows.len(), window, child.selected_row, usage.0, usage.1, items.len() - before));
    Ok(items.len() - before)
}

/// The engine retains every animation pose and the transaction's HP facts.
/// Rendering is a pure consumer, including PAF458's early deletion.
fn draw_item_use(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    child: &lycoris_engine::world::camp_item_use::CampItemUse,
    text: &CampText,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let wide = mode == DisplayMode::SixteenNine;
    let page11 = textures
        .page(11)
        .ok_or_else(|| io::Error::other("Camp Use texture slot11 is absent"))?;
    let dynamic = textures
        .dynamic()
        .ok_or_else(|| io::Error::other("Camp Use dynamic card source is absent"))?;
    for (slot, card) in child.cards.iter().enumerate() {
        let anchor = child
            .card_anchor(slot, wide)
            .ok_or_else(|| io::Error::other("Camp Use source anchor is absent"))?;
        if let Some(target) = child.battle_targets.get(slot).filter(|target| target.enemy) {
            // The enemy card modifies the generic enemy sprite, rather than a
            // character face archive: [64,0] for one, [0,0] for all enemies.
            let mut pose = card.window.pose().evaluate(0.0, [0, 0]);
            let icon = pose
                .primitives
                .get_mut(2)
                .ok_or_else(|| io::Error::other("battle Camp enemy object3 is absent"))?;
            icon.source_uv = Some([if child.all { 0 } else { 64 }, 0]);
            icon.size = Some([64, 64]);
            let plate = pose.snapshot();
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &plate,
                490,
                sequence,
                900,
                anchor,
                mode,
                &[2],
                &[3],
                diagnostics,
            )?;
            let name_anchor = [anchor[0].wrapping_add(child.enemy_alias(wide)), anchor[1]];
            // The enemy status window writes object 4 (the character name, or a
            // camp message for all) and then shifts it right.
            let Some(name_object) = item_window_draw::primitives(&plate).get(3).copied() else {
                continue;
            };
            let style = item_window_draw::camp_text_style(name_object.scale);
            let metrics = SpacingTable::new(font);
            let enemy_window = text
                .window(CampWindowKey::UseEnemy(slot as u8))
                .filter(|state| state.subject == target.character);
            // The name the window's update looked up for this enemy.
            let words = enemy_window
                .and_then(|state| state.words(4))
                .map(<[u16]>::to_vec)
                .unwrap_or_default();
            let laid = if child.all {
                source
                    .label(19)
                    .map(|bytes| MessagePacket::parse(0, bytes, style, MAX_TOKENS))
                    .transpose()?
                    .map(|packet| packet.simple_page_with_style([0, 0], style, &metrics))
            } else if words.is_empty() {
                None
            } else {
                Some(item_window_draw::lay_words(&words, style, &metrics)?)
            };
            let shift = laid.as_ref().map_or(0, |laid| {
                lycoris_engine::message::camp_windows::change_right_shift(
                    laid,
                    lycoris_engine::message::camp_windows::MSG_ALIGN_OFFSET_X,
                    f32::from(name_object.size[0]) * name_object.scale[0],
                )
            });
            // The window's object-4 message as the engine's text pool left it.
            let enemy_text = enemy_window.map(|state| state.window.message(4));
            let start = items.len();
            if child.all {
                draw_packet_pooled(
                    items,
                    images,
                    font,
                    raster,
                    &plate,
                    4,
                    source.label(19),
                    source.label_tiles(),
                    name_anchor,
                    0xC51A_E019,
                    // Widened below, after the right shift.
                    DisplayMode::FourThree,
                    None,
                    None,
                    enemy_text.as_ref(),
                    sequence,
                    diagnostics,
                )?;
            } else {
                camp_dynamic_draw::draw_pool_words(
                    items,
                    images,
                    font,
                    raster,
                    &plate,
                    3,
                    name_anchor,
                    &words,
                    enemy_text.as_ref(),
                    0xC51A_E000 + u64::from(target.character),
                    sequence,
                    diagnostics,
                )?;
            }
            for glyph in &mut items[start..] {
                glyph.rect[0] += f64::from(shift);
            }
            camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 3);
            continue;
        }
        let facts = card
            .presentation
            .as_ref()
            .ok_or_else(|| io::Error::other("Camp Use retained card facts are absent"))?;
        let plate = card.window.pose();
        let mut suppressed = vec![3, 5, 6, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 20];
        if !facts.leader {
            suppressed.push(4);
        }
        if facts.hp != 0 {
            suppressed.push(22);
        }
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            plate,
            252,
            sequence,
            900,
            anchor,
            mode,
            &[4],
            &suppressed,
            diagnostics,
        )?;
        // Grow mode replaces object 13 (Life Berry's red max HP). The
        // character status window's base messages as the engine's text pool
        // left them.
        let card_text = text
            .window(CampWindowKey::UseCard(slot as u8))
            .filter(|state| state.subject == card.character)
            .map(|state| camp_dynamic_draw::CardText {
                name: state.window.message(CARD_NAME_TEXT),
                skill: state.window.message(CARD_SKILL_TEXT),
            });
        camp_dynamic_draw::draw_card_with_text(
            items,
            images,
            page11,
            dynamic,
            font,
            raster,
            plate,
            anchor,
            [child.card_alias(wide), 0],
            facts,
            card.hp_number,
            card_text.as_ref(),
            mode,
            sequence,
            diagnostics,
        )?;
        // One effect member (0x1C8 grow, else 0x1CA) per effect object the
        // card's bits select.
        let fx_member = child.fx_member();
        for object in child.fx_objects(slot) {
            let Some(fx) = child.fx_pose() else {
                break;
            };
            let anchor = child.fx_anchor_at(slot, object, wide).ok_or_else(|| {
                io::Error::other(format!(
                    "Camp Use source object{} FX anchor is absent",
                    object + 1
                ))
            })?;
            // emit_source_member supplies the effect window's own alias. The
            // anchor already contains party250's alias, exactly once.
            let translate = [
                anchor[0].wrapping_sub(textures.alias(fx_member, mode)),
                anchor[1],
            ];
            camp_menu_draw::emit_source_member(
                items,
                images,
                textures,
                &fx,
                fx_member,
                sequence,
                900,
                translate,
                mode,
                &[],
                &[],
                diagnostics,
            )?;
        }
    }
    let ability_keys = child
        .ability
        .iter()
        .map(|ability| CampWindowKey::UseAbility(ability.serial))
        .chain(
            child
                .ability_exits
                .iter()
                .map(|ability| CampWindowKey::UseAbilityExit(ability.serial)),
        );
    for (ability, key) in child
        .ability
        .iter()
        .chain(&child.ability_exits)
        .zip(ability_keys)
    {
        draw_ability(
            items,
            images,
            source,
            textures,
            child,
            ability,
            text.window(key),
            page11,
            mode,
            font,
            raster,
            sequence,
            diagnostics,
        )?;
    }
    if let Some(window) = &child.order_get {
        draw_order_get(
            items,
            images,
            source,
            textures,
            window.pose(),
            child.selection.book_tactic().unwrap_or(0),
            text.window(CampWindowKey::UseOrderGet),
            mode,
            font,
            raster,
            sequence,
            diagnostics,
        )?;
    }
    for (message, window) in child
        .warning
        .iter()
        .map(|(message, window)| (Some(*message), window))
        .chain(child.warning_exit.iter().map(|window| (None, window)))
    {
        draw_item_warning(
            items,
            images,
            source,
            textures,
            window.pose(),
            message,
            text.window(CampWindowKey::UseWarning),
            mode,
            font,
            raster,
            sequence,
            diagnostics,
        )?;
    }
    if let Some(ask) = &child.ask {
        let plate = ask.window.pose();
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            plate,
            136,
            sequence,
            57,
            [0, 0],
            mode,
            &[],
            &[3, 4, 6],
            diagnostics,
        )?;
        // The last-ask window's messages as the pool left them.
        let ask_text = text.window(CampWindowKey::UseLastAsk);
        for (object, packet) in [(4usize, 24u16), (5, 25), (7, 26)] {
            draw_packet_pooled(
                items,
                images,
                font,
                raster,
                plate,
                object,
                source.label(packet),
                source.label_tiles(),
                [child.ask_alias(wide), 0],
                0xC51A_6000 + u64::from(packet),
                mode,
                None,
                None,
                ask_text.map(|state| state.window.message(object)).as_ref(),
                sequence,
                diagnostics,
            )?;
        }
    }
    diagnostics.push(format!("[overlay.camp-use-source] item={} effect={:04x} amount={} phase={:?} token={} provider={:?} selected={} effect_timer={} return_timer={} feedback={:?}",
        child.selection.row.raw.item(),child.selection.effect(),child.selection.amount(),child.phase,child.token,
        child.provider.entries(),child.selected,child.effect_timer(),child.return_timer(),child.cards.iter().map(|c|c.feedback).collect::<Vec<_>>()));
    Ok(())
}

/// The ability window (PAF450 at the party window's object slot 5). Objects
/// 2..5 hold camp messages 0..3 (colour -1) and objects 6..9 3-digit numbers
/// in the status high/low colour; a window that never updated (no life) shows
/// only its plate. The use effect's PAF animation 0x1C8 sits on objects 10..13
/// while it shows.
#[allow(clippy::too_many_arguments)]
fn draw_ability(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    child: &lycoris_engine::world::camp_item_use::CampItemUse,
    ability: &lycoris_engine::world::camp_item_use::CampUseAbility,
    text: Option<&lycoris_engine::world::game_mode::CampWindowState>,
    page11: &paf::TexturePageImage,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let wide = mode == DisplayMode::SixteenNine;
    let anchor = child
        .ability_anchor(ability.slot, wide)
        .ok_or_else(|| io::Error::other("Camp Use ability anchor is absent"))?;
    let plate = ability.window.pose();
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        plate,
        450,
        sequence,
        900,
        anchor,
        mode,
        &[],
        &[],
        diagnostics,
    )?;
    let Some(numbers) = ability.numbers else {
        return Ok(());
    };
    let text_anchor = [
        anchor[0].saturating_add(textures.alias(450, mode)),
        anchor[1],
    ];
    let prims = item_window_draw::primitives(plate);
    for (row, number) in numbers.iter().enumerate() {
        // The window's camp message as the engine's text pool left it.
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            plate,
            2 + row,
            source.label(row as u16),
            source.label_tiles(),
            text_anchor,
            0xC51A_7000 + row as u64,
            mode,
            None,
            None,
            text.map(|state| state.window.message(2 + row)).as_ref(),
            sequence,
            diagnostics,
        )?;
        let Some(&template) = prims.get(5 + row) else {
            continue;
        };
        let primitive = item_window_draw::CardPrimitive {
            colour: camp_dynamic_draw::reflect_number_colour(template.colour, number.colour),
            ..template
        };
        let start = items.len();
        camp_dynamic_draw::draw_number(
            items,
            images,
            page11,
            &primitive,
            text_anchor,
            i64::from(number.value),
            3,
            None,
            sequence,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, 5 + row);
    }
    // A deleted window's effect deletion already removed its effects.
    if !child
        .ability
        .as_ref()
        .is_some_and(|current| std::ptr::eq(current, ability))
    {
        return Ok(());
    }
    let Some(fx) = child.fx_pose() else {
        return Ok(());
    };
    let fx_member = child.fx_member();
    for object in ability.effect_objects() {
        let anchor = child.ability_fx_anchor(object, wide).ok_or_else(|| {
            io::Error::other(format!(
                "Camp Use ability object{} FX anchor is absent",
                object + 1
            ))
        })?;
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &fx,
            fx_member,
            sequence,
            900,
            [
                anchor[0].wrapping_sub(textures.alias(fx_member, mode)),
                anchor[1],
            ],
            mode,
            &[],
            &[],
            diagnostics,
        )?;
    }
    Ok(())
}

/// The order-get window (PAF460): object 4 holds camp message 0x20 and object
/// 3 the tactic's name, then the pair is centred on object 2:
/// x4 = x2 + (w2 - (w3 + w4)) / 2, x3 = x4 + 8 + w4 (f32, cvt.w.s).
#[allow(clippy::too_many_arguments)]
fn draw_order_get(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    pose: &paf::Paf,
    tactic: u8,
    text: Option<&lycoris_engine::world::game_mode::CampWindowState>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let name = source.tactics_names.packet(u16::from(tactic));
    let label = source.label(0x20);
    let width = |object: usize, bytes: Option<&[u8]>| -> io::Result<f32> {
        let (Some(bytes), Some(primitive)) = (
            bytes,
            item_window_draw::primitives(pose).get(object - 1).copied(),
        ) else {
            return Ok(0.0);
        };
        let style = item_window_draw::camp_text_style(primitive.scale);
        let packet = MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
        Ok(packet
            .simple_page_with_style([0, 0], style, &SpacingTable::new(font))
            .extent[0] as f32)
    };
    let w3 = width(3, name)?;
    let w4 = width(4, label)?;
    let mut evaluated = pose.evaluate(0.0, [0, 0]);
    if let Some(frame) = item_window_draw::primitives(pose).get(1).copied() {
        let w2 = f32::from(frame.size[0]) * frame.scale[0];
        let x4 = (w2 - (w3 + w4)) / 2.0 + f32::from(frame.position[0]);
        let x3 = x4 + (8.0 + w4);
        for (object, x) in [(4usize, x4), (3, x3)] {
            if let Some(p) = evaluated
                .primitives
                .get_mut(object - 1)
                .and_then(|primitive| primitive.position.as_mut())
            {
                p[0] = x as i32 as i16;
            }
        }
    }
    let plate = evaluated.snapshot();
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &plate,
        460,
        sequence,
        900,
        [0, 0],
        mode,
        &[],
        &[3, 4],
        diagnostics,
    )?;
    let text_start = items.len();
    for (object, bytes, tiles, key) in [
        (4usize, label, source.label_tiles(), 0xC51A_7020u64),
        (
            3,
            name,
            source.tactics_names.local_tiles(),
            0xC51A_7100 + u64::from(tactic),
        ),
    ] {
        // The window's messages as the engine's text pool left them.
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &plate,
            object,
            bytes,
            tiles,
            [textures.alias(460, mode), 0],
            key,
            mode,
            None,
            None,
            text.map(|state| state.window.message(object)).as_ref(),
            sequence,
            diagnostics,
        )?;
    }
    camp_dynamic_draw::widen_plane_items(&mut items[text_start..], mode);
    Ok(())
}

/// The item warning window (PAF758): the camp message goes to object 3,
/// centred. An exiting window keeps its art only; its owner already dropped
/// the message.
#[allow(clippy::too_many_arguments)]
fn draw_item_warning(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    pose: &paf::Paf,
    message: Option<u16>,
    text: Option<&lycoris_engine::world::game_mode::CampWindowState>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        pose,
        758,
        sequence,
        900,
        [0, 0],
        mode,
        &[],
        &[3],
        diagnostics,
    )?;
    let Some(message) = message else {
        return Ok(());
    };
    let bytes = source.label(message);
    let Some(primitive) = item_window_draw::primitives(pose).get(2).copied() else {
        return Ok(());
    };
    let shift = match bytes {
        Some(bytes) => {
            let style = item_window_draw::camp_text_style(primitive.scale);
            let packet = MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
            let laid = packet.simple_page_with_style([0, 0], style, &SpacingTable::new(font));
            lycoris_engine::message::camp_windows::change_center_shift(
                &laid,
                lycoris_engine::message::camp_windows::MSG_ALIGN_OFFSET_X,
                f32::from(primitive.size[0]) * primitive.scale[0],
            )
        }
        None => 0,
    };
    let start = items.len();
    // The window's message as the engine's text pool left it.
    draw_packet_pooled(
        items,
        images,
        font,
        raster,
        pose,
        3,
        bytes,
        source.label_tiles(),
        [textures.alias(758, mode), 0],
        0xC51A_7300 + u64::from(message),
        mode,
        None,
        None,
        text.filter(|state| state.subject == u32::from(message))
            .map(|state| state.window.message(3))
            .as_ref(),
        sequence,
        diagnostics,
    )?;
    if shift != 0 {
        for glyph in &mut items[start..] {
            glyph.rect[0] += f64::from(shift);
        }
    }
    camp_dynamic_draw::widen_plane_items(&mut items[start..], mode);
    Ok(())
}

pub(crate) fn draw_item_detail(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    detail_state: Option<(u16, f32, Option<f32>)>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    // Object 5's line pitch: 0x20 for the camp and shop cards, 0x1C for
    // the present detail comment window.
    pitch: i32,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    draw_item_detail_pooled(
        items,
        images,
        source,
        textures,
        detail_state,
        None,
        mode,
        font,
        raster,
        pitch,
        sequence,
        diagnostics,
    )
}

/// [`draw_item_detail`] with the detail window's messages as the engine's
/// text pool left them (`text`, filtered to the item it was made for).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_item_detail_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    detail_state: Option<(u16, f32, Option<f32>)>,
    text: Option<&lycoris_engine::world::game_mode::CampWindowState>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    pitch: i32,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let text = text
        .filter(|state| detail_state.is_some_and(|(item, _, _)| state.subject == u32::from(item)));
    let member = |id| source.member_for(id, mode).map(|(_, plate)| plate);
    if let Some((detail_item, detail_entry, detail_exit)) = detail_state {
        diagnostics.push(format!("[overlay.equipment-shared-detail] item={detail_item} entry={detail_entry} exit={detail_exit:?}"));
        let mut detail = member(524)?.clone();
        let detail_shift = source.offset(524, mode);
        item_window_draw::replay_paf_animation(&mut detail, member(6)?, detail_entry);
        if let Some(clock) = detail_exit {
            item_window_draw::replay_paf_animation(&mut detail, member(8)?, clock);
        }
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &detail,
            524,
            sequence,
            54,
            [0, 0],
            mode,
            &[],
            // Objects 3/5 become text. Object 6 is the picture bound by Run;
            // the preserved Item Description EE state keeps object 7 hidden.
            &[2, 4, 5, 6],
            diagnostics,
        )?;
        if let (Some(picture), Some(alpha)) = (
            source.pictures.get(&detail_item),
            detail_picture_alpha(detail_entry),
        ) && let Some(page) = source.picture_pages.get(picture)
        {
            draw_detail_picture(
                items,
                images,
                &detail,
                5,
                page,
                *picture,
                alpha,
                detail_shift,
                mode,
                sequence,
            )?;
        }
        let start = items.len();
        camp_dynamic_draw::draw_pool_words(
            items,
            images,
            font,
            raster,
            &detail,
            2,
            detail_shift,
            &source.names.words(detail_item),
            text.map(|state| state.window.message(3)).as_ref(),
            0xC51A_6000 + u64::from(detail_item),
            sequence,
            diagnostics,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &detail, 2);
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &detail,
            5,
            source.details.packet(detail_item),
            source.details.local_tiles(),
            detail_shift,
            0xC51A_6100 + u64::from(detail_item),
            mode,
            Some(pitch),
            None,
            text.map(|state| state.window.message(5)).as_ref(),
            sequence,
            diagnostics,
        )?;
    }
    Ok(())
}

fn draw_equipment_info(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    list: &lycoris_engine::world::camp_equipment::PersonalEquipment,
    text: &CampText,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let mut sequence = 0x1C000;
    let member = |id| source.member_for(id, mode).map(|(_, plate)| plate);
    let mut info = member(132)?.clone();
    item_window_draw::replay_paf_animation(&mut info, member(100)?, list.clock());
    if let Some(clock) = list.exit_clock() {
        item_window_draw::replay_paf_animation(&mut info, member(102)?, clock);
    }
    let shift = source.offset(132, mode);
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &info,
        132,
        &mut sequence,
        53,
        [0, 0],
        mode,
        &[],
        &[1, 2],
        diagnostics,
    )?;
    if let Some(row) = list.selected().filter(|row| row.item != 0) {
        // The equipment simple info window's message as the
        // engine's text pool left it.
        let pool = text
            .window(CampWindowKey::EquipSimpleInfo)
            .filter(|state| state.subject == u32::from(row.item))
            .map(|state| state.window.message(3));
        draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &info,
            3,
            source.descriptions.packet(row.item),
            source.descriptions.local_tiles(),
            shift,
            0xC51A_5000 + u64::from(row.item),
            mode,
            Some(28),
            None,
            pool.as_ref(),
            &mut sequence,
            diagnostics,
        )?;
        // Exiting details (older first) under the open one, each with the
        // item it was opened for, from where its entry stood when it was
        // deleted.
        let [open_item, exit_item, older_item] = list.detail_items;
        let [older_entry, exit_entry] = list.detail_exit_entries();
        let exits = [
            (list.detail_exit_older_bits, older_item, older_entry),
            (list.detail_exit_bits, exit_item, exit_entry),
        ]
        .map(|(exit, item, entry)| exit.map(|clock| (item, entry, Some(f32::from_bits(clock)))));
        let open = list
            .detail_bits
            .map(|clock| (open_item, f32::from_bits(clock), None));
        let keys = [
            CampWindowKey::EquipDetailExit(list.detail_serials[2]),
            CampWindowKey::EquipDetailExit(list.detail_serials[1]),
            CampWindowKey::EquipDetail(list.detail_serials[0]),
        ];
        for (detail, key) in exits.into_iter().chain([open]).zip(keys) {
            let Some(detail) = detail else {
                continue;
            };
            draw_item_detail_pooled(
                items,
                images,
                source,
                textures,
                Some(detail),
                text.window(key),
                mode,
                font,
                raster,
                32,
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    Ok(items.len() - before)
}

/// The book view window: window PAF 0x1D6, text object 4 showing the page
/// (line pitch 0x20) and the looping page arrows 0x1DA/0x1D8. Every other camp
/// window is hidden while the view exists.
///
/// The book is unused on the disc and its layout unfinished: one 16:9 picture,
/// three 285-pixel panels 855 by 480 GS pixels, none of whose primitives
/// carries the wide-scale attribute. The whole book is placed here
/// ([`BookFrame`]): squeezed by 3/4 in 16:9, where it fills the frame, and in
/// 4:3 scaled uniformly so its content spans the frame's width, with black
/// above and below. Its text object keeps the Japanese square glyph scale,
/// which draws half-width Latin glyphs twice as wide and runs English lines
/// past the object's 512-pixel box, so English draws at [`BOOK_ENGLISH_SCALE`].
#[allow(clippy::too_many_arguments)]
pub fn draw_book(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    book: &lycoris_engine::world::camp_book::CampBook,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_book_pooled(
        items,
        images,
        source,
        textures,
        book,
        None,
        mode,
        font,
        raster,
        diagnostics,
    )
}

/// [`draw_book`] with the Camp text the engine's text pool left
/// (`menu.text`): the view window's page message.
#[allow(clippy::too_many_arguments)]
pub fn draw_book_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &CampItemsPage,
    textures: &CampMenuPage,
    book: &lycoris_engine::world::camp_book::CampBook,
    text: Option<&CampText>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    use lycoris_engine::world::camp_book::{NEXT_ARROW_PAF, PREVIOUS_ARROW_PAF, WINDOW_PAF};
    let page_text = text
        .and_then(|text| text.window(CampWindowKey::BookView))
        .filter(|state| state.subject == (u32::from(book.index) << 16) | u32::from(book.page))
        .map(|state| state.window.message(4));
    if !book.window_shown() {
        return Ok(0);
    }
    let before = items.len();
    let mut sequence = 0x1B00;
    // The book is one picture, not a repeating texture, and only the book
    // draws: in Fit to window the sides are black (decision 8), and so is
    // whatever of the frame the book leaves uncovered. 1000 is its panels'
    // depth; the backdrop goes behind them.
    camp_menu_draw::push_side_bars(items, 1000, &mut sequence);
    let [width, height] = [overlay::PLANE_WIDTH, overlay::PLANE_HEIGHT].map(|side| side as i32);
    items.push(overlay::plane_quad(
        overlay::PlaneRect {
            x: -width / 2,
            y: -height / 2,
            width,
            height,
        },
        [0x8000_0000; 4],
        None,
        1001,
        sequence,
    ));
    sequence = sequence.wrapping_add(1);
    let art = items.len();
    // Emitted in the art's own units; `BookFrame` squeezes it.
    let unsqueezed = DisplayMode::FourThree;
    let window = source.member(WINDOW_PAF)?;
    let shift = source.offset(WINDOW_PAF, unsqueezed);
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        window,
        WINDOW_PAF,
        &mut sequence,
        60,
        shift,
        unsqueezed,
        &[],
        &[3],
        diagnostics,
    )?;
    let text = source
        .books
        .get(usize::from(book.index))
        .and_then(Option::as_ref);
    match text {
        Some(pages) => {
            draw_packet_scaled(
                items,
                images,
                font,
                raster,
                window,
                4,
                pages.packet(book.page),
                pages.local_tiles(),
                shift,
                0xB00C_0000 + (u64::from(book.index) << 16) + u64::from(book.page),
                unsqueezed,
                Some(0x20),
                None,
                (!font.fixed_pitch()).then_some(BOOK_ENGLISH_SCALE),
                page_text.as_ref(),
                &mut sequence,
                diagnostics,
            )?;
        }
        None => diagnostics.push(format!(
            "[overlay.camp-book-text-missing] book {} message data {} did not decode",
            book.index,
            book.message()
        )),
    }
    let [previous, next] = book.arrow_clocks();
    for (id, clock) in [(PREVIOUS_ARROW_PAF, previous), (NEXT_ARROW_PAF, next)] {
        let Some(clock) = clock else {
            continue;
        };
        let source_arrow = source.member(id)?;
        // A PAF animation with an end of FLT_MAX: the attribute-0x4000 track
        // loops for as long as the arrow exists.
        let duration = f32::from(source_arrow.duration.max(1));
        let mut arrow = source_arrow.clone();
        item_window_draw::replay_paf_animation(&mut arrow, source_arrow, clock % duration);
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &arrow,
            id,
            &mut sequence,
            59,
            source.offset(id, unsqueezed),
            unsqueezed,
            &[],
            &[],
            diagnostics,
        )?;
    }
    BookFrame::for_mode(mode).place(&mut items[art..]);
    Ok(items.len() - before)
}

/// The USA disc's camp text scale (Items members 0x15E object 4 and 0x2F6
/// object 3; the dialogue's own glyph box, 2867 by 5734). At it the book's
/// English lines, which were broken for it, end inside the text object's
/// 512-pixel box, and the line pitch (0x20) spaces them as Settings' comments
/// are (0x1C on a box about 38 tall).
pub(crate) const BOOK_ENGLISH_SCALE: [f32; 2] = [0.7, 1.4];

/// Where the book's art lands in the frame: `x' = (x - centre) * scale[0]`,
/// `y' = y * scale[1]`, in plane units about the plane centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BookFrame {
    pub centre: f64,
    pub scale: [f64; 2],
}

impl BookFrame {
    /// The book's content across, in the art's units: the left page's
    /// labels (ink from -329) to the right page's R1 label (ink to 319), with
    /// 4 pixels either side. The text stays inside its object's box (-209 to
    /// 303), as the widest English page (book 0 page 1, to 292) does.
    pub const CONTENT: [f64; 2] = [-333.0, 323.0];

    #[must_use]
    pub fn for_mode(mode: DisplayMode) -> Self {
        match mode {
            // The art is a 16:9 picture: the squeeze fills the frame. Each
            // panel's top-right corner comes out a pixel low (-239 against
            // -240), so the book is enlarged uniformly by a pixel to cover
            // the frame's top row.
            DisplayMode::SixteenNine => {
                let bleed = 240.0 / 239.0;
                Self {
                    centre: 0.0,
                    scale: [f64::from(mode.overlay_horizontal_scale()) * bleed, bleed],
                }
            }
            // Uniform, so nothing stretches: the content spans the width,
            // centred, and the outer panels' edges are cropped.
            DisplayMode::FourThree => {
                let [left, right] = Self::CONTENT;
                let fit = f64::from(overlay::PLANE_WIDTH) / (right - left);
                Self {
                    centre: (left + right) / 2.0,
                    scale: [fit; 2],
                }
            }
        }
    }

    /// Every plane coordinate of the book, a rotated sprite's explicit
    /// corners included. The side bars stay on the plane's edges.
    fn place(self, items: &mut [OverlayItem]) {
        let [sx, sy] = self.scale;
        for item in items {
            if item.space != lycoris_render::overlay::Space::Plane
                || item.reach == lycoris_render::overlay::Reach::Fill
            {
                continue;
            }
            item.rect = [
                (item.rect[0] - self.centre) * sx,
                item.rect[1] * sy,
                item.rect[2] * sx,
                item.rect[3] * sy,
            ];
            if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } =
                &mut item.kind
            {
                for point in points.iter_mut() {
                    let [x, y] = point.map(f64::from_bits);
                    *point = [((x - self.centre) * sx).to_bits(), (y * sy).to_bits()];
                }
            }
        }
    }
}
