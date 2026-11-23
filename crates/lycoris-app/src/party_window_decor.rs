use crate::item_window_draw::{
    CARD_CONTENT_PRIORITY, CampCardPage, camp_page_reference, camp_priority, primitives,
    replay_paf_animation,
};
use crate::live_message::GlyphRaster;
use lycoris_engine::message::camp_windows::{CampCardState, PartyFocus, PartyPanel, revise_paf_id};
use lycoris_formats::{font::Font, paf};
use lycoris_render::{
    blend::BlendMode,
    overlay::{self, OverlayImage, OverlayItem, PlaneRect, TextureRef},
    sprites,
};
use std::io;

const ARROW_SETUP_PAF: u16 = 234;
const DECOR_FIRST_SEQUENCE: u32 = 12_288;
const ARROW_FADE_STEP: u8 = 7;
const ARROW_FADE_FRAMES: u8 = 10;
const ARROW_LOOP_FRAMES: u8 = 33;
const ARROW_RGB: u32 = 0x00c8_c8c8;

/// A party-select list's (current party or friends) select or deselect PAF
/// over its posed setup. Each pair sets one primitive's texture word
/// outright, so the one last started is the whole of their pose.
pub(crate) fn compose_list_select(
    page: &CampCardPage,
    composed: &mut paf::Paf,
    card: &CampCardState,
    widescreen: bool,
) {
    let Some((id, clock)) = card.select_paf() else {
        return;
    };
    let wide = page
        .member(id.saturating_add(1))
        .is_some_and(|member| member.duration != u16::MAX);
    if let Some(animation) = page.member(revise_paf_id(id, widescreen, wide)) {
        replay_paf_animation(composed, animation, clock);
    }
}

/// Draw the manager-owned decorations once, alongside window 13's info card,
/// which stays until the frame-out after the lists are deleted.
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
    if !card.visible || card.window != 13 || card.party_panel != Some(PartyPanel::Info) {
        return Ok(());
    }

    // The sort line and its L1/R1 icons are the sort-type window's own
    // (`item_window_draw::draw_party_sort_type`); drawing them here as well
    // would double them.
    let _ = (font, raster);
    draw_centre_arrow(
        items,
        images,
        page,
        card,
        widescreen,
        DECOR_FIRST_SEQUENCE,
        diagnostics,
    )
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
    let clock = card.party_arrow_clock().max(0.0);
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
/// PAF 240/242: the destination sign is the final scale. Member 240 takes the
/// Current arrow from +1 to -1 for Friends; member 242 takes it from -1 to +1
/// for Current. Both keep the source value at clock 0 and apply eight 0.25
/// steps at clocks 1..8.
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
#[cfg(test)]
#[path = "../tests/unit/party_window_decor/tests.rs"]
mod tests;
