use super::*;

#[test]
#[ignore = "requires read-only original USA PAF5"]
fn actual_usa_camp_modal_and_link_cursor_targets() -> io::Result<()> {
    use crate::world::{camp_item_actions::CampItemActions, game_mode::CampItemsAction};
    use lycoris_formats::source;
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("PAF5 missing"))?;
    let layout = CampCursorLayout::load(&archive)?;
    let mut menu = CampMenu::default();
    menu.active = true;
    menu.kind = 3;
    use crate::message::window_items::{CampItemRow, CampItemsChild, ItemTab, ItemsPhase};
    menu.items = Some(CampItemsChild {
        tab: ItemTab::Consumables,
        selected_row: 0,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
    });
    menu.items_rows = Some(vec![CampItemRow {
        inventory_index: 0,
        item: 1,
        quantity: 12,
        equipped: false,
        kind: 7,
        can_discard: true,
        can_use: true,
    }]);
    menu.items_action = Some(CampItemsAction::new(CampItemActions {
        item: 1,
        inventory_index: 0,
        quantity: 12,
        can_discard: true,
        can_use: true,
        kind: 1,
        target_mode: 0,
        effect: 0,
    }));
    menu.link = Some(crate::message::window_link::LinkState::new());
    menu.link.as_mut().unwrap().list_rows = vec![0, 1, 2];
    menu.tick_animation(20.);
    let points = [
        CampCursorPoint::ItemsAction(1),
        CampCursorPoint::ItemsAction(2),
        CampCursorPoint::ItemsCount(1),
        CampCursorPoint::ItemsCount(10),
        CampCursorPoint::ItemsAsk(0),
        CampCursorPoint::ItemsAsk(1),
        CampCursorPoint::LinkNavi(0),
        CampCursorPoint::LinkNavi(3),
        CampCursorPoint::LinkList(0),
        CampCursorPoint::LinkList(3),
        CampCursorPoint::LinkRank(0),
        CampCursorPoint::LinkRank(4),
    ];
    for wide in [false, true] {
        for point in points {
            use crate::message::window_link::LinkStage;
            use crate::world::game_mode::CampItemsFocus;
            menu.items_focus = match point {
                CampCursorPoint::ItemsAction(_) => Some(CampItemsFocus::Action),
                CampCursorPoint::ItemsCount(_) => Some(CampItemsFocus::Count),
                CampCursorPoint::ItemsAsk(_) => Some(CampItemsFocus::LastAsk),
                _ => None,
            };
            menu.link.as_mut().unwrap().stage = if matches!(point, CampCursorPoint::LinkList(_)) {
                LinkStage::List
            } else {
                LinkStage::Navi
            };
            menu.tick_animation(20.);
            let object = layout
                .point_object(&menu, point, wide)
                .unwrap_or_else(|| panic!("unresolved {point:?}, wide={wide}"));
            assert!(
                object.size.iter().all(|size| *size > 0),
                "source stop has area"
            );
            assert!(object.float_target().into_iter().all(f32::is_finite));
            if matches!(point, CampCursorPoint::ItemsCount(_)) {
                assert_eq!(
                    object.position[0],
                    111 + if wide { 107 } else { 0 },
                    "all ten source relative entry keys must be reached"
                );
                let mut list = layout.member_for(70, wide).unwrap().clone();
                layout.replay(&mut list, 72, f32::MAX).unwrap();
                let parent_y = layout.object(&list, 11, [0, 0]).unwrap().position[1];
                assert_eq!(
                    object.position[1],
                    21 + parent_y,
                    "native count inherits row Y"
                );
            }
            println!(
                "{point:?} wide={wide} rect={:?}/{:?} target={:?}",
                object.position,
                object.size,
                object.float_target()
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires read-only original USA PAF5"]
fn actual_usa_count_composition_reaches_relative_entry_keys() -> io::Result<()> {
    use lycoris_formats::source;
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("PAF5 missing"))?;
    let entry = archive.member(370, &paf::Limits::default())?.unwrap();
    for (clock, x) in [(0., 336), (1., 314), (5., 226), (10., 111), (11., 111)] {
        let mut plate = entry.clone();
        plate.compose_animation(&entry, clock);
        assert_eq!(
            plate.evaluate(0., [0, 0]).primitives[3].position,
            Some([x, 21])
        );
        assert!(plate.timestamps_ascend());
    }
    assert_eq!(
        entry.evaluate(0., [0, 0]).primitives[3].position,
        Some([336, 21])
    );
    Ok(())
}
