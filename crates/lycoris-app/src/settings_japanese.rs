//! Assemble one message-local page for the app's Japanese settings text.
//! Each game message collection numbers its own kanji from the same first
//! slot. Only the chosen tiles are retained, under fresh, unique words.

use lycoris_formats::{
    camp_technique::TechniqueData,
    fis::{AlphaScale, RgbaImage},
    font::{self, Font, TileOrigin, TilePage},
    message_text::GlyphCodec,
    source::AssetSource,
};
use lycoris_session_assets::item_window::{ItemDescriptions, read_message_data};
use std::{collections::BTreeMap, io};

#[path = "settings_japanese_map.rs"]
mod glyph_map;

const LOCAL: u16 = (font::GLYPH_SOURCE_MESSAGE_LOCAL as u16) << 14;

pub(crate) struct JapaneseGlyphs {
    shared: GlyphCodec,
    local: BTreeMap<char, u16>,
    pub(crate) tiles: TilePage,
}

impl JapaneseGlyphs {
    pub(crate) fn load(source: &dyn AssetSource, font: &Font) -> io::Result<Self> {
        let shared = GlyphCodec::from_font(font)?;
        let mut local = BTreeMap::new();
        let mut bytes = Vec::new();
        let mut collect = |file: ItemDescriptions, slots: &[(usize, char)]| -> io::Result<()> {
            for &(slot, ch) in slots {
                let tile = file
                    .local_tiles()
                    .and_then(|tiles| tiles.tile(slot))
                    .ok_or_else(|| io::Error::other(format!("missing Settings glyph for {ch}")))?;
                // Each group of 240 glyphs skips the low bytes reserved for controls.
                let index = local.len();
                let group = index / font::GLYPHS_PER_FONT_PAGE;
                let cell = index % font::GLYPHS_PER_FONT_PAGE;
                if group >= 64 {
                    return Err(io::Error::other("too many Settings glyphs"));
                }
                let word =
                    LOCAL | ((group as u16) << 8) | (font::RECORD_LOW_BYTE_MAX + cell as u16);
                if local.insert(ch, word).is_some() {
                    return Err(io::Error::other(format!(
                        "duplicate Settings glyph for {ch}"
                    )));
                }
                bytes.extend_from_slice(tile);
            }
            Ok(())
        };
        let build = font.build();
        for &(number, slots) in glyph_map::MESSAGES {
            let rmf = read_message_data(source, number)?;
            collect(ItemDescriptions::from_rmf(&rmf, build)?, slots)?;
        }
        for &(container, member, slots) in glyph_map::OTHER {
            collect(
                ItemDescriptions::load_member(source, build, container, member)?,
                slots,
            )?;
        }
        for &(character, slots) in glyph_map::TECHNIQUES {
            let technique = TechniqueData::load(source, character, 0, 0)?;
            collect(ItemDescriptions::from_rmf(&technique.rmf, build)?, slots)?;
        }
        let tiles = TilePage::new(
            0,
            0,
            TileOrigin::MessageLocalBlock,
            &bytes,
            &font::Limits::default(),
        )?;
        Ok(Self {
            shared,
            local,
            tiles,
        })
    }

    pub(crate) fn word(&self, ch: char) -> Option<u16> {
        self.shared
            .word(ch)
            .or_else(|| self.local.get(&ch).copied())
    }

    /// Settings packets use their own original local indices, independent
    /// of the compact page used to render the translations.
    pub(crate) fn packet_text(
        &self,
        packet: &lycoris_engine::message::MessagePacket<'_>,
    ) -> Option<String> {
        let (_, slots) = glyph_map::MESSAGES
            .iter()
            .find(|(number, _)| *number == crate::settings_draw::CONFIG_MESSAGES)?;
        let mut text = String::new();
        for token in &packet.tokens {
            if let Some(word) = token.glyph() {
                let ch = if font::glyph_source(word) == font::GLYPH_SOURCE_MESSAGE_LOCAL {
                    let index = font::glyph_font_index(word)?;
                    slots.iter().find(|(slot, _)| *slot == index)?.1
                } else {
                    self.shared.character(word)?
                };
                text.push(ch);
            } else {
                match token.opcode()? {
                    0 => break,
                    1 => text.push(' '),
                    10 => text.push('\n'),
                    // Keep the original renderer for formatted packets.
                    _ => return None,
                }
            }
        }
        Some(text)
    }

    pub(crate) fn name(&self, words: &[u16]) -> Option<String> {
        words
            .iter()
            .map(|&word| self.shared.character(word))
            .collect()
    }

    pub(crate) fn chars(&self) -> impl Iterator<Item = (char, u16)> + '_ {
        (0..LOCAL)
            .filter_map(|word| self.shared.character(word).map(|ch| (ch, word)))
            .chain(self.local.iter().map(|(&ch, &word)| (ch, word)))
    }

    pub(crate) fn glyph_image(&self, font: &Font, word: u16) -> Option<RgbaImage> {
        let slot = font.resolve(word, 1)?;
        if slot.source != font::GLYPH_SOURCE_MESSAGE_LOCAL {
            return crate::settings_draw::bitmap_glyph(font, word);
        }
        self.tiles
            .image(
                slot.index,
                font.clut()?,
                crate::item_window_draw::camp_text_bank(),
                AlphaScale::Host8Bit,
            )
            .ok()
    }
}
