use super::*;
use crate::{
    checkpoint::WorldState,
    commands::{
        DecodedCommand, actor_requests::ConnectWrites, actor_semantics::ActorRef,
        request::RequestOrigin,
    },
    dynamics::NodeChannels,
    particles::tree::Hierarchy,
    placement::{Placement, Vector3},
    world::PlaybackPolicy,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

#[derive(Default)]
struct Assets {
    tree: Option<Arc<Hierarchy>>,
    asks: usize,
}
impl EventAssets for Assets {
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<Hierarchy>>> {
        self.asks += 1;
        Ok(self.tree.clone())
    }
}
fn name(value: &str) -> [u8; 16] {
    let mut result = [0; 16];
    for (slot, byte) in result.iter_mut().zip(value.bytes()) {
        *slot = byte;
    }
    result
}
fn actor(world: &mut World, number: u32, priority: i8) -> io::Result<ActorId> {
    world.actors.create(
        number,
        0,
        crate::placement::character_file(number, GameBuild::Usa),
        0,
    )?;
    let id = world.actors.find(number, 0).unwrap();
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.attach_move_collision_classes().unwrap();
    actor.render.differential_motion = true;
    actor.run_priority = priority;
    Ok(id)
}
fn setup() -> io::Result<(World, ActorId, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1, 0);
    let target = actor(&mut world, 1, 0)?;
    let subject = actor(&mut world, 4001, 0)?;
    world.actors.get_mut(target).unwrap().placement.position = Vector3::new(10.0, 20.0, 30.0);
    Ok((world, subject, target))
}
fn request(world: &World, id: ActorId, kind: u8, target: Option<ConnectTarget>) -> MoveConnect {
    let actor = world.actors.get(id).unwrap();
    MoveConnect {
        actor: ActorRef {
            index: id.index,
            number: actor.number,
            variant: actor.packed & 0xff,
        },
        connect_type: kind,
        control: 0,
        target,
        name: None,
        capture_offset: None,
        reset: target.is_some(),
        params: crate::movement::ConnectParams::init(),
        written: ConnectWrites::default(),
        rotate: ConnectRotate::None,
    }
}
fn run_connect(
    world: &mut World,
    assets: &mut dyn EventAssets,
    id: ActorId,
    sync: f32,
) -> io::Result<()> {
    // This no-clip fixture substitutes for the normal per-frame animation
    // input reset. A disconnect preserves the CURRENT differ, not last tick's.
    world.actors.get_mut(id).unwrap().animation.root_delta = [0.0; 3];
    world.move_stage_selected(assets, sync, Some(id))?;
    world.animation.reflect_actor_differ(&mut world.actors, id);
    Ok(())
}

#[test]
fn authored_private_animation_command_follows_root_and_changes_priority_without_teleport()
-> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    let command = DecodedCommand {
        offset: 0xb8,
        header: 0x8041_082a,
        opcode: 0x2a,
        argument: 0x41,
        operand_count: 8,
        keep_going: true,
        operands: vec![4001, 0x1210_0001, 0, (-85.0f32).to_bits(), 0, 0, 0, 0],
    };
    world.actor_semantics_command_with_values(
        &mut Assets::default(),
        RequestOrigin {
            tick: 217,
            slot: 48,
            mode: 2,
            script: 25,
        },
        &command,
        None,
    )?;
    let actor = world.actors.get(subject).unwrap();
    assert_eq!(actor.run_priority, 1);
    assert_eq!(
        actor.local_position().as_array(),
        [0.0; 3],
        "SetConnectTarget does not teleport"
    );
    assert_eq!(actor.movement.connection().kind, 1);
    assert_eq!(actor.movement.connection().params.priority_delta, 1);
    assert_eq!(
        actor.movement.connection().capture_offset,
        [0.0, -85.0, 0.0, 0.0]
    );
    assert_ne!(actor.fall_character_bits & (1 << 10), 0);
    assert_eq!(
        actor.movement.state(),
        0,
        "ConnectProc is independent of the ordinary Move section"
    );
    run_connect(&mut world, &mut Assets::default(), subject, 2.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [10.0, -65.0, 30.0]
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("movement connect".into());
    world.actors.get_mut(target).unwrap().placement.position.x += 4.0;
    run_connect(&mut world, &mut Assets::default(), subject, 0.5)?;
    let future = world.seeded_digest("movement connect".into());
    assert_eq!(world.actors.get(subject).unwrap().local_position().x, 14.0);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("movement connect".into()), digest);
    world.actors.get_mut(target).unwrap().placement.position.x += 4.0;
    run_connect(&mut world, &mut Assets::default(), subject, 0.5)?;
    assert_eq!(world.seeded_digest("movement connect".into()), future);
    Ok(())
}

#[test]
fn authored_stop_releases_straight_without_discarding_connection_or_inhibit_bit() -> io::Result<()>
{
    let (mut world, subject, target) = setup()?;
    world.apply_movement_connect(
        &mut Assets::default(),
        subject,
        &request(
            &world,
            subject,
            1,
            Some(ConnectTarget::Character { character: (1, 0) }),
        ),
    )?;
    let actor = world.actors.get_mut(subject).unwrap();
    assert!(
        actor
            .movement
            .straight_move(crate::movement::straight_set_param(
                [0.0, 0.0, 0.0, 1.0],
                Some([0.0, 0.0, 2.0, 1.0]),
                None,
                None,
                5.0
            ))
    );
    actor.animation.root_delta = [7.0, 8.0, 9.0];
    let before_connection = actor.movement.connection().clone();
    let priority = actor.run_priority;
    let command = DecodedCommand {
        offset: 0,
        header: 0x8005_0129,
        opcode: 0x29,
        argument: 5,
        operand_count: 1,
        keep_going: true,
        operands: vec![4001],
    };
    world.actor_semantics_command_with_values(
        &mut Assets::default(),
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 2,
            script: 1,
        },
        &command,
        None,
    )?;
    let actor = world.actors.get(subject).unwrap();
    assert!(actor.movement.straight().is_none());
    assert_eq!(actor.movement.connection(), &before_connection);
    assert_eq!(actor.run_priority, priority);
    assert_ne!(actor.fall_character_bits & (1 << 10), 0);
    assert_eq!(actor.animation.root_delta, [7.0, 8.0, 9.0]);
    world.actors.get_mut(target).unwrap().placement.position.x = 17.0;
    run_connect(&mut world, &mut Assets::default(), subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [17.0, 20.0, 30.0]
    );
    Ok(())
}

#[test]
fn partial_ff_keeps_type_priority_and_untouched_parameters_then_disconnect_restores_delta()
-> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    world.actors.get_mut(target).unwrap().run_priority = 3;
    let start = request(
        &world,
        subject,
        4,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    world.apply_movement_connect(&mut Assets::default(), subject, &start)?;
    let mut update = request(&world, subject, 0xff, None);
    update.params.rate_b = 0.25;
    update.params.limit_a = -1.0;
    update.written.rate_b = true;
    update.written.limit_a = true;
    world.apply_movement_connect(&mut Assets::default(), subject, &update)?;
    let actor = world.actors.get(subject).unwrap();
    assert_eq!(actor.run_priority, 4);
    assert_eq!(actor.movement.connection().kind, 4);
    assert_eq!(actor.movement.connection().params.priority_delta, 4);
    assert_eq!(actor.movement.connection().params.speed_b, 0.1);
    run_connect(&mut world, &mut Assets::default(), subject, 3.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [2.5, 5.0, 7.5]
    );
    let stop = request(&world, subject, 0, None);
    world.apply_movement_connect(&mut Assets::default(), subject, &stop)?;
    let actor = world.actors.get(subject).unwrap();
    assert_eq!(actor.run_priority, 0);
    assert_eq!(actor.fall_character_bits & (1 << 10), 0);
    assert_eq!(actor.movement.connection().params.rate_b, 0.25);
    Ok(())
}

#[test]
fn point_buffer_allocation_clears_fall_inhibition_but_preserves_the_embedded_connection()
-> io::Result<()> {
    let (mut world, subject, _) = setup()?;
    let mut start = request(
        &world,
        subject,
        4,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    start.params.rate_b = 0.25;
    start.written.rate_b = true;
    world.apply_movement_connect(&mut Assets::default(), subject, &start)?;
    let actor = world.actors.get_mut(subject).unwrap();
    actor.fall_character_bits |= 1 << 20;
    let connection = actor.movement.connection().clone();
    let priority = actor.run_priority;
    let command = DecodedCommand {
        offset: 0,
        header: 0x8001_0428,
        opcode: 0x28,
        argument: 1,
        operand_count: 4,
        keep_going: true,
        operands: vec![4001, 7, 9, 1000],
    };
    world.actor_semantics_command_with_values(
        &mut Assets::default(),
        RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 1,
            script: 1,
        },
        &command,
        None,
    )?;
    let actor = world.actors.get(subject).unwrap();
    assert_eq!(actor.movement.connection(), &connection);
    assert_eq!(actor.run_priority, priority);
    assert_eq!(actor.fall_character_bits & (1 << 10), 0);
    assert_ne!(actor.fall_character_bits & (1 << 20), 0);
    assert_eq!(actor.movement.points().len(), 1);
    assert_eq!(actor.movement.points()[0].x, 7);
    assert_eq!(actor.movement.points()[0].z, 9);
    Ok(())
}

#[test]
fn rejected_priority_101_still_records_delta_and_missing_handler_disconnects() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    world.actors.get_mut(subject).unwrap().run_priority = 100;
    world.actors.get_mut(target).unwrap().run_priority = 100;
    let start = request(
        &world,
        subject,
        1,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    world.apply_movement_connect(&mut Assets::default(), subject, &start)?;
    assert_eq!(world.actors.get(subject).unwrap().run_priority, 100);
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .movement
            .connection()
            .params
            .priority_delta,
        1
    );
    world.actors.get_mut(target).unwrap().data_attached = false;
    run_connect(&mut world, &mut Assets::default(), subject, 1.0)?;
    let actor = world.actors.get(subject).unwrap();
    assert_eq!(
        actor.run_priority, 99,
        "native delta is retained even when SetPriority rejects 101"
    );
    assert_eq!(actor.movement.connection().kind, 0);
    assert_eq!(actor.fall_character_bits & (1 << 10), 0);
    assert_eq!(actor.local_position().as_array(), [0.0; 3]);
    Ok(())
}

#[test]
fn named_node_reads_posed_model_and_missing_name_does_not_use_character_root() -> io::Result<()> {
    let (mut world, subject, _) = setup()?;
    let channels = vec![
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: true,
        },
        NodeChannels {
            position: [2.0, 3.0, 4.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        },
    ];
    let mut assets = Assets {
        tree: Some(Arc::new((
            vec![name("root"), name("HandBox_R")],
            channels,
            vec![None, Some(0)],
            vec![0; 2],
        ))),
        asks: 0,
    };
    let mut start = request(
        &world,
        subject,
        1,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    start.name = Some(NodeName::Inline(name("HandBox_R")));
    world.apply_movement_connect(&mut assets, subject, &start)?;
    run_connect(&mut world, &mut assets, subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [12.0, 23.0, 34.0]
    );
    assert_eq!(assets.asks, 1);
    let mut update = request(&world, subject, 0xff, None);
    update.name = Some(NodeName::Inline(name("missing")));
    world.apply_movement_connect(&mut assets, subject, &update)?;
    run_connect(&mut world, &mut assets, subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .movement
            .connection()
            .kind,
        0
    );
    assert_eq!(world.actors.get(subject).unwrap().run_priority, 0);
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [12.0, 23.0, 34.0]
    );
    Ok(())
}

#[test]
fn absent_move_returns_before_operands_and_exceptional_update_does_not_publish_priority()
-> io::Result<()> {
    let (mut world, subject, _) = setup()?;
    let before = world.actors.get(subject).unwrap().clone();
    let mut start = request(
        &world,
        subject,
        1,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    start.capture_offset = Some(Vector3::new(f32::NAN, 0.0, 0.0));
    assert!(
        world
            .apply_movement_connect(&mut Assets::default(), subject, &start)
            .is_err()
    );
    let after = world.actors.get(subject).unwrap();
    assert_eq!(after.run_priority, before.run_priority);
    assert_eq!(after.movement.connection(), before.movement.connection());
    assert_eq!(after.fall_character_bits, before.fall_character_bits);
    world.actors.get_mut(subject).unwrap().fall = None;
    assert!(!world.apply_movement_connect(&mut Assets::default(), subject, &start)?);
    Ok(())
}

#[test]
fn map_type_four_uses_actual_named_matrix_and_same_blend_for_different_sync() -> io::Result<()> {
    struct Map;
    impl EventAssets for Map {
        fn background_node_matrix(
            &mut self,
            map: u32,
            node: &[u8; 16],
            _: Option<f32>,
            _: f32,
            _: &[super::super::map_object_animation::Frame],
            _: &mut super::super::BackgroundPoseState,
        ) -> io::Result<Option<crate::dynamics::Matrix>> {
            assert_eq!(map, 123);
            assert_eq!(*node, name("float01"));
            Ok(Some(
                Placement {
                    position: Vector3::new(100.0, 200.0, 300.0),
                    ..Default::default()
                }
                .matrix(),
            ))
        }
    }
    let (mut world, subject, _) = setup()?;
    world.map.displayed = Some(123);
    let mut start = request(&world, subject, 4, Some(ConnectTarget::Map));
    start.name = Some(NodeName::Inline(name("float01")));
    start.params.rate_b = 0.065;
    start.params.limit_a = -1.0;
    start.written.rate_b = true;
    start.written.limit_a = true;
    world.apply_movement_connect(&mut Map, subject, &start)?;
    let saved = WorldState::capture(&world);
    run_connect(&mut world, &mut Map, subject, 0.5)?;
    let result = world.actors.get(subject).unwrap().local_position();
    assert_eq!(
        result.as_array(),
        [100.0 * 0.065, 200.0 * 0.065, 300.0 * 0.065]
    );
    saved.restore(&mut world)?;
    run_connect(&mut world, &mut Map, subject, 3.0)?;
    assert_eq!(world.actors.get(subject).unwrap().local_position(), result);
    Ok(())
}

#[test]
fn authored_flee_camera_connection_keeps_target_and_follows_current_camera() -> io::Result<()> {
    let (mut world, subject, _) = setup()?;
    world
        .camera_system
        .system
        .set_camera_position([10.0, 20.0, 30.0]);
    world
        .camera_system
        .system
        .set_camera_target(Some([10.0, 20.0, 1030.0]));
    // Jack item8+AD0, replacing only abstraction9953 with the fixture's actor.
    // Control0x0213 has no node-name selector; it retains the Camera target.
    let command = DecodedCommand {
        offset: 0xad0,
        header: 0x8041_082a,
        opcode: 0x2a,
        argument: 0x41,
        operand_count: 8,
        keep_going: true,
        operands: vec![4001, 0x0213_0001, 0, 0, 400.0f32.to_bits(), 0, 0, 0],
    };
    world.actor_semantics_command_with_values(
        &mut Assets::default(),
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 2,
            script: 8,
        },
        &command,
        None,
    )?;
    assert!(
        world.camera_system.frame.is_none(),
        "capture must not require a rendered frame"
    );
    let connection = world.actors.get(subject).unwrap().movement.connection();
    assert_eq!(connection.target, Some(CaptureTarget::Camera));
    assert_eq!(connection.kind, 1);
    assert_eq!(connection.capture_offset, [0.0, 0.0, 400.0, 0.0]);
    assert!(connection.capture_local);
    run_connect(&mut world, &mut Assets::default(), subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [10.0, 20.0, 430.0]
    );
    let saved = WorldState::capture(&world);
    // A current camera move/turn must be seen before the next camera publication.
    world
        .camera_system
        .system
        .set_camera_position([100.0, 30.0, 50.0]);
    world
        .camera_system
        .system
        .set_camera_target(Some([1100.0, 30.0, 50.0]));
    run_connect(&mut world, &mut Assets::default(), subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [500.0, 30.0, 50.0]
    );
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .movement
            .connection()
            .target,
        Some(CaptureTarget::Camera)
    );
    assert_ne!(
        world.actors.get(subject).unwrap().fall_character_bits & (1 << 10),
        0
    );
    let future = world.seeded_digest("flee camera connection".into());
    saved.restore(&mut world)?;
    world
        .camera_system
        .system
        .set_camera_position([100.0, 30.0, 50.0]);
    world
        .camera_system
        .system
        .set_camera_target(Some([1100.0, 30.0, 50.0]));
    run_connect(&mut world, &mut Assets::default(), subject, 1.0)?;
    assert_eq!(world.seeded_digest("flee camera connection".into()), future);
    Ok(())
}
