use super::super::super::{PlaybackPolicy, World};
use super::{CAMP_MESSAGE, SKILL_NAMES};
use crate::message::text_pool::{CampMsgOp, CampPackets, CampTextSource};
use crate::world::camp_paf_window::CampPafWindow;
use crate::world::game_mode::{CARD_NAME_TEXT, CARD_SKILL_TEXT, CampWindowKey};
use lycoris_core::GameBuild;
use lycoris_formats::paf::Paf;
use std::io;
use std::sync::Arc;

fn card_window() -> Option<CampPafWindow> {
    Some(CampPafWindow::new(&Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 1,
        primitive_count: 0,
        last_block_words: 0,
        blocks: Vec::new(),
        end: 0,
    }))
}

/// A packet as `RmfStartSimple` reads it: glyph count, no speaker words,
/// then the glyph words.
fn packet(words: &[u16]) -> Option<Arc<[u8]>> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    Some(Arc::from(bytes))
}

/// `count` packets, packet `n` one glyph `base + n`.
fn file(count: u16, base: u16) -> Arc<CampPackets> {
    Arc::new(CampPackets {
        packets: (0..count).map(|n| packet(&[base + n])).collect(),
    })
}

fn load(world: &mut World, source: CampTextSource, packets: Arc<CampPackets>) {
    world
        .game_mode
        .menu
        .text
        .sources
        .files
        .insert(source, packets);
}

/// Characters 2 (three name glyphs, skill 5) and 3 (two name glyphs, no
/// skill) in the party, the Camp started (state_Loading's bitmap).
/// One Camp text step with every file the windows name already asked for,
/// as `prepare_camp_text_sources` leaves them between Runs: a file a test
/// did not `load` is one the provider could not give (the console's "not
/// loaded"), not one the port has not read yet.
fn run(world: &mut World) {
    let desired = world.camp_text_windows();
    let sources = &mut world.game_mode.menu.text.sources;
    for window in desired {
        for op in window.ops {
            match op {
                CampMsgOp::Packet { source, .. } if !sources.files.contains_key(&source) => {
                    sources.attempted.insert(source);
                }
                CampMsgOp::ItemName { item, .. } if !sources.item_names.contains_key(&item) => {
                    sources.item_attempted.insert(item);
                }
                _ => {}
            }
        }
    }
    sources.prepared = true;
    world.run_camp_text();
}

/// The port reads the Camp's message files between Runs. A window whose
/// file was not asked for yet waits with its Update (the console has the
/// files loaded before any window runs, CheckAndLoadMsgData), and makes its
/// text in the first Run that has them.
#[test]
fn a_window_waits_for_files_not_asked_for_yet() -> io::Result<()> {
    let mut world = camp()?;
    world.game_mode.menu.party_card_windows[0] = card_window();
    let unread = {
        let desired = world.camp_text_windows();
        let sources = &world.game_mode.menu.text.sources;
        desired.iter().any(|window| !sources.ready(&window.ops))
    };
    world.run_camp_text();
    if unread {
        assert!(
            world
                .game_mode
                .menu
                .text
                .window(CampWindowKey::Card(0))
                .is_none(),
            "the card waits for its files"
        );
    }
    run(&mut world);
    let card0 = &world
        .game_mode
        .menu
        .text
        .window(CampWindowKey::Card(0))
        .unwrap()
        .window;
    assert_eq!(card0.ids, [1, 2, -1, -1]);
    Ok(())
}

fn camp() -> io::Result<World> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-text".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_party([2, 3, 0, 0, 0]);
    for (character, name, skill) in [
        (2u32, &[0x0130u16, 0x0131, 0x0132][..], 5u8),
        (3, &[0x0140, 0x0141][..], 0),
    ] {
        let person = ready
            .state
            .people
            .get_mut(character)
            .ok_or_else(|| io::Error::other("missing record"))?;
        let prefix = person.prefix_mut();
        for (index, word) in name.iter().enumerate() {
            prefix[0x2C + index * 2..0x2E + index * 2].copy_from_slice(&word.to_le_bytes());
        }
        prefix[0x58] = skill;
    }
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    Ok(world)
}

/// The Top page with both party card windows added.
fn top_menu() -> io::Result<World> {
    let mut world = camp()?;
    world.game_mode.menu.party_card_windows[0] = card_window();
    world.game_mode.menu.party_card_windows[1] = card_window();
    load(&mut world, SKILL_NAMES, file(0x27, 0x0230));
    Ok(world)
}

/// CCampPartyStatus_Base::Init adds the cards in slot order; each card's
/// Update (40D810) takes GetMsgID(0) for the name and GetMsgID(1) for the
/// skill name from the Camp bitmap (0x1B ids from 1, state_Loading
/// 410F80..410FB0), and each message TextOuts into the first free slot with
/// a cell per glyph (speed 0). Card 0: ids 1, 2; name slot 1 (three cells),
/// skill slot 2 (one cell). Card 1: ids 3, 4; name slot 3 (two cells);
/// skill 0 is ClearMsg (3236C8): no slot, but id 4 is still held.
#[test]
fn top_menu_party_cards_take_retail_ids_and_slots() -> io::Result<()> {
    let mut world = top_menu()?;
    run(&mut world);
    let text = &world.game_mode.menu.text;
    let card0 = &text.window(CampWindowKey::Card(0)).unwrap().window;
    let card1 = &text.window(CampWindowKey::Card(1)).unwrap().window;
    assert_eq!(card0.ids, [1, 2, -1, -1]);
    assert_eq!(card1.ids, [3, 4, -1, -1]);
    assert_eq!(card0.message(CARD_NAME_TEXT).slot, 1);
    assert!(card0.message(CARD_NAME_TEXT).dropped.is_empty());
    assert_eq!(card0.message(CARD_SKILL_TEXT).slot, 2);
    assert!(card0.message(CARD_SKILL_TEXT).shown());
    assert_eq!(card1.message(CARD_NAME_TEXT).slot, 3);
    assert!(!card1.message(CARD_SKILL_TEXT).shown());
    assert!((1..=4).all(|id| text.ids.held(id)));
    assert!(!text.ids.held(5));
    let pool = &world.talk.runtime.text_pool;
    assert_eq!(pool.live_slots(), 3);
    assert_eq!(pool.held_cells(), 6);
    // A second text step with the same windows makes nothing new.
    run(&mut world);
    assert_eq!(world.talk.runtime.text_pool.live_slots(), 3);
    Ok(())
}

/// The card windows deleted (`~CCampWindow` -> ClearObjects: ClearMsgCache's
/// ClearTextCache per id and the ids freed, then each object's ClearMsg):
/// no slot, no id and, after RefreshCache, no cell is left.
#[test]
fn deleted_party_cards_release_their_slots_ids_and_cells() -> io::Result<()> {
    let mut world = top_menu()?;
    run(&mut world);
    world.game_mode.menu.party_card_windows = Default::default();
    run(&mut world);
    let text = &world.game_mode.menu.text;
    assert!(text.windows.is_empty());
    assert!(!(1..=0x1B).any(|id| text.ids.held(id)));
    let pool = &mut world.talk.runtime.text_pool;
    assert_eq!(pool.live_slots(), 0);
    assert_eq!(pool.held_cells(), 0);
    pool.refresh_cache();
    assert_eq!(pool.uploads(), 0);
    Ok(())
}

/// With every slot taken, TextOut answers -1 (GetSlot 2BA5A8): SetMsg keeps
/// -1 and attaches no sprites (2EAB08), so the card's name and skill name are
/// left out; the ids are still taken and the Camp carries on.
#[test]
fn a_full_pool_leaves_the_card_text_out_and_carries_on() -> io::Result<()> {
    let mut world = top_menu()?;
    let pool = &mut world.talk.runtime.text_pool;
    while pool.text_out(9) >= 0 {}
    run(&mut world);
    let card0 = &world
        .game_mode
        .menu
        .text
        .window(CampWindowKey::Card(0))
        .unwrap()
        .window;
    assert_eq!(card0.ids, [1, 2, -1, -1]);
    assert_eq!(card0.message(CARD_NAME_TEXT).slot, -1);
    assert!(!card0.message(CARD_NAME_TEXT).shown());
    assert!(!card0.message(CARD_SKILL_TEXT).shown());
    Ok(())
}

/// RmfStartSimple answers -1 without TextOut when the message file is not
/// loaded (2EC004..2EC010): the skill name takes no slot, the name does.
#[test]
fn a_skill_name_from_an_unloaded_file_takes_no_slot() -> io::Result<()> {
    let mut world = camp()?;
    world.game_mode.menu.party_card_windows[0] = card_window();
    run(&mut world);
    let card0 = &world
        .game_mode
        .menu
        .text
        .window(CampWindowKey::Card(0))
        .unwrap()
        .window;
    assert_eq!(card0.ids, [1, 2, -1, -1]);
    assert_eq!(card0.message(CARD_NAME_TEXT).slot, 1);
    assert_eq!(card0.message(CARD_SKILL_TEXT).slot, -1);
    assert_eq!(world.talk.runtime.text_pool.live_slots(), 1);
    Ok(())
}

/// CCampPersonalStatus::Update 401F90 for character 2 (no ailment, skill
/// 5): six Camp labels under GetMsgID(0) (slots 1..6, one id), the name
/// under GetMsgID(1) (slot 7), SetQueerName(0) is ClearMsg under
/// GetMsgID(2), the skill name under GetMsgID(3) (slot 8). Ids 1..4.
#[test]
fn personal_status_takes_one_id_per_index_and_a_slot_per_message() -> io::Result<()> {
    let mut world = camp()?;
    load(&mut world, CAMP_MESSAGE, file(0x30, 0x0330));
    load(&mut world, SKILL_NAMES, file(0x27, 0x0230));
    let menu = &mut world.game_mode.menu;
    assert!(menu.confirm());
    assert!(menu.start_status_party(2, 0));
    assert!(menu.start_status_personal(2));
    run(&mut world);
    let status = &world
        .game_mode
        .menu
        .text
        .window(CampWindowKey::PersonalStatus)
        .unwrap()
        .window;
    assert_eq!(status.ids, [1, 2, 3, 4]);
    let slots: Vec<i32> = [0x0B, 0x0F, 0x10, 0x11, 0x12, 0x19, 2, 0x1A]
        .into_iter()
        .map(|object| status.message(object).slot)
        .collect();
    assert_eq!(slots, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(!status.message(5).shown());
    // CreatePersonalWindow 403FA0 then adds the EquipSelect (its 0xF label,
    // slot 9) and the Tec window (its 0x11 label, slot 10; no technique
    // data, so no rows).
    assert_eq!(world.talk.runtime.text_pool.live_slots(), 10);
    Ok(())
}

/// Technique data for character 2: costs 2..11 for ids 0..9, none for 10
/// and 11 (`volty`: id 10 costs 1).
fn personal_facts(volty: bool) -> crate::world::camp_personal::CampPersonalPresentation {
    use crate::world::camp_personal::{
        CampAttackFacts, CampCommandFacts, CampPersonalPresentation,
    };
    let mut costs = [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0xFF, 0xFF];
    if volty {
        costs[10] = 1;
    }
    CampPersonalPresentation {
        character: 2,
        name_words: [0; 16],
        experience_group: 0,
        total_experience: 0,
        equipment: [None; 4],
        stats: Default::default(),
        attacks: CampAttackFacts {
            style: 0,
            weapon_class: 1,
            capacity: 20,
            configured: Some([0, 1, 15, 15, 15]),
        },
        commands: CampCommandFacts {
            page: 0,
            scroll: 0,
            ids: [0; 30],
            count: 0,
        },
        leader: true,
        party_count: 2,
        technique_costs: Some(costs),
        commands_available: false,
        current_hero: true,
        equipment_greyed: false,
        weapon_level: 1,
        // Techniques 0 and 1 learned at level 1, the rest later.
        technique_requirements: Some([0, 1, 5, 5, 5, 5, 5, 5, 5, 5, 5]),
        volty_second_row: Some(false),
        ailment: 0,
    }
}

const TECHNIQUE: CampTextSource = CampTextSource::Technique {
    character: 2,
    style: 0,
    weapon: 1,
};

/// The Personal page of character 2 (the current hero) with the given
/// facts published; the Camp message and its technique message loaded.
fn personal(volty: bool) -> io::Result<World> {
    let mut world = camp()?;
    load(&mut world, CAMP_MESSAGE, file(0x30, 0x0330));
    load(&mut world, TECHNIQUE, file(0x20, 0x0530));
    let menu = &mut world.game_mode.menu;
    assert!(menu.confirm());
    assert!(menu.start_status_party(2, 0));
    assert!(menu.start_status_personal(2));
    menu.personal_facts = Some(personal_facts(volty));
    Ok(world)
}

/// CCampTecWindow::Update 3FDBF0 (current character, slots 0, 1, 15, 15,
/// 15), then with the edit open CCampTecListWindow::Update 3FC3B0 and its
/// simple info's Init Update 3FCA40. Status ids 1..4 (slots 1..7: no skill
/// file), EquipSelect ids 5, 6 (label slot 8, no gear), Tec window id 7 for
/// its label (slot 9) and id 8 for the two names (slots 10, 11); the empty
/// slots are ClearMsg. The list: GetMsgID(2) first (id 9, label slot 12),
/// GetMsgID(0) for the rows (id 10; techniques 0, 1 slots 13, 14), GetMsgID(1)
/// for ChangeQuestions on the eight unlearned rows (id 11: each ClearMsg
/// frees its slot and SetSJISMsg takes it again, slots 15..22), the Decide
/// label under id 9 (slot 23). The info: GetMsgID(0) id 12, technique 0's
/// description (packet 1, slot 24).
#[test]
fn tec_window_list_and_info_take_retail_ids_and_slots() -> io::Result<()> {
    let mut world = personal(false)?;
    run(&mut world);
    {
        let text = &world.game_mode.menu.text;
        let tec = &text.window(CampWindowKey::TecWindow).unwrap().window;
        assert_eq!(tec.ids, [7, 8, -1, -1]);
        let slots: Vec<i32> = (0x0D..0x12)
            .map(|object| tec.message(object).slot)
            .collect();
        assert_eq!(slots, [10, 11, -1, -1, -1]);
        assert_eq!(
            text.window(CampWindowKey::EquipSelect).unwrap().window.ids,
            [5, 6, -1, -1]
        );
    }
    let edit = crate::world::camp_personal::TecEdit::open([0, 1, 15, 15, 15], 20);
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .open_tec(edit)
    );
    run(&mut world);
    let text = &world.game_mode.menu.text;
    let list = &text.window(CampWindowKey::TecList).unwrap().window;
    assert_eq!(list.ids, [10, 11, 9, -1]);
    assert_eq!(list.message(3).slot, 12);
    let rows: Vec<i32> = (5..15).map(|object| list.message(object).slot).collect();
    assert_eq!(rows, [13, 14, 15, 16, 17, 18, 19, 20, 21, 22]);
    assert_eq!(list.message(0x0F).slot, 23);
    let info = &text.window(CampWindowKey::TecInfo).unwrap().window;
    assert_eq!(info.ids, [12, -1, -1, -1]);
    assert_eq!(info.message(3).slot, 24);
    assert_eq!(world.talk.runtime.text_pool.live_slots(), 24);
    Ok(())
}

/// CCampVoltyWindow::Update 4011A0: before the Volty opens only its 0x12
/// label (GetMsgID(2)); opened (SetWorking(1)) the current character's
/// rows: GetMsgID(0) for techniques 0xB and 0xA (objects 5, 8), GetMsgID(1)
/// for ChangeQuestions on object 8 (second row not learned). The info
/// window OnPush adds has `+0xD0` 0xB: technique 0xB's description.
#[test]
fn volty_rows_appear_once_it_works_and_its_info_follows() -> io::Result<()> {
    let mut world = personal(true)?;
    run(&mut world);
    {
        let volty = &world
            .game_mode
            .menu
            .text
            .window(CampWindowKey::Volty)
            .unwrap()
            .window;
        // Status 1..4, EquipSelect 5, 6, Tec 7, 8; the Volty's label id 9.
        assert_eq!(volty.ids, [-1, -1, 9, -1]);
        assert!(volty.message(3).shown());
        assert!(!volty.message(5).shown());
    }
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .open_volty()
    );
    run(&mut world);
    let text = &world.game_mode.menu.text;
    let volty = &text.window(CampWindowKey::Volty).unwrap().window;
    assert_eq!(volty.ids, [10, 11, 9, -1]);
    assert!(volty.message(5).shown());
    assert!(volty.message(8).shown());
    let info = text.window(CampWindowKey::VoltyInfo).unwrap();
    assert_eq!(info.window.ids, [12, -1, -1, -1]);
    assert_eq!(
        info.ops,
        [crate::message::text_pool::CampMsgOp::Packet {
            object: 3,
            index: 0,
            source: TECHNIQUE,
            packet: 23,
        }]
    );
    Ok(())
}

/// CCampSkillListWindow::Update 3FADF0: objects 4 and 0x44 under
/// GetMsgID(0); DrawListItem 3FAB20 for the two listed skills under
/// GetMsgID(1) (objects 0xE, 0xF); rows past the count are ClearMsg with no
/// id.
#[test]
fn skill_list_rows_follow_draw_list_item() -> io::Result<()> {
    let mut world = personal(false)?;
    load(&mut world, SKILL_NAMES, file(0x27, 0x0230));
    let flags = crate::flags::EventFlags::from_words([0; 256]);
    let mut list = crate::world::camp_status_lists::PersonalList::new(true, 0, &flags);
    list.ids[..2].copy_from_slice(&[5, 9]);
    list.ranks[..2].copy_from_slice(&[1, 2]);
    list.count = 2;
    world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .open_list(list);
    run(&mut world);
    let text = &world.game_mode.menu.text;
    let skills = &text.window(CampWindowKey::SkillList).unwrap().window;
    // Status 1..4, EquipSelect 5, 6, Tec 7, 8: the list's ids 9 and 10.
    assert_eq!(skills.ids, [9, 10, -1, -1]);
    for object in [4, 0x44, 0x0E, 0x0F] {
        assert!(skills.message(object).shown(), "object {object:#x}");
    }
    assert!(!skills.message(0x10).shown());
    Ok(())
}

/// CCampItemListWindow::Update 407140 on the normal bank: object 0x31
/// GetMsgID(0) SetCampMsg 0x2C; two rows' names (SetItemNameAndIcon ->
/// SetItemMsg2) under the same id, the six empty rows ClearMsg. The simple
/// info (409510, `+0xD4` clear) describes the selected row's item under
/// its own GetMsgID(0).
#[test]
fn item_list_and_simple_info_take_retail_ids_and_slots() -> io::Result<()> {
    use super::ITEM_DESCRIPTIONS;
    use crate::message::window_items::{CampItemRow, CampItemsChild, ItemTab, ItemsPhase};
    let mut world = camp()?;
    load(&mut world, CAMP_MESSAGE, file(0x30, 0x0330));
    load(&mut world, ITEM_DESCRIPTIONS, file(0x40, 0x0630));
    if let Some(seed) = world.session_seed.as_mut() {
        seed.state.config.set_current_character(2);
    }
    for item in [0x10u16, 0x11] {
        world
            .game_mode
            .menu
            .text
            .sources
            .item_names
            .insert(item, vec![0x0700 + item, 0x0701 + item]);
    }
    let row = |item| CampItemRow {
        inventory_index: 0,
        item,
        quantity: 1,
        equipped: false,
        kind: 4,
        can_discard: true,
        can_use: true,
    };
    let menu = &mut world.game_mode.menu;
    menu.page = crate::world::game_mode::CampPage::Items;
    menu.items = Some(CampItemsChild {
        tab: ItemTab::All,
        selected_row: 1,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
    });
    menu.items_rows = Some(vec![row(0x10), row(0x11)]);
    menu.items_focus = Some(crate::world::game_mode::CampItemsFocus::List);
    run(&mut world);
    let text = &world.game_mode.menu.text;
    // CCampItemBack::Update 408A20: the current character's record ->
    // object 1 GetMsgID(0) SetCampMsg 0x14 (id 1, slot 1).
    let back = &text.window(CampWindowKey::ItemBack).unwrap().window;
    assert_eq!(back.ids, [1, -1, -1, -1]);
    assert_eq!(back.message(1).slot, 1);
    let list = &text.window(CampWindowKey::ItemList).unwrap().window;
    assert_eq!(list.ids, [2, -1, -1, -1]);
    assert_eq!(list.message(0x31).slot, 2);
    assert_eq!((list.message(3).slot, list.message(4).slot), (3, 4));
    assert!(!list.message(5).shown());
    let info = &text.window(CampWindowKey::ItemSimpleInfo).unwrap().window;
    assert_eq!(info.ids, [3, -1, -1, -1]);
    assert_eq!(info.message(3).slot, 5);
    assert_eq!(world.talk.runtime.text_pool.live_slots(), 5);
    Ok(())
}

/// CCampMsgObject::SetMapPointNameMsg 323390: `divu map, 0x3E8` / `mfhi`
/// (3233CC..3233D8): map 1005 reads packet 5 of the region's point names
/// (GetMsgID(1), 416528).
#[test]
fn map_point_name_reads_packet_map_mod_1000() -> io::Result<()> {
    let mut world = camp()?;
    assert!(world.game_mode.menu.start_map(0));
    load(
        &mut world,
        CampTextSource::MapPointNames(0),
        file(126, 0x0730),
    );
    if let Some(map) = world.game_mode.menu.map.as_mut() {
        map.region = Some(0);
        map.on_current = false;
        map.hover = Some(crate::world::game_mode::MapHover {
            map: 1005,
            position: [0, 0],
            kind: 2,
        });
    }
    run(&mut world);
    let name = world
        .game_mode
        .menu
        .text
        .window(CampWindowKey::MapName)
        .unwrap();
    assert_eq!(name.window.ids, [-1, 1, -1, -1]);
    assert!(name.window.message(2).shown());
    assert_eq!(
        name.ops,
        [crate::message::text_pool::CampMsgOp::Packet {
            object: 2,
            index: 1,
            source: CampTextSource::MapPointNames(0),
            packet: 5,
        }]
    );
    Ok(())
}

/// CCampLinkNaviWindow::Update 3F9BF0 then CCampLinkRankWindow::Update
/// 3F8810 (the Navi's Init adds the Rank after its own Update, 3F9E08 /
/// 3F9ECC). Slot 0 holds link 3, slots 1..3 none, no rank view: Navi
/// GetMsgID(1) for object 3 (id 1), GetMsgID(0) for slot 0's link name (id
/// 2), the empty slots reuse id 1; Rank GetMsgID(1) with ClearMsg (id 3),
/// GetMsgID(2) for object 0x19 (id 4). Slots 1..5 for the Navi's five
/// messages, 6 for the Rank's label.
#[test]
fn link_navi_and_rank_take_retail_ids_and_slots() -> io::Result<()> {
    use super::{CAMP_MESSAGE, LINK_NAMES};
    let mut world = camp()?;
    load(&mut world, CAMP_MESSAGE, file(0x30, 0x0330));
    load(&mut world, LINK_NAMES, file(10, 0x0430));
    let menu = &mut world.game_mode.menu;
    let mut link = crate::message::window_link::LinkState::new();
    link.equipped_ids = [3, 0, 0, 0];
    menu.link = Some(link);
    menu.page = crate::world::game_mode::CampPage::Link;
    run(&mut world);
    let text = &world.game_mode.menu.text;
    let navi = &text.window(CampWindowKey::LinkNavi).unwrap().window;
    let rank = &text.window(CampWindowKey::LinkRank).unwrap().window;
    assert_eq!(navi.ids, [2, 1, -1, -1]);
    assert_eq!(rank.ids, [-1, 3, 4, -1]);
    let slots: Vec<i32> = [3, 0x0C, 0x0D, 0x0E, 0x0F]
        .into_iter()
        .map(|object| navi.message(object).slot)
        .collect();
    assert_eq!(slots, [1, 2, 3, 4, 5]);
    assert_eq!(rank.message(0x19).slot, 6);
    assert!(!rank.message(3).shown());
    Ok(())
}

/// CRadiCampMapBasic::state_Init 3F6800..3F68B4: the map camp's manager
/// bitmap holds 5 ids from 1; with no map under the cursor DrawMapName
/// 4163F0 only clears object 2 (no GetMsgID).
#[test]
fn map_camp_bitmap_holds_five_ids_and_no_name_takes_none() -> io::Result<()> {
    let mut world = camp()?;
    assert!(world.game_mode.menu.start_map(0));
    run(&mut world);
    let text = &world.game_mode.menu.text;
    assert!(text.ids.enabled);
    assert_eq!((text.ids.count, text.ids.base), (5, 1));
    let name = &text.window(CampWindowKey::MapName).unwrap().window;
    assert_eq!(name.ids, [-1; 4]);
    assert!(!name.message(2).shown());
    Ok(())
}
