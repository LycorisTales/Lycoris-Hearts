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

// Original USA Jack Limit Break auxiliary script 1207#4.1/3, byte208.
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
fn sword_aura_copies_the_animated_weapon_bone_not_jacks_root() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    let mut assets = aura_assets();
    run_aura_command(&mut world, &mut assets, true, 1)?;
    let weapon = world
        .actor_node_matrix(&mut assets, target, &name("Weapon10"))?
        .unwrap();
    assert_aura_basis(&world, subject, weapon);
    Ok(())
}

#[test]
fn sword_aura_immediate_postprocess_preserves_indefinite_tracking() -> io::Result<()> {
    let (mut world, subject, target) = setup()?;
    let mut assets = Assets::default();
    run_aura_command(&mut world, &mut assets, false, u16::MAX)?;
    assert!(
        world.actors.get(subject).unwrap().rotate.capture_running(),
        "SC2D postprocess0 publishes the current pose without expiring the capture"
    );
    for yaw in [0.4, -0.7, 1.2] {
        world.actors.get_mut(target).unwrap().placement.posture = Posture::from_yaw(yaw);
        world.rotation_capture_stage(&mut assets, Some(subject))?;
        world.rotate_stage_selected(1.0, Some(subject));
        assert_aura_basis(
            &world,
            subject,
            world.actors.get(target).unwrap().placement.matrix(),
        );
    }
    Ok(())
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
    world.actors.get_mut(target).unwrap().data_attached = false;
    world.rotation_capture_stage(&mut assets, Some(subject))?;
    assert!(!world.actors.get(subject).unwrap().rotate.active);
    assert!(world.actors.get(subject).unwrap().rotate.capture.is_none());
    Ok(())
}

#[test]
fn sword_aura_one_frame_snap_consumes_the_native_setup_capture() -> io::Result<()> {
    for sync in [0.5, 1.0, 2.0] {
        let (mut world, subject, target) = setup()?;
        let mut assets = aura_assets();
        world.game_speed = sync;
        run_aura_command(&mut world, &mut assets, true, 1)?;
        assert_eq!(
            world.actors.get(subject).unwrap().rotate.duration,
            Some(1.0 - sync)
        );
        let initial = world.actors.get(subject).unwrap().placement.matrix();
        world.battle_set_visual_node_transform(
            &mut assets,
            target,
            &name("Weapon10"),
            None,
            Some(crate::dynamics::root_quaternion([0.2, -0.4, 0.7])),
            None,
        )?;
        world.rotation_capture_stage(&mut assets, Some(subject))?;
        world.rotate_stage_selected(sync, Some(subject));
        let expected = if sync < 1.0 {
            world
                .actor_node_matrix(&mut assets, target, &name("Weapon10"))?
                .unwrap()
        } else {
            initial
        };
        assert_aura_basis(&world, subject, expected);
        assert!(!world.actors.get(subject).unwrap().rotate.capture_running());
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn sword_aura_usa_limit_break_animation_stays_aligned_across_the_sequence() -> io::Result<()> {
    use lycoris_assets::animation::{self, Pose, Scratch};
    use lycoris_formats::{
        fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = files.read(&"1207#0.1/1~0".parse()?)?;
    let clip = files.read(&"1207#4.1/2".parse()?)?;
    let aux = files.read(&"1207#4.1/3".parse()?)?;
    let animation = fas::parse(&clip, 65_536, fas::Limits::default())?.unwrap();
    let mut assets = Assets {
        tree: Some(Arc::new(crate::particles::tree::hierarchy(&package)?)),
        asks: 0,
    };
    let tree = assets.tree.clone().unwrap();
    assert!(tree.0.contains(&name("Weapon10")));
    let expected = sword_aura_rotate(true, u16::MAX);
    let mut words = aux[0x208..0x23c]
        .chunks_exact(4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
    assert_eq!(words.next(), Some(expected.header));
    let mut operands: Vec<_> = words.collect();
    assert_eq!((operands[0], operands[11]), (9962, 9953));
    operands[0] = 4001;
    operands[11] = 1;
    assert_eq!(operands, expected.operands);

    let (mut world, subject, target) = setup()?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::default();
    scratch.prepare(&animation)?;
    for (step, frame) in [
        0.0, 80.0, 150.0, 219.0, 244.0, 310.0, 400.0, 500.0, 600.0, 677.0, 700.0, 752.0,
    ]
    .into_iter()
    .enumerate()
    {
        animation::sample_into(&animation, frame, false, &mut pose, &mut scratch)?;
        let actor = world.actors.get_mut(target).unwrap();
        actor.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
        for (track, source) in animation.tracks.iter().enumerate() {
            let mut node_name = [0; 16];
            for (byte, source) in node_name.iter_mut().zip(source.name_bytes()) {
                *byte = *source;
            }
            if let Some(node) = tree.0.iter().position(|name| *name == node_name) {
                actor.animation.applied.set_node_transform(
                    node as u32,
                    pose.position(track),
                    pose.rotation(track),
                    pose.scale(track),
                );
            }
        }
        for graph in &mut world.attach_graphs {
            graph.posed_this_run = false;
        }
        if step == 0 {
            run_aura_command(&mut world, &mut assets, true, u16::MAX)?;
        }
        world.rotation_capture_stage(&mut assets, Some(subject))?;
        world.rotate_stage_selected(1.0, Some(subject));
        let weapon = world
            .actor_node_matrix(&mut assets, target, &name("Weapon10"))?
            .unwrap();
        // Native Capture.Calculate uses FromMatrix then Normalize, not a
        // scale-stripping Euler decomposition of the source matrix.
        let q = crate::dynamics::quaternion_from_matrix(&weapon);
        let length = q.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
        assert_aura_basis(
            &world,
            subject,
            crate::dynamics::quaternion_rows(q.map(|lane| lane / length), [0.0; 3]),
        );
        assert!(world.actors.get(subject).unwrap().rotate.capture_running());
    }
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
