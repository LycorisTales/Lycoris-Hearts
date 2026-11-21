use super::*;
use crate::dynamics::tables::{
    ColliderKind, ColliderSpec, JointSpec, LinkSpec, ManagerSpec, joint_flags, link_flags,
};
use crate::dynamics::{
    IDENTITY, Matrix, NodeChannels, Rig, Skeleton, Tick, WorldCollider, WorldInputs,
    constraint_force, link_contact, link_segment,
};
use crate::particles::random::ParticleRandom;
use std::io;

const MAP_A: WorldTree = WorldTree::Map(1);
const MAP_B: WorldTree = WorldTree::Map(2);
const MAP_C: WorldTree = WorldTree::Map(3);

fn world_node(node: u32) -> WorldNode {
    WorldNode {
        spec: ColliderSpec {
            node,
            kind: ColliderKind::Sphere { radius: 1.0 },
            friction: 0.0,
        },
        name: [0; 16],
    }
}

fn tree_nodes(collisions: u32, constraints: u32) -> WorldNodes {
    WorldNodes {
        collisions: (0..collisions).map(world_node).collect(),
        constraints: (0..constraints)
            .map(|node| world_node(100 + node))
            .collect(),
    }
}

/// Each slot as (tree, ordinal); a hole is None.
fn layout(list: &[Option<WorldEntry>]) -> Vec<Option<(WorldTree, u16)>> {
    list.iter()
        .map(|slot| slot.map(|entry| (entry.tree, entry.ordinal)))
        .collect()
}

#[test]
fn adding_fills_the_first_hole_then_appends_until_sixty_four() {
    let mut lists = WorldLists::default();
    lists.add_tree(MAP_A, &tree_nodes(2, 1));
    lists.add_tree(MAP_B, &tree_nodes(1, 0));
    lists.remove_tree(MAP_A);
    assert_eq!(layout(&lists.collisions), [None, None, Some((MAP_B, 0))]);
    assert!(lists.constraints.is_empty());

    lists.add_tree(MAP_C, &tree_nodes(3, 0));
    assert_eq!(
        layout(&lists.collisions),
        [
            Some((MAP_C, 0)),
            Some((MAP_C, 1)),
            Some((MAP_B, 0)),
            Some((MAP_C, 2)),
        ]
    );

    // A tree that adds nothing is still held, so it is never asked again.
    let empty = WorldTree::Map(4);
    lists.mark_tree(empty);
    assert!(lists.holds(empty));
    assert_eq!(lists.collisions.len(), 4);

    let many = WorldTree::Actor {
        id: crate::actors::ActorId {
            index: 5,
            generation: 1,
        },
        disk: 77,
        selector: None,
    };
    lists.add_tree(many, &tree_nodes(70, 0));
    assert_eq!(lists.collisions.len(), WORLD_LIST_CAPACITY);
    assert_eq!(
        layout(&lists.collisions).last().copied().flatten(),
        Some((many, 59)),
        "the sixty-fifth entry and every later one are dropped"
    );

    // Adding a held tree again changes nothing.
    let before = lists.clone();
    lists.add_tree(MAP_B, &tree_nodes(5, 5));
    assert_eq!(lists, before);
}

#[test]
fn removing_a_tree_leaves_holes_and_trims_the_tail() {
    let mut lists = WorldLists::default();
    lists.add_tree(MAP_A, &tree_nodes(1, 1));
    lists.add_tree(MAP_B, &tree_nodes(1, 1));
    lists.remove_tree(MAP_A);
    lists.add_tree(MAP_A, &tree_nodes(2, 0));
    assert_eq!(
        layout(&lists.collisions),
        [Some((MAP_A, 0)), Some((MAP_B, 0)), Some((MAP_A, 1))]
    );
    assert_eq!(layout(&lists.constraints), [None, Some((MAP_B, 0))]);

    lists.remove_tree(MAP_A);
    assert_eq!(layout(&lists.collisions), [None, Some((MAP_B, 0))]);
    lists.remove_tree(MAP_B);
    assert!(lists.collisions.is_empty());
    assert!(lists.constraints.is_empty());
    assert!(lists.trees.is_empty());
}

// ---------------------------------------------------------------------------
// The managers' world arms
// ---------------------------------------------------------------------------

const ROOT: usize = 0;
const TIP: usize = 1;
const BALL: usize = 2;
const BOX: usize = 3;

const BALL_RADIUS: f32 = 2.0;
const BOX_EXTENTS: [f32; 3] = [5.0, 2.0, 5.0];
const BOX_FRICTION: f32 = 0.4;

fn node_at(position: [f32; 3]) -> NodeChannels {
    NodeChannels {
        position,
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: IDENTITY,
        runtime_root: false,
    }
}

fn ball(node: usize) -> ColliderSpec {
    ColliderSpec {
        node: node as u32,
        kind: ColliderKind::Sphere {
            radius: BALL_RADIUS,
        },
        friction: 0.3,
    }
}

fn clamp_box() -> ColliderSpec {
    ColliderSpec {
        node: BOX as u32,
        kind: ColliderKind::Box {
            extents: BOX_EXTENTS,
        },
        friction: BOX_FRICTION,
    }
}

/// A fixed root holding a free tip ten units out, a ball under the link and
/// a box below the tip; neither collides unless a table names it.
fn chain_rig(
    collisions: Vec<ColliderSpec>,
    own_box: bool,
    link_bits: u8,
    tip_flags: u8,
) -> io::Result<Rig> {
    let nodes = [
        node_at([0.; 3]),
        node_at([10., 0., 0.]),
        node_at([5., 1., 0.]),
        node_at([10., -3., 0.]),
    ];
    let mut skeleton = Skeleton::new(&nodes, &[None, Some(0), None, None], IDENTITY)?;
    skeleton.begin_input(IDENTITY);
    skeleton.commit_input();
    let joint = |node: usize, fixed, link_count, flags, constraint| JointSpec {
        node: node as u32,
        constraint,
        mass: 1.0,
        radius: 2.0,
        motion_rate: 0.0,
        drag: 0.0,
        rest_rate: 0.0,
        fixed,
        flags,
        link_count,
    };
    let spec = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.; 3],
        joints: vec![
            joint(ROOT, true, 1, 0, None),
            joint(TIP, false, 0, tip_flags, own_box.then_some(BOX as u32)),
        ],
        links: vec![LinkSpec {
            source: 0,
            target: 1,
            stiffness: 1.0,
            radius: 0.5,
            trim_start: 0.0,
            trim_end: 0.0,
            kind: 0,
            flags: link_bits,
            offset: [0.; 3],
            scale: [1.; 3],
        }],
        collisions,
        constraints: if own_box {
            vec![clamp_box()]
        } else {
            Vec::new()
        },
        ik_after_collision: false,
        root: None,
    };
    Rig::new(vec![spec], skeleton, None)
}

fn world_matrix(rig: &mut Rig, node: usize) -> Matrix {
    rig.skeleton_mut().render_world(node)
}

/// One tick, recording the points the landscape is asked about.
fn step(rig: &mut Rig, lists: WorldInputs<'_>) -> Vec<[f32; 3]> {
    let mut asked = Vec::new();
    let mut random = ParticleRandom::new(7, 1);
    rig.advance_with_world_lists(
        Tick {
            tick: 1,
            ..Tick::default()
        },
        &[],
        &mut random,
        &mut |point: [f32; 3]| {
            asked.push(point);
            None
        },
        lists,
    );
    asked
}

/// Every joint's position and friction, bit for bit.
fn joints(rig: &Rig) -> Vec<[u32; 4]> {
    (0..2)
        .map(|joint| {
            let [x, y, z] = rig.joint_position(0, joint).unwrap_or([f32::NAN; 3]);
            let friction = rig.joint_friction(0, joint).unwrap_or(f32::NAN);
            [x, y, z, friction].map(f32::to_bits)
        })
        .collect()
}

#[test]
fn a_manager_ignores_the_world_lists_unless_its_switch_is_on() -> io::Result<()> {
    let mut plain = chain_rig(Vec::new(), false, link_flags::COLLISION, 0)?;
    let mut offered = chain_rig(Vec::new(), false, link_flags::COLLISION, 0)?;
    let collisions = [Some(WorldCollider {
        spec: ball(BALL),
        matrix: world_matrix(&mut offered, BALL),
    })];
    let constraints = [Some(WorldCollider {
        spec: clamp_box(),
        matrix: world_matrix(&mut offered, BOX),
    })];
    assert!(!offered.uses_world_lists());
    step(&mut plain, WorldInputs::default());
    step(
        &mut offered,
        WorldInputs {
            collisions: &collisions,
            constraints: &constraints,
        },
    );
    assert_eq!(joints(&offered), joints(&plain));
    Ok(())
}

#[test]
fn world_colliders_follow_the_managers_own_colliders() -> io::Result<()> {
    let mut plain = chain_rig(Vec::new(), false, link_flags::COLLISION, 0)?;
    let mut own = chain_rig(vec![ball(BALL)], false, link_flags::COLLISION, 0)?;
    let mut world = chain_rig(Vec::new(), false, link_flags::COLLISION, 0)?;
    world.managers[0].world = true;
    assert!(world.uses_world_lists());
    let collisions = [
        None,
        Some(WorldCollider {
            spec: ball(BALL),
            matrix: world_matrix(&mut world, BALL),
        }),
    ];
    step(&mut plain, WorldInputs::default());
    step(&mut own, WorldInputs::default());
    step(
        &mut world,
        WorldInputs {
            collisions: &collisions,
            constraints: &[],
        },
    );
    assert_ne!(joints(&own), joints(&plain), "the ball pushes the link");
    assert_eq!(joints(&world), joints(&own));
    Ok(())
}

#[test]
fn world_constraints_run_after_the_joints_own_constraint() -> io::Result<()> {
    let landscape = joint_flags::LANDSCAPE;
    let mut plain = chain_rig(Vec::new(), false, 0, landscape)?;
    let mut own = chain_rig(Vec::new(), true, 0, landscape)?;
    let mut world = chain_rig(Vec::new(), false, 0, landscape)?;
    world.managers[0].world = true;
    let constraints = [Some(WorldCollider {
        spec: clamp_box(),
        matrix: world_matrix(&mut world, BOX),
    })];
    step(&mut plain, WorldInputs::default());
    let own_asked = step(&mut own, WorldInputs::default());
    let world_asked = step(
        &mut world,
        WorldInputs {
            collisions: &[],
            constraints: &constraints,
        },
    );
    assert_ne!(joints(&own), joints(&plain), "the box moves the tip");
    assert_eq!(joints(&world), joints(&own));
    assert_eq!(world_asked, own_asked);
    // The box takes the tip to its centre; the landscape sees it there.
    assert_eq!(world_asked, [[10.0, -1.0, 0.0]]);
    assert_eq!(world.joint_friction(0, TIP), Some(BOX_FRICTION));
    // The fixed root lies outside the box and is left alone.
    assert_eq!(world.joint_position(0, ROOT), Some([0.0; 3]));
    assert_eq!(world.joint_friction(0, ROOT), Some(0.0));
    Ok(())
}

#[test]
fn each_collider_sees_the_link_the_previous_contact_moved() -> io::Result<()> {
    let balls = vec![ball(BALL), ball(BALL)];
    let mut rig = chain_rig(balls, false, link_flags::COLLISION, 0)?;
    let state = rig.managers[0];
    let link = rig.specs[0].links[0];
    let origin = {
        let matrix = world_matrix(&mut rig, BALL);
        [matrix[0][3], matrix[1][3], matrix[2][3]]
    };
    let radius = crate::fall_control::ee::add(BALL_RADIUS, link.radius);
    let span = crate::fall_control::ee::add(link.trim_start, link.trim_end);
    let start = (rig.store.position[0], rig.store.position[1]);
    let push = |positions: ([f32; 3], [f32; 3]), segment: ([f32; 3], [f32; 3])| match link_contact(
        origin, None, segment.0, segment.1, radius,
    ) {
        Some((unit, t, depth)) => constraint_force(positions, (true, false), unit, t, depth),
        None => positions,
    };
    let segment = |positions: ([f32; 3], [f32; 3])| {
        link_segment(positions.0, positions.1, [0.; 3], &link, span)
    };
    let once = push(start, segment(start));
    let expected = push(once, segment(once));
    let stale = push(once, segment(start));
    assert_ne!(expected, stale, "a reload changes the second contact");

    assert!(rig.link_collision(state, WorldInputs::default()));
    assert_eq!((rig.store.position[0], rig.store.position[1]), expected);
    Ok(())
}

#[test]
fn each_local_collider_sees_the_link_the_previous_contact_moved() -> io::Result<()> {
    let bits = link_flags::COLLISION | link_flags::LOCAL_SPACE;
    let mut twice = chain_rig(vec![ball(BALL), ball(BALL)], false, bits, 0)?;
    let mut once = chain_rig(vec![ball(BALL)], false, bits, 0)?;
    let (state, single) = (twice.managers[0], once.managers[0]);
    assert!(once.link_collision(single, WorldInputs::default()));
    let first = once.store.position.clone();
    assert!(once.link_collision(single, WorldInputs::default()));
    assert!(twice.link_collision(state, WorldInputs::default()));
    assert_ne!(first, once.store.position, "the second pass still pushes");
    assert_eq!(twice.store.position, once.store.position);
    Ok(())
}
