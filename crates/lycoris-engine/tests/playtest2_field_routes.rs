//! Native services used by the authored map394 sand and ladder scripts.
use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::{ActorId, CreateOutcome},
    checkpoint::WorldState,
    defaults::ScriptDefaults,
    event_values::ScriptValues,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::{ConditionSlots, ScriptHost, ScriptSlot},
    movement::TickInput,
    placement::Vector3,
    script::Cursor,
    trigger_entry::{STAND_ROTATION_SCALE_BITS, StandPose},
    wait::{TRIGGER_SLOTS, TriggerRecord},
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::{io, sync::Arc};

struct Map394;
impl EventAssets for Map394 {
    fn map_stand_position(&mut self, map: u32, stand: u32) -> io::Result<Option<StandPose>> {
        // USA map394 600/5~0 RLF2: actual authored ladder stands; +Y is down.
        let scale = f32::from_bits(STAND_ROTATION_SCALE_BITS);
        Ok((map == 394).then(|| match stand {
            30 => StandPose {
                authored: [2429.0, 3273.0, -689.0],
                rotation: [0.0, 3242.0 * scale, 0.0],
                empty: false,
            },
            80 => StandPose {
                authored: [2357.0, 2298.0, -669.0],
                rotation: [0.0, 1194.0 * scale, 0.0],
                empty: false,
            },
            _ => StandPose {
                authored: [0.0; 3],
                rotation: [0.0; 3],
                empty: true,
            },
        }))
    }
}

fn seeded_world() -> io::Result<World> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "playtest2-field-routes".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let config = &mut seed.ready_mut().unwrap().state.config;
    config.set_current_character(22);
    config.set_party([22, 23, 0, 0, 0]);
    world.install_session_seed(seed.ready().unwrap().clone());
    Ok(world)
}

fn actor(world: &mut World, number: u32, variant: u32) -> io::Result<ActorId> {
    match world.actors.create(number, variant, None, 0)? {
        CreateOutcome::Created(id) => Ok(id),
        outcome => Err(io::Error::other(format!("actor creation: {outcome:?}"))),
    }
}

#[test]
fn common_character_move_wait_holds_until_arrival_and_restores_future() -> io::Result<()> {
    for (reference, number, variant) in [(9900, 22, 3), (9902, 23, 0)] {
        let mut world = seeded_world()?;
        let id = actor(&mut world, number, variant)?;
        let character = world.actors.get_mut(id).unwrap();
        assert_eq!(
            character
                .movement
                .move_position([0.0; 3], [12.0, 6.0, -3.0], 6.0, 1.0),
            0
        );
        let snapshot = WorldState::capture(&world);
        let original = TriggerRecord {
            kind: 6,
            flags: 2,
            payload: reference | (variant << 16),
            ..TriggerRecord::default()
        };
        let mut trajectories = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                snapshot.restore(&mut world)?;
            }
            let mut trajectory = Vec::new();
            for tick in 0..12 {
                let mut record = original;
                let held = WorldHost {
                    world: &mut world,
                    assets: &mut Map394,
                }
                .check_trigger_mut(&mut record);
                assert_eq!(
                    record, original,
                    "native Checking does not rewrite SCR_DATA"
                );
                assert!(held.is_some());
                if tick == 0 {
                    assert_eq!(
                        held,
                        Some(true),
                        "raw common default must still find the moving actor"
                    );
                }
                trajectory.push((held, world.seeded_digest("playtest2-future".into())));
                let character = world.actors.get_mut(id).unwrap();
                let result = character.movement.run(&TickInput {
                    sync_count: 1.0,
                    position: character.placement.position.as_array(),
                    posture_yaw: 0.0,
                    root_delta: [0.0; 3],
                    collision_attribute: 0,
                    idle_request: None,
                    motion_switch_present: false,
                });
                if let Some(position) = result.world_position {
                    character.placement.position =
                        Vector3::new(position[0], position[1], position[2]);
                }
            }
            assert_eq!(trajectory.last().unwrap().0, Some(false));
            assert_eq!(
                world.actors.get(id).unwrap().placement.position.as_array(),
                [12.0, 6.0, -3.0]
            );
            trajectories.push(trajectory);
        }
        assert_eq!(
            trajectories[0], trajectories[1],
            "restored waits and motion must produce the same future digests"
        );
    }
    Ok(())
}

#[test]
fn ladder_parameter_38_reads_terrain_byte_and_preserves_collision_word() -> io::Result<()> {
    let mut world = seeded_world()?;
    let id = actor(&mut world, 22, 3)?;
    let character = world.actors.get_mut(id).unwrap();
    character.collision_present = true;
    character.floor.land_normal = 0xa51e_7b02;
    let saved = WorldState::capture(&world);
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut Map394,
    };
    assert_eq!(host.character_parameter(9900, 3, 38, None), Some(30));
    assert_eq!(
        host.character_parameter(9900, 0, 38, None),
        Some(0),
        "variant remains selected"
    );
    assert_eq!(
        host.character_parameter(22, 3, 38, Some(80)),
        Some(0),
        "native store is inert"
    );
    assert_eq!(
        host.world.actors.get(id).unwrap().floor.land_normal,
        0xa51e_7b02
    );
    host.world.actors.get_mut(id).unwrap().collision_present = false;
    assert_eq!(host.character_parameter(22, 3, 38, None), Some(0));
    saved.restore(host.world)?;
    assert_eq!(host.character_parameter(22, 3, 38, None), Some(30));
    assert_eq!(host.character_parameter(23, 0, 38, None), Some(0));
    assert_eq!(
        host.character_parameter(9988, 0, 38, None),
        Some(0),
        "codes outside native common range remain literal misses"
    );
    assert_eq!(
        host.check_trigger(TriggerRecord {
            kind: 6,
            flags: 2,
            payload: 9988,
            ..TriggerRecord::default()
        }),
        Some(false)
    );
    Ok(())
}

#[test]
fn map394_ladder_guard_selects_authored_stands_from_live_collision() -> io::Result<()> {
    let mut world = seeded_world()?;
    world.map.displayed = Some(394);
    world.field_active = true;
    let id = actor(&mut world, 22, 0)?;
    let character = world.actors.get_mut(id).unwrap();
    character.collision_present = true;
    character.floor.land_normal = 0x051e_0002;
    character.placement.position = Vector3::new(2344.6746, 2301.1792, -668.6030);
    character.placement.posture.yaw = 1.7997742;
    let mut caller = ScriptSlot {
        invocation: Arc::new(()),
        index: 0,
        defaults: ScriptDefaults {
            status: 0x43,
            character: 22,
            variant: 0,
            object_name: [0; 16],
        },
        values: ScriptValues {
            local: [0; 10],
            mode: 0,
        },
        script_number: 1,
        payload: None,
        cursor: Cursor(None),
        word_2c: 0,
        last_signal: None,
        schedule_percent: 0.0,
        pause_mask: 0,
        triggers: [None; TRIGGER_SLOTS],
        float_slot: [0; 4],
        angle_slot: [0; 4],
    };
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut Map394,
    };
    caller.values.local[0] = host.character_parameter(22, 0, 38, None).unwrap();
    caller.values.local[1] = caller.values.local[0] + 50;
    assert_eq!(&caller.values.local[..2], &[30, 80]);
    // Actual 600/2~0/1 guards at304 and320, using EV1000 and EV1001.
    let guards = |host: &mut WorldHost<'_>, caller: &ScriptSlot| {
        let slots = [caller.clone()];
        let view = ConditionSlots::new(&slots, 0);
        (
            host.condition_base(6, 0xe800_0000, 0x4064_0003, &view)
                .unwrap()
                .ret,
            host.condition_base(9, 0xe900_0000, 0x2b40_0003, &view)
                .unwrap()
                .ret,
        )
    };
    assert_eq!(
        guards(&mut host, &caller),
        (0, 1),
        "upper endpoint is far from stand30 and faces stand80"
    );
    caller.values.local[0] = 0;
    caller.values.local[1] = 50;
    assert_eq!(
        guards(&mut host, &caller),
        (0, 0),
        "a missing getter selects empty stands and rejects the climb"
    );
    Ok(())
}
