use super::*;
use crate::message::text_pool::{CELL_COUNT, glyph_key};
use std::sync::Arc;

fn names_with(character: u16, name: &[u16]) -> PersonalNames {
    let mut table = vec![[0u16; 16]; 0x131];
    table[usize::from(character)][..name.len()].copy_from_slice(name);
    PersonalNames::new(table)
}

fn packets(count: usize) -> Arc<CampPackets> {
    Arc::new(CampPackets {
        packets: (0..count)
            .map(|_| Some(Arc::<[u8]>::from(vec![0x21u8, 0x00, 0x22, 0x00])))
            .collect(),
    })
}

fn sources() -> CampTextSources {
    let mut sources = CampTextSources::default();
    sources.files.insert(FIELD_CAMP_MESSAGE, packets(0x80));
    sources.files.insert(MISSION_MESSAGE, packets(200));
    sources
}

fn friend_card() -> CampCardState {
    CampCardState::new(23, 0, "frend get card", true, 0.0, 0, 0, 5, 0, [0; 4], 0, 0)
}

fn friend_live(names: &PersonalNames) -> Vec<(u32, u64, Vec<FieldWindowDesired>)> {
    vec![(
        23,
        7,
        vec![FieldWindowDesired {
            draws: Vec::new(),
            key: FieldWindowKey::Card(0),
            ops: card_ops(&friend_card(), names).expect("friend card text"),
        }],
    )]
}

#[test]
fn friend_get_card_takes_field_ids_from_0x30_and_a_slot_per_message() {
    // The manager takes 8 ids from 0x30. The friend-get card: object 3 shows
    // the character name with id 0, object 4 camp message 0x3E with id 1.
    let names = names_with(5, &[0x21, 0x22]);
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(&friend_live(&names), &mut pool);
    let manager = &text.managers[0];
    assert_eq!(manager.ids.count, 8);
    assert_eq!(manager.ids.base, 0x30);
    let window = &manager.windows[0].window;
    assert_eq!(window.ids, [0x30, 0x31, -1, -1]);
    assert!(manager.ids.held(0x30) && manager.ids.held(0x31));
    assert_eq!(window.message(3).slot, 1);
    assert!(window.message(3).shown());
    assert_eq!(window.message(4).slot, 2);
    assert_eq!(pool.live_slots(), 2);
    let snapshot = text.snapshot();
    assert_eq!(
        snapshot
            .message(23, FieldWindowKey::Card(0), 3)
            .map(|text| text.slot),
        Some(1)
    );
}

#[test]
fn a_deleted_field_window_releases_its_ids_slots_and_cells() {
    let names = names_with(5, &[0x21, 0x22]);
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(&friend_live(&names), &mut pool);
    assert!(pool.held_cells() >= 2);
    // Closing the window deletes the manager, which clears its objects (the
    // text cache per id, each slot).
    text.apply(&[], &mut pool);
    assert!(text.managers.is_empty());
    assert_eq!(pool.live_slots(), 0);
    assert_eq!(pool.held_cells(), 0);
}

#[test]
fn a_full_pool_leaves_the_field_card_text_out_and_carries_on() {
    let names = names_with(5, &[0x21, 0x22]);
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    // Every slot taken: the text output answers -1, no message, nothing stops.
    let mut pool = TextPool::new();
    while pool.text_out(1) > 0 {}
    text.apply(&friend_live(&names), &mut pool);
    let window = &text.managers[0].windows[0].window;
    assert_eq!(window.message(3).slot, -1);
    assert!(!window.message(3).shown());
    let snapshot = text.snapshot();
    assert!(
        snapshot
            .message(23, FieldWindowKey::Card(0), 3)
            .is_some_and(|text| !text.shown())
    );

    // Slots free, every cell held: the name's two glyphs have no sprite.
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    for key in 0..CELL_COUNT as u16 {
        pool.put_glyph(1, glyph_key(0x1000 + key, 1));
    }
    text.apply(&friend_live(&names), &mut pool);
    let name = text.managers[0].windows[0].window.message(3);
    assert!(name.shown());
    assert_eq!(name.dropped, vec![0, 1]);
}

#[test]
fn party_now_list_takes_the_header_id_before_the_rows() {
    // The current-party list: object 4 with id 1 first (0x30), rows with id 0
    // (0x31), object 0xD with id 1 on window 13.
    let names = names_with(5, &[0x21]);
    let card = CampCardState::new(
        13,
        crate::message::camp_windows::PARTY_SELECT_CURRENT_PARTY_VARIANT,
        "party now list window",
        true,
        0.0,
        0,
        0,
        0,
        0,
        [5, 0, 0, 0],
        1,
        0,
    );
    let ops = card_ops(&card, &names).expect("now list text");
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(
        &[(
            13,
            1,
            vec![FieldWindowDesired {
                draws: Vec::new(),
                key: FieldWindowKey::Card(card.variant),
                ops,
            }],
        )],
        &mut pool,
    );
    let window = &text.managers[0].windows[0].window;
    assert_eq!(window.ids, [0x31, 0x30, -1, -1]);
    // Header slot 1, member name slot 2, rows 6..8 cleared, exit row slot 3.
    assert_eq!(window.message(4).slot, 1);
    assert_eq!(window.message(5).slot, 2);
    assert_eq!(window.message(6).slot, -1);
    assert_eq!(window.message(0xD).slot, 3);
}

#[test]
fn mission_list_header_then_rows_and_cleared_empty_rows() {
    use crate::message::mission_window::{MissionPhase, MissionRow, MissionWindow};
    let mut window = MissionWindow::default();
    window.rows = vec![
        MissionRow {
            mission: 3,
            status: 1,
        },
        MissionRow {
            mission: 7,
            status: 1,
        },
    ];
    window.phase = MissionPhase::Active;
    let state = window.snapshot().expect("mission list live");
    let desired = mission_windows(&state);
    assert_eq!(desired.len(), 1);
    assert_eq!(desired[0].key, FieldWindowKey::MissionList);
    // Mission 3 (index 2) -> packet 8.
    assert_eq!(
        desired[0].ops[1],
        CampMsgOp::Packet {
            object: 3,
            index: 0,
            source: MISSION_MESSAGE,
            packet: 8,
        }
    );
    assert_eq!(desired[0].ops[3], CampMsgOp::Clear { object: 5 });
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(&[(1, 1, desired)], &mut pool);
    let list = &text.managers[0].windows[0].window;
    assert_eq!(list.ids, [0x31, 0x30, -1, -1]);
    assert_eq!(list.message(0x25).slot, 1);
    assert_eq!(list.message(3).slot, 2);
    assert_eq!(list.message(4).slot, 3);
    assert_eq!(pool.live_slots(), 3);
}

#[test]
fn training_rows_number_name_and_questions_for_locked_lessons() {
    use crate::message::training_window::{LESSONS, TrainingPhase, TrainingWindow};
    let mut states = [3u8; LESSONS];
    states[1] = 0;
    let mut window = TrainingWindow::new(1, states);
    window.phase = TrainingPhase::Active;
    let mut digits = [None; 10];
    for (digit, word) in digits.iter_mut().enumerate() {
        *word = Some(0x60 + digit as u16);
    }
    let ops = training_ops(&window.snapshot(), &digits);
    // Comments 1 and 0, then per row the number, the lesson name and, for
    // lesson 1 (flags 0), the questions with id 1.
    assert_eq!(
        ops[0],
        CampMsgOp::Packet {
            object: 0x34,
            index: 0,
            source: CampTextSource::TrainingEvent,
            packet: 1,
        }
    );
    assert_eq!(
        ops[3],
        CampMsgOp::Packet {
            object: 0x1E,
            index: 0,
            source: CampTextSource::TrainingEvent,
            packet: 5,
        }
    );
    assert_eq!(
        ops[6],
        CampMsgOp::Questions {
            object: 0x1F,
            index: 1,
        }
    );
    let mut sources = CampTextSources::default();
    sources
        .files
        .insert(CampTextSource::TrainingEvent, packets(100));
    sources.question = Some(0x70);
    let mut text = FieldText {
        sources,
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(
        &[(
            17,
            1,
            vec![FieldWindowDesired {
                draws: Vec::new(),
                key: FieldWindowKey::TrainingList,
                ops,
            }],
        )],
        &mut pool,
    );
    let list = &text.managers[0].windows[0].window;
    // Row 0's number "01": a slot and two digit cells.
    let number = list.message(8);
    assert!(number.shown());
    assert!(number.dropped.is_empty());
    // Row 1's name was replaced by question marks under id 0x31.
    assert_eq!(list.ids[1], 0x31);
    assert!(list.message(0x1F).shown());
}

#[test]
fn number_to_wide_text_pads_with_the_fill_and_keeps_the_low_digits() {
    // Narrow and wide number text.
    assert_eq!(number_to_text(5, 2, b'0'), b"05".to_vec());
    assert_eq!(number_to_text(123, 2, b'0'), b"23".to_vec());
    assert_eq!(number_to_text(-7, 3, b' '), b"-  7".to_vec());
    assert_eq!(number_to_text(40, 0, b'0'), b"40".to_vec());
    assert_eq!(
        number_to_wide_text(7, 2, b'0'),
        vec![0x82, 0x4F, 0x82, 0x56]
    );
    assert_eq!(
        number_to_wide_text(-1, 2, b' '),
        vec![0x81, 0x7C, 0x81, 0x40, 0x82, 0x50]
    );
}

#[test]
fn party_drop_ask_takes_0x1c_on_the_chr_in_out_window() {
    // The drop prompt knows whether it belongs to the character in/out
    // window (1 for window 20, 0 for window 13) and picks 0x1C / 0x37.
    let names = names_with(5, &[0x21]);
    let variant = crate::message::camp_windows::PARTY_SELECT_CONFIRM_VARIANT;
    for (window, packet) in [(13u32, 0x37u16), (20, 0x1C)] {
        let card = CampCardState::new(
            window,
            variant,
            "party drop ask window",
            true,
            0.0,
            0,
            0,
            0,
            0,
            [0; 4],
            0,
            0,
        );
        let ops = card_ops(&card, &names).expect("drop ask text");
        assert_eq!(
            ops[0],
            CampMsgOp::Packet {
                object: 4,
                index: 0,
                source: FIELD_CAMP_MESSAGE,
                packet,
            }
        );
    }
}

#[test]
fn a_scroll_draws_the_arriving_row_without_clear_msg_cache() {
    // The item scroll window has no update; the scrolling row draws the
    // arriving item with the held id (the id answers itself).
    let rows = |first: u16| {
        let mut ops = vec![camp(0x25, 1, 0x20)];
        for row in 0..10u8 {
            ops.push(packet_op(
                3 + row,
                0,
                MISSION_MESSAGE,
                4 * (first + u16::from(row)),
            ));
        }
        ops
    };
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    let still = FieldWindowDesired {
        key: FieldWindowKey::MissionList,
        ops: rows(0),
        draws: Vec::new(),
    };
    text.apply(&[(1, 1, vec![still.clone()])], &mut pool);
    let ids = text.managers[0].windows[0].window.ids;
    let scrolling = FieldWindowDesired {
        draws: vec![packet_op(0xD, 0, MISSION_MESSAGE, 40)],
        ..still
    };
    text.apply(&[(1, 1, vec![scrolling])], &mut pool);
    let list = &text.managers[0].windows[0].window;
    assert_eq!(list.ids, ids);
    assert_eq!(list.message(3).slot, 2);
    assert_eq!(list.message(0xD).slot, 12);
    assert_eq!(pool.live_slots(), 12);
}

fn one_window(key: FieldWindowKey, ops: Vec<CampMsgOp>) -> FieldWindowDesired {
    FieldWindowDesired {
        key,
        ops,
        draws: Vec::new(),
    }
}

#[test]
fn event_item_lists_take_their_ids_in_add_order() {
    // The new-item list: objects 3/0xA show camp messages 0x43/0x39 with id
    // 0, rows the item name and icon with id 1; the own-item list: object
    // 0x31 shows 0x42 with id 1, rows with id 0.
    use crate::inventory::{ItemInfo, PersonalInventory};
    use crate::message::event_item_replace::Replacement;
    use lycoris_formats::item_parameters::ItemParameters;
    let mut bytes = vec![0; 28 * 6];
    for n in 1..6 {
        bytes[n * 28 + 0x14] = 0x10;
        bytes[n * 28 + 0x15] = 0x80;
    }
    let table = ItemParameters::parse(&bytes, 6).expect("item table");
    let mut inventory = PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    };
    inventory.second[0] = ItemInfo([1, 0, 7, 0]);
    let window = Replacement::new(&[(2, 3)], &inventory, &table).expect("replacement");
    let desired = event_item_windows(&window);
    assert_eq!(desired[0].key, FieldWindowKey::EvNewItemList);
    assert_eq!(desired[0].ops[0], camp(3, 0, 0x43));
    assert_eq!(desired[0].ops[1], camp(0xA, 0, 0x39));
    assert_eq!(
        desired[0].ops[2],
        CampMsgOp::ItemName {
            object: 5,
            index: 1,
            item: 2,
        }
    );
    assert_eq!(
        desired[0].ops[3],
        CampMsgOp::ItemName {
            object: 6,
            index: 1,
            item: 0,
        }
    );
    assert_eq!(desired[1].key, FieldWindowKey::EvMyItemList);
    assert_eq!(desired[1].ops[0], camp(0x31, 1, 0x42));
    let mut sources = sources();
    sources.item_names.insert(1, vec![0x21]);
    sources.item_names.insert(2, vec![0x22]);
    let mut text = FieldText {
        sources,
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(&[(24, 1, desired)], &mut pool);
    let windows = &text.managers[0].windows;
    assert_eq!(windows[0].window.ids, [0x30, 0x31, -1, -1]);
    assert_eq!(windows[1].window.ids, [0x33, 0x32, -1, -1]);
}

#[test]
fn dictionary_list_rows_name_unmet_questions_and_clear_past_the_list() {
    // The dictionary list: 10 visible rows; a record shows the character name
    // with id 1, an unmet one (state 0) question marks with id 2; rows past
    // the list are cleared.
    use crate::message::friend_dictionary_window::{
        DictionaryPhase, DictionaryRow, FriendDictionaryWindow, TRANSITION_FRAMES,
    };
    let row = |character: u16, state: u8| DictionaryRow {
        character,
        state,
        name_sort: character,
        race_sort: u32::from(character),
    };
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(5, 1), row(6, 0)]);
    window.send(crate::message::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.phase, DictionaryPhase::List);
    let mut table = vec![[0u16; 16]; 0x131];
    table[5][0] = 0x21;
    table[6][..2].copy_from_slice(&[0x22, 0x23]);
    let names = PersonalNames::new(table);
    let state = window.publish();
    let desired = dictionary_windows(&state, &names);
    let list = desired
        .iter()
        .find(|want| want.key == FieldWindowKey::DictionaryList)
        .expect("list window");
    let unmet = if state.rows[0].character == 6 { 8 } else { 9 };
    assert!(list.ops.contains(&CampMsgOp::Questions {
        object: unmet,
        index: 2,
    }));
    // Rows 2..9 are past the list.
    assert!(list.ops.contains(&CampMsgOp::Clear { object: 10 }));
    assert!(list.ops.contains(&CampMsgOp::Clear { object: 17 }));
}

#[test]
fn clear_change_msg_keeps_the_labels_and_frees_every_id() {
    // A page change frees the ids (slots kept) and clears objects 4..7;
    // objects 1..3 keep their messages.
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    let detail = vec![
        camp(1, 0, 0x30),
        camp(2, 0, 0x31),
        camp(3, 0, 0x32),
        camp(4, 1, 0x33),
        camp(5, 2, 0x34),
    ];
    text.apply(
        &[(
            22,
            1,
            vec![one_window(FieldWindowKey::DictionaryDetail, detail)],
        )],
        &mut pool,
    );
    let clear = (4..=7).map(|object| CampMsgOp::Clear { object }).collect();
    text.apply(
        &[(
            22,
            1,
            vec![one_window(FieldWindowKey::DictionaryDetail, clear)],
        )],
        &mut pool,
    );
    let state = &text.managers[0].windows[0];
    assert_eq!(state.window.ids, [-1; 4]);
    assert_eq!(state.window.message(1).slot, 1);
    assert_eq!(state.window.message(3).slot, 3);
    assert_eq!(state.window.message(4).slot, -1);
    assert_eq!(pool.live_slots(), 3);
    assert!(state.published.contains(&1) && state.published.contains(&4));
}

#[test]
fn world_warp_name_reads_the_hovered_point_of_kind_two_or_three() {
    // The warp map name: the map point name with id 0 (packet map % 1000);
    // no hover clears it.
    let mut window = crate::message::window_camp::CampStyleWindow::default();
    window.warp_region = Some(1);
    window.warp_name_map = Some(1042);
    let process = |window: crate::message::window_camp::CampStyleWindow| WindowProcess {
        id: 18,
        state: WindowProcessState::CampStyle(Box::new(window)),
        opened_tick: 1,
        text: Vec::new(),
        local_tiles: None,
    };
    let names = PersonalNames::default();
    let digits = [None; 10];
    let sources = CampTextSources::default();
    let hovered = desired(&process(window.clone()), &names, None, &sources, &digits);
    assert_eq!(hovered[0].key, FieldWindowKey::WarpPointName);
    assert_eq!(
        hovered[0].ops,
        vec![packet_op(2, 0, CampTextSource::MapPointNames(1), 42)]
    );
    window.warp_name_map = None;
    let none = desired(&process(window), &names, None, &sources, &digits);
    assert_eq!(none[0].ops, vec![CampMsgOp::Clear { object: 2 }]);
}

fn item_row(item: u16, source_slot: u32) -> crate::message::item_select_window::ItemSelectRow {
    crate::message::item_select_window::ItemSelectRow {
        item,
        count: 1,
        maximum_quantity: 1,
        source_slot,
        kind: 5,
        price: 10,
        owned: 0,
        owned_marker: false,
        enabled: true,
        purchasable: true,
    }
}

#[test]
fn gramophone_list_header_stop_label_and_simple_info() {
    // The present list: object 0x28 shows packet 0xD with id 1 for type 6;
    // the stop row (item 0) takes the low half of its packet pair 0x001A0019
    // with id 1; the selection info takes the high half 0x1A.
    use crate::message::item_select_window::ItemSelectWindow;
    use crate::message::window::WindowParam;
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 1,
        character_b: 2,
        field_08: 6,
        field_09: 0,
    }));
    window.set_session(&[item_row(30, 4)], 0);
    window.send(11);
    let desired = item_select_windows(&window.publish());
    assert_eq!(desired[0].key, FieldWindowKey::ItemList);
    assert_eq!(desired[0].ops[0], camp(0x28, 1, 0xD));
    assert_eq!(
        desired[0].ops[1],
        CampMsgOp::ItemName {
            object: 0xC,
            index: 0,
            item: 0,
        }
    );
    assert_eq!(desired[0].ops[2], camp(0xC, 1, 0x19));
    assert_eq!(
        desired[0].ops[3],
        CampMsgOp::ItemName {
            object: 0xD,
            index: 0,
            item: 30,
        }
    );
    assert_eq!(desired[1].key, FieldWindowKey::ItemSInfo);
    assert_eq!(desired[1].ops, vec![camp(3, 0, 0x1A)]);
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(&[(7, 1, desired)], &mut pool);
    let windows = &text.managers[0].windows;
    assert_eq!(windows[0].window.ids, [0x31, 0x30, -1, -1]);
    assert_eq!(windows[1].window.ids, [0x32, -1, -1, -1]);
}

#[test]
fn shop_list_headings_take_index_one_and_a_sale_uses_0x3d() {
    // The shop list: objects 0x43..0x45 show 0x3A (or 0x3D for subtype 9),
    // 0x3B and 0x3C with id 1; the shop info shows the item message with id 0.
    use crate::message::item_select_window::ItemSelectWindow;
    use crate::message::window::WindowParam;
    for (subtype, heading) in [(8u8, 0x3Au16), (9, 0x3D)] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 2,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[item_row(12, 0)], 100);
        window.send(11);
        let desired = item_select_windows(&window.publish());
        assert_eq!(desired[0].ops[0], camp(0x43, 1, heading));
        assert_eq!(desired[0].ops[2], camp(0x45, 1, 0x3C));
        assert_eq!(desired[1].ops, vec![packet_op(3, 0, ITEM_DESCRIPTIONS, 12)]);
    }
}

#[test]
fn a_deleted_shop_list_frees_its_text_once_its_exit_ends() {
    use crate::message::item_select_window::{ItemSelectWindow, SHOP_TRANSITION_FRAMES};
    use crate::message::window::{WindowInput, WindowParam};
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 1,
        character_b: 2,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[item_row(12, 0)], 100);
    window.send(11);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Cancel));
    window.run(1.0, None);
    let keys = |window: &ItemSelectWindow| -> Vec<_> {
        item_select_windows(&window.publish())
            .iter()
            .map(|desired| desired.key)
            .collect()
    };
    assert!(keys(&window).contains(&FieldWindowKey::ItemList));
    window.run(SHOP_TRANSITION_FRAMES, None);
    let keys = keys(&window);
    assert!(!keys.contains(&FieldWindowKey::ItemList));
    assert!(keys.contains(&FieldWindowKey::ItemSInfo));
}

#[test]
fn party_sort_type_shows_camp_packet_0x2f_plus_the_mode() {
    // The sort-type window: object 1 shows camp message sort mode + 0x2F with
    // id 0.
    let sort = crate::message::camp_windows::PartySortTypeSnapshot::new(3, 0.0, false, None);
    assert_eq!(sort.packet(), 0x32);
    let mut text = FieldText {
        sources: sources(),
        ..FieldText::default()
    };
    let mut pool = TextPool::new();
    text.apply(
        &[(
            13,
            1,
            vec![one_window(
                FieldWindowKey::PartySortType,
                vec![camp(1, 0, sort.packet())],
            )],
        )],
        &mut pool,
    );
    let window = &text.managers[0].windows[0].window;
    assert_eq!(window.ids, [0x30, -1, -1, -1]);
    assert!(window.message(1).shown());
}
