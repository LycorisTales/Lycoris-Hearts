//! Original config background and tapered cursor, with live source-glyph text.
//! Archive ids are zero-based: extracted _menu/0006 is PAF archive 5.
use crate::{
    live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS},
    save_load_surface::SaveLoadSurface,
};
use lycoris_formats::{
    font::{Font, Limits as FontLimits},
    paf,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, Placement, TextureKey},
    paf_draw,
    view::DisplayMode,
};
use std::{collections::BTreeMap, io, path::Path};

const CONFIG_ARCHIVE: u32 = 5;
const BACKGROUND: usize = 0x1B0;
const CURSOR: usize = 0x1AE;
const CONFIG_TEXTURE_SLOT: u16 = 19;
const CONFIG_TEXTURE_MEMBER: usize = 42;

pub(crate) struct SettingsArtwork {
    background: paf::Paf,
    cursor: paf::Paf,
    texture: paf::TexturePageImage,
    images: Vec<OverlayImage>,
    font: Font,
    text: Option<BitmapText>,
    surface: Option<SaveLoadSurface>,
}
impl SettingsArtwork {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let source = open_source(path, DEFAULT_READ_LIMIT)?;
        Self::load(source.as_ref())
    }
    fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let build = lycoris_formats::build::identify(source)?.build;
        if !matches!(
            build,
            lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Japan
        ) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Settings artwork requires a supported Radiata Stories source",
            ));
        }
        let archive = paf::read_archive(source, CONFIG_ARCHIVE, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("Config PAF archive 5 is absent"))?;
        let background = archive
            .member(BACKGROUND, &paf::Limits::default())?
            .ok_or_else(|| io::Error::other("Config background PAF 0x1B0 is absent"))?;
        let cursor = archive
            .member(CURSOR, &paf::Limits::default())?
            .ok_or_else(|| io::Error::other("Config tapered cursor PAF 0x1AE is absent"))?;
        let texture = lycoris_session_assets::item_window::read_texture_page(
            source,
            0,
            CONFIG_TEXTURE_MEMBER,
        )?;
        Ok(Self {
            background,
            cursor,
            texture,
            images: Vec::new(),
            font: Font::load(source, build, &FontLimits::default())?,
            text: None,
            surface: None,
        })
    }
    pub(crate) fn render(
        &mut self,
        render: &egui_wgpu::RenderState,
        _mode: DisplayMode,
        canvas: [u32; 2],
        cursor_target: Option<[f32; 2]>,
    ) -> io::Result<egui::TextureId> {
        // Native source geometry occupies a 640x448 plane. This adaptation uses
        // that plane for both display aspects; the host fits the requested target.
        let placement = Placement::draw_target(canvas)?;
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
        let mut items = Vec::new();
        let mut sequence = 0;
        emit(
            &self.background,
            &self.texture,
            &mut self.images,
            &mut items,
            [0, 0],
            &mut sequence,
        )?;
        if let Some([x, y]) = cursor_target {
            // GetTargetPosition uses the selected text x and bottom minus five.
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
        self.surface
            .as_mut()
            .unwrap()
            .render(render, &items, &self.images)?;
        self.surface
            .as_ref()
            .and_then(SaveLoadSurface::texture_id)
            .ok_or_else(|| io::Error::other("Settings surface retired"))
    }
    pub(crate) fn text(&mut self, ctx: &egui::Context) -> &BitmapText {
        self.text
            .get_or_insert_with(|| BitmapText::load(ctx, &self.font))
    }
    pub(crate) fn retire(&mut self, render: &egui_wgpu::RenderState) {
        if let Some(mut surface) = self.surface.take() {
            surface.retire(render);
        }
    }
}

fn emit(
    plate: &paf::Paf,
    texture: &paf::TexturePageImage,
    images: &mut Vec<OverlayImage>,
    items: &mut Vec<OverlayItem>,
    translate: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let evaluated = plate.evaluate(0.0, [0, 0]);
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        let Some(word) = primitive.page() else {
            continue;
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
    }
    Ok(())
}

struct BitmapGlyph {
    uv: egui::Rect,
    advance: f32,
    size: [f32; 2],
    offset: [f32; 2],
    ink: egui::Rect,
}
pub(crate) struct BitmapText {
    texture: egui::TextureHandle,
    glyphs: BTreeMap<char, BitmapGlyph>,
}
impl BitmapText {
    fn load(ctx: &egui::Context, font: &Font) -> Self {
        let mut pixels = vec![egui::Color32::TRANSPARENT; 512 * 192];
        let mut glyphs = BTreeMap::new();
        // The Japanese Latin tiles are square, with taller ink and no native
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
        for (index, byte) in (b'!'..=b'~').enumerate() {
            let Some(word) = source_word(font, byte) else {
                continue;
            };
            let Some(slot) = font.resolve(word, 1) else {
                continue;
            };
            let Some(rgba) = bitmap_glyph(font, word) else {
                continue;
            };
            let Some(ink) = ink_bounds(&rgba.pixels) else {
                continue;
            };
            let left = index % 16 * 32;
            let top = index / 16 * 32;
            for y in 0..32 {
                for x in 0..32 {
                    let pixel = rgba.pixels[y * 32 + x];
                    pixels[(top + y) * 512 + left + x] = egui::Color32::from_rgba_unmultiplied(
                        pixel[0], pixel[1], pixel[2], pixel[3],
                    );
                }
            }
            let (bounds, advance, size, offset) = if japanese {
                let width = (ink[2] - ink[0]) as f32;
                let height = (ink[3] - ink[1]) as f32;
                (
                    ink,
                    (width + 2.0) / 32.0 * tile_width,
                    [width / 32.0 * tile_width, height / 32.0 * tile_height],
                    [0.0, baseline + ink[1] as f32 / 32.0 * tile_height],
                )
            } else {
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
                char::from(byte),
                BitmapGlyph {
                    uv: egui::Rect::from_min_max(
                        egui::pos2(
                            (left + bounds[0]) as f32 / 512.0,
                            (top + bounds[1]) as f32 / 192.0,
                        ),
                        egui::pos2(
                            (left + bounds[2]) as f32 / 512.0,
                            (top + bounds[3]) as f32 / 192.0,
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
        let texture = ctx.load_texture(
            "native-settings-source-latin",
            egui::ColorImage::new([512, 192], pixels),
            egui::TextureOptions::LINEAR,
        );
        Self { texture, glyphs }
    }
    fn supported(&self, text: &str) -> bool {
        text.chars()
            .all(|ch| ch == ' ' || self.glyphs.contains_key(&ch))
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
        if self.width(text, height) <= max_width {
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
            return fallback_text(painter, position, text, height, max_width, colour);
        }
        let bounds = self
            .measure(painter, text, height, max_width)
            .translate(position.to_vec2());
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
                    colour,
                );
                x += glyph.advance * height;
            }
        }
        bounds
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
                painter, position, text, height, max_width, max_lines, colour,
            );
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
fn bitmap_glyph(font: &Font, word: u16) -> Option<lycoris_formats::fis::RgbaImage> {
    let slot = font.resolve(word, 1)?;
    font.glyph_image(
        word,
        1,
        lycoris_formats::font::glyph_clut_bank(slot, crate::item_window_draw::camp_text_bank()),
        lycoris_formats::fis::AlphaScale::Host8Bit,
    )
    .ok()
}
fn ink_bounds(pixels: &[[u8; 4]]) -> Option<[usize; 4]> {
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
fn source_word(font: &Font, byte: u8) -> Option<u16> {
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
pub(crate) fn fallback_text(
    painter: &egui::Painter,
    position: egui::Pos2,
    text: &str,
    height: f32,
    max_width: f32,
    colour: egui::Color32,
) -> egui::Rect {
    let galley = fallback_layout(painter, text, height, max_width, colour);
    let position = position + egui::vec2(0.0, height * 0.21);
    let bounds = egui::Rect::from_min_size(position, galley.size());
    painter.galley(position, galley, colour);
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
    painter
        .with_clip_rect(clip.intersect(painter.clip_rect()))
        .galley(
            position + egui::vec2(0.0, height * 0.21),
            galley,
            egui::Color32::WHITE,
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

    #[test]
    #[ignore = "requires original USA and Japanese game sources"]
    fn both_regions_supply_english_glyphs_that_fit_the_native_rows() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso");
        let ctx = egui::Context::default();
        struct TextureCleanup<'a>(&'a egui::Context);
        impl Drop for TextureCleanup<'_> {
            fn drop(&mut self) {
                self.0.tex_manager().write().take_delta().clear();
            }
        }
        for file in ["game.iso", "game-japan.iso"] {
            let _cleanup = TextureCleanup(&ctx);
            let mut art = SettingsArtwork::open(&root.join(file)).unwrap();
            let ink = source_word(&art.font, b'H')
                .and_then(|word| bitmap_glyph(&art.font, word))
                .and_then(|image| ink_bounds(&image.pixels))
                .unwrap();
            let source_height = (ink[3] - ink[1]) as f32 / 32.0;
            let text = art.text(&ctx);
            for label in [
                "Settings",
                "Application",
                "Texture Sampling",
                "Aspect Ratio",
                "Restore Defaults",
                "End",
            ] {
                assert!(text.supported(label), "{file} lacks native English {label}");
            }
            assert!(
                text.width("Texture Sampling", 32.0) < 237.0,
                "{file} row label does not fit"
            );
            assert!(
                text.width("Application", 29.0) < 144.0 * (4.0 / 3.0) * (448.0 / 640.0),
                "{file} application tab does not fit"
            );
            assert!(
                text.width("Console", 30.0) < 151.0 * (4.0 / 3.0) * (448.0 / 640.0),
                "{file} sampling value does not fit the narrower 4:3 target: {}",
                text.width("Console", 30.0)
            );
            assert!(
                text.truncate(
                    "An unusually long external output device display name",
                    30.0,
                    151.0
                )
                .ends_with("...")
            );
            let glyph = &text.glyphs[&'H'];
            let height = if file == "game.iso" {
                source_height
            } else {
                glyph.size[1]
            };
            assert!(
                (height - 18.0 / 32.0).abs() < 0.12,
                "{file} cap height {height} diverges"
            );
            drop(art);
            ctx.tex_manager().write().take_delta().clear();
        }
    }
}
