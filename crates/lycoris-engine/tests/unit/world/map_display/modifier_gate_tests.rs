use super::*;
use crate::{
    actors::{ActorId, ClipOutList, ClipOutMesh, CloneOutcome, CreateOutcome},
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    },
    background::{BackgroundSlot, BackgroundSlots, VisibilityObject, VisibilityTree},
    rng::EngineRandom,
    wave_modifier::{WaveKind, WaveLayout, WaveOwner, WaveRuntime},
    world::{MapResource, NoAssets, PlaybackPolicy, World},
};

const MAP: u32 = 31;

/// A dropping height wave on `node` of tree `tree`: every Run draws two
/// Randoms and raises one cell.
fn owner(tree: u32, node: usize, name: &[u8], instanced: bool) -> WaveOwner {
    let mut padded = [0; 16];
    padded[..name.len()].copy_from_slice(name);
    WaveOwner {
        mesh: ColourObjectId {
            tree_offset: 0,
            node,
        },
        modifier_node: 9,
        kind: WaveKind::Height,
        width: 2,
        height: 2,
        scale: 1.0,
        speed: 0.0,
        drop: 1.0,
        random_drop: true,
        unmasked: true,
        mask: Arc::from(vec![1.0f32.to_bits(); 16]),
        seed: None,
        tree,
        name: padded,
        category: 0,
        node_type: 1,
        instanced,
        facing: Default::default(),
        sphere: ([0.0; 3], 10.0),
        static_world: Some([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 500.0],
            [0.0, 0.0, 0.0, 1.0],
        ]),
        root: None,
    }
}

/// A character whose model binds only its root object, carrying one wave on
/// that object.
fn character(world: &mut World, number: u32, instanced: bool) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other("the store refused a create"));
    };
    let root = ColourModelNode {
        source_node_type: 0,
        source_group_shadow_volume: false,
        render_flags: 0,
        name_hash: 0,
        name: [0; crate::animation_driver::TRACK_NAME_BYTES],
        object: ColourObjectId {
            tree_offset: 0,
            node: 0,
        },
        destination: ColourDestination::Unqualified {
            category: 3,
            node_type: 0,
        },
    };
    let model = ModelColourState::new(Arc::new(ColourModelLayout { nodes: vec![root] }))?;
    let layout = Arc::new(WaveLayout {
        owners: vec![owner(0, 0, b"Body", instanced)],
        ..WaveLayout::default()
    });
    let mut random = EngineRandom::from_seed(1);
    let waves = WaveRuntime::new(lycoris_core::DiskIndex(0), None, layout, &mut random);
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("the new character vanished"))?;
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.animation.colours = Some(model);
    actor.waves = Some(Box::new(waves));
    Ok(id)
}

fn waves(world: &World, id: ActorId) -> Option<WaveRuntime> {
    world
        .actors
        .get(id)
        .and_then(|actor| actor.waves.as_deref().cloned())
}

/// A mesh the last culling walk culled skips its modifier Run: its grid stays
/// and no Random is drawn. Back in view, it runs again.
#[test]
fn a_culled_character_mesh_freezes_its_wave_and_draws_nothing() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = character(&mut world, 7, false)?;
    world.actors.get_mut(id).unwrap().clip_out_list = Some(ClipOutList {
        meshes: vec![ClipOutMesh {
            node: 0,
            centre: [0.0; 3],
            radius: 1.0,
            culled: true,
            ..Default::default()
        }],
        armed: false,
    });
    let frozen = waves(&world, id);
    let mut random = EngineRandom::from_seed(5);
    let untouched = random.clone();
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    assert_eq!(waves(&world, id), frozen);
    assert_eq!(random.state(), untouched.state());

    if let Some(list) = world.actors.get_mut(id).unwrap().clip_out_list.as_mut() {
        list.meshes[0].culled = false;
    }
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    assert_ne!(waves(&world, id), frozen);
    assert_ne!(random.state(), untouched.state());
    Ok(())
}

/// A no-render character's wave stands still while hidden and resumes from
/// that grid: one hidden and one shown Run equal one shown Run.
#[test]
fn a_no_render_character_wave_resumes_from_its_frozen_grid() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = character(&mut world, 7, false)?;
    let mut control = waves(&world, id).unwrap();
    let mut random = EngineRandom::from_seed(5);
    let mut expected = random.clone();
    world.actors.get_mut(id).unwrap().render.no_render = true;
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    world.actors.get_mut(id).unwrap().render.no_render = false;
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    control.run(1.0, &mut expected, &[]);
    assert_eq!(waves(&world, id), Some(control));
    assert_eq!(random.state(), expected.state());
    Ok(())
}

/// Tree creation's mode 2 runs an instanced mesh while hidden. A clone's
/// detach leaves the handler's status 0 on every mesh, and from then on the
/// hidden mesh freezes.
#[test]
fn an_instanced_character_wave_runs_hidden_until_a_clone_cycle() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = character(&mut world, 7, true)?;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    let mut random = EngineRandom::from_seed(5);
    let before = waves(&world, id);
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    assert_ne!(waves(&world, id), before, "mode 2 runs the hidden mesh");

    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 0x4000_00F0, 0)? else {
        return Err(io::Error::other("the clone was refused"));
    };
    assert_eq!(world.actors.get(id).unwrap().modifier_status, Some(2));
    assert!(world.actors.remove(clone));
    assert_eq!(world.actors.get(id).unwrap().modifier_status, Some(0));

    let frozen = waves(&world, id);
    let untouched = random.clone();
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    assert_eq!(waves(&world, id), frozen);
    assert_eq!(random.state(), untouched.state());
    Ok(())
}

/// While a clone lives the source's meshes run hidden; the clone hooks onto
/// the source's managers, runs none of its own and draws the source's grids.
#[test]
fn a_source_with_a_live_clone_runs_hidden_and_the_clone_runs_nothing() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = character(&mut world, 7, false)?;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 0x4000_00F0, 0)? else {
        return Err(io::Error::other("the clone was refused"));
    };
    let mut control = waves(&world, id).unwrap();
    let mut random = EngineRandom::from_seed(5);
    let mut expected = random.clone();
    control.run(1.0, &mut expected, &[]);
    world.run_wave_modifiers(&mut NoAssets, 60.0, &mut random)?;
    // Only the source's grid advanced.
    assert_eq!(waves(&world, id), Some(control));
    assert_eq!(random.state(), expected.state());
    assert_ne!(waves(&world, clone), waves(&world, id));
    assert_eq!(world.actors.wave_rows(clone), world.actors.wave_rows(id));
    Ok(())
}

struct MapAssets {
    pack: Arc<Pack>,
    tree: Option<Arc<VisibilityTree>>,
}

impl super::super::EventAssets for MapAssets {
    fn map_display_pack(&mut self, map: u32) -> io::Result<Option<Arc<Pack>>> {
        Ok((map == self.pack.map).then(|| Arc::clone(&self.pack)))
    }

    fn background_visibility_tree(&mut self, map: u32) -> io::Result<Option<Arc<VisibilityTree>>> {
        Ok(self.tree.clone().filter(|_| map == self.pack.map))
    }
}

fn pack(owners: Vec<WaveOwner>) -> Arc<Pack> {
    Arc::new(Pack {
        map: MAP,
        nodes: Vec::new(),
        volumes: Vec::new(),
        descendants: Vec::new(),
        auto_rate: Default::default(),
        palette: Default::default(),
        palette_tree_offset: 0,
        waves: WaveLayout {
            owners,
            ..WaveLayout::default()
        },
        projectors: Vec::new(),
        project_boxes: Vec::new(),
        multipass_sizes_log2: Vec::new(),
    })
}

fn empty() -> BackgroundSlot<MapResource> {
    BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    }
}

/// `MAP` displayed from slot 0 with `pack` attached to its object display.
fn map_world(pack: &Arc<Pack>) -> World {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let slot = BackgroundSlot {
        map: MAP as u16,
        status: 0x40,
        flags: 0,
        resource: Some(MapResource {
            map: MAP,
            serial: 4,
            disk: None,
        }),
    };
    world.map.slots = BackgroundSlots::from_slots([slot, empty(), empty(), empty()]);
    world.map.displayed = Some(MAP);
    world.map.object_display.attach(Arc::clone(pack));
    world
}

/// The map gate reads bit 0x40 from slot 0's first tree, bit 0x01 from the
/// slot's no-render and zone writes and bit 0x10 from the last culling walk.
/// An instanced mesh runs through all of them, and a mesh of another tree is
/// not the first tree's object.
#[test]
fn map_wave_skip_follows_zone_no_render_the_tree_and_the_cull_bit() -> io::Result<()> {
    let mut leaf = VisibilityObject::new(b"Zone3", 0, 1);
    leaf.gated = true;
    leaf.renderer = true;
    leaf.stored = 0.0;
    let objects = vec![VisibilityObject::new(b"Root", 3, 0), leaf];
    let tree = VisibilityTree::from_objects(objects, Vec::new())?;
    let pack = pack(vec![
        owner(0, 1, b"Zone3", false),
        owner(0, 1, b"Zone3", true),
        owner(1, 1, b"Pool", false),
    ]);
    let mut assets = MapAssets {
        pack: Arc::clone(&pack),
        tree: Some(Arc::new(tree)),
    };
    let mut world = map_world(&pack);
    // Gated and stored at 0: hidden.
    assert_eq!(
        world.map_wave_skip(&mut assets, &pack),
        [true, false, false]
    );
    // A write of 1 shows it.
    world
        .map
        .object_visibility
        .record(MAP, 1, false, 1.0, false)?;
    assert_eq!(
        world.map_wave_skip(&mut assets, &pack),
        [false, false, false]
    );
    // The slot's no-render write hides every mesh.
    world.map.visibility.set_display(0, false);
    assert_eq!(world.map_wave_skip(&mut assets, &pack), [true, false, true]);
    // A later zone change shows the zone's objects again.
    world.map.visibility.change_zone(0, 3);
    assert_eq!(
        world.map_wave_skip(&mut assets, &pack),
        [false, false, true]
    );
    // The culled bit.
    world.map.visibility.set_display(0, true);
    world.map.object_display.wave_culled = vec![true; 3];
    assert_eq!(world.map_wave_skip(&mut assets, &pack), [true, false, true]);
    Ok(())
}

/// A member of an unselected LOD level carries bit 0x08 and skips its
/// modifier Run; once its level is selected it runs.
#[test]
fn a_lod_hidden_wave_mesh_freezes() -> io::Result<()> {
    use crate::lod::{LodGroup, LodMembers};
    let groups = vec![LodGroup {
        node_index: 0,
        point: [0.0, 0.0, 1000.0],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![1], vec![2]],
        never_shown: Vec::new(),
    }];
    let objects = (0..3)
        .map(|_| VisibilityObject::new(b"LOD", 0, 8))
        .collect();
    let tree =
        VisibilityTree::from_objects(objects, Vec::new())?.with_lod_groups(groups.clone())?;
    let pack = pack(vec![owner(0, 1, b"Near", false)]);
    let mut assets = MapAssets {
        pack: Arc::clone(&pack),
        tree: Some(Arc::new(tree)),
    };
    let mut world = map_world(&pack);
    // Before the groups run, every level member carries the bit.
    assert_eq!(world.map_wave_skip(&mut assets, &pack), [true]);
    let mut members = LodMembers::new(4, &groups)?;
    members.run(&groups, Some(&crate::dynamics::IDENTITY), None)?;
    world.map.lod_members.insert(MAP, members);
    assert_eq!(world.map_wave_skip(&mut assets, &pack), [false]);
    Ok(())
}

fn camera() -> crate::camera_runtime::CameraFrame {
    crate::camera_runtime::CameraFrame {
        world: crate::dynamics::IDENTITY,
        eye: [0.0; 3],
        target: [0.0, 0.0, 1.0],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [1760.0, 1840.0, 10.0, 1.0],
        viewport_2a0: [2336.0, 2256.0, 5000.0, 1.0],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 500.0,
        scale_y: 500.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    }
}

/// Without a main camera the walk never starts. With one, a mesh in view
/// clears its culled bit, and a no-render mesh keeps its bit.
#[test]
fn cull_map_wave_owners_keeps_the_bit_without_a_camera_or_when_hidden() -> io::Result<()> {
    let pack = pack(vec![
        owner(0, 1, b"Zone3", false),
        owner(1, 1, b"Pool", false),
    ]);
    let mut assets = MapAssets {
        pack: Arc::clone(&pack),
        tree: None,
    };
    let mut world = map_world(&pack);
    world.map.visibility.set_display(0, false);
    world.map.visibility.change_zone(0, 3);
    world.map.object_display.wave_culled = vec![true, true];
    let planes = world.clip_out_planes();
    world.cull_map_wave_owners(&mut assets, planes.as_ref());
    assert_eq!(world.map.object_display.wave_culled, [true, true]);

    world.camera_system.frame = Some(camera());
    let planes = world.clip_out_planes();
    assert!(planes.is_some());
    world.cull_map_wave_owners(&mut assets, planes.as_ref());
    assert_eq!(world.map.object_display.wave_culled, [false, true]);
    Ok(())
}
