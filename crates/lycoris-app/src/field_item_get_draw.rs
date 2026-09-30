use crate::item_window_draw::{
    CARD_FIRST_SEQUENCE, CampCardPage, CardRun, animated_setup, camp_text_style, draw_card_runs,
    draw_select_number, draw_select_primitive, lay_words, primitives, select_asset_run,
};
use crate::live_message::{GlyphRaster, PAGE_FIRST_KEY};
use lycoris_core::GameBuild;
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
    let clock = if state.phase == ItemGetPhase::Active {
        f32::MAX
    } else {
        state.clock()
    };
    let setup = animated_setup(
        page,
        base,
        revise(182),
        revise(184),
        clock,
        state.phase == ItemGetPhase::Exiting,
    );
    let prims = primitives(&setup);
    let shift = page.setup_offset(revise(180), widescreen);
    let mut seq = CARD_FIRST_SEQUENCE + 0x70000;
    for object in [1, 2] {
        draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
    }
    let mut runs = Vec::<CardRun>::new();
    select_asset_run(
        &mut runs,
        font,
        &prims,
        6,
        page.packet_asset(23),
        shift,
        None,
    )?;
    if state.abstraction == 0
        && let Some(p) = prims.get(4)
    {
        let mut laid = lay_words(
            &page.item_names.words(
                u16::try_from(state.item)
                    .map_err(|_| io::Error::other("item name index exceeds u16"))?,
            ),
            camp_text_style(p.scale),
            &SpacingTable::new(font),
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
        let tail_width = if state.abstraction == 0 {
            name_width
        } else if state.abstraction == 1 {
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
        } else {
            0
        };
        let [caption_x, value_x] = item_get_row_positions(
            font.build(),
            plate_x,
            plate_width,
            caption_width,
            tail_width,
        );
        for run in &mut runs {
            let x = if run.object == 6 { caption_x } else { value_x };
            let y = prims
                .get(usize::from(run.object) - 1)
                .map_or(0, |p| i32::from(p.position[1]) + i32::from(shift[1]));
            let delta = law::reflect_sprite_shift(&run.page, [x, y], law::MSG_ALIGN_OFFSET_X);
            translate_page(&mut run.page, delta);
        }
        if let Some((mut number, marker, value, full, first)) = number_geometry {
            let number_x = value_x
                - if font.build() == GameBuild::Japan {
                    0
                } else {
                    first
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
            let marker_x = number_x + full;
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
