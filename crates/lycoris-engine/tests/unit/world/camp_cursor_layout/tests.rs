use super::*;

#[test]
fn cursor_object_converts_the_complete_scaled_float_height_and_refuses_nonfinite() {
    let mut primitive = Primitive {
        position: Some([0, 0]),
        size: Some([7, 3]),
        scale: Some([1.0, 0.5]),
        ..Primitive::default()
    };
    let object = CursorObject::from_primitive(&primitive, [0, 0]).unwrap();
    assert_eq!(object.float_target(), [0.0, -3.5]);
    assert_eq!(object.target(), Some([0, -3]));
    let object = CursorObject::from_primitive(&primitive, [0, 5]).unwrap();
    assert_eq!(object.float_target(), [0.0, 1.5]);
    assert_eq!(object.target(), Some([0, 1]));
    primitive.position = Some([i16::MAX, i16::MIN]);
    assert_eq!(
        CursorObject::from_primitive(&primitive, [1, -1])
            .unwrap()
            .position,
        [i16::MIN, i16::MAX],
        "native parent/displacement addition stores wrapping halfwords"
    );
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
        primitive.scale = Some([1.0, invalid]);
        assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    }
    primitive.scale = Some([f32::NAN, 1.0]);
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    primitive.scale = Some([1.0; 2]);
    primitive.position = None;
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    primitive.position = Some([0; 2]);
    primitive.size = None;
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
}

fn relative_track(primitives: u16, delta: [i16; 2]) -> Paf {
    let operand: Vec<_> = delta.into_iter().flat_map(i16::to_le_bytes).collect();
    Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 9,
        primitive_count: primitives,
        last_block_words: 0,
        blocks: (1..=8)
            .map(|timestamp| paf::FrameBlock {
                offset: 0,
                timestamp,
                record_count: primitives,
                back_words: 0,
                forward_words: 0,
                records: (0..primitives)
                    .map(|primitive| paf::Record {
                        offset: 0,
                        primitive,
                        unknown: 0,
                        mask: 0x20,
                        commands: vec![paf::Command {
                            slot: 2,
                            field: paf::Field::Position,
                            kind: paf::CommandKind::Relative(2),
                            operand: operand.clone(),
                        }],
                        bytes: 12,
                    })
                    .collect(),
                consumed: 12 + usize::from(primitives) * 12,
            })
            .collect(),
        end: 0,
    }
}

#[test]
fn initialized_relative_tracks_require_complete_uniform_source_and_wrap_each_key() {
    assert_eq!(
        Primitive::default().position,
        None,
        "global defaults stay absent"
    );
    let mut layout = CampCursorLayout {
        members: BTreeMap::from([(216, Arc::new(relative_track(10, [10000, -10000])))]),
        aliases: Vec::new(),
        source_digest: [0; 32],
    };
    assert_eq!(layout.relative_displacement(216, 0.0), Some([0, 0]));
    assert_eq!(layout.relative_displacement(216, 0.75), Some([0, 0]));
    assert_eq!(
        layout.relative_displacement(216, 1.0),
        Some([10000, -10000])
    );
    assert_eq!(
        layout.relative_displacement(216, 8.0),
        Some([14464, -14464])
    );
    assert_eq!(
        layout.relative_displacement(216, 100.0),
        Some([14464, -14464])
    );
    assert_eq!(layout.relative_displacement(218, 0.0), None);
    assert_eq!(layout.relative_displacement(1, 0.0), None);
    for clock in [-1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(layout.relative_displacement(216, clock), None);
    }
    let member = Arc::make_mut(layout.members.get_mut(&216).unwrap());
    member.blocks[7].records[9].commands[0].kind = paf::CommandKind::Absolute;
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "unreached malformed keys still refuse source admission"
    );
    layout
        .members
        .insert(216, Arc::new(relative_track(10, [1, 2])));
    Arc::make_mut(layout.members.get_mut(&216).unwrap())
        .blocks
        .pop();
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "truncated source is not zero displacement"
    );
    layout
        .members
        .insert(216, Arc::new(relative_track(10, [1, 2])));
    Arc::make_mut(layout.members.get_mut(&216).unwrap()).blocks[0].records[1].commands[0].operand
        [0] = 2;
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "primitive0 cannot project a nonuniform track"
    );
}

fn actual_usa_archive() -> io::Result<PafArchive> {
    use lycoris_formats::source;
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|error| io::Error::other(error.to_string()))?;
    paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("PAF5 missing"))
}

fn personal_menu(focus: u8) -> CampMenu {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.confirm());
    assert!(menu.start_status_party(1, 0));
    assert!(menu.begin_status_personal(1));
    assert!(menu.finish_status_personal_start());
    menu.tick_animation(20.0);
    menu.status_personal.as_mut().unwrap().move_focus(focus);
    menu.tick_animation(6.0);
    menu
}

fn without_members(layout: &CampCursorLayout, ids: &[u16]) -> CampCursorLayout {
    let mut members = layout.members.clone();
    for id in ids {
        members.remove(id);
    }
    CampCursorLayout {
        members,
        aliases: layout.aliases.clone(),
        source_digest: layout.source_digest,
    }
}

#[test]
#[ignore = "requires read-only original USA PAF5; opt in with LYCORIS_GAME_SOURCE"]
fn actual_usa_relative_lift_drop_keys_keep_native_initial_zero_and_source_displacements()
-> io::Result<()> {
    let archive = actual_usa_archive()?;
    let layout = CampCursorLayout::load(&archive)?;
    let expected = [
        (0.0, [[0, 0], [0, 0], [0, 0], [0, 0]]),
        (1.0, [[-22, -11], [22, 11], [1, -35], [-1, 35]]),
        (4.0, [[-86, -47], [86, 47], [1, -140], [-2, 140]]),
        (5.0, [[-107, -59], [107, 59], [2, -175], [-2, 175]]),
        (8.0, [[-171, -95], [171, 95], [2, -281], [-2, 281]]),
        (9.0, [[-171, -95], [171, 95], [2, -281], [-2, 281]]),
    ];
    for (index, id) in [216, 218, 296, 298].into_iter().enumerate() {
        let member = layout.member(id).unwrap();
        assert_eq!(member.blocks[0].timestamp, 1);
        assert_eq!(member.evaluate(0.0, [0, 0]).primitives[0].position, None);
        for (clock, displacements) in expected {
            assert_eq!(
                layout.relative_displacement(id, clock),
                Some(displacements[index]),
                "actual member{id} clock{clock}"
            );
        }
        assert_eq!(
            without_members(&layout, &[id]).relative_displacement(id, 0.0),
            None
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires read-only original USA PAF5; opt in with LYCORIS_GAME_SOURCE"]
fn actual_usa_personal_open_drop_circle_and_checkpoint_preserve_cursor_future() -> io::Result<()> {
    use crate::world::{PlaybackPolicy, World, camp_status_lists::PersonalList};
    use crate::{
        checkpoint::WorldState, flags::EventFlags, interpreter::Interpreter, rng::EngineRandom,
    };
    use lycoris_core::GameBuild;
    let archive = actual_usa_archive()?;
    for wide in [false, true] {
        let layout = Arc::new(CampCursorLayout::load(&archive)?);
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.camp_cursor_layout = Some(Arc::clone(&layout));
        world.game_mode.menu = personal_menu(13);
        assert!(world.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
        assert!(world.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
        let departure = world.game_mode.menu.native_cursor.position();
        assert!(
            world
                .game_mode
                .menu
                .status_personal
                .as_mut()
                .unwrap()
                .open_volty()
        );
        assert_eq!(
            world.game_mode.menu.cursor_point(),
            Some(CampCursorPoint::Volty(1))
        );
        let opening = layout
            .point_object(&world.game_mode.menu, CampCursorPoint::Volty(1), wide)
            .unwrap();
        assert_eq!(
            opening.float_target(),
            [if wide { 217.0 } else { 137.0 }, 273.0]
        );
        assert_eq!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .volty
                .unwrap()
                .lift_clock(),
            0.0
        );
        let before_refusal = world.game_mode.menu.native_cursor;
        assert!(!world.game_mode.menu.run_native_cursor(
            &without_members(&layout, &[216]),
            wide,
            1.0
        ));
        assert_eq!(world.game_mode.menu.native_cursor, before_refusal);
        assert!(
            without_members(&layout, &[210])
                .point_object(&world.game_mode.menu, CampCursorPoint::Volty(1), wide)
                .is_none()
        );
        assert!(world.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
        assert_eq!(
            world.game_mode.menu.native_cursor.position(),
            departure,
            "child creation keeps the departure feather for its initiating Run"
        );
        assert!(world.game_mode.menu.native_cursor.moving());
        for frame in 1..=3 {
            world.set_tick(frame);
            world.game_mode.menu.tick_animation(1.0);
            assert!(world.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
        }
        let saved = WorldState::capture(&world);
        let mut restored = World::new(GameBuild::Usa, PlaybackPolicy::default());
        saved.restore(&mut restored)?;
        // Independently allocated immutable source geometry has the same owner
        // identity; floats/clocks/orbit remain the portable numeric history.
        restored.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&archive)?));
        for frame in 4..=9 {
            for current in [&mut world, &mut restored] {
                current.set_tick(frame);
                current.game_mode.menu.tick_animation(1.0);
                assert!(current.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
            }
            assert_eq!(
                world.seeded_digest("camp-cursor-future".into()),
                restored.seeded_digest("camp-cursor-future".into()),
                "lift continuation frame{frame}, wide{wide}"
            );
            assert_eq!(
                world.game_mode.menu.native_cursor,
                restored.game_mode.menu.native_cursor
            );
        }
        let settled = layout
            .point_object(&world.game_mode.menu, CampCursorPoint::Volty(1), wide)
            .unwrap()
            .float_target();
        assert_eq!(settled, [if wide { 46.0 } else { -34.0 }, 178.0]);
        let mut row_two = world.game_mode.menu.clone();
        row_two
            .status_personal
            .as_mut()
            .unwrap()
            .move_volty_row(true, true);
        assert_eq!(row_two.cursor_point(), Some(CampCursorPoint::Volty(2)));
        assert_eq!(
            layout
                .point_object(&row_two, CampCursorPoint::Volty(2), wide)
                .unwrap()
                .float_target(),
            [if wide { 46.0 } else { -34.0 }, 210.0]
        );
        let row_one_position = row_two.native_cursor.position();
        assert!(row_two.run_native_cursor(&layout, wide, 1.0));
        assert_eq!(row_two.native_cursor.position(), row_one_position);
        assert!(row_two.native_cursor.moving());
        for current in [&mut world, &mut restored] {
            current
                .game_mode
                .menu
                .status_personal
                .as_mut()
                .unwrap()
                .close_volty();
            assert_eq!(
                current
                    .game_mode
                    .menu
                    .status_personal
                    .unwrap()
                    .volty
                    .unwrap()
                    .drop_clock(),
                Some(0.0)
            );
            assert_eq!(
                layout
                    .point_object(&current.game_mode.menu, CampCursorPoint::Volty(1), wide)
                    .unwrap()
                    .float_target(),
                settled,
                "drop0 keeps the reached lift"
            );
            assert!(current.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
        }
        assert!(
            without_members(&layout, &[218])
                .point_object(&world.game_mode.menu, CampCursorPoint::Volty(1), wide)
                .is_none(),
            "Some(drop0) requires source218"
        );
        for frame in 10..=18 {
            for current in [&mut world, &mut restored] {
                current.set_tick(frame);
                current.game_mode.menu.tick_animation(1.0);
                assert!(current.game_mode.menu.run_native_cursor(&layout, wide, 1.0));
            }
            assert_eq!(
                world.seeded_digest("camp-cursor-future".into()),
                restored.seeded_digest("camp-cursor-future".into()),
                "drop continuation frame{frame}, wide{wide}"
            );
            assert_eq!(
                world.game_mode.menu.native_cursor,
                restored.game_mode.menu.native_cursor
            );
        }
        assert!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .volty
                .is_none()
        );
        assert_eq!(
            world.game_mode.menu.cursor_point(),
            Some(CampCursorPoint::Personal(13))
        );

        let mut commands = World::new(GameBuild::Usa, PlaybackPolicy::default());
        commands.game_mode.menu = personal_menu(12);
        let mut flags = EventFlags::from_words([0; 256]);
        flags.set(951, true);
        let list = PersonalList::new(false, 0, &flags);
        assert_eq!(list.id(), Some(1));
        commands
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .open_list(list);
        assert_eq!(
            commands.game_mode.menu.cursor_point(),
            Some(CampCursorPoint::CommandRow(0))
        );
        assert_eq!(
            layout
                .point_object(
                    &commands.game_mode.menu,
                    CampCursorPoint::CommandRow(0),
                    wide
                )
                .unwrap()
                .float_target(),
            [if wide { 29.0 } else { -11.0 }, 272.0]
        );
        let before_refusal = commands.game_mode.menu.native_cursor;
        assert!(!commands.game_mode.menu.run_native_cursor(
            &without_members(&layout, &[296]),
            wide,
            1.0
        ));
        assert_eq!(commands.game_mode.menu.native_cursor, before_refusal);
        assert!(
            without_members(&layout, &[290])
                .point_object(
                    &commands.game_mode.menu,
                    CampCursorPoint::CommandRow(0),
                    wide
                )
                .is_none()
        );
        assert!(
            commands
                .game_mode
                .menu
                .run_native_cursor(&layout, wide, 1.0)
        );
        commands.game_mode.menu.tick_animation(9.0);
        assert_eq!(
            layout
                .point_object(
                    &commands.game_mode.menu,
                    CampCursorPoint::CommandRow(0),
                    wide
                )
                .unwrap()
                .float_target(),
            [if wide { 31.0 } else { -9.0 }, -9.0]
        );
        let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(1));
        commands.run_camp_status_list(&mut interpreter, crate::pad::CIRCLE, 0, 0)?;
        assert_eq!(
            commands
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .list
                .unwrap()
                .exit_clock(),
            Some(0.0)
        );
        assert_eq!(
            commands.game_mode.menu.cursor_point(),
            Some(CampCursorPoint::Personal(12)),
            "accepted Circle switches registration immediately"
        );
        assert_eq!(
            layout
                .point_object(
                    &commands.game_mode.menu,
                    CampCursorPoint::Personal(12),
                    wide
                )
                .unwrap()
                .float_target(),
            [if wide { 25.0 } else { -15.0 }, 220.0]
        );
        assert!(
            without_members(&layout, &[298])
                .point_object(
                    &commands.game_mode.menu,
                    CampCursorPoint::CommandRow(0),
                    wide
                )
                .is_none(),
            "explicit closed-row geometry still requires source298 at drop0"
        );
        assert!(
            commands
                .game_mode
                .menu
                .run_native_cursor(&without_members(&layout, &[298]), wide, 1.0),
            "the live closing label does not acquire stale row displacement"
        );
        eprintln!(
            "CAMP_SOURCE_CURSOR wide{wide} opening{:?} settled{settled:?} drop0 qualified; Commands Circle=Personal12",
            opening.float_target()
        );
    }
    Ok(())
}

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

/// The historic CB10c message omitted its point and has no caller state.
/// Exercise every ordinary registration family against immutable USA art
/// instead of pretending a new fixture restores that unidentified caller.
#[test]
#[ignore = "requires read-only original USA PAF5; opt in with LYCORIS_GAME_SOURCE"]
fn actual_usa_registered_cursor_families_admit_every_entry_run() -> io::Result<()> {
    use crate::flags::EventFlags;
    use crate::message::window_items::{CampItemRow, CampItemsChild, ItemTab, ItemsPhase};
    use crate::message::window_link::{LinkStage, LinkState};
    use crate::world::{
        camp_equipment::PersonalEquipment,
        camp_personal::TecEdit,
        camp_status_lists::PersonalList,
        game_mode::{CampItemsFocus, CampPage},
    };
    let archive = actual_usa_archive()?;
    let layout = CampCursorLayout::load(&archive)?;
    let mut probes = 0;
    let mut exercise = |mut menu: CampMenu, expected: CampCursorPoint, wide: bool| {
        for clock in 0..=9 {
            assert_eq!(
                menu.cursor_point(),
                Some(expected),
                "registered owner changed at entry{clock}"
            );
            let object = layout
                .point_object(&menu, expected, wide)
                .unwrap_or_else(|| {
                    panic!(
                        "USA registered {expected:?} has no geometry at entry{clock}, wide={wide}"
                    )
                });
            assert!(object.size.into_iter().all(|dimension| dimension > 0));
            assert!(
                object.target().is_some(),
                "USA finite target {expected:?}, entry{clock}"
            );
            assert!(
                menu.run_native_cursor(&layout, wide, 1.),
                "USA cursor owner rejected {expected:?}, entry{clock}"
            );
            menu.tick_animation(1.);
            if menu.page == CampPage::Top {
                assert!(layout.run_top_rows(&mut menu, 1.));
            } else if menu.page == CampPage::Status {
                assert!(layout.run_party_cards(&mut menu, 4, 1.));
            }
            probes += 1;
        }
    };
    for wide in [false, true] {
        for tag in 1..=6 {
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            assert!(menu.select_tag(tag));
            assert!(layout.run_top_rows(&mut menu, 0.));
            exercise(menu, CampCursorPoint::TopTag(tag), wide);
        }
        // Camp uses the first four config slots. The fifth slot published
        // by CampPresentation is not a native retained party-card owner.
        for slot in 0..4 {
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            assert!(menu.confirm());
            assert!(menu.start_status_party(4, slot));
            assert!(layout.run_party_cards(&mut menu, 4, 0.));
            exercise(menu, CampCursorPoint::StatusCard(slot), wide);
        }
        for focus in 1..=13 {
            // A fresh personal owner starts at zero, unlike the settled
            // child-opening helpers used by the other source regressions.
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            assert!(menu.confirm());
            assert!(menu.start_status_party(1, 0));
            assert!(menu.start_status_personal(1));
            menu.status_personal.as_mut().unwrap().focus = focus;
            exercise(menu, CampCursorPoint::Personal(focus), wide);
        }
        for row in 0..=10 {
            let mut menu = personal_menu(7);
            let child = menu.status_personal.as_mut().unwrap();
            assert!(child.open_tec(TecEdit::open([0, 3, 0, 3, 15], 9)));
            child.tec.as_mut().unwrap().row = row;
            exercise(menu, CampCursorPoint::TecRow(row), wide);
        }
        for slot in 0..4 {
            for row in 0..8 {
                let mut menu = personal_menu(3 + slot);
                let mut list = PersonalEquipment::navigation(8, row, 0);
                list.slot = slot;
                menu.status_personal.as_mut().unwrap().open_equipment(list);
                exercise(menu, CampCursorPoint::EquipmentRow(row), wide);
            }
        }
        let mut flags = EventFlags::from_words([0; 256]);
        for id in 1..=8 {
            flags.set(1800 + 3 * (id - 1), true);
            flags.set(950 + id, true);
        }
        for skills in [false, true] {
            for row in 0..8 {
                let mut menu = personal_menu(if skills { 2 } else { 12 });
                let mut list = PersonalList::new(skills, 0, &flags);
                assert_eq!(list.count, 8);
                list.selected = row;
                menu.status_personal.as_mut().unwrap().open_list(list);
                exercise(
                    menu,
                    if skills {
                        CampCursorPoint::SkillRow(row)
                    } else {
                        CampCursorPoint::CommandRow(row)
                    },
                    wide,
                );
            }
        }
        for point in (0..8)
            .map(CampCursorPoint::ItemsRow)
            .chain((0..4).map(CampCursorPoint::ItemsTab))
        {
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            assert!(menu.select_tag(2));
            assert!(menu.confirm());
            let (tab, selected_row, focus) = match point {
                CampCursorPoint::ItemsRow(row) => {
                    (ItemTab::All, usize::from(row), CampItemsFocus::List)
                }
                CampCursorPoint::ItemsTab(tab) => {
                    (ItemTab::ALL[usize::from(tab)], 0, CampItemsFocus::Tabs)
                }
                _ => unreachable!(),
            };
            assert!(menu.start_items_child(CampItemsChild {
                tab,
                selected_row,
                first_visible_row: 0,
                special_bank: false,
                phase: ItemsPhase::Active
            }));
            menu.items_focus = Some(focus);
            menu.items_rows = Some(
                (0..8)
                    .map(|inventory_index| CampItemRow {
                        inventory_index,
                        item: 1,
                        quantity: 1,
                        equipped: false,
                        kind: 7,
                        can_discard: true,
                        can_use: true,
                    })
                    .collect(),
            );
            exercise(menu, point, wide);
        }
        for point in (0..4)
            .map(CampCursorPoint::LinkNavi)
            .chain((0..=10).map(CampCursorPoint::LinkList))
            .chain((0..=4).map(CampCursorPoint::LinkRank))
        {
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            assert!(menu.select_tag(3));
            assert!(menu.confirm());
            let mut link = LinkState::new();
            link.list_rows = (0..10).collect();
            match point {
                CampCursorPoint::LinkNavi(slot) => {
                    link.slot = slot;
                }
                CampCursorPoint::LinkList(slot) => {
                    link.stage = LinkStage::List;
                    link.list_cursor = slot;
                }
                CampCursorPoint::LinkRank(slot) => {
                    link.stage = LinkStage::Rank;
                    link.rank_cursor = slot;
                }
                _ => unreachable!(),
            }
            menu.link = Some(link);
            exercise(menu, point, wide);
        }
    }
    assert_eq!(probes, 2280);
    eprintln!(
        "USA Camp source: {probes} registered entry/movement targets admitted across both aspects; original CB10c caller remains unidentified"
    );
    Ok(())
}
