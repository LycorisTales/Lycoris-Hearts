use super::*;
use crate::{
    actors::CreateOutcome,
    animation_precreate::collision::{CollisionControllerLayout, CollisionRuntimeState},
    dynamics::{IDENTITY, NodeChannels},
    placement::{AttachedTransform, Vector3},
    world::PlaybackPolicy,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}

#[test]
fn shockwave_mutates_first_attack_box_with_a_radius_cap_and_preserves_other_words() {
    let first = box_volume([1.0, 2.0, 3.0], [100.0, 40.0, 80.0]);
    let second = box_volume([9.0, 8.0, 7.0], [200.0; 3]);
    let layout = CollisionControllerLayout {
        handler_present: true,
        nodes: vec![
            CollisionNode {
                volume_index: 0,
                broad_channel: 4,
                ..Default::default()
            },
            CollisionNode {
                volume_index: 1,
                broad_channel: 8,
                ..Default::default()
            },
        ],
        volume_count: 2,
        volume_words: vec![first, second],
    };
    let mut state = CollisionRuntimeState::from_layout(layout).unwrap();
    assert_eq!(resize_shockwave_rta(&mut state, 80.0).unwrap(), 80.0);
    assert_eq!(
        state.volumes()[0][..3]
            .iter()
            .copied()
            .map(f32::from_bits)
            .collect::<Vec<_>>(),
        [40.0, 16.0, 32.0]
    );
    assert_eq!(state.volumes()[0][3..], first[3..]);
    assert_eq!(state.volumes()[1], second);
    assert_eq!(resize_shockwave_rta(&mut state, 1000.0).unwrap(), 80.0);
    state.volume_mut(0).unwrap()[3] = 0x21;
    assert_eq!(resize_shockwave_rta(&mut state, 60.0).unwrap(), 60.0);
    assert_eq!(
        state.volumes()[1],
        second,
        "first qualifying non-box still ends search"
    );
}

fn matrix(position: [f32; 3]) -> Matrix {
    let mut value = IDENTITY;
    for axis in 0..3 {
        value[axis][3] = position[axis];
    }
    value
}

fn sphere(centre: [f32; 3], radius: f32, tag: u8) -> [u32; 8] {
    [
        0,
        0,
        0,
        u32::from(tag),
        centre[0].to_bits(),
        centre[1].to_bits(),
        centre[2].to_bits(),
        radius.to_bits(),
    ]
}

fn box_volume(centre: [f32; 3], extent: [f32; 3]) -> [u32; 8] {
    [
        extent[0].to_bits(),
        extent[1].to_bits(),
        extent[2].to_bits(),
        0x20,
        centre[0].to_bits(),
        centre[1].to_bits(),
        centre[2].to_bits(),
        0,
    ]
}

fn node(channel: u8, volume: i16, position: [f32; 3]) -> PosedCollisionNode {
    PosedCollisionNode {
        source: CollisionNode {
            broad_channel: channel,
            volume_channel: channel,
            volume_index: volume,
            last_sibling: true,
            sphere_words: [0.0, 0.0, 0.0, 100.0].map(f32::to_bits),
            ..Default::default()
        },
        matrix: Some(matrix(position)),
        volume_matrix: Some(matrix(position)),
    }
}

fn actor(index: u16, channel: u8, position: [f32; 3]) -> ActorHitGeometry {
    ActorHitGeometry {
        actor: id(index),
        position,
        attribute: Some(0x00c1_0001),
        attack_angle: std::f32::consts::FRAC_PI_2,
        collision_present: true,
        character_bone_parent: false,
        handler_present: true,
        nodes: vec![node(channel, 0, position)],
        volumes: vec![sphere([0.0; 3], 2.0, 0x21)],
    }
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 0.00002,
            "axis {axis}: {actual:?} != {expected:?}"
        );
    }
}

#[test]
fn shortest_sphere_uses_pivoted_centre_and_authored_radius_even_inside() -> io::Result<()> {
    let mut source = actor(0, 4, [50.0, 0.0, 0.0]);
    let mut pivoted = matrix([6.0, 0.0, 0.0]);
    for axis in 0..3 {
        pivoted[axis][axis] = 3.0;
    }
    source.nodes[0].volume_matrix = Some(pivoted);
    let geometry = BattleHitGeometry::from_actors([source])?;
    let answer = geometry.shortest(id(0), [10.0, 0.0, 0.0], 4);
    close(answer.point, [8.0, 0.0, 0.0]);
    assert_eq!(answer.reference, Some([6.0, 0.0, 0.0]));
    close(
        geometry.shortest(id(0), [6.5, 0.0, 0.0], 4).point,
        [8.0, 0.0, 0.0],
    );
    close(
        geometry.shortest(id(0), [6.0, 0.0, 0.0], 4).point,
        [6.0, 0.0, 0.0],
    );
    Ok(())
}

#[test]
fn shortest_box_selects_plane_ray_intersection_and_parallel_faces_saturate() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.volumes = vec![box_volume([0.0; 3], [1.0; 3])];
    let geometry = BattleHitGeometry::from_actors([source])?;
    // Clamp-to-box would be [1,1,0]. The ray to the centre meets +Y first.
    close(
        geometry.shortest(id(0), [3.0, 4.0, 0.0], 4).point,
        [0.75, 1.0, 0.0],
    );
    // The final +/-Y faces are parallel; they must not replace +Z with NaN.
    close(
        geometry.shortest(id(0), [3.0, 0.0, 4.0], 4).point,
        [0.75, 0.0, 1.0],
    );
    assert_eq!(ee_div(0.0, 0.0).to_bits(), f32::MAX.to_bits());
    assert_eq!(ee_div(1.0, -0.0).to_bits(), (-f32::MAX).to_bits());
    assert_eq!(
        ee_div(-1.0, f32::from_bits(1)).to_bits(),
        (-f32::MAX).to_bits()
    );
    Ok(())
}

#[test]
fn native_inverse_handles_scaled_sheared_and_translated_models() {
    let authored = [
        [2.0, 0.5, 0.0, 7.0],
        [0.0, 3.0, 0.25, -4.0],
        [0.0, 0.0, 4.0, 2.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let inverse = native_inverse(&authored);
    for point in [[0.0, 0.0, 0.0], [3.0, -2.0, 1.0], [-8.0, 7.0, 4.0]] {
        close(
            xyz(transform(
                &inverse,
                transform(&authored, homogeneous(point)),
            )),
            point,
        );
    }
}

#[test]
fn malformed_references_cycles_nonfinite_and_work_budgets_are_rejected() {
    let mut source = actor(0, 4, [0.0; 3]);
    source.volumes[0][3] = 1;
    assert!(BattleHitGeometry::from_actors([source]).is_err());
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes[0].source.child_index = Some(1);
    assert!(BattleHitGeometry::from_actors([source]).is_err());
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes[0].source.child_index = Some(0);
    assert!(BattleHitGeometry::from_actors([source]).is_err());
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes[0].source.sphere_words[3] = f32::NAN.to_bits();
    assert!(BattleHitGeometry::from_actors([source]).is_err());
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes.resize(513, source.nodes[0]);
    assert!(BattleHitGeometry::from_actors([source]).is_err());
    let source = actor(0, 4, [0.0; 3]);
    assert!(BattleHitGeometry::from_actors([source.clone(), source]).is_err());
}

#[derive(Default)]
struct PreparedAssets {
    reads: usize,
}
impl EventAssets for PreparedAssets {
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        self.reads += 1;
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Bone");
        Ok(Some(Arc::new((
            vec![name],
            vec![NodeChannels {
                position: [1.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                pivot: matrix([5.0, 0.0, 0.0]),
                runtime_root: false,
            }],
            vec![None],
            vec![0],
        ))))
    }
}

fn add_world_actor(world: &mut World, number: u32, position: [f32; 3]) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(
        number,
        0,
        crate::placement::character_file(number, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.collision_present = true;
    actor.floor.attribute = 0x00c1_0001;
    actor.placement.position = Vector3::new(position[0], position[1], position[2]);
    let mut collision = node(0x20, 0, [0.0; 3]).source;
    collision.name[..4].copy_from_slice(b"Bone");
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: vec![collision],
            volume_count: 1,
            volume_words: vec![sphere([0.0; 3], 1.0, 0x21)],
        })?;
    Ok(id)
}

#[test]
fn attached_collision_and_world_queries_use_current_parent_base_and_own_pivot() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
    let child = add_world_actor(&mut world, 3001, [-100.0, 0.0, 0.0])?;
    let mut bone = [0; 16];
    bone[..4].copy_from_slice(b"Bone");
    let local = crate::placement::Placement {
        position: Vector3::new(3.0, 0.0, 0.0),
        ..Default::default()
    };
    world.actors.get_mut(child).unwrap().attachment = Some(Attachment::CharacterBone {
        parent,
        bone,
        transform: AttachedTransform {
            local,
            resolved: true,
            ..Default::default()
        },
    });
    let mut assets = PreparedAssets::default();
    for parent_x in [10.0, 30.0] {
        world.actors.get_mut(parent).unwrap().placement.position.x = parent_x;
        // Both reads happen before any attached-placement fold, and the
        // second follows a parent write after this Run's graph was posed.
        let snapshot = world.battle_prepare_hit_geometry(&mut assets)?;
        let posed = snapshot.actor(child).unwrap();
        assert_eq!(posed.position, [parent_x + 4.0, 0.0, 0.0]);
        assert_eq!(posed.nodes[0].matrix.unwrap()[0][3], parent_x + 5.0);
        assert_eq!(posed.nodes[0].volume_matrix.unwrap()[0][3], parent_x + 10.0);
        let capture_root = world
            .position_character_matrix(
                &mut assets,
                child,
                crate::commands::actor_semantics::NodeName::None,
                &mut Vec::new(),
            )?
            .unwrap();
        assert_eq!(capture_root[0][3], parent_x + 4.0);
        let named_world = world
            .position_character_matrix(
                &mut assets,
                child,
                crate::commands::actor_semantics::NodeName::Inline(bone),
                &mut Vec::new(),
            )?
            .unwrap();
        assert_eq!(named_world[0][3], parent_x + 10.0);
        let super::super::AttachNode::Resolved(camera_node) =
            world.attach_node_matrix(&mut assets, child, &bone)?
        else {
            panic!("camera source node must resolve");
        };
        assert_eq!(camera_node[0][3], parent_x + 10.0);
        assert_eq!(
            world.actors.get(child).unwrap().placement.position.x,
            -100.0
        );
    }
    // Named hierarchy data is cached, but its world pose is refreshed.
    assert_eq!(assets.reads, 2);
    Ok(())
}

/// The actor's posed attach graph and the index of its "Bone" node.
fn posed_bone(world: &mut World, actor: ActorId) -> (&mut Skeleton, usize) {
    let graph = world
        .attach_graphs
        .iter_mut()
        .find(|graph| graph.actor == actor)
        .unwrap();
    let index = graph
        .names
        .iter()
        .position(|name| name[..4] == *b"Bone")
        .unwrap();
    (graph.skeleton.as_deref_mut().unwrap(), index)
}

#[test]
fn repeated_hit_geometry_reuses_only_bit_identical_poses() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
    let mut assets = PreparedAssets::default();
    let slot = usize::from(actor.index);
    // A remembered matrix only a reused pose can answer with.
    let mark = Some(matrix([-1.0, -2.0, -3.0]));
    let first = world.battle_prepare_hit_geometry(&mut assets)?;
    let own = first.actor(actor).unwrap().nodes[0];
    // The graph read in place holds the actor's own pose.
    let (skeleton, index) = posed_bone(&mut world, actor);
    assert_eq!(Some(skeleton.world(index)), own.matrix);
    assert_eq!(Some(skeleton.render_world(index)), own.volume_matrix);
    world.hit_pose_memo[slot].as_mut().unwrap().nodes[0].matrix = mark;
    let reused = world.battle_prepare_hit_geometry(&mut assets)?;
    assert_eq!(
        reused.actor(actor).unwrap().nodes[0].matrix,
        mark,
        "an unchanged pose is reused"
    );
    world.hit_pose_memo[slot].as_mut().unwrap().nodes[0].matrix = own.matrix;
    assert_eq!(world.battle_prepare_hit_geometry(&mut assets)?, first);
    world.actors.get_mut(actor).unwrap().placement.posture.yaw = 0.5;
    world.hit_pose_memo[slot].as_mut().unwrap().nodes[0].matrix = mark;
    let turned = world.battle_prepare_hit_geometry(&mut assets)?;
    assert_ne!(
        turned.actor(actor).unwrap().nodes[0].matrix,
        mark,
        "a turned actor is posed again"
    );
    let mut fresh = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let other = add_world_actor(&mut fresh, 1, [10.0, 0.0, 0.0])?;
    fresh.actors.get_mut(other).unwrap().placement.posture.yaw = 0.5;
    let expected = fresh.battle_prepare_hit_geometry(&mut PreparedAssets::default())?;
    let posed = turned.actor(actor).unwrap();
    let fresh_posed = expected.actor(other).unwrap();
    assert_eq!(posed.position, fresh_posed.position);
    assert_eq!(posed.nodes, fresh_posed.nodes);
    world.actors.get_mut(actor).unwrap().placement.posture.yaw = 0.0;
    assert_eq!(world.battle_prepare_hit_geometry(&mut assets)?, first);
    Ok(())
}

#[test]
fn a_root_override_poses_a_copy_and_leaves_the_graph_pose() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
    let mut assets = PreparedAssets::default();
    let own = world.battle_geometry_actor(&mut assets, actor, None)?;
    let posture = world.actors.get(actor).unwrap().placement.posture;
    let point = Some(([50.0, 0.0, 0.0], posture));
    let moved = world.battle_geometry_actor(&mut assets, actor, point)?;
    assert_eq!(moved.position, [50.0, 0.0, 0.0]);
    let node = moved.nodes[0].matrix.unwrap();
    close([node[0][3], node[1][3], node[2][3]], [51.0, 0.0, 0.0]);
    // Later readers this Run still find the actor's own pose in the graph.
    let (skeleton, index) = posed_bone(&mut world, actor);
    assert_eq!(Some(skeleton.world(index)), own.nodes[0].matrix);
    assert_eq!(
        Some(skeleton.render_world(index)),
        own.nodes[0].volume_matrix
    );
    assert_eq!(world.battle_geometry_actor(&mut assets, actor, None)?, own);
    Ok(())
}

#[test]
fn battle_centre_refreshes_attached_parent_and_preserves_walk_and_display_gates() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
    let child = add_world_actor(&mut world, 3001, [-100.0, 0.0, 0.0])?;
    let mut bone = [0; 16];
    bone[..4].copy_from_slice(b"Bone");
    {
        let actor = world.actors.get_mut(parent).unwrap();
        actor.display_world = Some(actor.placement);
        actor.render.no_render = true;
        actor.halt_mask = 8;
    }
    {
        let actor = world.actors.get_mut(child).unwrap();
        actor.display_world = Some(actor.placement);
        actor.attachment = Some(Attachment::CharacterBone {
            parent,
            bone,
            transform: AttachedTransform {
                local: crate::placement::Placement {
                    position: Vector3::new(3.0, 0.0, 0.0),
                    ..Default::default()
                },
                resolved: true,
                ..Default::default()
            },
        });
        actor.camera_walk = Some(crate::character_display::CharacterWalk {
            centre_x: 2.0,
            height: 100.0,
            centre_z: 4.0,
            radius: 5.0,
            half_x: 5.0,
            half_z: 5.0,
            kind: 1,
        });
    }
    let retained_parent = world.actors.get(parent).unwrap().display_world;
    let retained_child = world.actors.get(child).unwrap().display_world;
    let mut assets = PreparedAssets::default();
    for x in [30.0, 70.0] {
        world
            .actors
            .get_mut(parent)
            .unwrap()
            .set_local_position(Vector3::new(x, 0.0, 0.0));
        // Parent bone base is x+1, child local adds3. Parent render pivot5
        // is excluded, and Walk adds its own unit-scale offset (2,-50,4).
        assert_eq!(
            world.battle_native_centre(&mut assets, child)?,
            [x + 6.0, -50.0, 4.0]
        );
        world.actors.get_mut(child).unwrap().collision_present = false;
        assert_eq!(
            world.battle_native_centre(&mut assets, child)?,
            [x + 4.0, 0.0, 0.0]
        );
        world.actors.get_mut(child).unwrap().collision_present = true;
        assert_eq!(
            world.actors.get(parent).unwrap().display_world,
            retained_parent
        );
        assert_eq!(
            world.actors.get(child).unwrap().display_world,
            retained_child
        );
        assert!(world.actors.get(parent).unwrap().render.no_render);
        assert_eq!(world.actors.get(parent).unwrap().halt_mask, 8);
    }
    world.actors.get_mut(child).unwrap().data_attached = false;
    assert_eq!(world.battle_native_centre(&mut assets, child)?, [0.0; 3]);
    Ok(())
}

#[test]
fn sphere_and_box_tests_follow_the_vu0_sequences() {
    // ((dx2 + dy2) - r2) + dz2 `c.le.s` 0, so touching spheres meet and one
    // ulp further apart do not.
    assert!(sphere_intersects([0.0; 3], 1.0, [2.0, 0.0, 0.0], 1.0));
    assert!(!sphere_intersects(
        [0.0; 3],
        1.0,
        [f32::from_bits(2.0f32.to_bits() + 1), 0.0, 0.0],
        1.0
    ));
    // Two unit boxes on the same axes overlap until the gap opens.
    assert!(boxes_intersect(
        [0.0; 3],
        [1.0; 3],
        &IDENTITY,
        [1.5, 0.0, 0.0],
        [1.0; 3],
        &IDENTITY
    ));
    assert!(!boxes_intersect(
        [0.0; 3],
        [1.0; 3],
        &IDENTITY,
        [2.5, 0.0, 0.0],
        [1.0; 3],
        &IDENTITY
    ));
}

#[test]
fn inverse_row_scale_sums_the_port_rows() {
    // A row-vector matrix in memory: lane j is row j.
    let matrix = [
        [3.0, 4.0, 0.0, 9.0],
        [0.0, 1.0, 0.0, 9.0],
        [0.0, 0.0, 2.0, 9.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert_eq!(inverse_row_scale(&matrix), 5.0);
}
