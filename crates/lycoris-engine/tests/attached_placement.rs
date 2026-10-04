use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::{ActorId, ActorStore, CreateOutcome},
    dynamics::NodeChannels,
    particles::tree::Hierarchy,
    placement::{AttachedTransform, Attachment, Placement, Posture, Vector3},
    world::{EventAssets, PlaybackPolicy, World},
};
use std::{io, sync::Arc};

const IDENTITY_ROTATION: [f32; 4] = [0., 0., 0., 1.];

fn name(text: &str) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    for (slot, byte) in bytes.iter_mut().zip(text.bytes()) {
        *slot = byte;
    }
    bytes
}

fn graph(bone: &str, offset: [f32; 3]) -> Hierarchy {
    (
        vec![name("root"), name(bone)],
        vec![
            NodeChannels {
                position: [0.; 3],
                rotation: IDENTITY_ROTATION,
                scale: [0.; 3],
                pivot: lycoris_engine::dynamics::IDENTITY,
                runtime_root: true,
            },
            NodeChannels {
                position: offset,
                rotation: IDENTITY_ROTATION,
                scale: [1.; 3],
                pivot: lycoris_engine::dynamics::IDENTITY,
                runtime_root: false,
            },
        ],
        vec![None, Some(0)],
        vec![0; 2],
    )
}

#[derive(Default)]
struct Assets {
    tree: Option<Arc<Hierarchy>>,
    asks: usize,
}

impl EventAssets for Assets {
    fn actor_node_tree(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<Hierarchy>>> {
        self.asks += 1;
        Ok(self.tree.clone())
    }
}

/// Create one live actor with modelling data attached, so the fold's
/// `(disk, selector)` ask has something to name.
fn actor(store: &mut ActorStore, number: u16, variant: u8) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) =
        store.create(u32::from(number), u32::from(variant), None, 0)?
    else {
        return Err(io::Error::other("the store refused a create"));
    };
    if let Some(entry) = store.get_mut(id) {
        entry.data_attached = true;
        entry.file = lycoris_engine::placement::character_file(u32::from(number), GameBuild::Usa);
    }
    Ok(id)
}

fn attach(world: &mut World, child: ActorId, parent: ActorId, bone: [u8; 16], keep_world: bool) {
    let local = world
        .actors
        .get(child)
        .map_or_else(Placement::default, |entry| entry.placement);
    if let Some(entry) = world.actors.get_mut(child) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent,
            bone,
            transform: AttachedTransform {
                local,
                world: local,
                resolved: false,
                local_written: false,
                keep_world,
            },
        });
    }
}

fn placed(world: &World, id: ActorId) -> [f32; 3] {
    world
        .actors
        .get(id)
        .map_or([0.; 3], |entry| entry.placement.position.as_array())
}

fn close(left: [f32; 3], right: [f32; 3]) -> bool {
    left.iter()
        .zip(right.iter())
        .all(|(a, b)| (a - b).abs() <= 1e-3)
}

#[test]
fn a_name_less_attach_is_the_parents_own_matrix_times_the_local() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1141, 0)?;
    let child = actor(&mut world.actors, 4001, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement = Placement {
            position: Vector3::new(-9630.0, 0.0, 393.0),
            posture: Posture::default(),
        };
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.placement.position = Vector3::new(5.0, -145.0, 21.0);
    }
    attach(&mut world, child, parent, [0u8; 16], false);
    let mut assets = Assets::default();
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-9625.0, -145.0, 414.0]),
        "{:?}",
        placed(&world, child)
    );
    assert_eq!(world.subsystems.attached_placements, 1);

    assert_eq!(assets.asks, 0);
    // The parent moving carries the child, and the child's own local stands.
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-10359.0, 15.0, 1224.0);
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-10354.0, -130.0, 1245.0]),
        "{:?}",
        placed(&world, child)
    );
    Ok(())
}

#[test]
fn a_named_bone_takes_the_parents_live_node_matrix() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_R", [20.0, -75.0, 13.0]))),
        asks: 0,
    };
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-9616.0, -75.0, 1344.0]),
        "{:?}",
        placed(&world, child)
    );
    // One ask for the package, however many Runs read the graph.
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(assets.asks, 1);
    assert!(close(placed(&world, child), [-9616.0, -75.0, 1344.0]));
    Ok(())
}

#[test]
fn animated_bone_parent_and_locals_survive_no_store_clip_switch_and_restore() -> io::Result<()> {
    use lycoris_engine::{
        animation_driver::{ActorPose, ClipAddress},
        checkpoint::WorldState,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    let first_name_child = actor(&mut world.actors, 4001, 0)?;
    world.actors.get_mut(parent).unwrap().placement.position = Vector3::new(100., 0., 0.);
    let mut tree = graph("Hand", [40., 0., 0.]);
    for (label, position, parent) in [("Hand", [3., 0., 0.], 1), ("Tip", [2., 0., 0.], 2)] {
        tree.0.push(name(label));
        tree.1.push(NodeChannels {
            position,
            ..tree.1[1]
        });
        tree.2.push(Some(parent));
        tree.3.push(0);
    }
    let mut assets = Assets {
        tree: Some(Arc::new(tree.clone())),
        asks: 0,
    };
    attach(&mut world, child, parent, name("Tip"), false);
    attach(&mut world, first_name_child, parent, name("Hand"), false);
    world.run_actors(&mut assets, 1.)?;
    assert_eq!(placed(&world, child), [145., 0., 0.]);
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"Hand");
    pose.row_mut(0).unwrap().position_axis[0] = Some(5.);
    pose.row_mut(0).unwrap().link_parent_name = Some(name("root"));
    let animation = &mut world.actors.get_mut(parent).unwrap().animation;
    animation.applied.prepare_nodes(&tree.0, &tree.1)?;
    animation
        .applied
        .apply_pose_bound(&pose, None, None, Some(&[Some(2)]));
    animation.pose = pose.clone();
    world.run_actors(&mut assets, 1.)?;
    assert_eq!(placed(&world, child), [107., 0., 0.]);
    assert_eq!(
        placed(&world, first_name_child),
        [140., 0., 0.],
        "the bound second Hand must not also animate the first Hand"
    );
    // A later controller omits the local channels and resolves no parent.
    // Rebuilding the cache must recover the retained earlier successful link.
    pose.prepare(1)?;
    pose.set_name(0, b"Hand");
    pose.row_mut(0).unwrap().link_parent_name = Some(name("Missing"));
    let animation = &mut world.actors.get_mut(parent).unwrap().animation;
    animation
        .applied
        .apply_pose_bound(&pose, None, None, Some(&[Some(2)]));
    animation.pose = ActorPose::default();
    animation.clip = Some(ClipAddress {
        disk: DiskIndex(1),
        set: 2,
        index: 3,
        slot: 1,
    });
    let saved = WorldState::capture(&world);
    for repeat in 0..2 {
        if repeat == 1 {
            saved.restore(&mut world)?;
        }
        world.attach_graphs.clear();
        world.run_actors(&mut assets, 1.)?;
        world.run_actors(&mut assets, 1.)?;
        assert_eq!(placed(&world, child), [107., 0., 0.]);
        let graph = world
            .attach_graphs
            .iter()
            .find(|graph| graph.actor == parent)
            .unwrap();
        assert_eq!(graph.skeleton.as_ref().unwrap().parent(2), Some(0));
    }
    // A live link to its own descendant is invalid, even though both names exist.
    pose.prepare(1)?;
    pose.set_name(0, b"Hand");
    pose.row_mut(0).unwrap().link_parent_name = Some(name("Tip"));
    world
        .actors
        .get_mut(parent)
        .unwrap()
        .animation
        .applied
        .apply_pose_bound(&pose, None, None, Some(&[Some(2)]));
    let error = world.run_actors(&mut assets, 1.).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cycle in the live skeleton parent graph")
    );
    let graph = world
        .attach_graphs
        .iter()
        .find(|graph| graph.actor == parent)
        .unwrap();
    assert_eq!(graph.skeleton.as_ref().unwrap().parent(2), Some(0));
    Ok(())
}

#[test]
fn an_unresolved_bone_leaves_the_child_where_it_is_and_names_search_name() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.placement.position = Vector3::new(1.0, 2.0, 3.0);
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_L", [20.0, -75.0, 13.0]))),
        asks: 0,
    };
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, child), [1.0, 2.0, 3.0]));
    assert_eq!(world.subsystems.attached_placements, 1);
    let codes: Vec<String> = world
        .diagnostics()
        .iter()
        .map(|event| event.code.clone())
        .collect();
    assert!(
        codes
            .iter()
            .any(|code| code == "session.placement.attach_node_unresolved"),
        "{codes:?}"
    );
    // A provider that answers no graph at all is a different, named refusal.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut Assets::default(), 1.0)?;
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.placement.attach_graph_unowned")
    );
    Ok(())
}

#[test]
fn the_keep_world_flag_keeps_the_child_where_it_already_was() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1141, 1)?;
    let child = actor(&mut world.actors, 4019, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-8068.0, -210.0, 268.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.placement.position = Vector3::new(100.0, 5.0, -20.0);
    }
    attach(&mut world, child, parent, [0u8; 16], true);
    let mut assets = Assets::default();
    world.run_actors(&mut assets, 1.0)?;
    // Exactly where it was: the whole point of the flag.
    assert!(
        close(placed(&world, child), [100.0, 5.0, -20.0]),
        "{:?}",
        placed(&world, child)
    );
    let Some(Attachment::CharacterBone { transform, .. }) =
        world.actors.get(child).and_then(|entry| entry.attachment)
    else {
        return Err(io::Error::other("the link vanished"));
    };
    assert!(!transform.keep_world, "the conversion runs once");
    assert!(close(
        transform.local.position.as_array(),
        [8168.0, 215.0, -288.0]
    ));
    // From there it rides the parent.
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-8060.0, -210.0, 62.9);
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [108.0, 5.0, -225.1]),
        "{:?}",
        placed(&world, child)
    );
    Ok(())
}

#[test]
fn a_position_write_after_the_attach_is_a_local_write() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1141, 0)?;
    let child = actor(&mut world.actors, 4019, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-8068.0, -210.0, 268.0);
    }
    attach(&mut world, child, parent, [0u8; 16], true);
    let mut assets = Assets::default();
    world.run_actors(&mut assets, 1.0)?;
    // `keep_world` held it at the origin it was created at.
    assert!(close(placed(&world, child), [0.0, 0.0, 0.0]));
    // Now the script writes `(0, 0, 0)` — the same numbers, but a local.
    if let Some(entry) = world.actors.get_mut(child) {
        entry.set_local_position(Vector3::ZERO);
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-8068.0, -210.0, 268.0]),
        "{:?}",
        placed(&world, child)
    );
    Ok(())
}

#[test]
fn a_local_writer_does_not_compound_the_last_published_world() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1, 0)?;
    let child = actor(&mut world.actors, 3176, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(40.0, 2000.0, -2660.0);
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_R", [2.0, -1.0, 3.0]))),
        asks: 0,
    };
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut assets, 1.0)?;
    let first = placed(&world, child);
    if let Some(entry) = world.actors.get_mut(child) {
        entry.set_local_posture(Posture::default());
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), first),
        "{:?}",
        placed(&world, child)
    );
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), first),
        "{:?}",
        placed(&world, child)
    );
    let Some(Attachment::CharacterBone { transform, .. }) =
        world.actors.get(child).and_then(|entry| entry.attachment)
    else {
        return Err(io::Error::other("the link vanished"));
    };
    assert!(close(transform.local.position.as_array(), [0.0; 3]));
    Ok(())
}

#[test]
fn links_chain_parent_first_and_a_cycle_is_refused_by_name() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let root = actor(&mut world.actors, 1141, 0)?;
    let middle = actor(&mut world.actors, 2225, 0)?;
    let leaf = actor(&mut world.actors, 4001, 0)?;
    if let Some(entry) = world.actors.get_mut(root) {
        entry.placement.position = Vector3::new(100.0, 0.0, 0.0);
    }
    if let Some(entry) = world.actors.get_mut(middle) {
        entry.placement.position = Vector3::new(0.0, 10.0, 0.0);
    }
    if let Some(entry) = world.actors.get_mut(leaf) {
        entry.placement.position = Vector3::new(0.0, 0.0, 5.0);
    }
    // Deliberately attach the leaf to the middle *before* the middle is
    // attached to the root, and give the leaf the lower slot, so a fold that
    // walked slots once would use a stale middle.
    attach(&mut world, leaf, middle, [0u8; 16], false);
    attach(&mut world, middle, root, [0u8; 16], false);
    let mut assets = Assets::default();
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, middle), [100.0, 10.0, 0.0]));
    assert!(
        close(placed(&world, leaf), [100.0, 10.0, 5.0]),
        "{:?}",
        placed(&world, leaf)
    );
    assert_eq!(world.subsystems.attached_placements, 2);

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let first = actor(&mut world.actors, 1141, 0)?;
    let second = actor(&mut world.actors, 2225, 0)?;
    if let Some(entry) = world.actors.get_mut(first) {
        entry.placement.position = Vector3::new(7.0, 0.0, 0.0);
    }
    attach(&mut world, first, second, [0u8; 16], false);
    attach(&mut world, second, first, [0u8; 16], false);
    world.run_actors(&mut Assets::default(), 1.0)?;
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.placement.attach_cycle")
    );
    // Neither is folded, and neither is moved.
    assert!(close(placed(&world, first), [7.0, 0.0, 0.0]));
    Ok(())
}

#[test]
fn an_unattached_character_is_untouched_and_no_graph_is_built() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let alone = actor(&mut world.actors, 1141, 0)?;
    if let Some(entry) = world.actors.get_mut(alone) {
        entry.placement = Placement {
            position: Vector3::new(1.0, 2.0, 3.0),
            posture: Posture {
                pitch: 0.25,
                yaw: -1.5,
                roll: 0.0,
            },
        };
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_R", [1.0, 1.0, 1.0]))),
        asks: 0,
    };
    world.run_actors(&mut assets, 1.0)?;
    let Some(entry) = world.actors.get(alone) else {
        return Err(io::Error::other("the actor vanished"));
    };
    assert_eq!(
        entry.placement.position.bits(),
        [1.0f32, 2.0, 3.0].map(f32::to_bits)
    );
    assert_eq!(entry.placement.posture.pitch.to_bits(), 0.25f32.to_bits());
    assert_eq!(world.subsystems.attached_placements, 0);
    assert!(world.attach_graphs.is_empty());
    assert_eq!(assets.asks, 0);
    // `movement::SUBMANAGER_ORDER`'s last row is the manager this fold is.
    let last = lycoris_engine::movement::SUBMANAGER_ORDER
        .last()
        .copied()
        .unwrap_or(("", 0, 0));
    assert_eq!(last.0, "chara make matrix manager");
    assert_eq!(last.1, 0x0029_BD20);
    assert_eq!(last.2, 0x8000_0000);
    Ok(())
}

#[test]
fn a_hidden_parent_keeps_current_model_world_for_visible_children() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);

        entry.render.no_render = true;
        entry.render.no_render_with_child = true;
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_R", [20.0, -75.0, 13.0]))),
        asks: 0,
    };
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut assets, 1.0)?;
    // USA SetCharaPosition28AE34 writes the model's local PRS while hidden;
    // MakeMatrixEx2A8BD0 still follows its dirty hierarchy. Visibility does
    // not replace the parent root with an initial identity display receipt.
    assert!(
        close(placed(&world, child), [-9616.0, -75.0, 1344.0]),
        "{:?}",
        placed(&world, child)
    );
    assert!(
        world
            .actors
            .get(parent)
            .is_some_and(|entry| !entry.display_manager_runs() && entry.display_world.is_none())
    );

    let root_child = actor(&mut world.actors, 4001, 0)?;
    if let Some(entry) = world.actors.get_mut(root_child) {
        entry.placement.position = Vector3::new(5.0, -145.0, 21.0);
    }
    attach(&mut world, root_child, parent, [0u8; 16], false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, root_child), [-9631.0, -145.0, 1352.0]),
        "{:?}",
        placed(&world, root_child)
    );

    world.actors.set_no_render_with_children(parent, false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-9616.0, -75.0, 1344.0]),
        "{:?}",
        placed(&world, child)
    );
    assert!(
        close(placed(&world, root_child), [-9631.0, -145.0, 1352.0]),
        "{:?}",
        placed(&world, root_child)
    );
    Ok(())
}

#[test]
fn a_parent_hidden_after_it_folded_still_publishes_current_child_world() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1142, 0)?;
    let child = actor(&mut world.actors, 4089, 0)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);
    }
    let mut assets = Assets {
        tree: Some(Arc::new(graph("HandBox_R", [20.0, -75.0, 13.0]))),
        asks: 0,
    };
    attach(&mut world, child, parent, name("HandBox_R"), false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, child), [-9616.0, -75.0, 1344.0]));

    // SetNoRenderFlagWithChild28AD10 changes render bits, not model PRS or
    // dirty flags. The visible child must follow an explicit parent setter
    // even while the parent's old display receipt remains retained.
    world.actors.set_no_render_with_children(parent, true);
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.render.no_render_with_child = true;
        entry.set_local_position(Vector3::new(0.0, 0.0, 0.0));
    }

    world.actors.set_no_render_with_children(child, false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [20.0, -75.0, 13.0]),
        "{:?}",
        placed(&world, child)
    );

    if let Some(entry) = world.actors.get_mut(parent) {
        entry.data_attached = false;
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        world
            .actors
            .get(parent)
            .is_some_and(|entry| entry.display_world.is_none())
    );
    Ok(())
}

/// Synthetic source fixture: requests and shared resource development use the
/// production owners. The named hierarchy is explicit test input, not a saved
/// placement oracle.
struct EquipmentAssets {
    tree: Arc<Hierarchy>,
    packet: Arc<[u8]>,
}
impl EventAssets for EquipmentAssets {
    fn package_facts(
        &mut self,
        _: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(crate::common::no_optional_actor_facts()))
    }

    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<Hierarchy>>> {
        Ok(Some(self.tree.clone()))
    }
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<lycoris_engine::character_files::SourceSpan>> {
        Ok(
            matches!(kind, 0 | 6).then_some(lycoris_engine::character_files::SourceSpan {
                disk: 2038,
                offset: 0,
                length: self.packet.len() as u64,
            }),
        )
    }
    fn prepare_character_file(
        &mut self,
        _: lycoris_engine::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(self.packet.clone()))
    }
}
fn equipment_fixture(bone: &str) -> io::Result<(World, ActorId, ActorId, EquipmentAssets)> {
    use lycoris_engine::{
        commands::request::{EngineRequest, RequestOrigin},
        equipment::EquipmentRequest,
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        interpreter::ScriptHost,
        inventory::ItemInfo,
        world::WorldHost,
    };
    let mut packet = b"Kods".to_vec();
    packet.extend_from_slice(&8u32.to_le_bytes());
    packet.resize(40, 255);
    for (member, data) in [
        (0, b"attributes".as_slice()),
        (1, b"model".as_slice()),
        (7, b"Kods\0\0\0\0".as_slice()),
    ] {
        let offset = (packet.len() - 40) as u32;
        packet[8 + member * 4..12 + member * 4].copy_from_slice(&offset.to_le_bytes());
        packet.extend_from_slice(b"SLZ\0");
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(&0u32.to_le_bytes());
        packet.extend_from_slice(data);
    }
    let mut parameters = vec![0; ITEM_PARAMETER_BYTES];
    parameters[282 * 28..282 * 28 + 2].copy_from_slice(&3164u16.to_le_bytes());
    parameters[282 * 28 + 0x14] = 0x10;
    parameters[282 * 28 + 0x18] = 0x80; // native attachment code10
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "equipment attachment fixture".into(),
        parameters.into(),
    )?;
    seed.ready_mut()
        .unwrap()
        .state
        .people
        .get_mut(92)
        .unwrap()
        .inventory
        .first[0] = ItemInfo([26, 1, 1, 1]);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let parent = actor(&mut world.actors, 92, 0)?;
    world
        .equipment_lists
        .character_created(parent.index as usize, 92)?;
    world.actors.get_mut(parent).unwrap().placement.position = Vector3::new(-399.3, 100., -570.);
    let mut assets = EquipmentAssets {
        tree: Arc::new(graph(bone, [-2.7, -64., 39.7])),
        packet: packet.into(),
    };
    WorldHost {
        world: &mut world,
        assets: &mut assets,
    }
    .request(EngineRequest::Equipment {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 1,
            script: 1,
        },
        request: EquipmentRequest {
            character: 92,
            variant: 0,
            item: 282,
            update_inventory_equipment: false,
            equipment_flags: 0,
            display_type: 1,
            display_operation: 2,
        },
    })?;
    let child = world
        .equipment_lists
        .get(parent.index as usize)
        .unwrap()
        .elements()[0]
        .models[0]
        .character
        .unwrap();
    let key = lycoris_engine::model_resources::Key {
        character: 3164,
        selector: 1,
    };
    assert_eq!(world.model_resources.model(key).unwrap().references, 2);
    Ok((world, parent, child, assets))
}

/// USA priority50002800 skips a bare parent. Child loading still completes;
/// showing an attached parent permits the list's Run and numeric bone fold.
#[test]
fn an_equipment_list_skips_bare_parent_then_attaches_ready_child() -> io::Result<()> {
    let (mut world, parent, child, mut assets) = equipment_fixture("Weapon10")?;
    world.actors.get_mut(parent).unwrap().data_attached = false;
    for _ in 0..32 {
        world.prepare_pending_shared_model_reads(&mut assets)?;
        world.run_actors(&mut assets, 1.)?;
        world.run_shared_model_resources(&mut assets)?;
    }
    let entry = world
        .actors
        .get(child)
        .expect("ordinary manager gate skips bare parent");
    assert_eq!(entry.shared_model_load.unwrap() & 0x3ff, 0);
    assert!(!entry.data_attached);
    assert!(entry.attachment.is_none());
    world.actors.get_mut(parent).unwrap().data_attached = true;
    world.run_actors(&mut assets, 1.)?;
    assert!(world.actors.get(child).unwrap().data_attached);
    assert!(
        close(placed(&world, child), [-402., 36., -530.3]),
        "{:?}",
        placed(&world, child)
    );
    assert_eq!(
        world
            .equipment_lists
            .get(parent.index as usize)
            .unwrap()
            .elements()[0]
            .models[0]
            .flags
            & 3,
        1
    );
    Ok(())
}

#[test]
fn an_equipment_child_is_deleted_when_search_name_misses() -> io::Result<()> {
    let (mut world, parent, child, mut assets) = equipment_fixture("Weapon03")?;
    let mut interpreter = lycoris_engine::interpreter::Interpreter::new(
        lycoris_engine::flags::EventFlags::from_words([0; 256]),
        lycoris_engine::rng::EngineRandom::from_seed(1),
    );
    for _ in 0..32 {
        world.prepare_pending_shared_model_reads(&mut assets)?;
        world.run_actors_with_scripts(&mut assets, 1., Some(&mut interpreter))?;
        world.run_shared_model_resources(&mut assets)?;
        if world.actors.get(child).is_none() {
            break;
        }
    }
    assert!(world.actors.get(child).is_none());
    let slot = &world
        .equipment_lists
        .get(parent.index as usize)
        .unwrap()
        .elements()[0]
        .models[0];
    assert!(slot.character.is_none());
    assert_eq!(slot.flags & 3, 2);
    let key = lycoris_engine::model_resources::Key {
        character: 3164,
        selector: 1,
    };
    assert_eq!(world.model_resources.model(key).unwrap().references, 1);
    assert_eq!(
        world
            .model_resources
            .animation(lycoris_engine::model_resources::Key {
                selector: 0x1801,
                ..key
            })
            .unwrap()
            .references,
        1
    );
    Ok(())
}

#[test]
fn background_parent_moves_with_local_writes_and_keep_world_conversion() -> io::Result<()> {
    struct Background {
        y: f32,
    }
    impl EventAssets for Background {
        fn background_node_matrix(
            &mut self,
            _map: u32,
            node: &[u8; 16],
            _frame: Option<f32>,
            _day: f32,
            _objects: &[lycoris_engine::world::map_object_animation::Frame],
            _state: &mut lycoris_engine::world::BackgroundPoseState,
        ) -> io::Result<Option<lycoris_engine::dynamics::Matrix>> {
            assert_eq!(*node, name("moving_floor"));
            Ok(Some(
                Placement {
                    position: Vector3::new(10.0, self.y, 30.0),
                    ..Default::default()
                }
                .matrix(),
            ))
        }
    }
    for keep_world in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.map.displayed = Some(123);
        let id = actor(&mut world.actors, 1, 0)?;
        let local = Placement {
            position: Vector3::new(1.0, 2.0, 3.0),
            ..Default::default()
        };
        let entry = world.actors.get_mut(id).unwrap();
        entry.placement = local;
        entry.attachment = Some(Attachment::BackgroundRoot {
            name: name("moving_floor"),
            transform: AttachedTransform {
                local,
                world: local,
                resolved: false,
                local_written: false,
                keep_world,
            },
        });
        let mut assets = Background { y: -20.0 };
        world.run_actors(&mut assets, 1.0)?;
        assert!(close(
            placed(&world, id),
            if keep_world {
                [1.0, 2.0, 3.0]
            } else {
                [11.0, -18.0, 33.0]
            }
        ));
        assets.y = -40.0;
        world
            .actors
            .get_mut(id)
            .unwrap()
            .set_local_position(Vector3::new(4.0, 5.0, 6.0));
        world.run_actors(&mut assets, 1.0)?;
        assert!(close(placed(&world, id), [14.0, -35.0, 36.0]));
        world.run_actors(&mut assets, 1.0)?;
        assert!(
            close(placed(&world, id), [14.0, -35.0, 36.0]),
            "world transform must not accumulate"
        );
    }
    Ok(())
}
