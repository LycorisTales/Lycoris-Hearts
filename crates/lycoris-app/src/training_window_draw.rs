//! Native Training list artwork (archive 8 members 320/322/324).
use crate::item_window_draw::{
    CARD_FIRST_SEQUENCE, CampCardPage, CardRun, animated_setup, camp_text_bank, draw_select_cursor,
    draw_select_primitive, primitives, replay_paf_animation, select_packet_run_pooled,
    select_words_run_pooled,
};
use crate::live_message::{PAGE_FIRST_KEY, build_atlases, page_slots};
use lycoris_engine::message::training_window::{TrainingPhase, TrainingSnapshot};
use lycoris_engine::message::window_manager::field_text::{FieldTextSnapshot, FieldWindowKey};
use lycoris_formats::font::Font;
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem},
    text_layout,
};
use std::{io, sync::Arc};

#[allow(clippy::too_many_arguments)]
pub fn draw_training(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &TrainingSnapshot,
    widescreen: bool,
    packet: impl FnMut(u16) -> io::Result<Option<Arc<[u8]>>>,
    diagnostics: &mut Vec<String>,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
) -> io::Result<()> {
    draw_training_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        widescreen,
        packet,
        diagnostics,
        cursor,
        None,
    )
}

/// [`draw_training`] with the text pool's answers for `CTraningMenuList`'s
/// messages (`field_text`).
#[allow(clippy::too_many_arguments)]
pub fn draw_training_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &TrainingSnapshot,
    widescreen: bool,
    mut packet: impl FnMut(u16) -> io::Result<Option<Arc<[u8]>>>,
    diagnostics: &mut Vec<String>,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    // During a scroll the rows keep the old page's messages and the
    // arriving row (objects 18 and 40) is DrawScrlItem's (`field_text`).
    let pool = |object: usize| {
        text.and_then(|text| text.find(FieldWindowKey::TrainingList, u8::try_from(object).ok()?))
    };
    if state.phase == TrainingPhase::Finished {
        return Ok(());
    }
    let revise = |id| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let Some(base) = page.member(revise(320)) else {
        return Ok(());
    };
    // Deleted, the list's exit plays on from where its entry stood.
    let entry = match state.phase {
        TrainingPhase::Active => f32::MAX,
        TrainingPhase::Exiting => state.exit_entry(),
        _ => state.phase_clock(),
    };
    let mut setup = animated_setup(page, base, revise(322), revise(324), entry, false);
    if let Some(old_first) = state.scroll_from {
        if let Some(reset) = page.member(revise(326)) {
            setup = reset.clone();
        }
        let animation = if state.first > old_first { 328 } else { 330 };
        if let Some(animation) = page.member(revise(animation)) {
            replay_paf_animation(&mut setup, animation, state.scroll_clock());
        }
    }
    // Deleted mid-scroll, the exit plays on from the scrolled pose.
    if state.phase == TrainingPhase::Exiting
        && let Some(exit) = page.member(revise(324))
    {
        replay_paf_animation(&mut setup, exit, state.phase_clock());
    }
    // After a held scroll the list's end PAF sets its whole pose again.
    if state.exit_scroll_end().is_some()
        && let Some(end) = page.member(revise(326))
    {
        setup = end.clone();
    }
    let prims = primitives(&setup);
    let shift = page.setup_offset(revise(320), widescreen);
    let mut seq = CARD_FIRST_SEQUENCE + 0x20000;
    for object in [1, 2, 3, 4, 5, 6, 7, 54] {
        draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
    }
    crate::item_window_draw::draw_list_scroll_hand(
        items,
        images,
        page,
        &setup,
        1,
        29,
        &state.hand,
        shift,
        &mut seq,
    )?;
    let mut runs = Vec::<CardRun>::new();
    for (object, id) in [(52, u16::from(state.weapon)), (53, 0)] {
        let bytes = packet(id)?;
        select_packet_run_pooled(
            &mut runs,
            font,
            &prims,
            object,
            bytes.as_deref(),
            shift,
            None,
            pool(object),
        )?;
    }
    for row in 0..if state.scroll_from.is_some() { 11 } else { 10 } {
        let lesson = if let Some(old_first) = state.scroll_from {
            if row == 10 {
                if state.first > old_first {
                    state.first + 9
                } else {
                    state.first
                }
            } else {
                old_first + row
            }
        } else {
            state.first + row
        };
        if lesson >= 20 {
            break;
        }

        let number = format!("{:02}", lesson + 1);
        let mut words = Vec::new();
        for digit in number.bytes() {
            if let Some(word) = font.glyph_for_shift_jis(0x0082 | (u16::from(digit + 31) << 8)) {
                words.push(word);
            }
        }
        words.push(0);
        select_words_run_pooled(
            &mut runs,
            font,
            &prims,
            8 + row,
            &words,
            shift,
            None,
            pool(8 + row),
        )?;
        if state.states[lesson] == 3 {
            draw_select_primitive(items, images, page, &setup, 19 + row, shift, &mut seq)?;
        }
        if let Some(id) = state.lesson_packet(lesson) {
            let bytes = packet(id)?;
            let before = runs.len();
            // The lesson name, unless ChangeQuestions replaced it.
            let name_pool = if state.states[lesson] < 2 {
                None
            } else {
                pool(30 + row)
            };
            select_packet_run_pooled(
                &mut runs,
                font,
                &prims,
                30 + row,
                bytes.as_deref(),
                shift,
                None,
                name_pool,
            )?;
            if state.states[lesson] < 2 && runs.len() != before {
                if let Some(question) = font.glyph_for_shift_jis(0x4881) {
                    let count = runs[before]
                        .page
                        .lines
                        .iter()
                        .map(|line| line.glyphs.len())
                        .sum::<usize>()
                        .min(20);
                    let mut masked = vec![question; count];
                    masked.push(0);
                    runs.pop();
                    select_words_run_pooled(
                        &mut runs,
                        font,
                        &prims,
                        30 + row,
                        &masked,
                        shift,
                        None,
                        pool(30 + row),
                    )?;
                }
            }
        }
    }
    // Deleted by the frame-out, the list keeps the cursor's point through its
    // exit, until it is destroyed; then only the hand is left.
    let exiting = state.phase == TrainingPhase::Exiting;
    let point_kept = exiting && !cursor.is_some_and(|c| c.hand.alone());
    if state.phase == TrainingPhase::Active || point_kept {
        let cursor_row = if let Some(old_first) = state.scroll_from {
            if state.first > old_first { 9 } else { 0 }
        } else {
            state.cursor.saturating_sub(state.first)
        };
        if let Some(target) = prims.get(40 + cursor_row) {
            draw_select_cursor(items, images, page, target, shift, &mut seq, cursor, true)?;
        }
    }
    let bank = camp_text_bank();
    let slots: Vec<_> = runs
        .iter()
        .flat_map(|run| page_slots(&run.page, run.page.drawn, bank))
        .collect();
    if !slots.is_empty() {
        let (atlases, textures) =
            build_atlases(font, None, &slots, PAGE_FIRST_KEY + 0x0050_0000, raster)?;
        for image in textures {
            if !images.iter().any(|held| held.key == image.key) {
                images.push(image);
            }
        }
        for run in &runs {
            for quad in text_layout::page_quads_in_bank(
                &run.page,
                &atlases,
                run.page.drawn,
                bank,
                &mut Vec::new(),
            )? {
                items.push(overlay::glyph_quad_at(
                    quad.rect,
                    run.colour,
                    quad.texture,
                    run.priority,
                    seq,
                ));
                seq += 1;
            }
        }
    }
    diagnostics.push(format!(
        "[overlay.training] weapon {} first {} cursor {} phase {:?}, source2 event packets",
        state.weapon, state.first, state.cursor, state.phase
    ));
    Ok(())
}
