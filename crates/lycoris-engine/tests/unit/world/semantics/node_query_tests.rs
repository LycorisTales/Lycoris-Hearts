use super::*;
use crate::{
    dynamics::{self, NodeChannels, Skeleton},
    flags::EventFlags,
    interpreter::Interpreter,
    placement::Posture,
    rng::EngineRandom,
};
use lycoris_core::{DiskIndex, GameBuild};

fn fixture(build: GameBuild) -> io::Result<(World, Interpreter, ActorId)> {
    let mut world = World::new(build, super::super::PlaybackPolicy::default());
    let CreateOutcome::Created(actor) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor creation failed");
    };
    let entry = world.actors.get_mut(actor).unwrap();
    entry.data_attached = true;
    entry.placement.position = Vector3::new(11.75, -24.5, 8.25);
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.slot_mut(0).unwrap().defaults.character = 7;
    Ok((world, interpreter, actor))
}

fn query(
    world: &mut World,
    interpreter: &mut Interpreter,
    selector: u8,
    name: Option<&str>,
    combine: u8,
) -> io::Result<()> {
    let mut operands = vec![7, (u32::from(selector) << 16) | 1000];
    let argument = 1 | (combine << 2) | if name.is_some() { 2 } else { 0 };
    if let Some(name) = name {
        let mut bytes = [0_u8; 16];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        operands.extend(
            bytes
                .chunks_exact(4)
                .map(|word| u32::from_le_bytes(word.try_into().unwrap())),
        );
    }
    let command = DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0x36,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands,
    };
    interpreter.with_script_value_access(0, |values| {
        world.actor_semantics_command_with_values(
            &mut super::super::NoAssets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            },
            &command,
            values,
        )
    })
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
}

fn name(text: &str) -> [u8; crate::animation_driver::TRACK_NAME_BYTES] {
    let mut bytes = [0; crate::animation_driver::TRACK_NAME_BYTES];
    bytes[..text.len()].copy_from_slice(text.as_bytes());
    bytes
}

fn graph(world: &mut World, actor: ActorId, yaw: f32, scale: [f32; 3]) -> io::Result<()> {
    let root = NodeChannels {
        position: [2.0, 3.0, 4.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: dynamics::IDENTITY,
        runtime_root: false,
    };
    let child = NodeChannels {
        position: [5.0, 6.0, 7.0],
        rotation: dynamics::root_quaternion([0.0, yaw, 0.0]),
        scale,
        ..root
    };
    world.attach_graphs.push(super::super::AttachNodeGraph {
        actor,
        disk: DiskIndex(0),
        selector: None,
        names: vec![name("root"), name("tip")],
        skeleton: Some(Box::new(Skeleton::new(
            &[root, child],
            &[None, Some(0)],
            dynamics::IDENTITY,
        )?)),
        track_nodes: Vec::new(),
        track_clip: None,
        posed_this_run: false,
    });
    Ok(())
}

#[test]
fn unnamed_position_queries_write_all_lanes_without_a_node_graph() -> io::Result<()> {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let (mut world, mut interpreter, _) = fixture(build)?;
        for selector in 1..=6 {
            query(&mut world, &mut interpreter, selector, None, 0)?;
            let slot = &interpreter.slots()[0];
            assert_eq!(
                slot.float_slot.map(f32::from_bits),
                [11.75, -24.5, 8.25, 1.0]
            );
            assert_eq!(
                slot.values.local[0] as i32,
                [11, -24, 8][usize::from((selector - 1) % 3)]
            );
        }
        assert!(world.attach_graphs.is_empty());
    }
    Ok(())
}

#[test]
fn named_queries_distinguish_local_world_and_same_run_parent_changes() -> io::Result<()> {
    let (mut world, mut interpreter, actor) = fixture(GameBuild::Usa)?;
    world.actors.get_mut(actor).unwrap().placement.position = Vector3::new(10.0, 20.0, 30.0);
    graph(&mut world, actor, 0.0, [1.0; 3])?;
    query(&mut world, &mut interpreter, 1, Some("tip"), 0)?;
    assert_eq!(
        interpreter.slots()[0].float_slot.map(f32::from_bits),
        [17.0, 29.0, 41.0, 1.0]
    );
    query(&mut world, &mut interpreter, 6, Some("tip"), 0)?;
    assert_eq!(
        interpreter.slots()[0].float_slot.map(f32::from_bits),
        [5.0, 6.0, 7.0, 1.0]
    );
    assert_eq!(interpreter.slots()[0].values.local[0], 7);

    world.actors.get_mut(actor).unwrap().placement.position = Vector3::new(20.0, 30.0, 40.0);
    query(&mut world, &mut interpreter, 3, Some("tip"), 0)?;
    assert_eq!(
        interpreter.slots()[0].float_slot.map(f32::from_bits),
        [27.0, 39.0, 51.0, 1.0]
    );
    assert_eq!(interpreter.slots()[0].values.local[0], 51);
    query(&mut world, &mut interpreter, 1, None, 0)?;
    assert_eq!(
        interpreter.slots()[0].float_slot.map(f32::from_bits),
        [20.0, 30.0, 40.0, 1.0]
    );
    Ok(())
}

#[test]
fn missing_named_node_preserves_vectors_and_destination() -> io::Result<()> {
    let (mut world, mut interpreter, actor) = fixture(GameBuild::Usa)?;
    graph(&mut world, actor, 0.0, [1.0; 3])?;
    let position = [3.0_f32, 5.0, 7.0, 9.0].map(f32::to_bits);
    let rotation = [2.0_f32, 4.0, 6.0, 8.0].map(f32::to_bits);
    let slot = interpreter.slot_mut(0).unwrap();
    slot.float_slot = position;
    slot.angle_slot = rotation;
    slot.values.local[0] = 1234;
    for selector in [1, 4, 7, 10] {
        query(&mut world, &mut interpreter, selector, Some("absent"), 0)?;
        let slot = &interpreter.slots()[0];
        assert_eq!(slot.float_slot, position);
        assert_eq!(slot.angle_slot, rotation);
        assert_eq!(slot.values.local[0], 1234);
    }
    Ok(())
}

#[test]
fn angle_queries_store_radians_and_return_signed_degrees() -> io::Result<()> {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let (mut world, mut interpreter, actor) = fixture(build)?;
        world.actors.get_mut(actor).unwrap().placement.posture = Posture::from_yaw(-0.5);
        interpreter.slot_mut(0).unwrap().angle_slot[3] = 9.0_f32.to_bits();
        for selector in [8, 11] {
            query(&mut world, &mut interpreter, selector, None, 0)?;
            let slot = &interpreter.slots()[0];
            let vector = slot.angle_slot.map(f32::from_bits);
            close(vector[0], 0.0);
            close(vector[1], -0.5);
            close(vector[2], 0.0);
            assert_eq!(vector[3], 9.0);
            assert_eq!(slot.values.local[0] as i32, -28);
        }
    }
    Ok(())
}

#[test]
fn named_world_angles_remove_scale_and_local_angles_keep_node_rotation() -> io::Result<()> {
    let (mut world, mut interpreter, actor) = fixture(GameBuild::Usa)?;
    world.actors.get_mut(actor).unwrap().placement.posture = Posture::from_yaw(0.5);
    graph(&mut world, actor, 0.25, [2.0, 3.0, 4.0])?;
    query(&mut world, &mut interpreter, 8, Some("tip"), 0)?;
    close(f32::from_bits(interpreter.slots()[0].angle_slot[1]), 0.75);
    assert_eq!(interpreter.slots()[0].values.local[0], 42);
    query(&mut world, &mut interpreter, 11, Some("tip"), 0)?;
    close(f32::from_bits(interpreter.slots()[0].angle_slot[1]), 0.25);
    assert_eq!(interpreter.slots()[0].values.local[0], 14);
    Ok(())
}

#[test]
fn query_scalar_combines_with_the_callers_previous_value() -> io::Result<()> {
    let (mut world, mut interpreter, actor) = fixture(GameBuild::Usa)?;
    for (combine, expected) in [
        (0, 11),
        (1, 20),
        (2, -2),
        (3, 99),
        (4, 0),
        (5, 9),
        (6, 9),
        (7, 11),
    ] {
        interpreter.slot_mut(0).unwrap().values.local[0] = 9;
        query(&mut world, &mut interpreter, 1, None, combine)?;
        assert_eq!(
            interpreter.slots()[0].values.local[0] as i32,
            expected,
            "combine={combine}"
        );
        assert_eq!(
            interpreter.slots()[0].float_slot.map(f32::from_bits),
            [11.75, -24.5, 8.25, 1.0]
        );
    }
    world.actors.get_mut(actor).unwrap().placement.position.x = 0.5;
    for combine in [4, 5] {
        interpreter.slot_mut(0).unwrap().values.local[0] = 9;
        query(&mut world, &mut interpreter, 1, None, combine)?;
        assert_eq!(interpreter.slots()[0].values.local[0], 0);
        assert_eq!(
            interpreter.slots()[0].float_slot.map(f32::from_bits),
            [0.5, -24.5, 8.25, 1.0],
        );
    }
    Ok(())
}
