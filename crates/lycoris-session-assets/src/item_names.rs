use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{rmf::GlyphTable, slz, source::AssetSource};
use std::io;

pub const ROSTER_KIND: u32 = 0;
/// The enemy roster.
pub const ENEMY_KIND: u32 = 1;
/// The item name table.
pub const ITEM_NAME_KIND: u32 = 6;

#[must_use]
pub fn parameter_disk(kind: u32) -> Option<DiskIndex> {
    (kind < 8).then(|| DiskIndex(18 + kind))
}

/// `+0x2C`, the offset both roster tables put a name at.
const ROSTER_NAME_OFFSET: usize = 0x2c;
/// The enemy record's own entity id.
const ENEMY_ID_OFFSET: usize = 0x26;
/// The halfword whose bits 5..8 are the variant.
const ENEMY_VARIANT_OFFSET: usize = 0x10;

pub const ENEMY_ID_BASE: u32 = 1000;
/// One past the last enemy id (`sltiu at, s3, 0x499`).
pub const ENEMY_ID_END: u32 = 1177;
/// 1024 items: the item parameter table is 1024 × 28 and this one 1024 × 42.
pub const ITEM_COUNT: usize = 1024;

/// Enough for the largest of the three tables with room to spare.
const MAX_ENCODED_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 1024 * 1024;
const MAX_BLOCKS: usize = 1;

/// One table's record geometry. Every field is a number read off the engine's
/// own arithmetic, and the Japanese release narrows all three tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameLayout {
    /// Bytes per record.
    pub stride: usize,
    /// Byte offset of the first glyph word inside the record.
    pub offset: usize,
    /// Glyph words the engine copies at most.
    pub words: usize,
}

#[must_use]
pub const fn item_layout(build: GameBuild) -> NameLayout {
    match build {
        GameBuild::Japan => NameLayout {
            stride: 32,
            offset: 0,
            words: 16,
        },
        _ => NameLayout {
            stride: 42,
            offset: 0,
            words: 21,
        },
    }
}

#[must_use]
pub const fn roster_layout(build: GameBuild) -> NameLayout {
    match build {
        GameBuild::Japan => NameLayout {
            stride: 0x22c,
            offset: ROSTER_NAME_OFFSET,
            words: 8,
        },
        _ => NameLayout {
            stride: 0x23c,
            offset: ROSTER_NAME_OFFSET,
            words: 16,
        },
    }
}

#[must_use]
pub const fn enemy_layout(build: GameBuild) -> NameLayout {
    match build {
        GameBuild::Japan => NameLayout {
            stride: 92,
            offset: ROSTER_NAME_OFFSET,
            words: 8,
        },
        _ => NameLayout {
            stride: 108,
            offset: ROSTER_NAME_OFFSET,
            words: 16,
        },
    }
}

/// One decoded name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name {
    /// Decoded through the reviewed English glyph table.
    Text(String),
    /// Raw glyph IDs from the Japanese release. See the module note.
    ShiftJis(Vec<u16>),
}

impl Name {
    /// The written name, when this build has a character mapping for it.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            Self::ShiftJis(_) => None,
        }
    }
}

/// One enemy row of disc file 19, in table order.
#[derive(Debug, Clone)]
pub struct EnemyRow {
    /// The record's own id at `+0x26`. Zero terminates the engine's scan.
    pub id: u16,
    /// `(record[+0x10] >> 5) & 0xF`.
    pub variant: u8,
    /// The record's name, when it has one.
    pub name: Option<Name>,
}

/// Every written name the shipped tables carry, decoded once.
#[derive(Debug, Clone)]
pub struct GameNames {
    build: GameBuild,
    layout: NameLayout,
    items: Vec<Option<Name>>,
    characters: Vec<Option<Name>>,
    enemies: Vec<EnemyRow>,
}

impl GameNames {
    /// Read and decode all three tables from the source.
    ///
    /// Three bounded reads (disc files 24, 19 and 18) and three SLZ decodes.
    /// This is preparation work: it touches the source once, on attach, and
    /// never during playback.
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let items = read_parameter_table(source, ITEM_NAME_KIND)?;
        let enemies = read_parameter_table(source, ENEMY_KIND)?;
        let characters = read_parameter_table(source, ROSTER_KIND)?;
        Self::from_tables(build, &items, &enemies, &characters)
    }

    /// The same, when the caller has already decoded the character roster
    /// (disc file 18) — only disc files 24 and 19 are read.
    pub fn load_with_roster(
        source: &dyn AssetSource,
        build: GameBuild,
        character_parameters: &[u8],
    ) -> io::Result<Self> {
        let items = read_parameter_table(source, ITEM_NAME_KIND)?;
        let enemies = read_parameter_table(source, ENEMY_KIND)?;
        Self::from_tables(build, &items, &enemies, character_parameters)
    }

    /// The same decode over tables the caller already holds.
    pub fn from_tables(
        build: GameBuild,
        item_names: &[u8],
        enemy_parameters: &[u8],
        character_parameters: &[u8],
    ) -> io::Result<Self> {
        let glyphs = glyph_table(build);
        let layout = item_layout(build);
        let roster = roster_layout(build);
        let enemy = enemy_layout(build);
        let items = item_names
            .chunks_exact(layout.stride)
            .map(|record| decode_name(record, layout, glyphs.as_ref()))
            .collect();
        let characters = character_parameters
            .chunks_exact(roster.stride)
            .map(|record| decode_name(record, roster, glyphs.as_ref()))
            .collect();
        let enemies = enemy_parameters
            .chunks_exact(enemy.stride)
            .map(|record| EnemyRow {
                id: read_u16(record, ENEMY_ID_OFFSET).unwrap_or_default(),
                variant: u8::try_from(
                    (read_u16(record, ENEMY_VARIANT_OFFSET).unwrap_or_default() >> 5) & 0xf,
                )
                .unwrap_or_default(),
                name: decode_name(record, enemy, glyphs.as_ref()),
            })
            .collect();
        Ok(Self {
            build,
            layout,
            items,
            characters,
            enemies,
        })
    }

    #[must_use]
    pub fn build(&self) -> GameBuild {
        self.build
    }

    #[must_use]
    pub fn item_layout(&self) -> NameLayout {
        self.layout
    }

    /// Records in the item name table.
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Records in the character roster.
    #[must_use]
    pub fn character_count(&self) -> usize {
        self.characters.len()
    }

    /// Rows in the enemy table, variants included.
    #[must_use]
    pub fn enemy_row_count(&self) -> usize {
        self.enemies.len()
    }

    /// The item's written name, or `None` when the table does not name it.
    #[must_use]
    pub fn item_name(&self, item: u32) -> Option<&str> {
        self.item(item)?.text()
    }

    /// The item's name as the table stores it, whatever this build's encoding.
    #[must_use]
    pub fn item(&self, item: u32) -> Option<&Name> {
        usize::try_from(item)
            .ok()
            .and_then(|index| self.items.get(index))?
            .as_ref()
    }

    /// The roster character's written name.
    #[must_use]
    pub fn character_name(&self, character: u32) -> Option<&str> {
        self.character(character)?.text()
    }

    #[must_use]
    pub fn character(&self, character: u32) -> Option<&Name> {
        usize::try_from(character)
            .ok()
            .and_then(|index| self.characters.get(index))?
            .as_ref()
    }

    #[must_use]
    pub fn enemy_name(&self, enemy: u32) -> Option<&str> {
        self.enemy(enemy)?.text()
    }

    #[must_use]
    pub fn enemy(&self, enemy: u32) -> Option<&Name> {
        self.enemy_variant(enemy, None)
    }

    /// The same, with the variant nibble the engine matches when the caller
    /// passes a non-negative one.
    #[must_use]
    pub fn enemy_variant(&self, enemy: u32, variant: Option<u8>) -> Option<&Name> {
        if !(ENEMY_ID_BASE + 1..ENEMY_ID_END).contains(&enemy) {
            return None;
        }
        let wanted = u16::try_from(enemy).ok()?;
        let start = usize::try_from(enemy - ENEMY_ID_BASE).ok()?;
        for row in self.enemies.get(start..)? {
            if row.id == 0 {
                return None;
            }
            if row.id == wanted && variant.is_none_or(|want| want == row.variant) {
                return row.name.as_ref();
            }
        }
        None
    }

    /// Every enemy row, in table order. Inspection only.
    #[must_use]
    pub fn enemy_rows(&self) -> &[EnemyRow] {
        &self.enemies
    }
}

/// The reviewed English glyph table, or `None` for a build it does not describe.
fn glyph_table(build: GameBuild) -> Option<GlyphTable> {
    match build {
        // The Japanese font is a different repaint; see the module note.
        GameBuild::Japan => None,
        _ => lycoris_formats::rmf::english_glyph_table().ok(),
    }
}

fn read_u16(record: &[u8], at: usize) -> Option<u16> {
    let low = *record.get(at)?;
    let high = *record.get(at + 1)?;
    Some(u16::from_le_bytes([low, high]))
}

/// The engine's own copy loop: NUL-terminated halfwords, capped at
/// `layout.words`.
fn decode_name(record: &[u8], layout: NameLayout, glyphs: Option<&GlyphTable>) -> Option<Name> {
    let mut raw = Vec::new();
    for index in 0..layout.words {
        let word = read_u16(record, layout.offset + index * 2)?;
        if word == 0 {
            break;
        }
        raw.push(word);
    }
    if raw.is_empty() {
        return None;
    }
    let Some(glyphs) = glyphs else {
        return Some(Name::ShiftJis(raw));
    };
    let mut text = String::new();
    for word in &raw {
        // A word the reviewed table does not know makes the whole name
        // untrustworthy; a partly decoded name is worse than no name.
        text.push_str(glyphs.get(*word)?);
    }
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| Name::Text(trimmed.to_owned()))
}

/// One bounded read plus one SLZ block, the way `decode_parameter_file` does it.
fn read_parameter_table(source: &dyn AssetSource, kind: u32) -> io::Result<Vec<u8>> {
    let disk = parameter_disk(kind)
        .ok_or_else(|| io::Error::other(format!("parameter kind {kind} is out of range")))?;
    let size = source.size(disk)?;
    if size == 0 || size > MAX_ENCODED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "name parameter disc file {} has invalid encoded size {size}",
                disk.0
            ),
        ));
    }
    let bytes = source.read_range(disk, 0, size)?;
    if !bytes.starts_with(b"SLZ") && !bytes.starts_with(b"SLE") {
        return Ok(bytes);
    }
    let mut blocks = slz::decode_chain(&bytes, MAX_DECODED_BYTES, MAX_BLOCKS)?;
    if blocks.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("name parameter disc file {} is not one SLZ block", disk.0),
        ));
    }
    Ok(blocks.remove(0))
}

#[cfg(test)]
#[path = "../tests/unit/item_names/tests.rs"]
mod tests;
