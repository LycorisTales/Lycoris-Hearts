use super::*;
use crate::{
    background::{BackgroundSlot, BackgroundSlots, VisibilityObject},
    world::{MapResource, PlaybackPolicy, background_global::BackgroundGlobalOwner},
};
use std::{io, sync::Arc};

const MAP: u32 = 20;
const STAGED: u32 = 940;

/// One group at node 1: level 0 shows nodes 2 and 3, level 1 node 4, and
/// node 5 sits past the 64 slots.
fn group(z: f32) -> LodGroup {
    LodGroup {
        node_index: 1,
        point: [0.0, 0.0, z],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![2, 3], vec![4]],
        never_shown: vec![5],
    }
}

fn tree(groups: Vec<LodGroup>) -> io::Result<Arc<VisibilityTree>> {
    let objects = (0..6)
        .map(|_| VisibilityObject::new(b"LOD", 0, 8))
        .collect();
    let tree = VisibilityTree::from_objects(objects, Vec::new())?.with_lod_groups(groups)?;
    Ok(Arc::new(tree))
}

/// A provider serving one tree per map and recording the point requests.
#[derive(Default)]
struct Assets {
    trees: Vec<(u32, Arc<VisibilityTree>)>,
    moved: Option<[f32; 3]>,
    fail: bool,
    asked: Vec<(u32, Vec<u32>)>,
}

impl EventAssets for Assets {
    fn background_visibility_tree(&mut self, map: u32) -> io::Result<Option<Arc<VisibilityTree>>> {
        Ok(self
            .trees
            .iter()
            .find(|(held, _)| *held == map)
            .map(|(_, tree)| Arc::clone(tree)))
    }

    fn background_node_positions(
        &mut self,
        map: u32,
        nodes: &[u32],
        _frame: Option<f32>,
        _day: f32,
        _objects: &[crate::world::map_object_animation::Frame],
        _state: &mut crate::world::BackgroundPoseState,
    ) -> io::Result<Option<Vec<[f32; 3]>>> {
        self.asked.push((map, nodes.to_vec()));
        if self.fail {
            return Err(io::Error::other("sampling refused"));
        }
        Ok(self.moved.map(|point| vec![point; nodes.len()]))
    }
}

fn slot(map: u32, serial: u64) -> BackgroundSlot<MapResource> {
    BackgroundSlot {
        map: map as u16,
        status: 0x40,
        flags: 0,
        resource: Some(MapResource {
            map,
            serial,
            disk: None,
        }),
    }
}

fn empty() -> BackgroundSlot<MapResource> {
    BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    }
}

fn camera() -> crate::camera_runtime::CameraFrame {
    crate::camera_runtime::CameraFrame {
        world: crate::dynamics::IDENTITY,
        eye: [0.0; 3],
        target: [0.0; 3],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    }
}

/// `MAP` displayed from slot 0 with its background owner, `STAGED` attached
/// in slot 1, and the identity camera.
fn world() -> World {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots =
        BackgroundSlots::from_slots([slot(MAP, 4), slot(STAGED, 7), empty(), empty()]);
    world.map.displayed = Some(MAP);
    let resource = MapResource {
        map: MAP,
        serial: 4,
        disk: None,
    };
    world.map.background_globals.insert(
        resource.serial,
        BackgroundGlobalOwner {
            resource,
            rbad: None,
            phase_offset: 0.0,
        },
    );
    world.camera_system.frame = Some(camera());
    world
}

fn state(world: &World, map: u32) -> io::Result<&LodMembers> {
    world
        .lod_state(map)
        .ok_or_else(|| io::Error::other(format!("map {map} has no LOD state")))
}

#[test]
fn a_held_tree_runs_its_groups_with_this_runs_view() -> io::Result<()> {
    let mut assets = Assets {
        trees: vec![(MAP, tree(vec![group(1000.0)])?)],
        ..Default::default()
    };
    let mut world = world();
    // Without a camera the tree keeps its creation bits.
    world.camera_system.frame = None;
    world.run_lod_groups(&mut assets);
    assert_eq!(state(&world, MAP)?.selected(), [None]);
    assert_eq!(state(&world, MAP)?.hidden_nodes(), [2, 3, 4, 5]);
    assert!(assets.asked.is_empty());
    // Depth 1000: the near level.
    world.camera_system.frame = Some(camera());
    world.run_lod_groups(&mut assets);
    assert_eq!(state(&world, MAP)?.serial(), 4);
    assert_eq!(state(&world, MAP)?.selected(), [Some(0)]);
    assert_eq!(state(&world, MAP)?.hidden_nodes(), [4, 5]);
    // The camera 1000 units back: depth 2000, the far level.
    if let Some(frame) = world.camera_system.frame.as_mut() {
        frame.world[2][3] = -1000.0;
    }
    world.run_lod_groups(&mut assets);
    assert_eq!(state(&world, MAP)?.selected(), [Some(1)]);
    assert_eq!(state(&world, MAP)?.hidden_nodes(), [2, 3, 5]);
    let published = world.lod_presentation();
    assert_eq!(published.get(&MAP), Some(state(&world, MAP)?));
    Ok(())
}

#[test]
fn a_staged_tree_keeps_its_bits_when_swapped_in() -> io::Result<()> {
    let mut assets = Assets {
        trees: vec![(STAGED, tree(vec![group(2000.0)])?)],
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    let staged = state(&world, STAGED)?.clone();
    assert_eq!(staged.serial(), 7);
    assert_eq!(staged.selected(), [Some(1)]);
    // The swap moves the resource, serial and all, to slot 0.
    world.map.slots =
        BackgroundSlots::from_slots([slot(STAGED, 7), slot(MAP, 4), empty(), empty()]);
    world.map.displayed = Some(STAGED);
    assert_eq!(state(&world, STAGED)?, &staged);
    world.run_lod_groups(&mut assets);
    assert_eq!(state(&world, STAGED)?, &staged);
    Ok(())
}

#[test]
fn a_recreated_tree_reads_hidden_before_the_next_run() -> io::Result<()> {
    let lod = tree(vec![group(1000.0)])?;
    let mut assets = Assets {
        trees: vec![(MAP, Arc::clone(&lod))],
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    assert!(!world.lod_member_hidden(MAP, &lod, 2));
    assert!(world.lod_member_hidden(MAP, &lod, 4));
    // The same map loaded again: a new resource and a new tree.
    world.map.slots = BackgroundSlots::from_slots([slot(MAP, 5), empty(), empty(), empty()]);
    assert!(world.lod_state(MAP).is_none());
    assert!(world.lod_member_hidden(MAP, &lod, 2));
    assert!(world.lod_member_hidden(MAP, &lod, 5));
    assert!(!world.lod_member_hidden(MAP, &lod, 1));
    assert!(world.lod_presentation().is_empty());
    world.run_lod_groups(&mut assets);
    assert_eq!(state(&world, MAP)?.serial(), 5);
    assert!(!world.lod_member_hidden(MAP, &lod, 2));
    Ok(())
}

#[test]
fn a_deleted_tree_drops_its_state() -> io::Result<()> {
    let mut assets = Assets {
        trees: vec![(MAP, tree(vec![group(1000.0)])?)],
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    assert_eq!(world.map.lod_members.len(), 1);
    world.map.slots = BackgroundSlots::from_slots([empty(), empty(), empty(), empty()]);
    world.run_lod_groups(&mut assets);
    assert!(world.map.lod_members.is_empty());
    Ok(())
}

#[test]
fn maps_without_groups_keep_no_state() -> io::Result<()> {
    let plain = tree(Vec::new())?;
    let mut assets = Assets {
        trees: vec![(MAP, Arc::clone(&plain)), (STAGED, Arc::clone(&plain))],
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    assert!(world.map.lod_members.is_empty());
    assert!(assets.asked.is_empty());
    assert!(!world.lod_member_hidden(MAP, &plain, 2));
    Ok(())
}

#[test]
fn the_displayed_map_asks_for_animated_points_and_staged_maps_do_not() -> io::Result<()> {
    let mut assets = Assets {
        trees: vec![
            (MAP, tree(vec![group(1000.0)])?),
            (STAGED, tree(vec![group(1000.0)])?),
        ],
        moved: Some([0.0, 0.0, 2000.0]),
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    assert_eq!(assets.asked, [(MAP, vec![1])]);
    // The displayed group measures its sampled point; the staged one its
    // created point.
    assert_eq!(state(&world, MAP)?.selected(), [Some(1)]);
    assert_eq!(state(&world, STAGED)?.selected(), [Some(0)]);
    Ok(())
}

#[test]
fn a_point_hook_error_keeps_the_created_point() -> io::Result<()> {
    let mut assets = Assets {
        trees: vec![(MAP, tree(vec![group(1000.0)])?)],
        moved: Some([0.0, 0.0, 2000.0]),
        fail: true,
        ..Default::default()
    };
    let mut world = world();
    world.run_lod_groups(&mut assets);
    assert_eq!(assets.asked.len(), 1);
    assert_eq!(state(&world, MAP)?.selected(), [Some(0)]);
    Ok(())
}
