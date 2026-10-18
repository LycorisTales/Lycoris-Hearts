use super::*;
use crate::combat::reward_results::LevelGrowth;

#[derive(Default)]
struct Host {
    commands: Vec<ResultsCommand>,
    sources: BTreeMap<u16, Arc<Paf>>,
    requested: Vec<u16>,
    rows: Vec<ResultInventoryRow>,
    swaps: Vec<(u32, ItemInfo)>,
    reject_swap: bool,
    wide: bool,
    status: BTreeMap<u32, (bool, i32, u8)>,
}
fn layout() -> Arc<Paf> {
    Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            // Inventory's native down-arrow anchor is GetObject(41).
            primitives: (0..41)
                .map(|index| Primitive {
                    position: Some([index * 8, index * -4]),
                    depth: Some(940),
                    size: Some([100, 16]),
                    colours: Some([0x8080_8080; 4]),
                    ..Default::default()
                })
                .collect(),
            scratch_records: 0,
        }
        .snapshot(),
    )
}
impl ResultsPresentationHost for Host {
    fn optional_paf(&mut self, member: u16) -> io::Result<Option<Arc<Paf>>> {
        if member == 0 {
            self.requested.push(member);
            return Ok(None);
        }
        self.paf(member).map(Some)
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<Paf>> {
        self.requested.push(member);
        if let Some(source) = self.sources.get(&member) {
            return Ok(source.clone());
        }
        if [
            4, 0x64, 0x6a, 0x70, 0x72, 0x78, 0x7e, 0x84, 0x90, 0x9c, 0xaa, 0xbe, 0xc4, 0xca, 0xd2,
            0xdc, 0xe4, 0xe6, 0xfa, 0xfe, 0x104,
        ]
        .contains(&member)
        {
            return Ok(layout());
        }
        Ok(Arc::new(Paf {
            offset: 0,
            attribute: 0,
            unknown: 0,
            duration: 1,
            primitive_count: 40,
            last_block_words: 0,
            blocks: Vec::new(),
            end: 0,
        }))
    }
    fn paf_offset(&mut self, _member: u16) -> io::Result<i16> {
        Ok(0)
    }
    fn wide(&self) -> bool {
        self.wide
    }
    fn execute(&mut self, command: ResultsCommand) -> io::Result<()> {
        self.commands.push(command);
        if let ResultsCommand::Recover { character, hp_max } = command {
            self.status.insert(character, (true, hp_max, 0));
        }
        Ok(())
    }
    fn swap(&mut self, index: u32, incoming: ItemInfo) -> io::Result<Option<ItemInfo>> {
        self.swaps.push((index, incoming));
        if self.reject_swap {
            return Ok(None);
        }
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.inventory_index == index)
            .unwrap();
        let previous = row.item;
        row.item = incoming;
        Ok(Some(previous))
    }
    fn inventory(&mut self) -> io::Result<Vec<ResultInventoryRow>> {
        Ok(self.rows.clone())
    }
    fn character_status(
        &mut self,
        character: u32,
        _actor: Option<ActorId>,
    ) -> io::Result<(bool, i32, u8)> {
        Ok(self
            .status
            .get(&character)
            .copied()
            .unwrap_or((true, 100, 0)))
    }
}
fn character() -> ResultCharacter {
    let mut thresholds = [0; 100];
    thresholds[1] = 100;
    thresholds[2] = 250;
    thresholds[3] = 500;
    ResultCharacter {
        character: 1,
        actor: Some(ActorId {
            index: 0,
            generation: 1,
        }),
        name: vec![0x4a, 0x61, 0x63, 0x6b],
        variant: 0,
        level: 3,
        stats: [140, 12, 22, 32, 44],
        hp_cap: 9999,
        experience: 300,
        hp: 100,
        ailment: 0,
        controlled_hero: true,
        party_leader: true,
        next_experience: thresholds,
        reflection: Some(ReflectionRecord {
            character: 1,
            initial_stats: [100, 10, 20, 30, 40],
            levels: vec![
                LevelGrowth {
                    level: 2,
                    growth: [20, 1, 1, 1, 2],
                },
                LevelGrowth {
                    level: 3,
                    growth: [20, 1, 1, 1, 2],
                },
            ],
            initial_level: 1,
            initial_experience: 50,
            final_level: 3,
            final_experience: 300,
        }),
    }
}
fn start(facts: ResultsWindowFacts) -> (ResultsWindowManager, Host) {
    let mut manager = ResultsWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x200]), BTreeMap::new())
        .unwrap();
    let mut host = Host {
        rows: facts.inventory.clone(),
        ..Default::default()
    };
    manager.frame_in(facts, 7, 1.0, &mut host).unwrap();
    manager.shown = true;
    (manager, host)
}
fn tick(manager: &mut ResultsWindowManager, host: &mut Host, pad: u16) {
    manager.run_primitives(1.0);
    manager.run(pad, pad, 1.0, host).unwrap();
}

#[test]
fn results_ailment_waits_for_card_motion_and_uses_the_settled_portrait_anchor() {
    let mut manager = ResultsWindowManager::default();
    manager
        .admit(Arc::from(vec![0; 0x200]), BTreeMap::new())
        .unwrap();
    let mut native = vec![0; 0x10a8];
    let table = 0x3f3140 - 0x3f2cc0;
    for (index, (state, uv)) in [(3u32, [112u16, 176u16]), (5, [96, 160])]
        .into_iter()
        .enumerate()
    {
        let at = table + index * 12;
        native[at..at + 4].copy_from_slice(&state.to_le_bytes());
        native[at + 4..at + 6].copy_from_slice(&uv[0].to_le_bytes());
        native[at + 6..at + 8].copy_from_slice(&uv[1].to_le_bytes());
        native[at + 8..at + 12].copy_from_slice(&0x0020_4080u32.to_le_bytes());
    }
    native[table + 24..table + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    manager.admit_ailment_icons(Arc::from(native)).unwrap();
    let mut host = Host {
        status: BTreeMap::from([(1, (true, 80, 3))]),
        ..Default::default()
    };
    let mut settled = layout().evaluate(0.0, [0; 2]);
    settled.primitives[13].position = Some([-210, -80]);
    let mut entry = settled.snapshot();
    entry.blocks[0].timestamp = 2;
    entry.duration = 3;
    host.sources.insert(0x74, Arc::new(entry));
    manager
        .frame_in(
            ResultsWindowFacts {
                characters: vec![character()],
                ..Default::default()
            },
            0,
            1.0,
            &mut host,
        )
        .unwrap();
    manager.shown = true;
    assert!(
        !manager.windows.contains_key(&ResultsPanel::Ailment(0)),
        "native Init must not capture the entry pose for a persistent child"
    );
    for _ in 0..6 {
        tick(&mut manager, &mut host, 0);
    }
    let anchor = manager.windows[&ResultsPanel::Party(0)].primitives()[13];
    assert_eq!(anchor.position, Some([-210, -80]));
    let icon = &manager.windows[&ResultsPanel::Ailment(0)];
    assert_eq!(icon.primitives()[0].position, anchor.position);
    assert_eq!(icon.primitives()[1].position, Some([-202, -84]));
    assert_eq!(icon.primitives()[0].depth, anchor.depth);
    assert_eq!(
        icon.primitives()[1].depth,
        anchor.depth.map(|depth| depth - 1)
    );
    assert_eq!(icon.primitives()[1].source_uv, Some([112, 176]));
    host.status.insert(1, (true, 80, 5));
    tick(&mut manager, &mut host, 0);
    assert_eq!(
        manager.windows[&ResultsPanel::Ailment(0)].primitives()[1].source_uv,
        Some([96, 160])
    );
    assert_eq!(host.requested.iter().filter(|&&id| id == 0xfa).count(), 1);
    host.status.insert(1, (true, 80, 0));
    tick(&mut manager, &mut host, 0);
    assert!(!manager.windows.contains_key(&ResultsPanel::Ailment(0)));
}

#[test]
fn experience_confirm_jumps_then_waits_for_source_level_reveal_and_recovery() {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        experience: 250,
        characters: vec![character()],
        ..Default::default()
    });
    assert_eq!(manager.cards[0].level, 1);
    assert_eq!(manager.cards[0].remaining, 50);
    for _ in 0..31 {
        tick(&mut manager, &mut host, 0);
    }
    assert_eq!(manager.state, ResultsState::Experience);
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.elapsed_exp, 250);
    assert_eq!(manager.state, ResultsState::Experience);
    assert_eq!(manager.cards[0].level, 3);
    assert_eq!(manager.cards[0].stats, [140, 12, 22, 32, 44]);
    assert_eq!(manager.cards[0].remaining, 200);
    assert!(!manager.levels[&0].revealed);
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.state, ResultsState::Experience);
    assert!(manager.levels[&0].revealed);
    assert!(host.commands.contains(&ResultsCommand::Recover {
        character: 1,
        hp_max: 140
    }));
    let frame = manager
        .frames()
        .into_iter()
        .find(|f| f.panel == ResultsPanel::Level(0))
        .unwrap();
    assert_eq!(
        frame.draws.iter().find(|d| d.object == 9).unwrap().value,
        ResultDrawValue::Number {
            value: 140,
            digits: 4
        }
    );
    assert_eq!(
        frame.draws.iter().find(|d| d.object == 9).unwrap().colour,
        Some(0x8028_416e)
    );
    assert!(!frame.draws.iter().any(|d| d.object >= 14));
    assert!(host.requested.contains(&0xd2));
    for _ in 0..60 {
        tick(&mut manager, &mut host, 0);
    }
    assert!(manager.levels.is_empty());
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.state, ResultsState::SkillLevel);
    assert_eq!(manager.saved_pause_byte(), 7);
}

#[test]
fn results_party_gauge_uses_native_zero_visibility_and_preserves_the_layout_width() {
    let mut source = character();
    source.hp = 0;
    let (mut manager, _) = start(ResultsWindowFacts {
        characters: vec![source],
        ..Default::default()
    });
    // Init performs native recovery through Host before publishing the card.
    // Exercise the subsequent gauge update with a canonical zero HP value.
    manager.cards[0].source.hp = 0;
    let frame = manager
        .frames()
        .into_iter()
        .find(|frame| frame.panel == ResultsPanel::Party(0))
        .unwrap();
    let pool = frame.pose.evaluate(0.0, [0; 2]);
    assert!(pool.primitives[8].hidden(0));
    assert_eq!(pool.primitives[8].size, Some([100, 16]));
    manager.cards[0].source.hp = 50;
    let frame = manager
        .frames()
        .into_iter()
        .find(|frame| frame.panel == ResultsPanel::Party(0))
        .unwrap();
    let pool = frame.pose.evaluate(0.0, [0; 2]);
    assert!(!pool.primitives[8].hidden(0));
    assert_eq!(
        pool.primitives[8].size,
        Some([100, 16]),
        "the drawer applies the value ratio once"
    );
}
#[test]
fn learned_rows_use_real_marker_and_native_name_packet_index_after_hold() {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        learned_skills: vec![1, 2],
        ..Default::default()
    });
    manager.state = ResultsState::Skill;
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.learn_id, 1);
    assert_eq!(manager.index, 1);
    let frame = manager
        .frames()
        .into_iter()
        .find(|f| f.panel == ResultsPanel::Skill)
        .unwrap();
    assert_eq!(
        frame.draws[0].value,
        ResultDrawValue::Packet {
            source: SKILL_TEXT,
            packet: 0,
            centre: false
        }
    );
    assert_eq!(
        frame.pose.evaluate(0.0, [0; 2]).primitives[0].position,
        Some([8, -4])
    );
    for _ in 0..30 {
        tick(&mut manager, &mut host, pad::CROSS);
    }
    assert_eq!(manager.learn_id, 1);
    tick(&mut manager, &mut host, pad::CROSS);
    // The child Work turns the zero timer into FLT_MAX only after this
    // manager Run has declined the confirmation. The following Run accepts.
    assert_eq!(manager.learn_id, 1);
    assert_eq!(manager.learn_timer, f32::MAX);
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.learn_id, 2);
    for _ in 0..32 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.state, ResultsState::Technique);
}

#[test]
fn volty_learning_uses_level_ten_name_in_each_weapon_source() {
    for weapon in [1, 4] {
        let (mut manager, mut host) = start(ResultsWindowFacts {
            learned_volty: vec![weapon],
            ..Default::default()
        });
        manager.state = ResultsState::Volty;
        tick(&mut manager, &mut host, 0);
        let frame = manager
            .frames()
            .into_iter()
            .find(|frame| frame.panel == ResultsPanel::Volty)
            .unwrap();
        assert!(frame.draws.iter().any(|draw| {
            draw.object == 3
                && draw.value
                    == ResultDrawValue::Packet {
                        source: TECHNIQUE_TEXT_BASE + u32::from(weapon),
                        packet: 20,
                        centre: false,
                    }
        }));
        assert!(
            frame.draws.iter().any(|draw| {
                draw.object == 5 && draw.value == ResultDrawValue::Weapon(weapon - 1)
            })
        );
    }
}

#[test]
fn child_exit_retains_its_old_labels_and_replays_after_checkpoint_until_source_track_ends() {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        learned_skills: vec![1, 2],
        ..Default::default()
    });
    manager.state = ResultsState::Skill;
    tick(&mut manager, &mut host, 0);
    let old = manager
        .frames()
        .into_iter()
        .find(|f| f.panel == ResultsPanel::Skill)
        .unwrap()
        .draws;
    host.sources.insert(
        0x88,
        Arc::new(Paf {
            offset: 0,
            attribute: 0,
            unknown: 0,
            duration: 8,
            primitive_count: 40,
            last_block_words: 0,
            blocks: Vec::new(),
            end: 0,
        }),
    );
    manager.close(ResultsPanel::Skill, 1.0, &mut host).unwrap();
    manager.learn_id = 2;
    assert!(!manager.windows.contains_key(&ResultsPanel::Skill));
    let exits: Vec<_> = manager
        .frames()
        .into_iter()
        .filter(|f| f.panel == ResultsPanel::Skill)
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].draws, old);
    let mut restored = manager.clone();
    for _ in 0..12 {
        tick(&mut manager, &mut host, 0);
        tick(&mut restored, &mut host, 0);
        assert_eq!(manager.frames(), restored.frames());
    }
    assert!(
        manager
            .closing
            .iter()
            .all(|panel| panel.panel != ResultsPanel::Skill)
    );
}
#[test]
fn obtained_and_unobtained_drop_rows_merge_by_id_with_native_byte_sum() {
    let (manager, _) = start(ResultsWindowFacts {
        drops: vec![
            DroppedItem {
                item: 8,
                count: 250,
                flags: 0,
                source: 1,
            },
            DroppedItem {
                item: 9,
                count: 7,
                flags: 0,
                source: 1,
            },
            DroppedItem {
                item: 8,
                count: 20,
                flags: 1,
                source: 2,
            },
        ],
        obtained_drop_count: 2,
        ..Default::default()
    });
    assert_eq!(
        manager.display_items,
        vec![
            DisplayItem {
                number: 8,
                quantity: 14
            },
            DisplayItem {
                number: 9,
                quantity: 7
            },
        ]
    );
    let frame = manager
        .frames()
        .into_iter()
        .find(|frame| frame.panel == ResultsPanel::Items)
        .unwrap();
    assert_eq!(
        frame
            .draws
            .iter()
            .find(|draw| draw.object == 14)
            .unwrap()
            .value,
        ResultDrawValue::Number {
            value: 14,
            digits: 2
        }
    );
    assert!(!frame.draws.iter().any(|draw| draw.object == 10));
    let primitives = frame.pose.evaluate(0.0, [0; 2]).primitives;
    assert!(!primitives[1].hidden(0));
    assert!(!primitives[2].hidden(0));
    assert!(
        primitives[3].hidden(0),
        "empty native row must hide its item icon"
    );
    assert_eq!(
        manager.facts.drops.len(),
        3,
        "display grouping does not rewrite acquisition records"
    );
}

#[test]
fn scroll_keeps_old_row_labels_and_prepares_the_spare_row_until_source_track_ends() {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        drops: (1..=7)
            .map(|number| DroppedItem {
                item: number,
                count: number as u8,
                flags: 0,
                source: 1,
            })
            .collect(),
        ..Default::default()
    });
    for _ in 0..4 {
        tick(&mut manager, &mut host, 0);
    }
    assert!(manager.windows.contains_key(&ResultsPanel::Down(0)));
    assert!(!manager.windows.contains_key(&ResultsPanel::Up(0)));
    tick(&mut manager, &mut host, pad::DOWN);
    assert_eq!(manager.item_first, 1);
    assert_eq!(manager.item_display_first, 0);
    let frame = manager
        .frames()
        .into_iter()
        .find(|frame| frame.panel == ResultsPanel::Items)
        .unwrap();
    assert_eq!(
        frame
            .draws
            .iter()
            .find(|draw| draw.object == 8)
            .unwrap()
            .value,
        ResultDrawValue::Item { number: 1 }
    );
    assert_eq!(
        frame
            .draws
            .iter()
            .find(|draw| draw.object == 13)
            .unwrap()
            .value,
        ResultDrawValue::Item { number: 6 }
    );
    assert_eq!(
        frame
            .draws
            .iter()
            .find(|draw| draw.object == 19)
            .unwrap()
            .value,
        ResultDrawValue::Number {
            value: 6,
            digits: 2
        }
    );
    let checkpoint = manager.clone();
    let mut checkpoint_host = Host::default();
    let mut restored = checkpoint.clone();
    tick(&mut manager, &mut host, 0);
    tick(&mut restored, &mut checkpoint_host, 0);
    assert_eq!(manager, restored);
    assert_eq!(manager.item_display_first, 1);
    assert_eq!(manager.item_incoming, None);
    let frame = manager
        .frames()
        .into_iter()
        .find(|frame| frame.panel == ResultsPanel::Items)
        .unwrap();
    assert_eq!(
        frame
            .draws
            .iter()
            .find(|draw| draw.object == 8)
            .unwrap()
            .value,
        ResultDrawValue::Item { number: 2 }
    );
    assert!(!frame.draws.iter().any(|draw| draw.object == 13));
}

fn exchange_fixture() -> (ResultsWindowManager, Host) {
    let incoming = ItemInfo([30, 0, 2, 0]);
    let rows = vec![ResultInventoryRow {
        item: ItemInfo([40, 0, 3, 0]),
        inventory_index: 8,
        unavailable: false,
    }];
    let (mut manager, mut host) = start(ResultsWindowFacts {
        leftovers: vec![ResultDrop {
            item: incoming,
            unavailable: false,
            caution_eligible: true,
        }],
        inventory: rows,
        ..Default::default()
    });
    manager.clear();
    manager.state = ResultsState::ItemChoice;
    manager.shown = true;
    tick(&mut manager, &mut host, 0);
    for _ in 0..7 {
        tick(&mut manager, &mut host, 0);
    }
    (manager, host)
}
fn overflow_fixture(count: usize) -> (ResultsWindowManager, Host) {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        leftovers: (0..count)
            .map(|index| ResultDrop {
                item: ItemInfo([1 + index as u8, 0, 1 + index as u8, 0]),
                unavailable: false,
                caution_eligible: true,
            })
            .collect(),
        inventory: (0..16)
            .map(|index| ResultInventoryRow {
                item: ItemInfo([40 + index as u8, 0, 1, 0]),
                inventory_index: index as u32,
                unavailable: false,
            })
            .collect(),
        ..Default::default()
    });
    manager.clear();
    manager.state = ResultsState::ItemChoice;
    tick(&mut manager, &mut host, 0);
    for _ in 0..9 {
        tick(&mut manager, &mut host, 0);
    }
    (manager, host)
}
#[test]
fn overflow_one_row_scroll_retains_labels_spare_row_and_cursor_until_native_completion() {
    let (mut manager, mut host) = overflow_fixture(12);
    host.sources.insert(
        0xb6,
        Arc::new(Paf {
            duration: 8,
            primitive_count: 40,
            blocks: Vec::new(),
            ..(*layout()).clone()
        }),
    );
    for _ in 0..4 {
        tick(&mut manager, &mut host, pad::DOWN);
        for _ in 0..7 {
            tick(&mut manager, &mut host, 0);
        }
    }
    let old_position = manager.cursor.draw_position();
    tick(&mut manager, &mut host, pad::DOWN);
    assert_eq!(manager.discard.first, 1);
    assert_eq!(manager.discard.display_first, 0);
    assert_eq!(manager.discard.incoming, Some(5));
    assert!(manager.discard.scrolling);
    let frame = manager
        .frames()
        .into_iter()
        .find(|f| f.panel == ResultsPanel::Discard)
        .unwrap();
    assert_eq!(
        frame.draws.iter().find(|d| d.object == 8).unwrap().value,
        ResultDrawValue::Item { number: 1 }
    );
    assert_eq!(
        frame.draws.iter().find(|d| d.object == 13).unwrap().value,
        ResultDrawValue::Item { number: 6 }
    );
    let mut restored = manager.clone();
    for _ in 0..2 {
        tick(&mut manager, &mut host, 0);
        tick(&mut restored, &mut host, 0);
        assert_eq!(manager.frames(), restored.frames());
        assert_eq!(manager.cursor.draw_position(), old_position);
        assert!(manager.windows[&ResultsPanel::CursorLine(0)].primitives()[0].hidden(0));
    }
    for _ in 0..12 {
        tick(&mut manager, &mut host, 0);
    }
    assert_eq!(manager.discard.display_first, 1);
    assert_eq!(manager.discard.incoming, None);
    assert!(!manager.discard.scrolling);
    assert!(manager.windows.contains_key(&ResultsPanel::Up(1)));
    assert!(manager.windows.contains_key(&ResultsPanel::Down(1)));
    let frame = manager
        .frames()
        .into_iter()
        .find(|f| f.panel == ResultsPanel::Discard)
        .unwrap();
    assert_eq!(
        frame.draws.iter().find(|d| d.object == 8).unwrap().value,
        ResultDrawValue::Item { number: 2 }
    );
    assert!(!frame.draws.iter().any(|d| d.object == 13));
}
#[test]
fn bound_lists_page_on_the_repeat_word_and_wrap_only_on_a_fresh_press() {
    let (mut manager, mut host) = overflow_fixture(12);
    // Twelve rows exceed the five shown: CCampCursor's ICampScroll pages on
    // the repeat word (USA31F238 -> 3FD030), so a held R2 pages.
    manager.run(0, pad::R2, 1.0, &mut host).unwrap();
    assert_eq!((manager.discard.first, manager.discard.selected), (5, 5));
    assert_eq!(manager.discard.display_first, 5);
    assert!(!manager.discard.scrolling);
    let mut selection = manager.discard;
    for expected in [(7, 7, false), (7, 11, false), (7, 11, false)] {
        page_selection(&mut selection, 12, 5, true, true, false);
        assert_eq!(
            (selection.first, selection.selected, selection.cancel),
            expected,
            "a held R2 stops at the end row"
        );
    }
    page_selection(&mut selection, 12, 5, true, true, true);
    assert!(selection.cancel, "a fresh R2 reaches End");
    page_selection(&mut selection, 12, 5, false, true, false);
    assert!(selection.cancel, "leaving End needs a fresh press");
    page_selection(&mut selection, 12, 5, false, true, true);
    assert_eq!(
        (selection.first, selection.selected, selection.cancel),
        (7, 11, false)
    );
    page_selection(&mut selection, 12, 5, false, true, false);
    assert_eq!((selection.first, selection.selected), (2, 6));
    page_selection(&mut selection, 12, 5, false, true, false);
    assert_eq!((selection.first, selection.selected), (0, 4));
    page_selection(&mut selection, 12, 5, false, true, false);
    page_selection(&mut selection, 12, 5, false, true, false);
    assert!(!selection.cancel);
    page_selection(&mut selection, 12, 5, false, true, true);
    assert!(selection.cancel);
    let mut inventory = Selection::default();
    page_selection(&mut inventory, 110, 8, false, false, false);
    assert_eq!((inventory.first, inventory.selected), (0, 0));
    page_selection(&mut inventory, 110, 8, false, false, true);
    assert_eq!((inventory.first, inventory.selected), (102, 109));
    page_selection(&mut inventory, 110, 8, true, false, true);
    assert_eq!((inventory.first, inventory.selected), (0, 0));
}

#[test]
fn a_fitting_battle_end_list_has_no_l2_r2() {
    // CSelectionItemListWindowBase::OnPush 3FEAD0 / CDiscardItemListWindow::
    // OnPush 3FDC40 test neither bit, and four rows bind no ICampScroll.
    let (mut manager, mut host) = overflow_fixture(4);
    let before = manager.discard;
    manager.run(pad::R2, pad::R2, 1.0, &mut host).unwrap();
    manager.run(pad::L2, pad::L2, 1.0, &mut host).unwrap();
    assert_eq!(manager.discard, before);
}

#[test]
fn a_warning_cross_still_pages_a_bound_list_but_an_accepted_one_does_not() {
    let (mut manager, mut host) = overflow_fixture(12);
    // Same-frame Cross + R2: OnPush (3FEB5C) runs before the cursor's page.
    manager.facts.leftovers[0].unavailable = true;
    manager
        .run(pad::CROSS | pad::R2, pad::CROSS | pad::R2, 1.0, &mut host)
        .unwrap();
    assert_eq!((manager.discard.first, manager.discard.selected), (5, 5));
    assert_eq!(manager.selection_decision, None);
    let (mut manager, mut host) = overflow_fixture(12);
    manager
        .run(pad::CROSS | pad::R2, pad::CROSS | pad::R2, 1.0, &mut host)
        .unwrap();
    assert_eq!((manager.discard.first, manager.discard.selected), (0, 0));
    assert_eq!(
        manager.selection_decision,
        Some(SelectionDecision::Inventory)
    );
}
#[test]
fn cursor_line_uses_selected_marker_extent_and_retains_discard_hold_during_inventory() {
    let (mut manager, mut host) = overflow_fixture(12);
    let target = manager.windows[&ResultsPanel::Discard].primitives()[19];
    let line = manager.windows[&ResultsPanel::CursorLine(0)].primitives()[0];
    assert_eq!(line.position, target.position);
    assert_eq!(line.scale, Some([1.0; 2]));
    assert_eq!(line.depth, target.depth.map(|depth| depth - 1));
    assert!(!line.hidden(0));
    tick(&mut manager, &mut host, pad::CROSS);
    assert!(manager.cursor_lines[0].held);
    tick(&mut manager, &mut host, 0);
    for _ in 0..9 {
        tick(&mut manager, &mut host, 0);
    }
    assert_eq!(
        manager.windows[&ResultsPanel::CursorLine(0)].primitives()[0].position,
        target.position
    );
    assert!(!manager.windows[&ResultsPanel::CursorLine(0)].primitives()[0].hidden(0));
    assert!(!manager.windows.contains_key(&ResultsPanel::Down(1)));
    assert!(manager.windows.contains_key(&ResultsPanel::Down(2)));
    tick(&mut manager, &mut host, pad::CIRCLE);
    tick(&mut manager, &mut host, 0);
    assert!(!manager.cursor_lines[0].held);
}
#[test]
fn scrollbar_preserves_one_object_source_pool_and_optional_absent_up_animation() {
    let (mut manager, mut host) = overflow_fixture(12);
    // Retail slot24 PAF4 owns one object; its requested slider2 is a null
    // sprite. Its actual object1 pool still receives authored PAF2/4 tracks.
    let one = Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            scratch_records: 0,
            primitives: vec![Primitive {
                position: Some([0; 2]),
                size: Some([256, 12]),
                scale: Some([1.0; 2]),
                depth: Some(966),
                masked_word: 0x8000_0000,
                attribute_mask: u32::MAX,
                masked_word_written: true,
                ..Default::default()
            }],
        }
        .snapshot(),
    );
    host.sources.insert(4, one);
    let mut owner = layout().evaluate(0.0, [0; 2]);
    for (index, primitive) in owner.primitives.iter_mut().enumerate() {
        primitive.position = Some([8 * index as i16, 4 * index as i16]);
    }
    host.sources.insert(0xaa, Arc::new(owner.snapshot()));
    manager.clear();
    manager.state = ResultsState::ItemChoice;
    tick(&mut manager, &mut host, 0);
    for _ in 0..9 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::DOWN);
    for _ in 0..12 {
        tick(&mut manager, &mut host, 0);
    }
    manager.scroll_bars.get_mut(&0).unwrap().current_y = 10.0;
    tick(&mut manager, &mut host, pad::UP);
    for _ in 0..20 {
        tick(&mut manager, &mut host, 0);
    }
    assert!(host.requested.contains(&0));
    assert_eq!(
        manager.windows[&ResultsPanel::ScrollBar(0)]
            .primitives()
            .len(),
        1
    );
    assert!(manager.scroll_bars[&0].null_slider.size == Some([0; 2]));
    let mut restored = manager.clone();
    tick(&mut manager, &mut host, 0);
    tick(&mut restored, &mut host, 0);
    assert_eq!(manager, restored);
}
#[test]
fn item_exchange_defers_owner_switch_and_commits_only_successful_native_swap() {
    let (mut manager, mut host) = exchange_fixture();
    tick(&mut manager, &mut host, pad::CROSS);
    assert!(!manager.inventory_active);
    assert_eq!(
        manager.selection_decision,
        Some(SelectionDecision::Inventory)
    );
    assert!(host.swaps.is_empty());
    tick(&mut manager, &mut host, 0);
    assert!(manager.inventory_active);
    for _ in 0..8 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::CROSS);
    assert!(host.swaps.is_empty());
    tick(&mut manager, &mut host, 0);
    assert_eq!(host.swaps, vec![(8, ItemInfo([30, 0, 2, 0]))]);
    assert_eq!(manager.facts.inventory[0].item, ItemInfo([30, 0, 2, 0]));
    assert_eq!(manager.facts.leftovers[0].item, ItemInfo([40, 0, 3, 0]));
    assert!(!manager.inventory_active);
    let (mut manager, mut host) = exchange_fixture();
    host.reject_swap = true;
    manager.inventory_active = true;
    manager.selection_decision = Some(SelectionDecision::Swap);
    let old = manager.facts.clone();
    tick(&mut manager, &mut host, 0);
    assert_eq!(manager.facts, old);
}
#[test]
fn circle_moves_to_fixed_end_point_before_asking_and_ask_circle_cancels() {
    let (mut manager, mut host) = exchange_fixture();
    tick(&mut manager, &mut host, pad::CIRCLE);
    assert!(manager.discard.cancel);
    assert!(manager.ask_selection.is_none());
    for _ in 0..7 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::CROSS);
    assert_eq!(manager.ask_selection, Some(1));
    for _ in 0..8 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::CIRCLE);
    assert!(manager.ask_selection.is_none());
    assert_eq!(manager.state, ResultsState::ItemChoice);
}
#[test]
fn native_source_and_marker_failures_are_bounded_and_do_not_start_pause() {
    let mut manager = ResultsWindowManager::default();
    assert!(
        manager
            .admit(Arc::from(vec![0; 0x1ff]), BTreeMap::new())
            .is_err()
    );
    assert!(
        manager
            .admit(Arc::from(vec![1; 0x200]), BTreeMap::new())
            .is_err()
    );
    manager
        .admit(Arc::from(vec![0; 0x200]), BTreeMap::new())
        .unwrap();
    let mut missing = (*layout()).clone();
    missing.blocks.clear();
    let mut host = Host::default();
    host.sources.insert(0x70, Arc::new(missing));
    assert!(
        manager
            .frame_in(
                ResultsWindowFacts {
                    characters: vec![character()],
                    ..Default::default()
                },
                7,
                1.0,
                &mut host
            )
            .is_err()
    );
    assert!(host.commands.is_empty());
    assert!(manager.run(0, 0, f32::NAN, &mut host).is_err());
}

#[test]
fn run_before_frame_in_and_after_frame_out_cannot_consume_native_results_input() {
    let mut manager = ResultsWindowManager::default();
    let mut host = Host::default();
    manager.shown = true;
    manager
        .run(pad::CROSS, pad::CROSS, 100.0, &mut host)
        .unwrap();
    assert_eq!(manager.state, ResultsState::Init);
    assert_eq!(manager.result, -2);
    assert!(host.commands.is_empty());
    assert!(!manager.accepting_input());
    manager.request_frame_in();
    manager
        .run(pad::CROSS, pad::CROSS, 100.0, &mut host)
        .unwrap();
    assert!(manager.pending_frame);
    manager
        .admit(Arc::from(vec![0; 0x200]), BTreeMap::new())
        .unwrap();
    manager
        .frame_in(
            ResultsWindowFacts {
                experience: 50,
                ..Default::default()
            },
            7,
            1.0,
            &mut host,
        )
        .unwrap();
    manager.state = ResultsState::Experience;
    manager.request_frame_in();
    assert!(!manager.pending_frame);
    assert!(manager.accepting_input());
    manager.clear_window();
    manager
        .run(pad::CROSS, pad::CROSS, 100.0, &mut host)
        .unwrap();
    assert_eq!(manager.elapsed_exp, 0);
    assert_eq!(manager.saved_pause_byte(), 7);
    assert!(!manager.accepting_input());
}
#[test]
fn digest_covers_future_source_names_thresholds_decisions_and_text() {
    let (mut manager, _) = start(ResultsWindowFacts {
        characters: vec![character()],
        ..Default::default()
    });
    let digest = |manager: &ResultsWindowManager| {
        let mut words = Vec::new();
        manager.fold_digest(&mut |word| words.push(word));
        words
    };
    let before = digest(&manager);
    manager.facts.characters[0].name[0] += 1;
    assert_ne!(before, digest(&manager));
    let before = digest(&manager);
    manager.resume_time = true;
    assert_ne!(before, digest(&manager));
    let before = digest(&manager);
    manager.selection_decision = Some(SelectionDecision::Swap);
    assert_ne!(before, digest(&manager));
    let before = digest(&manager);
    manager.text.insert(SKILL_TEXT, Arc::from([1, 2, 3]));
    assert_ne!(before, digest(&manager));
    assert!(manager.retained_bytes() >= 400 * 2);
}

#[test]
fn completed_level_growth_keeps_its_stat_anchor_without_an_idle_restart() {
    let (mut manager, mut host) = start(ResultsWindowFacts {
        experience: 250,
        characters: vec![character()],
        ..Default::default()
    });
    // Synthetic stationary pose with the retail D2 duration37 and a late
    // absolute position rewrite at33. The track must keep its stat anchor
    // through that rewrite and must not restart after completion.
    let mut growth = (*layout()).clone();
    growth.duration = 37;
    let mut late = growth.blocks[0].clone();
    late.timestamp = 33;
    growth.blocks.push(late);
    host.sources.insert(0xd2, Arc::new(growth));
    for _ in 0..31 {
        tick(&mut manager, &mut host, 0);
    }
    tick(&mut manager, &mut host, pad::CROSS);
    tick(&mut manager, &mut host, pad::CROSS);
    let before: Vec<_> = manager
        .frames()
        .into_iter()
        .filter(|frame| matches!(frame.panel, ResultsPanel::Growth(0, _)))
        .collect();
    assert_eq!(before.len(), 6);
    assert_eq!(
        host.requested
            .iter()
            .filter(|member| **member == 0xd2)
            .count(),
        6
    );
    let mut restored = manager.clone();
    let mut restored_host = Host::default();
    restored_host.sources = host.sources.clone();
    restored_host.status = host.status.clone();
    for _ in 0..45 {
        tick(&mut manager, &mut host, 0);
        tick(&mut restored, &mut restored_host, 0);
        let after: Vec<_> = manager
            .frames()
            .into_iter()
            .filter(|frame| matches!(frame.panel, ResultsPanel::Growth(0, _)))
            .collect();
        assert_eq!(
            after, before,
            "growth PAF lost its anchor or restarted after completion"
        );
        assert_eq!(manager.frames(), restored.frames());
    }
    assert_eq!(
        host.requested
            .iter()
            .filter(|member| **member == 0xd2)
            .count(),
        6
    );
    assert!(!restored_host.requested.contains(&0xd2));
    for _ in 0..20 {
        tick(&mut manager, &mut host, 0);
    }
    assert!(
        manager
            .frames()
            .iter()
            .all(|frame| !matches!(frame.panel, ResultsPanel::Growth(0, _)))
    );
}
