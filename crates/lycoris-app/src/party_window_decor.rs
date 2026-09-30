use crate::item_window_draw::{
    CARD_CONTENT_PRIORITY, CampCardPage, camp_page_reference, camp_priority, camp_text_bank,
    camp_text_style, primitives,
};
use crate::live_message::{GlyphRaster, MAX_TOKENS, PAGE_FIRST_KEY, build_atlases, page_slots};
use lycoris_engine::message::{
    MessagePacket,
    camp_windows::{self as law, CampCardState, PartyFocus, PartyPanel},
    layout::SpacingTable,
};
use lycoris_formats::{font::Font, paf};
use lycoris_render::{
    blend::BlendMode,
    overlay::{self, OverlayImage, OverlayItem, PlaneRect, TextureRef},
    paf_draw, sprites, text_layout,
};
use std::io;

const SORT_SETUP_PAF: u16 = 388;
const SORT_ENTRY_PAF: u16 = 390;
const ARROW_SETUP_PAF: u16 = 234;
const SORT_FIRST_PACKET: u16 = 47;
const SORT_MODE_COUNT: u8 = 8;
const SORT_TEXT_OBJECT: usize = 0;
const SORT_LEFT_OBJECT: usize = 1;
const SORT_RIGHT_OBJECT: usize = 2;
const DECOR_FIRST_SEQUENCE: u32 = 12_288;
const SORT_ATLAS_FIRST_KEY: u64 = PAGE_FIRST_KEY + 0x0012_0000;
const ARROW_FADE_STEP: u8 = 7;
const ARROW_FADE_FRAMES: u8 = 10;
const ARROW_LOOP_FRAMES: u8 = 33;
const ARROW_RGB: u32 = 0x00c8_c8c8;

/// Draw the manager-owned decorations once, alongside the Friends card.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_party_decor(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    card: &CampCardState,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    if !card.visible || card.party_panel != Some(PartyPanel::Friends) {
        return Ok(());
    }

    let sequence = draw_sort_header(
        items,
        images,
        page,
        font,
        raster,
        card,
        widescreen,
        DECOR_FIRST_SEQUENCE,
        diagnostics,
    )?;
    draw_centre_arrow(items, images, page, card, widescreen, sequence, diagnostics)
}

#[allow(clippy::too_many_arguments)]
fn draw_sort_header(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    card: &CampCardState,
    widescreen: bool,
    mut sequence: u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<u32> {
    let Some(setup) = page.member(SORT_SETUP_PAF) else {
        diagnostics.push(format!(
            "[overlay.party-sort-paf-unresolved] camp PAF member {SORT_SETUP_PAF} is absent"
        ));
        return Ok(sequence);
    };
    let prims = primitives(setup);
    let entry = entry_offset(page.member(SORT_ENTRY_PAF), card.clock());
    let setup_offset = page.setup_offset(SORT_SETUP_PAF, widescreen);
    let slide = [
        setup_offset[0].wrapping_add(entry[0]),
        setup_offset[1].wrapping_add(entry[1]),
    ];

    let icons = if card.party_focus == PartyFocus::Confirm {
        &[][..]
    } else {
        &[SORT_LEFT_OBJECT, SORT_RIGHT_OBJECT][..]
    };
    for &object in icons {
        let Some(primitive) = prims.get(object) else {
            diagnostics.push(format!(
                "[overlay.party-sort-object-unresolved] setup member {SORT_SETUP_PAF} has no object {}",
                object + 1
            ));
            continue;
        };
        let reference = match primitive.page {
            Some(word) => Some(camp_page_reference(page, word, images)?),
            None => None,
        };
        let mut overrides = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            prims.len()
        ];
        if let Some(over) = overrides.get_mut(object) {
            *over = paf_draw::PrimitiveOverride {
                show: true,
                translate: [sort_press_x(card, object), 0],
                ..Default::default()
            };
        }
        let draw = paf_draw::SequenceDraw {
            paf: setup,
            clock: 0.0,
            offset: [0, 0],
            seed: 0,
            priority: camp_priority(card, primitive, CARD_CONTENT_PRIORITY),
            colour: None,
            scale: None,
            translate: slide,
        };
        let composed = paf_draw::sequence_items_with(&draw, reference, sequence, &overrides)?;
        sequence = sequence.saturating_add(u32::try_from(composed.items.len()).unwrap_or(0));
        items.extend(composed.items);
    }

    let Some(primitive) = prims.get(SORT_TEXT_OBJECT) else {
        diagnostics.push(format!(
            "[overlay.party-sort-object-unresolved] setup member {SORT_SETUP_PAF} has no text object 1"
        ));
        return Ok(sequence);
    };
    let packet = SORT_FIRST_PACKET + u16::from(card.sort_mode % SORT_MODE_COUNT);
    let Some(bytes) = page.packet(packet) else {
        diagnostics.push(format!(
            "[overlay.party-sort-packet-unresolved] camp message 7 packet {packet} is absent"
        ));
        return Ok(sequence);
    };
    let style = camp_text_style(primitive.scale);
    let parsed = MessagePacket::parse(usize::from(packet), bytes, style, MAX_TOKENS)?;
    let metrics = SpacingTable::new(font);
    let mut laid = parsed.simple_page_with_style([0, 0], style, &metrics);
    let anchor = [
        i32::from(primitive.position[0]) + i32::from(slide[0]),
        i32::from(primitive.position[1]) + i32::from(slide[1]),
    ];
    let shift = law::reflect_sprite_shift(&laid, anchor, law::MSG_ALIGN_OFFSET_X);
    lycoris_engine::message::window::translate_page(&mut laid, shift);

    let bank = camp_text_bank();
    let slots = page_slots(&laid, laid.drawn, bank);
    let (atlases, atlas_images) = build_atlases(
        font,
        page.packet_tiles(packet),
        &slots,
        SORT_ATLAS_FIRST_KEY,
        raster,
    )?;
    for image in atlas_images {
        if !images.iter().any(|held| held.key == image.key) {
            images.push(image);
        }
    }
    let mut missing = Vec::new();
    let glyphs = text_layout::page_quads_in_bank(&laid, &atlases, laid.drawn, bank, &mut missing)?;
    for glyph in &glyphs {
        items.push(overlay::glyph_quad_at(
            glyph.rect,
            primitive.colour,
            glyph.texture,
            camp_priority(card, primitive, CARD_CONTENT_PRIORITY),
            sequence,
        ));
        sequence = sequence.saturating_add(1);
    }
    diagnostics.push(format!(
        "[overlay.party-sort] setup/entry PAF {SORT_SETUP_PAF}/{SORT_ENTRY_PAF}, packet {packet}, mode {}, slide {slide:?}, two icon objects, {} glyph(s) (usa party select sort type window)",
        card.sort_mode,
        glyphs.len()
    ));
    Ok(sequence)
}

fn draw_centre_arrow(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    card: &CampCardState,
    widescreen: bool,
    sequence: u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(setup) = page.member(ARROW_SETUP_PAF) else {
        diagnostics.push(format!(
            "[overlay.party-arrow-paf-unresolved] camp PAF member {ARROW_SETUP_PAF} is absent"
        ));
        return Ok(());
    };
    let evaluated = setup.evaluate(0.0, [0, 0]);
    let Some(source) = evaluated.primitives.first() else {
        diagnostics.push(
            "[overlay.party-arrow-object-unresolved] setup member 234 has no object 1".to_owned(),
        );
        return Ok(());
    };
    let Some(primitive) = primitives(setup).first().copied() else {
        return Ok(());
    };
    let (Some(word), Some(position), Some(source_uv), Some(origin), Some(size)) = (
        source.page(),
        source.position,
        source.source_uv,
        source.origin,
        source.size,
    ) else {
        diagnostics.push(
            "[overlay.party-arrow-object-unresolved] setup member 234 lacks sprite geometry or texture"
                .to_owned(),
        );
        return Ok(());
    };
    if source
        .angle
        .is_none_or(|angle| (angle.abs() - std::f32::consts::PI).abs() > 0.001)
    {
        diagnostics.push(format!(
            "[overlay.party-arrow-angle-unresolved] setup member 234 angle {:?} is not native pi",
            source.angle
        ));
        return Ok(());
    }
    let reference = camp_page_reference(page, word, images)?;

    // Setup234 creates the sprite at (-12,-27), UV(128,64), origin(17,16),
    // size32, angle pi, page14, RGB200 and alpha0. Fade236 raises alpha by
    // seven for ten frames. Loop244 then adds x on frames1..16 and subtracts
    // it on frames17..32, returning to zero over its 33-frame period.
    let clock = card.clock().max(0.0);
    let fade_step = (clock.floor() as u32).min(u32::from(ARROW_FADE_FRAMES));
    let alpha = u8::try_from(fade_step * u32::from(ARROW_FADE_STEP)).unwrap_or(70);
    let loop_clock = (clock - f32::from(ARROW_FADE_FRAMES)).max(0.0);
    let phase = (loop_clock.floor() as u32) % u32::from(ARROW_LOOP_FRAMES);
    let bob = if phase <= 16 {
        i16::try_from(phase).unwrap_or(16)
    } else {
        i16::try_from(32 - phase).unwrap_or(0)
    };
    let scale_x = arrow_scale_x(card);
    let alias = page.setup_offset(ARROW_SETUP_PAF, widescreen);
    let x = i32::from(position[0]) + i32::from(alias[0]) + i32::from(bob);
    let y = i32::from(position[1]) + i32::from(alias[1]);

    let Some((left, right)) = rotated_arrow_x(x, origin[0], size[0], scale_x) else {
        return Ok(());
    };
    let top = y + i32::from(origin[1]) - i32::from(size[1]);
    let bottom = y + i32::from(origin[1]);
    let base_uv = sprites::page_uv(source_uv, size, reference.dimensions)?;
    let uv = if scale_x < 0.0 {
        [base_uv[0], base_uv[3], base_uv[2], base_uv[1]]
    } else {
        [base_uv[2], base_uv[3], base_uv[0], base_uv[1]]
    };
    let colour = ARROW_RGB | (u32::from(alpha) << 24);
    let mut item = overlay::plane_quad(
        PlaneRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        },
        [colour; 4],
        Some(TextureRef {
            key: reference.key,
            uv,
        }),
        camp_priority(card, &primitive, CARD_CONTENT_PRIORITY.saturating_sub(1)),
        sequence,
    );
    item.alpha = overlay::fade_alpha();
    item.blend = BlendMode::Alpha;
    items.push(item);
    diagnostics.push(format!(
        "[overlay.party-arrow] setup/fade/loop PAF 234/236/244, alias {alias:?}, focus {:?}, scaleX {scale_x}, alpha {alpha}, x phase {bob} (usa party arrow)",
        card.party_focus
    ));
    Ok(())
}

fn rotated_arrow_x(x: i32, origin: u16, size: u16, scale_x: f32) -> Option<(i32, i32)> {
    let scaled_origin = sprites::scaled_extent(origin, scale_x);
    let scaled_size = sprites::scaled_extent(size, scale_x);
    if scaled_size == 0 {
        return None;
    }
    Some(if scale_x < 0.0 {
        (x - scaled_origin, x + scaled_size - scaled_origin)
    } else {
        (x + scaled_origin - scaled_size, x + scaled_origin)
    })
}
/// PAF398/400: clock0 preserves the icon anchor; frames1..10 move one plane
/// unit per Run, and frames11..20 return it. The direction remains published
/// after the 21-frame member ends, so clocks outside its duration contribute
/// no translation.
fn sort_press_x(card: &CampCardState, object: usize) -> i16 {
    let direction = card.party_sort_press;
    if !matches!(
        (direction, object),
        (-1, SORT_LEFT_OBJECT) | (1, SORT_RIGHT_OBJECT)
    ) {
        return 0;
    }
    let frame = card.party_sort_press_clock().floor().max(0.0) as u32;
    let distance = match frame {
        0 => 0,
        1..=10 => frame,
        11..=20 => 20 - frame,
        _ => 0,
    };
    i16::try_from(distance).unwrap_or(0) * i16::from(direction)
}

/// PAF240/242: the destination sign is the final scale. Member240 takes the
/// Current arrow from +1 to -1 for Friends; member242 takes it from -1 to +1
/// for Current. Both keep the source value at clock0 and apply eight 0.25
/// steps at clocks1..8.
fn arrow_scale_x(card: &CampCardState) -> f32 {
    let destination = card.party_focus_turn;
    if destination == 0 {
        return if card.party_focus == PartyFocus::Friends {
            -1.0
        } else {
            1.0
        };
    }
    let frame = card.party_focus_turn_clock().floor().clamp(0.0, 8.0);
    if destination < 0 {
        1.0 - 0.25 * frame
    } else {
        -1.0 + 0.25 * frame
    }
}
fn entry_offset(entry: Option<&paf::Paf>, clock: f32) -> [i16; 2] {
    let Some(entry) = entry else {
        return [0, 0];
    };
    let at = clock.clamp(0.0, f32::from(entry.duration));
    entry
        .evaluate(at, [0, 0])
        .primitives
        .first()
        .and_then(|primitive| primitive.position)
        .unwrap_or([0, 0])
}

#[cfg(test)]
#[path = "../tests/unit/party_window_decor/tests.rs"]
mod tests;
