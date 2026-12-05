use crate::item_window_draw::{
    CARD_FIRST_SEQUENCE, CampCardPage, CardPrimitive, CardRun, animated_setup, draw_card_runs,
    draw_select_cursor, draw_select_primitive, primitives, replay_paf_animation,
    select_asset_run_pooled,
};
use crate::live_message::PAGE_FIRST_KEY;
use lycoris_engine::message::window_manager::field_text::{FieldTextSnapshot, FieldWindowKey};
use lycoris_engine::message::{
    layout::{DrawKind, glyph_box},
    mission_window::{MissionFocus, MissionPhase, MissionSnapshot},
    window::translate_page,
};
use lycoris_formats::{font::Font, paf};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    sprites,
};
use std::io;

#[allow(clippy::too_many_arguments)]
pub fn draw_mission(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &MissionSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
) -> io::Result<()> {
    draw_mission_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        widescreen,
        diagnostics,
        cursor,
        None,
    )
}

/// [`draw_mission`] with the text pool's answers for the mission windows'
/// messages (`field_text`): a message with no slot is left out and its
/// dropped glyphs have no sprite.
#[allow(clippy::too_many_arguments)]
pub fn draw_mission_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &MissionSnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    cursor: Option<&lycoris_engine::cursor_orbit::CampCursor>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<()> {
    let pool = |key: FieldWindowKey, object: usize| {
        text.and_then(|text| text.find(key, u8::try_from(object).ok()?))
    };
    // During a scroll the rows keep the old page's messages and the
    // arriving row (object 13) is DrawScrlItem's (`field_text`).
    let list_pool = |object: usize| pool(FieldWindowKey::MissionList, object);
    if matches!(state.phase, MissionPhase::Waiting | MissionPhase::Finished) {
        return Ok(());
    }
    let revise = |id| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let mut seq = CARD_FIRST_SEQUENCE + 0x40000;
    let mut runs = Vec::<CardRun>::new();
    let exiting = state.phase == MissionPhase::Exiting;
    // Deleted by the frame-out, the focused window keeps the cursor's point
    // through its exit, until it is destroyed; then only the hand is left.
    let point_kept = exiting && !cursor.is_some_and(|c| c.hand.alone());
    // The list is destroyed once its own exit has played.
    let list_gone = exiting
        && state.exit_scroll_end().is_none()
        && page
            .member(revise(274))
            .is_some_and(|exit| state.clock() >= f32::from(exit.duration));
    if state.focus != MissionFocus::CurrentDetail && !list_gone {
        if let Some(base) = page.member(revise(270)) {
            let (entry, exit) = match state.phase {
                MissionPhase::Entering => (state.clock(), None),
                MissionPhase::Exiting if state.focus == MissionFocus::List => {
                    (state.exit_entry(), Some(state.clock()))
                }
                MissionPhase::Exiting => (f32::MAX, Some(state.clock())),
                _ => (f32::MAX, None),
            };
            let mut setup = posed_setup(page, base, revise(272), revise(274), entry, None);
            if let Some(first) = state.scroll_from {
                if let Some(reset) = page.member(revise(276)) {
                    setup = reset.clone();
                }
                let id = if state.first > first { 278 } else { 280 };
                if let Some(animation) = page.member(revise(id)) {
                    replay_paf_animation(&mut setup, animation, state.scroll_clock());
                }
            }
            // Deleted mid-scroll, the exit plays on from the scrolled pose.
            if let Some(clock) = exit
                && let Some(animation) = page.member(revise(274))
            {
                replay_paf_animation(&mut setup, animation, clock);
            }
            // After a held scroll the list's end PAF sets its whole pose
            // again.
            if state.exit_scroll_end().is_some()
                && let Some(end) = page.member(revise(276))
            {
                setup = end.clone();
            }
            let prims = primitives(&setup);
            let shift = page.setup_offset(revise(270), widescreen);
            for object in [1, 2, 36] {
                draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
            }
            crate::item_window_draw::draw_list_scroll_hand(
                items,
                images,
                page,
                &setup,
                1,
                13,
                &state.hand,
                shift,
                &mut seq,
            )?;
            select_asset_run_pooled(
                &mut runs,
                font,
                &prims,
                37,
                page.packet_asset(32),
                shift,
                None,
                list_pool(37),
            )?;
            for row in 0..if state.scroll_from.is_some() { 11 } else { 10 } {
                let index = if let Some(first) = state.scroll_from {
                    if row == 10 {
                        if state.first > first {
                            state.first + 9
                        } else {
                            state.first
                        }
                    } else {
                        first + row
                    }
                } else {
                    state.first + row
                };
                let Some(mission) = state.rows.get(index) else {
                    continue;
                };
                select_asset_run_pooled(
                    &mut runs,
                    font,
                    &prims,
                    3 + row,
                    page.mission_packet_asset(4 * u16::from(mission.mission.saturating_sub(1))),
                    shift,
                    None,
                    list_pool(3 + row),
                )?;
                if mission.status != 1 {
                    draw_select_primitive(items, images, page, &setup, 25 + row, shift, &mut seq)?;
                }
            }
            if (state.phase == MissionPhase::Active || point_kept)
                && state.focus == MissionFocus::List
                && !state.rows.is_empty()
            {
                let row =
                    state
                        .scroll_from
                        .map_or(state.cursor.saturating_sub(state.first), |first| {
                            if state.first > first { 9 } else { 0 }
                        });
                if let Some(target) = prims.get(13 + row) {
                    draw_select_cursor(items, images, page, target, shift, &mut seq, cursor, true)?;
                }
            }
        }
    }
    let current = if state.focus != MissionFocus::List {
        Some((state.focus, false))
    } else {
        None
    };
    let outgoing = state.outgoing_focus.map(|focus| (focus, true));
    for (focus, departing) in current.into_iter().chain(outgoing) {
        let (modal_entry, modal_exit) = if departing {
            (f32::MAX, Some(state.outgoing_clock()))
        } else if exiting {
            (state.exit_entry(), Some(state.clock()))
        } else if state.phase == MissionPhase::Entering {
            (state.clock(), None)
        } else if focus == MissionFocus::CurrentDetail {
            (f32::MAX, None)
        } else {
            (state.focus_clock(), None)
        };
        if matches!(focus, MissionFocus::TakeAsk | MissionFocus::CurrentDetail) {
            let mission = if departing {
                state.outgoing_mission
            } else if focus == MissionFocus::CurrentDetail {
                Some(state.current_mission)
            } else {
                state.selected_mission
            };
            if let Some(mission) = mission.filter(|id| (1..=50).contains(id)) {
                if let Some(base) = page.member(revise(282)) {
                    let setup = posed_setup(
                        page,
                        base,
                        revise(284),
                        revise(286),
                        modal_entry,
                        modal_exit,
                    );
                    let prims = primitives(&setup);
                    let shift = page.setup_offset(revise(282), widescreen);
                    for object in [1, 2, 10, 11, 12, 13] {
                        draw_select_primitive(
                            items, images, page, &setup, object, shift, &mut seq,
                        )?;
                    }
                    for (object, field) in [(3, 0), (5, 1), (7, 2), (9, 3)] {
                        let before = runs.len();
                        select_asset_run_pooled(
                            &mut runs,
                            font,
                            &prims,
                            object,
                            page.mission_packet_asset(4 * u16::from(mission - 1) + field),
                            shift,
                            if object == 9 { Some(28) } else { None },
                            pool(FieldWindowKey::MissionDetail, object),
                        )?;
                        if matches!(object, 5 | 7) && runs.len() > before {
                            if let Some(primitive) = prims.get(object - 1) {
                                align_right(&mut runs[before], primitive, shift);
                            }
                        }
                    }
                    for (object, packet) in [(4, 33), (6, 34), (8, 35)] {
                        select_asset_run_pooled(
                            &mut runs,
                            font,
                            &prims,
                            object,
                            page.packet_asset(packet),
                            shift,
                            None,
                            pool(FieldWindowKey::MissionDetail, object),
                        )?;
                    }
                }
            }
        }
        if matches!(focus, MissionFocus::TakeAsk | MissionFocus::EndAsk) {
            let base_id = if focus == MissionFocus::TakeAsk {
                288
            } else {
                294
            };
            if let Some(base) = page.member(revise(base_id)) {
                let setup = posed_setup(
                    page,
                    base,
                    revise(base_id + 2),
                    revise(base_id + 4),
                    modal_entry,
                    modal_exit,
                );
                let prims = primitives(&setup);
                let shift = page.setup_offset(revise(base_id), widescreen);
                for object in [1, 2, 3] {
                    draw_select_primitive(items, images, page, &setup, object, shift, &mut seq)?;
                }
                let first = if focus == MissionFocus::TakeAsk {
                    36
                } else {
                    39
                };
                let key = if focus == MissionFocus::TakeAsk {
                    FieldWindowKey::MissionTakeAsk
                } else {
                    FieldWindowKey::MissionEndAsk
                };
                for (object, packet) in [(4, first), (5, first + 1), (6, first + 2)] {
                    select_asset_run_pooled(
                        &mut runs,
                        font,
                        &prims,
                        object,
                        page.packet_asset(packet),
                        shift,
                        None,
                        pool(key, object),
                    )?;
                }
                if !departing
                    && ((state.phase == MissionPhase::Active && modal_exit.is_none()) || point_kept)
                {
                    if let Some(target) = prims.get(if state.yes { 6 } else { 7 }) {
                        draw_select_cursor(
                            items, images, page, target, shift, &mut seq, cursor, true,
                        )?;
                    }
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
        PAGE_FIRST_KEY + 0x0060_0000,
        &mut seq,
    )?;
    diagnostics.push(format!(
        "[overlay.mission] rows {} first {} cursor {} focus {:?} phase {:?}",
        state.rows.len(),
        state.first,
        state.cursor,
        state.focus,
        state.phase
    ));
    Ok(())
}

/// A window's setup posed by its entry at `entry`, then, once deleted, by its
/// exit at `exit`: an exit plays on from wherever the entry stood.
fn posed_setup(
    page: &CampCardPage,
    base: &paf::Paf,
    entry_id: u16,
    exit_id: u16,
    entry: f32,
    exit: Option<f32>,
) -> paf::Paf {
    let mut setup = animated_setup(page, base, entry_id, exit_id, entry, false);
    if let Some(clock) = exit
        && let Some(animation) = page.member(exit_id)
    {
        replay_paf_animation(&mut setup, animation, clock);
    }
    setup
}

/// Right alignment uses the last glyph's physical right edge, not its advance.
fn align_right(run: &mut CardRun, primitive: &CardPrimitive, shift: [i16; 2]) {
    if let Some(glyph) = run
        .page
        .lines
        .iter()
        .flat_map(|line| &line.glyphs)
        .filter(|glyph| glyph.kind == DrawKind::Glyph)
        .max_by_key(|glyph| glyph.x)
    {
        let right = glyph.x + glyph_box(glyph.dimensions)[0];
        let target = i32::from(primitive.position[0])
            + i32::from(shift[0])
            + sprites::scaled_extent(primitive.size[0], primitive.scale[0]);
        translate_page(&mut run.page, [target - right, 0]);
    }
}
