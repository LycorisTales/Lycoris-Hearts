use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    background::{BackgroundSlot, BackgroundSlots},
    condition::{BaseResult, Comparator},
    defaults::ScriptDefaults,
    event_values::ScriptValues,
    interpreter::{ConditionSlots, ScriptHost, ScriptSlot},
    movement::GroundHit,
    placement::Vector3,
    script::Cursor,
    wait::TRIGGER_SLOTS,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::{io, sync::Arc};

#[derive(Default)]
struct OneScript {
    file: i32,
    script: u32,
}

impl EventAssets for OneScript {
    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((file == self.file && script == self.script).then(|| Arc::from([0u8; 4].as_slice())))
    }
}

struct NoAssets;
impl EventAssets for NoAssets {}

#[test]
fn parameter_59_reads_fake_death_only_from_ready_active_battle_action() -> io::Result<()> {
    use lycoris_engine::{
        combat::{
            action::ActionState,
            character::{BattleCharacter, CharacterParameters},
            setup::{BattleOrder, OrderFlags},
        },
        world::{application::ProcessTask, battle_actors::BattlePlugins},
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    world.battle.characters.push(BattleCharacter::new(
        id,
        BattleOrder {
            character: 7,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        },
        CharacterParameters::default(),
        ActionState::new(false, [0; 5], 0),
    )?);
    let mut plugins = BattlePlugins::default();
    plugins.ids[2] = 0x301;
    world.battle.plugins.insert(id, plugins);
    world.battle.character_mut(id).unwrap().action.fake_death = true;
    world.slot_defaults = (7, 0);
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.character_parameter(7, 0, 59, None), Some(0));
    host.world.application.records[0] = ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..Default::default()
    };
    assert_eq!(host.character_parameter(7, 0, 59, None), Some(1));
    assert_eq!(
        host.condition_base(7, 0x003b0000, 1, &ConditionSlots::new(&[], 0)),
        Some(BaseResult::compared(128, 1, 1))
    );
    assert_eq!(host.character_parameter(7, 0, 59, Some(0)), Some(0));
    assert!(host.world.battle.character(id).unwrap().action.fake_death);
    assert_eq!(host.character_parameter(8, 0, 59, None), Some(0));
    host.world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x300;
    assert_eq!(host.character_parameter(7, 0, 59, None), Some(0));
    host.world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x301;
    let action = &mut host.world.battle.character_mut(id).unwrap().action;
    action.fake_death = false;
    action.dying_stage = 5;
    assert_eq!(host.character_parameter(7, 0, 59, None), Some(0));
    Ok(())
}

#[test]
fn parameter_60_reads_player_contact_and_ignores_stores_in_both_builds() -> io::Result<()> {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let mut world = World::new(build, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
            unreachable!()
        };
        world.actors.get_mut(id).unwrap().floor.touched = true;
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.character_parameter(7, 0, 60, None), Some(1));
        assert_eq!(host.character_parameter(7, 0, 60, Some(0)), Some(0));
        assert_eq!(host.character_parameter(7, 0, 60, None), Some(1));
        assert_eq!(host.character_parameter(8, 0, 60, None), Some(0));
        host.world.actors.get_mut(id).unwrap().floor.touched = false;
        assert_eq!(host.character_parameter(7, 0, 60, None), Some(0));
    }
    Ok(())
}

#[test]
fn world_host_exposes_policy_without_claiming_to_own_unknown_state() {
    for alternate in [false, true] {
        let mut world = World::new(
            GameBuild::Usa,
            PlaybackPolicy {
                unowned_condition_handler_result: alternate,
                unresolved_host_triggers_hold: alternate,
                ..PlaybackPolicy::default()
            },
        );
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.unowned_condition_handler_result(), alternate);
        assert_eq!(host.unresolved_host_triggers_hold(), alternate);
        assert!(
            host.condition_base(0x10, 0x0035_0000, 0, &ConditionSlots::new(&[], 0))
                .is_none()
        );

        assert_eq!(
            host.check_trigger(lycoris_engine::wait::TriggerRecord {
                kind: 11,
                ..lycoris_engine::wait::TriggerRecord::default()
            }),
            Some(false)
        );
        assert!(
            host.check_trigger(lycoris_engine::wait::TriggerRecord {
                kind: 13,
                ..lycoris_engine::wait::TriggerRecord::default()
            })
            .is_none()
        );
    }
    for name in [
        "unowned_condition_handler_result",
        "unowned_loading_bits_hold",
        "unresolved_host_triggers_hold",
    ] {
        assert!(PlaybackPolicy::knobs().iter().any(|knob| {
            knob.name == name && !knob.reason.is_empty() && knob.default.starts_with("false")
        }));
    }
}

/// A provider with one flat landscape at a fixed height, for base `0x12`.
struct FlatGround(f32);

impl EventAssets for FlatGround {
    fn has_landscape(&mut self, _map: u32) -> bool {
        true
    }
    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        Ok(Some(GroundHit {
            height: self.0,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
}

/// One `SCR_DATA` block, as the interpreter would leave it for a live script.
fn slot(index: usize, mode: u8, script: u32, character: u16, variant: u16) -> ScriptSlot {
    ScriptSlot {
        invocation: std::sync::Arc::new(()),
        pause_mask: 0,
        schedule_percent: 0.0,
        index,
        defaults: ScriptDefaults {
            status: (mode & 0x0f) | 0x40,
            character,
            variant,
            object_name: [0; 16],
        },
        values: ScriptValues {
            local: [0; 10],
            mode: 0,
        },
        script_number: script,
        payload: None,
        cursor: Cursor(None),
        word_2c: 0,
        last_signal: None,
        triggers: [None; TRIGGER_SLOTS],
        float_slot: [0; 4],
        angle_slot: [0; 4],
    }
}

fn ask(
    world: &mut World,
    assets: &mut dyn EventAssets,
    base: u8,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    ask_with_slots(world, assets, base, word0, word1, &[], 0)
}

fn ask_with_slots(
    world: &mut World,
    assets: &mut dyn EventAssets,
    base: u8,
    word0: u32,
    word1: u32,
    slots: &[ScriptSlot],
    caller: usize,
) -> Option<BaseResult> {
    let view = ConditionSlots::new(slots, caller);
    let mut host = WorldHost { world, assets };
    host.condition_base(base, word0, word1, &view)
}

fn answered(result: Option<BaseResult>) -> io::Result<bool> {
    let result = result.ok_or_else(|| io::Error::other("the session did not answer this base"))?;
    assert_eq!(
        result.control & 0x80,
        0,
        "this base is a predicate: control bit 7 must stay clear"
    );
    Ok(result.ret != 0)
}

#[test]
fn base_0x0a_answers_the_get_script_address_arm() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = OneScript {
        file: 757,
        script: 298,
    };

    world.event_file = Some(757);

    let word0 = 0x0100_0000;
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x0a,
        word0,
        0x9000_0000 | 298
    ))?);
    // A script the provider does not hold is the engine's -1.
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0a,
        word0,
        0x9000_0000 | 299
    ))?);
    Ok(())
}

#[test]
fn base_0x0a_answers_false_for_the_wildcard_mode() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0a,
        0,
        0x1000_0000 | 298
    ))?);
    Ok(())
}

#[test]
fn base_0x0a_answers_the_slot_search_arm() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // Slot 0 is the caller; slot 1 runs script 298 in mode 1 for 1061/0.
    let slots = [
        slot(0, 1, 298, 1061, 0),
        slot(1, 1, 298, 1061, 0),
        slot(2, 3, 400, 7, 0),
    ];
    let mut walk = |word0: u32, word1: u32, caller: usize| -> io::Result<bool> {
        answered(ask_with_slots(
            &mut world,
            &mut assets,
            0x0a,
            word0,
            word1,
            &slots,
            caller,
        ))
    };
    // byte 7 = 0x00: no mode (the -1 wildcard), no character pair, slot walk.
    assert!(walk(0, 298, 0)?);

    assert!(walk(0, 298, 1)?);
    // Nobody runs 299.
    assert!(!walk(0, 299, 0)?);
    // byte 7 = 0x80: the mode comes from byte 3. Mode 3 runs only script 400.
    assert!(!walk(0x0300_0000, 0x8000_0000 | 298, 0)?);
    assert!(walk(0x0300_0000, 0x8000_0000 | 400, 0)?);
    assert!(!walk(0x0100_0000, 0x8000_0000 | 400, 0)?);
    // byte 7 = 0x40: the character pair joins the search. 1061/0 runs 298;
    // 7/0 runs 400, and asking it for 298 finds nothing.
    assert!(walk(0x0000_0425, 0x4000_0000 | 298, 0)?);
    assert!(!walk(0x0000_0007, 0x4000_0000 | 298, 0)?);
    assert!(walk(0x0000_0007, 0x4000_0000 | 400, 0)?);
    Ok(())
}

#[test]
fn base_0x0a_skips_slots_that_are_not_live() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut dead = slot(1, 1, 298, 0, 0);
    dead.defaults.status &= 0x0f;
    let slots = [slot(0, 1, 0, 0, 0), dead];
    assert!(!answered(ask_with_slots(
        &mut world,
        &mut assets,
        0x0a,
        0,
        298,
        &slots,
        0
    ))?);
    // A non-zero cursor is the other half of the liveness test.
    let mut running = slot(1, 1, 298, 0, 0);
    running.defaults.status &= 0x0f;
    running.cursor = Cursor(Some(0x20));
    let slots = [slot(0, 1, 0, 0, 0), running];
    assert!(answered(ask_with_slots(
        &mut world,
        &mut assets,
        0x0a,
        0,
        298,
        &slots,
        0
    ))?);
    Ok(())
}

#[test]
fn base_0x0a_reports_the_event_value_script_number() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    assert!(ask(&mut world, &mut assets, 0x0a, 0, 0x3000_0000 | 298).is_none());
    Ok(())
}

#[test]
fn base_0x08_answers_the_entity_bands() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut band = |selector: u32, number: u32| -> io::Result<bool> {
        answered(ask(
            &mut world,
            &mut assets,
            0x08,
            (selector << 24) | number,
            0,
        ))
    };
    // 2: `n != 0 && n < 305`.
    assert!(band(2, 304)?);
    assert!(!band(2, 305)?);
    // 3: `1001 <= n < 1177`.
    assert!(band(3, 1001)?);
    assert!(!band(3, 1177)?);
    // 4: `2001 <= n < 2251`.
    assert!(band(4, 2250)?);
    assert!(!band(4, 2000)?);
    // 5: `3001 <= n < 3187`.
    assert!(band(5, 3186)?);
    assert!(!band(5, 3187)?);
    // 6: `4001 <= n < 4300`.
    assert!(band(6, 4299)?);
    assert!(!band(6, 4300)?);
    // A selector of 8 or more never reaches the jump table.
    assert!(!band(8, 1)?);
    assert!(!band(255, 1)?);
    Ok(())
}

#[test]
fn base_0x08_answers_the_leader_and_party_from_the_session_input() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    fn selector(
        world: &mut World,
        assets: &mut dyn EventAssets,
        selector: u32,
        number: u32,
    ) -> io::Result<bool> {
        answered(ask(world, assets, 0x08, (selector << 24) | number, 0))
    }
    assert!(selector(&mut world, &mut assets, 0, 1)?);
    assert!(!selector(&mut world, &mut assets, 0, 1061)?);
    assert!(selector(&mut world, &mut assets, 1, 1)?);
    assert!(!selector(&mut world, &mut assets, 1, 1061)?);

    assert!(selector(&mut world, &mut assets, 1, 0)?);
    assert!(!selector(&mut world, &mut assets, 0, 0)?);
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.party_is_session_input"),
        "the leader/party session input must name itself"
    );
    Ok(())
}

#[test]
fn current_character_input_drives_identity_and_presence_abstraction() -> io::Result<()> {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            current_character: 3,
            ..PlaybackPolicy::default()
        },
    );
    let mut assets = NoAssets;
    assert!(answered(ask(&mut world, &mut assets, 0x08, 3, 0))?);
    assert!(!answered(ask(&mut world, &mut assets, 0x08, 1, 0))?);

    assert!(!answered(ask(&mut world, &mut assets, 0x0e, 0x26AC, 0))?);
    Ok(())
}

#[test]
fn base_0x08_returns_false_without_battle_sub_manager() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x08,
        (7 << 24) | 1061,
        0
    ))?);
    Ok(())
}

#[test]
fn base_0x0c_answers_a_background_slot_map_number() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: match index {
            0 => 303,
            2 => 41,
            _ => 0,
        },
        status: 0,
        flags: 0,
        resource: None,
    }));
    // selector 1 -> slot 0.
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x0c,
        0,
        0x2000_0000 | 303
    ))?);
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0c,
        0,
        0x2000_0000 | 41
    ))?);
    // selector 3 -> slot 2.
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x0c,
        0,
        0x6000_0000 | 41
    ))?);
    // selector 5 -> index 4, past the `sltiu v0, a0, 4` bound: the compare
    // value stays zero and the equality still runs.
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x0c,
        0,
        0xa000_0000
    ))?);
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0c,
        0,
        0xa000_0000 | 303
    ))?);
    // selector 0 is the *character's* map at person record +0x84.
    assert!(ask(&mut world, &mut assets, 0x0c, 0, 303).is_none());
    Ok(())
}

#[test]
fn base_0x0e_answers_the_three_character_gates() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // Nobody is loaded: the manager answers null and the base answers 0.
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0e,
        0x0001_0425,
        0
    ))?);

    assert!(matches!(
        world.actors.create(1061, 1, None, 0)?,
        CreateOutcome::Created(_)
    ));
    let id = world
        .actors
        .find(1061, 1)
        .ok_or_else(|| io::Error::other("no actor"))?;

    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0e,
        0x0001_0425,
        0
    ))?);
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .data_attached = true;
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x0e,
        0x0001_0425,
        0
    ))?);
    // `+0x0A` bit 0 set: the actor exists and draws nothing.
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .render
        .no_render = true;
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0e,
        0x0001_0425,
        0
    ))?);
    Ok(())
}

#[test]
fn base_0x0e_answers_one_with_no_person_manager() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    assert!(matches!(
        world.actors.create(1061, 0, None, 0)?,
        CreateOutcome::Created(_)
    ));
    let id = world
        .actors
        .find(1061, 0)
        .ok_or_else(|| io::Error::other("no actor"))?;
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .data_attached = true;
    let answer = ask(&mut world, &mut assets, 0x0e, 0x0000_0425, 0)
        .ok_or_else(|| io::Error::other("base 0x0E did not answer"))?;
    assert_eq!(answer.ret, 1, "the handler's own no-record arm");
    assert_eq!(
        answer.control & 0x80,
        0,
        "predicate: control bit 7 stays clear"
    );
    Ok(())
}

#[test]
fn base_0x0b_reads_the_land_block_byte_under_a_character() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    assert!(matches!(
        world.actors.create(1, 0, None, 0)?,
        CreateOutcome::Created(_)
    ));
    let id = world
        .actors
        .find(1, 0)
        .ok_or_else(|| io::Error::other("no actor"))?;
    {
        let actor = world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("no actor"))?;

        actor.data_attached = true;
        actor.floor.land_normal = 0x0379_0003;
        actor.floor.land_event = 0x1D70_C900;
        actor.floor.land_camera = 0x0200_0001;
    }

    let answer = ask(&mut world, &mut assets, 0x0b, 0x0400_0001, 201)
        .ok_or_else(|| io::Error::other("base 0x0B did not answer"))?;
    assert_eq!(answer.left, 201);
    assert_eq!(answer.right, 201);
    assert_eq!(
        answer.control & 0x80,
        0x80,
        "0x002E6778 ORs bit 7, so the ladder decides"
    );

    let normal = ask(&mut world, &mut assets, 0x0b, 0x0000_0001, 3)
        .ok_or_else(|| io::Error::other("base 0x0B did not answer"))?;
    assert_eq!(normal.left, 3);
    // Index 6 reads byte 0 of the camera word copied to collision +0x18.
    let camera = ask(&mut world, &mut assets, 0x0b, 0x0600_0001, 1)
        .ok_or_else(|| io::Error::other("base 0x0B camera byte did not answer"))?;
    assert_eq!(camera.left, 1);
    // Byte 3 bit 4 scans all live characters and finds no event byte equal to zero.
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x0b,
        0x1400_0001,
        0
    ))?);
    Ok(())
}

#[test]
fn base_0x06_answers_a_character_to_character_distance() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        0x0100_0425,
        0x0064_0004
    ))?);
    for (number, position) in [
        (1061u32, Vector3::new(0.0, 0.0, 0.0)),
        (1, Vector3::new(30.0, 40.0, 0.0)),
    ] {
        assert!(matches!(
            world.actors.create(number, 0, None, 0)?,
            CreateOutcome::Created(_)
        ));
        let id = world
            .actors
            .find(number, 0)
            .ok_or_else(|| io::Error::other("no actor"))?;
        world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("no actor"))?
            .placement
            .position = position;
    }
    // Subject 1061 (0x425) variant 0; target id 1 lives in operand bits 24-39,
    // i.e. byte 3 = 0x01 and byte 4 = 0x00; threshold is (word1 >> 16) & 0x3FFF.
    let word0 = 0x0100_0425;
    // The separation is exactly 50; 49 misses, 50 lands (`c.le.s`).
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        49 << 16
    ))?);
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        50 << 16
    ))?);
    // byte 7 bit 7 drops the y lane, leaving a separation of 30.
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        0x8000_0000 | (30 << 16)
    ))?);
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        0x8000_0000 | (29 << 16)
    ))?);
    // byte 7 bit 6 makes the far end a stand position, which is reported.
    assert!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            word0,
            0x4000_0000 | (50 << 16)
        )
        .is_none()
    );
    Ok(())
}

#[test]
fn base_0x12_answers_the_character_ground_height() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = FlatGround(120.0);
    world.map.displayed = Some(303);
    assert!(matches!(
        world.actors.create(1061, 0, None, 0)?,
        CreateOutcome::Created(_)
    ));
    let id = world
        .actors
        .find(1061, 0)
        .ok_or_else(|| io::Error::other("no actor"))?;
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .placement
        .position = Vector3::new(0.0, 20.0, 0.0);
    // byte 3 = 0: bit 4 clear (the character arm) and comparator selector 0.
    let result = ask(&mut world, &mut assets, 0x12, 0x0000_0425, 100)
        .ok_or_else(|| io::Error::other("base 0x12 was not answered"))?;
    assert_eq!(result.control & 0x80, 0x80, "0x12 packs a comparison");
    assert_eq!(result.left, 100, "120 - 20");
    assert_eq!(result.right, 100);
    assert_eq!(
        Comparator::from_selector(result.control & 7),
        Comparator::Equal
    );

    let result = ask(&mut world, &mut assets, 0x12, 0x0000_0426, 0)
        .ok_or_else(|| io::Error::other("base 0x12 was not answered"))?;
    assert_eq!(result.left, 0);

    assert!(ask(&mut world, &mut assets, 0x12, 0x1000_0425, 0).is_none());
    Ok(())
}

#[test]
fn base_0x12_reports_when_no_landscape_is_bound() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    world.map.displayed = Some(303);
    assert!(matches!(
        world.actors.create(1061, 0, None, 0)?,
        CreateOutcome::Created(_)
    ));
    assert!(ask(&mut world, &mut assets, 0x12, 0x0000_0425, 0).is_none());
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.ground_unowned")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Base 0x04 — the world clock
// ---------------------------------------------------------------------------

#[test]
fn base_0x04_answers_the_world_clock_in_ticks() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // `1 - Map6`'s live counter: day 1, 15:31:53.00.
    world.map.world_clock.counters = [8_538_780, 216_000];
    // byte 0 = 0x1F: counter selector 1 ([cfg+0x08]) and all four parts, so
    // `left` is the whole counter back again.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_001f, 8_538_780)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.control & 0x80, 0x80, "0x04 packs a comparison");
    assert_eq!(result.left, 8_538_780);
    assert_eq!(result.right, 8_538_780);
    assert_eq!(
        Comparator::from_selector(result.control & 7),
        Comparator::Equal
    );
    // byte 0 = 0x14: the hour only, 15 * 216000.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_0014, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 15 * 216_000);
    // byte 0 = 0x16: hour and minute, 15:31.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_0016, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 15 * 216_000 + 31 * 3_600);
    // Selector 2 is [cfg+0x0C]; selector 0 follows bit 29.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_002f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 216_000);
    world.map.world_clock.selected = 1;
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_000f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 216_000, "selector 0 follows [cfg+0x00] bit 29");

    let result = ask(&mut world, &mut assets, 0x04, 0x0000_003f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 0);
    // The comparator and the event-value bit still come from byte 3.
    let result = ask(&mut world, &mut assets, 0x04, 0xc000_001f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.control & 0x10, 0x10, "byte 3 bit 7 -> control bit 4");
    assert_eq!(
        Comparator::from_selector(result.control & 7),
        Comparator::GreaterOrEqual
    );
    // The answer is never read as a console reading: the session says the
    // counter is an input.
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.world_clock_is_session_input")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Condition forms whose required state is absent
// ---------------------------------------------------------------------------

/// These particular operands need state that this empty session does not own.
/// Base07/code0 needs personal life outside ready battle task4; its battle-null
/// search is separately owned and tested below. Strict must still refuse the
/// unreached personal-data read, rather than fabricate a zero HP result.
#[test]
fn the_unowned_bases_still_report() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    for base in [0x07u8, 0x09, 0x0d, 0x0f, 0x10, 0x13] {
        assert!(
            ask(&mut world, &mut assets, base, 0, 0).is_none(),
            "base {base:#04x} answered without evidence"
        );
    }
    Ok(())
}

#[test]
fn field_status_conditions_require_personal_state_before_native_life_reads() {
    use lycoris_engine::accuracy::AccuracyPolicy;

    // CheckCondition07 USA2C97AC/B0 passes getter mode1 with t0=0.
    // Outside ready task4, the HP/max/ailment functions read the retained
    // personal life pointer. An absent manager reaches NULL dereferences at
    // USA28A110,289EA0,2893C4; it does not define a portable zero result.
    for code in [0u32, 1, 12] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        assert_eq!(world.policy.accuracy, AccuracyPolicy::Strict);
        assert!(world.session_seed.is_none());
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert!(
            host.condition_base(7, (code << 16) | 7, 5, &ConditionSlots::new(&[], 0))
                .is_none(),
            "field code {code} requires personal data"
        );
        assert!(host.accuracy_fault().is_some());
        assert_eq!(host.world.stats().condition_bases_answered, 0);
    }

    // The native unsigned number>=305 gate precedes the personal pointer.
    // Code12 stores are also inert before any life read and retain t0.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    for code in [0u32, 1, 12] {
        assert_eq!(
            host.condition_base(7, (code << 16) | 305, 5, &ConditionSlots::new(&[], 0)),
            Some(BaseResult::compared(0x80, 0, 5)),
            "field code {code} skips excluded personal numbers"
        );
    }
    assert_eq!(host.character_parameter(7, 0, 12, Some(99)), Some(99));
    assert!(host.accuracy_fault().is_none());
    assert!(host.world.session_seed.is_none());
}

#[test]
fn ready_battle_status_conditions_own_the_native_missing_character_result() {
    use lycoris_engine::{accuracy::AccuracyPolicy, world::application::ProcessTask};

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.policy.accuracy, AccuracyPolicy::Strict);
    world.application.records[0] = ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..Default::default()
    };
    assert_eq!(world.application.task_readiness(4), 4);
    assert!(world.battle.characters.is_empty());
    assert!(world.session_seed.is_none());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    // SieveByNumberID NULL exits before personal-data access: USA289FA8,
    // 289CEC and289310. Condition07 still packs the signed comparison.
    for code in [0u32, 1, 12] {
        assert_eq!(
            host.condition_base(7, (code << 16) | 7, 5, &ConditionSlots::new(&[], 0)),
            Some(BaseResult::compared(0x80, 0, 5)),
            "ready battle code {code} owns the missing-character result"
        );
    }
    assert!(host.accuracy_fault().is_none());
    assert_eq!(host.world.stats().condition_bases_answered, 3);
}

#[test]
fn base_0x05_answers_the_choice() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // byte 0 bit 0 clear: the cursor word. This is a **comparing** base, so
    // the answer is `left`/`right` under control bit 7 and not a predicate.
    let cursor = ask(&mut world, &mut assets, 0x05, 0, 0)
        .ok_or_else(|| io::Error::other("base 0x05 is owned"))?;
    assert_ne!(cursor.control & 0x80, 0, "base 0x05 compares");
    assert_eq!(cursor.left, 0, "dialogue runtime seeds +0x110 zero");
    assert_eq!(cursor.right, 0);
    // byte 0 bit 0 set is the clock arm, `(int)(float)gpTalk+0x124`.
    let clock = ask(&mut world, &mut assets, 0x05, 1, 0)
        .ok_or_else(|| io::Error::other("base 0x05 is owned"))?;
    assert_eq!(clock.left, 0, "no choice has been open");
    Ok(())
}

/// An abstraction code other than the current character still needs party or
/// talk state, and a variant of 200 or more indexes the slot's locals.
#[test]
fn an_unresolvable_character_reference_is_refused() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    assert!(ask(&mut world, &mut assets, 0x0e, 9901, 0).is_none());
    assert!(ask(&mut world, &mut assets, 0x0e, 0x00c8_0425, 0).is_none());
    // Number 0 is the slot defaults, which the interpreter publishes.
    world.slot_defaults = (1061, 1);
    assert!(!answered(ask(&mut world, &mut assets, 0x0e, 0, 0))?);
    Ok(())
}

#[test]
fn base_0x03_answers_the_pad() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    let idle = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(idle.ret, 0, "no button, no direction");
    assert_eq!(idle.control & 0x80, 0, "a predicate never sets bit 7");
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.pad_is_session_input")
    );
    // One queued session input is one Run's worth of held-and-edge bits.
    world.push_window_input(lycoris_engine::message::WindowInput::Down);
    world.set_tick(world.tick() + 1);
    let pressed = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(pressed.ret, 1, "down is a direction on the edge word");

    world.set_tick(world.tick() + 1);
    let after = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(after.ret, 0);
    assert_eq!(world.pad.inputs, 1);
    assert_eq!(world.pad.policy_presses, 0);
    assert_eq!(world.pad.answered, 3);
    Ok(())
}

#[test]
fn base_0x10_counts_the_characters_items() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // Event 516/1 payload byte 4156: character 0x26AC, item 0x152 (338),
    // byte 3 zero so the packed comparator would be `==` and `right` word1.
    assert!(ask(&mut world, &mut assets, 0x10, 0x0054_a6ac, 0).is_none());
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.item_count_unseeded")
    );

    for (word0, item) in [
        (0x0054_a6acu32, 0x152u32),
        (0x0035_0000, 0x00d4),
        (0x0088_8000, 0x0222),
    ] {
        assert_eq!((word0 >> 14) & 0x3fff, item);
    }
    Ok(())
}

#[test]
fn strict_null_actor_condition_branches_do_not_require_unreached_assets() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    let slots = ConditionSlots::new(&[], 0);
    let distance = host.condition_base(6, 7, 0x4000_0000, &slots).unwrap();
    assert_eq!(distance.ret, 0, "null subject precedes the stand operand");
    assert!(host.accuracy_fault().is_none());
    let height = host.condition_base(0x12, 7, 5, &slots).unwrap();
    assert_eq!(height.left, 0);
    assert_eq!(height.right, 5);
    assert!(
        host.accuracy_fault().is_none(),
        "null subject precedes landscape access"
    );
}
