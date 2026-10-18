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

#[test]
fn tactics_window_setup_publishes_native_wide_flag_before_layout_sampling() {
    let source = Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives: vec![Primitive {
                position: Some([0; 2]),
                size: Some([32; 2]),
                ..Default::default()
            }],
            scratch_records: 0,
        }
        .snapshot(),
    );
    let mut host = Host {
        wide: true,
        ..Default::default()
    };
    host.sources.insert(2, source);
    let menu = MenuWindow::new(TacticsPanel::Cursor, vec![], 0, 1.0, &mut host).unwrap();
    let posed = menu.window.pose().evaluate(0.0, [0; 2]).primitives;
    assert_eq!(posed[0].attribute(0) & 0x0800_0000, 0x0800_0000);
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
    let mut manager = TacticsWindowManager::default();
    manager.admit_descriptors(descriptors()).unwrap();
    let mut host = Host::default();
    manager.frame_in(facts, 1.0, &mut host).unwrap();
    (manager, host)
}

fn party_layout() -> Arc<Paf> {
    let mut source = lycoris_formats::paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        primitives: (0..27)
            .map(|index| Primitive {
                position: Some([index as i16 * 10, -8]),
                depth: Some(0x140),
                colours: Some([0x8000_0100 + index as u32; 4]),
                size: Some([96, 8]),
                ..Default::default()
            })
            .collect(),
        scratch_records: 0,
    }
    .snapshot();
    source.duration = 120;
    Arc::new(source)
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
fn party_fixture(ailment: u8) -> (TacticsWindowManager, TacticsWindowFacts, Host) {
    let mut facts = facts();
    facts.party[1] = Some(TacticsCharacterRow {
        character: 2,
        actor: Some(ActorId {
            index: 1,
            generation: 1,
        }),
        hp: 80,
        previous_hp: 80,
        hp_max: 100,
        ailment,
        enabled: true,
        ..Default::default()
    });
    let mut host = Host::default();
    host.sources.insert(0x44, party_layout());
    host.sources.insert(0xfa, party_layout());
    let mut manager = TacticsWindowManager::default();
    manager.admit_descriptors(descriptors()).unwrap();
    let mut native = vec![0; 0x10a8];
    let offset = 0x3f3140 - 0x3f2cc0;
    native[offset..offset + 4].copy_from_slice(&3u32.to_le_bytes());
    native[offset + 4..offset + 6].copy_from_slice(&112u16.to_le_bytes());
    native[offset + 6..offset + 8].copy_from_slice(&176u16.to_le_bytes());
    native[offset + 8..offset + 12].copy_from_slice(&0x0020_4080u32.to_le_bytes());
    native[offset + 12..offset + 16].copy_from_slice(&u32::MAX.to_le_bytes());
    manager.admit_native(Arc::from(native)).unwrap();
    manager.frame_in(&facts, 1.0, &mut host).unwrap();
    (manager, facts, host)
}

#[test]
fn party_init_shows_only_the_actual_companion_slots() {
    let (manager, _, _) = party_fixture(0);
    let primitives = manager.party.as_ref().unwrap().window.primitives();
    for first in [0, 3, 6, 18] {
        assert!(!primitives[first].hidden(0));
        assert!(primitives[first + 1].hidden(0));
        assert!(primitives[first + 2].hidden(0));
    }
    let mut host = Host::default();
    host.sources.insert(0x44, party_layout());
    let mut manager = TacticsWindowManager::default();
    manager.admit_descriptors(descriptors()).unwrap();
    manager.frame_in(&facts(), 1.0, &mut host).unwrap();
    assert!(
        manager
            .party
            .as_ref()
            .unwrap()
            .window
            .primitives()
            .iter()
            .all(|primitive| primitive.hidden(0))
    );
}

#[test]
fn menu_teardown_releases_pause_now_and_keeps_native_exit_and_old_description_until_finished() {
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
fn list_glyph_helpers_show_populated_names_without_exposing_hidden_static_templates() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    let raw = manager.menu.as_ref().unwrap().window.primitives();
    assert!(raw[1].hidden(0));
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Items)
        .unwrap();
    let effective = frame.pose.evaluate(0.0, [0; 2]);
    assert!(!effective.primitives[1].hidden(0));
    assert!(!effective.primitives[19].hidden(0));
    assert!(effective.primitives[2].hidden(0));
    assert!(
        static_pose(TacticsPanel::Items, frame.pose.as_ref().clone())
            .evaluate(0.0, [0; 2])
            .primitives[1]
            .hidden(0)
    );
}

#[test]
fn party_hp_changes_during_entry_are_retained_without_later_replay_and_pinch_restores_colours() {
    let (mut manager, mut facts, mut host) = party_fixture(0);
    let row = facts.party[1].as_mut().unwrap();
    row.hp = 20;
    row.previous_hp = 80;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(!host.requested.contains(&0x4a));
    manager.party.as_mut().unwrap().window.stop(0x46);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(
        !host.requested.contains(&0x4a),
        "entry does not defer a damage replay"
    );
    assert_eq!(host.requested.iter().filter(|&&id| id == 0xf4).count(), 1);
    let TacticsRow::Character(row) = manager.party.as_ref().unwrap().rows[0] else {
        panic!()
    };
    assert_eq!((row.hp, row.previous_hp), (20, 80));
    for index in [0, 3, 6, 18] {
        manager
            .party
            .as_mut()
            .unwrap()
            .window
            .primitive_mut(index)
            .unwrap()
            .colours = Some([7; 4]);
    }
    let row = facts.party[1].as_mut().unwrap();
    row.hp = 30; // exactly 0.3 is not pinch.
    row.previous_hp = 20;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(host.requested.contains(&0x4a));
    assert!(!manager.party.as_ref().unwrap().window.contains(0xf4));
    for index in [0, 3, 6, 18] {
        assert_eq!(
            manager.party.as_ref().unwrap().window.primitives()[index].colours,
            Some([0x8000_0100 + index as u32; 4])
        );
    }
}

#[test]
fn ailment_waits_for_party_entry_and_uses_native_uv_colour_anchor_and_removal() {
    let (mut manager, mut facts, mut host) = party_fixture(3);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.party_icons[0].is_none());
    manager.party.as_mut().unwrap().window.stop(0x46);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let icon = &manager.party_icons[0].as_ref().unwrap().window;
    assert_eq!(icon.primitives()[0].position, Some([240, -16]));
    assert_eq!(icon.primitives()[1].position, Some([250, -16]));
    assert_eq!(icon.primitives()[0].depth, Some(0x140));
    assert_eq!(icon.primitives()[1].depth, Some(0x13f));
    assert_eq!(icon.primitives()[1].source_uv, Some([112, 176]));
    assert_eq!(icon.primitives()[1].colours, Some([0x8020_4080; 4]));
    assert_eq!(icon.primitives()[1].attribute(0) & 0x8000_0000, 0);
    assert!(host.requested.ends_with(&[0xfa, 0xfc]));
    let before = manager.retained_bytes();
    assert!(
        manager
            .menu_frames()
            .iter()
            .any(|frame| frame.panel == TacticsPanel::Ailment)
    );
    facts.party[1].as_mut().unwrap().ailment = 10;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.party_icons[0].is_none());
    assert!(manager.retained_bytes() < before);
    assert!(
        !manager
            .menu_frames()
            .iter()
            .any(|frame| frame.panel == TacticsPanel::Ailment)
    );
}

#[test]
fn party_selection_tracks_recipient_identity_and_stop_restores_transparent_rgb() {
    let (mut manager, facts, mut host) = party_fixture(0);
    manager.party.as_mut().unwrap().window.stop(0x46);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.recipient = facts.party[1];
    manager.play_party_selection(1.0, &mut host).unwrap();
    manager.play_party_selection(1.0, &mut host).unwrap();
    assert_eq!(host.requested.iter().filter(|&&id| id == 0xd0).count(), 1);
    assert!(manager.party.as_ref().unwrap().window.contains(0xd0));
    manager.stop_party_selection();
    let mark = &manager.party.as_ref().unwrap().window.primitives()[12];
    assert_eq!(mark.colours, Some([0x0000_010c; 4]));
    assert_ne!(mark.attribute(0) & 0x8000_0000, 0);
    assert!(!manager.party.as_ref().unwrap().window.contains(0xd0));
}

#[test]
fn resetting_source_offset_preserves_layout_positions_but_changes_later_absolute_records() {
    let mut window = BattlePafWindow::from_sequence_at(0xfa, party_layout(), 1.0, [200, 100]);
    assert_eq!(window.primitives()[0].position, Some([200, 92]));
    window.set_source_offset([0; 2]);
    assert_eq!(window.primitives()[0].position, Some([200, 92]));
    let mut next = lycoris_formats::paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        scratch_records: 0,
        primitives: vec![Primitive {
            position: Some([5, 7]),
            ..Default::default()
        }],
    }
    .snapshot();
    next.duration = 120;
    assert!(window.play(0xfc, Arc::new(next), 1.0));
    assert_eq!(window.primitives()[0].position, Some([5, 7]));
    assert_eq!(window.primitives()[1].position, Some([210, 92]));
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

#[test]
fn party_gauges_keep_first_nonzero_source_width_and_hidden_manager_publishes_no_dynamic_rows() {
    let (mut manager, facts, mut host) = party_fixture(0);
    assert_eq!(
        manager.party_gauge_widths,
        [Some(96), None, None, Some(96), None, None]
    );
    manager
        .party
        .as_mut()
        .unwrap()
        .window
        .primitive_mut(6)
        .unwrap()
        .size = Some([3, 8]);
    manager
        .party
        .as_mut()
        .unwrap()
        .window
        .primitive_mut(15)
        .unwrap()
        .size = Some([2, 8]);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert_eq!(
        manager.party_gauge_widths,
        [Some(96), None, None, Some(96), None, None]
    );
    manager.shown = false;
    assert!(manager.menu_frames().is_empty());
    assert!(
        manager
            .primitive_frames()
            .iter()
            .all(|frame| !frame.visible)
    );
}

#[test]
fn party_zero_hp_caches_source_width_and_gauge_update_runs_during_entry() {
    let (mut manager, mut facts, mut host) = party_fixture(0);
    let row = facts.party[1].as_mut().unwrap();
    row.hp = 0;
    row.previous_hp = 80;
    manager.frame_out();
    manager.frame_in(&facts, 1.0, &mut host).unwrap();
    assert!(manager.party_entry_pending);
    assert_eq!(manager.party_gauge_widths[0], Some(96));
    assert_eq!(manager.party_gauge_widths[3], Some(96));
    let pool = manager.party.as_ref().unwrap().window.primitives();
    assert!(pool[6].hidden(0));
    assert!(pool[15].hidden(0), "Init hides the old gauge after Update");
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let pool = manager.party.as_ref().unwrap().window.primitives();
    assert!(pool[6].hidden(0));
    assert!(!pool[15].hidden(0), "the next entry Update shows old HP");
    facts.party[1].as_mut().unwrap().hp = 30;
    facts.party[1].as_mut().unwrap().previous_hp = 0;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let pool = manager.party.as_ref().unwrap().window.primitives();
    assert!(!pool[6].hidden(0));
    assert!(pool[15].hidden(0));
    assert!(
        !host.requested.contains(&0x4a),
        "entry still suppresses HP animation replay"
    );
    assert_eq!(manager.party_gauge_widths[0], Some(96));
}

#[test]
fn every_window_uses_its_chosen_layout_alias_and_ailment_resets_only_future_record_offset() {
    let mut host = Host::default();
    host.sources.insert(2, party_layout());
    host.offsets.insert(2, -32);
    let cursor = MenuWindow::new(TacticsPanel::Cursor, Vec::new(), 0, 1.0, &mut host).unwrap();
    assert_eq!(cursor.window.primitives()[0].position, Some([-32, -8]));
    let (mut manager, facts, mut host) = party_fixture(3);
    host.offsets.insert(0xfa, 5);
    manager.party.as_mut().unwrap().window.stop(0x46);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let icon = manager.party_icons[0].as_mut().unwrap();
    assert_eq!(icon.window.primitives()[0].position, Some([245, -16]));
    let mut animation = lycoris_formats::paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        scratch_records: 0,
        primitives: vec![Primitive {
            position: Some([7, 9]),
            ..Default::default()
        }],
    }
    .snapshot();
    animation.duration = 120;
    icon.window.play(0xfc, Arc::new(animation), 1.0);
    assert_eq!(icon.window.primitives()[0].position, Some([12, 9]));
    assert_eq!(icon.window.primitives()[1].position, Some([255, -16]));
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

#[test]
fn analyze_clear_releases_pause_then_replays_frozen_exit_until_its_source_finishes() {
    let mut host = Host::default();
    let mut manager = AnalysisWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())
        .unwrap();
    let facts = analysis_facts();
    manager.frame_in(Some(facts), 1.0, &mut host).unwrap();
    manager.clear(&mut host).unwrap();
    assert!(!manager.paused);
    assert_eq!(manager.result, -1);
    assert!(manager.data.is_none() && manager.hint.is_none());
    assert!(manager.closing[0].window.window.contains(0xda));
    let frame = &manager.menu_frames()[0];
    assert_eq!(frame.panel, TacticsPanel::Analysis);
    assert_eq!(frame.analysis, Some(facts));
    let mut restored = manager.clone();
    let mut restored_host = Host::default();
    for _ in 0..30 {
        manager.run_primitives(1.0);
        restored.run_primitives(1.0);
        manager.run(None, 0, 1.0, &mut host).unwrap();
        restored.run(None, 0, 1.0, &mut restored_host).unwrap();
        assert_eq!(manager, restored);
    }
    assert!(manager.closing.is_empty());
    assert!(manager.menu_frames().is_empty());
    assert_eq!(
        host.commands
            .iter()
            .filter(|command| **command == TacticsWindowCommand::Pause(false))
            .count(),
        1
    );
}

#[test]
fn analyze_glyph_publication_shows_populated_helpers_and_selects_hidden_hp_text() {
    let mut host = Host::default();
    let mut manager = AnalysisWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())
        .unwrap();
    manager
        .frame_in(Some(analysis_facts()), 1.0, &mut host)
        .unwrap();
    let raw = manager.data.as_ref().unwrap().window.primitives();
    assert!(raw[1].hidden(0));
    let frames = manager.menu_frames();
    let frame = frames
        .iter()
        .find(|frame| frame.panel == TacticsPanel::Analysis)
        .unwrap();
    let effective = frame.pose.evaluate(0.0, [0; 2]);
    for object in [2, 4, 5, 7, 8, 9, 10, 11, 12] {
        assert!(!effective.primitives[object - 1].hidden(0));
    }
    assert!(effective.primitives[5].hidden(0));
    let mut facts = analysis_facts();
    facts.hidden_hp = false;
    manager.run(Some(facts), 0, 1.0, &mut host).unwrap();
    let frames = manager.menu_frames();
    let effective = frames[0].pose.evaluate(0.0, [0; 2]);
    assert!(!effective.primitives[5].hidden(0));
    assert!(effective.primitives[11].hidden(0));
    assert!(
        static_pose(TacticsPanel::Analysis, frames[0].pose.as_ref().clone())
            .evaluate(0.0, [0; 2])
            .primitives[1]
            .hidden(0)
    );
}

#[test]
fn analyze_keeps_frozen_variant_and_prior_display_when_live_target_disappears() {
    let mut host = Host::default();
    let mut manager = AnalysisWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())
        .unwrap();
    manager
        .frame_in(Some(analysis_facts()), 1.0, &mut host)
        .unwrap();
    let mut next = analysis_facts();
    next.row.name_variant = 12;
    next.row.hp = 10;
    manager.run(Some(next), 0, 1.0, &mut host).unwrap();
    manager.run(None, 0, 1.0, &mut host).unwrap();
    let facts = manager.menu_frames()[0].analysis.unwrap();
    assert_eq!((facts.row.name_variant, facts.row.hp), (4, 10));
    let mut clone = manager.clone();
    clone.facts.as_mut().unwrap().special_effects ^= 1;
    let mut before = Vec::new();
    let mut after = Vec::new();
    manager.fold_digest(&mut |word| before.push(word));
    clone.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
}

#[test]
fn analyze_refuses_absent_or_dead_identity_and_party_display_excludes_hero_in_reverse_order() {
    let mut host = Host::default();
    let mut manager = AnalysisWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())
        .unwrap();
    manager.frame_in(None, 1.0, &mut host).unwrap();
    assert!(manager.menu_frames().is_empty());
    let mut dead = analysis_facts();
    dead.row.hp = 0;
    manager.frame_in(Some(dead), 1.0, &mut host).unwrap();
    assert!(manager.menu_frames().is_empty());
    let mut facts = facts();
    for index in 0..4 {
        facts.party[index] = Some(TacticsCharacterRow {
            character: index as u16 + 1,
            ..Default::default()
        });
    }
    let (manager, _) = start(&facts);
    assert_eq!(
        manager.party_rows().len(),
        4,
        "loading identities retain the hero for selectors"
    );
    let party = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Party)
        .unwrap();
    assert_eq!(
        party
            .rows
            .iter()
            .filter_map(|row| match row {
                TacticsRow::Character(row) => Some(row.character),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [4, 3, 2]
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
fn item_description_moves_into_view_and_keeps_the_selected_item() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    let mut layout = lycoris_formats::paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        primitives: vec![
            Primitive::default(),
            Primitive {
                position: Some([-600, 105]),
                colours: Some([0x8007_0c14; 4]),
                ..Default::default()
            },
        ],
        scratch_records: 0,
    };
    host.sources.insert(0xbe, Arc::new(layout.snapshot()));
    // Retail BE starts at x=-600; C0's nine relative moves end at -298.
    layout.primitives[1].position = Some([-298, 105]);
    let mut entry = layout.snapshot();
    entry.blocks[0].timestamp = 8;
    entry.duration = 9;
    host.sources.insert(0xc0, Arc::new(entry));
    open_items(&mut manager, &facts, &mut host);
    let info = |manager: &TacticsWindowManager| {
        manager
            .menu_frames()
            .into_iter()
            .find(|frame| frame.panel == TacticsPanel::ItemInfo)
            .unwrap()
    };
    assert_eq!(
        info(&manager).pose.evaluate(0.0, [0; 2]).primitives[1].position,
        Some([-600, 105])
    );
    list_wait(&mut manager, &facts, &mut host, 12);
    let frame = info(&manager);
    assert_eq!(frame.selected_item.unwrap().number, 30);
    let text = frame.pose.evaluate(0.0, [0; 2]).primitives[1];
    assert!(!text.hidden(0));
    assert_eq!(text.position, Some([-298, 105]));
    assert_eq!(text.colours, Some([0x8007_0c14; 4]));
}

#[test]
fn source_direction_table_rejects_truncation_duplicates_and_non_directions() {
    let mut manager = TacticsWindowManager::default();
    assert!(
        manager
            .admit_descriptors(Arc::from(vec![0; 0x117]))
            .is_err()
    );
    let mut bytes = descriptors().to_vec();
    bytes[0x10c..0x110].copy_from_slice(&u32::from(pad::LEFT).to_le_bytes());
    assert!(manager.admit_descriptors(Arc::from(bytes)).is_err());
    let mut bytes = descriptors().to_vec();
    bytes[0x108..0x10c].copy_from_slice(&u32::from(pad::L1).to_le_bytes());
    assert!(manager.admit_descriptors(Arc::from(bytes)).is_err());
}
#[test]
fn retail_messages_choose_item_pause_and_formation_request_wins_same_run() {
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
fn active_shortcut_requests_native_formation_zero_without_pausing() {
    let mut facts = facts();
    facts.learned_formations[2] = true;
    facts.active_formation = 2;
    facts.shortcuts[0] = 2;
    facts.can_formations[0] = true;
    let (mut manager, mut host) = start(&facts);
    manager.request(0x3eb);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager
        .run(&facts, pad::LEFT, pad::LEFT, 1.0, &mut host)
        .unwrap();
    assert!(host.commands.contains(&TacticsWindowCommand::Formation {
        leader: facts.hero.unwrap(),
        number: 0
    }));
    assert_eq!(manager.mode, TacticsMode::Normal);
    assert!(!manager.paused);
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
#[test]
fn long_scroll_held_end_stays_and_fresh_edge_wraps() {
    let mut facts = facts();
    facts.items = (1..=10)
        .map(|number| TacticsItemRow {
            number,
            count: 1,
            ..Default::default()
        })
        .collect();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    {
        let menu = manager.menu.as_mut().unwrap();
        menu.first = 2;
        menu.point = 7;
    }
    // Let the cursor reach the row installed by this fixture.
    list_wait(&mut manager, &facts, &mut host, 7);
    manager.run(&facts, 0, pad::DOWN, 1.0, &mut host).unwrap();
    assert_eq!(manager.menu.as_ref().unwrap().absolute(), 9);
    manager
        .run(&facts, pad::DOWN, pad::DOWN, 1.0, &mut host)
        .unwrap();
    assert_eq!(manager.menu.as_ref().unwrap().absolute(), 0);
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

fn check_battle_list_paging(panel: TacticsPanel, host: &mut Host) {
    let (mut manager, facts) = navigation_list(panel, 19, host);
    for _ in 0..2 {
        list_tick(&mut manager, &facts, host, pad::DOWN);
        list_wait(&mut manager, &facts, host, 7);
    }
    let anchors: Vec<_> = manager.menu.as_ref().unwrap().window.primitives()[..18]
        .iter()
        .map(|primitive| primitive.position.unwrap()[0])
        .collect();
    for (pressed, repeated, first, point) in [
        (pad::R2, pad::R2, 8, 2),
        (0, pad::R2, 11, 2),
        (0, pad::R2, 11, 7),
        (0, pad::R2, 11, 7), // Holding at the endpoint must not wrap.
        (pad::R2, pad::R2, 0, 0),
        (0, pad::L2, 0, 0),
        (pad::L2, pad::L2, 11, 7),
        (0, pad::L2, 3, 7),
        (0, pad::L2, 0, 7),
        (0, pad::L2, 0, 0),
        (0, pad::L2, 0, 0),
    ] {
        let previous_point = manager.menu.as_ref().unwrap().point;
        manager.run(&facts, pressed, repeated, 1.0, host).unwrap();
        let menu = manager.menu.as_ref().unwrap();
        assert_eq!(
            (menu.first, menu.display_first, menu.point),
            (first, first, point)
        );
        assert_eq!(menu.incoming, None, "page jumps must not draw a spare row");
        assert_eq!(manager.cursor.moving(), previous_point != point);
        let frame = manager
            .menu_frames()
            .into_iter()
            .find(|frame| frame.panel == panel)
            .unwrap();
        assert_eq!(frame.first_row, first);
        let mut restored = manager.clone();
        for _ in 0..30 {
            for owner in [&mut manager, &mut restored] {
                list_tick(owner, &facts, host, 0);
                let xs: Vec<_> = owner.menu.as_ref().unwrap().window.primitives()[..18]
                    .iter()
                    .map(|primitive| primitive.position.unwrap()[0])
                    .collect();
                assert_eq!(
                    xs, anchors,
                    "paging must preserve the window's screen attachment"
                );
            }
            assert_eq!(manager, restored);
        }
        assert!(!manager.cursor.moving());
        assert!(!manager.menu.as_ref().unwrap().scrolling);
    }
}

#[test]
fn battle_list_navigation_pages_preserve_row_and_require_a_fresh_press_to_wrap() {
    for panel in [TacticsPanel::Items, TacticsPanel::Tactics] {
        check_battle_list_paging(panel, &mut Host::default());
    }
}

#[test]
fn battle_list_navigation_short_pages_jump_between_endpoints_on_fresh_shoulders() {
    for count in [3, 8] {
        let mut host = Host::default();
        let (mut manager, facts) = navigation_list(TacticsPanel::Items, count, &mut host);
        for (pressed, repeated, point) in [
            (pad::R2, 0, count - 1),
            (0, pad::L2, count - 1),
            (pad::L2, 0, 0),
            (pad::L2, 0, count - 1),
            (pad::R2, 0, 0),
        ] {
            manager
                .run(&facts, pressed, repeated, 1.0, &mut host)
                .unwrap();
            let menu = manager.menu.as_ref().unwrap();
            assert_eq!((menu.first, menu.point), (0, usize::from(point)));
            assert!(!menu.scrolling);
            list_wait(&mut manager, &facts, &mut host, 7);
        }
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

fn check_list_scroll_screen_attachment(panel: TacticsPanel, host: &mut Host) -> io::Result<()> {
    let rows = (1..=12)
        .map(|number| {
            if panel == TacticsPanel::Items {
                TacticsRow::Item(TacticsItemRow {
                    number,
                    count: 1,
                    ..Default::default()
                })
            } else {
                TacticsRow::Tactic(number as u8)
            }
        })
        .collect();
    let mut menu = MenuWindow::new(panel, rows, 0, 1.0, host)?;
    for _ in 0..24 {
        menu.run_primitives(1.0);
    }
    assert!(!menu.busy());
    // Border, eight visible names, and their cursor anchors must remain
    // horizontally aligned throughout scrolling and the final row reset.
    let objects: Vec<_> = (0..9).chain(10..18).collect();
    let baseline: Vec<_> = objects
        .iter()
        .map(|&object| menu.window.primitives()[object].position.unwrap()[0])
        .collect();
    for down in [true, true, false, false, true, false] {
        menu.point = if down { 7 } else { 0 };
        let first = menu.first;
        assert!(menu.move_direction(down, true, 1.0, host)?);
        assert!(menu.scrolling);
        for tick in 0..24 {
            menu.run_primitives(1.0);
            menu.finish_scroll(1.0, host)?;
            for (&object, &x) in objects.iter().zip(&baseline) {
                assert_eq!(
                    menu.window.primitives()[object].position.unwrap()[0],
                    x,
                    "{panel:?} wide={} down={down} first={first} tick={tick} object={}",
                    host.wide,
                    object + 1,
                );
            }
        }
        assert!(!menu.scrolling && !menu.busy());
        assert_eq!(menu.first, if down { first + 1 } else { first - 1 });
        assert_eq!(menu.display_first, menu.first);
    }
    Ok(())
}

#[test]
fn list_scroll_keeps_screen_attachment_when_settle_replaces_the_entry_alias() -> io::Result<()> {
    for wide in [false, true] {
        for (panel, layout, settle) in [
            (TacticsPanel::Items, 0x24, 0x2a),
            (TacticsPanel::Tactics, 0x32, 0x38),
        ] {
            let mut host = Host {
                wide,
                ..Default::default()
            };
            // Original PAF4: layout/settle alias107, entry/up/down alias0.
            for member in [layout, settle] {
                host.sources.insert(member, list_layout());
                host.offsets.insert(member, if wide { 107 } else { 0 });
            }
            check_list_scroll_screen_attachment(panel, &mut host)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH; battle item/tactics scroll PAFs"]
fn original_list_scroll_keeps_screen_attachment_in_both_aspect_ratios() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| invalid("LYCORIS_GAME_PATH required"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_formats::paf::read_archive(source.as_ref(), 4, 32 * 1024 * 1024)?
        .ok_or_else(|| invalid("battle PAF4 missing"))?;
    for wide in [false, true] {
        let mut host = Host {
            wide,
            ..Default::default()
        };
        for handle in [
            4, 0x24, 0x26, 0x28, 0x2a, 0x2c, 0x2e, 0x32, 0x34, 0x36, 0x38, 0x3a, 0x3c,
        ] {
            let selected = if wide && archive.member(handle + 1, &Default::default())?.is_some() {
                handle + 1
            } else {
                handle
            };
            let paf = archive
                .member(selected, &Default::default())?
                .ok_or_else(|| invalid("native list PAF missing"))?;
            host.sources.insert(handle as u16, Arc::new(paf));
            host.offsets.insert(
                handle as u16,
                if wide {
                    archive.kods()?.raw(selected, true)? as i16
                } else {
                    0
                },
            );
        }
        for panel in [TacticsPanel::Items, TacticsPanel::Tactics] {
            check_list_scroll_screen_attachment(panel, &mut host)?;
            check_battle_list_paging(panel, &mut host);
        }
    }
    Ok(())
}

#[test]
fn tactics_arrows_use_native_anchors_and_cursor_line_uses_the_selected_marker_extent() {
    let mut facts = facts();
    for id in 9..21 {
        facts.unlocked_tactics[id] = true;
        facts.affordable_tactics[id] = true;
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
    manager.change_sub(TacticsSubMode::TacticsList);
    list_wait(&mut manager, &facts, &mut host, 20);
    let menu = manager.menu.as_ref().unwrap();
    assert!(menu.arrows[0].is_none());
    assert_eq!(
        menu.arrows[1].as_ref().unwrap().primitives()[0].position,
        menu.window.primitives()[22].position
    );
    let target = menu.window.primitives()[10];
    let line = menu.cursor_line.as_ref().unwrap().primitives()[0];
    assert_eq!(line.position, target.position);
    assert_eq!(line.depth, Some(939));
    assert_eq!(line.scale, Some([160.0 / 256.0, 16.0 / 12.0]));
    assert_eq!(menu.cursor_line.as_ref().unwrap().primitives().len(), 1);
    for _ in 0..8 {
        list_tick(&mut manager, &facts, &mut host, pad::DOWN);
        list_wait(&mut manager, &facts, &mut host, 7);
    }
    assert!(manager.menu.as_ref().unwrap().scrolling);
    list_wait(&mut manager, &facts, &mut host, 30);
    let menu = manager.menu.as_ref().unwrap();
    assert_eq!(
        menu.arrows[0].as_ref().unwrap().primitives()[0].position,
        menu.window.primitives()[21].position
    );
    assert!(host.requested.contains(&0x38));
    let frames = manager.primitive_frames();
    assert!(
        frames.len() >= 6,
        "line and both authored arrows are published with the list"
    );
    let bytes = manager.retained_bytes();
    manager.clear(&mut host).unwrap();
    assert!(
        manager
            .closing
            .iter()
            .any(|closing| closing.window.panel == TacticsPanel::Tactics)
    );
    list_wait(&mut manager, &facts, &mut host, 30);
    assert!(manager.retained_bytes() < bytes);
}
#[test]
fn body_does_not_advance_source_paf_and_global_stage_does() {
    let facts = facts();
    let (mut manager, mut host) = start(&facts);
    manager.request(0x3ea);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.menu.as_ref().unwrap().busy());
    for _ in 0..20 {
        manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    }
    assert!(manager.menu.as_ref().unwrap().busy());
    manager.run_primitives(20.0);
    manager.run_primitives(1.0);
    assert!(!manager.menu.as_ref().unwrap().busy());
}
#[test]
fn cursor_retains_authored_owner_cost_and_native_part_visibility() {
    let mut facts = facts();
    let (mut manager, mut host) = start(&facts);
    open_items(&mut manager, &facts, &mut host);
    assert_eq!(
        host.requested.iter().filter(|member| **member == 2).count(),
        1
    );
    let cursor = manager.cursor_window.as_ref().unwrap().window.primitives();
    assert!(cursor[..4].iter().all(|primitive| primitive.hidden(0)));
    assert!(!cursor[4].hidden(0));
    facts.unlocked_tactics[9] = true;
    facts.tactics[9] = Some(TacticsMetadata {
        cost: 37,
        value_11: 0,
        value_12: 0,
        value_13: 0,
        lifetime_seconds: 1,
        flags: 0,
    });
    manager.change_sub(TacticsSubMode::TacticsList);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let cursor = manager.cursor_window.as_ref().unwrap().window.primitives();
    assert!(cursor[..5].iter().all(|primitive| !primitive.hidden(0)));
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Cursor)
        .unwrap();
    assert_eq!(frame.cursor_cost, 37);
    let mut original = Vec::new();
    frame.fold_digest(&mut |word| original.push(word));
    let mut changed = frame;
    changed.cursor_cost = 38;
    let mut altered = Vec::new();
    changed.fold_digest(&mut |word| altered.push(word));
    assert_ne!(original, altered);
    manager.clear(&mut host).unwrap();
    let cursor = manager.cursor_window.as_ref().unwrap().window.primitives();
    assert!(cursor[..5].iter().all(|primitive| primitive.hidden(0)));
    assert_eq!(
        host.requested.iter().filter(|member| **member == 2).count(),
        1
    );
}

#[test]
fn formation_warning_icons_follow_source_ids_and_live_affordability() {
    let mut facts = facts();
    facts.learned_formations[1] = true;
    facts.shortcuts = [-1, 1, 2, 3];
    facts.active_formation = 2;
    facts.can_formations[0] = true;
    facts.can_formations[1] = true;
    let (mut manager, mut host) = start(&facts);
    manager.request(0x3eb);
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    let pose = manager.menu.as_ref().unwrap().window.primitives();
    assert!(pose[8].hidden(0)); // unconfigured shortcut
    assert!(pose[9].hidden(0)); // eligible formation
    assert!(pose[10].hidden(0)); // eligible cancellation of the active formation
    assert!(!pose[11].hidden(0)); // unavailable formation
    facts.can_formations[0] = false;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(!manager.menu.as_ref().unwrap().window.primitives()[10].hidden(0));
}
#[test]
fn leader_and_unlock_facts_gate_team_row_and_native_tactics_ranges() {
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
fn quit_including_camp_retires_combo_counter_and_announce_but_keeps_count_latch() {
    // USA winRun3E9630 IsQuit -> ClearMenuWindow3E9350 deletes 0x490/0x4A8.
    let mut facts = facts();
    let (mut manager, mut host) = start(&facts);
    facts.hit_count = 1;
    facts.hit_counter_eligible = true;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    facts.hit_count = 2;
    facts.hit_counter_eligible = false;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    manager.show_announce(1, 0, 300.0, 1.0, &mut host).unwrap();
    assert!(manager.hit_counter.is_some() && manager.announce.is_some());
    facts.quit = true;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(manager.hit_counter.is_none() && manager.announce.is_none());
    assert!(manager.closing.iter().any(|closing| {
        closing.window.panel == TacticsPanel::HitCounter
            && closing.window.window.contains(0xec)
            && closing.frame.hit_count == 2
    }));
    assert_eq!(manager.hit_count, 2, "UpdatePartyChrState's 0x394 survives");
    facts.quit = false;
    manager.run(&facts, 0, 0, 1.0, &mut host).unwrap();
    assert!(
        manager.hit_counter.is_none(),
        "an unchanged count after Camp needs a new latched hit"
    );
}

#[test]
fn item_target_name_captures_object13_colour_and_retains_native_priority() {
    let mut facts = facts();
    facts.party[0] = Some(TacticsCharacterRow {
        character: 1,
        enabled: true,
        ..Default::default()
    });
    facts.hero_target = Some(TacticsCharacterRow {
        character: 500,
        enabled: false,
        ..Default::default()
    });
    let (mut manager, mut host) = start(&facts);
    let mut source = list_layout().evaluate(0.0, [0; 2]);
    // Source layout3E object13 is the target colour carrier, not the selected row.
    source.primitives[12].colours = Some([0x8028_416e; 4]);
    host.sources.insert(0x3e, Arc::new(source.snapshot()));
    manager.selected = i32::from(facts.items[0].number);
    manager
        .build_sub(TacticsSubMode::ItemMarker, &facts, 1.0, &mut host)
        .unwrap();
    let frame = manager
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Characters)
        .unwrap();
    assert_eq!(frame.character_target, Some((1, 0x8028_416e)));
    assert_eq!(frame.character_row_colour(0), None);
    assert_eq!(
        frame.character_row_colour(1),
        Some(0x8028_416e),
        "target overrides disabled grey"
    );
    assert_eq!(frame.selected_row, 0);
    let mut moved = frame.clone();
    moved.selected_row = 1;
    assert_eq!(moved.character_row_colour(0), None);
    assert_eq!(moved.character_row_colour(1), Some(0x8028_416e));
    // Cached native +1D8 survives primitive writes and checkpoint cloning.
    manager
        .menu
        .as_mut()
        .unwrap()
        .window
        .primitive_mut(12)
        .unwrap()
        .colours = Some([0x8080_8080; 4]);
    let cloned = manager.clone();
    let captured = cloned
        .menu_frames()
        .into_iter()
        .find(|frame| frame.panel == TacticsPanel::Characters)
        .unwrap();
    assert_eq!(captured.character_target, frame.character_target);
    moved.character_mode = 2;
    assert_eq!(
        moved.character_row_colour(1),
        None,
        "revive mode has no target tint"
    );
    moved.character_mode = 3;
    assert_eq!(moved.character_row_colour(1), Some(0x8028_2828));
    facts.hero_target = None;
    manager
        .build_sub(TacticsSubMode::ItemMarker, &facts, 1.0, &mut host)
        .unwrap();
    assert_eq!(manager.menu.as_ref().unwrap().character_target, None);
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH; native combo layout and motion aliases"]
fn real_hit_counter_entry_and_count_up_use_their_own_native_aliases() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| invalid("LYCORIS_GAME_PATH required"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_formats::paf::read_archive(source.as_ref(), 4, 32 * 1024 * 1024)?
        .ok_or_else(|| invalid("battle PAF4 missing"))?;
    assert_eq!(archive.kods()?.raw(0xe8, true)? as i16, -107);
    for member in [0xea, 0xeb, 0xee, 0xef] {
        assert_eq!(archive.kods()?.raw(member, true)? as i16, 0);
    }
    for wide in [false, true] {
        let mut host = Host {
            wide,
            ..Default::default()
        };
        for (handle, selected) in [
            (0xe8, 0xe8),
            (0xea, if wide { 0xeb } else { 0xea }),
            (0xee, if wide { 0xef } else { 0xee }),
            (0xec, 0xec),
        ] {
            let paf = archive
                .member(selected, &Default::default())?
                .ok_or_else(|| invalid("native combo PAF missing"))?;
            host.sources.insert(handle, Arc::new(paf));
            host.offsets.insert(
                handle,
                if wide {
                    archive.kods()?.raw(selected, true)? as i16
                } else {
                    0
                },
            );
        }
        let mut manager = TacticsWindowManager::default();
        let mut facts = TacticsWindowFacts {
            hit_count: 2,
            hit_counter_eligible: true,
            ..Default::default()
        };
        manager.update_hit_counter(&facts, 1.0, &mut host)?;
        for count in [2, 10, 99] {
            if count != 2 {
                facts.hit_count = count;
                manager.update_hit_counter(&facts, 1.0, &mut host)?;
            }
            for _ in 0..10 {
                let pool = manager.hit_counter.as_ref().unwrap().window.primitives();
                for (index, [x, y]) in [
                    [-250, -114],
                    [-248, -114],
                    [-245, -110],
                    [-243, -110],
                    [-210, -118],
                    [-283, -134],
                ]
                .into_iter()
                .enumerate()
                {
                    assert_eq!(
                        pool[index].position,
                        Some([x - if wide { 107 } else { 0 }, y]),
                        "wide={wide} count={count} object={}",
                        index + 1
                    );
                }
                // Both authored digits and untouched static banner receive
                // the single -107 displacement in native widescreen mode.
                manager.run_primitives(1.0);
            }
            let saved = manager.clone();
            assert_eq!(
                manager.hit_counter.as_ref().unwrap().window,
                saved.hit_counter.as_ref().unwrap().window
            );
        }
    }
    Ok(())
}
