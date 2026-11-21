use super::*;
use crate::{
    checkpoint::WorldState,
    commands::{
        DecodedCommand, actor_requests::ConnectWrites, actor_semantics::ActorRef,
        request::RequestOrigin,
    },
    dynamics::NodeChannels,
    particles::tree::Hierarchy,
    placement::Vector3,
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

// Jack's Limit Break auxiliary script 1207#4.1/3, byte 208.
// Only abstract actor ids are substituted with this fixture's concrete ids.
fn sword_aura_rotate(named: bool, duration: u16) -> DecodedCommand {
    let mut operands = vec![
        4001,
        (u32::from(duration) << 16) | 0x31c9,
        0,
        0,
        0,
        0x4049_0fdb,
        0,
    ];
    if named {
        operands.extend([0x7061_6557, 0x3031_6e6f, 0, 0]); // Weapon10
    }
    operands.push(1);
    let argument = if named { 7 } else { 3 };
    DecodedCommand {
        offset: 0x208,
        header: 0x8000_002d | (argument << 16) | ((operands.len() as u32) << 8),
        opcode: 0x2d,
        argument: argument as u8,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands,
    }
}

fn run_aura_command(
    world: &mut World,
    assets: &mut Assets,
    named: bool,
    duration: u16,
) -> io::Result<()> {
    world.actor_semantics_command_with_values(
        assets,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 2,
            script: 15,
        },
        &sword_aura_rotate(named, duration),
        None,
    )
}

fn aura_assets() -> Assets {
    Assets {
        tree: Some(Arc::new((
            vec![name("Root"), name("Weapon10")],
            vec![
                NodeChannels {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    pivot: crate::dynamics::IDENTITY,
                    runtime_root: true,
                },
                NodeChannels {
                    position: [35.0, -50.0, 10.0],
                    rotation: crate::dynamics::root_quaternion([0.4, -0.7, 0.9]),
                    scale: [1.0; 3],
                    pivot: crate::dynamics::IDENTITY,
                    runtime_root: false,
                },
            ],
            vec![None, Some(0)],
            vec![0; 2],
        ))),
        asks: 0,
    }
}

fn assert_aura_basis(world: &World, subject: ActorId, expected: crate::dynamics::Matrix) {
    let actual = world.actors.get(subject).unwrap().placement.matrix();
    for row in 0..3 {
        for column in 0..3 {
            assert!(
                (actual[row][column] - expected[row][column]).abs() < 2e-5,
                "aura basis [{row}][{column}]: {} != {}",
                actual[row][column],
                expected[row][column]
            );
        }
    }
}

#[test]
fn sword_aura_tracks_changing_weapon_pose_and_retains_capture_on_restore() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    let mut assets = aura_assets();
    run_aura_command(&mut world, &mut assets, true, u16::MAX)?;
    let saved = WorldState::capture(&world);
    let mut future = None;
    for _ in 0..2 {
        for angles in [[-0.5, 1.2, -0.8], [0.3, -0.9, 1.5], [1.5, 0.6, -0.2]] {
            assert!(world.battle_set_visual_node_transform(
                &mut assets,
                target,
                &name("Weapon10"),
                None,
                Some(crate::dynamics::root_quaternion(angles)),
                None,
            )?);
            world.rotation_capture_stage(&mut assets, Some(subject))?;
            world.rotate_stage_selected(1.0, Some(subject));
            let weapon = world
                .actor_node_matrix(&mut assets, target, &name("Weapon10"))?
                .unwrap();
            assert_aura_basis(&world, subject, weapon);
        }
        let digest = world.seeded_digest("sword aura".into());
        if let Some(expected) = &future {
            assert_eq!(&digest, expected);
        }
        future = Some(digest);
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn sword_aura_timed_capture_expires_and_missing_source_stops_tracking() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    let mut assets = aura_assets();
    run_aura_command(&mut world, &mut assets, true, 2)?;
    for _ in 0..3 {
        world.rotation_capture_stage(&mut assets, Some(subject))?;
        world.rotate_stage_selected(1.0, Some(subject));
    }
    assert!(!world.actors.get(subject).unwrap().rotate.capture_running());
    let frozen = world.actors.get(subject).unwrap().placement.matrix();
    world.battle_set_visual_node_transform(
        &mut assets,
        target,
        &name("Weapon10"),
        None,
        Some(crate::dynamics::root_quaternion([0.5, 0.6, -0.4])),
        None,
    )?;
    world.rotation_capture_stage(&mut assets, Some(subject))?;
    world.rotate_stage_selected(1.0, Some(subject));
    assert_aura_basis(&world, subject, frozen);

    run_aura_command(&mut world, &mut assets, true, u16::MAX)?;
    // A detached model leaves the character's own object to fall back on.
    world.actors.get_mut(target).unwrap().data_attached = false;
    world.rotation_capture_stage(&mut assets, Some(subject))?;
    assert!(world.actors.get(subject).unwrap().rotate.capture_running());
    // A character that is gone stops the capture.
    assert!(world.actors.remove(target));
    world.rotation_capture_stage(&mut assets, Some(subject))?;
    assert!(!world.actors.get(subject).unwrap().rotate.active);
    assert!(world.actors.get(subject).unwrap().rotate.capture.is_none());
    Ok(())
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
fn unnamed_character_target_follows_its_placement_before_a_model_is_attached() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    world.actors.get_mut(target).unwrap().data_attached = false;
    let mut assets = Assets::default();
    let start = request(
        &world,
        subject,
        1,
        Some(ConnectTarget::Character { character: (1, 0) }),
    );
    world.apply_movement_connect(&mut assets, subject, &start)?;
    run_connect(&mut world, &mut assets, subject, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [10.0, 20.0, 30.0]
    );
    assert_eq!(assets.asks, 0);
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
    // The look-at matrix normalises (0, 0, 1000) with an EE reciprocal root:
    // rsqrt.s 1/sqrt(1e6) chops to 0x3A83126E and mul.s 1000 by it chops to
    // 0x3F7FFFFE, so the camera's forward lane is two ulps short of 1 and
    // 30 + 400 * it lands on 0x43D6FFFE.
    assert_eq!(
        world
            .actors
            .get(subject)
            .unwrap()
            .local_position()
            .as_array(),
        [10.0, 20.0, f32::from_bits(0x43d6_fffe)]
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
        // The same 0x3F7FFFFE forward lane, now along X.
        [f32::from_bits(0x43f9_fffe), 30.0, 50.0]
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
