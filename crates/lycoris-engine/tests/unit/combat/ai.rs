use super::*;
use crate::rng::EngineRandom;
use lycoris_formats::bcb::BcbLimits;

const SELF: u32 = 1;
const OTHER: u32 = 2;
fn reg(class: u8, index: u8) -> u32 {
    u32::from_le_bytes([class, index, 0xff, 0])
}
fn bit(class: u8, index: u8, bit: u8) -> u32 {
    u32::from_le_bytes([class, index, bit, 0])
}
fn cmd(opcode: u16, flags: u32, operands: &[u32]) -> Vec<u8> {
    let mut bytes = opcode.to_le_bytes().to_vec();
    bytes.push(operands.len() as u8 | if flags > 255 { 0x80 } else { 0 });
    bytes.push(flags as u8);
    if flags > 255 {
        bytes.extend_from_slice(&(flags >> 8).to_le_bytes());
    }
    for value in operands {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}
fn commands(commands: &[(u16, u32, Vec<u32>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (opcode, flags, operands) in commands {
        bytes.extend(cmd(*opcode, *flags, operands));
    }
    bytes.extend(cmd(0, 0, &[]));
    bytes
}
struct Source {
    bytes: Vec<u8>,
}
impl Source {
    fn new() -> Self {
        let mut this = Self {
            bytes: vec![0; 0x100],
        };
        this.bytes[..4].copy_from_slice(b"1bcb");
        this.u32(4, 0x11600);
        this.u16(10, 1);
        this.u16(0x40, 7);
        this.u16(0x42, 1);
        this.u32(0x44, 0x50);
        this.u16(0x50, 9);
        this.u16(0x52, 1);
        this.u32(0x54, 0x64);
        this
    }
    fn u16(&mut self, at: usize, value: u16) {
        self.bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn u32(&mut self, at: usize, value: u32) {
        self.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn block(&mut self, bytes: Vec<u8>) -> u32 {
        let at = self.bytes.len() as u32;
        self.bytes.extend(bytes);
        at
    }
    fn handler(&mut self, at: usize, bytes: Vec<u8>) -> u32 {
        let offset = self.block(bytes);
        self.u32(at, offset);
        offset
    }
    fn finish(self) -> Arc<BcbFile> {
        Arc::new(BcbFile::parse(&self.bytes, BcbLimits::default()).expect("valid fixture"))
    }
}
fn selection() -> AiAttackSelect {
    AiAttackSelect {
        entries: vec![
            AiAttackChoice {
                id: 41,
                category: 0,
                level: 0,
                cure_mask: 0,
            },
            AiAttackChoice {
                id: 42,
                category: 1,
                level: 0,
                cure_mask: 0,
            },
            AiAttackChoice {
                id: 43,
                category: 5,
                level: 3,
                cure_mask: 1,
            },
        ],
        analyze_effects: Vec::new(),
        counts: [1, 1, 0, 0, 0, 1],
        composition: 3,
        heal_hp: [1, 1],
        heal_others: [1, 1],
        can_volty: 1,
        cure_self: [1, 1],
        cure_others: [1, 1],
    }
}
fn character(handle: u32, slot: u16, team: u8) -> AiCharacter {
    AiCharacter {
        handle,
        slot,
        team,
        leader: true,
        attach_status: 4,
        live: true,
        effect: false,
        targetable: true,
        sucking: false,
        status: 1,
        switched: false,
        can_first_attack: true,
        can_chain_attack: false,
        forbid_miracle: false,
        formation_member: false,
        formation_position: 0,
        active_formation: 0,
        hp: 100,
        hp_max: 100,
        defence: 10,
        ailment: 0,
        position: [handle as f32 * 10.0, 0.0, 0.0],
        yaw: 0.0,
        radius: 1.0,
        target: Some(OTHER),
        cure_target: None,
        tactics: None,
        eternal_tactics: None,
        once_tactics: None,
        tactics_starting: false,
        decoy_time: None,
        comthink_controlled: true,
        weak_triggers: [0; 4],
        modeling_type: 0,
        attack_select: Some(selection()),
        last_attack: None,
        last_damage: None,
        down_count: 0.0,
        damage_chain: 0,
        guard_chain: 0,
        navigator_active: false,
    }
}
#[derive(Clone)]
struct Host {
    random: EngineRandom,
    globals: AiGlobals,
    characters: Vec<AiCharacter>,
    actions: Vec<(u32, AiAction)>,
    navigator_guard_counts: Vec<usize>,
    action_result: i32,
}
impl Host {
    fn new() -> Self {
        Self {
            random: EngineRandom::from_seed(123),
            globals: AiGlobals {
                hero: Some(SELF),
                battle_frames: 0.0,
                battle_script: 2,
                radiata_clock: 0,
                map: 3,
                deleted_by_team: [0; 16],
            },
            characters: vec![character(SELF, 0, 0), character(OTHER, 1, 1)],
            actions: Vec::new(),
            navigator_guard_counts: Vec::new(),
            action_result: 0,
        }
    }
    fn markers(&self) -> Vec<f32> {
        self.actions
            .iter()
            .filter_map(|(_, action)| {
                if let AiAction::SuitableDistance(value) = action {
                    Some(*value)
                } else {
                    None
                }
            })
            .collect()
    }
}
impl ComThinkHost for Host {
    fn process_navigator(&mut self, _actor: u32) -> io::Result<()> {
        self.navigator_guard_counts.push(
            self.actions
                .iter()
                .filter(|(_, action)| matches!(action, AiAction::Guard { .. }))
                .count(),
        );
        Ok(())
    }
    fn publish_ai_state(&mut self, actor: u32, state: AiLocalFacts) {
        if let Some(character) = self
            .characters
            .iter_mut()
            .find(|character| character.handle == actor)
        {
            character.cure_target = state.cure_target;
            character.decoy_time = state.decoy_time;
            character.weak_triggers = state.weak_triggers;
        }
    }
    fn random(&mut self) -> &mut EngineRandom {
        &mut self.random
    }
    fn globals(&self) -> AiGlobals {
        self.globals
    }
    fn characters(&self) -> Vec<AiCharacter> {
        self.characters.clone()
    }
    fn event_value(&self, index: u8) -> io::Result<i32> {
        Ok(i32::from(index) + 100)
    }
    fn event_flag(&self, index: u16) -> io::Result<bool> {
        Ok(index & 1 != 0)
    }
    fn action(&mut self, actor: u32, action: AiAction) -> io::Result<i32> {
        self.actions.push((actor, action));
        let index = self
            .characters
            .iter()
            .position(|character| character.handle == actor)
            .expect("actor");
        match action {
            AiAction::SetTarget(target) => self.characters[index].target = target,
            AiAction::SetCureTarget(target) => self.characters[index].cure_target = target,
            AiAction::SetAilment {
                character, ailment, ..
            } => {
                self.characters
                    .iter_mut()
                    .find(|c| c.handle == character)
                    .expect("character")
                    .ailment = ailment
            }
            AiAction::StartFormation { id } => self.characters[index].active_formation = id,
            _ => (),
        }
        Ok(self.action_result)
    }
    fn query(&mut self, _: u32, query: AiHostQuery) -> io::Result<AiHostAnswer> {
        Ok(match query {
            AiHostQuery::StatusParam { .. } => AiHostAnswer::Status([1, 2]),
            AiHostQuery::StandPosition { number } => {
                AiHostAnswer::Stand((number == 1).then_some(AiStandPosition {
                    position: [1.0, 2.0, 3.0],
                    yaw: 0.0,
                }))
            }
            AiHostQuery::NearestLandscape => AiHostAnswer::NearestPoint(Some([1.0, 0.0, 2.0])),
            AiHostQuery::CanArrange { .. } | AiHostQuery::IsAilmentEffective { .. } => {
                AiHostAnswer::Boolean(true)
            }
        })
    }
}
fn run(bytes: Vec<u8>) -> (ComThinkEngine, ComThinkShared, Host, AiRunReport) {
    let mut source = Source::new();
    let offset = source.block(bytes);
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .expect("initialize");
    let report = engine
        .execute_block(offset, &mut host, &mut shared, AiBudget::default())
        .expect("execute");
    (engine, shared, host, report)
}

#[test]
fn usa_3d7a44_navigator_runs_before_guard_refresh() {
    let mut source = Source::new();
    source.handler(0x64, commands(&[(0x200f, 1, vec![1])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    host.actions.clear();
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert_eq!(host.navigator_guard_counts, [0]);
    assert!(matches!(
        host.actions.last(),
        Some((SELF, AiAction::Guard { direction: 0 }))
    ));
}

#[test]
fn usa_3d8410_deleted_cure_target_uses_its_team_then_hp_order_and_shared_random() {
    let (mut engine, _, mut host, _) = run(commands(&[(0x200d, 1, vec![OTHER])]));
    let mut effect = character(3, 2, 1);
    effect.effect = true;
    let mut higher = character(4, 3, 1);
    higher.hp = 90;
    let mut lower = character(5, 4, 1);
    lower.hp = 10;
    host.characters.extend([effect, higher, lower]);
    let mut random = host.random.clone();
    let expected = [5, 4][random.draw_modulo(2) as usize];
    engine.character_deleted(OTHER, &mut host).unwrap();
    assert_eq!(engine.cure_target(), Some(expected));
    assert_eq!(host.random, random);
    host.characters
        .iter_mut()
        .find(|character| character.handle == SELF)
        .unwrap()
        .live = false;
    engine.character_deleted(expected, &mut host).unwrap();
    assert_eq!(engine.cure_target(), None);
    assert_eq!(host.random, random);
}

fn apc_selection_fixture() -> lycoris_formats::apc::ApcFile {
    // APC's first serialized set declares the lower bound of its set table.
    let specifications = [
        (14, 3, 1, 0x13),
        (34, 7, 0, 0x16),
        (25, 0, 0, 0x53),
        (26, 1, 0, 0),
        (27, 0, 0, 0),
        (28, 6, 0, 0),
        (29, 11, 0, 0),
        (30, 2, 0, 0),
    ];
    let mut group = vec![0u8; 12];
    group[3] = 35;
    for (motion, class, target, effect) in specifications {
        let mut set = vec![0u8; 16 + 0x3c];
        set[..2].copy_from_slice(&(motion as u16).to_le_bytes());
        set[2] = 1;
        set[6] = class;
        set[7] = target;
        set[16 + 0x1c..16 + 0x20].copy_from_slice(&(effect as u32).to_le_bytes());
        group.extend(set);
    }
    let length = group.len() as u16;
    group[10..12].copy_from_slice(&length.to_le_bytes());
    let mut file = vec![0u8; 0x40];
    file[..4].copy_from_slice(b"0CPA");
    file[4..8].copy_from_slice(&0x0002_0a17u32.to_le_bytes());
    file[8..10].copy_from_slice(&1u16.to_le_bytes());
    file.extend(group);
    lycoris_formats::apc::ApcFile::parse(&file, lycoris_formats::apc::ApcLimits::default()).unwrap()
}

#[test]
fn usa_386770_apc_selection_preserves_grab_skip_combo_exclusion_and_prayer_masks() {
    let file = apc_selection_fixture();
    let selection =
        AiAttackSelect::from_apc(&file.groups()[0], [0, 2, 0xff, 0xff, 0xff], false).unwrap();
    assert_eq!(
        selection
            .entries
            .iter()
            .map(|entry| (entry.id, entry.category, entry.level, entry.cure_mask))
            .collect::<Vec<_>>(),
        [
            (-2, 2, 14, 0x3fe),
            (0, 0, 25, 0),
            (-3, 4, 28, 0),
            (-3, 5, 34, 1)
        ]
    );
    assert_eq!(selection.counts, [1, 0, 1, 0, 1, 1]);
    assert_eq!(selection.composition, 2);
    assert_eq!(selection.can_volty, 1);
    assert_eq!(selection.heal_hp, [1, 0]);
    assert_eq!(selection.heal_others, [1, 0]);
    assert_eq!(selection.cure_self, [0x1ff; 2]);
    assert_eq!(selection.cure_others, [0; 2]);
    let hero = AiAttackSelect::from_apc(&file.groups()[0], [0, 2, 0xff, 0xff, 0xff], true).unwrap();
    assert_eq!(hero.heal_others, [1; 2]);
    assert_eq!(hero.cure_others, [0x1ff; 2]);
}

#[test]
fn usa_386850_analyze_walk_precedes_category_exclusion_and_preserves_low_byte() {
    let file = apc_selection_fixture();
    let mut selected =
        AiAttackSelect::from_apc(&file.groups()[0], [0, 2, 0xff, 0xff, 0xff], false).unwrap();
    let pairs = [
        [1, 0],
        [2, 0],
        [3, 0],
        [4, 0],
        [5, 0],
        [6, 0],
        [7, 0],
        [8, 0],
        [9, 0],
        [0x15, 0],
        [0x16, 0x17],
        [0x13, 0],
        [0x18, 0x5a],
        [0x14, 0],
    ];
    assert_eq!(
        selected.analyze_special_effect_mask(&pairs, None, false),
        0x0c00
    );
    assert_eq!(
        selected.analyze_special_effect_mask(&pairs, Some(0x5014), true),
        0x3c00
    );
    assert_eq!(
        selected.analyze_special_effect_mask(&pairs, Some(0x0014), false),
        0x0c00
    );
    // InitParameter truncates (effect.id&FFF) to a byte before matching. The
    // zero second column consequently matches a low-byte zero effect; the
    // equipped-weapon path compares its full low12 and does not truncate it.
    selected.analyze_effects = vec![0];
    assert_eq!(
        selected.analyze_special_effect_mask(&pairs, Some(0x5100), false),
        0x2bff
    );
}

#[test]
fn usa_3ce180_directed_landscape_preserves_height_endpoints_masks_and_first_tie() {
    use crate::combat::movement::LandscapeLine;
    let edge = LandscapeLine {
        start: [0.0, 0.0],
        end: [10.0, 0.0],
        attribute: None,
    };
    let nearest = nearest_landscape_point(&[edge, edge], [5.0, 123.0, -2.0])
        .unwrap()
        .unwrap();
    assert_eq!(nearest.point, [5.0, 123.0, 0.0]);
    assert_eq!(nearest.normal, [0.0, 0.0, -1.0]);
    assert_eq!(nearest.distance, 2.0);
    assert_eq!(nearest.line_index, 0);
    assert_eq!(
        nearest_landscape_point(&[edge], [-3.0, 12.0, -4.0])
            .unwrap()
            .unwrap()
            .point,
        [0.0, 12.0, 0.0]
    );
    assert!(
        nearest_landscape_point(&[edge], [5.0, 0.0, 2.0])
            .unwrap()
            .is_none()
    );
    for attribute in [1, 2, 4, 0x8000] {
        let excluded = LandscapeLine {
            attribute: Some((attribute as u16).to_le_bytes()),
            ..edge
        };
        assert!(
            nearest_landscape_point(&[excluded], [5.0, 0.0, -2.0])
                .unwrap()
                .is_none()
        );
    }
    assert!(
        nearest_landscape_point(
            &[LandscapeLine {
                end: edge.start,
                ..edge
            }],
            [0.0; 3]
        )
        .unwrap()
        .is_none()
    );
}
fn marker(value: f32) -> Vec<u8> {
    commands(&[(0x202c, 3, vec![value.to_bits()])])
}

#[test]
fn usa_3d8560_control_halt_clear_runs_exit_synchronously_and_stops_grab_owner() {
    let mut source = Source::new();
    source.handler(0x60, marker(73.0));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    host.actions.clear();
    host.characters[0].sucking = true;
    engine
        .clear_control(false, &mut host, &mut shared, AiBudget::default())
        .unwrap();
    // ClearComThink2 calls CloseProcess, then ClearComThink calls it again
    // before resetting the flow. Both native calls preserve OnExit dispatch.
    assert_eq!(host.markers(), [73.0, 73.0]);
    assert!(
        host.actions
            .iter()
            .any(|(_, action)| *action == AiAction::SetTarget(None))
    );
    assert!(
        host.actions
            .iter()
            .any(|(_, action)| *action == AiAction::StopAllMove)
    );
    assert_eq!(engine.flow(), (u16::MAX, u16::MAX, u16::MAX));
    assert_eq!(engine.cure_target(), None);
}

#[test]
fn usa_3d7948_scheduler_keeps_damage_and_down_state_body_and_respects_all_locks() {
    for status in [1, 9, 10] {
        for lock in 0..=3 {
            let mut source = Source::new();
            // Serialized +8 onEnter becomes runtime node+C; serialized +C
            // everyFrame becomes runtime node+8 (InitEngine 0x3D7F48/70).
            for (at, value) in [
                (0x18, 1.0),
                (0x14, 2.0),
                (0x48, 3.0),
                (0x58, 4.0),
                (0x64, 5.0),
                (0x5c, 6.0),
                (0x4c, 7.0),
                (0x10, 8.0),
                (0x24, 9.0),
            ] {
                source.handler(at, marker(value));
            }
            let mut engine = ComThinkEngine::new(source.finish(), SELF);
            let mut shared = ComThinkShared::default();
            let mut host = Host::new();
            host.characters[0].status = status;
            engine
                .initialize(&mut host, &mut shared, AiBudget::default())
                .unwrap();
            host.actions.clear();
            host.characters[0].switched = true;
            engine.lock = lock;
            engine.lock_timer = 10.0;
            engine
                .process(&mut host, &mut shared, 1.0, AiBudget::default())
                .unwrap();
            let expected = match lock {
                0 => vec![9.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
                1 => vec![9.0, 2.0, 3.0, 6.0, 7.0, 8.0],
                2 => vec![9.0],
                _ => vec![],
            };
            assert_eq!(host.markers(), expected, "status={status} lock={lock}");
        }
    }
}

#[test]
fn usa_3d79f0_state_guard_change_still_runs_global_guard_but_step_change_does_not() {
    for in_guard in [false, true] {
        let mut source = Source::new();
        source.handler(
            if in_guard { 0x5c } else { 0x64 },
            commands(&[(0x0004, 0, vec![0])]),
        );
        if !in_guard {
            source.handler(0x5c, marker(6.0));
        }
        source.handler(0x4c, marker(7.0));
        source.handler(0x10, marker(8.0));
        let mut engine = ComThinkEngine::new(source.finish(), SELF);
        let mut shared = ComThinkShared::default();
        let mut host = Host::new();
        engine
            .initialize(&mut host, &mut shared, AiBudget::default())
            .unwrap();
        host.actions.clear();
        engine
            .process(&mut host, &mut shared, 1.0, AiBudget::default())
            .unwrap();
        assert_eq!(
            host.markers(),
            if in_guard { vec![7.0, 8.0] } else { vec![8.0] }
        );
    }
}

#[test]
fn usa_3d6290_repeated_guard_off_does_not_restart_three_tick_release() {
    let mut source = Source::new();
    source.handler(0x10, commands(&[(0x200f, 1, vec![0])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    engine.set_guard(true);
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert!(engine.guard_mode());
    assert_eq!(engine.guard_countdown, 2);
    engine.set_guard(true);
    assert_eq!(
        engine.guard_countdown, 2,
        "already on request preserves pending release"
    );
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert!(engine.guard_mode());
    assert_eq!(engine.guard_countdown, 1);
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert!(!engine.guard_mode());
    assert_eq!(
        host.actions
            .iter()
            .filter(|(_, action)| matches!(action, AiAction::Guard { .. }))
            .count(),
        2
    );
}

#[test]
fn usa_3d9380_pop_restores_partial_shelter_bytes_and_one_push_flag() {
    let mut shared = ComThinkShared::default();
    for i in 0..8 {
        shared.t[i].set_register(AiRegister {
            bits: 0x11223344 + i as u32,
            kind: 1,
        });
    }
    shared.push_t();
    for i in 0..8 {
        shared.t[i].set_register(AiRegister {
            bits: 0x55667788 + i as u32,
            kind: 0,
        });
    }
    shared.pop_t();
    assert_eq!(
        shared.t[0].register(),
        AiRegister {
            bits: 0x11223344,
            kind: 1
        }
    );
    assert_eq!(
        shared.t[1].register(),
        AiRegister {
            bits: 0x55667745,
            kind: 0
        }
    );
    assert_eq!(
        shared.t[2].register(),
        AiRegister {
            bits: 0x5566778a,
            kind: 1
        }
    );
    assert_eq!(
        shared.t[3].register(),
        AiRegister {
            bits: 0x11223347,
            kind: 1
        }
    );
    assert_eq!(
        shared.t[4].register(),
        AiRegister {
            bits: 0x5566778c,
            kind: 0
        }
    );
    let (_, _, _, report) = run(commands(&[
        (0x0010, 0, vec![]),
        (0x0011, 0, vec![]),
        (0x0011, 0, vec![]),
    ]));
    assert_eq!(
        report
            .diagnostics
            .iter()
            .map(|d| d.code)
            .collect::<Vec<_>>(),
        vec![10]
    );
}

#[test]
fn usa_3d6d60_sender_restores_t_and_s_but_exposes_r() {
    let mut source = Source::new();
    source.handler(
        0x34,
        commands(&[
            (0x1000, 1, vec![reg(4, 0), 44]),
            (0x1000, 1, vec![reg(6, 0), 55]),
            (0x1000, 1, vec![reg(5, 1), 66]),
        ]),
    );
    let offset = source.block(commands(&[(0x0015, 0, vec![])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    shared.t[0].set_register(AiRegister::integer(11));
    shared.s[0].set_register(AiRegister::integer(22));
    engine
        .execute_block(offset, &mut host, &mut shared, AiBudget::default())
        .unwrap();
    assert_eq!(shared.t[0].register(), AiRegister::integer(11));
    assert_eq!(shared.s[0].register(), AiRegister::integer(22));
    assert_eq!(shared.r[1], AiRegister::integer(66));
    assert_eq!(engine.sender_timer, 0.0);
}

#[test]
fn usa_3dae30_bit_assignment_uses_float_raw_word_and_reg_div_uses_union_zero() {
    let (_, shared, _, report) = run(commands(&[
        (0x1000, 3, vec![bit(0, 0, 7), (-0.0f32).to_bits()]),
        (0x1000, 3, vec![reg(0, 1), 1.0f32.to_bits()]),
        (0x1004, 3, vec![reg(0, 1), (-0.0f32).to_bits()]),
        (0x1000, 0, vec![reg(5, 0), reg(0, 0)]),
        (0x1000, 0, vec![reg(5, 1), reg(0, 1)]),
    ]));
    assert_eq!(shared.r[0].bits, 128);
    assert_eq!(shared.r[0].kind, 0);
    assert_eq!(shared.r[1].as_float(), f32::NEG_INFINITY);
    assert!(report.diagnostics.is_empty());
}

#[test]
fn usa_shared_ut_is_visible_across_engines_and_uninitialized_generic_reads_fault() {
    let mut source = Source::new();
    let write = source.block(commands(&[
        (0x0012, 1, vec![8]),
        (0x1000, 1, vec![reg(3, 0), 77]),
    ]));
    let read = source.block(commands(&[
        (0x0012, 1, vec![8]),
        (0x1000, 0, vec![reg(5, 0), reg(3, 0)]),
    ]));
    let invalid = source.block(commands(&[(0x1000, 0, vec![reg(5, 0), reg(4, 1)])]));
    let source = source.finish();
    let mut a = ComThinkEngine::new(Arc::clone(&source), SELF);
    let mut b = ComThinkEngine::new(source, OTHER);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    host.characters[1].team = 0;
    a.execute_block(write, &mut host, &mut shared, AiBudget::default())
        .unwrap();
    b.execute_block(read, &mut host, &mut shared, AiBudget::default())
        .unwrap();
    assert_eq!(shared.r[0].bits, 77);
    assert_eq!(
        b.execute_block(invalid, &mut host, &mut shared, AiBudget::default())
            .unwrap_err()
            .kind,
        AiFaultKind::SystemError(6)
    );
}

#[test]
fn usa_3b6c60_same_team_including_self_and_search_uses_xyz_distance() {
    let mut engine = ComThinkEngine::new(Source::new().finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    host.characters[1].team = 0;
    engine.search(14, 0, 0, &mut host, &mut shared).unwrap();
    assert_eq!(shared.search.handles, vec![SELF, OTHER]);
    engine.search(13, 0, 0, &mut host, &mut shared).unwrap();
    assert_eq!(shared.search.handles, vec![OTHER]);
    host.characters[0].position = [0.0; 3];
    host.characters[1].position = [0.0, 100.0, 0.0];
    host.characters.push(character(3, 2, 1));
    host.characters[2].position = [10.0, 0.0, 0.0];
    engine.search(0, 0, 0, &mut host, &mut shared).unwrap();
    assert_eq!(shared.search.handles, vec![SELF, 3, OTHER]);
    // Opposite direction swaps equal keys in the native three-value network.
    host.characters[0].hp = 1;
    host.characters[1].hp = 1;
    host.characters[2].hp = 1;
    engine
        .search(0x20001, 0, 0, &mut host, &mut shared)
        .unwrap();
    assert_eq!(shared.search.handles, vec![3, OTHER, SELF]);
}

#[test]
fn usa_3b6fd0_shuffle_matches_forward_rng_consumption_and_checkpoint_digest() {
    let engine = ComThinkEngine::new(Source::new().finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    for i in 3..=8 {
        host.characters.push(character(i, (i - 1) as u16, 1));
    }
    let mut expected = (1..=8).collect::<Vec<u32>>();
    let mut random = host.random.clone();
    for i in 1..8 {
        let j = random.draw_modulo(i as u32 + 1) as usize;
        expected.swap(i, j);
    }
    engine.search(3, 0, 0, &mut host, &mut shared).unwrap();
    assert_eq!(shared.search.handles, expected);
    assert_eq!(host.random, random);
    let cloned = engine.clone();
    let mut a = Vec::new();
    let mut b = Vec::new();
    engine.fold_digest(|word| a.push(word));
    cloned.fold_digest(|word| b.push(word));
    assert_eq!(a, b);
    let cloned = shared.clone();
    a.clear();
    b.clear();
    shared.fold_digest(|word| a.push(word));
    cloned.fold_digest(|word| b.push(word));
    assert_eq!(a, b);
}

#[test]
fn usa_3dea50_null_target_succeeds_and_confusion_only_randomizes_non_null() {
    let engine = ComThinkEngine::new(Source::new().finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    host.characters[0].ailment = 2;
    let before = host.random.clone();
    engine.set_target(None, &mut host, &mut shared).unwrap();
    assert_eq!(shared.r[0].bits, 1);
    assert_eq!(host.characters[0].target, None);
    assert_eq!(host.random, before);
    engine
        .set_target(Some(host.characters[1].clone()), &mut host, &mut shared)
        .unwrap();
    assert_eq!(host.characters[0].target, Some(OTHER));
    assert_ne!(host.random, before);
    host.characters[1].ailment = 10;
    assert!(
        host.characters[1].can_think_target(true),
        "retail direct target has impossible byte-vs-0x200 comparison"
    );
    engine.search(15, 0, 0, &mut host, &mut shared).unwrap();
    assert!(
        shared.search.handles.is_empty(),
        "searcher tests the ailment mask"
    );
}

#[test]
fn usa_3d6320_weakness_uses_previous_age_owner_and_deletion_threshold_low_byte() {
    let mut engine = ComThinkEngine::new(Source::new().finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    let mut execution = Execution::new(AiBudget::default());
    host.characters[0].position = [0.0; 3];
    host.characters[1].position = [0.0, 0.0, -10.0];
    host.characters[0].hp = 30;
    host.characters[0].last_damage = Some(AiLastAdInfo {
        other: Some(SELF),
        owner: Some(OTHER),
        value: 1,
        kind: 1,
        time: 0.0,
        extra: 0,
    });
    engine.set_weak_point(1, 1, 90.0, 0.0).unwrap();
    engine
        .check_weak_points(&mut host, &mut shared, &mut execution)
        .unwrap();
    assert!(!engine.weak_points[0].active);
    engine.damage_age = 0.0;
    engine
        .check_weak_points(&mut host, &mut shared, &mut execution)
        .unwrap();
    assert!(engine.weak_points[0].active);
    assert_eq!(host.characters[0].ailment, 2);
    engine.set_weak_point(3, 0, 258.0, 0.0).unwrap();
    host.globals.deleted_by_team[0] = 2;
    engine
        .check_weak_points(&mut host, &mut shared, &mut execution)
        .unwrap();
    assert!(engine.weak_points[1].active);
    engine.set_weak_point(0, 0, 0.0, 0.0).unwrap();
    assert!(
        engine.weak_points[0].ever_triggered,
        "native clear retains ever-triggered bytes"
    );
    assert!(!engine.weak_points[0].active);
}

#[test]
fn usa_3d91a0_selector_attack_categories_and_combo_consume_native_rng() {
    // ActAttack's second operand is a nonnegative numeric value, not a target.
    let (_, shared, host, _) = run(commands(&[(0x2005, 5, vec![100, 1])]));
    assert_eq!(shared.r[0].bits, 1);
    assert!(
        host.actions
            .iter()
            .any(|(_, action)| matches!(action, AiAction::Attack { id: 41, .. }))
    );
    let mut source = Source::new();
    source.handler(0x10, commands(&[(0x000d, 1, vec![17])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut host = Host::new();
    let mut shared = ComThinkShared::default();
    assert_eq!(
        engine
            .select(&mut host, &mut shared, AiBudget::default())
            .unwrap()
            .selector,
        Some(17)
    );
    let mut expected = host.random.clone();
    expected.draw_modulo(100);
    assert!(!engine.combo_branch(&mut host).unwrap());
    assert_eq!(host.random, expected);
}

#[test]
fn usa_3df0c8_attack_result_requires_native_zero_success() {
    for result in [-1, 0, 1] {
        let mut source = Source::new();
        let offset = source.block(commands(&[(0x2005, 5, vec![100, 1])]));
        let mut engine = ComThinkEngine::new(source.finish(), SELF);
        let mut shared = ComThinkShared::default();
        let mut host = Host::new();
        host.action_result = result;
        engine
            .execute_block(offset, &mut host, &mut shared, AiBudget::default())
            .unwrap();
        assert_eq!(shared.r[0].bits, u32::from(result == 0));
    }
}

#[test]
fn unsafe_pc_unknown_opcodes_register_overflow_and_loops_produce_explicit_latched_faults() {
    let mut source = Source::new();
    let offset = source.bytes.len() as u32;
    source.block(cmd(0x1009, 1, &[offset, 1]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    let fault = engine
        .execute_block(
            offset,
            &mut host,
            &mut shared,
            AiBudget {
                max_commands: 7,
                max_call_depth: 4,
            },
        )
        .unwrap_err();
    assert_eq!(fault.kind, AiFaultKind::ExecutionBudget { limit: 7 });
    assert_eq!(fault.pc, Some(offset));
    assert_eq!(engine.fault(), Some(&fault));
    assert_eq!(
        engine.execute_block(offset, &mut host, &mut shared, AiBudget::default()),
        Err(fault)
    );
    let mut source = Source::new();
    let offset = source.block(commands(&[(0xf000, 0, vec![])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    assert_eq!(
        engine
            .execute_block(offset, &mut host, &mut shared, AiBudget::default())
            .unwrap_err()
            .kind,
        AiFaultKind::UnknownOpcode(0xf000)
    );
    let engine = ComThinkEngine::new(Source::new().finish(), SELF);
    for i in 3..=17 {
        host.characters.push(character(i, (i - 1) as u16, 1));
    }
    assert_eq!(
        engine
            .search(8, 0, 0, &mut host, &mut shared)
            .unwrap_err()
            .kind,
        AiFaultKind::RegisterBounds {
            class: 5,
            index: 16
        }
    );
}

#[test]
fn every_one_of_the_88_retail_commands_executes_its_defined_path() {
    assert_eq!(RETAIL_OPCODES.len(), 88);
    for opcode in RETAIL_OPCODES {
        let (flags, ops) = match opcode {
            0x0000..=0x0002
            | 0x0009..=0x000c
            | 0x0010..=0x0011
            | 0x0015..=0x0016
            | 0x2000
            | 0x2007..=0x2009
            | 0x2010..=0x2012
            | 0x2028
            | 0x3001..=0x3003
            | 0xe000 => (0, vec![]),
            0x0003..=0x0004 => (0, vec![0]),
            0x0005 => (5, vec![0, 0, 0]),
            0x0006 => (0, vec![0, 2]),
            0x0007..=0x0008
            | 0x000f
            | 0x0012
            | 0x0014
            | 0x200a
            | 0x200f
            | 0x2022..=0x2025
            | 0x2027
            | 0x2029..=0x202a => (1, vec![0]),
            0x000d | 0x0013 | 0x3000 => (1, vec![1]),
            0x000e => (0, vec![0, 0]),
            0x1000..=0x1006 => (1, vec![reg(0, 0), 1]),
            0x1007 => (1, vec![reg(0, 1), reg(0, 0), 0]),
            0x1008 => (0x15, vec![0, 0, 0]),
            0x1009 => (1, vec![0, 0]),
            0x100a => (1, vec![1]),
            0x100b => (5, vec![0, 0]),
            0x2001 => (0x55, vec![1, 10, 0, OTHER, 0]),
            0x2002 => (0x55, vec![1, 10, 0, 0, 0]),
            0x2003 => (0x15, vec![1, 10, 0]),
            0x2004 => (0x55, vec![1, 10, 0, 0]),
            0x2005 => (5, vec![0, OTHER]),
            0x2006 => (5, vec![0, OTHER]),
            0x200b..=0x200e | 0x2014..=0x2015 | 0x2018..=0x201a | 0x2020 | 0x202c..=0x202d => {
                (1, vec![SELF])
            }
            0x2013 => (0x15, vec![SELF, 0, 0]),
            0x2016 => (5, vec![0, SELF]),
            0x2017 => (1, vec![0]),
            0x201b..=0x201e => (1, vec![OTHER]),
            0x201f => (0x15, vec![15, 0, 0]),
            0x2021 => (0x15, vec![0, SELF, OTHER]),
            0x2026 => (0x55, vec![0, 0, 0, 0]),
            0x202b => (5, vec![1, SELF]),
            0xe001..=0xe002 => (5, vec![SELF, OTHER]),
            _ => panic!("missing fixture for {opcode:04x}"),
        };
        assert_eq!(
            Some(ops.len() as u8),
            retail_operand_count(opcode),
            "opcode {opcode:04x}"
        );
        let _ = run(commands(&[(opcode, flags, ops)]));
    }
}

#[test]
fn usa_ant_1008_step1_waits_for_first_attack_capability_not_timer() {
    use crate::combat::action::{ActionCatalog, ActionParameters, ActionState};

    // Exact instruction words at 7A0..7F8 in USA Ant1008 kind8/list1.
    // Decoded source SHA256:
    // 892c73d11d32b6ca2d940d186cd7d21db278e9406391872985bdd6140aa6fc47.
    // Preserve absolute branch addresses and the real global/state/step
    // cardinality while isolating this authored predicate from other handlers.
    let mut source = Source::new();
    source.u16(0x42, 3);
    for state in 0..3 {
        let at = 0x50 + state * 20;
        source.u16(at, 0);
        source.u16(at + 2, [4, 2, 11][state]);
        source.u32(at + 4, [0x90, 0xA0, 0xA8][state]);
        for field in [8, 12, 16] {
            source.u32(at + field, 0);
        }
    }
    let idle = source.block(cmd(0, 0, &[]));
    for at in (0x90..0xD4).step_by(4) {
        source.u32(at, idle);
    }
    source.bytes.resize(0x7A0, 0);
    let mut predicate = Vec::new();
    for (opcode, flags, operands) in [
        (0x2015, 1, vec![0xFFFF_FFFE]),
        (0x1007, 1, vec![0x00FF_0006, 0x00FF_0205, 0]),
        (0x1009, 4, vec![0x7C8, 0x00FF_0006]),
        (0, 0, vec![]),
        (0x1000, 0, vec![0x00FF_0006, 0x00FF_0101]),
        (0x1005, 1, vec![0x00FF_0006, 2]),
        (0x1009, 4, vec![0x7F0, 0x00FF_0006]),
        (0x2009, 0, vec![]),
        (2, 0, vec![]),
        (0, 0, vec![]),
    ] {
        predicate.extend(cmd(opcode, flags, &operands));
    }
    assert_eq!(predicate.len(), 0x58);
    let predicate = source.block(predicate);
    assert_eq!(predicate, 0x7A0);
    source.u32(0xAC, predicate);

    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    engine.global = 0;
    engine.state = 2;
    engine.step = 1;
    engine.n = AiRegister::float(-40.0);
    host.actions.clear();
    let mut action = ActionState::new(false, [0xFF; 5], 1);
    action.kind = 1;
    action.base_status = 1;
    host.characters[0].can_first_attack = action
        .capabilities(ActionParameters::default(), &ActionCatalog::default())
        .can_first_attack;
    let random = host.random.clone();

    for (frame, distance) in [10.0, 20.0, 1000.0].into_iter().enumerate() {
        host.characters[1].position = [distance, 0.0, 0.0];
        engine
            .process(&mut host, &mut shared, 1.0, AiBudget::default())
            .unwrap();
        assert_eq!(engine.flow(), (0, 2, 1));
        assert_eq!(shared.r[2], AiRegister::integer(0));
        assert_eq!(
            engine.timer_register(),
            AiRegister::float(-41.0 - frame as f32)
        );
        assert!(engine.fault().is_none());
        assert!(host.actions.is_empty());
    }

    // The native Ant model3 alias admits battle animation type2. This changes
    // the factual capability supplied by the host; it does not bypass a wait.
    action.animation_type = 2;
    host.characters[0].can_first_attack = action
        .capabilities(ActionParameters::default(), &ActionCatalog::default())
        .can_first_attack;
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert_eq!(engine.flow(), (0, 2, 2));
    assert_eq!(shared.r[2], AiRegister::integer(1));
    assert_eq!(engine.timer_register(), AiRegister::float(-44.0));
    assert!(host.actions.is_empty());
    assert_eq!(host.random, random);
    assert!(engine.fault().is_none());
}

/// Retail research data is intentionally external to ordinary unit fixtures.
/// Set LYCORIS_USA_AI_CORPUS to docs/combat_system/data/ai and run --ignored.
#[test]
#[ignore = "requires the explicitly supplied, read-only USA authored AI corpus"]
fn authored_usa_ai_corpus_runs_bounded_and_restores_identical_vm_state() {
    let folder = std::env::var_os("LYCORIS_USA_AI_CORPUS")
        .expect("set LYCORIS_USA_AI_CORPUS to the USA data/ai folder");
    let mut paths = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bcb"))
        .collect::<Vec<_>>();
    paths.sort();
    assert_eq!(paths.len(), 1401, "complete USA authored corpus");
    let mut failures = Vec::new();
    let mut executed = 0u64;
    for path in paths {
        let source =
            Arc::new(BcbFile::parse(&std::fs::read(&path).unwrap(), BcbLimits::default()).unwrap());
        let mut engine = ComThinkEngine::new(source, SELF);
        let mut shared = ComThinkShared::default();
        let mut host = Host::new();
        if let Err(error) = engine.initialize(&mut host, &mut shared, AiBudget::default()) {
            failures.push(format!("{} Init: {error}", path.display()));
            continue;
        }
        let mut checkpoint_engine = engine.clone();
        let mut checkpoint_shared = shared.clone();
        let mut checkpoint_host = host.clone();
        for tick in 0..120u32 {
            // The host boundary receives factual action events; these phases
            // exercise native idle, guard, damage, down and get-up scheduling.
            for current in [&mut host, &mut checkpoint_host] {
                current.globals.battle_frames = tick as f32;
                let actor = &mut current.characters[0];
                actor.status = [1, 2, 9, 10, 11][(tick / 24) as usize];
                actor.guard_chain = 1;
                actor.damage_chain = 1;
                actor.down_count = (tick % 24) as f32;
                if tick % 24 == 0 {
                    actor.last_damage = Some(AiLastAdInfo {
                        other: Some(OTHER),
                        owner: Some(OTHER),
                        value: 7,
                        kind: 1,
                        time: tick as f32,
                        extra: tick as i32,
                    });
                }
            }
            let actual = engine.process(&mut host, &mut shared, 1.0, AiBudget::default());
            let restored = checkpoint_engine.process(
                &mut checkpoint_host,
                &mut checkpoint_shared,
                1.0,
                AiBudget::default(),
            );
            assert_eq!(actual, restored, "{} restored Run {tick}", path.display());
            if let Err(error) = actual {
                failures.push(format!("{} Run {tick}: {error}", path.display()));
                break;
            }
            executed += u64::from(actual.unwrap().commands);
            assert_eq!(
                host.random,
                checkpoint_host.random,
                "{} RNG at {tick}",
                path.display()
            );
            assert_eq!(
                host.actions,
                checkpoint_host.actions,
                "{} emitted action order at {tick}",
                path.display()
            );
            let mut current = Vec::new();
            let mut restored = Vec::new();
            engine.fold_digest(|word| current.push(word));
            checkpoint_engine.fold_digest(|word| restored.push(word));
            shared.fold_digest(|word| current.push(word));
            checkpoint_shared.fold_digest(|word| restored.push(word));
            assert_eq!(
                current,
                restored,
                "{} checkpoint digest at {tick}",
                path.display()
            );
            host.actions.clear();
            checkpoint_host.actions.clear();
        }
    }
    eprintln!(
        "USA corpus executed {executed} commands across 1,401 authored files; faults {}",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} authored program failures:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn usa_action_and_tactics_classes_follow_raw_byte_readers() {
    // Consecutive raw bytes, not DWORD text. USA step1_02 SHA256:
    // ad51d759e6901c3c054f72077e154fad83a26950a1e8f3759ac5e67128c12397.
    // GetAction uses lbu at3DE3BC; ConvertTacticsID uses lb at3D9248.
    const ACTION_BYTES: [u8; 22] = [
        0x01, 0x01, 0x01, 0x06, 0x07, 0x02, 0x03, 0x05, 0x04, 0x04, 0x00, 0x00, 0x09, 0x06, 0x07,
        0x06, 0x07, 0x06, 0x09, 0x09, 0x08, 0x01,
    ];
    const TACTICS_BYTES: [u8; 31] = [
        0x00, 0x03, 0x01, 0x02, 0x04, 0x05, 0x06, 0x00, 0x07, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff,
    ];
    let mut source = Source::new();
    let action = source.block(commands(&[(0x2015, 1, vec![0xffff_fffe])]));
    let tactics = source.block(commands(&[(0x0014, 0, vec![reg(1, 0)])]));
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    for (status, byte) in ACTION_BYTES.into_iter().enumerate() {
        host.characters[0].status = status as u8;
        engine
            .execute_block(action, &mut host, &mut shared, AiBudget::default())
            .unwrap();
        assert_eq!(
            shared.r[0],
            AiRegister::integer(i32::from(byte)),
            "status{status}"
        );
        assert_eq!(
            shared.r[2],
            AiRegister::integer(i32::from(byte != 7)),
            "status{status}"
        );
    }
    for (id, byte) in TACTICS_BYTES.into_iter().enumerate() {
        engine.m[0] = AiRegister::integer(id as i32);
        engine
            .execute_block(tactics, &mut host, &mut shared, AiBudget::default())
            .unwrap();
        assert_eq!(
            shared.r[0],
            AiRegister::integer(i32::from(byte as i8)),
            "tactic{id}"
        );
    }
}

#[test]
fn usa_character12_g7_s2_waits_through_attack_approach_before_backstep() {
    use crate::combat::action::ActionState;
    // Exact USA character12 kind8/list1 bytes8D78..8DF4, G7.S2 steps7/8.
    // Decoded BCB SHA256:
    // 0c8a91c9b4c40eb1404b1b4daaed066cfe1707dbc317f6215924c519cfa89256.
    // Keep absolute branches, eight globals, and G7's seven states.
    // Other handlers are inert to isolate this recorded authored wait.
    const WAIT_AND_BACKSTEP: &[u8] = &[
        0x15, 0x20, 0x01, 0x01, 0xfe, 0xff, 0xff, 0xff, 0x07, 0x10, 0x03, 0x01, 0x06, 0x00, 0xff,
        0x00, 0x05, 0x00, 0xff, 0x00, 0x06, 0x00, 0x00, 0x00, 0x07, 0x10, 0x03, 0x01, 0x06, 0x01,
        0xff, 0x00, 0x05, 0x00, 0xff, 0x00, 0x07, 0x00, 0x00, 0x00, 0x06, 0x10, 0x02, 0x00, 0x06,
        0x00, 0xff, 0x00, 0x06, 0x01, 0xff, 0x00, 0x09, 0x10, 0x02, 0x04, 0xbc, 0x8d, 0x00, 0x00,
        0x06, 0x00, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x10, 0x02, 0x00, 0x06, 0x00, 0xff, 0x00, 0x01, 0x01, 0xff, 0x00, 0x05, 0x10,
        0x02, 0x01, 0x06, 0x00, 0xff, 0x00, 0x01, 0x00, 0x00, 0x00, 0x09, 0x10, 0x02, 0x04, 0xec,
        0x8d, 0x00, 0x00, 0x06, 0x00, 0xff, 0x00, 0x09, 0x20, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ];
    let mut source = Source::new();
    source.bytes.resize(0x200, 0);
    source.u16(10, 8);
    for global in 0..8 {
        let at = 0x40 + global * 16;
        source.u16(at, 0);
        source.u16(at + 2, if global == 7 { 7 } else { 1 });
        source.u32(at + 4, if global == 7 { 0xd4 } else { 0xc0 });
        source.u32(at + 8, 0);
        source.u32(at + 12, 0);
    }
    source.u16(0xc0, 0);
    source.u16(0xc2, 1);
    source.u32(0xc4, 0x160);
    let idle = source.block(cmd(0, 0, &[]));
    source.u32(0x160, idle);
    let mut step_table = 0x164;
    for (state, count) in [5u16, 2, 11, 2, 1, 1, 2].into_iter().enumerate() {
        let at = 0xd4 + state * 20;
        source.u16(at, 0);
        source.u16(at + 2, count);
        source.u32(at + 4, step_table as u32);
        for step in 0..usize::from(count) {
            let code = if state == 2 && step == 7 {
                0x8d78
            } else if state == 2 && step == 8 {
                0x8dc4
            } else {
                idle
            };
            source.u32(step_table + step * 4, code);
        }
        step_table += usize::from(count) * 4;
    }
    source.bytes.resize(0x8d78, 0);
    source.bytes.extend_from_slice(WAIT_AND_BACKSTEP);
    let mut engine = ComThinkEngine::new(source.finish(), SELF);
    let mut shared = ComThinkShared::default();
    let mut host = Host::new();
    engine
        .initialize(&mut host, &mut shared, AiBudget::default())
        .unwrap();
    engine.global = 7;
    engine.state = 2;
    engine.step = 7;
    engine.m[1] = AiRegister::integer(1); // captured post-attack backstep bit
    host.actions.clear();
    let mut action = ActionState::new(false, [0xff; 5], 1);
    action.kind = 1;
    action.base_status = 1;
    for phase in [1, 2, 3] {
        action.attack_phase = phase;
        host.characters[0].status = action.public_status();
        host.characters[0].can_first_attack = false;
        engine
            .process(&mut host, &mut shared, 1.0, AiBudget::default())
            .unwrap();
        assert_eq!(shared.r[0], AiRegister::integer(6));
        assert_eq!(engine.flow(), (7, 2, 7), "phase{phase}");
        assert!(
            !host
                .actions
                .iter()
                .any(|(_, action)| matches!(action, AiAction::BackStep))
        );
    }
    action.attack_phase = 0;
    host.characters[0].status = action.public_status();
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert_eq!(engine.flow(), (7, 2, 8));
    engine
        .process(&mut host, &mut shared, 1.0, AiBudget::default())
        .unwrap();
    assert_eq!(engine.flow(), (7, 2, 9));
    assert_eq!(
        host.actions
            .iter()
            .filter(|(_, action)| matches!(action, AiAction::BackStep))
            .count(),
        1
    );
}
