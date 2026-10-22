use super::*;
use crate::{
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    commands::{DecodedCommand, request::RequestOrigin},
    rng::EngineRandom,
    world::{MapResource, PlaybackPolicy},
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
