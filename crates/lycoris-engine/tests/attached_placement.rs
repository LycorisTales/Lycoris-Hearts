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
fn a_halted_parent_draws_and_carries_children_where_it_last_ran() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world.actors, 1140, 0)?;
    let child = actor(&mut world.actors, 4089, 1)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(-8901.0, 0.0, 612.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.placement.position = Vector3::new(0.0, -40.0, 0.0);
    }
    let mut assets = Assets::default();
    attach(&mut world, child, parent, [0u8; 16], false);
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, child), [-8901.0, -40.0, 612.0]));

    // +0x09 set: no CCharacterManager::Run mask admits it, so neither its
    // drawn root nor its children move with the PRS written meanwhile.
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.halt_mask = 1;
        entry.placement.position = Vector3::new(0.0, 0.0, 0.0);
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-8901.0, -40.0, 612.0]),
        "{:?}",
        placed(&world, child)
    );
    let drawn = |world: &World| {
        world
            .actors
            .get(parent)
            .map_or([0.; 3], |entry| entry.drawn_placement().position.as_array())
    };
    assert!(close(drawn(&world), [-8901.0, 0.0, 612.0]));

    if let Some(entry) = world.actors.get_mut(parent) {
        entry.halt_mask = 0;
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, child), [0.0, -40.0, 0.0]));
    assert!(close(drawn(&world), [0.0, 0.0, 0.0]));
    Ok(())
}

#[test]
fn a_model_less_parent_is_made_once_by_its_first_child() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(parent) = world.actors.create(1062, 1, None, 0)? else {
        return Err(io::Error::other("the store refused a create"));
    };
    let child = actor(&mut world.actors, 4001, 1)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(100.0, 0.0, 50.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.placement.position = Vector3::new(0.0, -100.0, 0.0);
    }
    let mut assets = Assets::default();
    attach(&mut world, child, parent, [0u8; 16], false);
    world.run_actors(&mut assets, 1.0)?;
    // AttachParent 28A918 links the bare handler; the child's MakeMatrix
    // 1CEB18 makes it from its PRS, as 757/2's 4001 v1-v3 under 1062 v1 /
    // 1064 show on console.
    assert!(
        close(placed(&world, child), [100.0, -100.0, 50.0]),
        "{:?}",
        placed(&world, child)
    );
    // No manager remakes a handler without a model, so it stays made.
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.placement.position = Vector3::new(500.0, 0.0, 0.0);
    }
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [100.0, -100.0, 50.0]),
        "{:?}",
        placed(&world, child)
    );
    assert_eq!(assets.asks, 0);
    Ok(())
}

#[test]
fn a_hidden_parent_holds_its_last_made_matrices_for_visible_children() -> io::Result<()> {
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
    // USA SetCharaPosition28AE34 only dirties the hidden model's PRS. The
    // child's MakeMatrix1CEAF0 reads the hand as last made, under the never
    // run handler's identity +0x90 (757/2 console: 4089 at (47.3, -73, -1.3)).
    assert!(
        close(placed(&world, child), [20.0, -75.0, 13.0]),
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
        close(placed(&world, root_child), [5.0, -145.0, 21.0]),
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

    // Hidden again and moved: the children stay where the last Run made them.
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.render.no_render = true;
        entry.placement.position = Vector3::new(0.0, 0.0, 0.0);
    }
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
