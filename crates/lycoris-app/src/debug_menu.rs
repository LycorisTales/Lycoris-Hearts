//! Native CRadiDebug text and rectangles. CText uses disc-file4's original
//! small ASCII atlas; menu labels use the shipped TextMessage font, page1.
use crate::live_message::{BankedSlot, MAX_OVERLAY_ASSET_BYTES, MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_core::DiskIndex;
use lycoris_engine::debug_menu::{DebugMenuFrame, DebugProcessingStatus};
use lycoris_engine::message::layout::{GlyphMetrics, SpacingTable};
use lycoris_formats::{
    font::{self, Font},
    paf,
    source::AssetSource,
};
use lycoris_render::{
    blend::{BlendMode, GsAlpha},
    overlay::{self, OverlayImage, OverlayItem, OverlayKind, PlaneRect, TextureKey, TextureRef},
    view::{self, DisplayMode},
};
use std::io;

const ASCII_KEY: TextureKey = TextureKey {
    id: 0x4442_4746_4f4e_5400,
    revision: 1,
};
const MENU_FIRST_KEY: u64 = 0x0500;
const FIRST_SEQUENCE: u32 = 16384;
const WHITE: u32 = 0x80ff_ffff;
const NORMAL: u32 = 0x8080_8080;

// CText::m_ucFontDatabase, debug step0_00 0x37EF90. Each printable byte
//33..126 owns an eight-texel cell coordinate and its proportional width.
const ASCII_METRICS: [u8; 190] = [
    0x00, 0x04, 0x01, 0x06, 0x02, 0x09, 0x04, 0x09, 0x06, 0x0e, 0x08, 0x09, 0x0a, 0x02, 0x0b, 0x05,
    0x0c, 0x05, 0x0d, 0x06, 0x0e, 0x0a, 0x10, 0x04, 0x11, 0x04, 0x12, 0x03, 0x13, 0x07, 0x14, 0x09,
    0x16, 0x05, 0x17, 0x09, 0x19, 0x09, 0x1b, 0x0a, 0x1d, 0x08, 0x20, 0x09, 0x22, 0x09, 0x24, 0x09,
    0x26, 0x08, 0x27, 0x04, 0x28, 0x04, 0x29, 0x09, 0x2b, 0x09, 0x2d, 0x08, 0x2e, 0x08, 0x2f, 0x0d,
    0x31, 0x0c, 0x33, 0x08, 0x34, 0x0b, 0x36, 0x0a, 0x38, 0x07, 0x39, 0x06, 0x3a, 0x0c, 0x3c, 0x09,
    0x3e, 0x03, 0x3f, 0x07, 0x40, 0x08, 0x41, 0x06, 0x42, 0x0e, 0x44, 0x0a, 0x46, 0x0d, 0x48, 0x08,
    0x49, 0x0c, 0x4b, 0x07, 0x4c, 0x08, 0x4d, 0x07, 0x4e, 0x08, 0x4f, 0x0b, 0x51, 0x0e, 0x53, 0x0a,
    0x55, 0x09, 0x57, 0x07, 0x58, 0x04, 0x59, 0x07, 0x5a, 0x04, 0x5b, 0x08, 0x5c, 0x09, 0x5e, 0x04,
    0x60, 0x09, 0x62, 0x09, 0x64, 0x08, 0x66, 0x09, 0x68, 0x09, 0x6a, 0x05, 0x6b, 0x0a, 0x6d, 0x08,
    0x6e, 0x03, 0x6f, 0x04, 0x70, 0x08, 0x71, 0x03, 0x72, 0x0d, 0x74, 0x08, 0x75, 0x09, 0x77, 0x09,
    0x79, 0x09, 0x7b, 0x05, 0x7c, 0x07, 0x7d, 0x05, 0x7e, 0x08, 0x80, 0x09, 0x82, 0x0d, 0x84, 0x09,
    0x86, 0x09, 0x88, 0x07, 0x89, 0x06, 0x8a, 0x03, 0x8b, 0x07, 0x8c, 0x09, 0x00, 0x00,
];

pub(crate) struct DebugFont {
    image: OverlayImage,
}
impl DebugFont {
    #[cfg(test)]
    pub(crate) fn test_image(image: OverlayImage) -> Self {
        Self { image }
    }
    pub(crate) fn image(&self) -> &OverlayImage {
        &self.image
    }
    pub(crate) fn load(source: &dyn AssetSource) -> io::Result<Self> {
        // LoadFont33C4C0 reads file4, decompresses, then LoadTexture(...,31).
        let index = DiskIndex(4);
        let size = source.size(index)?;
        if size > MAX_OVERLAY_ASSET_BYTES as u64 {
            return Err(io::Error::other("debug font exceeds asset budget"));
        }
        let raw = source.read_range(index, 0, size)?;
        let bytes = if raw.starts_with(b"SLZ") || raw.starts_with(b"SLE") {
            lycoris_formats::slz::decode_chain(&raw, MAX_OVERLAY_ASSET_BYTES, 1)?
                .into_iter()
                .next()
                .ok_or_else(|| io::Error::other("debug font has no decompressed block"))?
        } else {
            raw
        };
        let page = paf::TexturePageImage::new(bytes, 0, MAX_PAGE_BYTES)?;
        // Reset33BD94 and the supplied live CText packet agree: PSMT4,
        // TCC1, TFX0, first sixteen-colour CLUT; TEX1=0x61, ALPHA=0x44.
        let binding = paf::TexturePage::from_word(0x0001_141f).binding(0x14);
        let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        Ok(Self {
            image: OverlayImage::new(ASCII_KEY, &rgba)?,
        })
    }
    pub(crate) fn ascii(
        &self,
        out: &mut Vec<OverlayItem>,
        x: u16,
        y: u16,
        text: &str,
        color: u32,
        shadow: bool,
    ) {
        self.ascii_shadow(out, x, y, text, color, shadow.then_some(0x8010_1010));
    }
    pub(crate) fn ascii_shadow(
        &self,
        out: &mut Vec<OverlayItem>,
        x: u16,
        y: u16,
        text: &str,
        color: u32,
        shadow: Option<u32>,
    ) {
        // Locate scales against CDB's576x416 draw target. Reset truncates
        // 16.01*0.9 and16.01*0.5*1.85 to14/14 fixed-point size units.
        let origin = [
            f64::from(x) - 320.0,
            f64::from(y) * (f64::from(f32::from_bits(0x4109_a269)) * 1.85 / 16.0) * 480.0 / 416.0
                - 240.0,
        ];
        let scale = [14.0 / 16.0 * 640.0 / 576.0, 14.0 / 16.0 * 480.0 / 416.0];
        let mut pen = origin;
        for byte in text.bytes() {
            if byte == b'\n' {
                pen[0] = origin[0];
                pen[1] += 16.0 * scale[1];
                continue;
            }
            if byte == b' ' {
                // CText::Print 33C070 MOVZ selects4 for ordinary text;
                //15 is reserved for its separately enabled fixed-width mode.
                pen[0] += 4.0 * scale[0];
                continue;
            }
            if !(33..=126).contains(&byte) {
                continue;
            }
            let index = usize::from(byte - 33) * 2;
            let coord = ASCII_METRICS[index];
            let width = f64::from(ASCII_METRICS[index + 1]);
            let u = f32::from(coord & 31) * 8.0 + 0.5;
            let v = f32::from(coord & 0xe0) * 0.5 + 0.25;
            let dims = self.image.dimensions.map(|v| v as f32);
            let texture = TextureRef {
                key: self.image.key,
                uv: [
                    u / dims[0],
                    v / dims[1],
                    (u + width as f32) / dims[0],
                    (v + 16.0) / dims[1],
                ],
            };
            let rect = [pen[0], pen[1], width * scale[0], 16.0 * scale[1]];
            if let Some(shadow) = shadow {
                let mut shadow_rect = rect;
                shadow_rect[0] += 2.0 * scale[0];
                shadow_rect[1] += 2.0 * scale[1];
                out.push(ascii_quad(shadow_rect, texture, shadow, out.len() as u32));
            }
            out.push(ascii_quad(rect, texture, color, out.len() as u32));
            pen[0] += (width + 1.0) * scale[0];
        }
    }
}

fn ascii_quad(rect: [f64; 4], texture: TextureRef, color: u32, sequence: u32) -> OverlayItem {
    let mut item = overlay::glyph_quad_at(
        PlaneRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        color,
        texture,
        1,
        FIRST_SEQUENCE + sequence,
    );
    item.rect = rect;
    let [x, y, w, h] = rect;
    item.kind = OverlayKind::ScriptSprite {
        points: [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|p| p.map(f64::to_bits)),
        tfx: 0,
        tcc: 1,
        filter: 3,
        alpha_fix: None,
    };
    item.alpha = GsAlpha::from_raw(0x44);
    item.blend = BlendMode::Alpha;
    item
}

#[derive(Debug)]
struct GameGlyph {
    slot: font::GlyphSlot,
    rect: PlaneRect,
    color: u32,
}

enum GameTextCell {
    Glyph(font::GlyphSlot),
    Space(i32),
}

fn sjis_ascii(byte: u8) -> Option<u16> {
    let pair = match byte {
        b'0'..=b'9' => [0x82, 0x4f + byte - b'0'],
        b'A'..=b'Z' => [0x82, 0x60 + byte - b'A'],
        b'a'..=b'z' => [0x82, 0x81 + byte - b'a'],
        b' ' => [0x81, 0x40],
        b'(' => [0x81, 0x69],
        b')' => [0x81, 0x6a],
        b'/' => [0x81, 0x5e],
        b'-' => [0x81, 0x7c],
        b':' => [0x81, 0x46],
        _ => return None,
    };
    Some(u16::from_le_bytes(pair))
}

fn game_text(
    font: &Font,
    glyphs: &mut Vec<GameGlyph>,
    text: &str,
    x: i32,
    baseline: i32,
    dimension: [u16; 2],
    color: u32,
) {
    game_text_codes(
        font,
        glyphs,
        text.bytes().filter_map(sjis_ascii),
        x,
        baseline,
        dimension,
        color,
    );
}
fn game_text_codes(
    font: &Font,
    glyphs: &mut Vec<GameGlyph>,
    codes: impl Iterator<Item = u16>,
    x: i32,
    baseline: i32,
    dimension: [u16; 2],
    color: u32,
) {
    // ConvetStringFromSJIS emits command01 for an ideographic space.
    // PutText's command advance is7 at the menu's0A00 width, not20.
    let space = SpacingTable::new(font).space_advance(dimension[0]).units;
    let words = codes.filter_map(|code| {
        if code == font::SJIS_IDEOGRAPHIC_SPACE {
            Some(GameTextCell::Space(space))
        } else {
            font.glyph_for_shift_jis(code)
                .and_then(|w| font::glyph_page_slot(w, 1))
                .map(GameTextCell::Glyph)
        }
    });
    place_words(font, glyphs, words, x, baseline, dimension, color);
}
fn place_words(
    font: &Font,
    glyphs: &mut Vec<GameGlyph>,
    words: impl Iterator<Item = GameTextCell>,
    x: i32,
    baseline: i32,
    dimension: [u16; 2],
    color: u32,
) {
    let size = font::glyph_box(dimension).map(|v| v as i32);
    let mut pen = x;
    for cell in words {
        match cell {
            GameTextCell::Glyph(slot) => {
                glyphs.push(GameGlyph {
                    slot,
                    rect: PlaneRect {
                        x: pen,
                        y: baseline - size[1],
                        width: size[0],
                        height: size[1],
                    },
                    color,
                });
                pen += font.advance(dimension[0], slot.page, slot.half, slot.index) as i32;
            }
            GameTextCell::Space(advance) => pen += advance,
        }
    }
}

fn border(out: &mut Vec<OverlayItem>, rect: PlaneRect, mode: DisplayMode) {
    rectangle(out, rect, mode, WHITE, 56, true);
}
fn rectangle(
    out: &mut Vec<OverlayItem>,
    rect: PlaneRect,
    mode: DisplayMode,
    color: u32,
    priority: u16,
    outline: bool,
) {
    let rect = PlaneRect {
        x: rect.x.min(rect.x + rect.width),
        y: rect.y.min(rect.y + rect.height),
        width: rect.width.abs(),
        height: rect.height.abs(),
    };
    if !outline {
        let mut item = overlay::plane_quad(
            rect,
            [color; 4],
            None,
            priority,
            FIRST_SEQUENCE + out.len() as u32,
        );
        item.rect = view::overlay_wide_plane_rect(mode, item.rect);
        out.push(item);
        return;
    }
    let PlaneRect {
        x,
        y,
        width,
        height,
    } = rect;
    // CreateBoxlF4 emits x + width and y + height as the line-strip
    // endpoints. Thin quads keep those authored edges; half-open quad
    // coverage does not justify moving the right or bottom edge inward.
    for r in [
        PlaneRect {
            x,
            y,
            width,
            height: 1,
        },
        PlaneRect {
            x,
            y: y + height,
            width,
            height: 1,
        },
        PlaneRect {
            x,
            y,
            width: 1,
            height,
        },
        PlaneRect {
            x: x + width,
            y,
            width: 1,
            height,
        },
    ] {
        let mut item = overlay::plane_quad(
            r,
            [color; 4],
            None,
            priority,
            FIRST_SEQUENCE + out.len() as u32,
        );
        item.rect = view::overlay_wide_plane_rect(mode, item.rect);
        out.push(item);
    }
}

fn field(value: Option<impl std::fmt::Display>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| v.to_string())
}
fn processing(font: &DebugFont, out: &mut Vec<OverlayItem>, p: &DebugProcessingStatus) {
    font.ascii(
        out,
        488,
        56,
        &format!("MapNum({}, {})", field(p.map), field(p.map_location)),
        WHITE,
        true,
    );
    if p.event_script.is_some() {
        font.ascii(
            out,
            480,
            88,
            &format!(
                "EventNum({}, {})",
                field(p.event_file),
                field(p.event_script)
            ),
            WHITE,
            true,
        );
    }
    if let Some(packet) = p.talk_packet {
        font.ascii(out, 480, 104, &format!("TalkPacket({packet})"), WHITE, true);
    }
    if let Some((step, detail)) = p.field_step {
        font.ascii(
            out,
            496,
            104,
            &format!("FieldStep({step},{detail})"),
            WHITE,
            true,
        );
    }
    // PrintPerformance starts at(16,8) and writes three preceding newlines;
    // CText advances each by its current14-pixel glyph height, not Locate's
    // y scale. Preserve that native position while omitting the other fields.
    let mut time_items = Vec::new();
    font.ascii(
        &mut time_items,
        16,
        8,
        &format!(
            "Radiata World Time {:03}  {:02}:{:02}:{:02}:{:02}",
            p.time.day, p.time.hour, p.time.minute, p.time.second, p.time.frame
        ),
        WHITE,
        true,
    );
    let offset = 3.0 * 14.0 * 480.0 / 416.0;
    let first_time_sequence = FIRST_SEQUENCE + out.len() as u32;
    for (index, item) in time_items.iter_mut().enumerate() {
        item.rect[1] += offset;
        if let OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[1] = (f64::from_bits(point[1]) + offset).to_bits();
            }
        }
        item.sequence = first_time_sequence + index as u32;
    }
    out.extend(time_items);
}

#[cfg(test)]
pub(crate) fn test_processing(
    font: &DebugFont,
    status: &DebugProcessingStatus,
) -> Vec<OverlayItem> {
    let mut items = Vec::new();
    processing(font, &mut items, status);
    items
}

pub(crate) fn compose(
    font: &Font,
    ascii: Option<&DebugFont>,
    frame: &DebugMenuFrame,
    mode: DisplayMode,
) -> io::Result<(Vec<OverlayItem>, Vec<OverlayImage>)> {
    let mut out = Vec::new();
    let mut images = Vec::new();
    let mut glyphs = Vec::new();
    if frame.page.is_some() || frame.stand.is_some() || frame.editor.is_some() {
        out.push(overlay::plane_quad(
            PlaneRect {
                x: -320,
                y: -240,
                width: 640,
                height: 480,
            },
            [0x6020_2020; 4],
            None,
            57,
            FIRST_SEQUENCE,
        ));
    }
    if let Some(page) = &frame.page {
        if let Some(ascii) = ascii {
            ascii.ascii(&mut out, 80, 24, "Debug Screen", WHITE, true);
            if !page.editing_number {
                ascii.ascii(
                    &mut out,
                    240,
                    24,
                    &format!("Page({} / {})", page.page, page.pages),
                    WHITE,
                    true,
                );
                ascii.ascii(
                    &mut out,
                    400,
                    24,
                    &format!("Menu({} / {})", page.row + 1, page.rows.len()),
                    WHITE,
                    true,
                );
            }
        }
        for (i, row) in page.rows.iter().enumerate() {
            let baseline = -168 + i as i32 * 28;
            if let Some(codes) = row.item.label_shift_jis() {
                game_text_codes(
                    font,
                    &mut glyphs,
                    codes.iter().copied(),
                    -280,
                    baseline,
                    [0x0a00, 0x0e00],
                    NORMAL,
                );
            } else {
                game_text(
                    font,
                    &mut glyphs,
                    row.item.label(),
                    -280,
                    baseline,
                    [0x0a00, 0x0e00],
                    NORMAL,
                );
            }
            game_text(
                font,
                &mut glyphs,
                &row.value,
                120,
                baseline,
                [0x0800, 0x0e00],
                NORMAL,
            );
        }
        border(
            &mut out,
            PlaneRect {
                x: if page.editing_number { 120 } else { -280 },
                y: -196 + i32::from(page.cursor_row) * 28,
                width: if page.editing_number {
                    i32::from(page.digits) * 16
                } else {
                    400
                },
                height: 28,
            },
            mode,
        );
    }
    if let Some(stand) = &frame.stand {
        if let Some(ascii) = ascii {
            for index in 0..256usize {
                let valid = stand.positions.get(index).is_some_and(Option::is_some);
                ascii.ascii_shadow(
                    &mut out,
                    24 + (index / 16) as u16 * 38,
                    64 + (index % 16) as u16 * 16,
                    &index.to_string(),
                    if valid { WHITE } else { 0x4060_6060 },
                    Some(0x8000_0000),
                );
            }
            let selected = usize::from(stand.selected);
            ascii.ascii_shadow(
                &mut out,
                12 + (selected / 16) as u16 * 38 + u16::from(stand.arrow_offset),
                64 + (selected % 16) as u16 * 16,
                ">",
                WHITE,
                Some(0x8000_0000),
            );
            if let Some(Some((position, yaw))) = stand.positions.get(selected) {
                ascii.ascii_shadow(
                    &mut out,
                    32,
                    332,
                    &format!(
                        "Pos({},{},{})\nRot({})\n",
                        position[0] as i32,
                        position[1] as i32,
                        position[2] as i32,
                        (180.0 * yaw / std::f32::consts::PI) as i32
                    ),
                    WHITE,
                    Some(0x8000_0000),
                );
            }
        }
    }
    if let Some(editor) = &frame.editor {
        for rect in &editor.rects {
            rectangle(
                &mut out,
                PlaneRect {
                    x: i32::from(rect.x),
                    y: i32::from(rect.y),
                    width: i32::from(rect.width),
                    height: i32::from(rect.height),
                },
                mode,
                rect.color,
                rect.priority,
                rect.outline,
            );
        }
        for text in &editor.texts {
            if let Some(position) = text.native_name_position {
                let dimension = (4096.0 * text.name_scale) as u16;
                let dimensions = text.native_dimensions.unwrap_or([dimension; 2]);
                if !text.native_sjis_words.is_empty() {
                    game_text_codes(
                        font,
                        &mut glyphs,
                        text.native_sjis_words.iter().copied(),
                        i32::from(position[0]),
                        i32::from(position[1]),
                        dimensions,
                        text.color,
                    );
                    continue;
                }
                let words = text
                    .name_words
                    .iter()
                    .copied()
                    .take_while(|w| *w != 0)
                    .map(|w| {
                        font::glyph_page_slot(w, 1).map_or_else(
                            || GameTextCell::Space(font::default_advance(dimensions[0]) as i32),
                            GameTextCell::Glyph,
                        )
                    });
                place_words(
                    font,
                    &mut glyphs,
                    words,
                    i32::from(position[0]),
                    i32::from(position[1]),
                    dimensions,
                    text.color,
                );
            } else if let Some(ascii) = ascii {
                ascii.ascii_shadow(
                    &mut out,
                    text.x,
                    text.y,
                    &text.text,
                    text.color,
                    text.shadow_color,
                );
            }
        }
    }
    if let (Some(p), Some(ascii)) = (&frame.processing, ascii) {
        processing(ascii, &mut out, p);
    }
    if !glyphs.is_empty() {
        let mut slots = Vec::new();
        for g in &glyphs {
            let slot = BankedSlot {
                slot: g.slot,
                bank: font::glyph_clut_bank(g.slot, font::DIALOGUE_BANK),
            };
            if !slots.contains(&slot) {
                slots.push(slot);
            }
        }
        let (atlases, atlas_images) =
            crate::live_message::build_atlases(font, None, &slots, MENU_FIRST_KEY, None)?;
        for g in glyphs {
            let atlas = atlases
                .find_in_bank(g.slot, font::DIALOGUE_BANK)
                .ok_or_else(|| io::Error::other("native debug menu glyph atlas unavailable"))?;
            let cell = g
                .slot
                .index
                .checked_sub(atlas.first)
                .ok_or_else(|| io::Error::other("debug glyph atlas index underflow"))?;
            let uv = overlay::atlas_uv(cell as u32, atlas.columns, atlas.rows)?;
            let mut item = overlay::glyph_quad_at(
                g.rect,
                g.color,
                TextureRef { key: atlas.key, uv },
                50,
                FIRST_SEQUENCE + out.len() as u32,
            );
            item.rect = view::overlay_wide_plane_rect(mode, item.rect);
            out.push(item);
        }
        images.extend(atlas_images);
    }
    if let Some(ascii) = ascii {
        if out
            .iter()
            .any(|item| item.texture.is_some_and(|t| t.key == ASCII_KEY))
        {
            images.push(ascii.image.clone());
        }
    }
    Ok((out, images))
}

#[cfg(test)]
#[path = "../tests/unit/debug_menu_draw/tests.rs"]
mod tests;
