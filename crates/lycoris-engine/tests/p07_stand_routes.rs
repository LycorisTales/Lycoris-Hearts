use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::{AccuracyPolicy, UnsupportedBehavior},
    actors::CreateOutcome,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    trigger_entry::StandPose,
    world::{EventAssets, PlaybackPolicy, World},
};
use std::io;

#[derive(Default)]
struct Stands {
    reads: Vec<(u32, u32)>,
    person_250: bool,
}
impl EventAssets for Stands {
    fn map_stand_position(&mut self, map: u32, index: u32) -> io::Result<Option<StandPose>> {
        self.reads.push((map, index));
        let position = match (map, index) {
            (303, 7) => Some([125.5, -20.25, 334.75]),
            (303, 259) if self.person_250 => Some([9.0, 10.0, 11.0]),
            (303, 9) => Some([15.0, 16.0, 17.0]),
            _ => None,
        };
        Ok(position.map(|authored| StandPose {
            authored,
            rotation: [0.0; 3],
            empty: false,
        }))
    }
}

fn world(strict: bool) -> io::Result<World> {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: if strict {
                AccuracyPolicy::Strict
            } else {
                AccuracyPolicy::Preview
            },
            ..PlaybackPolicy::default()
        },
    );
    world.map.displayed = Some(303);
    world.slot_defaults = (7, 0);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    // Explicit native mask1 classes in this constructed attached fixture.
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    Ok(world)
}

fn route(codes: &[([i16; 3], bool)]) -> EngineRequest {
    let mut operands = Vec::new();
    for &(point, stand) in codes {
        operands.push(u32::from(point[0] as u16) | (u32::from(point[1] as u16) << 16));
        operands.push(u32::from(point[2] as u16) | (u32::from(stand) << 16));
        operands.push(0x0020_03e8); // 1000 ms, radius 32, motion/type 0
    }
    let count = operands.len() as u8;
    EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 24,
            header: 0x28 | (u32::from(count) << 8),
            opcode: 0x28,
            argument: 0,
            operand_count: count,
            keep_going: false,
            operands,
        },
    })
}

fn points(world: &World) -> Vec<[i16; 3]> {
    let id = world.actors.find(7, 0).expect("actor 7");
    world
        .actors
        .get(id)
        .expect("actor 7 slot")
        .movement
        .points()
        .iter()
        .map(|point| [point.x, point.y, point.z])
        .collect()
}

#[test]
fn resolved_stand_and_literal_zero_reach_move_buffer() -> io::Result<()> {
    let mut world = world(true)?;
    let mut assets = Stands::default();
    world.execute(
        &mut assets,
        route(&[([7, 111, 222], true), ([0, 0, 0], false)]),
    )?;
    assert_eq!(assets.reads, vec![(303, 7)]);
    assert_eq!(points(&world), vec![[125, -20, 334], [0, 0, 0]]);
    let id = world.actors.find(7, 0).unwrap();
    assert!(world.actors.get(id).unwrap().movement.total_distance() > 0.0);
    use lycoris_engine::movement::TickInput;
    let input = TickInput {
        sync_count: 1.0,
        position: [0.0; 3],
        posture_yaw: 0.0,
        root_delta: [0.0; 3],
        collision_attribute: 0,
        idle_request: Some(11),
        motion_switch_present: true,
    };
    let start = world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_start(0x100, 0.0, &input);
    assert_eq!(start.result, 0);
    assert_eq!(start.teleport.unwrap().position, [125.0, -20.0, 334.0]);
    Ok(())
}

#[test]
fn absent_stand_uses_natives_explicit_zero_arm() -> io::Result<()> {
    let mut world = world(true)?;
    let mut assets = Stands::default();
    world.execute(&mut assets, route(&[([8, 111, 222], true)]))?;
    assert_eq!(assets.reads, vec![(303, 8)]);
    assert_eq!(points(&world), vec![[0, 0, 0]]);
    Ok(())
}

#[test]
fn unowned_abstraction_refuses_before_buffer_mutation() -> io::Result<()> {
    let mut world = world(true)?;
    let mut assets = Stands::default();
    world.execute(&mut assets, route(&[([7, 0, 0], true)]))?;
    let before = points(&world);
    for code in [1000, 1011, 1012, 1013] {
        let error = world
            .execute(&mut assets, route(&[([code, 0, 0], true)]))
            .unwrap_err();
        let finding = error
            .get_ref()
            .and_then(|source| source.downcast_ref::<UnsupportedBehavior>())
            .ok_or_else(|| io::Error::other("expected typed strict refusal"))?
            .finding
            .as_str();
        assert_eq!(finding, "AM03");
        assert_eq!(points(&world), before);
    }
    Ok(())
}

#[test]
fn script_local_and_slot_vectors_reach_command_28() -> io::Result<()> {
    use crate::common::{evd, header};
    use lycoris_engine::{
        flags::EventFlags, interpreter::Interpreter, rng::EngineRandom, world::WorldHost,
    };
    use std::sync::Arc;

    for (code, expected) in [
        (1000i16, [125, -20, 334]),
        (1011, [42, -3, 75]),
        (1012, [0, 0, 0]),
        (1013, [88, 6, 99]),
    ] {
        let mut world = world(true)?;
        let mut assets = Stands::default();
        let payload = evd(&[
            0,
            0,
            header(0x28, 3, 0, false),
            u32::from(code as u16) | (111 << 16),
            0x0001_00de,
            0x0020_03e8,
        ]);
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
        {
            let mut host = WorldHost {
                world: &mut world,
                assets: &mut assets,
            };
            let outcome = interpreter.set_prepared_script_number(
                &mut host,
                Arc::from(payload),
                1,
                1,
                7,
                0,
                0.0,
            )?;
            assert_eq!(outcome.slot, Some(0));
        }
        let slot = interpreter
            .slot_mut(0)
            .ok_or_else(|| io::Error::other("calling slot missing"))?;
        slot.values.local[0] = 7;
        slot.float_slot[..3].copy_from_slice(&[
            42.0f32.to_bits(),
            (-3.0f32).to_bits(),
            75.0f32.to_bits(),
        ]);
        slot.angle_slot[..3].copy_from_slice(&[
            88.0f32.to_bits(),
            6.0f32.to_bits(),
            99.0f32.to_bits(),
        ]);
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        assert_eq!(points(&world), vec![expected], "stand code {code}");
        assert_eq!(
            assets.reads,
            if code == 1000 {
                vec![(303, 7)]
            } else {
                Vec::new()
            }
        );
    }
    Ok(())
}

#[test]
fn default_character_exit_stand_tries_250_then_bare() -> io::Result<()> {
    for (first_present, expected, reads) in [
        (true, [9, 10, 11], vec![(303, 259)]),
        (false, [15, 16, 17], vec![(303, 259), (303, 9)]),
    ] {
        let mut world = world(true)?;
        let id = world.actors.find(7, 0).unwrap();
        world.actors.get_mut(id).unwrap().floor.land_normal = 9 << 16;
        let mut assets = Stands {
            person_250: first_present,
            ..Stands::default()
        };
        world.execute(&mut assets, route(&[([1010, 99, 88], true)]))?;
        assert_eq!(assets.reads, reads);
        assert_eq!(points(&world), vec![expected]);
    }
    Ok(())
}

#[test]
fn active_battle_1012_refuses_without_battle_character_searcher() -> io::Result<()> {
    use crate::common::{evd, header};
    use lycoris_engine::{
        flags::EventFlags, interpreter::Interpreter, rng::EngineRandom, world::WorldHost,
    };
    use std::sync::Arc;
    let mut world = world(true)?;
    let mut assets = Stands::default();
    let payload = evd(&[
        0,
        0,
        header(0x28, 3, 0, false),
        1012,
        0x0001_0000,
        0x0020_03e8,
    ]);
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(220, true);
    let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(0));
    interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        Arc::from(payload),
        1,
        1,
        7,
        0,
        0.0,
    )?;
    let error = interpreter
        .run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })
        .unwrap_err();
    let finding = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<UnsupportedBehavior>())
        .ok_or_else(|| io::Error::other("expected typed strict refusal"))?
        .finding
        .as_str();
    assert_eq!(finding, "AM03");
    assert!(points(&world).is_empty());
    Ok(())
}
