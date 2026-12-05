use crate::item_window_draw::{
    CARD_FIRST_SEQUENCE, CampCardPage, CardRun, animated_setup, camp_text_style, draw_card_runs,
    draw_select_number, draw_select_primitive, lay_words_dropping, primitives,
    replay_paf_animation, select_asset_run_pooled,
};
use crate::live_message::{GlyphRaster, PAGE_FIRST_KEY};
use lycoris_core::GameBuild;
use lycoris_engine::message::window_manager::field_text::{FieldTextSnapshot, FieldWindowKey};
use lycoris_engine::message::{
    camp_windows as law,
    field_item_get::{ItemGetPhase, ItemGetSnapshot},
    layout::SpacingTable,
    window::translate_page,
};
use lycoris_formats::font::Font;
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    sprites,
};
use std::io;

/// Center the complete item-get row in the plate, respecting the source
/// language's phrase order. A Japanese currency row reserves all digit slots.
fn item_get_row_positions(
    build: GameBuild,
    plate_x: i32,
    plate_width: i32,
    caption_width: i32,
    value_width: i32,
) -> [i32; 2] {
    let start = (plate_x as f32 + (plate_width - caption_width - value_width) as f32 / 2.0)
        .round_ties_even() as i32;
    if build == GameBuild::Japan {
        [start + value_width, start]
    } else {
        [start, start + caption_width]
    }
}

pub fn draw_field_item_get(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    state: &ItemGetSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    draw_field_item_get_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        widescreen,
        diagnostics,
        None,
    )
}

/// [`draw_field_item_get`] with the text pool's answers for the item-get card's
/// messages (object 5 the item name, object 6 the caption): no slot -> left
/// out, dropped glyphs no sprite.
#[allow(clippy::too_many_arguments)]
pub fn draw_field_item_get_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    state: &ItemGetSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    let pool = |object: u8| text.and_then(|text| text.find(FieldWindowKey::ItemGetCard, object));
    let revise = |id: u16| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let Some(base) = page.member(revise(180)) else {
        return Ok(());
    };
    // Deleted, the card's exit plays on from where its entry stood.
    let entry = match state.phase {
        ItemGetPhase::Active => f32::MAX,
        ItemGetPhase::Exiting => state.exit_entry(),
        _ => state.clock(),
    };
    let mut setup = animated_setup(page, base, revise(182), revise(184), entry, false);
    if state.phase == ItemGetPhase::Exiting
        && let Some(exit) = page.member(revise(184))
    {
        // A delete during the exit plays it again from where it stood.
        for earlier in state.earlier_exits() {
            replay_paf_animation(&mut setup, exit, earlier);
        }
        replay_paf_animation(&mut setup, exit, state.clock());
    }
    let prims = primitives(&setup);
    let shift = page.setup_offset(revise(180), widescreen);
    let mut seq = CARD_FIRST_SEQUENCE + 0x70000;
    for object in [1, 2] {
        draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
    }
    let mut runs = Vec::<CardRun>::new();
    select_asset_run_pooled(
        &mut runs,
        font,
        &prims,
        6,
        page.packet_asset(23),
        shift,
        None,
        pool(6),
    )?;
    if state.abstraction == 0
        && let Some(p) = prims.get(4)
        && pool(5).is_none_or(|name| name.shown())
    {
        let mut laid = lay_words_dropping(
            &page.item_names.words(
                u16::try_from(state.item)
                    .map_err(|_| io::Error::other("item name index exceeds u16"))?,
            ),
            camp_text_style(p.scale),
            &SpacingTable::new(font),
            &pool(5).map(|name| name.dropped_set()).unwrap_or_default(),
        )?;
        let delta = law::reflect_sprite_shift(
            &laid,
            [
                i32::from(p.position[0]) + i32::from(shift[0]),
                i32::from(p.position[1]) + i32::from(shift[1]),
            ],
            law::MSG_ALIGN_OFFSET_X,
        );
        translate_page(&mut laid, delta);
        runs.push(CardRun {
            local_tiles: None,
            priority: crate::item_window_draw::select_priority(p),
            object: 5,
            width: laid.extent[0],
            page: laid,
            colour: p.colour,
        });
    }
    let caption_width = runs.iter().find(|r| r.object == 6).map_or(0, |r| r.width);
    let name_width = runs.iter().find(|r| r.object == 5).map_or(0, |r| r.width);
    if let Some(plate) = prims.get(1) {
        let plate_width = sprites::scaled_extent(plate.size[0], plate.scale[0]);
        let plate_x = i32::from(plate.position[0]) + i32::from(shift[0]);
        let mut number_geometry = None;
        // Parameter 0 shows the name (object 5) and hides the mark; any other
        // value shows the number (object 3, eight digits) and the mark.
        let tail_width = if state.abstraction == 0 {
            name_width
        } else {
            if let (Some(number), Some(marker)) = (prims.get(2), prims.get(3)) {
                let value = i64::from(state.item as i32);
                let digits = law::number_digits(value, 8, number.scale[0]);
                let pitch = (f32::from(law::NUMBER_TEX_INFO.width) * number.scale[0]) as i32;
                let full = pitch * 8;
                let first = digits.iter().find(|d| !d.hidden).map_or(full, |d| d.x);
                let visible = full - first;
                let marker_width = sprites::scaled_extent(marker.size[0], marker.scale[0]);
                number_geometry = Some((*number, *marker, value, full, first));
                if font.build() == GameBuild::Japan {
                    full + marker_width
                } else {
                    visible + marker_width
                }
            } else {
                0
            }
        };
        let japan = font.build() == GameBuild::Japan;
        // The EE's float centring and truncating conversions
        // (field_item_get::*_text_positions). The Japan arm keeps its own row.
        let mut usa_number_x = None;
        let [caption_x, value_x] = if japan {
            item_get_row_positions(
                font.build(),
                plate_x,
                plate_width,
                caption_width,
                tail_width,
            )
        } else if state.abstraction == 0 {
            let [caption, name] = lycoris_engine::message::field_item_get::item_text_positions(
                plate_x,
                plate_width,
                caption_width,
                name_width,
            );
            [i32::from(caption), i32::from(name)]
        } else if state.abstraction == 1
            && let Some((_, marker, _, full, first)) = number_geometry
        {
            let marker_width = sprites::scaled_extent(marker.size[0], marker.scale[0]);
            let [caption, number, mark] =
                lycoris_engine::message::field_item_get::money_text_positions(
                    plate_x,
                    plate_width,
                    caption_width,
                    full,
                    full - first,
                    marker_width,
                );
            usa_number_x = Some((i32::from(number), i32::from(mark)));
            [i32::from(caption), i32::from(number) + first]
        } else {
            item_get_row_positions(
                font.build(),
                plate_x,
                plate_width,
                caption_width,
                tail_width,
            )
        };
        // A parameter other than 0 and 1 leaves
        // every object where the setup put it.
        let repositions = japan || state.abstraction <= 1;
        for run in runs.iter_mut().filter(|_| repositions) {
            let x = if run.object == 6 { caption_x } else { value_x };
            let y = prims
                .get(usize::from(run.object) - 1)
                .map_or(0, |p| i32::from(p.position[1]) + i32::from(shift[1]));
            let delta = law::reflect_sprite_shift(&run.page, [x, y], law::MSG_ALIGN_OFFSET_X);
            translate_page(&mut run.page, delta);
        }
        if let Some((mut number, marker, value, full, first)) = number_geometry {
            let number_x = if !repositions {
                // Not moved by the text-position reset: the setup's place.
                i32::from(number.position[0]) + i32::from(shift[0])
            } else {
                value_x
                    - if font.build() == GameBuild::Japan {
                        0
                    } else {
                        first
                    }
            };
            let marker_x = if repositions {
                usa_number_x.map_or(number_x + full, |(_, mark)| mark)
            } else {
                i32::from(marker.position[0]) + i32::from(shift[0])
            };
            number.position[0] = number_x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            draw_select_number(
                items,
                images,
                page,
                &number,
                value,
                8,
                [0, shift[1]],
                &mut seq,
            )?;
            let marker_shift = [
                (marker_x - i32::from(marker.position[0]))
                    .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                shift[1],
            ];
            draw_select_primitive(items, images, page, &setup, 4, marker_shift, &mut seq)?;
        }
    }
    draw_card_runs(
        items,
        images,
        font,
        raster,
        &runs,
        PAGE_FIRST_KEY + 0x0042_0000,
        &mut seq,
    )?;
    diagnostics.push(format!(
        "[overlay.item-get10] abstraction {} item {} {:?} clock {:.1} result {}",
        state.abstraction,
        state.item,
        state.phase,
        state.clock(),
        state.result
    ));
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/field_item_get_draw/tests.rs"]
mod tests;
