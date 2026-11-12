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
            | CampCursorPoint::ItemsAsk(_)
            // CharaStatusWindow Init40DF00 / PartyStatus Init40B584 hide
            // the line on Use's target cards.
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
    // USA0040032C holds the selector's underline while the list owns the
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

/// A cursor owned by a window outside Main Camp, using the same retained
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
