use super::*;

#[derive(Default)]
struct Host {
    commands: Vec<TacticsWindowCommand>,
    requested: Vec<u16>,
    sources: BTreeMap<u16, Arc<Paf>>,
    offsets: BTreeMap<u16, i16>,
    wide: bool,
}
impl TacticsPresentationHost for Host {
    fn wide(&self) -> bool {
        self.wide
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<Paf>> {
        self.requested.push(member);
        if let Some(source) = self.sources.get(&member) {
            return Ok(source.clone());
        }
        if member == 4 {
            return Ok(Arc::new(
                lycoris_formats::paf::Sequence {
                    clock: 0.0,
                    offset: [0; 2],
                    primitives: vec![Primitive {
                        position: Some([0; 2]),
                        size: Some([256, 12]),
                        depth: Some(966),
                        colours: Some([0x8080_8080; 4]),
                        ..Default::default()
                    }],
                    scratch_records: 0,
                }
                .snapshot(),
            ));
        }
        if matches!(member, 0x24 | 0x32 | 0x3e) {
            return Ok(list_layout());
        }
        if matches!(member, 0x5a | 0x5c) {
            return Ok(Arc::new(
                lycoris_formats::paf::Sequence {
                    clock: 0.0,
                    offset: [0; 2],
                    primitives: vec![Primitive {
                        position: Some([0; 2]),
                        size: Some([12, 8]),
                        depth: Some(940),
                        ..Default::default()
                    }],
                    scratch_records: 0,
                }
                .snapshot(),
            ));
        }
        Ok(Arc::new(Paf {
            offset: 0,
            attribute: 0,
            unknown: 0,
            duration: 12,
            primitive_count: 36,
            last_block_words: 0,
            blocks: Vec::new(),
            end: 0,
        }))
    }
    fn execute(&mut self, command: TacticsWindowCommand) -> io::Result<()> {
        self.commands.push(command);
        Ok(())
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        Ok(self.offsets.get(&member).copied().unwrap_or(0))
    }
}

fn descriptors() -> Arc<[u8]> {
    let mut bytes = vec![0; 0x118];
    for (offset, ids) in [(0x20, [0x4au32, 0x4c, 0x4e]), (0x30, [0xf4, 0xf6, 0xf8])] {
        for (slot, id) in ids.into_iter().enumerate() {
            bytes[offset + slot * 4..offset + slot * 4 + 4].copy_from_slice(&id.to_le_bytes());
        }
    }
    for (slot, object) in [9u32, 10, 11, 12].into_iter().enumerate() {
        bytes[0xe8 + slot * 4..0xec + slot * 4].copy_from_slice(&object.to_le_bytes());
    }
    for (slot, mask) in [pad::LEFT, pad::UP, pad::RIGHT, pad::DOWN]
        .into_iter()
        .enumerate()
    {
        bytes[0x108 + slot * 4..0x10c + slot * 4].copy_from_slice(&u32::from(mask).to_le_bytes());
    }
    Arc::from(bytes)
}
fn facts() -> TacticsWindowFacts {
    TacticsWindowFacts {
        hero: Some(ActorId {
            index: 0,
            generation: 1,
        }),
        hero_live: true,
        hero_character: 1,
        hero_leader: true,
        can_pause: true,
        can_item: true,
        can_tactics: true,
        items: vec![TacticsItemRow {
            number: 30,
            count: 3,
            use_style: 4,
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn start(facts: &TacticsWindowFacts) -> (TacticsWindowManager, Host) {
    let mut manager = TacticsWindowManager {
        stage: WindowStage::Loaded,
        ..Default::default()
    };
    manager.admit_descriptors(descriptors()).unwrap();
    let mut host = Host::default();
    manager.frame_in(facts, 1.0, &mut host).unwrap();
    (manager, host)
}

fn list_layout() -> Arc<Paf> {
    Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives: (0..36)
                .map(|index| Primitive {
                    position: Some([index as i16 * 4, index as i16 * 12]),
                    size: Some([160, 16]),
                    scale: Some([1.0; 2]),
                    depth: Some(940),
                    colours: Some([0x8080_8080; 4]),
                    ..Default::default()
                })
                .collect(),
            scratch_records: 0,
        }
        .snapshot(),
    )
}

#[test]
fn menu_teardown_releases_pause_now_and_keeps_the_exit_and_old_description_until_finished() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    list_wait(&mut manager, &facts, &mut host, 20);
    manager.clear(&mut host).unwrap();
    assert!(!manager.paused);
    assert!(manager.menu.is_none() && manager.info.is_none());
    let closing = manager
        .closing
        .iter()
        .find(|closing| closing.window.panel == TacticsPanel::Items)
        .unwrap();
    assert!(closing.window.window.contains(0x28));
    assert!(closing.window.cursor_line.is_none());
    assert!(closing.window.arrows.iter().all(Option::is_none));
    let info = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::ItemInfo)
        .unwrap();
    assert_eq!(info.selected_item.unwrap().number, 30);
    assert!(
        manager
            .closing
            .iter()
            .any(|closing| closing.window.window.contains(0xc2))
    );
    let mut restored = manager.clone();
    let mut restored_host = Host::default();
    for _ in 0..30 {
        list_tick(&mut manager, &facts, &mut host, 0);
        list_tick(&mut restored, &facts, &mut restored_host, 0);
        assert_eq!(manager, restored);
    }
    assert!(manager.closing.is_empty());
    assert!(
        manager
            .menu_frames()
            .iter()
            .all(|frame| !matches!(frame.panel, TacticsPanel::Items | TacticsPanel::ItemInfo))
    );
}

#[test]
fn combo_counter_requires_a_latched_target_hit_then_counts_up_caps_and_deletes_at_zero() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    let mut facts = facts;
    facts.hit_count = 2;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(
        manager.hit_counter.is_none(),
        "another actor's chain alone cannot open it"
    );
    facts.hit_count = 0;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    facts.hit_count = 1;
    facts.hit_counter_eligible = true;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.hit_counter_eligible);
    facts.hit_count = 2;
    facts.hit_counter_eligible = false;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(host.requested.ends_with(&[0xe8, 0xea, 0xec]));
    assert!(!manager.hit_counter_eligible);
    assert_eq!(manager.hit_counter_count, 2);
    for index in [1, 3] {
        assert_ne!(
            manager.hit_counter.as_ref().unwrap().window.primitives()[index].attribute(0)
                & 0x8000_0000,
            0
        );
    }
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::HitCounter)
        .unwrap();
    let effective = frame.pose.evaluate(0.0, [0; 2]);
    assert!(!effective.primitives[0].hidden(0));
    assert!(
        effective.primitives[1].hidden(0),
        "HideNumber retains the native one-digit counter"
    );
    facts.hit_count = 151;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(host.requested.last(), Some(&0xee));
    assert_eq!(manager.hit_counter_count, 99);
    for index in [1, 3] {
        assert_eq!(
            manager.hit_counter.as_ref().unwrap().window.primitives()[index].attribute(0)
                & 0x8000_0000,
            0
        );
    }
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::HitCounter)
        .unwrap();
    assert_eq!(frame.hit_count, 99);
    facts.hit_count = 1;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(
        manager.hit_counter_count, 99,
        "a nonzero count decrease does not change the retained counter"
    );
    facts.hit_count = 0;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.hit_counter.is_none());
    assert!(!manager.hit_counter_eligible);
    assert!(manager.closing.iter().any(|closing| {
        closing.window.panel == TacticsPanel::HitCounter
            && closing.window.window.contains(0xec)
            && closing.frame.hit_count == 99
    }));
}

fn analysis_facts() -> AnalysisDataFrame {
    AnalysisDataFrame {
        row: TacticsCharacterRow {
            character: 1001,
            instance: 2,
            actor: Some(ActorId {
                index: 7,
                generation: 3,
            }),
            hp: 17,
            hp_max: 50,
            name_variant: 4,
            ..Default::default()
        },
        level: 6,
        hidden_hp: true,
        defence_element: 3,
        special_effects: 0x2000,
    }
}

#[test]
fn analyze_dismissal_tests_previous_guard_and_restores_its_pause_once() {
    let mut host = Host::default();
    let mut manager = AnalysisWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())
        .unwrap();
    manager
        .frame_in(Some(analysis_facts()), 1.0, &mut host)
        .unwrap();
    assert_eq!(host.requested, [0x1a, 0xd6, 0xd8, 0xda]);
    manager
        .run(Some(analysis_facts()), pad::CROSS, 60.0, &mut host)
        .unwrap();
    assert_eq!(manager.result, 0);
    assert!(manager.paused);
    manager
        .run(Some(analysis_facts()), 0, 1.0, &mut host)
        .unwrap();
    assert_eq!(manager.result, 0, "the guard alone never auto-dismisses");
    manager
        .run(Some(analysis_facts()), pad::CROSS, 1.0, &mut host)
        .unwrap();
    assert_eq!(manager.result, -1);
    manager.clear(&mut host).unwrap();
    assert_eq!(
        host.commands
            .iter()
            .filter(|command| **command == TacticsWindowCommand::Pause(false))
            .count(),
        1
    );
}

fn idle(manager: &mut TacticsWindowManager) {
    if let Some(menu) = manager.menu.as_mut() {
        menu.window.stop_all();
    }
}
fn open_items(manager: &mut TacticsWindowManager, facts: &TacticsWindowFacts, host: &mut Host) {
    manager.request(0x3ea);
    manager.run(facts, 0, 0, 1.0, host).unwrap();
    manager.run(facts, 0, 0, 1.0, host).unwrap();
    idle(manager);
}

#[test]
fn tactics_messages_choose_item_pause_and_formation_request_wins_same_run() {
    let mut facts = facts();
    facts.learned_formations[1] = true;
    let (mut manager, mut host) = start(&facts);
    manager.request(0x3ea);
    manager.request(0x3eb);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(manager.mode, TacticsMode::Formation);
    assert_eq!(manager.result, 1);
    assert!(!manager.paused);
    assert!(host.requested.contains(&0x14));
    manager.clear(&mut host).unwrap();
    open_items(&mut manager, &facts, &mut host);
    assert_eq!(manager.mode, TacticsMode::Items);
    assert_eq!(manager.result, 2);
    assert!(manager.paused);
}
#[test]
fn item_decision_suppresses_direction_and_is_consumed_on_following_body_run() {
    let mut facts = facts();
    facts.items.push(TacticsItemRow {
        number: 40,
        count: 1,
        use_style: 4,
        ..Default::default()
    });
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    manager
        .run(&facts, pad::CROSS | pad::DOWN, pad::DOWN, 1.0, &mut host)
        .unwrap();
    assert_eq!(manager.selected, 30);
    assert!(
        host.commands
            .contains(&TacticsWindowCommand::SelectItem(30))
    );
    assert!(
        !host
            .commands
            .iter()
            .any(|command| matches!(command, TacticsWindowCommand::Item { .. }))
    );
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(host.commands.iter().any(|command|matches!(command,TacticsWindowCommand::Item{item,marker:None,..} if item.number==30)));
    assert!(!manager.paused);
    assert_eq!(manager.mode, TacticsMode::Normal);
}
#[test]
fn ether_offers_the_same_party_and_enemy_choices_as_herb_extract() {
    for (number, effect) in [(823, 0x16), (974, 0x83)] {
        let mut facts = facts();
        facts.items[0].number = number;
        facts.items[0].use_style = 2;
        facts.items[0].special_effect = effect;
        let row = |character| {
            Some(TacticsCharacterRow {
                character,
                actor: Some(ActorId {
                    index: character,
                    generation: 1,
                }),
                hp: 100,
                hp_max: 100,
                enabled: true,
                ..Default::default()
            })
        };
        facts.party[0] = row(1);
        facts.party[1] = row(2);
        facts.hero_target = row(1000);
        let (mut manager, mut host) = start(&facts);
        open_items(&mut manager, &facts, &mut host);
        manager.run(&facts, pad::CROSS, 0, 1.0, &mut host).unwrap();
        manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
        manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
        let menu = manager.menu.as_ref().unwrap();
        assert_eq!(menu.character_mode, 1);
        assert_eq!(
            menu.rows
                .iter()
                .map(|row| match row {
                    TacticsRow::Character(target) => target.character,
                    _ => panic!(),
                })
                .collect::<Vec<_>>(),
            [1, 2, 1000]
        );
    }
}

#[test]
fn revive_marker_accepts_absence_and_rejects_dead_but_still_present_actor() {
    let mut facts = facts();
    facts.items[0].use_style = 2;
    facts.items[0].special_effect = 0x7c;
    facts.party[0] = Some(TacticsCharacterRow {
        character: 2,
        instance: 4,
        actor: Some(ActorId {
            index: 3,
            generation: 1,
        }),
        hp: 0,
        ..Default::default()
    });
    facts.party[1] = Some(TacticsCharacterRow {
        character: 3,
        instance: 5,
        ..Default::default()
    });
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    manager.run(&facts, pad::CROSS, 0, 1.0, &mut host).unwrap();
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    idle(&mut manager);
    assert_eq!(manager.menu.as_ref().unwrap().character_mode, 2);
    list_wait(&mut manager, &facts, &mut host, 6);
    manager.run(&facts, pad::CROSS, 0, 1.0, &mut host).unwrap();
    assert!(manager.menu.as_ref().unwrap().working);
    manager
        .run(&facts, pad::DOWN, pad::DOWN, 1.0, &mut host)
        .unwrap();
    list_wait(&mut manager, &facts, &mut host, 6);
    manager.run(&facts, pad::CROSS, 0, 1.0, &mut host).unwrap();
    assert_eq!(manager.marker.unwrap().character, 3);
}
fn list_tick(
    manager: &mut TacticsWindowManager,
    facts: &TacticsWindowFacts,
    host: &mut Host,
    input: u16,
) {
    manager.run_primitives(1.0);
    manager.run(facts, input, input, 1.0, host).unwrap();
}
fn list_wait(
    manager: &mut TacticsWindowManager,
    facts: &TacticsWindowFacts,
    host: &mut Host,
    runs: usize,
) {
    for _ in 0..runs {
        list_tick(manager, facts, host, 0);
    }
}

fn navigation_list(
    panel: TacticsPanel,
    count: u16,
    host: &mut Host,
) -> (TacticsWindowManager, TacticsWindowFacts) {
    let mut facts = facts();
    facts.items = (1..=count)
        .map(|number| TacticsItemRow {
            number,
            count: 1,
            ..Default::default()
        })
        .collect();
    for id in 9..9 + usize::from(count) {
        facts.unlocked_tactics[id] = true;
        facts.tactics[id] = Some(TacticsMetadata {
            cost: 0,
            value_11: 0,
            value_12: 0,
            value_13: 0,
            lifetime_seconds: 1,
            flags: 0,
        });
    }
    let mut manager = TacticsWindowManager::default();
    manager.admit_descriptors(descriptors()).unwrap();
    manager.frame_in(&facts, 1.0, host).unwrap();
    // Keep the real entry animation running; open_items' synthetic fixture
    // shortcut cancels it before original PAFs reach their final positions.
    manager.request(0x3ea);
    manager.run(&facts, 0, 0, 1.0, host).unwrap();
    manager.run(&facts, 0, 0, 1.0, host).unwrap();
    if panel == TacticsPanel::Tactics {
        manager.change_sub(TacticsSubMode::TacticsList);
    }
    list_wait(&mut manager, &facts, host, 20);
    (manager, facts)
}

#[test]
fn battle_list_navigation_held_repeat_waits_for_the_six_frame_cursor() {
    let mut host = Host::default();
    let (mut manager, facts) = navigation_list(TacticsPanel::Items, 8, &mut host);
    let mut pad = crate::world::pad::PadState::default();
    let mut moves = Vec::new();
    for tick in 0..46 {
        let pressed = if tick == 0 { pad::DOWN } else { 0 };
        let repeated = pad.window_repeat_edges(pad::DOWN, pressed);
        let before = manager.menu.as_ref().unwrap().absolute();
        manager.run_primitives(1.0);
        manager
            .run(&facts, pressed, repeated, 1.0, &mut host)
            .unwrap();
        if manager.menu.as_ref().unwrap().absolute() != before {
            moves.push(tick);
        }
    }
    // Native repeat pulses are 0,13,17,21,...; pulses during cursor movement
    // are discarded, not buffered or allowed to interrupt its controller.
    assert_eq!(moves, [0, 13, 21, 29, 37, 45]);
}

#[test]
fn battle_list_navigation_ignores_taps_and_decisions_until_cursor_arrives() {
    for sync in [0.5, 1.0, 2.0] {
        let mut host = Host::default();
        let (mut manager, facts) = navigation_list(TacticsPanel::Items, 8, &mut host);
        manager
            .run(&facts, pad::DOWN, pad::DOWN, sync, &mut host)
            .unwrap();
        let mut restored = manager.clone();
        for tick in 0..(6.0 / sync) as usize {
            let pressed = if tick % 2 == 0 { pad::DOWN } else { pad::CROSS };
            for owner in [&mut manager, &mut restored] {
                owner
                    .run(&facts, pressed, pressed, sync, &mut host)
                    .unwrap();
                let menu = owner.menu.as_ref().unwrap();
                assert_eq!(menu.absolute(), 1);
                assert!(menu.working);
                assert_eq!(owner.selected, -1);
            }
            assert_eq!(manager, restored);
        }
        assert!(!manager.cursor.moving());
        manager
            .run(&facts, pad::DOWN, pad::DOWN, sync, &mut host)
            .unwrap();
        assert_eq!(manager.menu.as_ref().unwrap().absolute(), 2);
    }
}

#[test]
fn item_scroll_retains_old_rows_and_spare_row_freezes_cursor_and_replays_checkpoint() {
    let mut facts = facts();
    facts.items = (1..=12)
        .map(|number| TacticsItemRow {
            number,
            count: number as u8,
            ..Default::default()
        })
        .collect();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    list_wait(&mut manager, &facts, &mut host, 20);
    for _ in 0..7 {
        list_tick(&mut manager, &facts, &mut host, pad::DOWN);
        list_wait(&mut manager, &facts, &mut host, 7);
    }
    let cursor = manager.cursor.draw_position();
    list_tick(&mut manager, &facts, &mut host, pad::DOWN);
    let menu = manager.menu.as_ref().unwrap();
    assert_eq!((menu.first, menu.display_first, menu.point), (1, 0, 7));
    assert_eq!(menu.incoming, Some(8));
    assert!(menu.scrolling);
    assert_eq!(manager.cursor.draw_position(), cursor);
    assert!(menu.cursor_line.as_ref().unwrap().primitives()[0].hidden(0));
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Items)
        .unwrap();
    assert_eq!(frame.first_row, 0);
    assert_eq!(frame.incoming_row, Some(8));
    assert_eq!(frame.rows[0], TacticsRow::Item(facts.items[0]));
    assert_eq!(
        frame.rows[frame.incoming_row.unwrap()],
        TacticsRow::Item(facts.items[8])
    );
    let mut changed = frame.clone();
    changed.incoming_row = Some(9);
    let (mut original_digest, mut changed_digest) = (Vec::new(), Vec::new());
    frame.fold_digest(&mut |word| original_digest.push(word));
    changed.fold_digest(&mut |word| changed_digest.push(word));
    assert_ne!(original_digest, changed_digest);
    let mut restored = manager.clone();
    for _ in 0..3 {
        list_tick(&mut manager, &facts, &mut host, 0);
        list_tick(&mut restored, &facts, &mut host, 0);
        assert_eq!(manager, restored);
        assert_eq!(manager.cursor.draw_position(), cursor);
    }
    list_wait(&mut manager, &facts, &mut host, 30);
    let menu = manager.menu.as_ref().unwrap();
    assert_eq!(
        (
            menu.first,
            menu.display_first,
            menu.incoming,
            menu.scrolling
        ),
        (1, 1, None, false)
    );
    assert!(!menu.cursor_line.as_ref().unwrap().primitives()[0].hidden(0));
    assert!(menu.arrows.iter().all(Option::is_some));
    assert!(host.requested.contains(&0x2a));
    assert!(
        !host.requested.contains(&0),
        "battle lists do not create the Results ScrollMan"
    );
}

#[test]
fn leader_and_unlock_facts_gate_team_row_and_tactics_ranges() {
    let mut facts = facts();
    facts.order_list = true;
    facts.party[0] = Some(TacticsCharacterRow {
        character: 1,
        enabled: true,
        ..Default::default()
    });
    facts.party[1] = Some(TacticsCharacterRow {
        character: 2,
        enabled: true,
        ..Default::default()
    });
    facts.unlocked_tactics[9] = true;
    facts.unlocked_tactics[30] = true;
    facts.unlocked_tactics[31] = true;
    for id in [9, 30] {
        facts.tactics[id] = Some(TacticsMetadata {
            cost: id as u8,
            value_11: 0,
            value_12: 0,
            value_13: 0,
            lifetime_seconds: 1,
            flags: 0,
        });
    }
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    assert_eq!(manager.mode, TacticsMode::Tactics);
    assert_eq!(manager.menu.as_ref().unwrap().rows.len(), 2);
    manager.recipient = None;
    manager.change_sub(TacticsSubMode::TacticsList);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(
        manager.menu.as_ref().unwrap().rows,
        vec![TacticsRow::Tactic(9), TacticsRow::Tactic(30)]
    );
}
#[test]
fn checkpoint_and_published_frames_include_authored_text_and_display_facts() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    manager.admit_text(BTreeMap::from([(5, Arc::from([1u8, 2, 3]))]));
    open_items(&mut manager, &facts, &mut host);
    let copy = manager.clone();
    let mut a = Vec::new();
    let mut b = Vec::new();
    manager.fold_digest(&mut |word| a.push(word));
    copy.fold_digest(&mut |word| b.push(word));
    assert_eq!(a, b);
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Items)
        .unwrap();
    let mut original = Vec::new();
    frame.fold_digest(&mut |word| original.push(word));
    let mut changed = frame.clone();
    changed.restricted_item = 99;
    let mut altered = Vec::new();
    changed.fold_digest(&mut |word| altered.push(word));
    assert_ne!(original, altered);
    assert!(frame.retained_bytes() >= 3);
}
#[test]
fn quit_closes_child_and_releases_the_owned_pause_once() {
    let mut facts = facts();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    facts.quit = true;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(
        host.commands
            .iter()
            .filter(|command| **command == TacticsWindowCommand::Pause(false))
            .count(),
        1
    );
    assert!(!manager.paused);
    assert!(manager.menu.is_none());
    assert!(manager.info.is_none());
}
#[test]
fn frame_in_request_opens_the_result_and_skips_a_window_already_framed_in() {
    let mut fresh = TacticsWindowManager {
        stopped: true,
        ..Default::default()
    };
    fresh.request_frame_in();
    assert_eq!(fresh.result, 0);
    assert!(fresh.framing && fresh.pending_frame());

    let (mut manager, _) = start(&facts());
    assert_eq!(manager.frame, WindowFrame::In);
    manager.result = -1;
    manager.request_frame_in();
    assert_eq!(manager.result, 0);
    assert_eq!(manager.frame, WindowFrame::In);
}
#[test]
fn frame_out_of_a_window_framed_out_or_restarted_does_nothing() {
    let mut loading = TacticsWindowManager::default();
    assert!(!loading.frame_out());
    assert_eq!(loading.frame, WindowFrame::PendingOut);
    loading.stage = WindowStage::Loaded;
    assert!(loading.frame_out());
    assert_eq!(loading.frame, WindowFrame::Out);

    let (mut manager, _) = start(&facts());
    assert!(manager.frame_out());
    assert_eq!(manager.result, -1);
    manager.result = 0;
    assert!(!manager.frame_out());
    assert_eq!(manager.result, 0);

    let (mut restarted, _) = start(&facts());
    restarted.restart();
    assert!(!restarted.frame_out());
    assert!(restarted.framing);
    assert_eq!(restarted.result, 0);
}
#[test]
fn frame_in_leaves_a_hidden_window_hidden() {
    let mut manager = TacticsWindowManager {
        shown: false,
        ..Default::default()
    };
    manager.admit_descriptors(descriptors()).unwrap();
    manager
        .frame_in(&facts(), 1.0, &mut Host::default())
        .unwrap();
    assert!(!manager.shown);
    assert!(manager.party.is_some());
}
