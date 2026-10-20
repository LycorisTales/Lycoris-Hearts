use super::*;
use crate::{
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    commands::{DecodedCommand, request::RequestOrigin},
    interpreter::ScriptSlot,
    rng::EngineRandom,
    script::Cursor,
    wait::TriggerRecord,
    world::{MapResource, PlaybackPolicy, WorldHost},
};
use lycoris_core::GameBuild;

fn group(number: u16, revival: u8, flags: &[u16]) -> Group {
    Group {
        number,
        attributes: 0,
        revival,
        default_live: 0,
        flags: flags.to_vec(),
    }
}

fn file(groups: &[Group]) -> Vec<u8> {
    let mut bytes = vec![0; 12];
    bytes[8..12].copy_from_slice(&(groups.len() as u32).to_le_bytes());
    for group in groups {
        bytes.extend(group.number.to_le_bytes());
        bytes.extend([group.attributes, group.revival]);
        bytes.extend((group.flags.len() as u16).to_le_bytes());
        bytes.extend(group.default_live.to_le_bytes());
        bytes.extend(group.flags.iter().flat_map(|flag| flag.to_le_bytes()));
        if group.flags.len() & 1 != 0 {
            bytes.extend([0; 2]);
        }
    }
    bytes
}

fn interpreter() -> Interpreter {
    Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    )
}

fn staged_world() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 1 { 222 } else { 0 },
        status: 0,
        flags: 0,
        resource: (index == 1).then_some(MapResource {
            serial: 1,
            map: 222,
            disk: None,
        }),
    }));
    world
}

struct PreparedOnly;
impl EventAssets for PreparedOnly {
    fn chara_put_groups(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        panic!("resident Command44 must use prepared field-manager data")
    }
}

fn command44(world: &mut World, interpreter: &mut Interpreter) -> io::Result<()> {
    let command = DecodedCommand {
        offset: 12,
        header: 0x007f_0044,
        opcode: 0x44,
        argument: 0x7f,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    interpreter.with_script_value_access(0, |values| {
        world.background_command(
            &mut PreparedOnly,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 1,
                script: 7,
            },
            &command,
            values,
        )
    })
}

#[test]
fn partial_selection_scans_from_each_draw_and_full_counts_do_not_draw() {
    let group = Group {
        number: 7,
        attributes: 1,
        revival: 0,
        default_live: 2,
        flags: vec![10, 11, 12, 13],
    };
    let mut flags = EventFlags::from_words([0; 256]);
    let mut draws = 0;
    set(&group, 2, &mut flags, |n| {
        assert_eq!(n, 4);
        draws += 1;
        2
    });
    assert_eq!(draws, 2);
    assert!(flags.get(12) && flags.get(13));
    set(&group, 0, &mut flags, |_| panic!("clear must not draw"));
    set(&group, 4, &mut flags, |_| panic!("fill must not draw"));
    assert_eq!(live(&group, &flags), 4);
}

#[test]
fn file182_revival_byte_is_separate_from_shuffle_attributes_and_aligned_flags() -> io::Result<()> {
    let mut first = group(91, 0x82, &[101, 102, 103]);
    first.attributes = 1;
    first.default_live = 2;
    let second = group(2, 1, &[201, 202]);
    let groups = [first, second];
    assert_eq!(parse(&file(&groups))?, groups);
    let mut owner = FieldManager::default();
    owner.prepare(Some(&file(&groups)))?;
    owner.register();
    let saved = owner.clone();
    assert_eq!(
        owner.prepare(Some(&[0; 4])).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        owner, saved,
        "failed source admission must retain the registered owner"
    );
    Ok(())
}

#[test]
fn revival_obeys_full_u8_selector_and_only_native_modes_one_and_two() {
    let groups = [
        group(0, 0x80, &[10]),
        group(1, 0x81, &[11, 12]),
        group(2, 0x82, &[20, 21, 22]),
        group(3, 0x83, &[30]),
        group(4, 0xff, &[40]),
        group(5, 1, &[50]),
        group(6, 2, &[60, 61, 62]),
    ];
    let mut flags = EventFlags::from_words([0; 256]);
    let mut bounds = Vec::new();
    revive(&groups, 0x80, &mut flags, |bound| {
        bounds.push(bound);
        2
    });
    assert_eq!(bounds, [3]);
    assert!(flags.get(11) && flags.get(12) && flags.get(22));
    for id in [10, 20, 21, 30, 40, 50, 60, 61, 62] {
        assert!(!flags.get(id), "unexpected revival of flag{id}");
    }
    let saved = flags.clone();
    revive(&groups, 0x81, &mut flags, |_| {
        panic!("the argument is not masked")
    });
    assert_eq!(flags, saved);
    revive(&groups, 0, &mut flags, |bound| {
        assert_eq!(bound, 3);
        1
    });
    assert!(flags.get(50) && flags.get(61));
    assert!(!flags.get(60) && !flags.get(62));
}

#[test]
fn overlapping_groups_read_prior_source_order_writes_before_partial_cyclic_draw() {
    // Numbers are deliberately descending: native Revival scans source rows,
    // not a lookup sorted by group number. The second group sees flag10 live.
    let groups = [group(9, 0x81, &[10, 11, 12]), group(2, 0x82, &[10, 13, 14])];
    let mut flags = EventFlags::from_words([0; 256]);
    let mut draws = 0;
    revive(&groups, 0x80, &mut flags, |bound| {
        draws += 1;
        assert_eq!(bound, 3);
        0 // occupied index0 must cyclically scan forward to index1.
    });
    assert_eq!(draws, 1);
    assert_eq!(live(&groups[0], &flags), 3);
    assert_eq!(live(&groups[1], &flags), 2);
    assert!(flags.get(13));
    assert!(!flags.get(14));
}

#[test]
fn last_missing_member_and_full_or_empty_groups_do_not_consume_random() {
    let groups = [group(1, 0x82, &[10, 11, 12]), group(2, 0x82, &[])];
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(10, true);
    flags.set(12, true);
    for _ in 0..2 {
        revive(&groups, 0x80, &mut flags, |_| {
            panic!("clamped full counts use the direct setter")
        });
        assert_eq!(live(&groups[0], &flags), 3);
    }
}

#[test]
fn prepared_group_data_does_not_register_class_two_and_retirement_releases_it() -> io::Result<()> {
    let mut owner = FieldManager::default();
    owner.prepare(Some(&file(&[group(1, 0x81, &[10])])))?;
    assert!(owner.retained_bytes() > 0);
    assert!(!owner.registered());
    owner.revive(0x80, None)?; // native NULL manager, even with admitted bytes
    owner.register();
    assert_eq!(
        owner.revive(0x80, None).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    owner.retire();
    assert!(!owner.registered());
    assert_eq!(owner.retained_bytes(), 0);
    owner.revive(0x80, None)?;
    owner.register();
    assert_eq!(
        owner.revive(0x80, None).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    owner.prepare(Some(&file(&[group(2, 0x83, &[20]), group(3, 0x82, &[])])))?;
    owner.register();
    owner.revive(0x80, None)?; // no native flag/RNG access for these rows
    Ok(())
}

#[test]
fn accepted_command44_revives_immediately_and_replays_the_shared_rng_after_checkpoint()
-> io::Result<()> {
    let groups = [group(1, 0x81, &[11, 12]), group(2, 0x82, &[20, 21, 22])];
    let mut world = staged_world();
    world.chara_put_manager.prepare(Some(&file(&groups)))?;
    world.chara_put_manager.register();
    let acquisition = world.battle.acquisition.clone();
    let mut machine = interpreter();
    machine.flags.set(20, true);
    let mut expected_rng = machine.random.clone();
    let start = expected_rng.draw() as usize % 3;
    let enabled = [20u32, 21, 22]
        .into_iter()
        .cycle()
        .skip(start)
        .take(3)
        .find(|id| *id != 20)
        .unwrap();
    let saved_world = WorldState::capture(&world);
    let saved_machine = machine.transaction_snapshot();
    let before = world.seeded_digest("field-class2-revival".into());
    let mut after = None;
    for replay in [false, true] {
        if replay {
            saved_world.restore(&mut world)?;
            machine = saved_machine.transaction_snapshot();
            assert_eq!(world.seeded_digest("field-class2-revival".into()), before);
        }
        command44(&mut world, &mut machine)?;
        assert!(
            world.map.transition.is_some(),
            "revival occurs at acceptance, before map completion"
        );
        let wait = world.pending_map_wait.unwrap();
        assert_eq!((wait.kind, wait.flags), (9, 0));
        assert!(machine.flags.get(11) && machine.flags.get(12) && machine.flags.get(enabled));
        assert_eq!(live(&groups[1], &machine.flags), 2);
        assert_eq!(machine.random, expected_rng);
        assert_eq!(world.battle.acquisition, acquisition);
        assert!(
            !world
                .diagnostics()
                .iter()
                .any(|row| row.code == "session.battle.drop_sort_unowned")
        );
        let digest = world.seeded_digest("field-class2-revival".into());
        if let Some(expected) = after.as_ref() {
            assert_eq!(&digest, expected);
        } else {
            after = Some(digest);
        }
    }
    // A refused second request cannot execute the tail, even if flags changed.
    machine.flags.set(enabled, false);
    let flags = machine.flags.clone();
    command44(&mut world, &mut machine)?;
    assert_eq!(machine.flags, flags);
    assert_eq!(machine.random, expected_rng);
    Ok(())
}

#[test]
fn command44_refusal_and_unregistered_cached_manager_do_not_touch_flags_or_rng() -> io::Result<()> {
    for staged in [false, true] {
        let mut world = if staged {
            staged_world()
        } else {
            World::new(GameBuild::Usa, PlaybackPolicy::default())
        };
        world
            .chara_put_manager
            .prepare(Some(&file(&[group(1, 0x82, &[10, 11, 12])])))?;
        if !staged {
            world.chara_put_manager.register();
        }
        // Neither field_active nor initialized persons substitute for the
        // registration done only at the actual native Step0 state1 gate.
        world.field_active = true;
        world.persons.initialized = true;
        let mut machine = interpreter();
        let before_flags = machine.flags.clone();
        let before_rng = machine.random.clone();
        command44(&mut world, &mut machine)?;
        assert_eq!(machine.flags, before_flags);
        assert_eq!(machine.random, before_rng);
        assert_eq!(world.map.transition.is_some(), staged);
        assert_eq!(world.pending_map_wait.is_some(), staged);
    }
    Ok(())
}

#[test]
fn manager_policy_and_registration_are_digest_and_checkpoint_owned() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let groups = [group(9, 0x81, &[10, 11]), group(2, 0x82, &[10, 12, 13])];
    world.chara_put_manager.prepare(Some(&file(&groups)))?;
    let prepared = world.seeded_digest("field-manager".into());
    world.chara_put_manager.register();
    let registered = world.seeded_digest("field-manager".into());
    assert_ne!(prepared, registered);
    let saved = WorldState::capture(&world);
    let retained = saved.retained_bytes();
    let mut altered = groups.clone();
    altered[1].revival = 0x81;
    world.chara_put_manager.prepare(Some(&file(&altered)))?;
    world.chara_put_manager.register();
    assert_ne!(world.seeded_digest("field-manager".into()), registered);
    world.chara_put_manager.retire();
    assert!(WorldState::capture(&world).retained_bytes() < retained);
    saved.restore(&mut world)?;
    assert_eq!(world.chara_put_manager, saved.chara_put_manager);
    assert_eq!(world.seeded_digest("field-manager".into()), registered);
    Ok(())
}

#[test]
fn authored_command44_tail_executes_with_a_full_native_wait_table() -> io::Result<()> {
    for full in [false, true] {
        let mut world = staged_world();
        world
            .chara_put_manager
            .prepare(Some(&file(&[group(1, 0x81, &[10])])))?;
        world.chara_put_manager.register();
        let words = [
            0x01445645u32,
            3,
            0,
            0x807f0044, // Command44, keep-going
            0x80810205,
            10,
            1, // very next authored predicate reads revived flag
            0x80010110,
            0x00010000 | 1234,
            0x2e, // yield without ending/clearing the native slot
        ];
        let mut machine = interpreter();
        let mut slot = ScriptSlot::empty(0);
        slot.defaults.status = 1;
        slot.script_number = 7;
        slot.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        slot.cursor = Cursor(Some(12));
        if full {
            slot.triggers.fill(Some(TriggerRecord {
                kind: 1,
                argument: 0x40,
                payload: 100.0f32.to_bits(),
                ..Default::default()
            }));
        }
        *machine.slot_mut(0).unwrap() = slot;
        let before_rng = machine.random.clone();
        machine.run(&mut WorldHost {
            world: &mut world,
            assets: &mut PreparedOnly,
        })?;
        assert!(machine.flags.get(10) && machine.flags.get(1234));
        assert_eq!(
            machine.random, before_rng,
            "mode1 fills directly without RNG"
        );
        assert!(world.map.transition.is_some());
        let waits = &machine.slots()[0].triggers;
        if full {
            assert!(waits.iter().flatten().all(|wait| wait.kind == 1));
            assert!(
                waits
                    .iter()
                    .flatten()
                    .all(|wait| wait.payload == 99.0f32.to_bits())
            );
            assert!(waits.iter().all(Option::is_some));
        } else {
            assert!(
                waits
                    .iter()
                    .flatten()
                    .any(|wait| wait.kind == 9 && wait.flags == 0)
            );
        }
    }
    Ok(())
}

struct GroupFile(Arc<[u8]>);
impl EventAssets for GroupFile {
    fn chara_put_groups(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(Arc::clone(&self.0)))
    }
}

#[test]
fn new_game_defaults_raise_nonzero_rows_through_the_native_setter() -> io::Result<()> {
    // USA file182 rows 450 (Tsuchinoko, eight flags, default1) and 451
    // (Killer Queen 0x17EB, default1; script 1000 never resets it), plus a
    // partially live row and a default0 row InitializeDefaultLiveFlags skips.
    let mut tsuchinoko = group(450, 0, &[10, 11, 12, 13, 14, 15, 16, 17]);
    tsuchinoko.attributes = 1;
    tsuchinoko.default_live = 1;
    let mut queen = group(451, 0, &[20]);
    queen.default_live = 1;
    let mut partial = group(453, 1, &[30, 31, 32]);
    partial.attributes = 1;
    partial.default_live = 2;
    let idle = group(9, 0, &[40, 41]);
    let rows = [tsuchinoko.clone(), queen, partial.clone(), idle];
    let mut assets = GroupFile(Arc::from(file(&rows)));
    // No registration: Step0 route1 uses CGame+3C after AddCharacterSubManager.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut machine = interpreter();
    machine.flags.set(31, true);
    let mut expected = machine.random.clone();
    let first = expected.draw() % 8;
    let _ = expected.draw(); // row453: one draw from one live to two
    world.initialize_default_chara_put_live_flags(&mut assets, &mut machine)?;
    assert_eq!(live(&tsuchinoko, &machine.flags), 1);
    assert!(machine.flags.get(10 + first));
    assert!(machine.flags.get(20), "a full default fills without Random");
    assert_eq!(live(&partial, &machine.flags), 2);
    assert!(machine.flags.get(31), "the current live count is the start");
    assert!(!machine.flags.get(40) && !machine.flags.get(41));
    assert_eq!(machine.random, expected);
    Ok(())
}

#[test]
fn schedule_rebuild_revival_zero_fills_mode_one_rows_without_random() -> io::Result<()> {
    // USA row 453 (map 394 Fire Cells) is file182's only revival byte, 0x01.
    let fire = group(453, 1, &[30, 31, 32]);
    let resident = group(7, 0x81, &[50, 51]);
    let mut assets = GroupFile(Arc::from(file(&[fire.clone(), resident])));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut machine = interpreter();
    machine.flags.set(31, true);
    let rng = machine.random.clone();
    world.revive_chara_put_live_flags(&mut assets, &mut machine, 0)?;
    assert_eq!(live(&fire, &machine.flags), 3);
    assert!(
        !machine.flags.get(50) && !machine.flags.get(51),
        "0x80 rows belong to Revival(0x80)"
    );
    assert_eq!(machine.random, rng, "mode1 fills directly without Random");
    Ok(())
}

fn registered_world() -> io::Result<World> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.chara_put_manager.prepare(Some(&file(&[])))?;
    world.chara_put_manager.register();
    Ok(world)
}

fn capture_battle_life_flag(world: &mut World, character: u16, variant: u16) -> io::Result<()> {
    world.slot_defaults = (character, variant);
    world.prepare_battle_transition(
        &DecodedCommand {
            offset: 12,
            header: 0x16,
            opcode: 0x16,
            argument: 0,
            operand_count: 7,
            keep_going: false,
            operands: vec![388, 0, 9, 0, 5, 0, 0],
        },
        None,
    )
}

#[test]
fn life_bindings_require_the_registered_native_submanager_and_keep_conflicts() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.chara_put_manager.prepare(Some(&file(&[])))?;
    // E0's NULL branch precedes even its identity/flag guard.
    assert!(world.attach_life_flag_record(0, 0, 0));
    assert!(world.attach_life_flag_record(261, 3, 700));
    assert!(world.chara_put.is_empty());
    assert!(world.diagnostics().is_empty());
    capture_battle_life_flag(&mut world, 261, 3)?;
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .field_life_flag,
        -1
    );

    world.chara_put_manager.register();
    assert!(world.attach_life_flag_record(261, 0x103, 700));
    assert!(world.attach_life_flag_record(261, 3, 700));
    assert!(!world.attach_life_flag_record(261, 0x203, 701));
    assert_eq!(world.chara_put.len(), 1);
    assert_eq!(world.chara_put_life_flag(261, 0x303), 700);
    assert!(!world.attach_life_flag_record(261, 3, 0));
    assert!(!world.attach_life_flag_record(0x10cd, 3, 700));
    capture_battle_life_flag(&mut world, 261, 0x103)?;
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .field_life_flag,
        700
    );

    world.retire_field_chara_put_manager();
    capture_battle_life_flag(&mut world, 261, 3)?;
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .field_life_flag,
        -1
    );
    Ok(())
}

#[test]
fn native_first_free_slot_precedes_later_duplicates_and_capacity_is_196() -> io::Result<()> {
    use crate::world::CharaPutRecord;
    let mut world = registered_world()?;
    world.chara_put = vec![
        CharaPutRecord {
            character: 12,
            variant: 0,
            flag: 600,
        },
        CharaPutRecord {
            character: 13,
            variant: 0,
            flag: 601,
        },
    ];
    assert!(world.detach_life_flag_record(12, 0));
    assert_eq!(world.chara_put[0], CharaPutRecord::default());
    assert!(world.attach_life_flag_record(13, 0, 602));
    assert_eq!(world.chara_put_life_flag(13, 0), 602);
    assert_eq!(world.chara_put[1].flag, 601);
    assert!(world.detach_life_flag_record(13, 0));
    assert_eq!(world.chara_put_life_flag(13, 0), 601);

    world.chara_put = (1..=crate::actors::ACTOR_SLOTS)
        .map(|number| CharaPutRecord {
            character: number as u16,
            variant: 0,
            flag: 800,
        })
        .collect();
    let full = world.chara_put.clone();
    assert!(!world.attach_life_flag_record(1000, 0, 801));
    assert_eq!(world.chara_put, full);
    assert!(world.attach_life_flag_record(196, 0, 800));
    assert!(!world.attach_life_flag_record(196, 0, 801));
    assert!(world.detach_life_flag_record(99, 0));
    assert!(world.attach_life_flag_record(1000, 0, 801));
    assert_eq!(world.chara_put.len(), crate::actors::ACTOR_SLOTS);
    assert_eq!(world.chara_put[98].character, 1000);
    Ok(())
}

#[test]
fn physical_release_keeps_captured_flag_and_model_detach_keeps_live_binding_on_replay()
-> io::Result<()> {
    let mut world = registered_world()?;
    world.actors.create(261, 0x103, None, 0)?;
    let actor = world.actors.find(261, 0x103).unwrap();
    world.actors.get_mut(actor).unwrap().data_attached = true;
    assert!(world.attach_life_flag_record(261, 3, 700));
    capture_battle_life_flag(&mut world, 261, 3)?;
    let mut machine = interpreter();
    machine.flags.set(700, true);
    let saved = WorldState::capture(&world);
    let machine_before = machine.transaction_snapshot();
    let before_rng = machine.random.clone();
    let before = world.seeded_digest("native-physical-placement-release".into());
    let mut after = None;
    for replay in [false, true] {
        if replay {
            saved.restore(&mut world)?;
            machine = machine_before.transaction_snapshot();
            assert_eq!(
                world.seeded_digest("native-physical-placement-release".into()),
                before
            );
        }
        assert!(world.detach_actor_model_with_scripts(
            &mut crate::world::NoAssets,
            Some(&mut machine),
            actor
        )?);
        assert!(world.actors.get(actor).is_some());
        assert_eq!(world.chara_put_life_flag(261, 3), 700);
        assert!(world.remove_actor_with_scripts(
            &mut crate::world::NoAssets,
            Some(&mut machine),
            actor
        )?);
        assert_eq!(world.chara_put_life_flag(261, 3), -1);
        assert_eq!(world.chara_put[0], crate::world::CharaPutRecord::default());
        assert_eq!(
            world
                .battle_transition
                .preparation
                .decoded
                .settings
                .field_life_flag,
            700
        );
        assert!(machine.flags.get(700));
        assert_eq!(machine.random, before_rng);
        world.actors.create(261, 0x103, None, 1)?;
        let recreated = world.actors.find(261, 0x103).unwrap();
        assert_eq!(recreated.index, actor.index);
        assert_ne!(recreated.generation, actor.generation);
        assert!(world.attach_life_flag_record(261, 3, 701));
        assert_eq!(world.chara_put_life_flag(261, 3), 701);
        let digest = world.seeded_digest("native-physical-placement-release".into());
        if let Some(expected) = &after {
            assert_eq!(&digest, expected);
        } else {
            after = Some(digest);
        }
    }
    Ok(())
}

#[test]
fn native_binding_image_and_task_lifetime_survive_checkpoint_without_retaining_stale_rows()
-> io::Result<()> {
    let mut world = registered_world()?;
    assert!(world.attach_life_flag_record(261, 3, 700));
    capture_battle_life_flag(&mut world, 261, 3)?;
    let digest = world.seeded_digest("native-binding-owner".into());
    let saved = WorldState::capture(&world);
    let retained = saved.retained_bytes();
    world.chara_put.resize(
        crate::actors::ACTOR_SLOTS,
        crate::world::CharaPutRecord::default(),
    );
    assert_eq!(world.seeded_digest("native-binding-owner".into()), digest);
    world.chara_put.swap(0, 1);
    assert_ne!(world.seeded_digest("native-binding-owner".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("native-binding-owner".into()), digest);
    world.battle_transition.preparation.decoded.set_locked(true);
    world.battle_retire_field_task(&mut crate::world::NoAssets, &mut interpreter())?;
    assert!(world.chara_put.is_empty());
    assert!(!world.chara_put_manager.registered());
    assert!(WorldState::capture(&world).retained_bytes() < retained);
    capture_battle_life_flag(&mut world, 261, 3)?;
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .field_life_flag,
        700,
        "locked battle setup keeps its already captured flag through field TaskEnd"
    );
    world
        .battle_transition
        .preparation
        .decoded
        .set_locked(false);
    capture_battle_life_flag(&mut world, 261, 3)?;
    assert_eq!(
        world
            .battle_transition
            .preparation
            .decoded
            .settings
            .field_life_flag,
        -1
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("native-binding-owner".into()), digest);
    Ok(())
}
