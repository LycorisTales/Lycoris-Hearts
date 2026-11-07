use crate::{
    fis::{AlphaScale, RgbaImage},
    kods::Kods,
    reader::Reader,
    slz,
    source::AssetSource,
};
use lycoris_core::{DiskIndex, GameBuild};
use serde::Serialize;
use std::{collections::BTreeMap, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn read_error(error: crate::reader::ReadError) -> io::Error {
    invalid(error.to_string())
}

// --------------------------------------------------------------- constants --

pub const FONT_FILE: DiskIndex = DiskIndex(0x1A);

pub const CLUT_FILE: DiskIndex = DiskIndex(2);

pub const TILE_WIDTH: usize = 32;
pub const TILE_HEIGHT: usize = 32;
pub const TILE_BYTES: usize = TILE_WIDTH * TILE_HEIGHT / 2;
/// Nibbles per tile, i.e. the length of a decoded index image.
pub const TILE_TEXELS: usize = TILE_WIDTH * TILE_HEIGHT;

pub const CLUT_ENTRIES: usize = 64;
pub const BANK_ENTRIES: usize = 16;
pub const CLUT_BANKS: usize = CLUT_ENTRIES / BANK_ENTRIES;

pub const DIALOGUE_BANK: usize = 1;

pub const MESSAGE_BOX_BANK: usize = 2;

/// `glyph_font_index`'s page stride, `15 * p << 4`.
pub const GLYPHS_PER_FONT_PAGE: usize = 240;
/// A stream word whose low byte is below this is a control record, not a glyph.
pub const RECORD_LOW_BYTE_MAX: u16 = 0x10;

pub const DIALOGUE_FONT_PAGE: u8 = 1;

pub const TILE_MEMBERS: [((u8, u8), usize); 5] = [
    ((0, 1), 0),
    ((1, 0), 2),
    ((1, 1), 3),
    ((2, 0), 4),
    ((2, 1), 5),
];

pub const SPACING_MEMBERS: [((u8, u8), usize); 4] = [
    ((1, 0), 0x16),
    ((1, 1), 0x17),
    ((2, 0), 0x18),
    ((2, 1), 0x19),
];

pub const SJIS_MEMBERS: [(u8, usize); 2] = [(0, 10), (1, 11)];

pub const SJIS_IDEOGRAPHIC_SPACE: u16 = 0x4081;

pub const fn shift_jis_pair(stored: u16) -> [u8; 2] {
    [(stored & 0xFF) as u8, (stored >> 8) as u8]
}

pub const fn clut_offset(build: GameBuild) -> Option<usize> {
    match build {
        GameBuild::Usa | GameBuild::Debug => Some(0x001A_D750),
        GameBuild::Japan => Some(0x001A_D4D0),
        GameBuild::Unknown => None,
    }
}

pub const fn ui_page0_offset(build: GameBuild) -> Option<usize> {
    match build {
        GameBuild::Usa | GameBuild::Debug => Some(0x0018_BF00),
        GameBuild::Japan => Some(0x0018_BC80),
        GameBuild::Unknown => None,
    }
}

/// The dialogue template's `03 20` dimensions, `mes+0x10`/`mes+0x12`.
/// `[0x0B33, 0x1666]` gives a 22x44 glyph box, `[0x0E66, 0x1000]` a 28x32 one.
pub const fn dialogue_dimensions(build: GameBuild) -> Option<[u16; 2]> {
    match build {
        GameBuild::Usa | GameBuild::Debug => Some([0x0B33, 0x1666]),
        GameBuild::Japan => Some([0x0E66, 0x1000]),
        GameBuild::Unknown => None,
    }
}

pub const fn has_spacing_tables(build: GameBuild) -> bool {
    !matches!(build, GameBuild::Japan)
}

pub const fn glyph_box(dimensions: [u16; 2]) -> [u32; 2] {
    [
        (dimensions[0] as u32) << 5 >> 12,
        (dimensions[1] as u32) << 5 >> 12,
    ]
}

pub const fn default_advance(dimension_width: u16) -> u32 {
    (dimension_width as u32) << 5 >> 12
}

// ------------------------------------------------------------ glyph routing --

pub const fn glyph_source(word: u16) -> u8 {
    ((word >> 14) & 3) as u8
}

/// Source 2 — the message file's own trailing tile block.
pub const GLYPH_SOURCE_MESSAGE_LOCAL: u8 = 2;
/// Source 3 — font file `Kods` member 0.
pub const GLYPH_SOURCE_FONT_MEMBER0: u8 = 3;

pub const fn glyph_font_index(word: u16) -> Option<usize> {
    let low = word & 0xFF;
    if low < RECORD_LOW_BYTE_MAX {
        return None;
    }
    Some(
        (low - RECORD_LOW_BYTE_MAX) as usize + ((word >> 8) & 0x3F) as usize * GLYPHS_PER_FONT_PAGE,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GlyphSlot {
    /// `(word >> 14) & 3`.
    pub source: u8,
    pub page: u8,
    pub half: u8,
    pub index: usize,
}

pub const fn glyph_page_slot(word: u16, font_page: u8) -> Option<GlyphSlot> {
    let source = glyph_source(word);
    let Some(index) = glyph_font_index(word) else {
        return None;
    };
    let (page, half) = if source >= 2 {
        (0, source - 2)
    } else {
        (font_page, source)
    };
    Some(GlyphSlot {
        source,
        page,
        half,
        index,
    })
}

#[must_use]
pub const fn glyph_clut_bank(slot: GlyphSlot, bank: usize) -> usize {
    if slot.source == GLYPH_SOURCE_FONT_MEMBER0 {
        0
    } else {
        bank
    }
}

pub fn message_local_block(data: &[u8], size: u32, offset: u32) -> Option<&[u8]> {
    if size == 0 {
        return None;
    }
    let start = usize::try_from(offset).ok()?;
    if start == 0 || start >= data.len() {
        return None;
    }
    let block = data.get(start..)?;
    if block.get(..3) == Some(b"SLZ") {
        return None;
    }
    Some(block)
}

// ------------------------------------------------------------------ limits --

/// Allocation and traversal caps. Nothing here allocates before its declared
/// size has passed the matching cap.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    /// Cap on the raw font disc file.
    pub max_file_bytes: usize,
    /// Cap on one decompressed `Kods` member.
    pub max_member_bytes: usize,
    /// Cap on the compressed-block chain of any one member.
    pub max_blocks: usize,
    /// Cap on the tiles one page may hold.
    pub max_tiles_per_page: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_file_bytes: 32 * 1024 * 1024,
            max_member_bytes: 8 * 1024 * 1024,
            max_blocks: 16,
            max_tiles_per_page: 65536,
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Clut {
    #[serde_as(as = "[_; CLUT_ENTRIES]")]
    words: [u32; CLUT_ENTRIES],
    #[serde_as(as = "[_; CLUT_ENTRIES]")]
    entries: [[u8; 4]; CLUT_ENTRIES],
}

impl Clut {
    fn unswizzle(words: &[u32; CLUT_ENTRIES]) -> [u32; CLUT_ENTRIES] {
        let mut out = *words;
        let mut base = 0usize;
        while base + 32 <= CLUT_ENTRIES {
            for i in 0..8 {
                if let (Some(&low), Some(&high)) =
                    (words.get(base + 8 + i), words.get(base + 16 + i))
                {
                    if let Some(slot) = out.get_mut(base + 8 + i) {
                        *slot = high;
                    }
                    if let Some(slot) = out.get_mut(base + 16 + i) {
                        *slot = low;
                    }
                }
            }
            base += 32;
        }
        out
    }

    /// From the 64 stored words, exactly as the table ships.
    pub fn from_words(words: [u32; CLUT_ENTRIES]) -> Self {
        let flat = Self::unswizzle(&words);
        let mut entries = [[0u8; 4]; CLUT_ENTRIES];
        for (entry, word) in entries.iter_mut().zip(flat.iter()) {
            *entry = [
                (word & 0xFF) as u8,
                ((word >> 8) & 0xFF) as u8,
                ((word >> 16) & 0xFF) as u8,
                ((word >> 24) & 0xFF) as u8,
            ];
        }
        Self { words, entries }
    }

    pub fn parse(image: &[u8], offset: usize) -> io::Result<Self> {
        let reader = Reader::new(image);
        // One bounds check for the whole table before anything is read.
        reader
            .bytes(offset, CLUT_ENTRIES * 4)
            .map_err(|error| invalid(format!("CLUT at {offset:#x}: {error}")))?;
        let mut words = [0u32; CLUT_ENTRIES];
        for (index, word) in words.iter_mut().enumerate() {
            *word = reader.u32(offset + index * 4).map_err(read_error)?;
        }
        Ok(Self::from_words(words))
    }

    /// The built-in text CLUT and the decoded disc file 2 offset this build
    /// keeps it at.
    pub fn builtin(build: GameBuild) -> io::Result<(Self, usize)> {
        let offset = clut_offset(build).ok_or_else(|| {
            invalid(format!(
                "no CLUT offset is recorded for build {build:?}; the build is an explicit input"
            ))
        })?;
        Ok((Self::from_words(crate::embedded::TEXT_CLUT_WORDS), offset))
    }

    /// The stored word, before unswizzling. Preserved so a writer can be exact.
    pub fn raw_word(&self, index: usize) -> Option<u32> {
        self.words.get(index).copied()
    }
    pub fn raw_words(&self) -> &[u32; CLUT_ENTRIES] {
        &self.words
    }
    /// Sixteen unswizzled `RGBA` entries. Alpha is [`AlphaScale::GsStored`].
    pub fn bank(&self, bank: usize) -> Option<&[[u8; 4]]> {
        let start = bank.checked_mul(BANK_ENTRIES)?;
        self.entries.get(start..start.checked_add(BANK_ENTRIES)?)
    }
    pub fn entry(&self, bank: usize, index: usize) -> Option<[u8; 4]> {
        self.bank(bank)?.get(index).copied()
    }

    pub fn is_engine_text_clut(&self) -> bool {
        self.words.first() == Some(&0x0000_0000)
            && self.words.get(1) == Some(&0x0014_1D2C)
            && self.words.get(31) == Some(&0x80FF_FFFF)
    }
}

// -------------------------------------------------------------- tile pages --

/// Where a page's tiles came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileOrigin {
    /// A `Kods` member of the font file.
    FontMember(usize),
    /// A message file's own trailing block, installed as page 0 half 0.
    MessageLocalBlock,
}

/// Tile members whose heap block the console places directly after another
/// tile member's buffer: `(page, half)` of the first, then of the one behind it.
///
/// `CTextMessage::AttachFont` (USA 0x002BA200) allocates member 2
/// (0x002BA334), then spacing member 0x16 (0x002BA3B0), then member 3 (the next
/// pass through 0x002BA334), each through `operator new[]` (0x00124F50) and
/// `CMemoryManager::MallocHigh` (0x0012C050). That carves a block from the low
/// end of the first free block it fits and leaves the remainder directly after
/// it (0x0012C0C0-0x0012C118). The 0x150-byte spacing block lands in an
/// earlier hole, so member 3's block starts where member 2's buffer ends: in
/// every USA savestate here, `+0xA34 - 0x20 == +0xA30 + 155,648` on the text
/// message object `CRadiApp::Startup` stores at `[0x0037FE60]` (0x002B6484),
/// seven of seven.
pub const RESIDENT_SUCCESSORS: [((u8, u8), (u8, u8)); 1] = [((1, 0), (1, 1))];

/// `MallocHigh`'s block header, `0x20` bytes ahead of the pointer it returns
/// (`v1 + 0x20` at 0x0012C154).
pub const HEAP_BLOCK_HEADER: usize = 0x20;
/// `[manager+0x28]`, the main heap's alignment (0x0012C088): 16 in every USA
/// savestate.
pub const HEAP_ALIGNMENT: usize = 0x10;
/// The main heap's manager, `[0x0019EA40]` (`operator new[]` 0x00124F60): the
/// static object at 0x0037FA1C in every USA savestate.
pub const MAIN_HEAP_MANAGER: u32 = 0x0037_FA1C;

/// The header `MallocHigh` writes for a block of `user_bytes`, with every word
/// it does not write left zero.
///
/// The size is `(size + 0x1F + align) & -align` (0x0012C08C-0x0012C09C,
/// stored at 0x0012C118), `+0x05 = 1` (0x0012C158), `+0x06 = 0x4058`
/// (0x0012C148), `+0x10` the manager (0x0012C150) and `+0x1C = 'MeRy'`
/// (0x0012C138-0x0012C140). The address links at `+0x08`/`+0x0C`, the stale
/// free-list links at `+0x14`/`+0x18` and the byte at `+0x04` depend on where
/// the heap put the block, which no disc byte records: those stay zero, the
/// transparent index of every text CLUT bank.
#[must_use]
pub fn heap_block_header(user_bytes: usize) -> Option<[u8; HEAP_BLOCK_HEADER]> {
    let size = user_bytes.checked_add(0x1F + HEAP_ALIGNMENT)? & !(HEAP_ALIGNMENT - 1);
    let size = u32::try_from(size).ok()?;
    let mut header = [0u8; HEAP_BLOCK_HEADER];
    header[0x00..0x04].copy_from_slice(&size.to_le_bytes());
    header[0x05] = 1;
    header[0x06..0x08].copy_from_slice(&0x4058u16.to_le_bytes());
    header[0x10..0x14].copy_from_slice(&MAIN_HEAP_MANAGER.to_le_bytes());
    header[0x1C..0x20].copy_from_slice(&0x4D65_5279u32.to_le_bytes());
    Some(header)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TilePage {
    pub page: u8,
    pub half: u8,
    pub origin: TileOrigin,
    bytes: Vec<u8>,
    tile_count: usize,
    /// Bytes past the last whole tile. Preserved rather than dropped: no font
    /// member on either disc has any, so a non-empty tail is a finding.
    trailing: Vec<u8>,
    /// What the console's tile reads find at and past `tile_count`, as far as
    /// that memory is known, padded with zeros to whole tiles; see
    /// [`Self::tile`]. Empty when nothing past the member is known.
    beyond: Vec<u8>,
    /// SHA-256 of `bytes` (and `beyond`), taken on first use; see
    /// [`Self::fingerprint`].
    #[serde(skip)]
    fingerprint: std::sync::OnceLock<[u8; 32]>,
}

// The fingerprint is a cache of `bytes`, not part of the page's value.
impl PartialEq for TilePage {
    fn eq(&self, other: &Self) -> bool {
        self.page == other.page
            && self.half == other.half
            && self.origin == other.origin
            && self.bytes == other.bytes
            && self.tile_count == other.tile_count
            && self.trailing == other.trailing
            && self.beyond == other.beyond
    }
}

impl Eq for TilePage {}

impl TilePage {
    /// Split a raw block into 512-byte tiles. A partial tail is retained.
    pub fn new(
        page: u8,
        half: u8,
        origin: TileOrigin,
        block: &[u8],
        limits: &Limits,
    ) -> io::Result<Self> {
        let tile_count = block.len() / TILE_BYTES;
        if tile_count > limits.max_tiles_per_page {
            return Err(invalid(format!(
                "font page {page} half {half} declares {tile_count} tiles, above the cap"
            )));
        }
        let whole = tile_count * TILE_BYTES;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(whole).map_err(io::Error::other)?;
        bytes.extend_from_slice(block.get(..whole).unwrap_or_default());
        let tail = block.get(whole..).unwrap_or_default();
        let mut trailing = Vec::new();
        trailing
            .try_reserve_exact(tail.len())
            .map_err(io::Error::other)?;
        trailing.extend_from_slice(tail);
        Ok(Self {
            page,
            half,
            origin,
            bytes,
            tile_count,
            trailing,
            beyond: Vec::new(),
            fingerprint: std::sync::OnceLock::new(),
        })
    }

    /// The member's whole decoded buffer: its tiles, then its partial tail.
    fn resident_bytes(&self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.bytes.len() + self.trailing.len())
            .map_err(io::Error::other)?;
        out.extend_from_slice(&self.bytes);
        out.extend_from_slice(&self.trailing);
        Ok(out)
    }

    /// Record that the console's heap block for `next` directly follows this
    /// member's buffer (see [`RESIDENT_SUCCESSORS`]).
    ///
    /// What a tile read past the last whole tile finds is then this member's
    /// own tail, the alignment slack `MallocHigh` rounded its block up by (not
    /// written: zero), the next block's header ([`heap_block_header`]) and that
    /// member's decoded bytes. Past those the memory is unknown, so the last
    /// tile is completed with zeros and no further tile is readable.
    fn read_on_into(&mut self, next: &[u8]) -> io::Result<()> {
        let own = self.bytes.len() + self.trailing.len();
        let slack = own.next_multiple_of(HEAP_ALIGNMENT) - own;
        let header = heap_block_header(next.len())
            .ok_or_else(|| invalid("font member heap block size overflows"))?;
        let known = self.trailing.len() + slack + header.len() + next.len();
        let padded = known.next_multiple_of(TILE_BYTES);
        let mut beyond = Vec::new();
        beyond.try_reserve_exact(padded).map_err(io::Error::other)?;
        beyond.extend_from_slice(&self.trailing);
        beyond.resize(beyond.len() + slack, 0);
        beyond.extend_from_slice(&header);
        beyond.extend_from_slice(next);
        beyond.resize(padded, 0);
        self.beyond = beyond;
        self.fingerprint = std::sync::OnceLock::new();
        Ok(())
    }

    /// SHA-256 of the whole tiles, and of what reads on past them when that
    /// is known, computed once per page. Two pages with the same fingerprint
    /// hold the same tiles, so it can key anything derived from them across
    /// frames without rehashing.
    pub fn fingerprint(&self) -> &[u8; 32] {
        self.fingerprint.get_or_init(|| {
            let mut hash = lycoris_core::digest::Digest::new();
            hash.update(&self.bytes);
            if !self.beyond.is_empty() {
                hash.update(b"\0beyond\0");
                hash.update(&self.beyond);
            }
            hash.finish()
        })
    }

    pub fn tile_count(&self) -> usize {
        self.tile_count
    }
    /// Tiles [`Self::tile`] answers: the member's own, then those whose read
    /// runs on into memory the console is known to hold after it.
    pub fn readable_tiles(&self) -> usize {
        self.tile_count + self.beyond.len() / TILE_BYTES
    }
    pub fn trailing(&self) -> &[u8] {
        &self.trailing
    }

    /// The 512 bytes `PutText`'s cache blit copies for `index`.
    ///
    /// The blit (USA 0x002B94F0-0x002B9608) reads from `base + (index << 9)`
    /// with no bound against the member's size, so an index past the last
    /// whole tile reads on into whatever memory follows the member's buffer.
    /// That is answered where it is known ([`RESIDENT_SUCCESSORS`]) and is
    /// `None` where it is not, so a caller leaves out just that glyph.
    pub fn tile(&self, index: usize) -> Option<&[u8]> {
        let start = index.checked_mul(TILE_BYTES)?;
        let end = start.checked_add(TILE_BYTES)?;
        self.bytes.get(start..end).or_else(|| {
            let start = start.checked_sub(self.bytes.len())?;
            self.beyond.get(start..start.checked_add(TILE_BYTES)?)
        })
    }
    /// The tile as 1,024 four-bit indices, low nibble first, row-major.
    pub fn indices(&self, index: usize) -> Option<Vec<u8>> {
        let tile = self.tile(index)?;
        let mut out = Vec::new();
        out.try_reserve_exact(TILE_TEXELS).ok()?;
        for &byte in tile {
            out.push(byte & 0x0F);
            out.push(byte >> 4);
        }
        Some(out)
    }
    /// Texels whose index is not 0. Bank 1's index 0 is the transparent entry,
    /// so this is the tile's ink count for the dialogue bank.
    pub fn inked_texels(&self, index: usize) -> Option<usize> {
        let tile = self.tile(index)?;
        Some(
            tile.iter()
                .map(|&byte| usize::from(byte & 0x0F != 0) + usize::from(byte >> 4 != 0))
                .sum(),
        )
    }

    pub fn image(
        &self,
        index: usize,
        clut: &Clut,
        bank: usize,
        scale: AlphaScale,
    ) -> io::Result<RgbaImage> {
        let palette = clut
            .bank(bank)
            .ok_or_else(|| invalid(format!("CLUT bank {bank} is outside the 64-word table")))?;
        let indices = self.indices(index).ok_or_else(|| {
            invalid(format!(
                "tile {index} is outside page {} half {}",
                self.page, self.half
            ))
        })?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(TILE_TEXELS)
            .map_err(io::Error::other)?;
        for texel in indices {
            pixels.push(
                palette
                    .get(usize::from(texel))
                    .copied()
                    .ok_or_else(|| invalid("4-bit texel outside a 16-entry CLUT bank"))?,
            );
        }
        RgbaImage {
            dimensions: [TILE_WIDTH as u32, TILE_HEIGHT as u32],
            pixels,
            alpha: AlphaScale::GsStored,
        }
        .into_scale(scale)
    }
}

// ------------------------------------------------------------- the archive --

/// The font file's `Kods` header and slot table, preserved word for word.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct Container {
    pub magic: String,
    /// The `Kods` control word at `+0x04`, kept verbatim. Its count, shift and
    /// width fields are decoded below; the remaining bits are unknown and are
    /// preserved here rather than dropped.
    pub control_word: u32,
    pub slot_count: usize,
    pub table_shift: u32,
    pub table_width: usize,
    pub has_second_table: bool,
    pub payload_offset: usize,
    pub file_bytes: usize,
    pub slots: Vec<SlotRecord>,
}

/// One `Kods` slot, live or absent, named or not.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct SlotRecord {
    pub slot: usize,
    /// The table word exactly as stored; the all-ones sentinel is "absent".
    pub raw: u32,
    pub offset: Option<usize>,
    pub span_bytes: Option<usize>,
    pub compressed: Option<String>,
    pub blocks: Option<usize>,
    pub decoded_bytes: Option<usize>,

    pub role: String,
    /// Why this slot could not be decoded, when it could not.
    pub error: Option<String>,
}

fn member_role(member: usize, build: GameBuild) -> String {
    if let Some(&((page, half), _)) = TILE_MEMBERS.iter().find(|&&(_, slot)| slot == member) {
        return format!("tiles page {page} half {half}");
    }
    if let Some(&((page, half), _)) = SPACING_MEMBERS.iter().find(|&&(_, slot)| slot == member) {
        return if has_spacing_tables(build) {
            format!("spacing page {page} half {half}")
        } else {
            format!("spacing page {page} half {half} (not attached on this build)")
        };
    }
    if let Some(&(half, _)) = SJIS_MEMBERS.iter().find(|&&(_, slot)| slot == member) {
        return format!("shift-jis code table half {half}");
    }
    "unknown".to_owned()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Font {
    build: GameBuild,
    container: Container,
    pages: BTreeMap<(u8, u8), TilePage>,
    spacing: BTreeMap<(u8, u8), Vec<u8>>,
    sjis: BTreeMap<u8, Vec<u16>>,
    clut: Option<Clut>,
    clut_offset: Option<usize>,

    unknown_members: Vec<usize>,
}

fn read_disc_file(source: &dyn AssetSource, index: DiskIndex, cap: usize) -> io::Result<Vec<u8>> {
    let size = source.size(index)?;
    if size > cap as u64 {
        return Err(invalid(format!(
            "disc file {} is {size} bytes, above the {cap} byte cap",
            index.0
        )));
    }
    source.read_range(index, 0, size)
}

/// One member: the first block of its compressed chain, or the raw span.
fn decode_member(span: &[u8], limits: &Limits) -> io::Result<(Option<String>, usize, Vec<u8>)> {
    match span.get(..3) {
        Some(magic @ (b"SLZ" | b"SLE")) => {
            let blocks = slz::decode_chain(span, limits.max_member_bytes, limits.max_blocks)?;
            let count = blocks.len();
            let first = blocks
                .into_iter()
                .next()
                .ok_or_else(|| invalid("compressed font member decoded to no blocks"))?;
            Ok((
                Some(String::from_utf8_lossy(magic).into_owned()),
                count,
                first,
            ))
        }
        _ => {
            if span.len() > limits.max_member_bytes {
                return Err(invalid("uncompressed font member exceeds its byte cap"));
            }
            let mut out = Vec::new();
            out.try_reserve_exact(span.len())
                .map_err(io::Error::other)?;
            out.extend_from_slice(span);
            Ok((None, 1, out))
        }
    }
}

impl Font {
    /// Parse the font archive. The build selects which members are attached and
    /// which advance model applies; it is never inferred from the bytes.
    pub fn parse(file: &[u8], build: GameBuild, limits: &Limits) -> io::Result<Self> {
        if file.len() > limits.max_file_bytes {
            return Err(invalid("font file exceeds its byte cap"));
        }
        let archive = Kods::parse(file, 0)?;
        let control_word = Reader::new(file).u32(4).map_err(read_error)?;
        let slices = archive.internal_slices()?;
        let spacing_members: &[((u8, u8), usize)] = if has_spacing_tables(build) {
            &SPACING_MEMBERS
        } else {
            &[]
        };

        let mut pages = BTreeMap::new();
        let mut spacing = BTreeMap::new();
        let mut sjis = BTreeMap::new();
        let mut unknown_members = Vec::new();
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(archive.count)
            .map_err(io::Error::other)?;

        for slot in 0..archive.count {
            let raw = archive.raw(slot, false)?;
            let slice = slices.iter().find(|slice| slice.slot == slot);
            let role = member_role(slot, build);
            let Some(slice) = slice else {
                slots.push(SlotRecord {
                    slot,
                    raw,
                    offset: None,
                    span_bytes: None,
                    compressed: None,
                    blocks: None,
                    decoded_bytes: None,
                    role,
                    error: None,
                });
                continue;
            };
            let span = file
                .get(slice.offset..slice.offset.saturating_add(slice.bytes))
                .unwrap_or_default();
            let mut record = SlotRecord {
                slot,
                raw,
                offset: Some(slice.offset),
                span_bytes: Some(span.len()),
                compressed: None,
                blocks: None,
                decoded_bytes: None,
                role,
                error: None,
            };
            match decode_member(span, limits) {
                Ok((magic, blocks, block)) => {
                    record.compressed = magic;
                    record.blocks = Some(blocks);
                    record.decoded_bytes = Some(block.len());
                    if let Some(&((page, half), _)) =
                        TILE_MEMBERS.iter().find(|&&(_, member)| member == slot)
                    {
                        pages.insert(
                            (page, half),
                            TilePage::new(
                                page,
                                half,
                                TileOrigin::FontMember(slot),
                                &block,
                                limits,
                            )?,
                        );
                    } else if let Some(&((page, half), _)) =
                        spacing_members.iter().find(|&&(_, member)| member == slot)
                    {
                        spacing.insert((page, half), block);
                    } else if let Some(&(half, _)) =
                        SJIS_MEMBERS.iter().find(|&&(_, member)| member == slot)
                    {
                        let mut table = Vec::new();
                        table
                            .try_reserve_exact(block.len() / 2)
                            .map_err(io::Error::other)?;
                        for &pair in block.as_chunks::<2>().0 {
                            table.push(u16::from_le_bytes(pair));
                        }
                        sjis.insert(half, table);
                    } else {
                        unknown_members.push(slot);
                    }
                }
                Err(error) => record.error = Some(error.to_string()),
            }
            slots.push(record);
        }

        // The heap order the USA AttachFont leaves behind; another build's
        // allocations are not established, so nothing past its members is.
        if build == GameBuild::Usa {
            for (first, next) in RESIDENT_SUCCESSORS {
                let Some(next) = pages.get(&next).map(TilePage::resident_bytes).transpose()? else {
                    continue;
                };
                if let Some(page) = pages.get_mut(&first) {
                    page.read_on_into(&next)?;
                }
            }
        }

        Ok(Self {
            build,
            container: Container {
                magic: "Kods".to_owned(),
                control_word,
                slot_count: archive.count,
                table_shift: archive.shift,
                table_width: archive.width,
                has_second_table: archive.has_second_table,
                payload_offset: archive.payload_offset,
                file_bytes: file.len(),
                slots,
            },
            pages,
            spacing,
            sjis,
            clut: None,
            clut_offset: None,
            unknown_members,
        })
    }

    pub fn load(source: &dyn AssetSource, build: GameBuild, limits: &Limits) -> io::Result<Self> {
        let file = read_disc_file(source, FONT_FILE, limits.max_file_bytes)?;
        let mut font = Self::parse(&file, build, limits)?;
        let (clut, offset) = Clut::builtin(build)?;
        font.clut = Some(clut);
        font.clut_offset = Some(offset);
        Ok(font)
    }

    pub fn with_clut(mut self, clut: Clut, offset: Option<usize>) -> Self {
        self.clut = Some(clut);
        self.clut_offset = offset;
        self
    }

    pub fn build(&self) -> GameBuild {
        self.build
    }
    pub fn container(&self) -> &Container {
        &self.container
    }
    pub fn clut(&self) -> Option<&Clut> {
        self.clut.as_ref()
    }
    pub fn clut_file_offset(&self) -> Option<usize> {
        self.clut_offset
    }
    pub fn unknown_members(&self) -> &[usize] {
        &self.unknown_members
    }
    pub fn page(&self, page: u8, half: u8) -> Option<&TilePage> {
        self.pages.get(&(page, half))
    }
    pub fn pages(&self) -> impl Iterator<Item = (&(u8, u8), &TilePage)> {
        self.pages.iter()
    }
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
    pub fn spacing(&self, page: u8, half: u8) -> Option<&[u8]> {
        self.spacing.get(&(page, half)).map(Vec::as_slice)
    }
    pub fn sjis_table(&self, half: u8) -> Option<&[u16]> {
        self.sjis.get(&half).map(Vec::as_slice)
    }

    /// Whether every glyph is `(width << 5) >> 12` wide on this build.
    pub fn fixed_pitch(&self) -> bool {
        !has_spacing_tables(self.build)
    }

    pub fn spacing_byte(&self, page: u8, half: u8, index: usize) -> Option<u8> {
        if self.fixed_pitch() {
            return None;
        }
        self.spacing.get(&(page, half))?.get(index).copied()
    }

    pub fn advance(&self, dimension_width: u16, page: u8, half: u8, index: usize) -> u32 {
        match self.spacing_byte(page, half, index) {
            Some(byte) => (u32::from(dimension_width) * u32::from(byte)) >> 12,
            None => default_advance(dimension_width),
        }
    }

    /// The glyph's stored Shift-JIS code from the font file's own tables.
    ///
    /// The value is the entry exactly as member 10 or 11 stores it: the
    /// little-endian u16 of the pair, so the pair `83 57` reads back as
    /// `0x5783`. [`shift_jis_pair`] returns the two bytes in string order.
    ///
    /// `None` has two different meanings and neither is a gap to fill: a
    /// source-2 or source-3 glyph is a picture with no character code anywhere
    /// on the disc, and a table this font did not load cannot answer. The native
    /// tables describe both reviewed English and Japanese font tiles. English
    /// letters use fullwidth Shift-JIS codes; callers producing ordinary text
    /// may normalize those width variants. Picture-glyph labels are separate
    /// display conventions because those tiles have no native character code.
    pub fn shift_jis_code(&self, word: u16) -> Option<u16> {
        let source = glyph_source(word);
        if source >= 2 {
            return None;
        }
        let index = glyph_font_index(word)?;
        self.sjis.get(&source)?.get(index).copied()
    }

    pub fn glyph_for_shift_jis(&self, code: u16) -> Option<u16> {
        for (&half, table) in &self.sjis {
            let Some(index) = table.iter().position(|&entry| entry == code) else {
                continue;
            };
            let low = u16::try_from(index % GLYPHS_PER_FONT_PAGE).ok()? + RECORD_LOW_BYTE_MAX;
            let high = u16::try_from(index / GLYPHS_PER_FONT_PAGE).ok()?;
            if high > 0x3F || low > 0xFF {
                return None;
            }
            return Some((u16::from(half) << 14) | (high << 8) | low);
        }
        None
    }

    pub fn install_local_tiles(&mut self, block: &[u8], limits: &Limits) -> io::Result<usize> {
        let page = TilePage::new(0, 0, TileOrigin::MessageLocalBlock, block, limits)?;
        let count = page.tile_count();
        self.pages.insert((0, 0), page);
        Ok(count)
    }

    pub fn remove_local_tiles(&mut self) -> Option<TilePage> {
        match self.pages.get(&(0, 0)) {
            Some(page) if page.origin == TileOrigin::MessageLocalBlock => {
                self.pages.remove(&(0, 0))
            }
            _ => None,
        }
    }

    pub fn resolve(&self, word: u16, font_page: u8) -> Option<GlyphSlot> {
        glyph_page_slot(word, font_page)
    }

    /// The glyph's slot and its 512 packed bytes, when the page holds it.
    pub fn glyph_tile(&self, word: u16, font_page: u8) -> Option<(GlyphSlot, &[u8])> {
        let slot = glyph_page_slot(word, font_page)?;
        let page = self.pages.get(&(slot.page, slot.half))?;
        Some((slot, page.tile(slot.index)?))
    }

    pub fn glyph_image(
        &self,
        word: u16,
        font_page: u8,
        bank: usize,
        scale: AlphaScale,
    ) -> io::Result<RgbaImage> {
        let clut = self
            .clut
            .as_ref()
            .ok_or_else(|| invalid("this font has no CLUT attached; colour is never assumed"))?;
        let slot = glyph_page_slot(word, font_page)
            .ok_or_else(|| invalid(format!("word {word:#06x} is a control record, not a glyph")))?;
        let page = self.pages.get(&(slot.page, slot.half)).ok_or_else(|| {
            invalid(format!(
                "font page {} half {} is not attached",
                slot.page, slot.half
            ))
        })?;
        page.image(slot.index, clut, bank, scale)
    }

    /// A machine-readable description of everything this reader recovered.
    pub fn summary(&self) -> Summary {
        let pages = self
            .pages
            .iter()
            .map(|(&(page, half), tiles)| {
                let spacing = self.spacing.get(&(page, half));
                let mut inked = Vec::new();
                let mut blank = 0usize;
                for index in 0..tiles.tile_count() {
                    let count = tiles.inked_texels(index).unwrap_or(0);
                    if count == 0 {
                        blank += 1;
                    }
                    inked.push(count);
                }
                PageSummary {
                    page,
                    half,
                    origin: tiles.origin,
                    tiles: tiles.tile_count(),
                    trailing_bytes: tiles.trailing().len(),
                    spacing_entries: spacing.map(Vec::len),
                    spacing_matches_tiles: spacing.map(|table| table.len() == tiles.tile_count()),
                    sjis_entries: (page == DIALOGUE_FONT_PAGE)
                        .then(|| self.sjis.get(&half).map(Vec::len))
                        .flatten(),
                    blank_tiles: blank,
                    min_inked_texels: inked.iter().copied().min(),
                    max_inked_texels: inked.iter().copied().max(),
                }
            })
            .collect();
        Summary {
            build: self.build,
            fixed_pitch: self.fixed_pitch(),
            dialogue_font_page: DIALOGUE_FONT_PAGE,
            dialogue_dimensions: dialogue_dimensions(self.build),
            glyph_box: dialogue_dimensions(self.build).map(glyph_box),
            default_advance: dialogue_dimensions(self.build)
                .map(|dimensions| default_advance(dimensions[0])),
            container: self.container.clone(),
            unknown_members: self.unknown_members.clone(),
            pages,
            clut: self.clut.as_ref().map(|clut| ClutSummary {
                disc_file: CLUT_FILE.0,
                offset: self.clut_offset,
                entries: CLUT_ENTRIES,
                signature_matches_engine_table: clut.is_engine_text_clut(),
                dialogue_bank: DIALOGUE_BANK,
                alpha_scale: "gs_stored: 0x80 is opaque, above it over-bright",
                stored_words: clut
                    .raw_words()
                    .iter()
                    .map(|word| format!("{word:#010x}"))
                    .collect(),
                banks: (0..CLUT_BANKS)
                    .map(|bank| {
                        clut.bank(bank)
                            .unwrap_or_default()
                            .iter()
                            .map(|&[r, g, b, a]| format!("{r:02x}{g:02x}{b:02x}{a:02x}"))
                            .collect()
                    })
                    .collect(),
            }),
            ui_page0_offset: ui_page0_offset(self.build),
        }
    }
}

// ----------------------------------------------------------------- summary --

#[derive(Debug, Clone, Serialize)]
pub struct PageSummary {
    pub page: u8,
    pub half: u8,
    pub origin: TileOrigin,
    pub tiles: usize,
    pub trailing_bytes: usize,
    pub spacing_entries: Option<usize>,
    pub spacing_matches_tiles: Option<bool>,
    pub sjis_entries: Option<usize>,
    pub blank_tiles: usize,
    pub min_inked_texels: Option<usize>,
    pub max_inked_texels: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClutSummary {
    pub disc_file: u32,
    pub offset: Option<usize>,
    pub entries: usize,
    pub signature_matches_engine_table: bool,
    pub dialogue_bank: usize,
    pub alpha_scale: &'static str,
    pub stored_words: Vec<String>,
    pub banks: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub build: GameBuild,
    pub fixed_pitch: bool,
    pub dialogue_font_page: u8,
    pub dialogue_dimensions: Option<[u16; 2]>,
    pub glyph_box: Option<[u32; 2]>,
    pub default_advance: Option<u32>,
    pub container: Container,
    pub unknown_members: Vec<usize>,
    pub pages: Vec<PageSummary>,
    pub clut: Option<ClutSummary>,
    pub ui_page0_offset: Option<usize>,
}
