//! Mod feature `kh2-combo`: Jack's battle command menu and L1 shortcut
//! panel, drawn from the mod's menu art (`builtin/kh2/command-menu`): a
//! 2D sequence laid out on a 512x416 screen, its picture, and the names in
//! the game font.
use crate::item_window_draw::camp_text_bank;
use crate::live_message::{GlyphRaster, MAX_TOKENS, build_atlases, page_slots};
use kh2_formats::seqd::{Blend, Seqd};
use lycoris_core::GameBuild;
use lycoris_engine::combat::kh2_menu::{MenuFrame, ROWS, ReactionShow, Row, Status, Sub, rows};
use lycoris_engine::message::{
    MessagePacket, camp_windows as number_law,
    layout::{Dimensions, LaidPage, PageStyle, SpacingTable},
};
use lycoris_formats::font::Font;
use lycoris_render::{
    blend::{BlendMode, GsAlpha},
    overlay::{self, OverlayImage, OverlayItem, OverlayKind, PlaneRect, TextureKey, TextureRef},
    text_layout,
    view::DisplayMode,
};
use std::{cell::RefCell, io, sync::Arc};

const FIRST_KEY: u64 = 0x4b48_324d_0000_0000;
/// The menu draws over the battle HUD.
const PRIORITY: u16 = 990;
/// The sequence's screen and picture.
const SCREEN: [f32; 2] = [512.0, 416.0];
const PICTURE: [f32; 2] = [512.0, 256.0];
/// The page's left edge, and each deeper page's step right.
const PAGE_X: i32 = 28;
const PAGE_STEP: i32 = 16;
const ROW_PITCH: i32 = 22;
/// A selected row sits this far right of the others.
const SELECTED_SHIFT: i32 = 8;
/// A row's text sits here from the row's active key.
const TEXT_OFFSET: [i32; 2] = [10, -7];
/// The menu text's message size and its font's height on the sequence's
/// screen: glyphs scale by their ratio.
const MESSAGE_SIZE: f32 = 14.0;
const MESSAGE_FONT_HEIGHT: f32 = 18.0;
/// The message font's glyph cell height, and how far its glyphs sit below
/// the line, on the sequence's screen before scaling.
const MESSAGE_FONT_CELL: f32 = 24.0;
const MESSAGE_GLYPH_DROP: f32 = 2.0;
/// The game font's cell.
const FONT_CELL: f32 = 32.0;
/// Capital letters' top and height in the message font's cell, and in the
/// game font's: the game font's glyphs are sized and placed so their
/// capitals match.
const MESSAGE_CAPITALS_TOP: f32 = 7.0;
const MESSAGE_CAPITALS: f32 = 14.0;
const FONT_CAPITALS_TOP: f32 = 8.5;
const FONT_CAPITALS: f32 = 13.0;

/// The game font's glyph cell height on the sequence's screen: its capitals
/// as tall as the message font's.
fn game_cell_height() -> f32 {
    text_cell_height() * MESSAGE_CAPITALS / MESSAGE_FONT_CELL * FONT_CELL / FONT_CAPITALS
}

/// How far the game font's cells' tops sit below the text's place: its
/// capitals centred where the message font's are.
fn game_cell_top() -> f32 {
    let centre = text_cell_top()
        + text_cell_height() * (MESSAGE_CAPITALS_TOP + MESSAGE_CAPITALS / 2.0) / MESSAGE_FONT_CELL;
    centre - game_cell_height() * (FONT_CAPITALS_TOP + FONT_CAPITALS / 2.0) / FONT_CELL
}

/// The menu text's glyph cell height on the sequence's screen.
fn text_cell_height() -> f32 {
    MESSAGE_FONT_CELL * MESSAGE_SIZE / MESSAGE_FONT_HEIGHT
}

/// How far the glyph cells' tops sit below the text's place: the line's
/// height and the drop, less the cell.
fn text_cell_top() -> f32 {
    let line = (MESSAGE_FONT_HEIGHT * (MESSAGE_SIZE / MESSAGE_FONT_HEIGHT)) as i32;
    line as f32 + MESSAGE_GLYPH_DROP - text_cell_height()
}
const OPEN_GROUP: usize = 7;
const OPEN_AT: [i32; 2] = [28, 322];

/// Root page groups by colour (yellow, red): title, its first showing, the
/// page switch, selected, middle and last rows.
const ROOT_TITLE: [usize; 2] = [0x57, 0x1f];
const ROOT_TITLE_FIRST: [usize; 2] = [0x56, 0x1e];
const ROOT_TITLE_SWITCH: [usize; 2] = [0x58, 0x20];
const ROOT_SELECTED: [usize; 2] = [0x4e, 0x16];
const ROOT_MIDDLE: [usize; 2] = [0x55, 0x1d];
const ROOT_LAST: [usize; 2] = [0x50, 0x18];
/// The pulsing dot beside the selected root row, by colour.
const ROOT_DOT: [usize; 2] = [0x2f, 0x2e];
/// The list page groups: title, selected, middle and last rows.
const LIST_TITLE: usize = 0x3c;
const LIST_SELECTED: usize = 0x39;
const LIST_MIDDLE: usize = 0x3b;
const LIST_LAST: usize = 0x3a;
/// The party list's groups: title, selected, middle and last rows.
const PARTY_TITLE: usize = 0x40;
const PARTY_SELECTED: usize = 0x3d;
const PARTY_MIDDLE: usize = 0x3f;
const PARTY_LAST: usize = 0x3e;
const CURSOR_FIRST_PAGE: usize = 0x14;
const CURSOR_OTHER: usize = 0x15;
const SHORTCUT_TITLE: usize = 0x41;
/// Shortcut rows by button: Circle, Triangle, Square, Cross.
const SHORTCUT_ROWS: [usize; 4] = [0x43, 0x45, 0x44, 0x42];
/// The reaction prompt's groups: offered, faded without and after a use,
/// and the use's flash.
const REACTION_IN: usize = 2;
const REACTION_OUT: usize = 0;
const REACTION_OUT_USED: usize = 1;
const REACTION_FLASH: usize = 4;
/// The reaction prompt's place: this far right, and this far above the
/// first row of a page of `n` rows less `ROW_PITCH * n`.
const REACTION_X: i32 = 36;
const REACTION_Y: i32 = 377;
/// The reaction label's colour (its alpha follows the prompt).
const REACTION_TEXT: u32 = 0x00e6_e6e6;

/// Text colours by status, unselected and selected (RGB, 0x80 = 1.0).
fn text_colour(status: Status, selected: bool) -> u32 {
    let rgb: u32 = match (status, selected) {
        (Status::Usable, false) => 0xb4b4b4,
        (Status::Usable, true) => 0xe6e6e6,
        (Status::Short, false) => 0x0079b7,
        (Status::Short, true) => 0x00a7ff,
        (_, false) => 0x646464,
        (_, true) => 0x969696,
    };
    0x8000_0000 | rgb
}

/// The shortcut panel's text colours by status.
fn shortcut_colour(status: Status) -> u32 {
    0x8000_0000
        | match status {
            Status::Usable => 0xe6e6e6,
            Status::Short => 0x00a7ff,
            _ => 0x646464,
        }
}

/// The icon group of a root row's command, if it has one.
fn icon(row: Row) -> Option<usize> {
    match row {
        Row::Attack => Some(0x25),
        Row::Magic => Some(0x29),
        Row::Items => Some(0x27),
        Row::Limit => Some(0x28),
        Row::Command | Row::Link => None,
    }
}

struct Art {
    seqd: Seqd,
    image: OverlayImage,
}

thread_local! {
    static ART: RefCell<Option<(Arc<[u8]>, Arc<Art>)>> = const { RefCell::new(None) };
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn word(bytes: &[u8], at: usize) -> io::Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| invalid("menu art cut short"))
}

fn parse_art(bytes: &[u8]) -> io::Result<Art> {
    if !bytes.starts_with(b"LTKH2CM1") {
        return Err(invalid("not the menu art"));
    }
    let length = word(bytes, 8)? as usize;
    let seqd = Seqd::parse(
        bytes
            .get(12..12 + length)
            .ok_or_else(|| invalid("menu art cut short"))?,
    )?;
    let at = 12 + length;
    let [width, height] = [word(bytes, at)?, word(bytes, at + 4)?];
    let texels = bytes
        .get(at + 8..at + 8 + 4 * width as usize * height as usize)
        .ok_or_else(|| invalid("menu art picture cut short"))?;
    // The overlay keeps GS alpha (0x80 opaque).
    let pixels: Arc<[[u8; 4]]> = texels
        .chunks_exact(4)
        .map(|p| {
            [
                p[0],
                p[1],
                p[2],
                ((u16::from(p[3]) * 128 + 127) / 255) as u8,
            ]
        })
        .collect();
    Ok(Art {
        seqd,
        image: OverlayImage {
            key: TextureKey {
                id: FIRST_KEY,
                revision: 0,
            },
            dimensions: [width, height],
            pixels,
            sdf: None,
        },
    })
}

/// The active mods' menu art, parsed once per mod load.
fn art() -> io::Result<Option<Arc<Art>>> {
    let Some(bytes) = crate::mods_state::kh2_command_menu() else {
        return Ok(None);
    };
    let cached = ART.with_borrow(|art| {
        art.as_ref()
            .filter(|(held, _)| Arc::ptr_eq(held, &bytes))
            .map(|(_, art)| art.clone())
    });
    if let Some(art) = cached {
        return Ok(Some(art));
    }
    let art = Arc::new(parse_art(&bytes)?);
    ART.with_borrow_mut(|held| *held = Some((bytes, art.clone())));
    Ok(Some(art))
}

/// A point of the sequence's screen on the plane.
fn plane(point: [f32; 2]) -> [f32; 2] {
    [
        point[0] * 640.0 / SCREEN[0] - 320.0,
        point[1] * 480.0 / SCREEN[1] - 240.0,
    ]
}

struct Draw<'a, 'r> {
    items: &'a mut Vec<OverlayItem>,
    images: &'a mut Vec<OverlayImage>,
    art: &'a Art,
    font: &'a Font,
    raster: Option<&'a GlyphRaster<'r>>,
    diagnostics: &'a mut Vec<String>,
    sequence: u32,
    first: usize,
    /// The disc font's glyph box (width, height).
    proportion: Option<[u16; 2]>,
}

impl Draw<'_, '_> {
    /// Group `group` `elapsed` frames in, placed at `at`.
    fn group(&mut self, group: usize, elapsed: u32, at: [i32; 2]) -> i32 {
        let (frame, _) = self.art.seqd.frame(group, elapsed);
        let quads = self
            .art
            .seqd
            .quads(group, frame, [at[0] as f32, at[1] as f32], 1.0);
        for quad in quads {
            // Each quad keeps its own four corners, so rotated, scaled and
            // mirrored keys draw as authored.
            let points = quad.corners.map(|corner| plane(corner).map(f64::from));
            let xs = points.map(|p| p[0]);
            let ys = points.map(|p| p[1]);
            let left = xs.into_iter().fold(f64::INFINITY, f64::min);
            let top = ys.into_iter().fold(f64::INFINITY, f64::min);
            let right = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let bottom = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
            if right - left <= 0.0 || bottom - top <= 0.0 {
                continue;
            }
            let [u0, v0, u1, v1] = quad.uv.map(|v| v as f32);
            let corners = quad.colours.map(u32::from_le_bytes);
            let mut item = overlay::plane_quad(
                PlaneRect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                corners,
                Some(TextureRef {
                    key: self.art.image.key,
                    uv: [
                        u0 / PICTURE[0],
                        v0 / PICTURE[1],
                        u1 / PICTURE[0],
                        v1 / PICTURE[1],
                    ],
                }),
                PRIORITY,
                self.sequence,
            );
            item.rect = [left, top, right - left, bottom - top];
            // Filtered unless the key asks for point sampling.
            item.kind = OverlayKind::ScriptSprite {
                points: points.map(|p| p.map(f64::to_bits)),
                tfx: 0,
                tcc: 1,
                filter: if quad.point { 0 } else { 3 },
                alpha_fix: None,
                window: None,
            };
            let (raw, blend) = match quad.blend {
                Blend::Normal => (0x44, BlendMode::Alpha),
                Blend::Add => (0x48, BlendMode::Add),
                Blend::Subtract => (0x42, BlendMode::Subtract),
            };
            item.alpha = GsAlpha::from_raw(raw);
            item.blend = blend;
            self.items.push(item);
            self.sequence = self.sequence.saturating_add(1);
        }
        frame
    }

    /// Where a child of `group` at `at` is placed: its active key's place.
    fn child_origin(&self, group: usize, frame: i32, at: [i32; 2]) -> [i32; 2] {
        let active = self
            .art
            .seqd
            .active_position(group, frame)
            .unwrap_or([0; 2]);
        [at[0] + active[0], at[1] + active[1]]
    }

    /// Text `packet` placed at `at` on the sequence's screen.
    fn text(
        &mut self,
        packet: &[u8],
        local: Option<&lycoris_formats::font::TilePage>,
        at: [i32; 2],
        colour: u32,
    ) -> io::Result<()> {
        // The text's height on the plane, its width in the disc font's own
        // proportion.
        let Some([wide, high]) = self.proportion else {
            return Ok(());
        };
        let height =
            number_law::GLYPH_BOX_UNIT * game_cell_height() * 480.0 / SCREEN[1] / FONT_CELL;
        let style = PageStyle {
            dimensions: Dimensions {
                width: (height * f32::from(wide) / f32::from(high)) as u16,
                height: height as u16,
            },
            ..crate::item_window_draw::camp_text_style([1.0, 1.0])
        };
        let parsed = MessagePacket::parse(0, packet, style, MAX_TOKENS)?;
        let mut laid: LaidPage =
            parsed.simple_page_with_style([0, 0], style, &SpacingTable::new(self.font));
        let [x, y] = plane([at[0] as f32, at[1] as f32 + game_cell_top()]);
        let origin = [x.round() as i32, y.round() as i32];
        let shift = number_law::reflect_sprite_shift(&laid, origin, number_law::MSG_ALIGN_OFFSET_X);
        lycoris_engine::message::window::translate_page(&mut laid, shift);
        let bank = camp_text_bank();
        let key = FIRST_KEY + 0x0100_0000 + packet_key(packet);
        let slots = page_slots(&laid, laid.drawn, bank);
        let (atlases, uploads) = build_atlases(self.font, local, &slots, key, self.raster)?;
        for image in uploads {
            if !self.images.iter().any(|held| held.key == image.key) {
                self.images.push(image);
            }
        }
        let mut missing = Vec::new();
        let glyphs =
            text_layout::page_quads_in_bank(&laid, &atlases, laid.drawn, bank, &mut missing)?;
        let colour = fill_colour(self.font, bank, colour)?;
        for glyph in &glyphs {
            self.items.push(overlay::glyph_quad_at(
                glyph.rect,
                colour,
                glyph.texture,
                PRIORITY,
                self.sequence,
            ));
            self.sequence = self.sequence.saturating_add(1);
        }
        if !missing.is_empty() {
            self.diagnostics.push(format!(
                "[overlay.kh2-menu-glyph-missing] {} unmapped words",
                missing.len()
            ));
        }
        Ok(())
    }

    fn label(&mut self, text: &str, at: [i32; 2], colour: u32) -> io::Result<()> {
        let packet = ascii_packet(self.font, text);
        self.text(&packet, None, at, colour)
    }
}

/// `colour` scaled so that the font's brightest fill comes out as `colour`
/// itself, as glyphs whose texels are 1.0 do.
fn fill_colour(font: &Font, bank: usize, colour: u32) -> io::Result<u32> {
    let fill = match font.clut() {
        Some(clut) => lycoris_render::font_glyphs::BankPalette::from_clut(clut, bank)?.fill_high,
        None => lycoris_render::font_glyphs::BankPalette::DIALOGUE.fill_high,
    };
    let [r, g, b, a] = colour.to_le_bytes();
    let scale = |value: u8, texel: u8| {
        if texel == 0 {
            value
        } else {
            (u32::from(value) * 0x80 / u32::from(texel)).min(255) as u8
        }
    };
    Ok(u32::from_le_bytes([
        scale(r, fill[0]),
        scale(g, fill[1]),
        scale(b, fill[2]),
        a,
    ]))
}

/// A packet key part, distinct per text.
fn packet_key(packet: &[u8]) -> u64 {
    let hash = packet.iter().fold(0x811C_9DC5u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    });
    u64::from(hash & 0xF_FFFF) << 4
}

/// `text` as a message packet in the game font's glyphs; a character the
/// font has none for is left out.
fn ascii_packet(font: &Font, text: &str) -> Vec<u8> {
    let mut words = Vec::new();
    let mut glyphs = 0u32;
    for character in text.chars() {
        if character == ' ' {
            words.push(0x0001);
        } else if character.is_ascii_graphic()
            && let Some(word) = crate::settings_draw::source_word(font, character as u8)
        {
            words.push(word);
            glyphs += 1;
        }
    }
    packet_of(&words, glyphs)
}

fn packet_of(words: &[u16], glyphs: u32) -> Vec<u8> {
    let mut packet = Vec::with_capacity(10 + 2 * words.len());
    packet.extend_from_slice(&glyphs.to_le_bytes());
    packet.extend_from_slice(&0u32.to_le_bytes());
    for word in words {
        packet.extend_from_slice(&word.to_le_bytes());
    }
    packet.extend_from_slice(&[0, 0]);
    packet.resize(packet.len().next_multiple_of(4), 0);
    packet
}

/// `packet` cut before its first space or line break.
fn first_word(packet: &[u8]) -> Vec<u8> {
    let words: Vec<u16> = packet
        .get(8..)
        .unwrap_or(&[])
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]))
        .take_while(|word| !matches!(word, 0x0000 | 0x0001 | 0x000A))
        .collect();
    packet_of(&words, words.len() as u32)
}

/// The label text of a top-menu row.
fn row_label(row: Row) -> Option<String> {
    let key = match row {
        Row::Attack => "command_attack",
        Row::Magic => "command_magic",
        Row::Items => "command_items",
        Row::Limit => "command_limit",
        Row::Command => return Some("Command".to_owned()),
        Row::Link => return Some("Link".to_owned()),
    };
    crate::kh2_text::get(key)
}

/// In a wider frame the menu keeps its shape and its place from the
/// frame's left edge.
fn keep_left(items: &mut [OverlayItem], display: DisplayMode) {
    let scale = f64::from(display.overlay_horizontal_scale());
    let left = -320.0;
    for item in items {
        item.rect[0] = left + (item.rect[0] - left) * scale;
        item.rect[2] *= scale;
        if let OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[0] = (left + (f64::from_bits(point[0]) - left) * scale).to_bits();
            }
        }
    }
}

/// The menu for `frame`. Without the mod's art nothing is drawn.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &MenuFrame,
    display: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    build: Option<GameBuild>,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(art) = art()? else {
        return Ok(());
    };
    if !images.iter().any(|image| image.key == art.image.key) {
        images.push(art.image.clone());
    }
    let first = items.len();
    let sequence = items
        .iter()
        .map(|item| item.sequence)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut draw = Draw {
        items,
        images,
        art: &art,
        font,
        raster,
        diagnostics,
        sequence,
        first,
        proportion: build.and_then(lycoris_formats::font::dialogue_dimensions),
    };
    let menu = &frame.menu;
    let colour = usize::from(!menu.can_flee);
    let open_length = art.seqd.length(OPEN_GROUP).max(0) as u32;
    if menu.shown < open_length {
        draw.group(OPEN_GROUP, menu.shown, OPEN_AT);
        let end = draw.first;
        keep_left(&mut draw.items[end..], display);
        return Ok(());
    }
    let since_open = menu.shown - open_length;
    if menu.shortcuts {
        shortcut_panel(&mut draw, menu.opened.min(since_open), frame)?;
        reaction(
            &mut draw,
            frame,
            lycoris_engine::combat::kh2_menu::SHORTCUT_BUTTONS.len() as i32,
        )?;
    } else {
        let built = menu.built.min(since_open);
        let selected = menu.selected.min(since_open);
        root_page(&mut draw, built, selected, colour, frame)?;
        reaction(&mut draw, frame, ROWS as i32)?;
        if let Some(sub) = menu.sub {
            list_page(&mut draw, sub, menu.opened.min(since_open), frame, build)?;
        }
        if menu.party {
            party_page(&mut draw, menu.party_opened.min(since_open), frame)?;
        }
    }
    let end = draw.first;
    keep_left(&mut draw.items[end..], display);
    Ok(())
}

fn root_page(
    draw: &mut Draw<'_, '_>,
    built: u32,
    selected_clock: u32,
    colour: usize,
    frame: &MenuFrame,
) -> io::Result<()> {
    let menu = &frame.menu;
    let page = rows(menu.second_page);
    let statuses = menu.view.rows[usize::from(menu.second_page)];
    let n = ROWS as i32;
    let x = PAGE_X;
    // The title: the switch or first showing plays once, then the title.
    let intro = if menu.page_changed {
        ROOT_TITLE_SWITCH[colour]
    } else {
        ROOT_TITLE_FIRST[colour]
    };
    let intro_length = draw.art.seqd.length(intro).max(0) as u32;
    let title_at = [x, 388 - ROW_PITCH * n];
    if built < intro_length {
        draw.group(intro, built, title_at);
    } else {
        draw.group(ROOT_TITLE[colour], built - intro_length, title_at);
    }
    let cursor = usize::from(menu.cursor);
    // The other rows first, then the selected one with its text, its dot
    // and icon over it, and the cursor last.
    let order = (0..ROWS).filter(|index| *index != cursor).chain([cursor]);
    for index in order {
        let row = &page[index];
        let y = 410 - ROW_PITCH * n + ROW_PITCH * index as i32;
        let is_selected = index == cursor && menu.sub.is_none();
        let (group, at, clock) = if index == cursor {
            (
                ROOT_SELECTED[colour],
                [x + SELECTED_SHIFT, y],
                selected_clock,
            )
        } else if index + 1 == ROWS {
            (ROOT_LAST[colour], [x, y], built)
        } else {
            (ROOT_MIDDLE[colour], [x, y], built)
        };
        let shown = draw.group(group, clock, at);
        let origin = draw.child_origin(group, shown, at);
        let status = statuses[index];
        let label = match row {
            Row::Limit if menu.view.limit_label.is_some() => menu
                .view
                .limit_label
                .as_deref()
                .and_then(crate::kh2_text::get),
            Row::Link if menu.view.link_breaks => crate::kh2_text::get("limit_repeat_name"),
            _ if status == Status::Unknown => Some("?".to_owned()),
            _ => row_label(*row),
        };
        if let Some(label) = label {
            draw.label(
                &label,
                [origin[0] + TEXT_OFFSET[0], origin[1] + TEXT_OFFSET[1]],
                text_colour(status, index == cursor),
            )?;
        }
        if index == cursor {
            let icon = if status == Status::Unknown {
                None
            } else {
                icon(*row)
            };
            if let Some(icon) = icon {
                draw.group(ROOT_DOT[colour], selected_clock, origin);
                draw.group(icon, selected_clock, origin);
            }
        }
        if is_selected {
            let cursor_group = if menu.second_page {
                CURSOR_OTHER
            } else {
                CURSOR_FIRST_PAGE
            };
            draw.group(cursor_group, selected_clock, [x, y]);
        }
    }
    Ok(())
}

/// The reaction prompt above a page of `rows` rows, with its label and the
/// flash of a use.
fn reaction(draw: &mut Draw<'_, '_>, frame: &MenuFrame, rows: i32) -> io::Result<()> {
    let prompt = &frame.menu.reaction;
    let at = [REACTION_X, REACTION_Y - ROW_PITCH * rows];
    let group = match prompt.show {
        ReactionShow::In => REACTION_IN,
        ReactionShow::Out => REACTION_OUT,
        ReactionShow::OutUsed => REACTION_OUT_USED,
    };
    let (_, done) = draw.art.seqd.frame(group, prompt.clock);
    if prompt.drawn() && !done {
        let shown = draw.group(group, prompt.clock, at);
        if let Some(label) = prompt.label.as_deref().and_then(crate::kh2_text::get) {
            let origin = draw.child_origin(group, shown, at);
            let alpha = draw
                .art
                .seqd
                .active_colour(group, shown)
                .map_or(0x80, |colour| colour[3]);
            draw.label(
                &label,
                [origin[0] + TEXT_OFFSET[0], origin[1] + TEXT_OFFSET[1]],
                (u32::from(alpha) << 24) | REACTION_TEXT,
            )?;
        }
    }
    if let Some(clock) = prompt.flash
        && !draw.art.seqd.frame(REACTION_FLASH, clock).1
    {
        draw.group(REACTION_FLASH, clock, at);
    }
    Ok(())
}

fn list_page(
    draw: &mut Draw<'_, '_>,
    sub: Sub,
    clock: u32,
    frame: &MenuFrame,
    build: Option<GameBuild>,
) -> io::Result<()> {
    let menu = &frame.menu;
    let listed = lycoris_engine::combat::kh2_menu::magic_list(&menu.view.spells);
    let entries: Vec<Status> = match sub {
        Sub::Magic => listed
            .iter()
            .map(|spell| menu.view.spells[usize::from(*spell)])
            .collect(),
        Sub::Link => menu.view.links.iter().map(|(_, status)| *status).collect(),
    };
    let n = entries.len() as i32;
    let x = PAGE_X + PAGE_STEP;
    if sub == Sub::Magic {
        draw.group(LIST_TITLE, clock, [x, 388 - ROW_PITCH * n]);
    }
    let cursor = usize::from(menu.sub_cursor(sub));
    // The selected entry draws over the others.
    let order = (0..entries.len())
        .filter(|index| *index != cursor)
        .chain((cursor < entries.len()).then_some(cursor));
    for index in order {
        let status = &entries[index];
        let y = 410 - ROW_PITCH * n + ROW_PITCH * index as i32;
        let (group, at) = if index == cursor {
            (LIST_SELECTED, [x + SELECTED_SHIFT, y])
        } else if index + 1 == entries.len() {
            (LIST_LAST, [x, y])
        } else {
            (LIST_MIDDLE, [x, y])
        };
        let shown = draw.group(group, clock, at);
        let origin = draw.child_origin(group, shown, at);
        let at = [origin[0] + TEXT_OFFSET[0], origin[1] + TEXT_OFFSET[1]];
        let colour = text_colour(*status, index == cursor);
        match sub {
            Sub::Magic => {
                let spell = listed[index];
                if let Some(name) = spell_name(spell, menu.view.spell_tiers[usize::from(spell)]) {
                    draw.label(&name, at, colour)?;
                }
            }
            Sub::Link => {
                let number = menu.view.links[index].0;
                link_name(draw, frame, build, number, at, colour)?;
            }
        }
        if index == cursor && !menu.party {
            draw.group(CURSOR_OTHER, clock, [x, y]);
        }
    }
    Ok(())
}

/// The party list over the Magic list: the members' own names.
fn party_page(draw: &mut Draw<'_, '_>, clock: u32, frame: &MenuFrame) -> io::Result<()> {
    let menu = &frame.menu;
    let n = frame.party_names.len() as i32;
    let x = PAGE_X + 2 * PAGE_STEP;
    draw.group(PARTY_TITLE, clock, [x, 388 - ROW_PITCH * n]);
    let cursor = usize::from(menu.party_cursor);
    for (index, name) in frame.party_names.iter().enumerate() {
        let y = 410 - ROW_PITCH * n + ROW_PITCH * index as i32;
        let (group, at) = if index == cursor {
            (PARTY_SELECTED, [x + SELECTED_SHIFT, y])
        } else if index + 1 == frame.party_names.len() {
            (PARTY_LAST, [x, y])
        } else {
            (PARTY_MIDDLE, [x, y])
        };
        let shown = draw.group(group, clock, at);
        let origin = draw.child_origin(group, shown, at);
        let at = [origin[0] + TEXT_OFFSET[0], origin[1] + TEXT_OFFSET[1]];
        let colour = text_colour(Status::Usable, index == cursor);
        if !name.is_empty() {
            draw.text(&packet_of(name, name.len() as u32), None, at, colour)?;
        }
        if index == cursor {
            draw.group(CURSOR_OTHER, clock, [x, y]);
        }
    }
    Ok(())
}

/// Link `number`'s name, cut to its first word.
fn link_name(
    draw: &mut Draw<'_, '_>,
    frame: &MenuFrame,
    build: Option<GameBuild>,
    number: u8,
    at: [i32; 2],
    colour: u32,
) -> io::Result<()> {
    let (Some(names), Some(build)) = (frame.link_names.as_ref(), build) else {
        return Ok(());
    };
    let Some(message) = lycoris_session_assets::message_asset_from_rmf(
        names,
        u16::from(number).saturating_sub(1),
        build,
    )?
    else {
        return Ok(());
    };
    let packet = first_word(&message.packet);
    draw.text(&packet, message.local_tiles.as_deref(), at, colour)
}

/// A spell's name at the tier it is cast: `spell_<spell>_<tier>`, else the
/// menu tier's `spell_<spell>` (the pack has only that one so far).
pub(crate) fn spell_name(spell: u8, tier: u8) -> Option<String> {
    crate::kh2_text::get(&format!("spell_{spell}_{tier}"))
        .or_else(|| crate::kh2_text::get(&format!("spell_{spell}")))
}

fn shortcut_panel(draw: &mut Draw<'_, '_>, clock: u32, frame: &MenuFrame) -> io::Result<()> {
    let shortcuts = frame.menu.view.shortcuts.slots;
    let n = shortcuts.len() as i32;
    let x = PAGE_X;
    draw.group(SHORTCUT_TITLE, clock, [x, 388 - ROW_PITCH * n]);
    for (slot, spell) in shortcuts.iter().enumerate() {
        let y = 410 - ROW_PITCH * n + ROW_PITCH * slot as i32;
        let group = SHORTCUT_ROWS[slot];
        let shown = draw.group(group, clock, [x, y]);
        let origin = draw.child_origin(group, shown, [x, y]);
        let Some(spell) = spell else {
            continue;
        };
        let status = frame.menu.view.spells[usize::from(*spell)];
        let tier = frame.menu.view.spell_tiers[usize::from(*spell)];
        if let Some(name) = spell_name(*spell, tier) {
            draw.label(
                &name,
                [origin[0] + TEXT_OFFSET[0], origin[1] + TEXT_OFFSET[1]],
                shortcut_colour(status),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_word_stops_at_a_space() {
        let packet = packet_of(&[0x8041, 0x8042, 0x0001, 0x8043], 3);
        assert_eq!(first_word(&packet), packet_of(&[0x8041, 0x8042], 2));
    }

    #[test]
    fn text_cells_scale_by_the_message_size() {
        assert!((text_cell_height() - 56.0 / 3.0).abs() < 1e-4);
        assert!((text_cell_top() + 8.0 / 3.0).abs() < 1e-4);
        let capitals = game_cell_height() * FONT_CAPITALS / FONT_CELL;
        let scaled = MESSAGE_CAPITALS * text_cell_height() / MESSAGE_FONT_CELL;
        assert!((capitals - scaled).abs() < 1e-4);
    }

    #[test]
    fn screen_corners_map_to_the_plane() {
        assert_eq!(plane([0.0, 0.0]), [-320.0, -240.0]);
        assert_eq!(plane([512.0, 416.0]), [320.0, 240.0]);
    }
}
