use crate::camp_menu_draw::{CampMenuPage, emit_source_member};
use lycoris_engine::world::camp_presentation::CampPresentation;
use lycoris_engine::world::game_mode::{CampCursorPoint, CampMenu};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    view::{self, DisplayMode},
};
use std::io;

const FEATHER_PRIORITY: u16 = 869;
pub(crate) use lycoris_engine::world::camp_cursor_layout::CursorObject;

/// The object a camp stop names, with the page's current animation state;
/// `None` for stops whose window is not drawn.
pub(crate) fn point_object(
    page: &CampMenuPage,
    items: Option<&crate::camp_items_draw::CampItemsPage>,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    point: CampCursorPoint,
    mode: DisplayMode,
) -> Option<CursorObject> {
    let _ = (items, presentation);
    page.cursor_layout
        .point_object(menu, point, mode == DisplayMode::SixteenNine)
}

fn shows_line(point: CampCursorPoint) -> bool {
    matches!(
        point,
        CampCursorPoint::Personal(_)
            | CampCursorPoint::Volty(_)
            | CampCursorPoint::TecRow(_)
            | CampCursorPoint::EquipmentRow(_)
            | CampCursorPoint::SkillRow(_)
            | CampCursorPoint::CommandRow(_)
            | CampCursorPoint::ItemsRow(_)
            | CampCursorPoint::ItemsAction(_)
            | CampCursorPoint::TopSaveLoad(_)
            | CampCursorPoint::AbilityRow(_)
            | CampCursorPoint::ShortcutRow(_)
            | CampCursorPoint::ItemsAsk(_)
            // The character and party status windows hide the line on Use's
            // target cards.
            | CampCursorPoint::ItemsUseAsk(_)
            | CampCursorPoint::LinkNavi(_)
            | CampCursorPoint::LinkList(_)
            | CampCursorPoint::LinkRank(_)
    )
}

/// The feather's current position, if the ordinary camp cursor is on a stop
/// this module draws.
pub(crate) fn cursor_position(
    page: &CampMenuPage,
    items: Option<&crate::camp_items_draw::CampItemsPage>,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: DisplayMode,
) -> Option<[i16; 2]> {
    let _ = (page, items, presentation, mode);
    menu.cursor_point()?;
    menu.native_cursor.draw_position()
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    target: CursorObject,
    clock: f32,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let (line, anim) = page.cursor_line();
    let Some(primitive) = line.evaluate(0.0, [0, 0]).primitives.first().cloned() else {
        return Ok(());
    };
    let (Some(size), Some(origin)) = (primitive.size, primitive.position) else {
        return Ok(());
    };
    let colours = anim
        .evaluate(clock.min(f32::from(anim.duration)), [0, 0])
        .primitives
        .first()
        .and_then(|faded| faded.colours);
    let scale = [
        f32::from(target.size[0]) * target.scale[0] / f32::from(size[0].max(1)),
        f32::from(target.size[1]) * target.scale[1] / f32::from(size[1].max(1)),
    ];
    crate::camp_menu_draw::emit_line_sprite(
        items,
        images,
        page,
        line,
        target.position,
        origin,
        scale,
        colours,
        target.depth.saturating_sub(1),
        mode,
        sequence,
        diagnostics,
    )
}

/// Draw the camp cursor: feather, orbit trail and the settled stop's line.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    items_page: Option<&crate::camp_items_draw::CampItemsPage>,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: view::DisplayMode,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(position) = cursor_position(page, items_page, menu, presentation, mode) else {
        return Ok(());
    };
    let mut sequence = 0x1F000;
    // The personal status page holds the selector's underline while the list owns the
    // moving cursor. It is separate from the list's row underline.
    if let Some(personal) = menu
        .status_personal
        .filter(|p| p.equipment.is_some_and(|list| list.working))
    {
        if let Some(target) = point_object(
            page,
            items_page,
            menu,
            presentation,
            CampCursorPoint::Personal(personal.focus),
            mode,
        ) {
            draw_line(
                items,
                images,
                page,
                target,
                f32::MAX,
                mode,
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    crate::cursor_orbit_draw::draw(
        items,
        &menu.native_cursor.orbit.orbit,
        FEATHER_PRIORITY + 1,
        mode,
        &mut sequence,
    );
    if let Some(point) = menu.cursor_point()
        && shows_line(point)
        && !menu.native_cursor.moving()
        && let Some(target) = point_object(page, items_page, menu, presentation, point, mode)
    {
        draw_line(
            items,
            images,
            page,
            target,
            menu.native_cursor.line_clock(),
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    emit_source_member(
        items,
        images,
        page,
        page.cursor_feather(),
        2,
        &mut sequence,
        FEATHER_PRIORITY,
        position,
        mode,
        &[0],
        &[],
        diagnostics,
    )
}

/// A cursor owned by a window outside Main Camp, using the same kept
/// movement/history and authored feather/line emitters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_retained(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    cursor: &lycoris_engine::cursor_orbit::CampCursor,
    target: CursorObject,
    line: bool,
    mode: view::DisplayMode,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(position) = cursor.draw_position() else {
        return Ok(());
    };
    let mut sequence = 0x1F000;
    crate::cursor_orbit_draw::draw(
        items,
        &cursor.orbit.orbit,
        FEATHER_PRIORITY + 1,
        mode,
        &mut sequence,
    );
    if line && !cursor.moving() {
        draw_line(
            items,
            images,
            page,
            target,
            cursor.line_clock(),
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    emit_source_member(
        items,
        images,
        page,
        page.cursor_feather(),
        2,
        &mut sequence,
        FEATHER_PRIORITY,
        position,
        mode,
        &[0],
        &[],
        diagnostics,
    )
}

/// A field window cursor's hand: its setup with the delete fades its manager
/// played on it composed in order. Each fade before the current one ran to
/// its end.
pub(crate) fn card_hand<'a>(
    setup: &'a lycoris_formats::paf::Paf,
    fade: Option<&lycoris_formats::paf::Paf>,
    cursor: &lycoris_engine::cursor_orbit::CampCursor,
) -> std::borrow::Cow<'a, lycoris_formats::paf::Paf> {
    let (Some(fade), Some((whole, clock))) = (fade, cursor.hand.fade()) else {
        return std::borrow::Cow::Borrowed(setup);
    };
    let end = f32::from(fade.duration);
    let mut hand = setup.clone();
    for _ in 0..whole {
        hand.compose_animation(fade, end);
    }
    hand.compose_animation(fade, clock.min(end));
    std::borrow::Cow::Owned(hand)
}

/// A deleted field window cursor: the hand where it last stood, fading, and
/// its orbit, with no line. It stays until its window's process ends.
pub(crate) fn draw_card_hand_alone(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &crate::item_window_draw::CampCardPage,
    cursor: &lycoris_engine::cursor_orbit::CampCursor,
    seq: &mut u32,
) -> io::Result<()> {
    use lycoris_engine::cursor_orbit::{CARD_CURSOR_DELETE_PAF, CARD_CURSOR_SETUP_PAF};
    let Some(position) = cursor.draw_position() else {
        return Ok(());
    };
    let Some(setup) = page.member(CARD_CURSOR_SETUP_PAF) else {
        return Ok(());
    };
    let hand = card_hand(setup, page.member(CARD_CURSOR_DELETE_PAF), cursor);
    let Some(p) = crate::item_window_draw::primitives(&hand)
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    let shift = [
        position[0].wrapping_sub(p.position[0]),
        position[1].wrapping_sub(p.position[1]),
    ];
    crate::item_window_draw::draw_select_primitive(items, images, page, &hand, 1, shift, seq)?;
    crate::cursor_orbit_draw::draw(
        items,
        &cursor.orbit.orbit,
        crate::item_window_draw::select_priority(&p).saturating_add(1),
        DisplayMode::FourThree,
        seq,
    );
    Ok(())
}
