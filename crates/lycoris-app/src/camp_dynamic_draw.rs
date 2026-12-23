use std::io;

use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    message::{
        MessagePacket, camp_windows as number_law,
        layout::{LaidPage, SpacingTable},
        text_pool::CampMsgText,
    },
    world::{camp_item_use::CampUseHpNumber, camp_presentation::CampPartyCard},
};
use lycoris_formats::{font::Font, kods::Kods, paf, source::AssetSource};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    paf_draw, sprites, text_layout,
    view::{DisplayMode, overlay_wide_plane_rect},
};
use lycoris_session_assets::item_window::FaceIcons;

use crate::{
    item_window_draw::{camp_text_bank, camp_text_style, lay_words, primitives},
    live_message::{
        GlyphRaster, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS, build_atlases, page_slots,
    },
};

const NUMBER_SLOT: u16 = 11;

const NUMBER_V: u16 = 129;
const NUMBER_CSA: u8 = 1;
const DIGIT_WIDTH: u16 = 20;
const DIGIT_HEIGHT: u16 = 31;
const FIRST_KEY: u64 = 0xC519_0000_0000_0000;

pub(crate) fn widen_native_primitive(
    items: &mut [OverlayItem],
    mode: DisplayMode,
    plate: &paf::Paf,
    index: usize,
) {
    widen_seeded_primitive(items, mode, plate, index, 0);
}

/// [`widen_native_primitive`] for an object whose bit 27 comes from the
/// owning window's seed. A number object copies the base sprite's attribute
/// word onto every digit, bit 27 included.
pub(crate) fn widen_seeded_primitive(
    items: &mut [OverlayItem],
    mode: DisplayMode,
    plate: &paf::Paf,
    index: usize,
    seed: u32,
) {
    let authored = plate.evaluate(0.0, [0, 0]);
    let wide = authored
        .primitives
        .get(index)
        .is_some_and(|primitive| primitive.attribute(seed) & paf::ATTRIBUTE_WIDE_SCALE != 0);
    if wide {
        widen_plane_items(items, mode);
    }
}

/// Applies the per-primitive wide X squeeze to already composed plane
/// quads, including rotated script-sprite corner points.
pub(crate) fn widen_plane_items(items: &mut [OverlayItem], mode: DisplayMode) {
    let scale = f64::from(mode.overlay_horizontal_scale());
    if scale == 1.0 {
        return;
    }
    for item in items {
        if item.space != lycoris_render::overlay::Space::Plane {
            continue;
        }
        item.rect = overlay_wide_plane_rect(mode, item.rect);
        if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[0] = (f64::from_bits(point[0]) * scale).to_bits();
            }
        }
    }
}

pub struct CampDynamicPage {
    faces: FaceIcons,
    skills: CampSkillMessages,
    thresholds: Vec<i32>,
    queer_icons: QueerIcons,
}

impl CampDynamicPage {
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        Ok(Self {
            faces: FaceIcons::load(source)?,
            skills: CampSkillMessages::load(source, build)?,
            thresholds: load_experience_thresholds(source)?,
            queer_icons: QueerIcons::builtin(),
        })
    }

    pub(crate) fn next_experience(&self, card: &CampPartyCard) -> i64 {
        if card.level >= 99 {
            return 0;
        }

        let threshold = if card.experience_group >= 3 {
            0
        } else {
            let index = usize::from(card.experience_group) * 99 + usize::from(card.level);
            self.thresholds[index]
        };
        i64::from(threshold.wrapping_sub(card.total_experience))
    }
}

/// The 0x84-byte ailment-icon table: rows of `{u32 state, u16 u, u16 v,
/// u32 rgb}` ended by state -1. The camp windows keep this base table (only
/// the battle Results screen overrides it).
#[derive(Debug, Clone, Default)]
pub(crate) struct QueerIcons(Vec<(u32, [u16; 2], u32)>);

impl QueerIcons {
    /// The built-in rows before the terminator; USA and Japan share them.
    pub(crate) fn builtin() -> Self {
        Self(crate::embedded::QUEER_ICONS.to_vec())
    }

    fn find(&self, state: u8) -> Option<([u16; 2], u32)> {
        self.0
            .iter()
            .find(|(id, _, _)| *id == u32::from(state))
            .map(|(_, uv, rgb)| (*uv, *rgb))
    }
}

/// Ailment icon: state 0 or an unlisted state keeps the object hidden; a
/// listed state shows it with the row's source U/V and `(authored alpha) | rgb`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_queer_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    icons: &QueerIcons,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    state: u8,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    if state == 0 {
        return Ok(0);
    }
    let Some((uv, rgb)) = icons.find(state) else {
        return Ok(0);
    };
    let alpha = plate
        .evaluate(0.0, [0, 0])
        .primitives
        .get(index)
        .and_then(|primitive| primitive.colours)
        .map_or(0, |colours| colours[0] & 0xff00_0000);
    draw_source_object_with_uv(
        items,
        images,
        page11,
        plate,
        index,
        anchor,
        None,
        Some(alpha | rgb),
        Some(uv),
        sequence,
        diagnostics,
    )
}

pub(crate) struct CampSkillMessages {
    messages: lycoris_session_assets::item_window::ItemDescriptions,
}

impl CampSkillMessages {
    pub(crate) fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        Ok(Self {
            messages: lycoris_session_assets::item_window::ItemDescriptions::load_member(
                source, build, 1, 5,
            )?,
        })
    }

    pub(crate) fn packet(&self, skill: u8) -> Option<&[u8]> {
        self.messages.packet(u16::from(skill.checked_sub(1)?))
    }

    pub(crate) fn local_tiles(&self) -> Option<&lycoris_formats::font::TilePage> {
        self.messages.local_tiles()
    }
}

pub(crate) fn read_other_data_member(
    source: &dyn AssetSource,
    other_data: usize,
    member_id: usize,
) -> io::Result<Vec<u8>> {
    let index_disk = DiskIndex(5);
    let length = source.size(index_disk)?;
    if length > 32 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camp index source exceeds bound",
        ));
    }
    let index = source.read_range(index_disk, 0, length)?;
    let root = Kods::parse(&index, 0)?;
    let directory_at = root
        .internal_address(25)?
        .ok_or_else(|| io::Error::other("OtherData directory missing"))?;
    let directory = Kods::parse(&index, directory_at)?;
    let disk = DiskIndex(206);
    let span = directory
        .external_span(other_data, source.size(disk)?)?
        .ok_or_else(|| io::Error::other(format!("OtherData {other_data} missing")))?;
    if span.end - span.start > 32 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camp OtherData source exceeds bound",
        ));
    }
    let bytes = source.read_range(disk, span.start, span.end - span.start)?;
    let table = Kods::parse(&bytes, 0)?;
    let member = table
        .internal_slices()?
        .into_iter()
        .find(|entry| entry.slot == member_id)
        .ok_or_else(|| {
            io::Error::other(format!("OtherData {other_data}/member{member_id} missing"))
        })?;
    let end = member.offset.checked_add(member.bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "camp OtherData member overflows",
        )
    })?;
    let data = bytes.get(member.offset..end).ok_or_else(|| {
        io::Error::other(format!(
            "OtherData {other_data}/member{member_id} outside source"
        ))
    })?;
    Ok(data.to_vec())
}

pub(crate) fn load_experience_thresholds(source: &dyn AssetSource) -> io::Result<Vec<i32>> {
    let data = read_other_data_member(source, 5, 1)?;
    if data.len() != 3 * 99 * 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camp EXP table is not 3×99 i32",
        ));
    }
    Ok(data
        .chunks_exact(4)
        .map(|word| i32::from_le_bytes(word.try_into().unwrap()))
        .collect())
}

fn number_binding() -> paf::PageBinding {
    paf::PageBinding {
        psm: 36,
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa: NUMBER_CSA,
        nibble: Some(paf::Nibble::Low),
    }
}

fn number_texture(
    images: &mut Vec<OverlayImage>,
    page: &paf::TexturePageImage,
) -> io::Result<(TextureKey, [u32; 2])> {
    let binding = number_binding();
    let key = TextureKey {
        id: FIRST_KEY | (u64::from(NUMBER_SLOT) << 32) | u64::from(NUMBER_CSA),
        revision: 1,
    };
    if let Some(image) = images.iter().find(|image| image.key == key) {
        return Ok((key, image.dimensions));
    }
    let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    let dimensions = rgba.dimensions;
    images.push(OverlayImage::new(key, &rgba)?);
    Ok((key, dimensions))
}

pub(crate) fn draw_number(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &paf::TexturePageImage,
    primitive: &crate::item_window_draw::CardPrimitive,
    position: [i16; 2],
    value: i64,
    digits: u8,
    fraction_max: Option<i64>,
    sequence: &mut u32,
) -> io::Result<usize> {
    let (key, dimensions) = number_texture(images, page)?;
    let strip = match fraction_max {
        Some(maximum) => number_law::number_fraction(value, maximum, digits, primitive.scale[1]),
        None => number_law::number_digits(value, digits, primitive.scale[0]),
    };
    let before = items.len();
    for digit in strip.into_iter().filter(|digit| !digit.hidden) {
        let uv = sprites::page_uv([digit.u, NUMBER_V], [DIGIT_WIDTH, DIGIT_HEIGHT], dimensions)?;
        let x = position[0]
            .saturating_add(primitive.position[0])
            .saturating_add(i16::try_from(digit.x).unwrap_or(i16::MAX));
        let y = position[1].saturating_add(primitive.position[1]);
        let rect =
            sprites::plane_sprite([x, y], [0, 0], [DIGIT_WIDTH, DIGIT_HEIGHT], primitive.scale)
                .rect;
        let mut quad = overlay::plane_quad(
            rect,
            [primitive.colour; 4],
            Some(TextureRef { key, uv }),
            u16::try_from(primitive.depth).unwrap_or(995),
            *sequence,
        );
        quad.alpha = overlay::fade_alpha();
        quad.blend = lycoris_render::blend::BlendMode::Alpha;
        items.push(quad);
        *sequence = sequence.saturating_add(1);
    }
    Ok(items.len() - before)
}

pub fn draw_money(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    money_plate: &paf::Paf,
    money: i64,
    mode: DisplayMode,
    alias_offset: [i16; 2],
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let prims = primitives(money_plate);
    let Some(number) = prims.get(2) else {
        diagnostics.push("[overlay.camp-money-number-missing] PAF10 object3".to_owned());
        return Ok(0);
    };
    let before = items.len();
    let count = draw_number(
        items,
        images,
        page11,
        number,
        alias_offset,
        money,
        8,
        None,
        sequence,
    )?;
    widen_native_primitive(&mut items[before..], mode, money_plate, 2);
    diagnostics.push(format!("[overlay.camp-money-live] value {money}, {count} source digits, PAF10 object3 and slot11/CSA1"));
    Ok(count)
}

pub(crate) fn draw_source_object(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    scale_x: Option<f32>,
    colour: Option<u32>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_source_object_with_uv(
        items,
        images,
        page11,
        plate,
        index,
        anchor,
        scale_x,
        colour,
        None,
        sequence,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_source_object_with_uv(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    scale_x: Option<f32>,
    colour: Option<u32>,
    source_uv: Option<[u16; 2]>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let evaluated = plate.evaluate(0.0, [0, 0]);
    let Some(primitive) = evaluated.primitives.get(index) else {
        return Ok(0);
    };
    let Some(word) = primitive.page() else {
        return Ok(0);
    };
    let slot = word.texture_slot(0, 10);
    if slot != NUMBER_SLOT {
        diagnostics.push(format!(
            "[overlay.camp-dynamic-slot] source object{} names slot {slot}, expected 11",
            index + 1
        ));
        return Ok(0);
    }
    let binding = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: FIRST_KEY
            | (u64::from(slot) << 32)
            | (u64::from(binding.clut_block) << 16)
            | (u64::from(binding.psm) << 8)
            | u64::from(binding.csa),
        revision: 1,
    };
    let dimensions = if let Some(image) = images.iter().find(|image| image.key == key) {
        image.dimensions
    } else {
        let rgba = page11.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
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
        translate: anchor,

        hide: scale_x.is_some_and(|ratio| ratio <= 0.0),
        size: scale_x.and_then(|ratio| {
            primitive.size.map(|[width, height]| {
                [
                    (f32::from(width) * ratio)
                        .round_ties_even()
                        .clamp(0.0, f32::from(u16::MAX)) as u16,
                    height,
                ]
            })
        }),
        corner_colours: colour.map(|c| [c; 4]),
        source_uv,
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
        translate: [0, 0],
    };
    let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &overrides)?;
    *sequence = paf_draw::next_sequence(*sequence, &composed);
    let count = composed.items.len();
    items.extend(composed.items);
    Ok(count)
}

fn draw_portrait(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    assets: &CampDynamicPage,
    plate: &paf::Paf,
    anchor: [i16; 2],
    character: u16,
    variant: u8,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_face_icon(
        items,
        images,
        &assets.faces,
        plate,
        3,
        anchor,
        character,
        variant,
        sequence,
        diagnostics,
    )
}

/// One character's camp face tile as RGBA, alpha still GS-stored. `None` when
/// the archive has no alias for it.
pub(crate) fn face_icon_rgba(
    faces: &FaceIcons,
    character: u16,
    variant: u8,
) -> io::Result<Option<lycoris_formats::fis::RgbaImage>> {
    let Some(face) = faces.icon(character, variant)? else {
        return Ok(None);
    };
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
    face.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)
        .map(Some)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_face_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    faces: &FaceIcons,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    character: u16,
    variant: u8,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let prims = primitives(plate);
    let Some(primitive) = prims.get(index) else {
        return Ok(0);
    };
    let Some(rgba) = face_icon_rgba(faces, character, variant)? else {
        diagnostics.push(format!(
            "[overlay.camp-face-missing] source alias for character {character}"
        ));
        return Ok(0);
    };
    let key = TextureKey {
        id: FIRST_KEY + 0x0020_0000 + u64::from(character) + (u64::from(variant) << 12),
        revision: 1,
    };
    if !images.iter().any(|held| held.key == key) {
        images.push(OverlayImage::new(key, &rgba)?);
    }
    let uv = sprites::page_uv([0, 0], primitive.size, rgba.dimensions)?;
    let rect = sprites::plane_sprite(
        [
            primitive.position[0].saturating_add(anchor[0]),
            primitive.position[1].saturating_add(anchor[1]),
        ],
        [0, 0],
        primitive.size,
        primitive.scale,
    )
    .rect;
    let mut quad = overlay::plane_quad(
        rect,
        [primitive.colour; 4],
        Some(TextureRef { key, uv }),
        u16::try_from(primitive.depth).unwrap_or(995),
        *sequence,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    *sequence = sequence.saturating_add(1);
    Ok(1)
}

pub(crate) fn draw_laid(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    laid: LaidPage,
    key: u64,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_laid_with_local(
        items,
        images,
        font,
        None,
        raster,
        plate,
        index,
        anchor,
        laid,
        key,
        None,
        camp_text_bank(),
        sequence,
        diagnostics,
    )
}

#[must_use]
pub(crate) fn reflect_glyph_colour(object: u32, message: Option<u32>, glyph: u32) -> u32 {
    match message {
        Some(0x8080_8080) => (object & 0xFF00_0000) | (glyph & 0x00FF_FFFF),
        Some(word) if word != 0 && word != u32::MAX => {
            (object & 0xFF00_0000) | (word & 0x00FF_FFFF)
        }
        _ => object,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_laid_with_local(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    laid: LaidPage,
    key: u64,
    message_colour: Option<u32>,

    bank: usize,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_laid_with(
        items,
        images,
        plate,
        index,
        anchor,
        laid,
        message_colour,
        false,
        bank,
        sequence,
        diagnostics,
        |laid| {
            let slots = page_slots(laid, laid.drawn, bank);
            build_atlases(font, local_tiles, &slots, key, raster)
        },
    )
}

/// [`draw_laid_with_local`] for text that carries button glyphs: those keep
/// their own colours, as in the message windows, while the words take the
/// object's colour.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_laid_with_buttons(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    laid: LaidPage,
    key: u64,
    bank: usize,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_laid_with(
        items,
        images,
        plate,
        index,
        anchor,
        laid,
        None,
        true,
        bank,
        sequence,
        diagnostics,
        |laid| {
            let slots = page_slots(laid, laid.drawn, bank);
            build_atlases(font, None, &slots, key, raster)
        },
    )
}

/// [`draw_laid_with_local`] with the atlases `atlases` gives for the placed
/// page.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_laid_with(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    mut laid: LaidPage,
    message_colour: Option<u32>,
    buttons_own_colour: bool,
    bank: usize,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
    atlases: impl FnOnce(&LaidPage) -> io::Result<(text_layout::AtlasSet, Vec<OverlayImage>)>,
) -> io::Result<usize> {
    let prims = primitives(plate);
    let Some(primitive) = prims.get(index) else {
        return Ok(0);
    };
    let origin = [
        i32::from(primitive.position[0]) + i32::from(anchor[0]),
        i32::from(primitive.position[1]) + i32::from(anchor[1]),
    ];
    let shift = number_law::reflect_sprite_shift(&laid, origin, number_law::MSG_ALIGN_OFFSET_X);
    lycoris_engine::message::window::translate_page(&mut laid, shift);

    let (atlases, uploads) = atlases(&laid)?;
    for image in uploads {
        if !images.iter().any(|held| held.key == image.key) {
            images.push(image);
        }
    }
    let mut missing = Vec::new();
    let glyphs = text_layout::page_quads_in_bank(&laid, &atlases, laid.drawn, bank, &mut missing)?;
    for glyph in &glyphs {
        items.push(overlay::glyph_quad_at(
            glyph.rect,
            if buttons_own_colour
                && glyph.slot.source == lycoris_formats::font::GLYPH_SOURCE_FONT_MEMBER0
            {
                reflect_glyph_colour(primitive.colour, Some(0x8080_8080), glyph.colour)
            } else {
                reflect_glyph_colour(primitive.colour, message_colour, glyph.colour)
            },
            glyph.texture,
            u16::try_from(primitive.depth).unwrap_or(995),
            *sequence,
        ));
        *sequence = sequence.saturating_add(1);
    }
    if !missing.is_empty() {
        diagnostics.push(format!(
            "[overlay.camp-dynamic-glyph-missing] object{} has {} unmapped words",
            index + 1,
            missing.len()
        ));
    }
    Ok(glyphs.len())
}

pub(crate) fn draw_words(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    words: &[u16],
    key: u64,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let prims = primitives(plate);
    let Some(primitive) = prims.get(index) else {
        return Ok(0);
    };
    let words: Vec<_> = words
        .iter()
        .copied()
        .take_while(|word| *word != 0)
        .collect();
    if words.is_empty() {
        return Ok(0);
    }
    let metrics = SpacingTable::new(font);
    let laid = lay_words(&words, camp_text_style(primitive.scale), &metrics)?;
    draw_laid(
        items,
        images,
        font,
        raster,
        plate,
        index,
        anchor,
        laid,
        key,
        sequence,
        diagnostics,
    )
}

/// `draw_words` for a camp message object the engine ran through the text
/// pool: a message with no slot draws nothing (no sprites are attached), and
/// a glyph that found no cell has no sprite while the pen still moves one
/// glyph box, as `layout_page_dropping` lays it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_pool_words(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    words: &[u16],
    text: Option<&CampMsgText>,
    key: u64,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let Some(text) = text else {
        return draw_words(
            items,
            images,
            font,
            raster,
            plate,
            index,
            anchor,
            words,
            key,
            sequence,
            diagnostics,
        );
    };
    if !text.shown() {
        return Ok(0);
    }
    let prims = primitives(plate);
    let Some(primitive) = prims.get(index) else {
        return Ok(0);
    };
    let words: Vec<_> = words
        .iter()
        .copied()
        .take_while(|word| *word != 0)
        .collect();
    if words.is_empty() {
        return Ok(0);
    }
    let dropped: std::collections::BTreeSet<usize> = (0..words.len())
        .filter(|glyph| !text.glyph_shown(*glyph))
        .collect();
    let metrics = SpacingTable::new(font);
    let mut stream = Vec::new();
    stream
        .try_reserve_exact(words.len() * 2)
        .map_err(io::Error::other)?;
    for word in &words {
        stream.extend_from_slice(&word.to_le_bytes());
    }
    let tokens = lycoris_engine::message::tokens::walk_tokens(&stream, 0, MAX_TOKENS)?;
    let laid = lycoris_engine::message::layout::layout_page_dropping(
        &tokens,
        camp_text_style(primitive.scale),
        [0, 0],
        &metrics,
        &dropped,
    );
    draw_laid(
        items,
        images,
        font,
        raster,
        plate,
        index,
        anchor,
        laid,
        key,
        sequence,
        diagnostics,
    )
}

pub fn draw_vp_gauge(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    gauge_plate: &paf::Paf,
    value: u8,
    mode: DisplayMode,
    alias_offset: [i16; 2],
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let ratio = f32::from(value) / 100.0;
    let start = items.len();
    draw_source_object(
        items,
        images,
        page11,
        gauge_plate,
        2,
        alias_offset,
        Some(ratio),
        None,
        sequence,
        diagnostics,
    )?;
    widen_native_primitive(&mut items[start..], mode, gauge_plate, 2);
    if let Some(number) = primitives(gauge_plate).get(3) {
        let start = items.len();
        draw_number(
            items,
            images,
            page11,
            number,
            alias_offset,
            i64::from(value),
            3,
            None,
            sequence,
        )?;
        widen_native_primitive(&mut items[start..], mode, gauge_plate, 3);
    } else {
        diagnostics.push("[overlay.camp-vp-number-missing] PAF502 object4".to_owned());
    }
    diagnostics.push(format!(
        "[overlay.camp-vp-live] value {value}, PAF502 objects3–4, {} quads",
        items.len() - before
    ));
    Ok(items.len() - before)
}

pub fn draw_card(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    assets: &CampDynamicPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    anchor: [i16; 2],
    alias_offset: [i16; 2],
    card: &CampPartyCard,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_card_with_hp(
        items,
        images,
        page11,
        assets,
        font,
        raster,
        plate,
        anchor,
        alias_offset,
        card,
        None,
        mode,
        sequence,
        diagnostics,
    )
}

/// A number colour other than 0 or -1 keeps the template's alpha and
/// replaces its RGB.
#[must_use]
pub(crate) fn reflect_number_colour(template: u32, colour: u32) -> u32 {
    if colour == 0 || colour == u32::MAX {
        template
    } else {
        (template & 0xFF00_0000) | (colour & 0x00FF_FFFF)
    }
}

/// `draw_card` with Camp Use's grow-mode object 13, which the item window's
/// character card sets after the base update.
#[allow(clippy::too_many_arguments)]
pub fn draw_card_with_hp(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    assets: &CampDynamicPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    anchor: [i16; 2],
    alias_offset: [i16; 2],
    card: &CampPartyCard,
    hp_number: Option<CampUseHpNumber>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_card_with_text(
        items,
        images,
        page11,
        assets,
        font,
        raster,
        plate,
        anchor,
        alias_offset,
        card,
        hp_number,
        None,
        mode,
        sequence,
        diagnostics,
    )
}

/// The text of one character status card as the engine's text pool left it:
/// object 10's name and object 14's skill name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardText {
    pub name: CampMsgText,
    pub skill: CampMsgText,
}

/// `draw_card_with_hp` that leaves out what the text pool refused when
/// `text` is given.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_card_with_text(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    assets: &CampDynamicPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    anchor: [i16; 2],
    alias_offset: [i16; 2],
    card: &CampPartyCard,
    hp_number: Option<CampUseHpNumber>,
    text: Option<&CardText>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let anchor = [
        anchor[0].saturating_add(alias_offset[0]),
        anchor[1].saturating_add(alias_offset[1]),
    ];
    let before = items.len();
    let start = items.len();
    draw_portrait(
        items,
        images,
        assets,
        plate,
        anchor,
        card.character,
        card.face_variant,
        sequence,
        diagnostics,
    )?;
    widen_native_primitive(&mut items[start..], mode, plate, 3);
    // Object 6 (index 5) shows the character's ailment icon.
    let start = items.len();
    draw_queer_icon(
        items,
        images,
        page11,
        &assets.queer_icons,
        plate,
        5,
        anchor,
        card.ailment,
        sequence,
        diagnostics,
    )?;
    widen_native_primitive(&mut items[start..], mode, plate, 5);
    let prims = primitives(plate);
    if let Some(level) = prims.get(8) {
        let start = items.len();
        draw_number(
            items,
            images,
            page11,
            level,
            anchor,
            i64::from(card.level),
            2,
            None,
            sequence,
        )?;
        widen_native_primitive(&mut items[start..], mode, plate, 8);
    }
    let start = items.len();
    draw_pool_words(
        items,
        images,
        font,
        raster,
        plate,
        9,
        anchor,
        &card.name_words,
        text.map(|text| &text.name),
        FIRST_KEY + 0x0040_0000 + (u64::from(card.character) << 8),
        sequence,
        diagnostics,
    )?;
    widen_native_primitive(&mut items[start..], mode, plate, 9);
    if prims.get(11).is_some() {
        let ratio = if card.max_hp == 0 {
            0.0
        } else {
            (card.hp as f32 / card.max_hp as f32).clamp(0.0, 1.0)
        };
        let start = items.len();
        draw_source_object(
            items,
            images,
            page11,
            plate,
            11,
            anchor,
            Some(ratio),
            None,
            sequence,
            diagnostics,
        )?;
        widen_native_primitive(&mut items[start..], mode, plate, 11);
    }
    if let Some(&hp) = prims.get(12) {
        // Grow mode: HP and maximum HP over four digits in the given colour;
        // a negative value clears the number and draws nothing.
        let (primitive, value, maximum) = match hp_number {
            Some(number) => (
                crate::item_window_draw::CardPrimitive {
                    colour: reflect_number_colour(hp.colour, number.colour),
                    ..hp
                },
                i64::from(number.hp),
                i64::from(number.max),
            ),
            None => (hp, i64::from(card.hp), i64::from(card.max_hp)),
        };
        let start = items.len();
        if value >= 0 {
            // Values past 9999 (a monster's HP) take more columns, rightwards.
            let digits = value.max(maximum).max(1).ilog10() as u8 + 1;
            draw_number(
                items,
                images,
                page11,
                &primitive,
                anchor,
                value,
                digits.max(4),
                Some(maximum),
                sequence,
            )?;
        }
        widen_native_primitive(&mut items[start..], mode, plate, 12);
    }
    // A skill-name message the pool gave no slot has no sprites.
    let skill_shown = text.is_none_or(|text| text.skill.shown());
    if let Some(raw) = u8::try_from(card.skill)
        .ok()
        .filter(|_| skill_shown)
        .and_then(|skill| assets.skills.packet(skill))
    {
        let style = prims
            .get(13)
            .map_or_else(|| camp_text_style([1.0, 1.0]), |p| camp_text_style(p.scale));
        let packet = MessagePacket::parse(usize::from(card.skill - 1), raw, style, MAX_TOKENS)?;
        let metrics = SpacingTable::new(font);
        // Glyphs the pool found no cell for keep their place but draw nothing.
        let page = match text {
            Some(text) => {
                packet.simple_page_dropping([0, 0], style, &metrics, &text.skill.dropped_set())
            }
            None => packet.simple_page_with_style([0, 0], style, &metrics),
        };
        let start = items.len();
        draw_laid_with_local(
            items,
            images,
            font,
            assets.skills.local_tiles(),
            raster,
            plate,
            13,
            anchor,
            page,
            FIRST_KEY + 0x0060_0000 + (u64::from(card.character) << 8),
            None,
            camp_text_bank(),
            sequence,
            diagnostics,
        )?;
        widen_native_primitive(&mut items[start..], mode, plate, 13);
    }
    for star in 0..5usize {
        let colour = if card.skill_rank == 5 {
            Some(0x8005_3264)
        } else if star < usize::from(card.skill_rank) {
            Some(0x8000_6480)
        } else {
            None
        };
        let start = items.len();
        draw_source_object(
            items,
            images,
            page11,
            plate,
            14 + star,
            anchor,
            None,
            colour,
            sequence,
            diagnostics,
        )?;
        widen_native_primitive(&mut items[start..], mode, plate, 14 + star);
    }
    if let Some(number) = prims.get(20) {
        let start = items.len();
        draw_number(
            items,
            images,
            page11,
            number,
            anchor,
            assets.next_experience(card),
            7,
            None,
            sequence,
        )?;
        widen_native_primitive(&mut items[start..], mode, plate, 20);
    }
    diagnostics.push(format!("[overlay.camp-party-live] character {} level {} HP {}/{} rank {} source name words and face, {} quads", card.character, card.level, card.hp, card.max_hp, card.skill_rank, items.len()-before));
    Ok(items.len() - before)
}

#[cfg(test)]
#[path = "../tests/unit/camp_dynamic_draw/tests.rs"]
mod tests;
