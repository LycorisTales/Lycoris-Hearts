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
fn shockwave_mutates_first_attack_box_with_native_radius_cap_and_preserves_other_words() {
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

#[test]
fn collision_size_updates_attack_spheres_in_masked_roots_children_and_live_node_bounds() {
    let old_root = sphere([1.0, 2.0, 3.0], 7.0, 0x21);
    let first = sphere([4.0, 5.0, 6.0], 8.0, 0x11); // disabled, still visited
    let untouched_box = box_volume([7.0, 8.0, 9.0], [30.0; 3]);
    let last = sphere([10.0, 11.0, 12.0], 9.0, 0x21);
    let mut box_without_last = untouched_box;
    box_without_last[3] &= !0x20;
    let initial_sphere = [1.0, 2.0, 3.0, 90.0].map(f32::to_bits);
    let mut state = CollisionRuntimeState::from_layout(CollisionControllerLayout {
        handler_present: true,
        nodes: vec![
            CollisionNode {
                volume_index: 0,
                broad_channel: 0x20,
                child_index: Some(1),
                sphere_words: initial_sphere,
                ..Default::default()
            },
            CollisionNode {
                volume_index: 1,
                broad_channel: 4,
                last_sibling: true,
                sphere_words: initial_sphere,
                ..Default::default()
            },
        ],
        volume_count: 4,
        volume_words: vec![old_root, first, box_without_last, last],
    })
    .unwrap();
    let before = state.clone();
    set_collision_size(&mut state, 0.0).unwrap();
    assert_eq!(state, before);
    set_collision_size(&mut state, -20.0).unwrap();
    assert_eq!(state, before);
    set_collision_size(&mut state, 45.0).unwrap();
    assert_eq!(state.volumes()[0], old_root, "hurt volume remains authored");
    assert_eq!(
        state.volumes()[2],
        box_without_last,
        "only sphere volumes change"
    );
    for (index, authored) in [(1, first), (3, last)] {
        assert_eq!(state.volumes()[index][..3], [45.0f32.to_bits(); 3]);
        assert_eq!(state.volumes()[index][3..7], authored[3..7]);
        assert_eq!(state.volumes()[index][7], 45.0f32.to_bits());
    }
    for node in &state.layout().nodes {
        assert_eq!(node.sphere_words, [0, 0, 0, 1045.0f32.to_bits()]);
    }
    let mut old_digest = Vec::new();
    before.fold_digest(&mut |word| old_digest.push(word));
    let mut changed_digest = Vec::new();
    state.fold_digest(&mut |word| changed_digest.push(word));
    assert_ne!(old_digest, changed_digest);
    assert!(set_collision_size(&mut state, f32::NAN).is_err());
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
fn subtree_and_current_volume_masks_have_distinct_native_gates() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes[0].source.child_index = Some(1);
    source.nodes.push(node(4, 0, [0.0; 3]));
    source.nodes[0].source.broad_channel = 2;
    let victim = actor(1, 0x20, [0.0; 3]);
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), victim.clone()])?;
    // When both nodes own volumes, rejected +8 prunes this entire pair.
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    source.nodes[0].source.volume_index = -1;
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), victim.clone()])?;
    assert!(geometry.overlaps(id(0), id(1), false, 4, 0x20));
    source.nodes[0].source.volume_channel = 2;
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    Ok(())
}

#[test]
fn shortest_iterator_skips_masked_volume_lists_and_still_visits_children() -> io::Result<()> {
    let mut source = actor(0, 4, [30.0, 0.0, 0.0]);
    source.nodes[0].source.child_index = Some(1);
    source.nodes[0].source.broad_channel = 2;
    source.nodes.push(node(4, 0, [0.0; 3]));
    let geometry = BattleHitGeometry::from_actors([source.clone()])?;
    close(
        geometry.shortest(id(0), [10.0, 0.0, 0.0], 4).point,
        [2.0, 0.0, 0.0],
    );
    source.nodes[0].source.volume_index = -1;
    let geometry = BattleHitGeometry::from_actors([source])?;
    close(
        geometry.shortest(id(0), [10.0, 0.0, 0.0], 4).point,
        [2.0, 0.0, 0.0],
    );
    Ok(())
}

#[test]
fn disabled_volume_is_skipped_by_intersection_and_retained_by_shortest() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.volumes = vec![
        sphere([7.0, 0.0, 0.0], 1.0, 0x11),
        sphere([0.0; 3], 1.0, 0x21),
    ];
    let victim = actor(1, 0x20, [7.0, 0.0, 0.0]);
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    close(
        geometry.shortest(id(0), [10.0, 0.0, 0.0], 4).point,
        [8.0, 0.0, 0.0],
    );
    Ok(())
}

#[test]
fn shot_path_keeps_height_and_character_path_adds_facing_angle() -> io::Result<()> {
    let source = actor(0, 4, [0.0; 3]);
    let raised = actor(1, 0x20, [0.0, 8.0, 0.0]);
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), raised])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    let behind = actor(1, 0x20, [0.0, 0.0, -3.0]);
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), behind])?;
    assert!(geometry.overlaps(id(0), id(1), false, 4, 0x20));
    assert!(!geometry.overlaps(id(0), id(1), true, 4, 0x20));
    let ahead = actor(1, 0x20, [0.0, 0.0, 3.0]);
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), ahead])?;
    assert!(geometry.overlaps(id(0), id(1), true, 4, 0x20));
    let coincident = actor(1, 0x20, [0.0; 3]);
    let mut geometry = BattleHitGeometry::from_actors([source, coincident])?;
    // Native zero-length normalization saturates its reciprocal, giving zero.
    assert!(!geometry.overlaps(id(0), id(1), true, 4, 0x20));
    Ok(())
}

#[test]
fn facing_angle_uses_first_intersected_node_pair() -> io::Result<()> {
    let source = actor(0, 4, [0.0; 3]);
    let mut victim = actor(1, 0x20, [0.0, 0.0, -3.0]);
    victim.nodes[0].source.child_index = Some(1);
    victim.nodes.push(node(0x20, 0, [0.0, 0.0, 3.0]));
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(!geometry.overlaps(id(0), id(1), true, 4, 0x20));
    Ok(())
}

#[test]
fn local_broad_sphere_is_preserved_and_culls_narrow_overlap() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.nodes[0].source.sphere_words = [40.0, 0.0, 0.0, 1.0].map(f32::to_bits);
    let mut victim = actor(1, 0x20, [0.0; 3]);
    victim.nodes[0].source.sphere_words = [0.0, 0.0, 0.0, 1.0].map(f32::to_bits);
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    Ok(())
}

#[test]
fn absent_attributes_keep_channels_while_present_attributes_disable_them() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.attribute = Some(1);
    let mut victim = actor(1, 0x20, [0.0; 3]);
    victim.attribute = None;
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), victim.clone()])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    source.attribute = None;
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(geometry.overlaps(id(0), id(1), false, 4, 0x20));
    Ok(())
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
    // Clamp-to-box would be [1,1,0]. Native ray-to-centre meets +Y first.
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
fn attack_centre_requires_exact_channel_and_uses_first_pivoted_volume() -> io::Result<()> {
    let mut source = actor(0, 0x0c, [0.0; 3]);
    source.nodes[0].source.child_index = Some(1);
    source.nodes.push(node(4, 0, [9.0, 0.0, 0.0]));
    source.nodes[1].volume_matrix = Some(matrix([10.0, 0.0, 0.0]));
    source.volumes[0] = sphere([2.0, 0.0, 0.0], 1.0, 0x21);
    let geometry = BattleHitGeometry::from_actors([source])?;
    assert_eq!(geometry.attack_centre(id(0), 4), Some([12.0, 0.0, 0.0]));
    assert_eq!(geometry.attack_centre(id(0), 8), None);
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
fn boxes_and_spheres_use_authored_oriented_volume_shapes() -> io::Result<()> {
    let mut source = actor(0, 4, [0.0; 3]);
    source.volumes = vec![box_volume([0.0; 3], [1.0, 3.0, 1.0])];
    let mut victim = actor(1, 0x20, [2.25, 0.0, 0.0]);
    victim.volumes = vec![sphere([0.0; 3], 1.0, 0x21)];
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), victim.clone()])?;
    assert!(!geometry.overlaps(id(0), id(1), false, 4, 0x20));
    let rotation = crate::dynamics::root_matrix([0.0, 0.0, std::f32::consts::FRAC_PI_2], [0.0; 3]);
    source.nodes[0].matrix = Some(rotation);
    source.nodes[0].volume_matrix = Some(rotation);
    let mut geometry = BattleHitGeometry::from_actors([source.clone(), victim.clone()])?;
    assert!(geometry.overlaps(id(0), id(1), false, 4, 0x20));
    victim.volumes = vec![box_volume([0.0; 3], [0.5; 3])];
    let mut geometry = BattleHitGeometry::from_actors([source, victim])?;
    assert!(geometry.overlaps(id(0), id(1), false, 4, 0x20));
    Ok(())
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
fn world_snapshots_live_fields_and_both_actual_model_matrices() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = add_world_actor(&mut world, 1, [0.0; 3])?;
    let mut assets = PreparedAssets::default();
    let snapshot = world.battle_prepare_hit_geometry(&mut assets)?;
    let posed = snapshot.actor(actor).unwrap().nodes[0];
    assert_eq!(posed.matrix.unwrap()[0][3], 1.0);
    assert_eq!(posed.volume_matrix.unwrap()[0][3], 6.0);
    close(
        world
            .battle_shortest_point(&mut assets, actor, [10.0, 0.0, 0.0], 0x20)?
            .0,
        [7.0, 0.0, 0.0],
    );
    let mut layout = world
        .actors
        .get(actor)
        .unwrap()
        .animation
        .collision_fields
        .layout()
        .clone();
    layout.volume_words[0][7] = 3.0f32.to_bits();
    world
        .actors
        .get_mut(actor)
        .unwrap()
        .animation
        .collision_fields = CollisionRuntimeState::from_layout(layout)?;
    let live = world.battle_prepare_hit_geometry(&mut assets)?;
    close(
        snapshot.shortest(actor, [10.0, 0.0, 0.0], 0x20).point,
        [7.0, 0.0, 0.0],
    );
    close(
        live.shortest(actor, [10.0, 0.0, 0.0], 0x20).point,
        [9.0, 0.0, 0.0],
    );
    assert_eq!(assets.reads, 1);
    Ok(())
}

#[test]
fn arrange_uses_temporary_full_pose_and_native_actor_qualifiers() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let source = add_world_actor(&mut world, 1, [0.0; 3])?;
    let victim = add_world_actor(&mut world, 2, [10.0, 0.0, 0.0])?;
    let mut assets = PreparedAssets::default();
    let before = world.actors.get(source).unwrap().placement;
    assert!(!world.battle_can_arrange(&mut assets, source, [10.0, 0.0, 0.0], 0.0)?);
    assert!(world.battle_can_arrange(&mut assets, source, [30.0, 0.0, 0.0], 0.0)?);
    assert_eq!(world.actors.get(source).unwrap().placement, before);
    world.actors.get_mut(victim).unwrap().floor.attribute = 0;
    assert!(world.battle_can_arrange(&mut assets, source, [10.0, 0.0, 0.0], 0.0)?);
    world.actors.get_mut(victim).unwrap().floor.attribute = 1;
    world.actors.get_mut(source).unwrap().floor.attribute = 0;
    assert!(world.battle_can_arrange(&mut assets, source, [10.0, 0.0, 0.0], 0.0)?);
    assert!(!world.battle_can_arrange_with_attribute(
        &mut assets,
        source,
        [10.0, 0.0, 0.0],
        0.0,
        Some(1)
    )?);
    world.actors.get_mut(victim).unwrap().attachment = Some(Attachment::CharacterBone {
        parent: source,
        bone: [0; 16],
        transform: AttachedTransform::default(),
    });
    assert!(world.battle_can_arrange_with_attribute(
        &mut assets,
        source,
        [10.0, 0.0, 0.0],
        0.0,
        Some(1)
    )?);
    assert_eq!(world.actors.get(source).unwrap().placement, before);
    assert_eq!(world.actors.get(source).unwrap().floor.attribute, 0);
    assert_eq!(assets.reads, 2);
    Ok(())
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

#[test]
fn attachment_fold_and_equipment_inherit_base_but_keep_world_rebases_pivot() -> io::Result<()> {
    use crate::equipment_element::EquipmentRunOwner;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
    let child = add_world_actor(&mut world, 3001, [3.0, 0.0, 0.0])?;
    let mut assets = PreparedAssets::default();
    let mut context = super::super::equipment_run::EquipmentRunContext {
        world: &mut world,
        assets: &mut assets,
        interpreter: None,
        released: Vec::new(),
    };
    assert!(context.attach_parent(&child, &parent, b"Bone\0\0\0\0\0")?);
    assert_eq!(
        context
            .world
            .actors
            .get(child)
            .unwrap()
            .placement
            .position
            .x,
        14.0
    );
    context
        .world
        .actors
        .get_mut(parent)
        .unwrap()
        .placement
        .position
        .x = 30.0;
    context
        .world
        .fold_attached_placement(context.assets, child)?;
    assert_eq!(
        context
            .world
            .actors
            .get(child)
            .unwrap()
            .placement
            .position
            .x,
        34.0
    );
    let mut bone = [0; 16];
    bone[..4].copy_from_slice(b"Bone");
    let entry = context.world.actors.get_mut(child).unwrap();
    entry.placement.position.x = 80.0;
    entry.attachment = Some(Attachment::CharacterBone {
        parent,
        bone,
        transform: AttachedTransform {
            keep_world: true,
            ..Default::default()
        },
    });
    context
        .world
        .fold_attached_placement(context.assets, child)?;
    let entry = context.world.actors.get(child).unwrap();
    let Some(Attachment::CharacterBone { transform, .. }) = entry.attachment else {
        panic!("attachment must remain linked");
    };
    // USA28A9A4 rebases 80 through parent+90 (30+1+5), then
    // MakeMatrix1CEB4C inherits parent+D0 (30+1), excluding its pivot.
    assert_eq!(transform.local.position.x, 44.0);
    assert_eq!(entry.placement.position.x, 75.0);
    assert!(transform.resolved && !transform.keep_world);
    Ok(())
}

#[test]
fn hidden_or_halted_parent_queries_collision_and_equipment_ignore_retained_display_root()
-> io::Result<()> {
    use crate::equipment_element::EquipmentRunOwner;
    use crate::placement::Placement;
    let old_display = Placement {
        position: Vector3::new(-80.0, 0.0, 0.0),
        ..Default::default()
    };
    for (hidden, halt_mask, retained) in [
        (true, 0, None),
        (true, 0, Some(old_display)),
        (false, 1, None),
        (false, 1, Some(old_display)),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let parent = add_world_actor(&mut world, 1, [10.0, 0.0, 0.0])?;
        let child = add_world_actor(&mut world, 3001, [3.0, 0.0, 0.0])?;
        let entry = world.actors.get_mut(parent).unwrap();
        entry.render.no_render = hidden;
        entry.halt_mask = halt_mask;
        entry.display_world = retained;
        assert!(world.actors.get(child).unwrap().display_manager_runs());
        let mut assets = PreparedAssets::default();
        {
            let mut context = super::super::equipment_run::EquipmentRunContext {
                world: &mut world,
                assets: &mut assets,
                interpreter: None,
                released: Vec::new(),
            };
            assert!(context.attach_parent(&child, &parent, b"Bone\0\0\0\0\0")?);
        }
        assert_eq!(world.actors.get(child).unwrap().placement.position.x, 14.0);
        // SetCharaPosition28AE34 reaches SetPosition1AD870: dirty+50 and
        // local+20 are written regardless of no-render. A later matrix query
        // must follow that new root, not an absent or old display receipt.
        world
            .actors
            .get_mut(parent)
            .unwrap()
            .set_local_position(Vector3::new(30.0, 0.0, 0.0));
        let geometry = world.battle_prepare_hit_geometry(&mut assets)?;
        let child_geometry = geometry.actor(child).unwrap();
        assert_eq!(child_geometry.position, [34.0, 0.0, 0.0]);
        assert_eq!(child_geometry.nodes[0].matrix.unwrap()[0][3], 35.0);
        assert_eq!(child_geometry.nodes[0].volume_matrix.unwrap()[0][3], 40.0);
        let capture = world
            .position_character_matrix(
                &mut assets,
                child,
                crate::commands::actor_semantics::NodeName::None,
                &mut Vec::new(),
            )?
            .unwrap();
        assert_eq!(capture[0][3], 34.0);
        let mut bone = [0; 16];
        bone[..4].copy_from_slice(b"Bone");
        let super::super::AttachNode::Resolved(named) =
            world.attach_node_matrix(&mut assets, child, &bone)?
        else {
            panic!("visible child of hidden parent must remain searchable");
        };
        assert_eq!(named[0][3], 40.0);
        world.fold_attached_placement(&mut assets, child)?;
        assert_eq!(world.actors.get(child).unwrap().placement.position.x, 34.0);
        assert_eq!(
            world
                .actors
                .get(child)
                .unwrap()
                .display_world
                .unwrap()
                .position
                .x,
            34.0
        );
        assert_eq!(world.actors.get(parent).unwrap().display_world, retained);
    }
    Ok(())
}

struct VoltyCentreAssets;
impl EventAssets for VoltyCentreAssets {
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Bone");
        Ok(Some(Arc::new((
            vec![name],
            vec![NodeChannels {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                pivot: IDENTITY,
                runtime_root: true,
            }],
            vec![None],
            vec![0],
        ))))
    }
}

#[test]
fn command_d4_uses_same_run_placements_for_both_centres_and_surface_points() -> io::Result<()> {
    use crate::{
        checkpoint::WorldState,
        commands::{DecodedCommand, request::RequestOrigin},
        flags::EventFlags,
        interpreter::Interpreter,
        rng::EngineRandom,
        world::application::ProcessTask,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.application.records[0] = ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..Default::default()
    };
    let source = add_world_actor(&mut world, 3, [0.0, 0.0, -300.0])?;
    let target = add_world_actor(&mut world, 1, [0.0, 0.0, 1000.0])?;
    for (id, radius, position) in [(source, 50.0_f32, 0.0), (target, 100.0, 2700.0)] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.display_world = Some(actor.placement);
        actor.animation.collision_fields.volume_mut(0).unwrap()[7] = radius.to_bits();
        // Retail Ridley15 places both copies immediately before D4, without
        // yielding to the display manager between these operations.
        actor.set_local_position(Vector3::new(0.0, 0.0, position));
    }
    let retained_source = world.actors.get(source).unwrap().display_world;
    let retained_target = world.actors.get(target).unwrap().display_world;
    let saved = WorldState::capture(&world);
    for _ in 0..2 {
        saved.restore(&mut world)?;
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
        interpreter.slot_mut(0).unwrap().defaults.character = 3;
        let command = DecodedCommand {
            offset: 0,
            header: 0x800303d4,
            opcode: 0xd4,
            argument: 3,
            operand_count: 3,
            keep_going: true,
            operands: vec![3, 1, 2700.0_f32.to_bits()],
        };
        world.battle_script_command_with_interpreter(
            &mut VoltyCentreAssets,
            &command,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 2,
                script: 15,
            },
            &mut interpreter,
        )?;
        // Centre distance2700 minus surface distance2550 plus base2700.
        assert_eq!(
            interpreter.slots()[0].float_slot.map(f32::from_bits),
            [0.0, 0.0, 2850.0, 1.0]
        );
        assert_eq!(
            world.actors.get(source).unwrap().display_world,
            retained_source
        );
        assert_eq!(
            world.actors.get(target).unwrap().display_world,
            retained_target
        );
    }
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
