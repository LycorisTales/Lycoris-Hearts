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

/// CBtlEndChrStatusWindowCtrl::InitChrData USA3F9F08..3F9F50 and
/// UpdateChrData 3F97B0: without a record the remaining starts from the
/// personal total now; with the growth rows used up each pass adds the
/// next span at the same level until the remaining is positive.
#[test]
fn result_cards_follow_init_and_update_chr_data() {
    let mut plain = character();
    plain.reflection = None;
    let card = Card::new(plain, 250);
    assert_eq!((card.level, card.remaining), (3, 500 - 300));

    let mut short = character();
    if let Some(record) = short.reflection.as_mut() {
        record.levels.truncate(1);
    }
    let mut card = Card::new(short, 250);
    assert_eq!((card.level, card.remaining), (2, 250 - 50));
    let mut short = character();
    if let Some(record) = short.reflection.as_mut() {
        record.levels.truncate(1);
        record.initial_stats = [100, 10, 20, 30, 40];
    }
    card = Card::new(short, 250);
    card.level = 1;
    card.remaining = 50;
    assert!(card.add_experience(250));
    // -200 + 150 (level 1 -> 2 with the one row), then + 250 at level 2.
    assert_eq!((card.level, card.remaining, card.growth), (2, 200, 1));
}
