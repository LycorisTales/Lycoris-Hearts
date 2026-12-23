use lycoris_core::DiskIndex;
use lycoris_engine::message::item_window as law;
use lycoris_formats::{kods::Kods, paf, slz, source::AssetSource};
use std::{collections::HashMap, io, ops::Range, sync::Mutex};

pub const ICON_TEXTURE_INDEX: u32 = 0;

pub const ICON_TEXTURE_MEMBER: usize = 36;

pub const ICON_TEXTURE_SLOT: u16 = 15;

pub const ITEM_PARAMETER_KIND: u32 = 5;

pub const MESSAGE_INDEX_SLOT: usize = 1;

pub const MESSAGE_DISC_FILE: u32 = 204;

pub const OTHER_DATA_INDEX_SLOT: usize = 25;

pub const PARTY_OTHER_DATA: usize = 7;

pub const SKILL_MESSAGE_MEMBER: usize = 2;

pub const SKILL_MESSAGE_COUNT: usize = 39;

pub const FACE_ICON_DISC_FILE: u32 = 205;

pub const FACE_ICON_TILE: u16 = 64;

const MAX_TABLE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 4 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemIcon {
    /// The tile: the item record's u16 at 0x04.
    pub tile: u16,
    /// The item's own kind nibble, `record[0x14] >> 4`.
    pub kind: u8,
    /// The icon group the kind's arm derives.
    pub group: u8,

    pub palette: u8,
    /// The source UV: the sprite record's u16s at 0x18/0x1A.
    pub source_uv: [u16; 2],
    /// The size: the sprite record's u16s at 0x20/0x22, always 32x32.
    pub size: [u16; 2],
}

impl ItemIcon {
    /// An icon by tile and icon group alone, for a card that names no item
    /// (mod feature `kh2-combo`).
    #[must_use]
    pub fn of_tile(tile: u16, group: u8) -> Self {
        Self {
            tile,
            kind: 0,
            group,
            palette: law::icon_palette(group),
            source_uv: law::icon_source_uv(tile),
            size: [law::ICON_TILE, law::ICON_TILE],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ItemIcons {
    table: Vec<u8>,
}

impl ItemIcons {
    /// Read chara-parameter kind 5 (disc file 23) through the source.
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let disk = DiskIndex(18 + ITEM_PARAMETER_KIND);
        Ok(Self {
            table: read_block(source, disk, 0, None)?,
        })
    }

    /// The same over a table the caller already holds.
    #[must_use]
    pub fn from_table(table: Vec<u8>) -> Self {
        Self { table }
    }

    /// Records the table holds.
    #[must_use]
    pub fn records(&self) -> usize {
        self.table.len() / law::ITEM_RECORD_STRIDE
    }

    /// The item's own 28-byte record.
    #[must_use]
    pub fn record(&self, item: u16) -> Option<&[u8]> {
        let start = usize::from(item).checked_mul(law::ITEM_RECORD_STRIDE)?;
        let end = start.checked_add(law::ITEM_RECORD_STRIDE)?;
        self.table.get(start..end)
    }

    #[must_use]
    pub fn icon(&self, item: u16) -> Option<ItemIcon> {
        let record = self.record(item)?;
        let tile = u16::from_le_bytes([
            *record.get(law::ITEM_ICON_OFFSET)?,
            *record.get(law::ITEM_ICON_OFFSET + 1)?,
        ]);
        let group = law::icon_group(record);
        Some(ItemIcon {
            tile,
            kind: record.get(law::ITEM_KIND_OFFSET).copied().unwrap_or(0) >> 4,
            group,
            palette: law::icon_palette(group),
            source_uv: law::icon_source_uv(tile),
            size: [law::ICON_TILE, law::ICON_TILE],
        })
    }
}

#[derive(Debug, Clone)]
pub struct ItemNameWords {
    table: Vec<u8>,
    layout: crate::item_names::NameLayout,
}

impl ItemNameWords {
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        let disk = crate::item_names::parameter_disk(crate::item_names::ITEM_NAME_KIND)
            .ok_or_else(|| invalid("item name kind 6 is out of range"))?;
        Ok(Self {
            table: read_block(source, disk, 0, None)?,
            layout: crate::item_names::item_layout(build),
        })
    }

    #[must_use]
    pub fn words(&self, item: u16) -> Vec<u16> {
        let start = usize::from(item).saturating_mul(self.layout.stride) + self.layout.offset;
        let mut out = Vec::new();
        for index in 0..self.layout.words {
            let at = start + index * 2;
            let (Some(low), Some(high)) = (self.table.get(at), self.table.get(at + 1)) else {
                break;
            };
            let word = u16::from_le_bytes([*low, *high]);
            if word == 0 {
                break;
            }
            out.push(word);
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct CharaNameWords {
    table: Vec<u8>,
    layout: crate::item_names::NameLayout,
}

impl CharaNameWords {
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        let disk = crate::item_names::parameter_disk(crate::item_names::ROSTER_KIND)
            .ok_or_else(|| invalid("roster kind 0 is out of range"))?;
        Ok(Self {
            table: read_block(source, disk, 0, None)?,
            layout: crate::item_names::roster_layout(build),
        })
    }

    /// How many records the table holds.
    #[must_use]
    pub fn records(&self) -> usize {
        self.table.len() / self.layout.stride
    }

    #[must_use]
    pub fn words(&self, character: u16) -> Vec<u16> {
        if character == 0 {
            return Vec::new();
        }
        let start = usize::from(character).saturating_mul(self.layout.stride) + self.layout.offset;
        let mut out = Vec::new();
        for index in 0..self.layout.words {
            let at = start + index * 2;
            let (Some(low), Some(high)) = (self.table.get(at), self.table.get(at + 1)) else {
                break;
            };
            let word = u16::from_le_bytes([*low, *high]);
            if word == 0 {
                break;
            }
            out.push(word);
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct SkillMessages {
    messages: ItemDescriptions,
}

impl SkillMessages {
    /// Retain the party skill packets together with their message-local glyphs.
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        let messages =
            ItemDescriptions::load_member(source, build, PARTY_OTHER_DATA, SKILL_MESSAGE_MEMBER)?;
        for packet in 0..SKILL_MESSAGE_COUNT {
            if messages.packet(packet as u16).is_none() {
                return Err(invalid(format!(
                    "party skill-message RMF has no packet {packet}"
                )));
            }
        }
        Ok(Self { messages })
    }

    pub fn packet(&self, skill: u8) -> Option<&[u8]> {
        self.messages.packet(u16::from(skill.checked_sub(1)?))
    }

    pub fn records(&self) -> usize {
        self.messages.packet_count()
    }

    pub fn local_tiles_arc(&self) -> Option<std::sync::Arc<lycoris_formats::font::TilePage>> {
        self.messages.local_tiles_arc()
    }
}

#[derive(Debug)]
pub struct FaceIcons {
    archive: Vec<u8>,
    members: HashMap<u32, Range<usize>>,
    decoded: Mutex<HashMap<u32, paf::TexturePageImage>>,
}

impl FaceIcons {
    pub(crate) fn content_digest(&self) -> [u8; 32] {
        let mut hash = lycoris_core::digest::Digest::new();
        hash.update(&self.archive);
        hash.finish()
    }

    /// Load and index face-icon disc file 205.
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let disk = DiskIndex(FACE_ICON_DISC_FILE);
        let size = source.size(disk)?;
        if size == 0 || size > MAX_TABLE_BYTES {
            return Err(invalid(format!(
                "face-icon disc file {FACE_ICON_DISC_FILE} has invalid size {size}"
            )));
        }
        let archive = source.read_range(disk, 0, size)?;
        let table = Kods::parse(&archive, 0)?;
        if !table.has_second_table {
            return Err(invalid("face-icon disc file 205 has no Kods alias table"));
        }
        let mut members = HashMap::new();
        members.try_reserve(table.count).map_err(io::Error::other)?;
        for slice in table.internal_slices()? {
            let alias = table.raw(slice.slot, true)?;

            if alias == 0 {
                continue;
            }
            let end = slice
                .offset
                .checked_add(slice.bytes)
                .ok_or_else(|| invalid("face-icon member range overflow"))?;
            if end > archive.len() {
                return Err(invalid(format!(
                    "face-icon alias {alias} range {}..{end} exceeds {} bytes",
                    slice.offset,
                    archive.len()
                )));
            }
            // An alias lookup returns the first matching table row.
            members.entry(alias).or_insert(slice.offset..end);
        }
        Ok(Self {
            archive,
            members,
            decoded: Mutex::new(HashMap::new()),
        })
    }

    pub fn icon(&self, character: u16, selector: u8) -> io::Result<Option<paf::TexturePageImage>> {
        if character == 0 {
            return Ok(None);
        }
        let requested = face_icon_alias(character, selector);
        let base = u32::from(character);
        let resolved = if self.members.contains_key(&requested) {
            requested
        } else if requested != base && self.members.contains_key(&base) {
            base
        } else {
            return Ok(None);
        };
        if let Some(page) = self
            .decoded
            .lock()
            .map_err(|_| invalid("face-icon cache lock is poisoned"))?
            .get(&resolved)
        {
            return Ok(Some(page.clone()));
        }
        let range = self
            .members
            .get(&resolved)
            .cloned()
            .ok_or_else(|| invalid("resolved face-icon alias lost its member"))?;
        if range.is_empty() {
            return Err(invalid(format!(
                "face-icon alias {resolved} has an empty member"
            )));
        }
        let raw = self
            .archive
            .get(range.clone())
            .ok_or_else(|| invalid(format!("face-icon alias {resolved} is outside its archive")))?;
        let offset = u64::try_from(range.start)
            .map_err(|_| invalid("face-icon member offset does not fit u64"))?;
        let bytes = decode_one(raw, FACE_ICON_DISC_FILE, offset)?;
        let page = paf::TexturePageImage::new(bytes, 0, MAX_DECODED_BYTES)?;
        self.decoded
            .lock()
            .map_err(|_| invalid("face-icon cache lock is poisoned"))?
            .insert(resolved, page.clone());
        Ok(Some(page))
    }

    /// Aliases present in the archive. Useful for diagnostics without
    /// decoding every portrait.
    #[must_use]
    pub fn records(&self) -> usize {
        self.members.len()
    }
}

#[must_use]
pub fn face_icon_alias(character: u16, selector: u8) -> u32 {
    let costume = u32::from(selector).wrapping_sub(1) & !1;
    u32::from(character).wrapping_add(costume.wrapping_mul(1_000))
}

/// One-shot convenience wrapper. Session renderers should retain
/// [`FaceIcons`] so disc file 205 and decoded portraits stay cached.
pub fn read_face_icon(
    source: &dyn AssetSource,
    character: u16,
    selector: u8,
) -> io::Result<Option<paf::TexturePageImage>> {
    FaceIcons::load(source)?.icon(character, selector)
}

pub fn read_texture_page(
    source: &dyn AssetSource,
    index: u32,
    member: usize,
) -> io::Result<paf::TexturePageImage> {
    let slot = paf::texture_index_slot(index)
        .ok_or_else(|| invalid(format!("2-D texture index {index} is outside the table")))?;
    let disk = paf::texture_disc_file(index)
        .ok_or_else(|| invalid(format!("2-D texture index {index} has no disc file")))?;
    let bytes = read_indexed_span(source, slot, disk, member)?;
    paf::TexturePageImage::new(bytes, 0, MAX_DECODED_BYTES)
}

pub const CAMP_FRAME_TEXTURE_MEMBER: usize = 31;

pub const CAMP_FRAME_TEXTURE_SLOT: u16 = 14;

/// Read the icon page: disc file 189, `Kods` member
/// [`ICON_TEXTURE_MEMBER`], SLZ-decoded to its `FIS`.
pub fn read_icon_page(source: &dyn AssetSource) -> io::Result<paf::TexturePageImage> {
    let slot = paf::texture_index_slot(ICON_TEXTURE_INDEX)
        .ok_or_else(|| invalid("2-D texture index 0 is outside the texture file table"))?;
    let disk = paf::texture_disc_file(ICON_TEXTURE_INDEX)
        .ok_or_else(|| invalid("2-D texture index 0 has no disc file"))?;
    let bytes = read_indexed_span(source, slot, disk, ICON_TEXTURE_MEMBER)?;
    paf::TexturePageImage::new(bytes, 0, MAX_DECODED_BYTES)
}

/// Read one camp message file: disc file 5 `Kods` slot
/// [`MESSAGE_INDEX_SLOT`], member `number`, out of disc file
/// [`MESSAGE_DISC_FILE`].
pub fn read_message_data(source: &dyn AssetSource, number: u16) -> io::Result<Vec<u8>> {
    read_indexed_span(
        source,
        MESSAGE_INDEX_SLOT,
        DiskIndex(MESSAGE_DISC_FILE),
        usize::from(number),
    )
}

/// Disc 5's bounded index and disc 204's size, captured between Runs.
#[derive(Clone)]
pub struct MessageIndexMetadata {
    index: std::sync::Arc<[u8]>,
    region_size: u64,
}

impl MessageIndexMetadata {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let index_size = source.size(DiskIndex(5))?;
        if index_size == 0 || index_size > MAX_TABLE_BYTES {
            return Err(invalid(format!(
                "datacenter index disc file 5 has invalid size {index_size}"
            )));
        }
        Ok(Self {
            index: std::sync::Arc::from(source.read_range(DiskIndex(5), 0, index_size)?),
            region_size: source.size(DiskIndex(MESSAGE_DISC_FILE))?,
        })
    }

    pub fn span(
        &self,
        number: u16,
    ) -> io::Result<Option<lycoris_engine::world::talk_resources::SourceSpan>> {
        let top = Kods::parse(&self.index, 0)?;
        let Some(table_at) = top.internal_address(MESSAGE_INDEX_SLOT)? else {
            return Ok(None);
        };
        let table = Kods::parse(&self.index, table_at)?;
        let Some(span) = table.external_span(usize::from(number), self.region_size)? else {
            return Ok(None);
        };
        if span.is_empty() {
            return Ok(None);
        }
        let length = u32::try_from(span.end - span.start)
            .map_err(|_| invalid("message file span length exceeds u32"))?;
        let sector = u32::try_from(span.start >> 11)
            .map_err(|_| invalid("message file sector exceeds u32"))?;
        Ok(Some(lycoris_engine::world::talk_resources::SourceSpan {
            disk: MESSAGE_DISC_FILE,
            length,
            sector,
        }))
    }
}

/// Metadata-only source-file identity for callers outside SourceAssets.
/// Session Commands use the cached `MessageIndexMetadata::span` instead.
pub fn message_data_span(
    source: &dyn AssetSource,
    number: u16,
) -> io::Result<Option<lycoris_engine::world::talk_resources::SourceSpan>> {
    MessageIndexMetadata::load(source)?.span(number)
}

/// Walk disc file 5's top `Kods`, take the table at `index_slot`, and decode
/// external span `member` of `region`.
fn read_indexed_span(
    source: &dyn AssetSource,
    index_slot: usize,
    region: DiskIndex,
    member: usize,
) -> io::Result<Vec<u8>> {
    let index_size = source.size(DiskIndex(5))?;
    if index_size == 0 || index_size > MAX_TABLE_BYTES {
        return Err(invalid(format!(
            "datacenter index disc file 5 has invalid size {index_size}"
        )));
    }
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let top = Kods::parse(&index, 0)?;
    let table = top
        .internal_address(index_slot)?
        .ok_or_else(|| invalid(format!("datacenter table slot {index_slot} is empty")))?;
    let table = Kods::parse(&index, table)?;
    let region_bytes = source.size(region)?;
    let span = table
        .external_span(member, region_bytes)?
        .ok_or_else(|| invalid(format!("disc file {} has no member {member}", region.0)))?;
    if span.is_empty() {
        return Err(invalid(format!(
            "disc file {} member {member} is an empty span",
            region.0
        )));
    }
    let length = span.end - span.start;
    read_block(source, region, span.start, Some(length))
}

fn read_block(
    source: &dyn AssetSource,
    disk: DiskIndex,
    offset: u64,
    length: Option<u64>,
) -> io::Result<Vec<u8>> {
    let length = match length {
        Some(length) => length,
        None => source.size(disk)?,
    };
    if length == 0 || length > MAX_TABLE_BYTES {
        return Err(invalid(format!(
            "disc file {} span at {offset} has invalid length {length}",
            disk.0
        )));
    }
    let raw = source.read_range(disk, offset, length)?;
    decode_one(&raw, disk.0, offset)
}

fn decode_one(raw: &[u8], disk: u32, offset: u64) -> io::Result<Vec<u8>> {
    if !raw.starts_with(b"SLZ") && !raw.starts_with(b"SLE") {
        return Ok(raw.to_vec());
    }
    let mut blocks = slz::decode_chain(raw, MAX_DECODED_BYTES, 1)?;
    if blocks.len() != 1 {
        return Err(invalid(format!(
            "disc file {disk} span at {offset} is not one SLZ block"
        )));
    }
    Ok(blocks.remove(0))
}

#[cfg(test)]
#[path = "../tests/unit/item_window/tests.rs"]
mod tests;

pub fn read_hero_skill_requirements(source: &dyn AssetSource) -> io::Result<[[u16; 11]; 4]> {
    let container = read_indexed_span(source, OTHER_DATA_INDEX_SLOT, DiskIndex(206), 1)?;
    let table = Kods::parse(&container, 0)?;
    let offset = table
        .internal_address(2)?
        .ok_or_else(|| invalid("camp OtherData 1 has no hero skill member"))?;
    let bytes = container
        .get(offset..offset + 8 + 4 * 22)
        .ok_or_else(|| invalid("camp hero skill member is truncated"))?;
    if &bytes[..4] != b"0DTH" {
        return Err(invalid("camp hero skill member lacks its 0DTH header"));
    }
    Ok(std::array::from_fn(|class| {
        std::array::from_fn(|id| {
            let at = 8 + 22 * class + 2 * id;
            u16::from_le_bytes([bytes[at], bytes[at + 1]])
        })
    }))
}

#[derive(Debug, Clone)]
pub struct ItemDescriptions {
    packets: Vec<Vec<u8>>,
    local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
}
impl ItemDescriptions {
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        Self::load_member(source, build, 3, 3)
    }

    pub fn load_member(
        source: &dyn AssetSource,
        build: lycoris_core::GameBuild,
        other_data: usize,
        member: usize,
    ) -> io::Result<Self> {
        let container =
            read_indexed_span(source, OTHER_DATA_INDEX_SLOT, DiskIndex(206), other_data)?;
        let table = Kods::parse(&container, 0)?;
        let span = table
            .internal_slices()?
            .into_iter()
            .find(|span| span.slot == member)
            .ok_or_else(|| invalid("item OtherData has no description RMF"))?;
        let end = span
            .offset
            .checked_add(span.bytes)
            .ok_or_else(|| invalid("message member range overflow"))?;
        let bytes = container
            .get(span.offset..end)
            .ok_or_else(|| invalid("message member exceeds container"))?;
        Self::from_rmf(bytes, build)
    }

    /// Keep each message collection with the glyph artwork its packets reference.
    pub fn from_rmf(bytes: &[u8], build: lycoris_core::GameBuild) -> io::Result<Self> {
        use lycoris_formats::rmf::{GlyphTable, Limits, Options, PacketEnd, Rmf, TableBase};
        let layouts = if build == lycoris_core::GameBuild::Japan {
            [TableBase::Japanese, TableBase::English]
        } else {
            [TableBase::English, TableBase::Japanese]
        };
        for table_base in layouts {
            if let Ok(rmf) = Rmf::parse(
                bytes,
                Options {
                    table_base,
                    packet_end: PacketEnd::LocalGlyphBlock,
                },
                Limits::default(),
                &GlyphTable::empty(),
            ) && rmf.diagnostics.is_empty()
                && rmf
                    .packets
                    .iter()
                    .all(|p| p.offset.is_none() || p.body.is_some())
            {
                let local_tiles = if rmf.header.unknown_08 != 0 {
                    usize::try_from(rmf.header.unknown_0c)
                        .ok()
                        .and_then(|offset| bytes.get(offset..))
                        .filter(|block| !block.is_empty() && block.get(..3) != Some(b"SLZ"))
                        .map(|block| {
                            lycoris_formats::font::TilePage::new(
                                0,
                                0,
                                lycoris_formats::font::TileOrigin::MessageLocalBlock,
                                block,
                                &lycoris_formats::font::Limits::default(),
                            )
                        })
                        .transpose()?
                } else {
                    None
                };
                return Ok(Self {
                    packets: rmf.packets.iter().map(|p| p.raw.to_vec()).collect(),
                    local_tiles: local_tiles.map(std::sync::Arc::new),
                });
            }
        }
        Err(invalid("item description RMF has no valid packet table"))
    }
    pub fn packet_count(&self) -> usize {
        self.packets.len()
    }
    pub fn packet(&self, item: u16) -> Option<&[u8]> {
        self.packets
            .get(usize::from(item))
            .map(Vec::as_slice)
            .filter(|p| !p.is_empty())
    }
    pub fn local_tiles_arc(&self) -> Option<std::sync::Arc<lycoris_formats::font::TilePage>> {
        self.local_tiles.clone()
    }
    pub fn local_tiles(&self) -> Option<&lycoris_formats::font::TilePage> {
        self.local_tiles.as_deref()
    }
}
