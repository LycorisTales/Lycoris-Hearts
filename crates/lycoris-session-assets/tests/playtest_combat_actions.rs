//! Bounded USA feature acceptance through ordinary session entry and pad input.
//! The fixture declares a saved loadout and encounter before start_field. All
//! subsequent AI, attacks, scripts, tactics and Links use production owners.
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    combat::{
        action::{attack_motion, volty_cost},
        character::BattleCharacter,
        formation::{FormationState, SLOT_FLAGS},
        parameters::BattleParameters,
        runtime::BattlePhase,
        setup::{BattleOrder, OrderFlags},
        tactics_presentation::{TacticsMode, TacticsPanel, TacticsRow, TacticsSubMode},
    },
    flags::EventFlags,
    game_state::PersistentGameState,
    pad::{CIRCLE, CROSS, DOWN, L1, Ps2PadState, SQUARE, TRIANGLE},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{
        EventAssets,
        camp_item_use::CampUsePhase,
        game_mode::{CampItemsFocus, CampPage},
    },
};
use lycoris_formats::{
    apc::ApcLimits,
    battle_sets::{BattleSetFile, BattleSetKind},
    item_parameters::ItemParameters,
};
use lycoris_session_assets::SourceAssets;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::Arc,
};

// Seek replays consume this same budget, in addition to both live branches.
const MAX_RUNS: usize = 3000;
// USA Jack action1207#7.20/2/15 waits80 frames at0x38C, then starts
// slot3/motion1 at0x3B0 and waits for it at0x7B8 before charging/ending.
// That actual clip1207#4.1/2 has HFAS duration753, so420 runs cannot finish.
const VOLTY_BREAK_RUNS: usize = 1000;
const ARENA: u16 = 241;
const FIELD: u16 = 754;
// USA OtherData2/member1: Life Song restores 50% HP for 60 Volty through
// effect4043/script2. Goblin Song27 instead filters recipients to goblins
// (ExecuteTactics396384..396394), so it cannot heal this human party.
const CURE_TACTIC: u8 = 22;
const CURE_COST: u8 = 60;
const CURE_PERCENT: u32 = 50;
const CURE_CHARACTER: u32 = 4043;
const GUARD_LINK: u8 = 4;
const CAMP_HERB: u32 = 823;

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_battle_in_script_request_uses_original_flags_and_replays_shared_rng() -> io::Result<()> {
    use lycoris_core::SessionGeneration;
    use lycoris_engine::{
        checkpoint::SessionCheckpoint,
        commands::DecodedCommand,
        fade::{FadeRequest, command_67},
        interpreter::Interpreter,
        world::{PlaybackPolicy, World, WorldHost},
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let original = assets
        .payload(true, 1, 1)?
        .ok_or_else(|| io::Error::other("original USA Battle8001/script1 is absent"))?;
    // SourceAssets returns inner Kods member0, the EVD payload. The
    // decoded archive has a separate16-byte Kods header/table envelope.
    assert_eq!(original.len(), 2140);
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&original),
        "33905ff2f4f4895e8c80dcb867f5056ea5a94156e7841cb67b0adf79600dbe14"
    );
    let instruction = lycoris_formats::evd::Instruction {
        offset: 0x2a8,
        header: u32::from_le_bytes(original[0x2a8..0x2ac].try_into().unwrap()),
        operands: &original[0x2ac..0x2b0],
    };
    let command = DecodedCommand::from_instruction(&instruction)?;
    assert_eq!(
        (command.header, command.operands.as_slice()),
        (0x8020_0167, &[0x0011_003c][..])
    );
    assert_eq!(
        command_67(&instruction, || unreachable!())?,
        Some(FadeRequest::BattleIn {
            duration: 60.0,
            flags: 0x11
        })
    );
    let mut world = World::new(build, PlaybackPolicy::default());
    world.global_visual.install_persistence_main_loop(
        assets
            .persistence_main_loop_identity()
            .ok_or_else(|| io::Error::other("USA MainLoop source qualification is absent"))?,
    )?;
    let display = world.global_visual.native_dimensions().unwrap().display;
    // Isolate the authored release request with the native lifecycle capture
    // already present. The source request itself is copied byte-for-byte.
    world.battle.presentation.set_battle_in(0x10, display)?;
    let capture = world.battle.presentation.battle_in_frame().unwrap().id;
    world.battle.presentation.capture_ready(capture);
    let payload: Arc<[u8]> = [0x0144_5645, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(original[0x2a8..0x2b0].iter().copied())
        .chain(0u32.to_le_bytes())
        .collect::<Vec<_>>()
        .into();
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    interpreter.context.build = build;
    let before = interpreter.random.clone();
    let checkpoint = SessionCheckpoint::capture(
        SessionGeneration(1),
        &interpreter,
        &world,
        "source BattleIn request",
    );
    let mut expected = BTreeMap::new();
    // Run_Blur27B2A8 sets15, then27B82C subtracts the retained
    // gfSyncCount once. Cover both the isolated zero-sync request and an
    // ordinary one-frame request, replaying each from the same checkpoint.
    for sync in [0.0f32, 1.0, 0.0, 1.0] {
        world.battle.presentation.set_sync(sync)?;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        let start = interpreter.set_prepared_script_number(
            &mut host,
            Arc::clone(&payload),
            1,
            1,
            0,
            0,
            0.0,
        )?;
        interpreter.step_process(&mut host, start.slot.unwrap())?;
        assert!(lycoris_engine::interpreter::ScriptHost::accuracy_fault(&host).is_none());
        let frame = world.battle.presentation.battle_in_frame().unwrap();
        assert_eq!((frame.id, frame.sequence, frame.state), (capture, 1, 3));
        assert_eq!(frame.display_size, display);
        assert_eq!(frame.capture_size, [640, 224]);
        assert_eq!(
            world
                .battle
                .presentation
                .battle_in
                .as_ref()
                .unwrap()
                .timer(),
            15.0 - sync
        );
        let mut two_draws = before.clone();
        two_draws.draw_float();
        two_draws.draw_float();
        assert_eq!(interpreter.random, two_draws);
        assert!(
            !world
                .diagnostics()
                .iter()
                .any(|event| event.code == "script.command.submode_unimplemented")
        );
        let mut digest = Vec::new();
        world
            .battle
            .presentation
            .fold_digest(&mut |word| digest.push(word));
        if let Some(expected) = expected.get(&sync.to_bits()) {
            assert_eq!(&(frame, digest), expected);
        } else {
            expected.insert(sync.to_bits(), (frame, digest));
        }
        checkpoint.restore(&mut interpreter, &mut world)?;
    }
    Ok(())
}

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16));
    words.extend_from_slice(operands);
}

fn order(character: u32, stand: u16, leader: bool) -> BattleOrder {
    BattleOrder {
        character,
        instance: 0,
        stand,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags(if leader { 0x10 } else { 0 }),
    }
}

// USA arena241/447#5: these are original nonempty stand records. The
// ordinary party-AI case declares nearby physical opponents at preparation;
// no live actor, AI register, damage parameter or action is overwritten.
const PARTY_AI_STANDS: [(u32, u16, u16); 2] = [(2, 165, 164), (3, 167, 168)];

fn encounter(party: bool, close_followers: bool) -> Arc<[u8]> {
    assert!(!close_followers || party);
    let mut words = vec![0x0144_5645, 0, 0];
    command(
        &mut words,
        0x16,
        0,
        &[
            u32::from(ARENA) | (1 << 16),
            0,
            0x0006_0302,
            0,
            0,
            0,
            1,
            0,
            0,
        ],
    );
    command(
        &mut words,
        0x17,
        1,
        &[1, if close_followers { 169 } else { 150 }, 0, 0x10],
    );
    if party {
        command(
            &mut words,
            0x17,
            1,
            &[2, if close_followers { 165 } else { 152 }, 0, 0],
        );
        command(
            &mut words,
            0x17,
            1,
            &[3, if close_followers { 167 } else { 153 }, 0, 0],
        );
    }
    // Every position is a nonempty original arena241 RLF stand. Separate
    // instances keep native enemies available after fresh Jack/Ridley kills
    // the first level1 Ant; no HP, accuracy or invincibility override is used.
    let enemy_stands = if close_followers {
        [151u32, 164, 168, 160, 163]
    } else {
        [151u32, 160, 161, 162, 163]
    };
    for (instance, stand) in enemy_stands.into_iter().enumerate() {
        command(
            &mut words,
            0x17,
            1,
            &[
                1008 | ((instance as u32) << 16),
                stand,
                3 << 16,
                if instance == 0 { 0x11 } else { 1 },
            ],
        );
    }
    command(&mut words, 0x0a, 6, &[]);
    command(&mut words, 0, 0, &[]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn qualify_party_attack_stands(
    assets: &mut SourceAssets,
    state: &PersistentGameState,
    tables: &lycoris_engine::combat::assets::BattleSourceTables,
) -> io::Result<()> {
    use lycoris_engine::animation_precreate::collision::CollisionRuntimeState;
    let radius = |assets: &mut SourceAssets, character: u32, model: u8| -> io::Result<f32> {
        let file = lycoris_engine::placement::character_file(character, GameBuild::Usa)
            .ok_or_else(|| io::Error::other("declared source character file is absent"))?;
        let layout = assets
            .actor_precreated_collision_layout(file.disk, Some(model))?
            .ok_or_else(|| io::Error::other("declared source collision layout is absent"))?;
        let radius = CollisionRuntimeState::from_layout((*layout).clone())?.move_collision_radius();
        assert!(radius.is_finite() && radius > 0.0);
        Ok(radius)
    };
    let enemy_radius = radius(assets, 1008, 3)?;
    let algorithms = assets
        .prepare_battle_algorithms(&[2, 3])?
        .ok_or_else(|| io::Error::other("declared follower BCB files are absent"))?;
    // The later real Guard Link must gather this same party. Its original
    // leader stand169 is adjacent to both followers and is not an enemy
    // stand; the ordinary melee/equipment fixtures retain stand150.
    let leader = assets
        .map_stand_position(u32::from(ARENA), 169)?
        .ok_or_else(|| io::Error::other("declared party leader stand is absent"))?;
    assert!(!leader.empty);
    for (character, own_stand, enemy_stand) in PARTY_AI_STANDS {
        let person = state.people.get(character).unwrap();
        let parameters =
            BattleParameters::initialize(order(character, own_stand, false), Some(person), tables)?;
        let mut model = person.armor_model();
        let next = model.wrapping_add(1);
        if assets
            .character_file_span(character as u16, 0, u16::from(next))?
            .is_some()
        {
            model = next;
        }
        let odd = if model & 1 == 0 {
            model.wrapping_sub(1)
        } else {
            model
        };
        let group = tables
            .attack(character as u16, [0, odd, parameters.weapon_class])
            .ok_or_else(|| io::Error::other("declared follower source APC group is absent"))?;
        assert_eq!(group.combo_chain[0], 0);
        let set = group.set(25).unwrap();
        assert_eq!(
            set.attack_class, 0,
            "the source opportunity must be physical"
        );
        let attack = set.parameters().first().unwrap();
        assert_eq!(
            attack.flags & 4,
            0,
            "these source attacks add no weapon extent"
        );
        let own = assets
            .map_stand_position(u32::from(ARENA), u32::from(own_stand))?
            .unwrap();
        let enemy = assets
            .map_stand_position(u32::from(ARENA), u32::from(enemy_stand))?
            .unwrap();
        assert!(!own.empty && !enemy.empty);
        let leader_distance =
            (own.authored[0] - leader.authored[0]).hypot(own.authored[2] - leader.authored[2]);
        assert!(leader_distance > 0.0 && leader_distance < 300.0);
        let dx = enemy.authored[0] - own.authored[0];
        let dz = enemy.authored[2] - own.authored[2];
        let centres = dx.hypot(dz);
        let gap = centres - radius(assets, character, model)? - enemy_radius;
        // Independently compare the RLF positions/radii with the immutable
        // APC parameter. No live collision query or action-return predicate
        // participates in this opportunity assertion.
        assert!(gap > 0.0 && gap < f32::from(attack.reach));
        let facing = (dx.atan2(dz) - own.rotation[1] + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        let angle = f32::from(attack.angle_degrees).to_radians();
        assert!(
            facing.abs() < angle,
            "the authored target starts inside the APC facing cone"
        );
        // This selection cone is wider than Action's strict5-degree cast/
        // strike gate (USA39885C..39886C). The original nearby idle branch
        // can enter a >=60-frame guard interval that faces the current
        // target: Ridley G8.S6 (219C/21A4), Ganz G7.S6 (1CD0/1CD8).
        // Qualify both that authored handler and the immutable RCAD+0C
        // speed. SetSpeedLimit(-1) reads it at29DD28;29F370..398 advances
        // the angular controller by speed*sync. The live AI must choose
        // and execute its turn; the fixture never arms that controller.
        let global = if character == 2 { 8 } else { 7 };
        // Original USA kind8 has no selector0 for either follower. Native
        // _LoadStart(0) falls back to the authored list1 (USA3A1850).
        assert!(!algorithms.contains_key(&(character as u16, 0)));
        let bcb = algorithms
            .get(&(character as u16, 1))
            .ok_or_else(|| io::Error::other("declared follower algorithm1 is absent"))?;
        let guard_pc = bcb.globals()[global].states()[6].on_enter.unwrap();
        let guard = bcb.instruction(guard_pc)?;
        assert_eq!(
            (guard.opcode, guard.flags, guard.operand(0)?),
            (0x200f, 1, 1)
        );
        let turn = bcb.instruction(guard.next)?;
        assert_eq!(
            (turn.opcode, turn.flags, turn.operand(0)?, turn.operand(1)?),
            (0x2006, 7, 0, (-3i32) as u32)
        );
        let file = lycoris_engine::placement::character_file(character, GameBuild::Usa).unwrap();
        let speed = assets
            .look_facts_for(file.disk, Some(model))?
            .and_then(|facts| facts.default_rotation_speed)
            .ok_or_else(|| io::Error::other("declared follower RCAD rotation speed is absent"))?;
        assert!(speed.is_finite() && speed > 0.0);
        let turn_runs = ((facing.abs() - f32::from_bits(0x3db2_b8c2)).max(0.0) / speed).ceil();
        assert!(
            turn_runs < 60.0,
            "the source guard interval must allow strict5-degree facing"
        );
        eprintln!(
            "source party{character} stands{own_stand}/{enemy_stand}: centres={centres} gap={gap} reach={} facing={facing} angle={angle}",
            attack.reach
        );
    }
    Ok(())
}

fn saved_bits(state: &mut PersistentGameState, base: u32, width: u32, value: u32) {
    for bit in 0..width {
        state.set_config_event_flag(base + bit, value & (1 << bit) != 0);
    }
}

#[derive(Default)]
struct Evidence {
    motions: BTreeSet<(u32, u32)>,
    normal_attacks: BTreeSet<u8>,
    hero_hit: bool,
    ai_flows: BTreeMap<u32, BTreeSet<(u16, u16, u16)>>,
    ai_elapsed: BTreeMap<u32, f32>,
    follower_attacks: BTreeSet<u32>,
    follower_trace: BTreeMap<u32, Vec<(String, String)>>,
    requested_cure: bool,
    cure_targets: BTreeSet<u32>,
    pause_values: Vec<f32>,
}

#[derive(Clone)]
struct EquipmentLoadout {
    initial_weapon: u16,
    initial_index: u32,
    replacement_weapon: u16,
    replacement_index: u32,
    source_items: Arc<[u8]>,
}

struct FeatureSession {
    session: PlaybackSession,
    pad: Ps2PadState,
    runs: usize,
    evidence: Evidence,
    break_script: u32,
    weapon_class: u8,
    formation_button: u16,
    wounded_hp: u32,
    equipment: Option<EquipmentLoadout>,
}

impl FeatureSession {
    fn start(party: bool) -> io::Result<Self> {
        Self::start_with_camp_items(party, false)
    }

    fn start_party_ai() -> io::Result<Self> {
        Self::start_with_saved_loadout(true, false, false, true)
    }

    fn start_with_camp_items(party: bool, camp_items: bool) -> io::Result<Self> {
        Self::start_with_saved_loadout(party, camp_items, false, false)
    }

    fn start_with_equipment() -> io::Result<Self> {
        Self::start_with_saved_loadout(false, false, true, false)
    }

    fn start_with_saved_loadout(
        party: bool,
        camp_items: bool,
        spare_weapon: bool,
        close_followers: bool,
    ) -> io::Result<Self> {
        let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
        let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
        assert_eq!(build, GameBuild::Usa);
        let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
        assert!(report.finished);
        let tables = assets
            .prepare_battle_tables()?
            .ok_or_else(|| io::Error::other("USA combat tables absent"))?;
        if close_followers {
            qualify_party_attack_stands(&mut assets, &seed.ready_mut().unwrap().state, &tables)?;
        }
        for stand in [150, 151, 152, 153, 160, 161, 162, 163] {
            let pose = assets
                .map_stand_position(u32::from(ARENA), stand)?
                .ok_or_else(|| io::Error::other(format!("original arena stand{stand} absent")))?;
            assert!(
                !pose.empty,
                "feature encounter must use an authored nonempty stand"
            );
        }
        let ready = seed.ready_mut().unwrap();
        assert_eq!(ready.entry.active_map, Some(u32::from(FIELD)));
        let state = &mut ready.state;
        state.config.set_current_character(1);
        state.config.set_party(if party {
            [1, 2, 3, 0, 0]
        } else {
            [1, 0, 0, 0, 0]
        });
        state.config.set_field_map_and_stand(FIELD, 0);
        state.config.set_startup_script(500, 1);
        if camp_items {
            assert!(party, "Camp recovery targets the declared wounded Ridley");
            let items = ItemParameters::parse(&ready.resources.item_parameters, 1024)?;
            let herb = items.record(CAMP_HERB)?;
            assert_eq!(herb.kind(), 7);
            assert_eq!(herb.special_effect(), 0x9016);
            assert_eq!(herb.effect_parameter(), 90);
            assert_eq!((herb.bytes()[0x15] >> 3) & 7, 2);
            assert_ne!(herb.bytes()[0x15] & 0x40, 0);
            let inventory = &mut state.people.get_mut(1).unwrap().inventory;
            let delta = 2 - inventory.one_item_num(&items, CAMP_HERB)? as i32;
            if delta != 0 {
                assert_eq!(inventory.set_possession_item(&items, CAMP_HERB, delta)?, 0);
            }
            assert_eq!(inventory.one_item_num(&items, CAMP_HERB)?, 2);
            // Native Camp tag2 uses flag441/442. Declare an unlocked saved
            // Items page before session entry; no menu state is forced later.
            state.set_config_event_flag(441, false);
            state.set_config_event_flag(442, false);
        }
        let jack = BattleParameters::initialize(
            order(1, if close_followers { 169 } else { 150 }, true),
            state.people.get(1),
            &tables,
        )?;
        let weapon_class = jack.weapon_class;
        assert!(
            (1..=4).contains(&weapon_class),
            "fresh title must supply a native Jack weapon"
        );
        let equipment = if spare_weapon {
            // The fixture declares its extra possession before start_field.
            // Choose an authored plain weapon of the SAME class, so this
            // acceptance isolates SetEquipment from Tec/APC group changes.
            let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
            let initial_weapon =
                jack.equipment[0].ok_or_else(|| io::Error::other("fresh Jack weapon is absent"))?;
            assert_eq!(items.record(u32::from(initial_weapon))?.special_effect(), 0);
            let mut replacement_weapon = None;
            for item in 1..tables.item_parameters.len() / 28 {
                let row = items.record(item as u32)?;
                let packed = u32::from_le_bytes(row.bytes()[0x18..0x1c].try_into().unwrap());
                if row.kind() == 1
                    && row.equippable()
                    && row.modeling_value() != 0
                    && row.special_effect() == 0
                    && ((packed >> 7) & 15) as u8 == weapon_class
                    && ((packed >> 11) & 255) as u8 > jack.equipment_stats.weapon_attack
                {
                    replacement_weapon = Some(item as u16);
                    break;
                }
            }
            let replacement_weapon = replacement_weapon
                .ok_or_else(|| io::Error::other("authored stronger plain weapon is absent"))?;
            let inventory = &mut state.people.get_mut(1).unwrap().inventory;
            let initial_index = inventory.search(u32::from(initial_weapon), 0).unwrap().0 as u32;
            if inventory.search(u32::from(replacement_weapon), 0).is_none() {
                assert_eq!(
                    inventory.set_possession_item(&items, u32::from(replacement_weapon), 1)?,
                    0
                );
            }
            let replacement_index = inventory
                .search(u32::from(replacement_weapon), 0)
                .unwrap()
                .0 as u32;
            assert!(!inventory.get(replacement_index).unwrap().equipped());
            // Status and equipment are declared unlocked saved menu state,
            // before any scene or menu process exists.
            for flag in [439, 440, 530] {
                state.set_config_event_flag(flag, false);
            }
            Some(EquipmentLoadout {
                initial_weapon,
                initial_index,
                replacement_weapon,
                replacement_index,
                source_items: tables.item_parameters.clone(),
            })
        } else {
            None
        };
        let model = state.people.get(1).unwrap().armor_model();
        let group = tables
            .attack(
                1,
                [
                    0,
                    if model & 1 == 0 {
                        model.wrapping_sub(1)
                    } else {
                        model
                    },
                    weapon_class,
                ],
            )
            .ok_or_else(|| io::Error::other("fresh Jack source APC group absent"))?;
        for index in [0, 1, 10] {
            assert!(
                group.set(u16::from(attack_motion(index))).is_some(),
                "declared combo/Volty must exist in the actual APC"
            );
        }
        let break_script = u32::from(
            group
                .set(12)
                .ok_or_else(|| io::Error::other("actual Break APC set12 absent"))?
                .value_0a,
        );
        assert_ne!(break_script, 0);
        // A saved combo selection uses the source's four-bit flag bases.
        // Indices0/1 are the actual APC25/26, followed by native FF sentinels.
        for (base, index) in tables.hero_combo_presets[usize::from(weapon_class - 1)]
            .into_iter()
            .zip([0, 1, 15, 15, 15])
        {
            if base != 0 {
                saved_bits(state, u32::from(base), 4, index);
            }
        }
        state.config.set_weapon_skill_points(
            weapon_class,
            u32::from(tables.hero_weapon_thresholds[usize::from(weapon_class - 1)][10]),
        );
        state.set_config_event_flag(0x20a + u32::from(weapon_class), true);
        state.people.get_mut(1).unwrap().prefix_mut()[0x24] = 100;
        let mut wounded_hp = 0;
        let masks = &tables.battle_window_descriptors;
        let formation_button = u16::try_from(u32::from_le_bytes(
            masks
                .get(0x108..0x10c)
                .ok_or_else(|| io::Error::other("USA quick-menu masks absent"))?
                .try_into()
                .unwrap(),
        ))
        .map_err(io::Error::other)?;
        assert_eq!(formation_button.count_ones(), 1);
        if party {
            let tactics = BattleSetFile::parse(
                &tables.tactics,
                BattleSetKind::Tactics,
                ApcLimits::default(),
            )?;
            let metadata = tactics.tactics_metadata(u16::from(CURE_TACTIC)).unwrap();
            assert_eq!(
                (
                    metadata.cost,
                    metadata.value_11,
                    metadata.value_12,
                    metadata.lifetime_seconds
                ),
                (CURE_COST, 1, 0, 0)
            );
            let set = tactics.set(u16::from(CURE_TACTIC)).unwrap();
            assert_eq!((u32::from(set.value_08), set.value_0a), (CURE_CHARACTER, 2));
            assert!(set.parameters().iter().any(|p| {
                p.add_effects
                    .iter()
                    .any(|e| e.id & 0xfff == 0x17 && e.value == CURE_PERCENT)
            }));
            for (character, stand) in [
                (2u32, if close_followers { 165 } else { 152 }),
                (3, if close_followers { 167 } else { 153 }),
            ] {
                let parameter = BattleParameters::initialize(
                    order(character, stand, false),
                    state.people.get(character),
                    &tables,
                )?;
                let source = tables.attacks[character as usize].as_ref().unwrap();
                assert!(
                    source
                        .value_0c
                        .is_some_and(|mask| mask & (1 << CURE_TACTIC) != 0)
                );
                assert_eq!(
                    u32::from(metadata.runtime_flags()) & (1 << (parameter.life[0x74] & 31)),
                    0,
                    "source tactic type mask must permit the actual party record"
                );
                state.people.get_mut(character).unwrap().prefix_mut()[0x24] = 100;
                if character == 2 {
                    wounded_hp = parameter.hp_max() / 2;
                    state.people.get_mut(character).unwrap().prefix_mut()[..4]
                        .copy_from_slice(&(wounded_hp as i32).to_le_bytes());
                }
            }
            state.set_config_event_flag(0x13f, true);
            for id in 9..=30 {
                state.set_config_event_flag(0x3b6 + id, id == u32::from(CURE_TACTIC));
            }
            state.set_config_event_flag(0x6a3 + u32::from(GUARD_LINK), true);
            saved_bits(state, 0x6b3, 8, u32::from(GUARD_LINK));
            for (party_index, base) in SLOT_FLAGS[usize::from(GUARD_LINK - 1)]
                .into_iter()
                .enumerate()
            {
                saved_bits(
                    state,
                    base,
                    3,
                    if party_index < 3 {
                        party_index as u32
                    } else {
                        4
                    },
                );
            }
        }
        let mut prepared = PreparedEvent::discover_with_files(
            PreparedIdentity {
                source_revision: revision,
                build,
                semantic_version: env!("CARGO_PKG_VERSION"),
                layout_version: LAYOUT_VERSION,
            },
            EventEntry {
                file: 500,
                script: 1,
                mode: 1,
                schedule_percent: 0.0,
            },
            encounter(party, close_followers),
            DiscoveryLimits::default(),
            |entry| match (entry.map, entry.mode) {
                (Some(map), 3) => assets.map_script(map, entry.script),
                (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
                _ => Ok(None),
            },
        )?;
        prepared.add_map_dependency(u32::from(ARENA));
        prepared.add_map_dependency(u32::from(FIELD));
        assets.prepare_script_resource_metadata()?;
        assets.prewarm(&prepared.dependencies, || false)?;
        let mut options = SessionOptions::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(17),
        );
        options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Strict;
        options.policy.preload_trigger_map = false;
        options.policy.message_auto_advance = true;
        options.policy.window_auto_confirm = Some(30);
        options.checkpoints.interval = 60;
        let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
        assert!(
            session.world().global_visual.source_qualified_host_aa(),
            "ordinary SourceAssets startup must qualify progressive host AA"
        );
        Ok(Self {
            session,
            pad: Ps2PadState::default(),
            runs: 0,
            evidence: Evidence::default(),
            break_script,
            weapon_class,
            formation_button,
            wounded_hp,
            equipment,
        })
    }

    fn character(&self, number: u32) -> Option<&BattleCharacter> {
        self.session
            .world()
            .battle
            .characters
            .iter()
            .find(|c| c.order.character == number && c.order.instance == 0)
    }

    fn hero(&self) -> io::Result<&BattleCharacter> {
        self.character(1)
            .ok_or_else(|| io::Error::other("native feature hero absent"))
    }

    fn phase(&self) -> Option<BattlePhase> {
        self.session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase())
    }

    fn camp_herbs(&self) -> u32 {
        self.session
            .world()
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory
            .entries()
            .filter(|entry| u32::from(entry.item()) == CAMP_HERB)
            .map(|entry| u32::from(entry.quantity()))
            .sum()
    }

    fn camp_ready(&self) -> bool {
        let world = self.session.world();
        let menu = &world.game_mode.menu;
        self.phase() == Some(BattlePhase::CampLoop)
            && world.battle.scene_mode == 3
            && world.application.task_readiness(3) == 4
            && menu.active
            && menu.page == CampPage::Top
            && menu.entry_clock() >= 19.0
            && !menu.native_cursor.moving()
    }

    fn snapshot(&self) -> String {
        let actors = self
            .session
            .world()
            .battle
            .characters
            .iter()
            .filter(|c| !c.effect)
            .map(|c| {
                let plugin = self.session.world().battle.plugins.get(&c.actor);
                (
                    c.order.character,
                    c.order.instance,
                    c.hp,
                    c.hp_max,
                    c.volty.value,
                    c.action.kind,
                    c.action.attack_phase,
                    c.action.attack_index,
                    c.attack_serial,
                    plugin.map(|p| p.ids[0]),
                    plugin.and_then(|p| p.ai.as_ref().map(|a| a.flow())),
                )
            })
            .collect::<Vec<_>>();
        format!(
            "tick={} Runs={} phase={:?} scene={} task3/4={}/{} Camp={:?}/{:?}/{:?} actors={actors:?}",
            self.session.tick().0,
            self.runs,
            self.phase(),
            self.session.world().battle.scene_mode,
            self.session.world().application.task_readiness(3),
            self.session.world().application.task_readiness(4),
            self.session.world().game_mode.menu.page,
            self.session.world().game_mode.menu.items_focus,
            self.session
                .world()
                .game_mode
                .menu
                .items_use
                .as_ref()
                .map(|use_| use_.phase),
        )
    }

    fn follower_attack_snapshot(&self, number: u32) -> String {
        let world = self.session.world();
        let Some(c) = self.character(number) else {
            return format!("tick={} party{number} absent", self.session.tick().0);
        };
        let Some(p) = world.battle.plugins.get(&c.actor) else {
            return format!(
                "tick={} party{number} plugins absent",
                self.session.tick().0
            );
        };
        let radius = |id| {
            world
                .actors
                .get(id)
                .filter(|a| a.collision_present)
                .map(|a| a.animation.collision_fields.move_collision_radius())
        };
        let target = c.target.and_then(|id| world.battle.character(id));
        let target_details = target.map(|t| {
            let dx = t.position[0] - c.position[0];
            let dz = t.position[2] - c.position[2];
            (
                (t.order.character, t.order.instance),
                t.attach_status,
                t.hp,
                t.position,
                t.yaw,
                t.action.public_status(),
                t.action.attack_phase,
                t.attack_serial,
                t.airborne,
                radius(t.actor),
                radius(c.actor)
                    .zip(radius(t.actor))
                    .map(|(a, b)| (dx * dx + dz * dz).sqrt() - a - b),
            )
        });
        let source_attack = world
            .battle
            .tables
            .as_ref()
            .and_then(|tables| tables.attack(p.attack_slot, p.attack_keys))
            .and_then(|group| group.set(u16::from(attack_motion(c.action.combo[0]))))
            .and_then(|set| {
                set.parameter(0).map(|parameter| {
                    lycoris_engine::combat::collision::RuntimeAttack::from_apc(set, parameter).map(
                        |a| {
                            (
                                a.damage.attack_class,
                                a.target_filter,
                                a.stop_range,
                                a.reach,
                                a.attack_angle,
                                a.damage.flags,
                            )
                        },
                    )
                })
            });
        let actor = world.actors.get(c.actor);
        let registers = p.ai.as_ref().map(|ai| {
            (
                std::array::from_fn::<_, 4, _>(|i| ai.register_m(i)),
                ai.timer_register().as_float(),
            )
        });
        format!(
            "tick={} party{number} flow={:?} M/N={registers:?} pos={:?} yaw={} radius={:?} model={:?} animtype={} control={:x} status={} kind={} phase={} index={} serial={} target={:?} attack_target={:?} target_facts={target_details:?} can={:?} combo={:?} accept={} prohibit={} locked={} priority={:?} attr={:x} not_move={} motion={:?} request={:?} approach={:?} detour={}/{} rotation={} APC={}/{:?} select={:?} first_AP=(class,filter,stop,reach,angle,flags){source_attack:?} RTA={:?}",
            self.session.tick().0,
            p.ai.as_ref().map(|ai| ai.flow()),
            c.position,
            c.yaw,
            radius(c.actor),
            actor.and_then(|a| a.modelling_selector),
            c.action.animation_type,
            p.ids[0],
            c.action.public_status(),
            c.action.kind,
            c.action.attack_phase,
            c.action.attack_index,
            c.attack_serial,
            c.target,
            c.action.attack_target,
            c.action.capabilities(c.action_parameters(), &p.catalog),
            c.action.combo,
            c.action.combo_accept,
            c.action.prohibit_attack,
            c.action.motion_locked,
            c.action.priority_floor,
            c.action.motion_attribute,
            c.action.attack_not_move,
            actor.and_then(|a| a.anim.running()).map(|m| m.index),
            p.movement.request,
            p.approach_result,
            p.movement.detour_count,
            c.action.detour_time,
            p.direction_difference,
            p.attack_slot,
            p.attack_keys,
            p.ai_aux.attack_select,
            actor.map(|a| a
                .animation
                .collision_fields
                .volumes()
                .iter()
                .take(4)
                .collect::<Vec<_>>()),
        )
    }

    fn step(&mut self, buttons: u16) -> io::Result<()> {
        if self.runs >= MAX_RUNS {
            return Err(io::Error::other(format!(
                "feature budget exhausted: {}",
                self.snapshot()
            )));
        }
        if let Some(frame) = self
            .session
            .world()
            .battle
            .presentation
            .battle_in_frame()
            .filter(|frame| frame.capture_pending)
        {
            self.session.set_battle_capture_ready(frame.id);
        }
        if let Some(frame) = self
            .session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            self.session.set_dissolve_capture_ready(frame.id);
        }
        self.pad.sample(true, buttons, [128; 4], [0; 12]);
        self.session.set_pad_state(self.pad);
        self.session
            .run()
            .map_err(|error| io::Error::other(format!("{}: {error}", self.snapshot())))?;
        self.runs += 1;
        if let Some(fault) = self.session.accuracy_stop() {
            return Err(io::Error::other(format!("{}: {fault:?}", self.snapshot())));
        }
        super::playtest_combat::verify_combat_diagnostics(&self.session)?;
        self.observe();
        if self.runs % 120 == 0 {
            eprintln!("feature {}", self.snapshot());
        }
        Ok(())
    }

    fn observe(&mut self) {
        let world = self.session.world();
        let hero = world
            .battle
            .characters
            .iter()
            .find(|c| c.order.character == 1 && c.order.instance == 0)
            .map(|c| c.actor);
        for character in &world.battle.characters {
            if character.order.character == CURE_CHARACTER
                && world
                    .battle
                    .plugins
                    .get(&character.actor)
                    .is_some_and(|plugin| plugin.tactics_attack_id == Some(u32::from(CURE_TACTIC)))
                && let Some(target) = character.target.and_then(|id| world.battle.character(id))
            {
                self.evidence.cure_targets.insert(target.order.character);
            }
            if let Some(motion) = world
                .actors
                .get(character.actor)
                .and_then(|actor| actor.anim.running())
            {
                self.evidence
                    .motions
                    .insert((character.order.character, motion.index));
            }
            if character.order.character == 1 {
                if character.action.kind == 4 && character.action.attack_index < 10 {
                    self.evidence
                        .normal_attacks
                        .insert(character.action.attack_index);
                }
                self.evidence.requested_cure |= character
                    .action
                    .tactic
                    .is_some_and(|tactic| tactic.id == CURE_TACTIC);
            }
            self.evidence.hero_hit |= character.team == 1
                && character.last_damage.is_some_and(|hit| {
                    hit.damage != 0 && (Some(hit.other) == hero || hit.owner == hero)
                });
            if matches!(character.order.character, 2 | 3) {
                if character.attack_serial != 0 {
                    self.evidence
                        .follower_attacks
                        .insert(character.order.character);
                }
                if let Some(ai) = world
                    .battle
                    .plugins
                    .get(&character.actor)
                    .filter(|p| p.ids[0] == 0x102)
                    .and_then(|p| p.ai.as_ref())
                {
                    if ai.initialized() {
                        self.evidence
                            .ai_flows
                            .entry(character.order.character)
                            .or_default()
                            .insert(ai.flow());
                    }
                    self.evidence
                        .ai_elapsed
                        .entry(character.order.character)
                        .and_modify(|time| *time = time.max(ai.elapsed_frames()))
                        .or_insert(ai.elapsed_frames());
                }
            }
        }
        if let Some(pause) = &world.battle.progression.formation_pause {
            self.evidence.pause_values.push(pause.remaining);
        }
        // Keep native flow/action transitions and periodic geometry samples.
        // The bounded evidence reads retained facts only: it must not invoke
        // selectors, draw RNG, or change the controls under investigation.
        for number in [2, 3] {
            let Some(c) = self.character(number) else {
                continue;
            };
            let Some(p) = world.battle.plugins.get(&c.actor) else {
                continue;
            };
            let key = format!(
                "{:?}/{}/{}/{}/{}/{:?}/{:?}/{:?}",
                p.ai.as_ref().map(|ai| ai.flow()),
                c.action.public_status(),
                c.action.kind,
                c.action.attack_phase,
                c.action.attack_index,
                c.target,
                c.action.attack_target,
                p.approach_result
            );
            if self.runs % 16 == 0
                || self
                    .evidence
                    .follower_trace
                    .get(&number)
                    .and_then(|trace| trace.last())
                    .is_none_or(|(last, _)| *last != key)
            {
                let snapshot = self.follower_attack_snapshot(number);
                let trace = self.evidence.follower_trace.entry(number).or_default();
                if trace.len() == 64 {
                    trace.remove(0);
                }
                trace.push((key, snapshot));
            }
        }
    }

    fn wait(
        &mut self,
        name: &str,
        limit: usize,
        mut ready: impl FnMut(&Self) -> bool,
    ) -> io::Result<()> {
        for _ in 0..limit {
            if ready(self) {
                return Ok(());
            }
            self.step(0)?;
        }
        if ready(self) {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{name} did not occur: {}",
                self.snapshot()
            )))
        }
    }

    fn enter_control(&mut self, party: bool) -> io::Result<()> {
        self.wait("native battle control", 360, |h| {
            h.phase() == Some(BattlePhase::BattleLoop)
                && h.character(1).is_some_and(|hero| {
                    hero.attach_status == 4
                        && hero.action.public_status() == 1
                        && h.session
                            .world()
                            .battle
                            .plugins
                            .get(&hero.actor)
                            .is_some_and(|p| p.ids[0] == 0x101)
                })
                && (!party
                    || [2, 3].into_iter().all(|number| {
                        h.character(number).is_some_and(|c| {
                            c.attach_status == 4
                                && h.session
                                    .world()
                                    .battle
                                    .plugins
                                    .get(&c.actor)
                                    .is_some_and(|p| p.ids[0] == 0x102)
                        })
                    }))
        })?;
        assert_eq!(self.hero()?.action.combo, [0, 1, 0xff, 0xff, 0xff]);
        assert_eq!(
            self.hero()?.volty.value,
            100,
            "saved full gauge must survive ordinary parameter attachment"
        );
        let source = &self.session.world().battle.plugins[&self.hero()?.actor].catalog;
        for motion in [8, 10, 25, 26, 75] {
            assert!(
                source.motions.contains(&motion),
                "required actual source motion{motion} absent"
            );
        }
        eprintln!(
            "feature control weapon{} Break script{}: {}",
            self.weapon_class,
            self.break_script,
            self.snapshot()
        );
        Ok(())
    }

    fn seek_branch(&mut self, tick: Tick, digest: &str, pad: Ps2PadState) -> io::Result<()> {
        let replay = self.session.seek(tick, |_| false)?;
        self.runs += replay.replayed as usize;
        assert!(self.runs < MAX_RUNS);
        assert_eq!(
            replay.digest, digest,
            "actual checkpoint must restore the pre-debit branch exactly"
        );
        self.pad = pad;
        assert_eq!(self.hero()?.volty.value, 100);
        Ok(())
    }
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; bounded native feature session"]
fn usa_pad_guard_backstep_combo_and_checkpoint_volty_attack_and_break() -> io::Result<()> {
    let mut h = FeatureSession::start(false)?;
    h.enter_control(false)?;
    for _ in 0..7 {
        h.step(CROSS)?;
    }
    assert!(
        h.evidence.motions.contains(&(1, 8)),
        "CROSS never started the real Guard motion"
    );
    for _ in 0..2 {
        h.step(0)?;
    }
    for _ in 0..3 {
        h.step(CROSS)?;
    }
    assert!(
        h.evidence.motions.contains(&(1, 10)),
        "released/repressed CROSS within18 frames never started BackStep"
    );
    h.wait("backstep completion", 80, |h| {
        h.hero().is_ok_and(|hero| hero.action.public_status() == 1)
    })?;
    for frame in 0..180 {
        h.step(if frame % 4 == 0 { CIRCLE } else { 0 })?;
        if h.evidence.normal_attacks.contains(&0)
            && h.evidence.normal_attacks.contains(&1)
            && h.evidence.hero_hit
        {
            break;
        }
    }
    assert!(
        h.evidence.motions.contains(&(1, 25)) && h.evidence.motions.contains(&(1, 26)),
        "native combo did not execute both source-selected attacks: {:?}",
        h.evidence.normal_attacks
    );
    assert!(
        h.evidence.hero_hit,
        "ordinary combo never reached native enemy damage"
    );
    let mut idle_predicates_logged = false;
    h.wait("native Break input admission with a live target", 90, |h| {
        h.hero().is_ok_and(|hero| {
            if hero.action.public_status() == 1 && !idle_predicates_logged {
                let plugin = &h.session.world().battle.plugins[&hero.actor];
                eprintln!("feature first Idle Break predicates tick={:?} can_first={} can_break={} attributes={:x} cooldown={} pause={:x} mask={:?} target={:?} animation_type={} priority={:?} interrupt={:?} freeze={:x}", h.session.tick(), hero.action.capabilities(hero.action_parameters(), &plugin.catalog).can_first_attack, hero.action.can_volty_break(), hero.action.motion_attribute, hero.action.volty_cooldown, h.session.world().in_game_pause.last_mask, plugin.pad.as_ref().map(|pad| pad.disable_mask), hero.target, hero.action.animation_type, hero.action.priority_floor, hero.action.interrupt_kind_override, hero.action.freeze_flags);
                idle_predicates_logged = true;
            }
            hero.action.public_status() == 1
                && hero.action.can_volty_break()
                && !hero.action.formation_member
                && lycoris_engine::combat::action::ailment_can_attack(hero.ailment)
                && h.session.world().in_game_pause.last_mask == 0
                && h.session.world().battle.plugins.get(&hero.actor).is_some_and(|plugin| {
                    hero.action.capabilities(hero.action_parameters(), &plugin.catalog).can_first_attack
                        && plugin.pad.as_ref().is_some_and(|pad| pad.disable_mask & 4 == 0)
                })
                && hero
                    .target
                    .and_then(|id| h.session.world().battle.character(id))
                    .is_some_and(|target| target.live() && !target.effect)
        })
    })?;
    let before = h.session.tick();
    let digest = h.session.last_digest().to_owned();
    let pad = h.pad;
    assert_eq!(h.hero()?.volty.value, 100);
    eprintln!(
        "feature Break checkpoint tick={:?} motion_attributes={:x} cooldown={} animation_type={} priority={:?} interrupt={:?} freeze={:x} pad={:?}",
        h.session.tick(),
        h.hero()?.action.motion_attribute,
        h.hero()?.action.volty_cooldown,
        h.hero()?.action.animation_type,
        h.hero()?.action.priority_floor,
        h.hero()?.action.interrupt_kind_override,
        h.hero()?.action.freeze_flags,
        h.session.world().battle.plugins[&h.hero()?.actor].pad
    );
    let mut ordinary = false;
    let mut paid_ordinary = false;
    for frame in 0..330 {
        h.step(if frame < 7 { SQUARE } else { 0 })?;
        let hero = h.hero()?;
        ordinary |= hero.action.kind == 4
            && hero.action.attack_index == 10
            && h.session
                .world()
                .actors
                .get(hero.actor)
                .and_then(|actor| actor.anim.running())
                .is_some_and(|motion| motion.index == 75);
        paid_ordinary |= hero.volty.value < 100;
        if ordinary && paid_ordinary && hero.action.public_status() == 1 {
            break;
        }
    }
    assert!(
        ordinary && paid_ordinary,
        "SQUARE did not execute/debit the actual Volty attack: {}",
        h.snapshot()
    );
    h.seek_branch(before, &digest, pad)?;
    let branch_tick = h.session.tick().0;
    let mut loop_seen = false;
    let mut script_seen = false;
    let mut audio7a_seen = false;
    let mut paid_break = false;
    let mut ended = false;
    for frame in 0..VOLTY_BREAK_RUNS {
        h.step(if frame < 2 { SQUARE | CROSS } else { 0 })?;
        if frame < 2 {
            eprintln!(
                "feature Break chord frame={frame} pending={:?} mask={:x} target={:?} can_first={} can_break={} pressed={:x} held={:x}",
                h.session
                    .world()
                    .battle
                    .runtime
                    .as_ref()
                    .and_then(|runtime| runtime.pending_volty()),
                h.session.world().in_game_pause.last_mask,
                h.hero()?.target,
                h.hero()?
                    .action
                    .capabilities(
                        h.hero()?.action_parameters(),
                        &h.session.world().battle.plugins[&h.hero()?.actor].catalog
                    )
                    .can_first_attack,
                h.hero()?.action.can_volty_break(),
                h.pad.pressed,
                h.pad.held
            );
        }
        loop_seen |= h.phase() == Some(BattlePhase::VoltyBreakLoop);
        script_seen |= h.session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 2
                && slot.defaults.character == 1
                && slot.script_number == h.break_script
        });
        audio7a_seen |= h.session.interpreter().trace().iter().any(|entry| {
            entry.tick >= branch_tick
                && entry.mode == 2
                && entry.script == h.break_script
                && entry.opcode == 0x7a
        });
        paid_break |= h.hero()?.volty.value < 100;
        ended = loop_seen
            && h.phase() == Some(BattlePhase::BattleLoop)
            && h.session
                .world()
                .battle
                .runtime
                .as_ref()
                .unwrap()
                .pending_volty()
                .is_none();
        if ended {
            break;
        }
    }
    assert!(
        loop_seen && script_seen && audio7a_seen && paid_break && ended,
        "native Break must execute its actual script/7A, charge and finish: loop={loop_seen} script={script_seen} 7A={audio7a_seen} paid={paid_break} ended={ended}; {}",
        h.snapshot()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; bounded native party/Link session"]
fn usa_party_ai_team_cure_tactic_and_guard_link_return_to_ai() -> io::Result<()> {
    let mut h = FeatureSession::start_party_ai()?;
    h.enter_control(true)?;
    assert!(
        h.character(2).unwrap().hp <= h.wounded_hp && h.wounded_hp < h.character(2).unwrap().hp_max
    );
    let expected_cost = volty_cost(CURE_COST, h.hero()?.revisions.save_volty) as u8;
    assert!(expected_cost > 0);
    let mut recipient_seen = false;
    let mut tactic_seen = false;
    let mut submitted = false;
    let mut minimum_gauge = 100;
    let mut cured = false;
    for frame in 0..300 {
        let mut buttons = 0;
        if !submitted && frame % 12 == 0 {
            let manager = h.session.world().battle.presentation.tactics.as_ref();
            if let Some(manager) = manager {
                let frames = manager.menu_frames();
                match (manager.mode, manager.sub_mode) {
                    (TacticsMode::Normal, _) if !tactic_seen => buttons = L1,
                    (TacticsMode::Items, _) => buttons = CIRCLE,
                    (TacticsMode::Tactics, Some(TacticsSubMode::Recipient)) => {
                        if let Some(menu) = frames.iter().find(|frame| {
                            frame.panel == TacticsPanel::Characters && frame.character_mode == 3
                        }) {
                            recipient_seen = true;
                            let team = menu
                                .rows
                                .iter()
                                .position(|row| matches!(row, TacticsRow::Team))
                                .unwrap();
                            assert_eq!(
                                team, 2,
                                "actual party rows must contain Ridley, Ganz, then Team"
                            );
                            buttons = if menu.selected_row == team {
                                CROSS
                            } else {
                                DOWN
                            };
                        }
                    }
                    (TacticsMode::Tactics, Some(TacticsSubMode::TacticsList)) => {
                        if let Some(menu) = frames
                            .iter()
                            .find(|frame| frame.panel == TacticsPanel::Tactics)
                        {
                            assert_eq!(menu.rows, vec![TacticsRow::Tactic(CURE_TACTIC)]);
                            assert!(menu.affordable_tactics[usize::from(CURE_TACTIC)]);
                            tactic_seen = true;
                            buttons = CROSS;
                        }
                    }
                    (TacticsMode::Normal, _) if tactic_seen => submitted = true,
                    _ => {}
                }
            }
        }
        h.step(buttons)?;
        minimum_gauge = minimum_gauge.min(h.hero()?.volty.value);
        cured |= h.character(2).is_some_and(|c| c.hp == c.hp_max);
        if submitted && cured && h.evidence.requested_cure {
            break;
        }
    }
    assert!(
        recipient_seen
            && tactic_seen
            && submitted
            && h.evidence.requested_cure
            && h.evidence.cure_targets.contains(&2)
            && cured,
        "actual L1 menu/team Life Song22 did not heal the declared wound: recipient={recipient_seen} tactic={tactic_seen} submitted={submitted} requested={} targets={:?} cured={cured} gauge={minimum_gauge}; {}",
        h.evidence.requested_cure,
        h.evidence.cure_targets,
        h.snapshot()
    );
    assert!(
        minimum_gauge <= 100 - expected_cost,
        "source Life Song cost{expected_cost} was not reflected by the live gauge{minimum_gauge}"
    );
    for _ in 0..160 {
        if [2, 3]
            .into_iter()
            .all(|number| h.evidence.follower_attacks.contains(&number))
        {
            break;
        }
        h.step(0)?;
    }
    for number in [2, 3] {
        assert!(
            h.evidence
                .ai_flows
                .get(&number)
                .is_some_and(|flows| !flows.is_empty())
                && h.evidence
                    .ai_elapsed
                    .get(&number)
                    .is_some_and(|elapsed| *elapsed > 0.0),
            "party{number} never ran its original BCB"
        );
        assert!(
            h.evidence.follower_attacks.contains(&number),
            "party{number} never executed a native AI attack; {}; retained flow/approach history:\n{}",
            h.snapshot(),
            h.evidence
                .follower_trace
                .get(&number)
                .map(|trace| trace
                    .iter()
                    .map(|(_, snapshot)| snapshot.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"))
                .unwrap_or_default(),
        );
    }
    h.wait("tactics action completion", 80, |h| {
        h.hero().is_ok_and(|hero| hero.action.public_status() == 1)
    })?;
    for frame in 0..90 {
        h.step(if frame % 12 == 0 {
            h.formation_button
        } else {
            0
        })?;
        if h.session
            .world()
            .battle
            .formations
            .managers
            .iter()
            .any(|manager| manager.id == i32::from(GUARD_LINK))
        {
            break;
        }
    }
    assert!(
        h.session
            .world()
            .battle
            .formations
            .managers
            .iter()
            .any(|manager| manager.id == i32::from(GUARD_LINK)),
        "native quick-menu shortcut did not start Guard Link"
    );
    for number in [2, 3] {
        let id = h.character(number).unwrap().actor;
        assert_eq!(h.session.world().battle.plugins[&id].ids[0], 0x104);
    }
    h.wait("native summon/cut-in completion", 220, |h| {
        h.session
            .world()
            .battle
            .formations
            .managers
            .iter()
            .any(|manager| {
                manager.id == i32::from(GUARD_LINK)
                    && manager.started
                    && manager.state == FormationState::Active
            })
    })?;
    let manager = h
        .session
        .world()
        .battle
        .formations
        .managers
        .iter()
        .find(|manager| manager.id == i32::from(GUARD_LINK))
        .unwrap();
    assert_eq!(manager.member_count(), 3);
    assert!(h.evidence.pause_values.iter().all(|time| *time <= 75.0));
    assert!(
        h.evidence.pause_values.len() > 1
            && h.evidence
                .pause_values
                .windows(2)
                .any(|times| times[1] < times[0]),
        "native75-frame pause owner never advanced"
    );
    assert!(
        h.session
            .world()
            .battle
            .progression
            .formation_pause
            .is_none()
    );
    for number in [1, 2, 3] {
        let c = h.character(number).unwrap();
        assert!(
            c.action.formation_member
                && c.active_effects.contains(&0xd058)
                && c.active_effects.contains(&0xd04c)
                && c.active_effects.contains(&0xd04d)
        );
        assert!(c.revisions.disable_hit_back >= 100);
    }
    let mut barrier = false;
    for _ in 0..18 {
        h.step(CROSS)?;
        barrier |= h
            .session
            .world()
            .battle
            .formations
            .managers
            .iter()
            .any(|manager| manager.id == i32::from(GUARD_LINK) && manager.guard_barrier)
            && h.session
                .world()
                .battle
                .visual_effects
                .classes
                .values()
                .any(|class| {
                    let hero = h.character(1).unwrap();
                    class.owner == hero.actor
                        && class.visual.is_some_and(|id| {
                            h.session
                                .world()
                                .actors
                                .get(id)
                                .is_some_and(|actor| actor.number == 4236)
                        })
                });
    }
    assert!(
        barrier,
        "Guard Link did not allocate/process its actual4236 barrier class"
    );
    for frame in 0..100 {
        h.step(if frame % 12 == 0 {
            h.formation_button
        } else {
            0
        })?;
        if h.session.world().battle.formations.managers.is_empty() {
            break;
        }
    }
    assert!(
        h.session.world().battle.formations.managers.is_empty(),
        "same native shortcut did not end the Link"
    );
    for number in [2, 3] {
        let c = h.character(number).unwrap();
        assert_eq!(h.session.world().battle.plugins[&c.actor].ids[0], 0x102);
        assert!(!c.action.formation_member && !c.active_effects.contains(&0xd04d));
    }
    h.step(0)?;
    assert_eq!(h.phase(), Some(BattlePhase::BattleLoop));
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; bounded native battle Camp session"]
fn usa_battle_camp_item_ask_action_consumption_and_reentry_resume() -> io::Result<()> {
    let mut h = FeatureSession::start_with_camp_items(true, true)?;
    h.enter_control(true)?;
    assert_eq!(h.camp_herbs(), 2);
    let retained = [1, 2, 3].map(|number| {
        let character = h.character(number).unwrap();
        let actor = h.session.world().actors.get(character.actor).unwrap();
        assert!(actor.data_attached);
        (
            number,
            character.actor,
            actor.file.clone(),
            actor.halt_mask,
            h.session.world().battle.plugins[&character.actor].ids,
        )
    });
    let ai_state = |h: &FeatureSession| {
        [2, 3].map(|number| {
            let actor = h.character(number).unwrap().actor;
            let ai = h.session.world().battle.plugins[&actor]
                .ai
                .as_ref()
                .unwrap();
            (ai.flow(), ai.elapsed_frames().to_bits())
        })
    };
    h.step(TRIANGLE)?;
    h.wait("native battle Camp entry", 180, FeatureSession::camp_ready)?;
    assert_eq!(h.session.world().application.task_readiness(4), 4);
    assert_eq!(h.session.world().game_mode.menu.tag_visible(2), Some(true));
    let paused_ai = ai_state(&h);
    let paused_clock = h
        .session
        .world()
        .battle
        .runtime
        .as_ref()
        .unwrap()
        .elapsed()
        .to_bits();
    let before_hp = h.character(2).unwrap().hp;
    assert!(before_hp < h.character(2).unwrap().hp_max);
    for (_, actor, file, _, plugins) in &retained {
        let live = h.session.world().actors.get(*actor).unwrap();
        assert!(live.data_attached && live.halt_mask & 8 != 0);
        assert_eq!(&live.file, file);
        assert_eq!(&h.session.world().battle.plugins[actor].ids, plugins);
    }

    // Every choice goes through native pressed/repeated pad input. Window
    // entry and cursor motion remain real authored PAF gates.
    for frame in 0..240 {
        if h.session
            .world()
            .game_mode
            .menu
            .items_use
            .as_ref()
            .is_some_and(|use_| use_.phase == CampUsePhase::Asking)
        {
            break;
        }
        let mut buttons = 0;
        if frame % 12 == 0 {
            let menu = &h.session.world().game_mode.menu;
            match menu.page {
                CampPage::Top if !menu.native_cursor.moving() => {
                    buttons = if menu.selection == 2 { CROSS } else { DOWN };
                }
                CampPage::Items => match menu.items_focus {
                    Some(CampItemsFocus::Tabs) => buttons = CROSS,
                    Some(CampItemsFocus::List) => {
                        if let (Some(items), Some(rows)) = (&menu.items, &menu.items_rows) {
                            let row = rows
                                .iter()
                                .position(|row| u32::from(row.item) == CAMP_HERB)
                                .expect("saved Herb Extract must appear in the native item bank");
                            assert_eq!(rows[row].quantity, 2);
                            assert!(rows[row].can_use);
                            buttons = if items.selected_row == row {
                                CROSS
                            } else {
                                DOWN
                            };
                        }
                    }
                    Some(CampItemsFocus::Action) => {
                        let action = menu.items_action.as_ref().unwrap();
                        assert_eq!(u32::from(action.facts.item), CAMP_HERB);
                        assert_eq!(action.selected, 1);
                        assert!(action.facts.can_use);
                        buttons = CROSS;
                    }
                    Some(CampItemsFocus::Use) => {
                        if let Some(use_) = &menu.items_use
                            && use_.phase == CampUsePhase::Selecting
                            && !use_.input_release
                            && use_.cards.iter().all(|card| card.window.idle())
                        {
                            let row = use_
                                .battle_targets
                                .iter()
                                .position(|row| {
                                    row.character == 2 && row.instance == 0 && !row.enemy
                                })
                                .expect("native Camp target rows must retain Ridley");
                            assert_eq!(use_.battle_targets[row].actor, Some(retained[1].1));
                            buttons = if usize::from(use_.selected) == row {
                                CROSS
                            } else {
                                DOWN
                            };
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        h.step(buttons)?;
        assert_eq!(h.phase(), Some(BattlePhase::CampLoop));
        assert_eq!(h.camp_herbs(), 2);
        assert_eq!(h.character(2).unwrap().hp, before_hp);
        assert_eq!(
            ai_state(&h),
            paused_ai,
            "party AI ran while its native Camp halt was held"
        );
        assert_eq!(
            h.session
                .world()
                .battle
                .runtime
                .as_ref()
                .unwrap()
                .elapsed()
                .to_bits(),
            paused_clock
        );
    }
    h.wait("native Camp LastAsk entry", 45, |h| {
        h.session
            .world()
            .game_mode
            .menu
            .items_use
            .as_ref()
            .is_some_and(|use_| {
                use_.phase == CampUsePhase::Asking
                    && !use_.input_release
                    && use_.ask.as_ref().is_some_and(|ask| {
                        ask.yes && ask.window.idle() && f32::from_bits(ask.entry_clock_bits) >= 9.0
                    })
            })
    })?;
    let accepted_tick = h.session.tick().0;
    h.step(CROSS)?;
    assert!(
        h.session
            .world()
            .game_mode
            .menu
            .items_use
            .as_ref()
            .is_some_and(|use_| {
                matches!(
                    use_.phase,
                    CampUsePhase::AskResult | CampUsePhase::TargetDone
                )
            }),
        "native LastAsk did not accept Use: {}",
        h.snapshot()
    );
    assert_eq!(
        h.camp_herbs(),
        2,
        "LastAsk must not remove the saved possession row"
    );
    assert_eq!(
        h.character(2).unwrap().hp,
        before_hp,
        "Camp must defer healing to the item action"
    );

    let mut request_seen = false;
    let mut item_motion_seen = false;
    let mut item_script_seen = false;
    let mut healed = false;
    let mut spent = false;
    for _ in 0..240 {
        h.step(0)?;
        let hero = h.hero()?;
        request_seen |= hero
            .action
            .item
            .is_some_and(|item| item.number == CAMP_HERB && item.target == Some(retained[1].1));
        item_motion_seen |= hero.action.kind == 12
            && h.session
                .world()
                .actors
                .get(hero.actor)
                .and_then(|actor| actor.anim.running())
                .is_some_and(|motion| motion.index == 15);
        item_script_seen |= h
            .session
            .interpreter()
            .trace()
            .iter()
            .any(|entry| entry.tick >= accepted_tick && entry.mode == 2 && entry.script == 8);
        if h.phase() == Some(BattlePhase::CampLoop) && h.session.world().battle.scene_mode == 3 {
            assert_eq!(h.camp_herbs(), 2);
            assert_eq!(h.character(2).unwrap().hp, before_hp);
        }
        healed |= h.character(2).unwrap().hp > before_hp;
        spent |= h.camp_herbs() == 1;
        if healed
            && spent
            && h.phase() == Some(BattlePhase::BattleLoop)
            && hero.action.public_status() == 1
        {
            break;
        }
    }
    assert!(
        request_seen && item_motion_seen && item_script_seen && healed && spent,
        "Camp must exit into its real item request/motion/script and consume exactly once: request={request_seen} motion={item_motion_seen} script={item_script_seen} healed={healed} spent={spent}; {}",
        h.snapshot()
    );
    assert_eq!(h.camp_herbs(), 1);
    assert_eq!(h.phase(), Some(BattlePhase::BattleLoop));
    assert_eq!(h.session.world().application.task_readiness(4), 4);
    for (number, actor, file, halt, plugins) in &retained {
        assert_eq!(h.character(*number).unwrap().actor, *actor);
        let live = h.session.world().actors.get(*actor).unwrap();
        assert!(live.data_attached);
        assert_eq!(&live.file, file);
        assert_eq!(&live.halt_mask, halt);
        assert_eq!(&h.session.world().battle.plugins[actor].ids, plugins);
    }
    h.wait("party AI resumes after item Camp", 24, |h| {
        ai_state(h) != paused_ai
    })?;

    // Open a second ordinary Camp, then verify its real saved checkpoint
    // retains the pause/menu and depleted inventory across a closed branch.
    h.wait("idle before Camp reentry", 60, |h| {
        h.hero().is_ok_and(|hero| hero.action.public_status() == 1)
    })?;
    h.step(TRIANGLE)?;
    h.wait(
        "native battle Camp reentry",
        100,
        FeatureSession::camp_ready,
    )?;
    let reentry_tick = h.session.tick();
    let reentry_digest = h.session.last_digest().to_owned();
    let reentry_pad = h.pad;
    let reentry_ai = ai_state(&h);
    let reentry_clock = h
        .session
        .world()
        .battle
        .runtime
        .as_ref()
        .unwrap()
        .elapsed()
        .to_bits();
    for _ in 0..9 {
        h.step(0)?;
        assert_eq!(ai_state(&h), reentry_ai);
        assert_eq!(
            h.session
                .world()
                .battle
                .runtime
                .as_ref()
                .unwrap()
                .elapsed()
                .to_bits(),
            reentry_clock
        );
    }
    h.step(TRIANGLE)?;
    h.wait("Triangle closes native battle Camp", 100, |h| {
        h.phase() == Some(BattlePhase::BattleLoop)
            && h.session.world().battle.scene_mode == 0
            && h.session.world().battle.character_halts.is_none()
    })?;
    let replay = h.session.seek(reentry_tick, |_| false)?;
    h.runs += replay.replayed as usize;
    // Native audio rebuilds its exact PCM/resampler prefix from the retained
    // origin until engine/audio checkpoint cuts are co-indexed. The fixture's
    // 60-Run capture interval therefore does not bound this seek's work.
    assert_eq!(replay.from, Tick(0));
    assert_eq!(replay.target, reentry_tick);
    assert_eq!(replay.replayed, reentry_tick.0);
    assert!(
        h.runs < MAX_RUNS,
        "Camp item live and replay Runs exceeded the unchanged budget: Runs={} replayed={} target={:?}",
        h.runs,
        replay.replayed,
        reentry_tick
    );
    assert_eq!(
        replay.digest, reentry_digest,
        "checkpoint lost native Camp/menu/actor ownership"
    );
    h.pad = reentry_pad;
    assert!(h.camp_ready());
    assert_eq!(h.camp_herbs(), 1);
    assert_eq!(ai_state(&h), reentry_ai);
    h.step(0)?;
    h.step(TRIANGLE)?;
    h.wait("Camp replay branch restores combat", 100, |h| {
        h.phase() == Some(BattlePhase::BattleLoop)
            && h.session.world().battle.scene_mode == 0
            && h.session.world().battle.character_halts.is_none()
    })?;
    h.wait("party AI resumes after replayed Camp", 24, |h| {
        ai_state(h) != reentry_ai
    })?;
    assert_eq!(h.session.world().application.task_readiness(4), 4);
    assert_eq!(h.camp_herbs(), 1);
    for (number, actor, file, halt, plugins) in &retained {
        assert_eq!(h.character(*number).unwrap().actor, *actor);
        let live = h.session.world().actors.get(*actor).unwrap();
        assert!(live.data_attached);
        assert_eq!(&live.file, file);
        assert_eq!(&live.halt_mask, halt);
        assert_eq!(&h.session.world().battle.plugins[actor].ids, plugins);
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; bounded native battle equipment session"]
fn usa_battle_camp_equipment_commit_exit_refresh_and_checkpoint_replay() -> io::Result<()> {
    use lycoris_engine::combat::collision::RuntimeAttack;

    let mut h = FeatureSession::start_with_equipment()?;
    h.enter_control(false)?;
    let loadout = h.equipment.clone().unwrap();
    let actor = h.hero()?.actor;
    let initial = h.session.world().battle.parameters[&actor].clone();
    assert_eq!(initial.equipment[0], Some(loadout.initial_weapon));
    let file = h.session.world().actors.get(actor).unwrap().file.clone();
    let plugin = &h.session.world().battle.plugins[&actor];
    let ids = plugin.ids;
    let mut catalog = plugin.catalog.clone();
    // GetParam385180 returns the manager's native dummy when a loaded
    // motion has no APC entry. The prepared catalog can materialize those
    // entries after model attachment; retain every original APC property
    // and allow exactly those already loaded motions to gain the dummy.
    for &motion in &catalog.motions {
        catalog
            .attacks
            .entry(motion)
            .or_insert_with(|| RuntimeAttack::native_dummy().properties());
    }
    let selection = plugin.ai_aux.attack_select.clone();
    let parameter_key = (
        plugin.attack_parameter,
        plugin.attack_slot,
        plugin.attack_keys,
    );

    h.step(TRIANGLE)?;
    h.wait(
        "native equipment Camp entry",
        180,
        FeatureSession::camp_ready,
    )?;
    assert_eq!(h.session.world().game_mode.menu.tag_visible(1), Some(true));
    let paused_hp = h.hero()?.hp;
    let paused_volty = h.hero()?.volty.value;
    let paused_clock = h
        .session
        .world()
        .battle
        .runtime
        .as_ref()
        .unwrap()
        .elapsed()
        .to_bits();

    // Top Status -> Jack -> weapon -> replacement row, using only real
    // pressed/repeated pad input and each authored cursor/PAF input gate.
    let mut ready = false;
    for frame in 0..240 {
        let menu = &h.session.world().game_mode.menu;
        ready = menu.status_personal.is_some_and(|personal| {
            personal.character == 1
                && personal.equipment.is_some_and(|list| {
                    list.accepts_input()
                        && list.selected().is_some_and(|row| {
                            row.item == loadout.replacement_weapon && !row.equipped
                        })
                })
        });
        if ready {
            break;
        }
        let mut buttons = 0;
        if frame % 12 == 0 && !menu.native_cursor.moving() {
            match menu.page {
                CampPage::Top => buttons = if menu.selection == 1 { CROSS } else { DOWN },
                CampPage::Status => buttons = CROSS,
                CampPage::PersonalStatus => {
                    if let Some(personal) = menu.status_personal {
                        assert_eq!(personal.character, 1);
                        if let Some(list) = personal.equipment {
                            if list.accepts_input() {
                                let row = list.rows[..usize::from(list.count)]
                                    .iter()
                                    .position(|row| row.item == loadout.replacement_weapon)
                                    .expect(
                                        "saved replacement must appear in the source weapon list",
                                    );
                                assert!(list.rows[row].delta.is_some());
                                buttons = if usize::from(list.selected) != row {
                                    DOWN
                                } else {
                                    0
                                };
                            }
                        } else if personal.entry_clock() >= 9.0 && personal.focus_move() <= 0.0 {
                            buttons = if personal.focus == 3 { CROSS } else { DOWN };
                        }
                    }
                }
                _ => {}
            }
        }
        h.step(buttons)?;
        assert_eq!(h.hero()?.hp, paused_hp);
        assert_eq!(h.hero()?.volty.value, paused_volty);
        assert_eq!(
            h.session.world().battle.parameters[&actor].equipment,
            initial.equipment
        );
        assert_eq!(
            h.session
                .world()
                .battle
                .runtime
                .as_ref()
                .unwrap()
                .elapsed()
                .to_bits(),
            paused_clock
        );
    }
    assert!(
        ready,
        "source equipment row was never selectable: {}",
        h.snapshot()
    );
    h.step(0)?;
    let saved_tick = h.session.tick();
    let saved_digest = h.session.last_digest().to_owned();
    let saved_pad = h.pad;
    let mut person = h
        .session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .clone();
    person.inventory.get_mut(loadout.initial_index).unwrap().0[3] &= !1;
    person
        .inventory
        .get_mut(loadout.replacement_index)
        .unwrap()
        .0[3] |= 1;
    let items = ItemParameters::parse(&loadout.source_items, 1024)?;
    let mut expected = h.session.world().battle.parameters[&actor].clone();
    expected.refresh_equipment(
        Some(&person),
        &items,
        h.hero()?.ailment == 5 || h.hero()?.has_effect(0x59),
    )?;
    assert_eq!(expected.equipment[0], Some(loadout.replacement_weapon));
    assert!(expected.equipment_stats.weapon_attack > initial.equipment_stats.weapon_attack);
    eprintln!(
        "feature native equipment {} -> {}: {}",
        loadout.initial_weapon,
        loadout.replacement_weapon,
        h.snapshot()
    );
    let mut outcomes = Vec::new();
    for branch in 0..2 {
        if branch != 0 {
            // The admitted native audio service reconstructs its PCM prefix
            // from tick0, independently of the periodic engine checkpoints.
            assert!(h.session.world().audio.native_bgm.is_some());
            let replay = h.session.seek(saved_tick, |_| false)?;
            h.runs += replay.replayed as usize;
            assert_eq!(replay.from, Tick(0));
            assert_eq!(replay.target, saved_tick);
            assert_eq!(replay.replayed, saved_tick.0);
            assert!(h.runs < MAX_RUNS, "live and replay Runs exceed the budget");
            assert_eq!(replay.digest, saved_digest);
            h.pad = saved_pad;
            assert_eq!(h.phase(), Some(BattlePhase::CampLoop));
        }
        h.step(CROSS)?;
        let inventory = &h
            .session
            .world()
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory;
        assert!(!inventory.get(loadout.initial_index).unwrap().equipped());
        assert!(inventory.get(loadout.replacement_index).unwrap().equipped());
        assert_eq!(
            h.session.world().battle.parameters[&actor].equipment,
            initial.equipment,
            "the accepted possession change must await native Exit2 SetEquipment"
        );
        h.wait("native equipment list exit", 48, |h| {
            let menu = &h.session.world().game_mode.menu;
            !menu.native_cursor.moving()
                && menu
                    .status_personal
                    .is_some_and(|personal| personal.equipment.is_none())
        })?;
        assert_eq!(h.hero()?.hp, paused_hp);
        assert_eq!(h.hero()?.volty.value, paused_volty);
        assert_eq!(
            h.session.world().battle.parameters[&actor].equipment,
            initial.equipment
        );
        assert_eq!(
            h.session
                .world()
                .game_mode
                .menu
                .personal_facts
                .as_ref()
                .unwrap()
                .equipment[0],
            Some(loadout.replacement_weapon)
        );
        h.step(TRIANGLE)?;
        let mut refreshed = false;
        let mut returned = false;
        for _ in 0..100 {
            h.step(0)?;
            let parameters = &h.session.world().battle.parameters[&actor];
            if parameters.equipment[0] == Some(loadout.replacement_weapon) {
                refreshed = true;
                assert_eq!(parameters.equipment_stats, expected.equipment_stats);
                assert_eq!(parameters.weapon_class, expected.weapon_class);
                assert_eq!(
                    parameters.weapon_reach.to_bits(),
                    expected.weapon_reach.to_bits()
                );
                assert_eq!(parameters.attack_element, expected.attack_element);
                assert_eq!(parameters.status2, expected.status2);
                assert_eq!(h.hero()?.damage_stats, parameters.damage_stats());
            }
            if h.phase() == Some(BattlePhase::CampLoop) && h.session.world().battle.scene_mode == 3
            {
                assert_eq!(h.hero()?.hp, paused_hp);
                assert_eq!(h.hero()?.volty.value, paused_volty);
            }
            returned = h.phase() == Some(BattlePhase::BattleLoop)
                && h.session.world().battle.scene_mode == 0
                && h.session.world().battle.character_halts.is_none();
            if returned {
                break;
            }
        }
        assert!(
            refreshed && returned,
            "native equipment Exit2 did not finish: {}",
            h.snapshot()
        );
        let plugin = &h.session.world().battle.plugins[&actor];
        assert_eq!(plugin.ids, ids);
        assert_eq!(plugin.catalog, catalog);
        assert_eq!(plugin.ai_aux.attack_select, selection);
        assert_eq!(
            (
                plugin.attack_parameter,
                plugin.attack_slot,
                plugin.attack_keys
            ),
            parameter_key
        );
        let live = h.session.world().actors.get(actor).unwrap();
        assert!(live.data_attached);
        assert_eq!(live.file, file);
        assert_eq!(h.session.world().application.task_readiness(4), 4);
        outcomes.push(h.session.last_digest().to_owned());
    }
    assert_eq!(
        outcomes[0], outcomes[1],
        "equipment replay changed the full native return state"
    );

    h.wait("idle before equipment Camp reentry", 60, |h| {
        h.hero().is_ok_and(|hero| hero.action.public_status() == 1)
    })?;
    h.step(TRIANGLE)?;
    h.wait(
        "native equipment Camp reentry",
        100,
        FeatureSession::camp_ready,
    )?;
    assert_eq!(
        h.session.world().battle.parameters[&actor].equipment[0],
        Some(loadout.replacement_weapon)
    );
    let inventory = &h
        .session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory;
    assert!(!inventory.get(loadout.initial_index).unwrap().equipped());
    assert!(inventory.get(loadout.replacement_index).unwrap().equipped());
    h.step(0)?;
    h.step(TRIANGLE)?;
    h.wait("native equipment reentry close", 100, |h| {
        h.phase() == Some(BattlePhase::BattleLoop)
            && h.session.world().battle.scene_mode == 0
            && h.session.world().battle.character_halts.is_none()
    })?;
    assert_eq!(
        h.session.world().battle.parameters[&actor].equipment[0],
        Some(loadout.replacement_weapon)
    );
    Ok(())
}
