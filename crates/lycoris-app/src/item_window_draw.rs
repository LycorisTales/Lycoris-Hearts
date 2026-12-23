use crate::live_message::{
    MAX_OVERLAY_ASSET_BYTES, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS, PAGE_FIRST_KEY,
    build_atlases, page_slots,
};
use lycoris_core::GameBuild;
use lycoris_engine::message::camp_windows as law;
use lycoris_engine::message::item_select_window as item_select;
use lycoris_engine::message::item_window as item_law;
use lycoris_engine::message::layout::{LaidPage, PageStyle, layout_page};
use lycoris_engine::message::window_camp::{CAMP_PAF_ID, CAMP_PAF_SLOT};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    paf_draw, sprites, text_layout,
};
use lycoris_session_assets::item_window::{
    CAMP_FRAME_TEXTURE_MEMBER, CAMP_FRAME_TEXTURE_SLOT, CharaNameWords, ICON_TEXTURE_MEMBER,
    ItemIcons, ItemNameWords, read_icon_page, read_message_data, read_texture_page,
};
use std::io;

use lycoris_engine::message::text_pool::CampMsgText;
use lycoris_engine::message::window_manager::field_text::{FieldTextSnapshot, FieldWindowKey};

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// The sequence band a camp card's quads take, clear of the message box's
/// window-frame band.
pub const CARD_FIRST_SEQUENCE: u32 = 8192;

pub const CARD_PLATE_PRIORITY: u16 = 45;
/// The icon, the digits and the text runs.
pub const CARD_CONTENT_PRIORITY: u16 = 43;

pub const CAMP_SEQUENCE_PAGE_BASE: u16 = 0;

/// 2-D texture index 0 — every sheet these classes load is disc file
/// `189 + 0`.
pub const CAMP_TEXTURE_INDEX: u32 = 0;

/// The fallback 2-D slot for a page byte that resolves to nothing this session
/// holds: disc file 190, the page `PlatePage` and `WindowFramePage` read.
pub const FALLBACK_TEXTURE_SLOT: u32 = 1;

/// Packet ids tried in the camp message file (data 4): every one it holds is
/// loaded, so every window finds its line, including the gift and shop
/// warnings (42, 43) and the event item caution (69).
const CAMP_PACKET_IDS: std::ops::Range<u16> = 0..256;

/// Everything every camp card needs from the disc, read once per session.
pub struct CampCardPage {
    members: Vec<(u16, paf::Paf)>,
    aliases: Vec<i16>,
    pub(crate) texture_cache: crate::camp_menu_draw::CampTextureCache,

    pub camp_page: paf::TexturePageImage,
    /// 2-D texture slot [`FALLBACK_TEXTURE_SLOT`], disc file 190.
    pub plate_page: paf::TexturePageImage,
    /// Disc file 189 `Kods` member 36, the item icon sheet.
    pub icon_page: paf::TexturePageImage,
    pub lottery_page: paf::TexturePageImage,
    pub training_page: paf::TexturePageImage,

    pub icons: ItemIcons,
    pub item_descriptions: lycoris_session_assets::item_window::ItemDescriptions,
    pub face_icons: lycoris_session_assets::item_window::FaceIcons,
    pub skill_names: lycoris_session_assets::item_window::SkillMessages,

    pub item_names: ItemNameWords,

    pub chara_names: CharaNameWords,

    packets: Vec<(u16, lycoris_engine::message::MessageAsset)>,
    mission_packets: Vec<(u16, lycoris_engine::message::MessageAsset)>,
    pub summary: String,
}

impl CampCardPage {
    /// Read every camp card's PAF members and the five disc sources they draw
    /// from.
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, u32::from(CAMP_PAF_ID), MAX_PAGE_BYTES)?
            .ok_or_else(|| other(format!("PAF archive {CAMP_PAF_ID} is absent")))?;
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
        let mut members: Vec<(u16, paf::Paf)> = Vec::new();
        let mut missing = Vec::new();
        for card in law::CAMP_CARDS {
            for id in [
                card.setup_paf,
                card.entry_paf,
                card.exit_paf,
                law::CAMP_CURSOR_PAF,
                2,
            ] {
                if members.iter().any(|(held, _)| *held == id) {
                    continue;
                }
                match archive.member(usize::from(id), &paf::Limits::default())? {
                    Some(member) => members.push((id, member)),
                    None => missing.push(id),
                }
            }
        }
        for id in [
            2, 4, 6, 8, 30, 31, 32, 33, 34, 35, 82, 83, 84, 85, 86, 87, 140, 142, 144, 130, 131,
            132, 133, 134, 135, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 94, 95, 96, 97, 98,
            99, 110, 111, 112, 113, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 150, 151,
            152, 153, 154, 155, 10, 11, 12, 13, 14, 15, 22, 23, 70, 71, 72, 73, 74, 75, 106, 107,
            170, 171, 172, 173, 174, 175, 234, 236, 240, 242, 244, 246, 248, 250, 252, 360, 362,
            364, 365, 388, 390, 394, 396, 398, 400, 190, 191, 192, 193, 194, 195, 196, 197, 198,
            199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 320, 321, 322, 323, 324, 325,
            326, 327, 328, 329, 330, 331, 270, 271, 272, 273, 274, 275, 276, 277, 278, 279, 280,
            281, 282, 283, 284, 285, 286, 287, 288, 289, 290, 291, 292, 293, 294, 295, 296, 297,
            298, 299, 410, 411, 412, 413, 414, 415, 462, 463, 464, 465, 466, 467, 456, 457, 458,
            459, 460, 461, 474, 475, 476, 477, 478, 479, 430, 431, 432, 433, 434, 435, 436, 437,
            438, 439, 440, 441, 442, 443, 444, 445, 446, 447, 448, 449, 450, 451, 452, 453, 454,
            455,
            // The gift warning and the event item caution, with their wide
            // members.
            350, 351, 352, 353, 354, 355, 468, 469, 470, 471, 472, 473,
            // The shop info switch window (setup 0xA0, exit 0xA4) and its
            // change icon (pair 0x18C/0x190).
            160, 161, 164, 165, 397, 401, // The list scroll hand and its two moves.
            340, 342, 344,
        ] {
            if !members.iter().any(|(held, _)| *held == id)
                && let Some(member) = archive.member(usize::from(id), &paf::Limits::default())?
            {
                members.push((id, member));
            }
        }

        for card in law::CAMP_CARDS {
            for base in [card.setup_paf, card.entry_paf, card.exit_paf] {
                let id = base.saturating_add(1);
                if members.iter().any(|(held, _)| *held == id) {
                    continue;
                }
                if let Some(member) = archive.member(usize::from(id), &paf::Limits::default())?
                    && member.duration != u16::MAX
                {
                    members.push((id, member));
                }
            }
        }
        // Every other member too, so each window finds the PAFs it plays.
        for id in 0..kods.count {
            let Ok(id) = u16::try_from(id) else {
                break;
            };
            if members.iter().any(|(held, _)| *held == id) {
                continue;
            }
            if let Some(member) = archive.member(usize::from(id), &paf::Limits::default())?
                && member.duration != u16::MAX
            {
                members.push((id, member));
            }
        }
        if members.is_empty() {
            return Err(other(format!(
                "PAF archive {CAMP_PAF_ID} holds none of the camp cards' members"
            )));
        }
        let camp_page = read_texture_page(source, CAMP_TEXTURE_INDEX, CAMP_FRAME_TEXTURE_MEMBER)?;
        let plate_page = read_plate_page(source)?;
        let icon_page = read_icon_page(source)?;
        let icons = ItemIcons::load(source)?;
        let face_icons = lycoris_session_assets::item_window::FaceIcons::load(source)?;
        let skill_names = lycoris_session_assets::item_window::SkillMessages::load(source, build)?;
        let item_names = ItemNameWords::load(source, build)?;
        let chara_names = CharaNameWords::load(source, build)?;
        let packets = read_message_data(source, law::CAMP_MESSAGE_DATA)
            .and_then(|container| load_card_packets(&container, build, CAMP_PACKET_IDS))
            .unwrap_or_default();
        let mission_packets = read_message_data(source, 1)
            .and_then(|container| load_card_packets(&container, build, 0..200))
            .unwrap_or_default();
        let summary = format!(
            "camp PAF slot {CAMP_PAF_SLOT} archive {CAMP_PAF_ID}: {} member(s) read{}; plate \
             texels from 2-D texture slot {CAMP_FRAME_TEXTURE_SLOT} (disc file {} Kods member \
             {CAMP_FRAME_TEXTURE_MEMBER}), icons from Kods member {ICON_TEXTURE_MEMBER}, {} camp \
             message {} packet(s) loaded, {} item name(s) and {} character name(s)",
            members.len(),
            if missing.is_empty() {
                String::new()
            } else {
                format!(", member(s) {missing:?} absent")
            },
            paf::TEXTURE_DISC_FILE_BASE + CAMP_TEXTURE_INDEX,
            packets.len(),
            law::CAMP_MESSAGE_DATA,
            item_names_count(&item_names),
            chara_names.records(),
        );
        Ok(Self {
            members,
            aliases,
            texture_cache: crate::camp_menu_draw::CampTextureCache::default(),
            camp_page,
            plate_page,
            icon_page,
            lottery_page: read_texture_page(source, CAMP_TEXTURE_INDEX, 40)?,
            training_page: read_texture_page(source, CAMP_TEXTURE_INDEX, 41)?,
            icons,
            item_descriptions: lycoris_session_assets::item_window::ItemDescriptions::load(
                source, build,
            )?,
            face_icons,
            skill_names,
            item_names,
            chara_names,
            packets,
            mission_packets,
            summary,
        })
    }

    pub(crate) fn setup_offset(&self, id: u16, widescreen: bool) -> [i16; 2] {
        [
            if widescreen {
                self.aliases.get(usize::from(id)).copied().unwrap_or(0)
            } else {
                0
            },
            0,
        ]
    }

    /// One PAF member of the camp archive.
    #[must_use]
    pub fn member(&self, id: u16) -> Option<&paf::Paf> {
        self.members
            .iter()
            .find(|(held, _)| *held == id)
            .map(|(_, member)| member)
    }

    /// One camp message packet's bytes.
    #[must_use]
    pub fn packet(&self, packet: u16) -> Option<&[u8]> {
        self.packet_asset(packet).map(|asset| asset.packet.as_ref())
    }

    pub(crate) fn packet_asset(
        &self,
        packet: u16,
    ) -> Option<&lycoris_engine::message::MessageAsset> {
        self.packets
            .iter()
            .find(|(id, _)| *id == packet)
            .map(|(_, asset)| asset)
    }

    pub(crate) fn packet_tiles(&self, packet: u16) -> Option<&lycoris_formats::font::TilePage> {
        self.packet_asset(packet)
            .and_then(|asset| asset.local_tiles.as_deref())
    }

    /// One of the mission's four message fields.
    pub(crate) fn mission_packet_asset(
        &self,
        packet: u16,
    ) -> Option<&lycoris_engine::message::MessageAsset> {
        self.mission_packets
            .iter()
            .find(|(id, _)| *id == packet)
            .map(|(_, asset)| asset)
    }

    /// The 2-D page one primitive's slot-8 word resolves to, and the slot it
    /// named.
    pub(crate) fn page_for(&self, slot: u16) -> (&paf::TexturePageImage, u32) {
        // Field acquisition cards bind the same sheet in their own slot.
        if slot == CAMP_FRAME_TEXTURE_SLOT || slot == 35 {
            (&self.camp_page, u32::from(CAMP_FRAME_TEXTURE_SLOT))
        } else if slot == 20 {
            (&self.lottery_page, 20)
        } else if slot == 22 {
            (&self.training_page, 22)
        } else {
            (&self.plate_page, FALLBACK_TEXTURE_SLOT)
        }
    }

    pub(crate) fn page_key(slot: u32, binding: &paf::PageBinding) -> TextureKey {
        TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(binding.clut_block) << 32)
                + (u64::from(slot) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        }
    }
}

fn load_card_packets(
    container: &[u8],
    build: GameBuild,
    ids: impl IntoIterator<Item = u16>,
) -> io::Result<Vec<(u16, lycoris_engine::message::MessageAsset)>> {
    let offset = lycoris_formats::rmf::find_magic(container)
        .ok_or_else(|| other("camp message collection has no RMF"))?;
    let collection = lycoris_session_assets::item_window::ItemDescriptions::from_rmf(
        &container[offset..],
        build,
    )?;
    let tiles = collection.local_tiles_arc();
    Ok(ids
        .into_iter()
        .filter_map(|id| {
            collection.packet(id).map(|packet| {
                let mut asset = lycoris_engine::message::MessageAsset::packet_only(
                    std::sync::Arc::from(packet),
                );
                asset.local_tiles = tiles.clone();
                (id, asset)
            })
        })
        .collect())
}

fn item_names_count(names: &ItemNameWords) -> usize {
    // The table has no count of its own; the report only needs "it decoded".
    usize::from(!names.words(1).is_empty())
}

pub(crate) fn read_plate_page(source: &dyn AssetSource) -> io::Result<paf::TexturePageImage> {
    let file = paf::texture_disc_file(FALLBACK_TEXTURE_SLOT)
        .ok_or_else(|| other("2-D texture index 1 is outside the texture file table"))?;
    let size = source.size(file)?;
    if size > MAX_OVERLAY_ASSET_BYTES as u64 {
        return Err(other(format!(
            "disc file {} is {size} bytes, above the overlay asset budget",
            file.0
        )));
    }
    let raw = source.read_range(file, 0, size)?;
    let bytes = decompressed(raw)?;
    paf::TexturePageImage::new(bytes, 0, MAX_PAGE_BYTES)
}

fn decompressed(raw: Vec<u8>) -> io::Result<Vec<u8>> {
    if !raw.starts_with(b"SLZ") && !raw.starts_with(b"SLE") {
        return Ok(raw);
    }
    let mut blocks = lycoris_formats::slz::decode_chain(&raw, MAX_PAGE_BYTES, 1)?;
    if blocks.len() != 1 {
        return Err(other("the camp 2-D page is not one SLZ block"));
    }
    Ok(blocks.remove(0))
}

/// One evaluated primitive of a card's setup member.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CardPrimitive {
    pub(crate) depth: u32,
    pub(crate) position: [i16; 2],
    pub(crate) size: [u16; 2],
    pub(crate) scale: [f32; 2],
    pub(crate) colour: u32,
    pub(crate) page: Option<paf::TexturePage>,
}

pub(crate) fn primitives(member: &paf::Paf) -> Vec<CardPrimitive> {
    member
        .evaluate(0.0, [0, 0])
        .primitives
        .iter()
        .map(|primitive| CardPrimitive {
            depth: primitive.depth.unwrap_or(995),
            position: primitive.position.unwrap_or([0, 0]),
            size: primitive.size.unwrap_or([0, 0]),
            scale: primitive.scale.unwrap_or([1.0, 1.0]),
            colour: primitive
                .colours
                .map_or(law::CAMP_TEXT_COLOUR, |corners| corners[0]),
            page: primitive.page(),
        })
        .collect()
}

/// One laid text run of a card.
pub struct CardRun {
    pub local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
    pub object: u8,
    /// The PAF primitive's depth translated to the overlay priority convention.
    pub priority: u16,
    pub page: LaidPage,

    pub colour: u32,

    pub width: i32,
}

/// A card laid out and ready to draw.
pub struct CampCardLayout {
    pub widescreen: bool,
    pub art: law::CampCardArt,
    pub runs: Vec<CardRun>,
    /// The entry animation's accumulated shift at this tick.
    pub slide: [i16; 2],
    /// The item card's own three-run row, when this is the item card.
    pub item_row: Option<item_law::RowLayout>,
    /// The two-run row law's answer, when this card uses it.
    pub centering: Option<law::CenteringRow>,
    pub notes: Vec<String>,
}

#[must_use]
pub fn camp_text_style(scale: [f32; 2]) -> PageStyle {
    PageStyle {
        speed: 0,
        colour: law::CAMP_TEXT_COLOUR,
        shadow: law::CAMP_TEXT_SHADOW,
        font_page: law::CAMP_TEXT_FONT_PAGE,
        dimensions: law::glyph_box(scale),
    }
}

#[must_use]
pub const fn camp_text_bank() -> usize {
    law::clut_bank(law::CAMP_STYLE_CLUT_NUM)
}

/// Apply the optional wide PAF revision before laying the card.
/// `names` is the Run's live personal-name table the card's name reads.
pub fn lay_camp_card_for_display(
    page: &CampCardPage,
    font: &Font,
    card: &lycoris_engine::message::camp_windows::CampCardState,
    widescreen: bool,
    names: &law::PersonalNames,
) -> io::Result<CampCardLayout> {
    lay_camp_card_for_display_pooled(page, font, card, widescreen, names, None)
}

/// [`lay_camp_card_for_display`] with the field windows' text-pool answers:
/// an object whose message got no slot is left out (it gets no sprites), and
/// a glyph with no cell has no sprite while the pen moves one glyph box.
pub fn lay_camp_card_for_display_pooled(
    page: &CampCardPage,
    font: &Font,
    card: &lycoris_engine::message::camp_windows::CampCardState,
    widescreen: bool,
    names: &law::PersonalNames,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<CampCardLayout> {
    let mut art = *law::card(card.window, card.variant)
        .ok_or_else(|| other(format!("no camp card for window {}", card.window)))?;
    if widescreen {
        for id in [&mut art.setup_paf, &mut art.entry_paf, &mut art.exit_paf] {
            let revised = id.saturating_add(1);
            if page
                .member(revised)
                .is_some_and(|member| member.duration != u16::MAX)
            {
                *id = revised;
            }
        }
    }
    let setup = page
        .member(art.setup_paf)
        .ok_or_else(|| other(format!("camp PAF member {} is absent", art.setup_paf)))?;
    let (entry_clock, exit_clock) = card_clocks(card);
    let setup = animated_setup_from(
        page,
        setup,
        art.entry_paf,
        art.exit_paf,
        entry_clock,
        exit_clock,
    );
    let setup = &setup;
    let prims = primitives(setup);
    let metrics = lycoris_engine::message::layout::SpacingTable::new(font);
    let mut notes = Vec::new();
    let mut runs: Vec<CardRun> = Vec::new();
    for object in art.objects {
        let Some(source) = run_source(page, card, names, object.content) else {
            continue;
        };
        let pool = text.and_then(|text| {
            text.message(
                card.window,
                FieldWindowKey::Card(card.variant),
                object.object,
            )
        });
        if pool.is_some_and(|pool| !pool.shown()) {
            continue;
        }
        let dropped = pool.map(CampMsgText::dropped_set).unwrap_or_default();
        let Some(primitive) = prims.get(usize::from(object.object) - 1) else {
            notes.push(format!(
                "[overlay.camp-window-object-missing] {} object {} has no primitive in camp PAF \
                 member {}",
                art.class, object.object, art.setup_paf
            ));
            continue;
        };
        let style = camp_text_style(primitive.scale);
        let local_tiles = match &source {
            RunSource::Packet(packet) => page
                .packet_asset(*packet)
                .and_then(|asset| asset.local_tiles.clone()),
            RunSource::SkillPacket(_) => page.skill_names.local_tiles_arc(),
            RunSource::Words(_) | RunSource::Kh2Text(_) => None,
        };
        let mut laid = match source {
            RunSource::Words(words) => lay_words_dropping(&words, style, &metrics, &dropped)?,
            RunSource::Kh2Text(text) => {
                let packet = crate::camp_personal_draw::abilities::kh2_packet(font, &text);
                lycoris_engine::message::MessagePacket::parse(0, &packet, style, MAX_TOKENS)?
                    .simple_page_dropping([0, 0], style, &metrics, &dropped)
            }
            source @ (RunSource::Packet(_) | RunSource::SkillPacket(_)) => {
                let (packet, bytes) = match source {
                    RunSource::Packet(packet) => (packet, page.packet(packet)),
                    RunSource::SkillPacket(skill) => (
                        u16::from(skill.saturating_sub(1)),
                        page.skill_names.packet(skill),
                    ),
                    RunSource::Words(_) | RunSource::Kh2Text(_) => unreachable!(),
                };
                let parsed = bytes.and_then(|bytes| {
                    lycoris_engine::message::MessagePacket::parse(
                        usize::from(packet),
                        bytes,
                        style,
                        MAX_TOKENS,
                    )
                    .ok()
                });
                match parsed {
                    Some(parsed) => parsed.simple_page_dropping([0, 0], style, &metrics, &dropped),
                    None => {
                        notes.push(format!(
                            "[overlay.camp-window-packet-unresolved] {} object {}: camp message {} packet {} unreadable",
                            art.class,
                            object.object,
                            law::CAMP_MESSAGE_DATA,
                            packet
                        ));
                        continue;
                    }
                }
            }
        };
        if let law::CampContent::CampPacketWithLinePitch { pitch, .. } = object.content {
            law::change_lines_pitch(&mut laid, i32::from(pitch));
        }
        let width = laid.extent[0];
        let selected_candidate = match object.content {
            law::CampContent::PartySelectRowName { row } => card
                .selector_candidates
                .get(usize::from(row))
                .copied()
                .unwrap_or(0),
            law::CampContent::PartySelectCurrentName => card.character,
            _ => 0,
        };
        let locked_current = match object.content {
            law::CampContent::PartyRowName { row } if matches!(card.window, 13 | 20) => !card
                .party_removable
                .get(usize::from(row))
                .copied()
                .unwrap_or(false),
            _ => false,
        };
        let colour = if object.content == law::CampContent::PartyInfoSkill
            && card.info.is_some_and(|info| !info.skill_known)
        {
            0x6405_2350
        } else if locked_current
            || (selected_candidate != 0 && card.selected_party.contains(&selected_candidate))
        {
            law::PARTY_LIST_LOCKED_COLOUR
        } else {
            primitive.colour
        };
        runs.push(CardRun {
            local_tiles,
            object: object.object,
            priority: select_priority(primitive),
            page: laid,
            colour,
            width,
        });
    }
    // The row.
    let (plate_x, plate_width) =
        prims
            .get(usize::from(art.plate) - 1)
            .map_or((0, 0), |primitive| {
                (
                    i32::from(primitive.position[0]),
                    sprites::scaled_extent(primitive.size[0], primitive.scale[0]),
                )
            });
    let mut item_row = None;
    let mut centering = None;
    match art.row {
        law::CampRow::ItemRow => {
            let caption = run_width(&runs, item_law::OBJECT_CAPTION);
            let name = run_width(&runs, item_law::OBJECT_NAME);
            let row = item_law::row_layout_for_build(
                font.build(),
                plate_x,
                plate_width,
                i32::from(item_law::ICON_TILE),
                caption,
                name,
            );
            place(&mut runs, item_law::OBJECT_CAPTION, row.caption_x, &prims);
            place(&mut runs, item_law::OBJECT_NAME, row.name_x, &prims);
            item_row = Some(row);
        }
        law::CampRow::Centering { runs: count } => {
            let ordered: Vec<u8> = art
                .objects
                .iter()
                .filter(|object| runs.iter().any(|run| run.object == object.object))
                .map(|object| object.object)
                .collect();
            let first = ordered.first().copied();
            let second = if count >= 2 {
                ordered.get(1).copied()
            } else {
                None
            };
            let first_width = first.map_or(0, |object| run_width(&runs, object));
            let second_width = second.map(|object| run_width(&runs, object));
            let row = law::centering_row(plate_x, plate_width, first_width, second_width);
            if let Some(object) = first {
                place(&mut runs, object, row.first_x, &prims);
            }
            if let (Some(object), Some(x)) = (second, row.second_x) {
                place(&mut runs, object, x, &prims);
            }
            centering = Some(row);
        }
        law::CampRow::Authored => {
            let objects: Vec<u8> = runs.iter().map(|run| run.object).collect();
            for object in objects {
                let x = prims
                    .get(usize::from(object) - 1)
                    .map_or(0, |primitive| i32::from(primitive.position[0]));
                place(&mut runs, object, x, &prims);
            }
        }
    }
    let mut slide = [0_i16, 0_i16];
    let offset = page.setup_offset(art.setup_paf, widescreen);
    slide[0] = slide[0].saturating_add(offset[0]);
    slide[1] = slide[1].saturating_add(offset[1]);
    for run in &mut runs {
        lycoris_engine::message::window::translate_page(
            &mut run.page,
            [i32::from(slide[0]), i32::from(slide[1])],
        );
    }
    Ok(CampCardLayout {
        widescreen,
        art,
        runs,
        slide,
        item_row,
        centering,
        notes,
    })
}

fn run_width(runs: &[CardRun], object: u8) -> i32 {
    runs.iter()
        .find(|run| run.object == object)
        .map_or(0, |run| run.width)
}

fn place(runs: &mut [CardRun], object: u8, x: i32, prims: &[CardPrimitive]) {
    let y = prims
        .get(usize::from(object) - 1)
        .map_or(0, |primitive| i32::from(primitive.position[1]));
    let Some(run) = runs.iter_mut().find(|run| run.object == object) else {
        return;
    };
    let shift = law::reflect_sprite_shift(&run.page, [x, y], law::MSG_ALIGN_OFFSET_X);
    lycoris_engine::message::window::translate_page(&mut run.page, shift);
}

/// [`lay_words`] with the glyphs at `dropped` draw indices laid as a glyph
/// that found no cell: the pen moves, nothing is drawn.
pub(crate) fn lay_words_dropping(
    words: &[u16],
    style: PageStyle,
    metrics: &lycoris_engine::message::layout::SpacingTable,
    dropped: &std::collections::BTreeSet<usize>,
) -> io::Result<LaidPage> {
    use lycoris_engine::message::tokens::walk_tokens;
    let mut stream = Vec::new();
    stream
        .try_reserve_exact(words.len() * 2)
        .map_err(io::Error::other)?;
    for word in words {
        stream.extend_from_slice(&word.to_le_bytes());
    }
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    Ok(lycoris_engine::message::layout::layout_page_dropping(
        &tokens,
        style,
        [0, 0],
        metrics,
        dropped,
    ))
}

pub(crate) fn lay_words(
    words: &[u16],
    style: PageStyle,
    metrics: &lycoris_engine::message::layout::SpacingTable,
) -> io::Result<LaidPage> {
    use lycoris_engine::message::tokens::walk_tokens;
    let mut stream = Vec::new();
    stream
        .try_reserve_exact(words.len() * 2)
        .map_err(io::Error::other)?;
    for word in words {
        stream.extend_from_slice(&word.to_le_bytes());
    }
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    Ok(layout_page(&tokens, style, [0, 0], metrics))
}

enum RunSource {
    Words(Vec<u16>),
    Packet(u16),
    SkillPacket(u8),
    /// Mod feature `kh2-combo`: text from the mod's KH2 lines.
    Kh2Text(String),
}

/// Mod feature `kh2-combo`: the name a show-only "Obtained" card number
/// (2000-4999, docs/story-integration/11 section 3.1) shows, from the mod's
/// KH2 text: the Abilities screen's names; a spell by its base name at any
/// tier, as KH2 shows it ("Fire" for Fira too); the AP label; and for max MP
/// a line of its own, which stands without the "Obtained" caption.
pub(crate) fn kh2_card_name(item: u16) -> Option<String> {
    use lycoris_engine::combat::{
        kh2_abilities::Ability,
        kh2_progress::card::{Shown, decode},
    };
    let text = crate::kh2_text::get;
    Some(match decode(item)? {
        Shown::Ability(id) => {
            let (ability, level) = Ability::of_kh2_item(id)?;
            if ability.growth() {
                text(&format!("{}_name_{level}", ability.key()))
                    .or_else(|| text(&format!("{}_name", ability.key())))?
            } else {
                text(&format!("{}_name", ability.key()))?
            }
        }
        Shown::Spell(spell, _) => crate::kh2_menu_draw::spell_name(spell, 1)?,
        Shown::MaxMp => text("card_max_mp").unwrap_or_else(|| "Maximum MP Increased".to_owned()),
        Shown::Ap(n) => format!("{n} {}", text("ap").unwrap_or_else(|| "AP".to_owned())),
    })
}

/// Mod feature `kh2-combo`: the icon tile a show-only card number takes, from
/// the mod's `card_icon_<kind>` line (a tile on the item icon page and its
/// icon group, "tile,group"). The packer adds the tiles (change 14); until
/// then the card shows no icon.
fn kh2_card_icon(item: u16) -> Option<lycoris_session_assets::item_window::ItemIcon> {
    use lycoris_engine::combat::kh2_progress::card::{Shown, decode};
    let shown = decode(item)?;
    let kind = match shown {
        Shown::Ability(_) => "ability",
        Shown::Spell(..) => "magic",
        Shown::MaxMp => "mp",
        Shown::Ap(_) => "ap",
    };
    let line = crate::kh2_text::get(&format!("card_icon_{kind}"))?;
    let mut parts = line.split(',').map(|part| part.trim().parse::<u16>().ok());
    let tile = parts.next()??;
    let group = parts.next().flatten().map_or(0, |group| group as u8);
    // An element spell takes its element's colours, as a weapon's icon does
    // (its icon group is its element: 2 water, 3 fire, 4 wind): Fire, and
    // Blizzard as water, Thunder as wind (Radiata pairs paralysis with wind).
    let group = match shown {
        Shown::Spell(0, _) => 3,
        Shown::Spell(1, _) => 2,
        Shown::Spell(2, _) => 4,
        _ => group,
    };
    Some(lycoris_session_assets::item_window::ItemIcon::of_tile(
        tile, group,
    ))
}

/// The card's name words: the live personal name, or the disc roster
/// when the session publishes no personal record for the character.
fn chara_name(page: &CampCardPage, names: &law::PersonalNames, character: u16) -> Vec<u16> {
    names
        .words(character)
        .map_or_else(|| page.chara_names.words(character), <[u16]>::to_vec)
}

/// What one object's content resolves to, or `None` when the card hides it or
/// it is not a text object at all.
fn run_source(
    page: &CampCardPage,
    card: &lycoris_engine::message::camp_windows::CampCardState,
    names: &law::PersonalNames,
    content: law::CampContent,
) -> Option<RunSource> {
    match content {
        // The max MP card reads "Maximum MP Increased" alone, as KH2 words it.
        law::CampContent::CampPacket(item_law::CAPTION_PACKET)
            if lycoris_engine::combat::kh2_progress::card::decode(card.item)
                == Some(lycoris_engine::combat::kh2_progress::card::Shown::MaxMp) =>
        {
            None
        }
        law::CampContent::CampPacket(packet)
        | law::CampContent::CampPacketWithLinePitch { packet, .. } => {
            Some(RunSource::Packet(packet))
        }
        law::CampContent::CampPacketFromCard => Some(RunSource::Packet(card.breakup_packet)),
        law::CampContent::ItemName
            if lycoris_engine::combat::kh2_progress::card::is_shown(card.item) =>
        {
            kh2_card_name(card.item).map(RunSource::Kh2Text)
        }
        law::CampContent::ItemName => Some(RunSource::Words(page.item_names.words(card.item))),
        law::CampContent::CharaName => {
            Some(RunSource::Words(chara_name(page, names, card.character)))
        }
        law::CampContent::PartyRowName { row } => {
            let member = card.party().get(usize::from(row)).copied().unwrap_or(0);

            (member != 0).then(|| RunSource::Words(chara_name(page, names, member)))
        }
        law::CampContent::PartySelectRowName { row } => {
            let member = card
                .selector_candidates
                .get(usize::from(row))
                .copied()
                .unwrap_or(0);
            if row >= card.selector_candidate_len {
                None
            } else if member == 0 {
                Some(RunSource::Packet(56))
            } else {
                Some(RunSource::Words(chara_name(page, names, member)))
            }
        }
        // The eleventh item is a transient scrolling row, not a second
        // rendering of the selected character.
        law::CampContent::PartySelectCurrentName => None,
        law::CampContent::PartyInfoName => card
            .info
            .map(|info| RunSource::Words(chara_name(page, names, info.character))),
        law::CampContent::PartyInfoSkill => card
            .info
            .and_then(|info| u8::try_from(info.skill).ok())
            .filter(|skill| (1..40).contains(skill))
            .map(RunSource::SkillPacket),
        law::CampContent::Plate
        | law::CampContent::ItemIcon
        | law::CampContent::Number { .. }
        | law::CampContent::NumberCleared
        | law::CampContent::PartyInfoNumber { .. }
        | law::CampContent::PartyInfoPortrait
        | law::CampContent::PartyInfoGauge
        | law::CampContent::Hidden => None,
    }
}

/// The PAF animation sequences edit the existing setup primitive pool.
/// Replay reached command blocks over that pool, including each object's
/// authored colour/alpha changes. Exit starts from the completed entry pose.
pub(crate) fn animated_setup(
    page: &CampCardPage,
    setup: &paf::Paf,
    entry: u16,
    exit: u16,
    clock: f32,
    exiting: bool,
) -> paf::Paf {
    let mut composed = setup.clone();
    let mut append = |id: u16, clock: f32| {
        if let Some(animation) = page.member(id) {
            replay_paf_animation(&mut composed, animation, clock);
        }
    };
    append(entry, if exiting { f32::MAX } else { clock });
    if exiting {
        append(exit, clock);
    }
    composed
}

/// [`animated_setup`] for a window that can be deleted mid-entry: its entry
/// replays to `entry_clock` (where it stood when deleted) and its exit, once
/// it plays, from that pose.
pub(crate) fn animated_setup_from(
    page: &CampCardPage,
    setup: &paf::Paf,
    entry: u16,
    exit: u16,
    entry_clock: f32,
    exit_clock: Option<f32>,
) -> paf::Paf {
    let mut composed = setup.clone();
    if let Some(animation) = page.member(entry) {
        replay_paf_animation(&mut composed, animation, entry_clock);
    }
    if let Some(clock) = exit_clock
        && let Some(animation) = page.member(exit)
    {
        replay_paf_animation(&mut composed, animation, clock);
    }
    composed
}

/// A card's `(entry, exit)` clocks for [`animated_setup_from`].
fn card_clocks(card: &lycoris_engine::message::camp_windows::CampCardState) -> (f32, Option<f32>) {
    if card.exiting {
        (card.entry_clock(), Some(card.clock()))
    } else {
        (card.clock(), None)
    }
}

/// Replay reached commands over an existing PAF pool, retaining each object's
/// authored movement/colour rather than treating the animation as a new setup.
pub(crate) fn replay_paf_animation(composed: &mut paf::Paf, animation: &paf::Paf, clock: f32) {
    composed.compose_animation(animation, clock);
}

/// Quads one card placed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CampCardQuads {
    pub plate: usize,

    pub cursor: usize,
    pub icon: usize,
    pub digits: usize,
    pub glyphs: usize,
}

impl CampCardQuads {
    #[must_use]
    pub const fn total(self) -> usize {
        self.plate + self.cursor + self.icon + self.digits + self.glyphs
    }
}

/// Draw one live camp card.
#[allow(clippy::too_many_arguments)]
pub fn draw_camp_card(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    card: &lycoris_engine::message::camp_windows::CampCardState,
    layout: &CampCardLayout,
    diagnostics: &mut Vec<String>,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
) -> io::Result<CampCardQuads> {
    let art = layout.art;
    let Some(setup) = page.member(art.setup_paf) else {
        return Ok(CampCardQuads::default());
    };
    let (entry_clock, exit_clock) = card_clocks(card);
    let mut setup = animated_setup_from(
        page,
        setup,
        art.entry_paf,
        art.exit_paf,
        entry_clock,
        exit_clock,
    );
    crate::party_window_decor::compose_list_select(page, &mut setup, card, layout.widescreen);
    let setup = &setup;
    let prims = primitives(setup);
    let mut quads = CampCardQuads::default();
    let mut sequence = CARD_FIRST_SEQUENCE + card.window * 256 + u32::from(card.variant) * 1024;

    // The leave prompt Yes deleted is gone: only the camp cursor is left,
    // without its line.
    if card.cursor_only {
        if let Some(target) = prims.get(6 + usize::from(card.confirm_cursor)) {
            let before = items.len();
            draw_select_cursor(
                items,
                images,
                page,
                target,
                layout.slide,
                &mut sequence,
                cursor,
                false,
            )?;
            quads.cursor += items.len() - before;
        }
        return Ok(quads);
    }
    if let Some(hand) = card.list_hand.as_ref().filter(|_| card.visible) {
        draw_list_scroll_hand(
            items,
            images,
            page,
            setup,
            1,
            13,
            hand,
            layout.slide,
            &mut sequence,
        )?;
    }

    // ---- the plate primitives, straight from the PAF ------------------------
    let hidden = paf_draw::PrimitiveOverride {
        hide: true,
        ..Default::default()
    };
    let shown = paf_draw::PrimitiveOverride::default();
    let draw = paf_draw::SequenceDraw {
        paf: setup,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        priority: CARD_PLATE_PRIORITY,
        colour: None,
        scale: None,
        translate: layout.slide,
    };
    let mut resolved_slots = Vec::new();
    // A card whose window data holds only the terminator (window 20's
    // arrow) has no objects: every primitive of its setup is the PAF's own
    // and draws as a plate.
    let plate_objects: Vec<u8> = if art.objects.is_empty() {
        (1..=prims.len())
            .filter_map(|object| u8::try_from(object).ok())
            .collect()
    } else {
        art.objects
            .iter()
            .filter(|object| object.content == law::CampContent::Plate)
            .map(|object| object.object)
            .collect()
    };
    for object_number in plate_objects {
        let object = law::CampObject {
            object: object_number,
            kind: law::DEFAULT_OBJECT_KIND,
            content: law::CampContent::Plate,
        };
        let index = usize::from(object.object) - 1;
        let Some(primitive) = prims.get(index) else {
            continue;
        };
        let Some(word) = primitive.page else {
            continue;
        };
        let slot = word.texture_slot(CAMP_SEQUENCE_PAGE_BASE, FALLBACK_TEXTURE_SLOT as u16);
        let (_, named) = page.page_for(slot);
        let binding = word.binding(paf::PSMT8H);
        let reference = camp_page_reference(page, word, images)?;
        let mut table = vec![hidden; prims.len().max(index + 1)];
        if let Some(entry) = table.get_mut(index) {
            *entry = shown;
        }
        let draw = paf_draw::SequenceDraw {
            priority: camp_priority(card, primitive, CARD_PLATE_PRIORITY),
            ..draw
        };
        if card.party_panel == Some(law::PartyPanel::Info) && (12..=16).contains(&object.object) {
            let rank = card.info.map_or(0, |info| info.skill_rank);
            if object.object - 12 < rank {
                table[index].corner_colours =
                    Some([if rank == 5 { 0x8005_3264 } else { 0x8000_6480 }; 4]);
            }
        }
        // Each current-party row's line takes object 9's colours for a member
        // who cannot be removed and object 10's otherwise.
        if card.party_panel == Some(law::PartyPanel::CurrentParty)
            && (9..=12).contains(&object.object)
        {
            let row = usize::from(object.object - 9);
            let member = card.party().get(row).copied().unwrap_or(0);
            let locked = member != 0 && !card.party_removable.get(row).copied().unwrap_or(false);
            let source = if locked { 8 } else { 9 };
            if let Some(colours) = setup
                .evaluate(0.0, [0, 0])
                .primitives
                .get(source)
                .and_then(|primitive| primitive.colours)
            {
                table[index].corner_colours = Some(colours);
            }
        }
        let composed = paf_draw::sequence_items_with(&draw, Some(reference), sequence, &table)?;
        quads.plate += composed.items.len();
        sequence = sequence.saturating_add(8);
        items.extend(composed.items);
        resolved_slots.push((object.object, slot, named, binding.csa));
    }

    let cursor_target = match (card.party_panel, card.party_focus) {
        (Some(law::PartyPanel::CurrentParty), law::PartyFocus::CurrentParty) => {
            Some(if card.party_cursor < 4 {
                9 + card.party_cursor
            } else {
                14
            })
        }
        (Some(law::PartyPanel::Friends), law::PartyFocus::Friends) => {
            Some(law::PARTY_SELECT_FIRST_TARGET + card.cursor_row)
        }
        (Some(law::PartyPanel::Confirm), law::PartyFocus::Confirm)
            if !card.prompt_deleted || card.prompt_held =>
        {
            Some(7 + card.confirm_cursor)
        }
        _ => None,
    };
    // A deleted panel keeps the cursor's point until its exit ends.
    if !cursor.is_some_and(|c| c.hand.alone())
        && let Some(target) = cursor_target.and_then(|object| prims.get(usize::from(object) - 1))
    {
        let before = items.len();
        draw_select_cursor(
            items,
            images,
            page,
            target,
            layout.slide,
            &mut sequence,
            cursor,
            true,
        )?;
        quads.cursor += items.len() - before;
    }

    // ---- the icon -----------------------------------------------------------
    for object in art.objects {
        if object.content != law::CampContent::ItemIcon {
            continue;
        }
        let Some(primitive) = prims.get(usize::from(object.object) - 1) else {
            continue;
        };
        let icon = if lycoris_engine::combat::kh2_progress::card::is_shown(card.item) {
            kh2_card_icon(card.item)
        } else {
            page.icons.icon(card.item)
        };
        match icon {
            Some(icon) => {
                let binding = paf::PageBinding {
                    psm: page
                        .icon_page
                        .image(MAX_PAGE_BYTES)
                        .map(|image| u8::try_from(image.psm).unwrap_or(paf::PSMT4HL))
                        .unwrap_or(paf::PSMT4HL),
                    tcc: item_law::ICON_TCC,
                    tfx: item_law::ICON_TFX,
                    four_bit: true,
                    clut_block: 0,
                    csa: icon.palette,
                    nibble: None,
                };
                let rgba = page.icon_page.rgba(
                    &binding,
                    MAX_PAGE_BYTES,
                    MAX_PAGE_TEXELS,
                    MAX_PAGE_BYTES,
                )?;
                let key = CampCardPage::page_key(
                    u32::from(lycoris_session_assets::item_window::ICON_TEXTURE_SLOT),
                    &binding,
                );
                if !images.iter().any(|held| held.key == key) {
                    images.push(OverlayImage::new(key, &rgba)?);
                }
                let uv = sprites::page_uv(icon.source_uv, icon.size, rgba.dimensions)?;
                let authored_y = i32::from(primitive.position[1]);
                let x = layout.item_row.map_or(0, |row| row.icon_x) + i32::from(layout.slide[0]);
                let y = authored_y + item_law::ICON_Y_LIFT + i32::from(layout.slide[1]);
                let placed = sprites::plane_sprite(
                    [
                        i16::try_from(x).unwrap_or(i16::MAX),
                        i16::try_from(y).unwrap_or(i16::MAX),
                    ],
                    [0, 0],
                    icon.size,
                    [1.0, 1.0],
                );
                let mut quad = overlay::plane_quad(
                    placed.rect,
                    // The item icon replaces UV/page/size on the existing
                    // sprite; its PAF-authored colour continues to animate.
                    [primitive.colour; 4],
                    Some(TextureRef { key, uv }),
                    CARD_CONTENT_PRIORITY,
                    sequence,
                );
                quad.alpha = overlay::fade_alpha();
                quad.blend = lycoris_render::blend::BlendMode::Alpha;
                items.push(quad);
                sequence = sequence.saturating_add(1);
                quads.icon += 1;
                diagnostics.push(format!(
                    "[overlay.camp-window-icon] item {} kind {} group {} takes icon tile {} at uv {:?} through PaletteData selector {} (set item icon usa:)",
                    card.item, icon.kind, icon.group, icon.tile, icon.source_uv, icon.palette
                ));
            }
            None => diagnostics.push(format!(
                "[overlay.camp-window-icon-unresolved] chara-parameter kind 5 has no record for item {}",
                card.item
            )),
        }
    }

    if card.party_panel == Some(law::PartyPanel::Info)
        && let Some(info) = card.info
    {
        // A card drawing from the manager's face-icon sheet (windows 13 and
        // 20) shows the face its sprite's cell holds this Run, which may be
        // none yet (the first draw only starts the load) or an earlier
        // character's (the sprite is kept when the sheet has no entry).
        let shown = if card.face_from_sheet {
            card.face
        } else {
            Some((info.character, info.face_variant))
        };
        let face = match shown {
            Some((character, variant)) => page
                .face_icons
                .icon(character, variant)?
                .map(|face| (character, face)),
            None => None,
        };
        if let (Some(primitive), Some((face_character, face))) = (prims.get(4), face) {
            let psm = face.image(MAX_PAGE_BYTES)?.psm as u8;
            let binding = paf::PageBinding {
                psm,
                tcc: 1,
                tfx: 0,
                four_bit: psm == 0x14,
                clut_block: 0,
                csa: 0,
                nibble: None,
            };
            let rgba = face
                .rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)
                .map_err(|error| {
                    other(format!(
                        "party portrait {face_character} psm {psm:#x}: {error}"
                    ))
                })?;
            let key = TextureKey {
                id: PAGE_FIRST_KEY + 0x0030_0000 + u64::from(face_character),
                revision: 1,
            };
            if !images.iter().any(|held| held.key == key) {
                images.push(OverlayImage::new(key, &rgba)?);
            }
            let uv = sprites::page_uv([0, 0], primitive.size, rgba.dimensions)?;
            let placed = sprites::plane_sprite(
                [
                    primitive.position[0].saturating_add(layout.slide[0]),
                    primitive.position[1].saturating_add(layout.slide[1]),
                ],
                [0, 0],
                primitive.size,
                primitive.scale,
            );
            let mut quad = overlay::plane_quad(
                placed.rect,
                [primitive.colour; 4],
                Some(TextureRef { key, uv }),
                camp_priority(card, primitive, CARD_CONTENT_PRIORITY),
                sequence,
            );
            quad.alpha = overlay::fade_alpha();
            quad.blend = lycoris_render::blend::BlendMode::Alpha;
            items.push(quad);
            sequence += 1;
            quads.icon += 1;
        }
        if let Some(primitive) = prims.get(8)
            && let Some(word) = primitive.page
        {
            let reference = camp_page_reference(page, word, images)?;
            let mut overrides = vec![hidden; prims.len()];
            let ratio = if info.max_hp == 0 {
                0.0
            } else {
                (info.hp as f32 / info.max_hp as f32).clamp(0.0, 1.0)
            };
            overrides[8] = paf_draw::PrimitiveOverride {
                show: true,
                scale: Some([primitive.scale[0] * ratio, primitive.scale[1]]),
                ..Default::default()
            };
            let draw = paf_draw::SequenceDraw {
                paf: setup,
                clock: 0.0,
                offset: [0, 0],
                seed: 0,
                priority: camp_priority(card, primitive, CARD_CONTENT_PRIORITY),
                colour: None,
                scale: None,
                translate: layout.slide,
            };
            let composed =
                paf_draw::sequence_items_with(&draw, Some(reference), sequence, &overrides)?;
            sequence += composed.items.len() as u32;
            quads.plate += composed.items.len();
            items.extend(composed.items);
        }
    }

    // ---- the number strip ---------------------------------------------------
    for object in art.objects {
        let (value, digits) = match object.content {
            law::CampContent::Number { digits } => (card.money, digits),
            law::CampContent::PartyInfoNumber { field, digits } => {
                let Some(info) = card.info else {
                    continue;
                };
                let value = match field {
                    7 => i64::from(info.level),
                    10 => i64::from(info.hp),
                    18 => i64::from(info.experience_left),
                    24 => i64::from(info.strength),
                    25 => i64::from(info.defense),
                    26 => i64::from(info.evasion),
                    27 => i64::from(info.luck),
                    _ => 0,
                };
                (value, digits)
            }
            _ => continue,
        };
        let Some(primitive) = prims.get(usize::from(object.object) - 1) else {
            continue;
        };
        let fraction = matches!(
            object.content,
            law::CampContent::PartyInfoNumber { field: 10, .. }
        );
        let number_scale = if fraction {
            [primitive.scale[1]; 2]
        } else {
            primitive.scale
        };
        let strip = if fraction {
            law::number_fraction(
                value,
                card.info.map_or(0, |info| i64::from(info.max_hp)),
                digits,
                number_scale[0],
            )
        } else {
            law::number_digits(value, digits, number_scale[0])
        };
        if strip.is_empty() {
            continue;
        }
        let binding = paf::PageBinding {
            psm: law::NUMBER_TEX_INFO.page as u8,
            tcc: 1,
            tfx: 0,
            four_bit: true,
            clut_block: 0,
            csa: law::NUMBER_TEX_INFO.clut,
            nibble: Some(paf::Nibble::Low),
        };
        let key = CampCardPage::page_key(u32::from(law::NUMBER_TEX_INFO.slot), &binding);
        let dimensions = if let Some(image) = images.iter().find(|held| held.key == key) {
            image.dimensions
        } else {
            let rgba =
                page.camp_page
                    .rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
            let dimensions = rgba.dimensions;
            images.push(OverlayImage::new(key, &rgba)?);
            dimensions
        };
        let base = primitive.position;
        for digit in strip {
            if digit.hidden {
                continue;
            }
            let size = [law::NUMBER_TEX_INFO.width, law::NUMBER_TEX_INFO.height];
            let uv = sprites::page_uv([digit.u, digit.v], size, dimensions)?;
            let placed = sprites::plane_sprite(
                [
                    base[0].saturating_add(i16::try_from(digit.x).unwrap_or(0)) + layout.slide[0],
                    base[1] + layout.slide[1],
                ],
                [0, 0],
                size,
                number_scale,
            );
            let mut quad = overlay::plane_quad(
                placed.rect,
                [primitive.colour; 4],
                Some(TextureRef { key, uv }),
                camp_priority(card, primitive, CARD_CONTENT_PRIORITY),
                sequence,
            );
            quad.alpha = overlay::fade_alpha();
            quad.blend = lycoris_render::blend::BlendMode::Alpha;
            items.push(quad);
            sequence = sequence.saturating_add(1);
            quads.digits += 1;
        }
        diagnostics.push(format!(
            "[overlay.camp-window-number] {} drew {} digit(s) of {} from 2-D texture slot {} at V {} through CLUT selector {} (set number usa:, get num tex info usa:)",
            art.class,
            quads.digits,
            card.money,
            law::NUMBER_TEX_INFO.slot,
            law::NUMBER_TEX_INFO.v,
            law::NUMBER_TEX_INFO.clut,
        ));
    }

    // ---- the text runs ------------------------------------------------------
    let bank = camp_text_bank();
    if !layout.runs.is_empty() {
        let atlas_key = PAGE_FIRST_KEY
            + 0x0100_0000
            + u64::from(card.window) * 0x10000
            + u64::from(card.variant) * 0x1000;
        let (atlases, groups) = card_run_atlases(images, font, raster, &layout.runs, atlas_key)?;
        for (run, group) in layout.runs.iter().zip(groups) {
            let mut missing = Vec::new();
            let glyphs = text_layout::page_quads_in_bank(
                &run.page,
                &atlases[group],
                run.page.drawn,
                bank,
                &mut missing,
            )?;
            for quad in &glyphs {
                items.push(overlay::glyph_quad_at(
                    quad.rect,
                    run.colour,
                    quad.texture,
                    prims
                        .get(usize::from(run.object) - 1)
                        .map_or(CARD_CONTENT_PRIORITY, |p| {
                            camp_priority(card, p, CARD_CONTENT_PRIORITY)
                        }),
                    sequence,
                ));
                sequence = sequence.saturating_add(1);
            }
            quads.glyphs += glyphs.len();
            // Probe for `camp.name-run-pen-overshoot`: the laid pen against
            // the rectangles actually placed, so the 0.746 the font-spacing
            // note measured can be attributed to a side.
            if let (Some(first), Some(last)) = (glyphs.first(), glyphs.last()) {
                diagnostics.push(format!(
                    "[overlay.camp-window-run] object {} laid extent {} box {:?} first rect                      {:?} last rect {:?} placed {}",
                    run.object,
                    run.width,
                    run.page.style.dimensions.box_size(),
                    (first.rect.x, first.rect.width),
                    (last.rect.x, last.rect.width),
                    glyphs.len(),
                ));
            }
            if !missing.is_empty() {
                diagnostics.push(format!(
                    "[overlay.camp-window-glyph-missing] {} object {} has {} word(s) with no tile \
                     in the attached font",
                    art.class,
                    run.object,
                    missing.len()
                ));
            }
        }
    }
    crate::party_window_decor::draw_party_decor(
        items,
        images,
        page,
        font,
        raster,
        card,
        layout.widescreen,
        diagnostics,
    )?;
    diagnostics.extend(layout.notes.iter().cloned());
    diagnostics.push(format!(
        "[overlay.camp-window] {} (window {} variant {}) drew {} plate, {} cursor, {} icon, {} digit and {} glyph quad(s) from camp PAF member {}/{}; slide {:?}, clock {:.1}, CLUT bank {bank} (get clut num+1), plate slot(s) {:?}, runs {:?}, item row {:?}, centering {:?}",
        art.class,
        card.window,
        card.variant,
        quads.plate,
        quads.cursor,
        quads.icon,
        quads.digits,
        quads.glyphs,
        art.setup_paf,
        art.entry_paf,
        layout.slide,
        card.clock(),
        resolved_slots,
        layout
            .runs
            .iter()
            .map(|run| (run.object, run.width, run.page.extent))
            .collect::<Vec<_>>(),
        layout.item_row,
        layout.centering,
    ));
    Ok(quads)
}

/// A map id and a packet of that map's name RMF.
pub(crate) type MapNameKey = (u32, u16);
pub(crate) type MapNameResult =
    Result<std::sync::Arc<lycoris_engine::message::MessageAsset>, String>;

/// Only owned requests/results cross threads; the non-Send source is opened
/// and kept on the loader thread. Drawing never reads or decodes assets.
pub struct MapNamePackets {
    requests: std::sync::mpsc::SyncSender<MapNameKey>,
    results: std::sync::Mutex<std::sync::mpsc::Receiver<(MapNameKey, MapNameResult)>>,
    cache: std::sync::Mutex<std::collections::BTreeMap<MapNameKey, Option<MapNameResult>>>,
}

/// One packet of a map's slot-6 name RMF, reading only the archive's slot
/// table and that block.
pub(crate) fn load_map_name_packet(
    source: &dyn AssetSource,
    build: GameBuild,
    map: u32,
    packet: u16,
) -> io::Result<std::sync::Arc<lycoris_engine::message::MessageAsset>> {
    let container = lycoris_assets::map_archive::PreparedMapArchive::read_attachment_in_session(
        source,
        map,
        6,
        MAX_OVERLAY_ASSET_BYTES,
        MAX_OVERLAY_ASSET_BYTES,
    )?
    .ok_or_else(|| io::Error::other("map-name archive missing"))?
    .ok_or_else(|| io::Error::other("map-name RMF attachment missing"))?;
    let asset = lycoris_session_assets::message_asset_from_rmf(&container, packet, build)?
        .ok_or_else(|| io::Error::other("map-name packet missing"))?;
    Ok(std::sync::Arc::new(asset))
}

/// Starts a thread that opens the game at `path` once and answers each
/// requested name packet in request order. Both channels hold `queue`
/// entries; the thread ends when the request sender is dropped.
pub(crate) fn spawn_map_name_reader(
    path: std::path::PathBuf,
    build: GameBuild,
    queue: usize,
) -> (
    std::sync::mpsc::SyncSender<MapNameKey>,
    std::sync::mpsc::Receiver<(MapNameKey, MapNameResult)>,
) {
    spawn_source_reader(path, queue, move |source, key: &MapNameKey| {
        load_map_name_packet(source, build, key.0, key.1)
    })
}

/// Starts a thread that opens the game at `path` once and answers each
/// request in request order with `answer`, which runs on that thread. Both
/// channels hold `queue` entries; the thread ends when the request sender is
/// dropped.
pub(crate) fn spawn_source_reader<R, T>(
    path: std::path::PathBuf,
    queue: usize,
    mut answer: impl FnMut(&dyn AssetSource, &R) -> io::Result<T> + Send + 'static,
) -> (
    std::sync::mpsc::SyncSender<R>,
    std::sync::mpsc::Receiver<(R, Result<T, String>)>,
)
where
    R: Send + 'static,
    T: Send + 'static,
{
    let (requests, receive) = std::sync::mpsc::sync_channel::<R>(queue);
    let (send, results) = std::sync::mpsc::sync_channel(queue);
    std::thread::spawn(move || {
        let source = lycoris_formats::source::open_source(
            &path,
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )
        .map_err(|error| error.to_string());
        while let Ok(request) = receive.recv() {
            let result = match source.as_ref() {
                Ok(source) => answer(source.as_ref(), &request).map_err(|error| error.to_string()),
                Err(error) => Err(error.clone()),
            };
            if send.send((request, result)).is_err() {
                break;
            }
        }
    });
    (requests, results)
}

impl MapNamePackets {
    pub fn new(path: std::path::PathBuf, build: GameBuild) -> Self {
        let (requests, results) = spawn_map_name_reader(path, build, 32);
        Self {
            requests,
            results: std::sync::Mutex::new(results),
            cache: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        }
    }

    /// None means an asynchronous load is pending, not a missing packet.
    pub fn packet(
        &self,
        map: u32,
        packet: u16,
    ) -> io::Result<Option<std::sync::Arc<lycoris_engine::message::MessageAsset>>> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| io::Error::other("map-name cache poisoned"))?;
        let results = self
            .results
            .lock()
            .map_err(|_| io::Error::other("map-name results poisoned"))?;
        while let Ok((key, result)) = results.try_recv() {
            cache.insert(key, Some(result));
        }
        let key = (map, packet);
        if !cache.contains_key(&key) {
            if cache.len() >= 32 {
                cache.retain(|_, result| result.is_none());
            }
            match self.requests.try_send(key) {
                Ok(()) => {
                    cache.insert(key, None);
                }
                Err(std::sync::mpsc::TrySendError::Full(_)) => return Ok(None),
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    return Err(io::Error::other("map-name loader stopped"));
                }
            }
        }
        match cache.get(&key).and_then(Option::as_ref) {
            Some(Ok(raw)) => Ok(Some(raw.clone())),
            Some(Err(error)) => Err(io::Error::other(error.clone())),
            None => Ok(None),
        }
    }
}

fn map_name_text_style(build: GameBuild) -> (PageStyle, i32) {
    use lycoris_engine::message::layout::Dimensions;
    let (dimensions, y_offset) = match build {
        GameBuild::Japan => (Dimensions::DIALOGUE_JAPANESE, -2),
        _ => (Dimensions::DIALOGUE_2005, -6),
    };
    (
        PageStyle {
            dimensions,
            colour: lycoris_engine::message::window_camp::name_plate::TEXT_COLOUR,
            speed: 0,
            ..PageStyle::default()
        },
        y_offset,
    )
}

/// What a window-5 plate's text is laid from: a packet of a message-data slot
/// or a speaker's name, which is how a talk's name command routed to window 5
/// reaches the same plate.
#[derive(Debug, Clone, Copy)]
pub enum MapNameRun<'a> {
    /// The raw RMF packet the snapshot's `packet` names.
    Packet(&'a [u8]),
    /// The speaker's name glyph ids.
    Words(&'a [u16]),
}

/// The words of a personal name as the name plate reads them: up to the
/// first zero.
#[must_use]
pub fn map_name_words(name: &[u16; 16]) -> &[u16] {
    &name[..name
        .iter()
        .position(|word| *word == 0)
        .unwrap_or(name.len())]
}

fn lay_map_name_run(
    font: &Font,
    style: PageStyle,
    packet: u16,
    run: MapNameRun<'_>,
) -> io::Result<LaidPage> {
    use lycoris_engine::message::{MessagePacket, layout::SpacingTable};
    let metrics = SpacingTable::new(font);
    match run {
        MapNameRun::Packet(raw) => {
            let packet = MessagePacket::parse(usize::from(packet), raw, style, MAX_TOKENS)?;
            Ok(packet.simple_page_with_style([0, 0], style, &metrics))
        }
        MapNameRun::Words(words) => lay_words(words, style, &metrics),
    }
}

/// The anonymous name: three Shift-JIS 81 48 marks. `None` when the font has
/// no entry for them.
fn lay_map_name_marks(font: &Font, style: PageStyle) -> io::Result<Option<LaidPage>> {
    let Some(word) = font.glyph_for_shift_jis(0x4881) else {
        return Ok(None);
    };
    let metrics = lycoris_engine::message::layout::SpacingTable::new(font);
    lay_words(&[word; 3], style, &metrics).map(Some)
}

pub fn draw_map_name_text(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raw: &[u8],
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    snapshot: &lycoris_engine::message::window_camp::MapNameSnapshot,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
) -> io::Result<usize> {
    draw_map_name_run(
        items,
        images,
        font,
        MapNameRun::Packet(raw),
        local_tiles,
        snapshot,
        raster,
    )
}

/// One window-5 plate's glyph run and its shadows, from a packet or from a
/// speaker's name, with the alphas the primitive's `Process` left.
pub fn draw_map_name_run(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    run: MapNameRun<'_>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    snapshot: &lycoris_engine::message::window_camp::MapNameSnapshot,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
) -> io::Result<usize> {
    draw_map_name_run_with_drops(items, images, font, run, local_tiles, snapshot, 0, raster)
}

pub(crate) fn draw_map_name_run_with_drops(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    run: MapNameRun<'_>,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    snapshot: &lycoris_engine::message::window_camp::MapNameSnapshot,
    dropped: u32,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
) -> io::Result<usize> {
    use lycoris_engine::message::layout::DrawKind;
    use lycoris_engine::message::window_camp::name_plate as plate;
    let (style, y_offset) = map_name_text_style(font.build());
    let named = lay_map_name_run(font, style, snapshot.packet, run)?;
    // The name itself is measured before the anonymous marks replace its
    // sprites; a name with no sprite returns before either.
    let (_, name_width) = map_name_glyph_span(&named);
    let mut page = if snapshot.text.anonymous {
        let any = named
            .revealed_glyphs(named.drawn)
            .any(|glyph| glyph.kind == DrawKind::Glyph);
        match lay_map_name_marks(font, style)? {
            Some(marks) if any => marks,
            _ => return Ok(0),
        }
    } else {
        named
    };

    if dropped != 0 {
        for glyph in page.lines.iter_mut().flat_map(|line| &mut line.glyphs) {
            if glyph.draw_index < 32 && dropped & (1 << glyph.draw_index) != 0 {
                glyph.dropped = true;
            }
        }
    }
    let (first, own_width) = map_name_glyph_span(&page);
    let width = if snapshot.text.anonymous {
        name_width
    } else {
        own_width
    };
    let offset = [
        i32::from(snapshot.x) + if snapshot.mirror { -20 - width } else { 20 } - first[0],
        i32::from(snapshot.y) + y_offset - first[1],
    ];
    let slots = page_slots(&page, page.drawn, plate::TEXT_CLUT_BANK);
    let (atlases, uploads) = build_atlases(
        font,
        local_tiles,
        &slots,
        PAGE_FIRST_KEY + 0x0020_0000,
        raster,
    )?;
    images.extend(uploads);
    let mut missing = Vec::new();
    let glyphs = text_layout::page_quads_in_bank(
        &page,
        &atlases,
        page.drawn,
        plate::TEXT_CLUT_BANK,
        &mut missing,
    )?;
    let alpha = snapshot.text_alpha().clamp(0.0, 128.0) as u32;
    // The shadow sprites take 0.4 of the glyph alpha, truncated on the EE;
    // the primitive publishes the byte it wrote.
    let shadow_alpha = u32::from(snapshot.shadow_alpha);
    for (index, glyph) in glyphs.iter().enumerate() {
        let mut rect = glyph.rect;
        rect.x += offset[0];
        rect.y += offset[1];
        let mut shadow = rect;
        shadow.x += 2;
        shadow.y += 2;
        items.push(overlay::glyph_quad_at(
            shadow,
            shadow_alpha << 24,
            glyph.texture,
            plate::PRIORITY.1,
            CARD_FIRST_SEQUENCE + 0x5000 + index as u32 * 2,
        ));
        items.push(overlay::glyph_quad_at(
            rect,
            (alpha << 24) | plate::TEXT_COLOUR,
            glyph.texture,
            plate::PRIORITY.1,
            CARD_FIRST_SEQUENCE + 0x5001 + index as u32 * 2,
        ));
    }
    Ok(glyphs.len())
}

/// Primitive span: spaces advance the pen but do not create sprites.
fn map_name_glyph_span(page: &lycoris_engine::message::layout::LaidPage) -> ([i32; 2], i32) {
    use lycoris_engine::message::layout::DrawKind;
    let mut rects = page
        .revealed_glyphs(page.drawn)
        .filter(|glyph| glyph.kind == DrawKind::Glyph)
        .map(text_layout::glyph_rect);
    let Some(first) = rects.next() else {
        return ([0, 0], 0);
    };
    let last = rects.last().unwrap_or(first);
    ([first.x, first.y], last.x + last.width - first.x)
}

pub fn map_name_full_width(font: &Font, raw: &[u8], packet: u16) -> io::Result<i32> {
    map_name_run_full_width(font, MapNameRun::Packet(raw), packet)
}

/// The map-name plate's width: a name whose width plus 60 passes 256
/// stretches the plate to that. The name itself is measured, also when the
/// anonymous marks replace it.
pub fn map_name_run_full_width(font: &Font, run: MapNameRun<'_>, packet: u16) -> io::Result<i32> {
    let (style, _) = map_name_text_style(font.build());
    let page = lay_map_name_run(font, style, packet, run)?;
    Ok(map_name_glyph_span(&page).1.saturating_add(60).max(256))
}

pub fn draw_map_name_plate(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    snapshot: &lycoris_engine::message::window_camp::MapNameSnapshot,
    full_width: i32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    use lycoris_engine::message::window_camp::name_plate as plate;
    if snapshot.width <= 0 {
        return Ok(0);
    }
    let (tcc, tfx, selector, psm) = plate::TEXTURE_PAGE;
    let four_bit = lycoris_formats::paf::is_four_bit_psm(psm);
    let binding = paf::PageBinding {
        psm,
        tcc,
        tfx,
        four_bit,
        clut_block: 0,
        csa: selector,
        nibble: match psm {
            paf::PSMT4HL => Some(paf::Nibble::Low),
            paf::PSMT4HH => Some(paf::Nibble::High),
            _ => None,
        },
    };
    let rgba = page
        .plate_page
        .rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    let key = CampCardPage::page_key(plate::TEXTURE_SLOT, &binding);
    if !images.iter().any(|held| held.key == key) {
        images.push(OverlayImage::new(key, &rgba)?);
    }

    let x = i32::from(snapshot.x) - if snapshot.mirror { full_width } else { 0 };
    let placed = sprites::plane_sprite(
        [i16::try_from(x).unwrap_or(i16::MIN), snapshot.y],
        [0, 0],
        [
            u16::try_from(snapshot.width.saturating_mul(full_width) / plate::FULL_WIDTH)
                .unwrap_or(0),
            u16::try_from(plate::HEIGHT).unwrap_or(0),
        ],
        [1.0, 1.0],
    );
    let uv = sprites::page_uv(
        [0, 193],
        [
            u16::try_from(snapshot.width).unwrap_or(0),
            u16::try_from(plate::HEIGHT).unwrap_or(0),
        ],
        rgba.dimensions,
    )?;
    let [left, right] = snapshot.plate_alpha;
    let corner = |alpha: u8| (u32::from(alpha) << 24) | 0x0080_8080;
    let mut quad = overlay::plane_quad(
        placed.rect,
        [corner(left), corner(right), corner(left), corner(right)],
        Some(TextureRef { key, uv }),
        plate::PRIORITY.0,
        CARD_FIRST_SEQUENCE + 0x4000,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    diagnostics.push(format!(
        "[overlay.map-name-plate] map {} phase {:?} width {} position ({}, {}) packet {}",
        snapshot.map, snapshot.phase, snapshot.width, x, snapshot.y, snapshot.packet,
    ));
    Ok(1)
}

/// Resolve a source camp sprite's texture page with the same binding as its plate.
pub(crate) fn camp_page_reference(
    page: &CampCardPage,
    word: paf::TexturePage,
    images: &mut Vec<OverlayImage>,
) -> io::Result<paf_draw::PageRef> {
    let slot = word.texture_slot(CAMP_SEQUENCE_PAGE_BASE, FALLBACK_TEXTURE_SLOT as u16);
    let (source, named) = page.page_for(slot);
    let binding = word.binding(paf::PSMT8H);
    let key = CampCardPage::page_key(named, &binding);
    let dimensions = page
        .texture_cache
        .publish(images, key, source, &binding)
        .map_err(|error| other(format!("camp page {slot} binding {binding:?}: {error}")))?;
    Ok(paf_draw::PageRef { key, dimensions })
}

/// Preserve source PAF Z ordering between the party manager's overlapping
/// constituent windows. Other camp owners retain their existing overlay band.
pub(crate) fn camp_priority(
    card: &law::CampCardState,
    primitive: &CardPrimitive,
    fallback: u16,
) -> u16 {
    if matches!(card.window, 13 | 20) {
        primitive.depth.saturating_sub(950).min(u32::from(u16::MAX)) as u16
    } else {
        fallback
    }
}

#[cfg(test)]
#[path = "../tests/unit/item_window_draw/tests.rs"]
mod tests;

#[allow(clippy::too_many_arguments)]
pub fn draw_item_select(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &lycoris_engine::message::item_select_window::ItemSelectSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    cursor_owner: Option<&lycoris_engine::message::window::WindowCursor>,
) -> io::Result<()> {
    draw_item_select_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        widescreen,
        diagnostics,
        cursor_owner,
        None,
    )
}

/// [`draw_item_select`] with the text pool's answers for window 7's
/// messages (`field_text`): a message the pool refused is left out and its
/// dropped glyphs have no sprite.
#[allow(clippy::too_many_arguments)]
pub fn draw_item_select_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &lycoris_engine::message::item_select_window::ItemSelectSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    cursor_owner: Option<&lycoris_engine::message::window::WindowCursor>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    use lycoris_engine::message::item_select_window::{
        ItemSelectFocus, ItemSelectKind, ItemSelectPhase,
    };
    let pool = |key: FieldWindowKey, object: usize| {
        text.and_then(|text| text.find(key, u8::try_from(object).ok()?))
    };
    let cursor = cursor_owner.map(|owner| &owner.cursor);
    if matches!(
        state.phase,
        ItemSelectPhase::WaitingParameter | ItemSelectPhase::Finished
    ) {
        return Ok(());
    }
    let shop = state.kind == ItemSelectKind::Shop;
    let setup_id = if shop {
        if state.subtype == 9 { 106 } else { 70 }
    } else if matches!(state.subtype, 1 | 3 | 5) {
        22
    } else {
        10
    };
    let entry_id = if shop { 72 } else { 12 };
    let exit_id = if shop { 74 } else { 14 };
    let clock = if matches!(
        state.phase,
        ItemSelectPhase::Active | ItemSelectPhase::Decided
    ) {
        f32::MAX
    } else {
        state.phase_clock()
    };
    let exiting = state.phase == ItemSelectPhase::Exiting;
    // The list's windows (its panels, bag count and money too): a frame-out
    // stops each entry where it stood and the exit plays on from there.
    let (entry_clock, exit_clock) = if exiting {
        (state.exit_entry(), Some(clock))
    } else {
        (clock, None)
    };
    let revise = |id: u16| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let Some(base) = page.member(revise(setup_id)) else {
        return Ok(());
    };
    // The list's pool: its entry, then the last scroll end's settle and a
    // playing row scroll, then its exit.
    let mut setup = base.clone();
    let mut replay = |id: u16, at: f32| {
        if let Some(animation) = page.member(revise(id)) {
            replay_paf_animation(&mut setup, animation, at);
        }
    };
    // The shop list deleted by its Circle plays its own exit; once that ends
    // it no longer draws while the other windows wait for the frame-out.
    let list_shown = state.list_shown();
    let (list_entry, list_exit) = match state.list_exit() {
        Some((exit, entry)) => (entry, Some(exit)),
        None => (entry_clock, exit_clock),
    };
    replay(entry_id, list_entry);
    let exit_settle = state.exit_settle_clock();
    if let Some([_, _, settle]) = state.scroll_pafs() {
        if let Some(at) = state
            .scroll_settle_clock()
            .filter(|_| exit_settle.is_none())
        {
            replay(settle, at);
        }
        if state.scroll_paf != 0 {
            replay(state.scroll_paf, state.scroll_clock());
        }
    }
    if let Some(at) = list_exit {
        replay(exit_id, at);
    }
    // A held scroll's settle plays once the exit has ended.
    if let (Some([_, _, settle]), Some(at)) = (state.scroll_pafs(), exit_settle) {
        replay(settle, at);
    }
    let prims = primitives(&setup);
    let shift = page.setup_offset(revise(setup_id), widescreen);
    let mut seq = CARD_FIRST_SEQUENCE + 0x10000;
    let mut runs = Vec::<CardRun>::new();
    // Only the two frame layers and heading rule are static artwork. The
    // remaining authored slots belong to icons, messages, numbers and cursors.
    for object in [1, 2, if shop { 66 } else { 39 }]
        .into_iter()
        .filter(|_| list_shown)
    {
        draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
    }
    if list_shown && let Some(hand) = state.scroll_hand.as_ref() {
        let first = if state.scroll_hand_reset { 20 } else { 11 };
        draw_list_scroll_hand(items, images, page, &setup, 1, first, hand, shift, &mut seq)?;
    }
    let headings: Vec<(usize, u16)> = if !list_shown {
        Vec::new()
    } else if shop {
        vec![
            (67, if state.subtype == 9 { 61 } else { 58 }),
            (68, 59),
            (69, 60),
        ]
    } else {
        vec![(
            40,
            [9, 10, 7, 8, 11, 12, 13, 6]
                .get(usize::from(state.subtype))
                .copied()
                .unwrap_or(6),
        )]
    };
    for (object, packet) in headings {
        select_asset_run_pooled(
            &mut runs,
            font,
            &prims,
            object,
            page.packet_asset(packet),
            shift,
            None,
            pool(FieldWindowKey::ItemList, object),
        )?;
    }
    // While a scroll waits the rows keep the old top; a row scroll's arriving
    // row is a ninth row on objects 20 (name), 11 (icon), 38 and 47 (numbers),
    // 56 (equipped badge) and 65 (marker). Only the scroll fades those in: the
    // setup and the settle leave them transparent, so at rest none is drawn.
    let top = state.scroll_from.unwrap_or(state.first);
    let incoming = state
        .scroll_row()
        .and_then(|index| state.rows.get(index))
        .filter(|item| item.item != 0)
        .map(|item| (8usize, item));
    for (row, item) in state
        .rows
        .iter()
        .skip(top)
        .take(if list_shown { 8 } else { 0 })
        .enumerate()
        .chain(incoming.filter(|_| list_shown))
    {
        let object = 12 + row;
        let name_pool = pool(FieldWindowKey::ItemList, object);
        // The present's arriving count keeps its template colour and hides
        // a zero for the gramophone.
        let arriving = row == 8;
        if item.item == 0 {
            // The label is the screen row's label word (0x19 for type 6's
            // stop entry).
            select_asset_run_pooled(
                &mut runs,
                font,
                &prims,
                object,
                page.packet_asset(25),
                shift,
                None,
                name_pool,
            )?;
        } else {
            if let Some(primitive) = prims.get(object - 1)
                && name_pool.is_none_or(CampMsgText::shown)
            {
                let style = camp_text_style(primitive.scale);
                let mut laid = lay_words_dropping(
                    &page.item_names.words(item.item),
                    style,
                    &lycoris_engine::message::layout::SpacingTable::new(font),
                    &name_pool.map(CampMsgText::dropped_set).unwrap_or_default(),
                )?;
                let origin = [
                    i32::from(primitive.position[0]),
                    i32::from(primitive.position[1]),
                ];
                let delta = law::reflect_sprite_shift(&laid, origin, law::MSG_ALIGN_OFFSET_X);
                lycoris_engine::message::window::translate_page(
                    &mut laid,
                    [
                        delta[0] + i32::from(shift[0]),
                        delta[1] + i32::from(shift[1]),
                    ],
                );
                runs.push(CardRun {
                    local_tiles: None,
                    object: object as u8,
                    priority: select_priority(primitive),
                    width: laid.extent[0],
                    page: laid,
                    colour: if item.enabled {
                        primitive.colour
                    } else {
                        0x8028_2828
                    },
                });
            }
            if let (Some(primitive), Some(icon)) = (prims.get(row + 2), page.icons.icon(item.item))
            {
                draw_select_icon(items, images, page, primitive, icon, shift, &mut seq)?;
            }
            if let Some(primitive) = prims.get(29 + row).filter(|_| {
                !(arriving && !shop && item.count == 0 && state.kind == ItemSelectKind::Gramophone)
            }) {
                // The count's colour is 0x80000000, or 0x80282828 for a row
                // that cannot be received.
                let mut primitive = *primitive;
                if shop || !arriving {
                    primitive.colour = number_colour(primitive.colour, row_number_colour(item));
                }
                let primitive = &primitive;
                draw_select_number(
                    items,
                    images,
                    page,
                    primitive,
                    if shop {
                        i64::from(item.price)
                    } else {
                        i64::from(item.count)
                    },
                    if shop { 8 } else { 2 },
                    shift,
                    &mut seq,
                )?;
            }
            if shop && let Some(primitive) = prims.get(38 + row) {
                let primitive = &CardPrimitive {
                    colour: number_colour(primitive.colour, row_number_colour(item)),
                    ..*primitive
                };
                draw_select_number(
                    items,
                    images,
                    page,
                    primitive,
                    i64::from(if state.subtype == 9 {
                        u16::from(item.count)
                    } else {
                        item.owned
                    }),
                    2,
                    shift,
                    &mut seq,
                )?;
            }

            if shop && shop_equipped_badge(state.subtype, item) {
                draw_select_primitive(items, images, page, &setup, 48 + row, shift, &mut seq)?;
            }
            if shop && item.owned_marker {
                draw_select_primitive(items, images, page, &setup, 57 + row, shift, &mut seq)?;
            }
        }
    }
    // A deleted list keeps the cursor's point through its exit, until it is
    // destroyed; then only the hand is left.
    let point_kept = !cursor.is_some_and(|c| c.hand.alone());
    if list_shown
        && point_kept
        && !state.rows.is_empty()
        && state.focus == ItemSelectFocus::List
        && state.detail.is_none()
    {
        let row = state.cursor.saturating_sub(state.first).min(7);

        if let Some(target) = prims.get(20 + row) {
            draw_select_cursor(items, images, page, target, shift, &mut seq, cursor, true)?;
        }
    }
    if let Some(line) = cursor_owner.and_then(|owner| owner.held_list_line)
        && let Some(target) = prims.get(20 + line.visible_row)
    {
        // The held parent underline is a separate window; drawing it
        // must not duplicate the feather/orbit now owned by the child.
        draw_select_line(items, images, page, target, shift, &mut seq, line.clock())?;
    }
    let info_id = if shop { 82 } else { 30 };
    // After an R1 the live panel replays its own entry, and the replaced one
    // plays its exit.
    // Each window the frame-out deleted is destroyed once its own exit ends.
    let gone = |exit: u16, at: f32| {
        page.member(revise(exit))
            .is_some_and(|member| at >= f32::from(member.duration))
    };
    let panel_paf = |setup: u16,
                     entry: u16,
                     exit: u16,
                     panel: Option<item_select::ShopPanel>,
                     leaving: bool| {
        if !leaving && exiting && gone(exit, clock) {
            return None;
        }
        let base = page.member(revise(setup))?;
        Some(match panel {
            None => animated_setup_from(
                page,
                base,
                revise(entry),
                revise(exit),
                entry_clock,
                exit_clock,
            ),
            Some(panel) if leaving => {
                let mut composed = base.clone();
                if let Some(animation) = page.member(revise(entry)) {
                    replay_paf_animation(&mut composed, animation, panel.entry());
                }
                if let Some(animation) = page.member(revise(exit)) {
                    replay_paf_animation(&mut composed, animation, panel.clock());
                }
                composed
            }
            Some(panel) => {
                let mut composed = base.clone();
                if let Some(animation) = page.member(revise(entry)) {
                    replay_paf_animation(&mut composed, animation, panel.clock());
                }
                if exiting && let Some(animation) = page.member(revise(exit)) {
                    replay_paf_animation(&mut composed, animation, clock);
                }
                composed
            }
        })
    };
    let live = if shop { state.panel } else { None };
    let mut infos = Vec::new();
    if !live.is_some_and(|panel| panel.param)
        && let Some(info) = panel_paf(info_id, info_id + 2, info_id + 4, live, false)
    {
        infos.push(info);
    }
    if let Some(leaving) = state.panel_exit.filter(|panel| shop && !panel.param)
        && let Some(info) = panel_paf(info_id, info_id + 2, info_id + 4, Some(leaving), true)
    {
        infos.push(info);
    }
    let mut params = Vec::new();
    if let Some(panel) = live.filter(|panel| panel.param)
        && let Some(param) = panel_paf(
            item_select::SHOP_PARAM_SETUP,
            item_select::SHOP_PARAM_ENTRY,
            item_select::SHOP_PARAM_EXIT,
            Some(panel),
            false,
        )
    {
        params.push(param);
    }
    if let Some(leaving) = state.panel_exit.filter(|panel| shop && panel.param)
        && let Some(param) = panel_paf(
            item_select::SHOP_PARAM_SETUP,
            item_select::SHOP_PARAM_ENTRY,
            item_select::SHOP_PARAM_EXIT,
            Some(leaving),
            true,
        )
    {
        params.push(param);
    }
    let param_shift = page.setup_offset(revise(item_select::SHOP_PARAM_SETUP), widescreen);
    for param in &params {
        draw_shop_param(
            items,
            images,
            page,
            param,
            state.param_numbers(),
            param_shift,
            &mut seq,
            &mut runs,
            font,
            text,
        )?;
    }
    for info in infos {
        let info_prims = primitives(&info);
        let info_shift = page.setup_offset(revise(info_id), widescreen);
        for object in [1, 2] {
            draw_select_primitive(items, images, page, &info, object, info_shift, &mut seq)?;
        }
        if let Some(row) = state.rows.get(state.cursor) {
            let bytes = if row.item == 0 {
                page.packet(26)
            } else {
                page.item_descriptions.packet(row.item)
            };
            let before = runs.len();
            select_packet_run_pooled(
                &mut runs,
                font,
                &info_prims,
                3,
                bytes,
                info_shift,
                Some(28),
                pool(FieldWindowKey::ItemSInfo, 3),
            )?;
            if runs.len() != before {
                runs[before].local_tiles = if row.item == 0 {
                    page.packet_asset(26)
                        .and_then(|asset| asset.local_tiles.clone())
                } else {
                    page.item_descriptions.local_tiles_arc()
                };
            }
        }
    }

    // The bag count window: objects 1..3 are artwork, object 4 shows the
    // current character's normal inventory slots out of 200.
    if shop
        && !(exiting && gone(item_select::SHOP_BAG_COUNT_EXIT, clock))
        && let Some(bag) = page.member(revise(item_select::SHOP_BAG_COUNT_SETUP))
    {
        let bag = animated_setup_from(
            page,
            bag,
            revise(item_select::SHOP_BAG_COUNT_ENTRY),
            revise(item_select::SHOP_BAG_COUNT_EXIT),
            entry_clock,
            exit_clock,
        );
        let bag_shift = page.setup_offset(revise(item_select::SHOP_BAG_COUNT_SETUP), widescreen);
        for object in [1, 2, 3] {
            draw_select_primitive(items, images, page, &bag, object, bag_shift, &mut seq)?;
        }
        if let (Some(count), Some(primitive)) = (state.carried_count, primitives(&bag).get(3)) {
            draw_select_number_with(
                items,
                images,
                page,
                primitive,
                i64::from(count),
                3,
                Some(lycoris_engine::inventory::NORMAL_BANK_CAPACITY as i64),
                bag_shift,
                &mut seq,
            )?;
        }
    }
    if shop
        && !(exiting && gone(134, clock))
        && let Some(money) = page.member(revise(130))
    {
        let money = animated_setup_from(
            page,
            money,
            revise(132),
            revise(134),
            entry_clock,
            exit_clock,
        );
        let money_shift = page.setup_offset(revise(130), widescreen);
        for object in [1, 2, 4] {
            draw_select_primitive(items, images, page, &money, object, money_shift, &mut seq)?;
        }
        if let Some(primitive) = primitives(&money).get(2) {
            draw_select_number(
                items,
                images,
                page,
                primitive,
                state.money_shown,
                8,
                money_shift,
                &mut seq,
            )?;
        }
    }
    let modal_clock = state.focus_clock();
    // A live ask's entry clock, or a deleted one's stopped entry and its exit.
    let modal_clocks = |departing: bool| {
        if departing {
            (
                state
                    .outgoing_values
                    .map_or(f32::MAX, |values| values.entry()),
                Some(state.outgoing_focus_clock()),
            )
        } else {
            // The frame-out deletes the live ask too.
            (modal_clock, exiting.then_some(clock))
        }
    };
    // Opening copies the selected price object's anchor once. The count card
    // does not inherit later movement of the list during a window exit.
    let quantity_targets = if shop {
        page.member(revise(setup_id)).map(|base| {
            primitives(&animated_setup(
                page,
                base,
                revise(entry_id),
                revise(exit_id),
                f32::MAX,
                false,
            ))
        })
    } else {
        None
    };
    // The departing card owns its values: inventory/money may already have
    // changed, or the list may have moved to another row while the exit runs.
    for departing in [false, true] {
        let outgoing = state.outgoing_values;
        let quantity_visible = if departing {
            outgoing.is_some_and(|values| values.closing_quantity)
        } else {
            shop && matches!(
                state.focus,
                ItemSelectFocus::Quantity | ItemSelectFocus::Confirm
            )
        };
        if !quantity_visible {
            continue;
        }
        // The count card's entry runs on under the price ask; deleted, its
        // exit plays on from where the entry stood.
        let (quantity_entry, quantity_exit) = if departing {
            (
                outgoing.map_or(f32::MAX, |values| values.quantity_entry()),
                Some(state.outgoing_focus_clock()),
            )
        } else {
            // The frame-out deletes the live count card too.
            (state.quantity_clock(), exiting.then_some(clock))
        };
        let (visible_row, quantity_value, unit_price, money_value, tens) = if departing {
            let values = outgoing.expect("departing quantity has retained values");
            (
                values.visible_row,
                values.quantity,
                values.unit_price,
                values.money,
                values.tens,
            )
        } else {
            (
                state.cursor.saturating_sub(state.first).min(7),
                state.quantity,
                state.rows.get(state.cursor).map_or(0, |row| row.price),
                state.money,
                state.quantity_tens,
            )
        };
        // The departing card keeps its digit, but no count PAF replays on it.
        let count =
            (!departing && state.count_paf != 0).then(|| (state.count_paf, state.count_clock()));
        if !quantity_exit.is_some_and(|at| gone(116, at))
            && let Some(quantity) = page.member(revise(110))
        {
            let mut quantity = animated_setup_from(
                page,
                quantity,
                revise(112),
                revise(116),
                quantity_entry,
                quantity_exit,
            );
            // The PAF animations move the live objects: the Left PAF's offset
            // stays while the cursor is on the tens point, Right undoes it,
            // and the Up/Down nudges net to zero on top of either.
            let playing = count.map(|(paf, _)| paf);
            if tens || playing == Some(item_select::COUNT_RIGHT_PAF) {
                let clock = match count {
                    Some((item_select::COUNT_LEFT_PAF, clock)) => clock,
                    _ => f32::MAX,
                };
                if let Some(left) = page.member(revise(item_select::COUNT_LEFT_PAF)) {
                    replay_paf_animation(&mut quantity, left, clock);
                }
            }
            if let Some((paf, clock)) = count.filter(|(paf, _)| *paf != item_select::COUNT_LEFT_PAF)
                && let Some(animation) = page.member(revise(paf))
            {
                replay_paf_animation(&mut quantity, animation, clock);
            }
            if let Some(target) = quantity_targets
                .as_ref()
                .and_then(|targets| targets.get(29 + visible_row))
            {
                let anchor = [target.position[0] + shift[0], target.position[1] + shift[1]];
                for object in [1, 2] {
                    draw_select_quarter_turn_primitive(
                        items, images, page, &quantity, object, anchor, &mut seq,
                    )?;
                }
                if let Some(p) = primitives(&quantity).get(2) {
                    draw_select_number(
                        items,
                        images,
                        page,
                        p,
                        i64::from(quantity_value),
                        2,
                        anchor,
                        &mut seq,
                    )?;
                }

                if !departing
                    && point_kept
                    && state.focus == ItemSelectFocus::Quantity
                    && let Some(target) = primitives(&quantity).get(3)
                {
                    draw_select_cursor(
                        items, images, page, target, anchor, &mut seq, cursor, false,
                    )?;
                }
            }
        }
        if !quantity_exit.is_some_and(|at| gone(154, at))
            && let Some(subtotal) = page.member(revise(150))
        {
            let subtotal = animated_setup_from(
                page,
                subtotal,
                revise(152),
                revise(154),
                quantity_entry,
                quantity_exit,
            );
            let subtotal_prims = primitives(&subtotal);
            let offset = page.setup_offset(revise(150), widescreen);
            for object in [1, 2, 4, 7] {
                draw_select_primitive(items, images, page, &subtotal, object, offset, &mut seq)?;
            }
            for (object, packet) in [(5, 21), (8, 22)] {
                select_asset_run_pooled(
                    &mut runs,
                    font,
                    &subtotal_prims,
                    object,
                    page.packet_asset(packet),
                    offset,
                    None,
                    pool(FieldWindowKey::ShopSubTotal, object),
                )?;
            }
            let total = i64::from(unit_price) * i64::from(quantity_value);
            let remaining = if state.subtype == 8 {
                money_value - total
            } else {
                (money_value + total).min(99_999_999)
            };
            for (object, value) in [(3, total), (6, remaining)] {
                if let Some(p) = subtotal_prims.get(object - 1) {
                    draw_select_number(items, images, page, p, value, 8, offset, &mut seq)?;
                }
            }
        }
    }
    for departing in [false, true] {
        let focus = if departing {
            state.outgoing_focus
        } else {
            Some(state.focus)
        };
        if !matches!(
            focus,
            Some(ItemSelectFocus::Confirm | ItemSelectFocus::Leave)
        ) {
            continue;
        }
        let leave = focus == Some(ItemSelectFocus::Leave);
        let id = if leave {
            48
        } else if shop {
            94
        } else {
            42
        };
        let (entry_clock, exit_clock) = modal_clocks(departing);
        if !exit_clock.is_some_and(|at| gone(id + 4, at))
            && let Some(confirm) = page.member(revise(id))
        {
            let confirm = animated_setup_from(
                page,
                confirm,
                revise(id + 2),
                revise(id + 4),
                entry_clock,
                exit_clock,
            );
            let confirm_prims = primitives(&confirm);
            let offset = page.setup_offset(revise(id), widescreen);
            for object in [1, 2, if shop { 3 } else { 4 }] {
                draw_select_primitive(items, images, page, &confirm, object, offset, &mut seq)?;
            }
            let labels = if leave {
                // A Continue/Cancel question, not the gift confirmation's
                // packets 0/1/2.
                [(3, 14), (5, 15), (6, 16)]
            } else if shop {
                [(4, 3), (5, 4), (6, 5)]
            } else {
                [(3, 0), (5, 1), (6, 2)]
            };
            let key = if leave {
                FieldWindowKey::ItemLeaveAsk
            } else {
                FieldWindowKey::ItemAsk
            };
            for (object, packet) in labels {
                select_asset_run_pooled(
                    &mut runs,
                    font,
                    &confirm_prims,
                    object,
                    page.packet_asset(packet),
                    offset,
                    Some(28),
                    pool(key, object),
                )?;
            }
            let object = if state.confirm_yes { 7 } else { 8 };
            if !departing
                && point_kept
                && let Some(target) = confirm_prims.get(object - 1)
            {
                draw_select_cursor(items, images, page, target, offset, &mut seq, cursor, true)?;
            }
        }
    }
    for departing in [false, true] {
        if (if departing {
            state.outgoing_focus
        } else {
            Some(state.focus)
        }) != Some(ItemSelectFocus::Equip)
        {
            continue;
        }

        let (entry_clock, exit_clock) = modal_clocks(departing);
        if !exit_clock.is_some_and(|at| gone(414, at))
            && let Some(equip) = page.member(revise(410))
        {
            let equip = animated_setup_from(
                page,
                equip,
                revise(412),
                revise(414),
                entry_clock,
                exit_clock,
            );
            let equip_prims = primitives(&equip);
            let offset = page.setup_offset(revise(410), widescreen);
            for object in [1, 2, 3] {
                draw_select_primitive(items, images, page, &equip, object, offset, &mut seq)?;
            }
            for (object, packet) in [(4, 63), (5, 64), (6, 65)] {
                select_asset_run_pooled(
                    &mut runs,
                    font,
                    &equip_prims,
                    object,
                    page.packet_asset(packet),
                    offset,
                    Some(28),
                    pool(FieldWindowKey::ShopEquipAsk, object),
                )?;
            }
            let object = if state.confirm_yes { 7 } else { 8 };
            if !departing
                && point_kept
                && let Some(target) = equip_prims.get(object - 1)
            {
                draw_select_cursor(items, images, page, target, offset, &mut seq, cursor, true)?;
            }
        }
    }
    // The gift/shop warning window: PAF 350/352/354 with window objects
    // ((1,2), (2,2), (3,4)); its packet (42, or the shop's 43) goes on object
    // 3, centred. Its exit draws until the member ends.
    if let Some((packet, clock, exiting)) = state.warning() {
        use lycoris_engine::message::item_select_window::PRESENT_WARNING_PAFS;
        let [setup_id, entry_id, exit_id] = PRESENT_WARNING_PAFS;
        let exit_done = exiting
            && page
                .member(revise(exit_id))
                .is_some_and(|member| clock >= f32::from(member.duration));
        if !exit_done && let Some(base) = page.member(revise(setup_id)) {
            // Closed, its exit plays on from where its entry stood.
            let setup = animated_setup_from(
                page,
                base,
                revise(entry_id),
                revise(exit_id),
                if exiting {
                    state.warning_entry()
                } else {
                    clock
                },
                exiting.then_some(clock),
            );
            let prims = primitives(&setup);
            let offset = page.setup_offset(revise(setup_id), widescreen);
            for object in [1, 2] {
                draw_select_primitive(items, images, page, &setup, object, offset, &mut seq)?;
            }
            let before = runs.len();
            select_asset_run_pooled(
                &mut runs,
                font,
                &prims,
                3,
                page.packet_asset(packet),
                offset,
                None,
                pool(FieldWindowKey::ItemWarning, 3),
            )?;
            if let (Some(run), Some(primitive)) = (runs.get_mut(before), prims.get(2)) {
                let shift = law::change_center_shift(
                    &run.page,
                    law::MSG_ALIGN_OFFSET_X,
                    f32::from(primitive.size[0]) * primitive.scale[0],
                );
                lycoris_engine::message::window::translate_page(&mut run.page, [shift, 0]);
            }
        }
    }
    // The shop info switch window: setup 0xA0 with no entry; every object is
    // a plate, and closing plays exit 0xA4. From its first Run a change icon
    // sits at object 1's sprite, built from 0x18C and looping 0x190; it
    // leaves at once with its window.
    if let Some((switch_clock, switch_exiting)) = state.sinfo_switch() {
        let exit_id = revise(item_select::SHOP_SINFO_SWITCH_EXIT_PAF);
        let exit_done = switch_exiting
            && page
                .member(exit_id)
                .is_some_and(|member| switch_clock >= f32::from(member.duration));
        if !exit_done && let Some(base) = page.member(revise(item_select::SHOP_SINFO_SWITCH_PAF)) {
            let mut switch = base.clone();
            if switch_exiting && let Some(animation) = page.member(exit_id) {
                replay_paf_animation(&mut switch, animation, switch_clock);
            }
            let offset = page.setup_offset(revise(item_select::SHOP_SINFO_SWITCH_PAF), widescreen);
            // Object 1 only marks where the change icon goes: the PAF leaves it
            // hidden, so it draws no still copy under the moving icon.
            let authored = switch.evaluate(0.0, [0, 0]);
            for object in 1..=primitives(&switch).len() {
                if authored
                    .primitives
                    .get(object - 1)
                    .is_some_and(|primitive| primitive.hidden(paf::SEED_ATTRIBUTE))
                {
                    continue;
                }
                draw_select_primitive(items, images, page, &switch, object, offset, &mut seq)?;
            }
            let (icon_setup, icon_loop) = item_select::SHOP_SINFO_ICON_PAFS;
            if !switch_exiting
                && switch_clock > 0.0
                && let Some(anchor) = primitives(base).first()
                && let Some(setup) = page.member(revise(icon_setup))
                && let Some(loop_anim) = page.member(revise(icon_loop))
            {
                let mut icon = setup.clone();
                let period = f32::from(loop_anim.duration.max(1));
                replay_paf_animation(&mut icon, loop_anim, switch_clock.rem_euclid(period));
                let translate = [
                    anchor.position[0].saturating_add(offset[0]),
                    anchor.position[1].saturating_add(offset[1]),
                ];
                let authored = icon.evaluate(0.0, [0, 0]);
                for object in 1..=primitives(&icon).len() {
                    if authored
                        .primitives
                        .get(object - 1)
                        .is_some_and(|primitive| primitive.hidden(paf::SEED_ATTRIBUTE))
                    {
                        continue;
                    }
                    draw_select_primitive(items, images, page, &icon, object, translate, &mut seq)?;
                }
            }
        }
    }
    draw_card_runs(
        items,
        images,
        font,
        raster,
        &runs,
        PAGE_FIRST_KEY + 0x0040_0000,
        &mut seq,
    )?;
    diagnostics.push(format!("[overlay.item-select] {:?} subtype {} PAF {setup_id}/{entry_id}/{exit_id} {:?} clock {:.1}, rows {} first {} cursor {}",state.kind,state.subtype,state.phase,state.phase_clock(),state.rows.len(),state.first,state.cursor));
    Ok(())
}

/// Authored event reward overflow lists.
pub fn draw_event_item_replacement(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &lycoris_engine::message::event_item_replace::Replacement,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    owner: Option<&lycoris_engine::message::window::WindowCursor>,
) -> io::Result<()> {
    draw_event_item_replacement_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        widescreen,
        diagnostics,
        owner,
        None,
    )
}

/// [`draw_event_item_replacement`] with the text pool's answers for the
/// replacement windows' messages (`field_text`).
#[allow(clippy::too_many_arguments)]
pub fn draw_event_item_replacement_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &lycoris_engine::message::event_item_replace::Replacement,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    owner: Option<&lycoris_engine::message::window::WindowCursor>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    use lycoris_engine::message::event_item_replace::Phase;
    let pool = |key: FieldWindowKey, object: usize| {
        text.and_then(|text| text.find(key, u8::try_from(object).ok()?))
    };
    let cursor = owner.map(|owner| &owner.cursor);
    let mut seq = CARD_FIRST_SEQUENCE + 0x20000;
    let mut runs = Vec::<CardRun>::new();
    let revise = |id| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    // The lists are destroyed once their exits have ended.
    for incoming in [false, true].into_iter().filter(|_| !state.finished) {
        let id = if incoming { 446 } else { 430 };
        let (base_id, tracks) = state.list_pafs(incoming);
        let Some(base) = page.member(revise(base_id)) else {
            continue;
        };
        let mut setup = base.clone();
        for (track, clock) in tracks.into_iter().flatten() {
            if let Some(animation) = page.member(revise(track)) {
                replay_paf_animation(&mut setup, animation, clock);
            }
        }
        let scrolling = !incoming && !state.exiting && state.scroll_from.is_some();
        let prims = primitives(&setup);
        let shift = page.setup_offset(revise(id), widescreen);
        for object in [1, 2] {
            draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
        }
        if !incoming {
            draw_list_scroll_hand(
                items,
                images,
                page,
                &setup,
                1,
                11,
                &state.owned_hand,
                shift,
                &mut seq,
            )?;
        }
        let list = if incoming {
            FieldWindowKey::EvNewItemList
        } else {
            FieldWindowKey::EvMyItemList
        };
        select_asset_run_pooled(
            &mut runs,
            font,
            &prims,
            if incoming { 3 } else { 49 },
            page.packet_asset(if incoming { 67 } else { 66 }),
            shift,
            None,
            pool(list, if incoming { 3 } else { 49 }),
        )?;
        if incoming {
            select_asset_run_pooled(
                &mut runs,
                font,
                &prims,
                10,
                page.packet_asset(57),
                shift,
                None,
                pool(list, 10),
            )?;
            if !state.can_leave {
                if let Some(run) = runs.last_mut() {
                    run.colour = 0x80282828;
                }
            }
        }
        let first = if incoming {
            0
        } else {
            usize::from(state.owned_first)
        };
        let len = usize::from(if incoming {
            state.incoming_len
        } else {
            state.owned_len
        });
        for row in 0..if incoming {
            5
        } else if scrolling {
            9
        } else {
            8
        } {
            // The eight staying rows draw as usual; the entering row draws
            // with text 20, icon 11 and count 38 during PAF 438/440.
            let index = if scrolling {
                let old = usize::from(state.scroll_from.unwrap());
                if row == 8 {
                    if first > old { old + 8 } else { first }
                } else {
                    old + row
                }
            } else {
                first + row
            };
            if index >= len {
                break;
            }
            let (item, count, enabled) = if incoming {
                let (i, c) = state.incoming[index];
                (i, c, state.incoming_releasable[index])
            } else {
                let r = state.owned[index];
                (r.item, r.count, r.releasable)
            };
            let object = if incoming {
                5 + row
            } else if row == 8 {
                20
            } else {
                12 + row
            };
            let name_pool = pool(list, object);
            if let Some(p) = prims.get(object - 1)
                && name_pool.is_none_or(|name| name.shown())
            {
                let mut laid = lay_words_dropping(
                    &page.item_names.words(item),
                    camp_text_style(p.scale),
                    &lycoris_engine::message::layout::SpacingTable::new(font),
                    &name_pool.map(CampMsgText::dropped_set).unwrap_or_default(),
                )?;
                let delta = law::reflect_sprite_shift(
                    &laid,
                    [i32::from(p.position[0]), i32::from(p.position[1])],
                    law::MSG_ALIGN_OFFSET_X,
                );
                lycoris_engine::message::window::translate_page(
                    &mut laid,
                    [
                        delta[0] + i32::from(shift[0]),
                        delta[1] + i32::from(shift[1]),
                    ],
                );
                runs.push(CardRun {
                    local_tiles: None,
                    object: object as u8,
                    priority: select_priority(p),
                    width: laid.extent[0],
                    page: laid,
                    colour: if enabled {
                        p.colour
                    } else if incoming {
                        0x80050f69
                    } else {
                        0x80282828
                    },
                });
            }
            if let (Some(p), Some(icon)) = (
                prims.get(if incoming {
                    16 + row
                } else if row == 8 {
                    10
                } else {
                    2 + row
                }),
                page.icons.icon(item),
            ) {
                draw_select_icon(items, images, page, p, icon, shift, &mut seq)?;
            }
            if let Some(p) = prims.get(if incoming {
                21 + row
            } else if row == 8 {
                37
            } else {
                29 + row
            }) {
                draw_select_number(items, images, page, p, i64::from(count), 2, shift, &mut seq)?;
            }
        }
        let cursor_object = match state.phase {
            Phase::Incoming if incoming => Some(if state.incoming_cursor == state.incoming_len {
                16
            } else {
                11 + usize::from(state.incoming_cursor)
            }),
            Phase::Owned if !incoming => Some(21 + usize::from(state.owned_cursor) - first),
            _ => None,
        };
        // The deleted lists keep the cursor's point until their exits end;
        // then only the hand is left.
        if !cursor.is_some_and(|c| c.hand.alone())
            && let Some(p) = cursor_object.and_then(|o| prims.get(o - 1))
        {
            draw_select_cursor(items, images, page, p, shift, &mut seq, cursor, true)?;
        }
        if incoming
            && let Some(line) = owner.and_then(|owner| owner.held_list_line)
            && let Some(p) = prims.get(10 + line.visible_row)
        {
            draw_select_line(items, images, page, p, shift, &mut seq, line.clock())?;
        }
    }

    if let Some(base) = page.member(revise(462)) {
        let setup = animated_setup_from(
            page,
            base,
            revise(464),
            revise(466),
            state.panel_entry(),
            state.exiting.then(|| state.panel_clock()),
        );
        let prims = primitives(&setup);
        let shift = page.setup_offset(revise(462), widescreen);
        for object in [1, 2] {
            draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
        }
        let item = if state.phase == Phase::Owned {
            state
                .owned
                .get(usize::from(state.owned_cursor))
                .filter(|_| state.owned_len > 0)
                .map(|r| r.item)
        } else {
            state
                .incoming
                .get(usize::from(state.incoming_cursor))
                .filter(|_| state.incoming_cursor < state.incoming_len)
                .map(|r| r.0)
        };
        if let Some(item) = item {
            let before = runs.len();
            select_packet_run_pooled(
                &mut runs,
                font,
                &prims,
                3,
                page.item_descriptions.packet(item),
                shift,
                Some(28),
                pool(FieldWindowKey::EvSInfo, 3),
            )?;
            if runs.len() != before {
                runs[before].local_tiles = page.item_descriptions.local_tiles_arc();
            }
        }
    }
    for (id, packets) in [
        (456, &[(3usize, 68u16)][..]),
        (474, &[(3, 70), (5, 29), (6, 30)][..]),
    ] {
        // An answered ask window plays its exit 478 while the list already
        // has the cursor back.
        if id == 474 && state.phase != Phase::ConfirmLeave && !state.confirm_closing {
            continue;
        }
        if let Some(base) = page.member(revise(id)) {
            // A deleted window's exit plays on from where its entry stood.
            let (entry_clock, exit_clock) = match id {
                474 if state.confirm_closing => {
                    (state.confirm_entry(), Some(state.confirm_clock()))
                }
                474 => (state.confirm_clock(), None),
                _ => (
                    state.panel_entry(),
                    state.exiting.then(|| state.panel_clock()),
                ),
            };
            let setup = animated_setup_from(
                page,
                base,
                revise(id + 2),
                revise(id + 4),
                entry_clock,
                exit_clock,
            );
            let prims = primitives(&setup);
            let shift = page.setup_offset(revise(id), widescreen);
            for object in [1, 2] {
                draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
            }
            let key = if id == 474 {
                FieldWindowKey::EvLastAsk
            } else {
                FieldWindowKey::EvComment
            };
            for &(object, packet) in packets {
                select_asset_run_pooled(
                    &mut runs,
                    font,
                    &prims,
                    object,
                    page.packet_asset(packet),
                    shift,
                    Some(28),
                    pool(key, object),
                )?;
            }
            if id == 474 && state.phase == Phase::ConfirmLeave {
                if let Some(target) = prims.get(if state.leave_yes { 6 } else { 7 }) {
                    draw_select_cursor(items, images, page, target, shift, &mut seq, cursor, true)?;
                }
            }
        }
    }
    // The event item caution: PAF 468/470/472 with window objects ((1,2),
    // (2,2), (3,0x84)); packet 0x45 goes on object 3 at pitch 0x1C. Its exit
    // draws until the member ends.
    if let Some((clock, exiting)) = state.caution() {
        use lycoris_engine::message::event_item_replace::{CAUTION_PACKET, CAUTION_PAFS};
        let [setup_id, entry_id, exit_id] = CAUTION_PAFS;
        let exit_done = exiting
            && page
                .member(revise(exit_id))
                .is_some_and(|member| clock >= f32::from(member.duration));
        if !exit_done && let Some(base) = page.member(revise(setup_id)) {
            // Closed, its exit plays on from where its entry stood.
            let setup = animated_setup_from(
                page,
                base,
                revise(entry_id),
                revise(exit_id),
                if exiting {
                    state.caution_entry()
                } else {
                    clock
                },
                exiting.then_some(clock),
            );
            let prims = primitives(&setup);
            let shift = page.setup_offset(revise(setup_id), widescreen);
            for object in [1, 2] {
                draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
            }
            select_asset_run_pooled(
                &mut runs,
                font,
                &prims,
                3,
                page.packet_asset(CAUTION_PACKET),
                shift,
                Some(28),
                pool(FieldWindowKey::EvCaution, 3),
            )?;
        }
    }
    draw_card_runs(
        items,
        images,
        font,
        raster,
        &runs,
        PAGE_FIRST_KEY + 0x0041_0000,
        &mut seq,
    )?;
    diagnostics.push(format!(
        "[overlay.event-item-replacement] {:?}",
        state.phase
    ));
    Ok(())
}

/// Window 13's sort-type window: PAF 0x184 (entry 0x186, exit 0x188), with
/// object 1 the message and every other primitive the PAF's own. Camp packet
/// 0x2F + sort mode goes on object 1, centred. Once its entry has ended, two
/// change icons sit at objects 2 and 3 (setup 0x18A / 0x18C, looping 0x18E /
/// 0x190); they go at once with the window or while the drop ask is live.
#[allow(clippy::too_many_arguments)]
pub fn draw_party_sort_type(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &law::PartySortTypeSnapshot,
    widescreen: bool,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    let revise = |id: u16| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let [setup_id, entry_id, exit_id] = law::PARTY_SORT_TYPE_PAFS;
    let exit_done = state.exiting
        && page
            .member(revise(exit_id))
            .is_some_and(|member| state.clock() >= f32::from(member.duration));
    if exit_done {
        return Ok(());
    }
    let Some(base) = page.member(revise(setup_id)) else {
        return Ok(());
    };
    // Deleted, its exit plays on from where its entry stood.
    let setup = animated_setup_from(
        page,
        base,
        revise(entry_id),
        revise(exit_id),
        if state.exiting {
            state.entry_clock()
        } else {
            state.clock()
        },
        state.exiting.then(|| state.clock()),
    );
    let prims = primitives(&setup);
    let offset = page.setup_offset(revise(setup_id), widescreen);
    let mut seq = CARD_FIRST_SEQUENCE + 0x38000;
    // Objects 2 and 3 only mark where the L1 and R1 change icons go: the PAF
    // leaves them hidden, as a camp object is until a frame shows it, and
    // drawing them would put a still copy under each moving icon.
    let authored = setup.evaluate(0.0, [0, 0]);
    for object in 2..=prims.len() {
        if authored
            .primitives
            .get(object - 1)
            .is_some_and(|primitive| primitive.hidden(paf::SEED_ATTRIBUTE))
        {
            continue;
        }
        draw_select_primitive(items, images, page, &setup, object, offset, &mut seq)?;
    }
    let mut runs = Vec::<CardRun>::new();
    select_asset_run_pooled(
        &mut runs,
        font,
        &prims,
        1,
        page.packet_asset(state.packet()),
        offset,
        None,
        text.and_then(|text| text.find(FieldWindowKey::PartySortType, 1)),
    )?;
    if let (Some(run), Some(primitive)) = (runs.first_mut(), prims.first()) {
        let shift = law::change_center_shift(
            &run.page,
            law::MSG_ALIGN_OFFSET_X,
            f32::from(primitive.size[0]) * primitive.scale[0],
        );
        lycoris_engine::message::window::translate_page(&mut run.page, [shift, 0]);
    }
    if let Some(icon_clock) = state.icon_clock() {
        for (object, icon_setup, icon_loop) in law::PARTY_SORT_TYPE_ICONS {
            let (Some(anchor), Some(icon_base), Some(loop_anim)) = (
                prims.get(usize::from(object) - 1),
                page.member(revise(icon_setup)),
                page.member(revise(icon_loop)),
            ) else {
                continue;
            };
            let mut icon = icon_base.clone();
            let period = f32::from(loop_anim.duration.max(1));
            replay_paf_animation(&mut icon, loop_anim, icon_clock.rem_euclid(period));
            let translate = [
                anchor.position[0].saturating_add(offset[0]),
                anchor.position[1].saturating_add(offset[1]),
            ];
            for icon_object in 1..=primitives(&icon).len() {
                draw_select_primitive(
                    items,
                    images,
                    page,
                    &icon,
                    icon_object,
                    translate,
                    &mut seq,
                )?;
            }
        }
    }
    draw_card_runs(
        items,
        images,
        font,
        raster,
        &runs,
        PAGE_FIRST_KEY + 0x0043_0000,
        &mut seq,
    )?;
    Ok(())
}

/// [`select_asset_run`] with the text pool's answer for the object's
/// message: no slot -> no run; dropped glyphs have no sprite.
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_asset_run_pooled(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    asset: Option<&lycoris_engine::message::MessageAsset>,
    shift: [i16; 2],
    pitch: Option<i32>,
    pool: Option<&CampMsgText>,
) -> io::Result<()> {
    let before = runs.len();
    select_packet_run_pooled(
        runs,
        font,
        prims,
        object,
        asset.map(|asset| asset.packet.as_ref()),
        shift,
        pitch,
        pool,
    )?;
    if runs.len() != before {
        runs[before].local_tiles = asset.and_then(|asset| asset.local_tiles.clone());
    }
    Ok(())
}

/// [`select_packet_run`] with the text pool's answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_packet_run_pooled(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    bytes: Option<&[u8]>,
    shift: [i16; 2],
    pitch: Option<i32>,
    pool: Option<&CampMsgText>,
) -> io::Result<()> {
    let Some(pool) = pool else {
        return select_packet_run(runs, font, prims, object, bytes, shift, pitch);
    };
    if !pool.shown() {
        return Ok(());
    }
    let (Some(primitive), Some(bytes)) = (prims.get(object - 1), bytes) else {
        return Ok(());
    };
    let style = camp_text_style(primitive.scale);
    let parsed = lycoris_engine::message::MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
    let laid = parsed.simple_page_dropping(
        [0, 0],
        style,
        &lycoris_engine::message::layout::SpacingTable::new(font),
        &pool.dropped_set(),
    );
    place_select_run(runs, primitive, object, laid, shift, pitch);
    Ok(())
}

/// [`select_words_run`] with the text pool's answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_words_run_pooled(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    words: &[u16],
    shift: [i16; 2],
    pitch: Option<i32>,
    pool: Option<&CampMsgText>,
) -> io::Result<()> {
    let Some(pool) = pool else {
        return select_words_run(runs, font, prims, object, words, shift, pitch);
    };
    if !pool.shown() {
        return Ok(());
    }
    let Some(primitive) = prims.get(object - 1) else {
        return Ok(());
    };
    let laid = lay_words_dropping(
        words,
        camp_text_style(primitive.scale),
        &lycoris_engine::message::layout::SpacingTable::new(font),
        &pool.dropped_set(),
    )?;
    place_select_run(runs, primitive, object, laid, shift, pitch);
    Ok(())
}

pub(crate) fn select_asset_run(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    asset: Option<&lycoris_engine::message::MessageAsset>,
    shift: [i16; 2],
    pitch: Option<i32>,
) -> io::Result<()> {
    let before = runs.len();
    select_packet_run(
        runs,
        font,
        prims,
        object,
        asset.map(|asset| asset.packet.as_ref()),
        shift,
        pitch,
    )?;
    if runs.len() != before {
        runs[before].local_tiles = asset.and_then(|asset| asset.local_tiles.clone());
    }
    Ok(())
}

/// Runs sharing an attachment share an atlas; distinct RMFs never alias local
/// glyph indices merely because their glyph words happen to be equal.
fn card_run_atlases(
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    runs: &[CardRun],
    first_key: u64,
) -> io::Result<(Vec<text_layout::AtlasSet>, Vec<usize>)> {
    let mut groups: Vec<(
        Option<&lycoris_formats::font::TilePage>,
        Vec<crate::live_message::BankedSlot>,
    )> = Vec::new();
    let mut group_indices = Vec::with_capacity(runs.len());
    for run in runs {
        let tiles = run.local_tiles.as_deref();
        let group = groups
            .iter()
            .position(|(held, _)| match (held, tiles) {
                (None, None) => true,
                (Some(held), Some(tiles)) => std::ptr::eq(*held, tiles),
                _ => false,
            })
            .unwrap_or_else(|| {
                groups.push((tiles, Vec::new()));
                groups.len() - 1
            });
        groups[group]
            .1
            .extend(page_slots(&run.page, run.page.drawn, camp_text_bank()));
        group_indices.push(group);
    }
    let mut atlases = Vec::with_capacity(groups.len());
    for (index, (tiles, slots)) in groups.into_iter().enumerate() {
        let (atlas, uploads) =
            build_atlases(font, tiles, &slots, first_key + index as u64 * 16, raster)?;
        for image in uploads {
            if !images.iter().any(|held| held.key == image.key) {
                images.push(image);
            }
        }
        atlases.push(atlas);
    }
    Ok((atlases, group_indices))
}

pub(crate) fn draw_card_runs(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    runs: &[CardRun],
    first_key: u64,
    sequence: &mut u32,
) -> io::Result<usize> {
    let (atlases, groups) = card_run_atlases(images, font, raster, runs, first_key)?;
    let before = items.len();
    for (run, group) in runs.iter().zip(groups) {
        let mut missing = Vec::new();
        for quad in text_layout::page_quads_in_bank(
            &run.page,
            &atlases[group],
            run.page.drawn,
            camp_text_bank(),
            &mut missing,
        )? {
            items.push(overlay::glyph_quad_at(
                quad.rect,
                run.colour,
                quad.texture,
                run.priority,
                *sequence,
            ));
            *sequence += 1;
        }
    }
    Ok(items.len() - before)
}

pub(crate) fn select_packet_run(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    bytes: Option<&[u8]>,
    shift: [i16; 2],
    pitch: Option<i32>,
) -> io::Result<()> {
    let (Some(primitive), Some(bytes)) = (prims.get(object - 1), bytes) else {
        return Ok(());
    };
    let style = camp_text_style(primitive.scale);
    let parsed = lycoris_engine::message::MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
    let laid = parsed.simple_page_with_style(
        [0, 0],
        style,
        &lycoris_engine::message::layout::SpacingTable::new(font),
    );
    place_select_run(runs, primitive, object, laid, shift, pitch);
    Ok(())
}

pub(crate) fn select_words_run(
    runs: &mut Vec<CardRun>,
    font: &Font,
    prims: &[CardPrimitive],
    object: usize,
    words: &[u16],
    shift: [i16; 2],
    pitch: Option<i32>,
) -> io::Result<()> {
    let Some(primitive) = prims.get(object - 1) else {
        return Ok(());
    };
    let laid = lay_words(
        words,
        camp_text_style(primitive.scale),
        &lycoris_engine::message::layout::SpacingTable::new(font),
    )?;
    place_select_run(runs, primitive, object, laid, shift, pitch);
    Ok(())
}

fn place_select_run(
    runs: &mut Vec<CardRun>,
    primitive: &CardPrimitive,
    object: usize,
    mut laid: LaidPage,
    shift: [i16; 2],
    pitch: Option<i32>,
) {
    if let Some(pitch) = pitch {
        law::change_lines_pitch(&mut laid, pitch);
    }
    let delta = law::reflect_sprite_shift(
        &laid,
        [
            i32::from(primitive.position[0]),
            i32::from(primitive.position[1]),
        ],
        law::MSG_ALIGN_OFFSET_X,
    );
    lycoris_engine::message::window::translate_page(
        &mut laid,
        [
            delta[0] + i32::from(shift[0]),
            delta[1] + i32::from(shift[1]),
        ],
    );
    runs.push(CardRun {
        local_tiles: None,
        object: object as u8,
        priority: select_priority(primitive),
        width: laid.extent[0],
        page: laid,
        colour: primitive.colour,
    });
}

/// PAF Z values use the same priority convention as party camp cards.
pub(crate) fn select_priority(primitive: &CardPrimitive) -> u16 {
    primitive.depth.saturating_sub(950).min(u32::from(u16::MAX)) as u16
}

/// The shop character parameter window on its PAF 0x8C pool: objects 1..3
/// are artwork, 4 the HP gauge, 5..8 camp messages 0x11..0x14, 9 HP over its
/// maximum (4 digits), 10/11 attack/defense and 12/14 the raw sums (3 digits).
#[allow(clippy::too_many_arguments)]
fn draw_shop_param(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    param: &paf::Paf,
    numbers: Option<item_select::ShopParamNumbers>,
    shift: [i16; 2],
    seq: &mut u32,
    runs: &mut Vec<CardRun>,
    font: &Font,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    for object in [1, 2, 3] {
        draw_select_primitive(items, images, page, param, object, shift, seq)?;
    }
    let prims = primitives(param);
    for (object, packet) in [(5usize, 0x11u16), (6, 0x12), (7, 0x13), (8, 0x14)] {
        let before = runs.len();
        select_packet_run_pooled(
            runs,
            font,
            &prims,
            object,
            page.packet(packet),
            shift,
            None,
            text.and_then(|text| text.find(FieldWindowKey::ShopChrParam, object as u8)),
        )?;
        if runs.len() != before {
            runs[before].local_tiles = page
                .packet_asset(packet)
                .and_then(|asset| asset.local_tiles.clone());
        }
    }
    // Update returns before any Set* without the character record.
    let Some(numbers) = numbers else {
        return Ok(());
    };
    if let Some(primitive) = prims.get(3)
        && let Some(word) = primitive.page
    {
        let ratio = if numbers.ceiling <= 0 {
            0.0
        } else {
            (numbers.hp as f32 / numbers.ceiling as f32).clamp(0.0, 1.0)
        };
        let reference = camp_page_reference(page, word, images)?;
        let mut overrides = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            prims.len()
        ];
        overrides[3] = paf_draw::PrimitiveOverride {
            show: true,
            scale: Some([primitive.scale[0] * ratio, primitive.scale[1]]),
            ..Default::default()
        };
        let draw = paf_draw::SequenceDraw {
            paf: param,
            clock: 0.0,
            offset: [0, 0],
            seed: 0,
            priority: select_priority(primitive),
            colour: None,
            scale: None,
            translate: shift,
        };
        let composed = paf_draw::sequence_items_with(&draw, Some(reference), *seq, &overrides)?;
        *seq += composed.items.len() as u32;
        items.extend(composed.items);
    }
    let coloured = |primitive: &CardPrimitive, colour: u32| CardPrimitive {
        colour: crate::camp_dynamic_draw::reflect_number_colour(primitive.colour, colour),
        ..*primitive
    };
    if let Some(primitive) = prims.get(8) {
        draw_select_number_with(
            items,
            images,
            page,
            primitive,
            i64::from(numbers.hp),
            4,
            Some(i64::from(numbers.ceiling)),
            shift,
            seq,
        )?;
    }
    for (object, value, colour) in [
        (10usize, numbers.attack, numbers.attack_colour),
        (11, numbers.defense, numbers.defense_colour),
        (12, numbers.raw[0], u32::MAX),
        (14, numbers.raw[1], u32::MAX),
    ] {
        if let Some(primitive) = prims.get(object - 1) {
            draw_select_number_with(
                items,
                images,
                page,
                &coloured(primitive, colour),
                i64::from(value),
                3,
                None,
                shift,
                seq,
            )?;
        }
    }
    Ok(())
}

/// A list's scroll hand: the archive's hand base + 4, with base and base + 2
/// replayed while it moves (340..344 here, 360..364 in the camp archive),
/// placed 10 left of the list window's right edge and level with its first
/// row; the first row's quarter height lifts it.
const HAND_BASE: u16 = 340;

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_list_scroll_hand(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    list: &paf::Paf,
    window_index: usize,
    first_index: usize,
    state: &lycoris_engine::world::camp_equipment::EquipmentScrollHand,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let x = f32::from_bits(state.x_bits);
    if x == -42.0 {
        return Ok(());
    }
    let (Some(base), Some(cursor)) = (page.member(HAND_BASE + 4), page.member(2)) else {
        return Ok(());
    };
    let mut hand = base.clone();
    if state.animation != 4
        && let Some(animation) = page.member(HAND_BASE + u16::from(state.animation))
    {
        replay_paf_animation(&mut hand, animation, f32::from_bits(state.clock_bits) % 4.0);
    }
    let list_prims = primitives(list);
    let (Some(window), Some(first)) = (list_prims.get(window_index), list_prims.get(first_index))
    else {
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
    // The hand takes the window cursor's alpha, as the equipment hand does.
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
    draw_select_primitive(items, images, page, &pool.snapshot(), 2, shift, seq)
}

pub(crate) fn draw_select_primitive(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    setup: &paf::Paf,
    object: usize,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let prims = primitives(setup);
    let Some(primitive) = prims.get(object - 1) else {
        return Ok(());
    };
    let Some(word) = primitive.page else {
        return Ok(());
    };
    let reference = camp_page_reference(page, word, images)?;
    let mut overrides = vec![
        paf_draw::PrimitiveOverride {
            hide: true,
            ..Default::default()
        };
        prims.len()
    ];
    overrides[object - 1] = paf_draw::PrimitiveOverride {
        show: true,
        ..Default::default()
    };
    let draw = paf_draw::SequenceDraw {
        paf: setup,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        // Preserve each authored layer, as camp_priority does. List plates
        // (994/993) occlude the information plates (996/995); flattening both
        // to one priority incorrectly lets the later information card overlap.
        priority: select_priority(primitive),
        colour: None,
        scale: None,
        translate: shift,
    };
    let composed = paf_draw::sequence_items_with(&draw, Some(reference), *seq, &overrides)?;
    *seq += composed.items.len() as u32;
    items.extend(composed.items);
    Ok(())
}

fn draw_select_quarter_turn_primitive(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    setup: &paf::Paf,
    object: usize,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let before = items.len();
    draw_select_primitive(items, images, page, setup, object, shift, seq)?;
    let Some(item) = items.get_mut(before) else {
        return Ok(());
    };
    let evaluated = setup.evaluate(0.0, [0, 0]);
    let Some(primitive) = evaluated.primitives.get(object - 1) else {
        return Ok(());
    };
    let angle = primitive.angle.unwrap_or(0.0);
    let quarter = (angle / std::f32::consts::FRAC_PI_2).round() as i32;
    if (angle - quarter as f32 * std::f32::consts::FRAC_PI_2).abs() > 0.001 {
        return Err(io::Error::other(
            "shop quantity PAF contains a non-quarter-turn primitive",
        ));
    }
    let quarter = quarter.rem_euclid(4) as u32;
    if quarter == 0 {
        return Ok(());
    }
    let (Some(source), Some(uv), Some(size), Some(mut position)) = (
        item.texture,
        primitive.source_uv,
        primitive.size,
        primitive.position,
    ) else {
        return Ok(());
    };
    position[0] = position[0].wrapping_add(shift[0]);
    position[1] = position[1].wrapping_add(shift[1]);
    let key = TextureKey {
        id: source.key.id ^ 0x4000_0000_0000_0000 ^ (u64::from(quarter) << 52),
        revision: (u64::from(uv[0]) << 48)
            | (u64::from(uv[1]) << 32)
            | (u64::from(size[0]) << 16)
            | u64::from(size[1]),
    };
    if !images.iter().any(|image| image.key == key) {
        let sheet = images
            .iter()
            .find(|image| image.key == source.key)
            .ok_or_else(|| io::Error::other("shop quantity rotation source absent"))?;
        let [w, h] = size.map(u32::from);
        let dimensions = if quarter % 2 == 1 { [h, w] } else { [w, h] };
        let mut pixels = vec![[0; 4]; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let [dx, dy] = match quarter {
                    1 => [y, w - 1 - x],
                    2 => [w - 1 - x, h - 1 - y],
                    _ => [h - 1 - y, x],
                };
                let sx = x + u32::from(uv[0]);
                let sy = y + u32::from(uv[1]);
                if sx < sheet.dimensions[0] && sy < sheet.dimensions[1] {
                    pixels[(dy * dimensions[0] + dx) as usize] =
                        sheet.pixels[(sy * sheet.dimensions[0] + sx) as usize];
                }
            }
        }
        images.push(OverlayImage {
            key,
            dimensions,
            pixels: pixels.into(),
            sdf: None,
        });
    }
    let origin = primitive.origin.unwrap_or([0, 0]);
    let scale = primitive.scale.unwrap_or([1.0, 1.0]);
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    for x in [
        -f32::from(origin[0]) * scale[0],
        (f32::from(size[0]) - f32::from(origin[0])) * scale[0],
    ] {
        for y in [
            -f32::from(origin[1]) * scale[1],
            (f32::from(size[1]) - f32::from(origin[1])) * scale[1],
        ] {
            let point = match quarter {
                1 => [y, -x],
                2 => [-x, -y],
                _ => [-y, x],
            };
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
    }
    item.rect = [
        f64::from(position[0]) + f64::from(low[0]),
        f64::from(position[1]) + f64::from(low[1]),
        f64::from(high[0] - low[0]),
        f64::from(high[1] - low[1]),
    ];
    // A sprite draws from its corner points, which still hold the rotated
    // quad; the image is already turned, so its corners are the upright rect.
    if let overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
        let [x, y, w, h] = item.rect;
        *points =
            [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|corner| corner.map(f64::to_bits));
    }
    item.texture = Some(TextureRef {
        key,
        uv: [0.0, 0.0, 1.0, 1.0],
    });
    Ok(())
}

pub(crate) fn draw_select_number(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    primitive: &CardPrimitive,
    value: i64,
    digits: u8,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    draw_select_number_with(
        items, images, page, primitive, value, digits, None, shift, seq,
    )
}

/// The digit colour a number object gives each digit: the template sprite's
/// colour, with its RGB replaced by the low 24 bits of the number's stored
/// colour unless that word is 0 or -1. Alpha is kept.
#[must_use]
pub(crate) fn number_colour(template: u32, colour: u32) -> u32 {
    if colour == 0 || colour == u32::MAX {
        template
    } else {
        (template & 0xFF00_0000) | (colour & 0x00FF_FFFF)
    }
}

/// The colour a list row writes to its numbers: grey for a row that cannot
/// be taken.
#[must_use]
pub(crate) const fn row_number_colour(row: &item_select::ItemSelectRow) -> u32 {
    if row.enabled {
        0x8000_0000
    } else {
        0x8028_2828
    }
}

/// Whether a shop row shows its equipped badge (objects 48 to 56, over the
/// icon). Only the sale list shows it, and a sale row is disabled exactly
/// when its item is equipped.
#[must_use]
pub(crate) const fn shop_equipped_badge(subtype: u8, row: &item_select::ItemSelectRow) -> bool {
    subtype == 9 && !row.enabled
}

/// A number, or a `value/maximum` pair with `fraction_max`.
#[allow(clippy::too_many_arguments)]
fn draw_select_number_with(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    primitive: &CardPrimitive,
    value: i64,
    digits: u8,
    fraction_max: Option<i64>,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let binding = paf::PageBinding {
        psm: law::NUMBER_TEX_INFO.page as u8,
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa: law::NUMBER_TEX_INFO.clut,
        nibble: Some(paf::Nibble::Low),
    };
    let key = CampCardPage::page_key(u32::from(CAMP_FRAME_TEXTURE_SLOT), &binding);
    let dimensions = page
        .texture_cache
        .publish(images, key, &page.camp_page, &binding)?;
    let strip = match fraction_max {
        Some(maximum) => law::number_fraction(value, maximum, digits, primitive.scale[1]),
        None => law::number_digits(value, digits, primitive.scale[0]),
    };
    for digit in strip {
        if digit.hidden {
            continue;
        }
        let size = [law::NUMBER_TEX_INFO.width, law::NUMBER_TEX_INFO.height];
        let uv = sprites::page_uv([digit.u, digit.v], size, dimensions)?;
        let position = [
            primitive.position[0]
                .saturating_add(digit.x as i16)
                .saturating_add(shift[0]),
            primitive.position[1].saturating_add(shift[1]),
        ];
        let rect = sprites::plane_sprite(position, [0, 0], size, primitive.scale).rect;
        let mut quad = overlay::plane_quad(
            rect,
            [primitive.colour; 4],
            Some(TextureRef { key, uv }),
            select_priority(primitive),
            *seq,
        );
        quad.alpha = overlay::fade_alpha();
        quad.blend = lycoris_render::blend::BlendMode::Alpha;
        items.push(quad);
        *seq += 1;
    }
    Ok(())
}

fn draw_select_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    primitive: &CardPrimitive,
    icon: lycoris_session_assets::item_window::ItemIcon,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let binding = paf::PageBinding {
        psm: page.icon_page.image(MAX_PAGE_BYTES)?.psm as u8,
        tcc: item_law::ICON_TCC,
        tfx: item_law::ICON_TFX,
        four_bit: true,
        clut_block: 0,
        csa: icon.palette,
        nibble: None,
    };
    let key = CampCardPage::page_key(
        u32::from(lycoris_session_assets::item_window::ICON_TEXTURE_SLOT),
        &binding,
    );
    let dimensions = page
        .texture_cache
        .publish(images, key, &page.icon_page, &binding)?;
    let uv = sprites::page_uv(icon.source_uv, icon.size, dimensions)?;
    let rect = sprites::plane_sprite(
        [
            primitive.position[0] + shift[0],
            primitive.position[1] + shift[1],
        ],
        [0, 0],
        icon.size,
        primitive.scale,
    )
    .rect;
    let mut quad = overlay::plane_quad(
        rect,
        [primitive.colour; 4],
        Some(TextureRef { key, uv }),
        select_priority(primitive),
        *seq,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    *seq += 1;
    Ok(())
}

pub(crate) fn draw_select_cursor(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    target: &CardPrimitive,
    shift: [i16; 2],
    seq: &mut u32,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
    show_line: bool,
) -> io::Result<()> {
    let Some(cursor) = cursor else {
        return Ok(());
    };
    let Some(position) = cursor.draw_position() else {
        return Ok(());
    };
    if show_line && !cursor.moving() {
        draw_select_line(items, images, page, target, shift, seq, cursor.line_clock())?;
    }
    if let Some(setup) = page.member(lycoris_engine::cursor_orbit::CARD_CURSOR_SETUP_PAF) {
        let hand = crate::camp_cursor_draw::card_hand(
            setup,
            page.member(lycoris_engine::cursor_orbit::CARD_CURSOR_DELETE_PAF),
            cursor,
        );
        let Some(p) = primitives(&hand).into_iter().next() else {
            return Ok(());
        };
        let hand_shift = [
            position[0].wrapping_sub(p.position[0]),
            position[1].wrapping_sub(p.position[1]),
        ];
        draw_select_primitive(items, images, page, &hand, 1, hand_shift, seq)?;
        // The caller applies the family's widescreen conversion once to all
        // composed quads. The orbit sits one depth behind the hand.
        crate::cursor_orbit_draw::draw(
            items,
            &cursor.orbit.orbit,
            select_priority(&p).saturating_add(1),
            lycoris_render::view::DisplayMode::FourThree,
            seq,
        );
    }
    Ok(())
}

fn draw_select_line(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    target: &CardPrimitive,
    shift: [i16; 2],
    seq: &mut u32,
    clock: f32,
) -> io::Result<()> {
    if let Some(line) = page.member(law::CAMP_CURSOR_PAF) {
        let prims = primitives(line);
        if let Some(p) = prims.first()
            && let Some(word) = p.page
        {
            let reference = camp_page_reference(page, word, images)?;
            let draw = paf_draw::SequenceDraw {
                paf: line,
                clock: 0.0,
                offset: [0, 0],
                seed: 0,
                priority: select_priority(target).saturating_sub(1),
                colour: None,
                scale: None,
                translate: [0, 0],
            };
            let over = paf_draw::PrimitiveOverride {
                show: true,
                corner_colours: page.member(362).and_then(|fade| {
                    fade.evaluate(clock.min(f32::from(fade.duration)), [0, 0])
                        .primitives
                        .first()
                        .and_then(|p| p.colours)
                }),
                scale: Some([
                    f32::from(target.size[0]) * target.scale[0] / f32::from(p.size[0].max(1)),
                    f32::from(target.size[1]) * target.scale[1] / f32::from(p.size[1].max(1)),
                ]),
                translate: [
                    target.position[0] + shift[0] - p.position[0],
                    target.position[1] + shift[1] - p.position[1],
                ],
                ..Default::default()
            };
            let composed = paf_draw::sequence_items_with(&draw, Some(reference), *seq, &[over])?;
            *seq += composed.items.len() as u32;
            items.extend(composed.items);
        }
    }
    Ok(())
}
