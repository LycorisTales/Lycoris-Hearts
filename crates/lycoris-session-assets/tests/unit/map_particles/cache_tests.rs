use super::*;

#[test]
fn setting_map_00289e34_and_setonevalue_00233ff4_select_particle_clocks() {
    assert_eq!(
        track_frame(None, b"WLD_particle", true, Some(45.0), Some(12.0), &[]),
        Some(12.0)
    );
    assert_eq!(
        track_frame(None, b"P_fire", false, Some(45.0), Some(12.0), &[]),
        Some(45.0)
    );
    assert_eq!(
        track_frame(None, b"P_fire", true, Some(45.0), Some(12.0), &[]),
        None
    );
    assert_eq!(
        track_frame(None, b"P_fire", false, None, Some(12.0), &[]),
        None
    );
    // A staged tree has no SAF clock: the background update sets only slot 0.
    assert_eq!(
        track_frame(None, b"WLD_particle", true, None, None, &[]),
        None
    );
    for name in [
        "EVA_x",
        "RailCam1",
        "AnimCam1",
        "BttlCam1",
        "FocusDepth",
        "LFlareStr",
        "LGlareStr",
        "AmbientColor",
        "FogColor",
        "FogNear",
        "FogFar",
    ] {
        assert_eq!(
            track_frame(None, name.as_bytes(), false, Some(45.0), Some(12.0), &[]),
            None
        );
    }
}

#[test]
fn play_table_row_drives_only_its_bound_node() {
    // Map 68: EVA_Plight01 is authored twice; playing the animation resolved
    // the copy at node 127, and node 116's emitter stays at rate 0.
    let mut name = [0u8; 16];
    name[..12].copy_from_slice(b"EVA_Plight01");
    let objects = [lycoris_engine::world::map_object_animation::Frame {
        node: 127,
        name,
        frame: 102.0,
        written_this_run: true,
    }];
    assert_eq!(
        track_frame(
            Some(127),
            b"EVA_Plight01",
            false,
            Some(45.0),
            Some(12.0),
            &objects
        ),
        Some(102.0)
    );
    assert_eq!(
        track_frame(
            Some(116),
            b"EVA_Plight01",
            false,
            Some(45.0),
            Some(12.0),
            &objects
        ),
        None
    );
}

fn fixture_node(kind: u8, segment: u32) -> [u8; 144] {
    let mut node = [0u8; 144];
    node[..2].copy_from_slice(&144u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[8..12].copy_from_slice(&segment.to_le_bytes());
    node[15] = kind;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        node[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    node
}

fn renderer_package(renderer: u8) -> Vec<u8> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::RENDERER] = renderer;
    particle_package(&payload, &[])
}

fn particle_package(payload: &[u8], surfaces: &[(u8, &[f32])]) -> Vec<u8> {
    let mut package = Vec::new();
    let mut previous = 0;
    let mut nodes = Vec::new();
    for &(kind, values) in surfaces {
        nodes.push(fixture_node(kind, package.len() as u32));
        let size = values.len() as u32 * 4;
        package.extend_from_slice(b"TEST");
        for value in [size, previous, size + 16] {
            package.extend_from_slice(&value.to_le_bytes());
        }
        for value in values {
            package.extend_from_slice(&value.to_le_bytes());
        }
        previous = size + 16;
    }
    let count = nodes.len() as u32 + 1;
    let scene_size = 16 + 16 + 144 * count + 4;
    nodes.push(fixture_node(10, package.len() as u32 + scene_size));
    package.extend_from_slice(b"FSS\0");
    for value in [scene_size - 16, previous, scene_size, 2, 0, count, 3] {
        package.extend_from_slice(&value.to_le_bytes());
    }
    for node in nodes {
        package.extend_from_slice(&node);
    }
    package.extend_from_slice(&1u32.to_le_bytes());
    package.extend_from_slice(&fisp::EMITTER_MAGIC);
    for value in [payload.len() as u32, scene_size, 0] {
        package.extend_from_slice(&value.to_le_bytes());
    }
    package.extend_from_slice(payload);
    package
}

#[test]
fn motion_and_deflector_links_survive_tree_creation() -> io::Result<()> {
    use lycoris_engine::particles::{ParticleWorld, deflector::Shape, parameters::offsets};
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[offsets::VERSION] = parameters::VERSION;
    payload[offsets::POOL_SIZE..][..4].copy_from_slice(&8u32.to_le_bytes());
    payload[offsets::SPREAD_BIRTHS] = 1;
    payload[offsets::VELOCITY_INHERIT_ENABLE] = 1;
    payload[offsets::VELOCITY_INHERIT..][..4].copy_from_slice(&0.25f32.to_le_bytes());
    payload[0x6a] = 1;
    payload[0x242..0x244].copy_from_slice(&2u16.to_le_bytes());
    // Link in reverse order, including the surface at byte offset zero.
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    let bytes = particle_package(
        &payload,
        &[(12, &[2., 0.25, 0.5]), (11, &[3., 4., 0., 0.75])],
    );
    let pack = decode(1, "fixture".into(), bytes)?
        .ok_or_else(|| io::Error::other("missing fixture tree"))?;
    let mut world = ParticleWorld::new(1, 2);
    world.add_tree(&pack.tree)?;
    assert_eq!(world.emitters.len(), 1);
    let p = &world.emitters[0].parameters;
    assert!(p.motion.spread);
    assert_eq!(p.motion.velocity, 0.25);
    assert_eq!(p.deflectors.len(), 2);
    let plane = &p.deflectors[0];
    assert_eq!(plane.node, 1);
    assert_eq!(
        plane.shape,
        Shape::Plane {
            half_width: 3.,
            half_depth: 4.
        }
    );
    assert_eq!(plane.restitution, 0.75);
    let sphere = &p.deflectors[1];
    assert_eq!(sphere.node, 0);
    assert_eq!(sphere.shape, Shape::Sphere { radius: 2. });
    assert_eq!((sphere.friction, sphere.restitution), (0.25, 0.5));
    Ok(())
}

#[test]
fn textureless_renderers_keep_their_nodes_without_requesting_a_texture() -> io::Result<()> {
    for renderer in [0, 1, 2, 5] {
        let pack = decode(6, "fixture/3~0".into(), renderer_package(renderer))?
            .ok_or_else(|| io::Error::other("unowned renderer refused the whole tree"))?;
        assert_eq!(pack.tree.len(), 1, "renderer {renderer} lost its emitter");
        assert_eq!(pack.tree[0].parameters.renderer, renderer);
        assert!(
            pack.materials.iter().all(Option::is_none),
            "renderer {renderer} kept a material"
        );
        assert_eq!(pack.materials.len(), 1);
        if matches!(renderer, 0 | 2) {
            assert!(
                pack.diagnostics.is_empty(),
                "native untextured renderer was refused: {:?}",
                pack.diagnostics
            );
        } else {
            assert!(
                pack.diagnostics
                    .iter()
                    .any(|note| note.contains("attaches no texture")
                        && note.contains(&format!("renderer {renderer}"))),
                "renderer {renderer} was dropped without a named reason: {:?}",
                pack.diagnostics
            );
        }
    }
    // A textured mode with a missing source reference and an unknown mode
    // remain hard errors, as do truncated package bytes.
    let mut truncated = renderer_package(0);
    truncated.pop();
    for package in [renderer_package(3), renderer_package(255), truncated] {
        let error = decode(6, "fixture/3~0".into(), package)
            .err()
            .ok_or_else(|| io::Error::other("malformed tree admitted"))?;
        assert!(
            error
                .get_ref()
                .and_then(|error| error.downcast_ref::<MapParticleRefusal>())
                .is_none()
        );
    }
    Ok(())
}

fn pack(map: u32) -> Arc<MapParticlePack> {
    Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map,
        source_address: String::new(),
        content_digest: String::new(),
        package: Arc::from(Vec::new()),
        animation: None,
        tree: Vec::new(),
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        materials: Vec::new(),
        diagnostics: Vec::new(),
    })
}

/// Two resident maps in a full cache must not evict each other: the
/// engine re-asks for every resident map each Run, and each eviction cost
/// a whole archive decode on the next Run.
#[test]
fn resident_maps_are_never_evicted_by_each_other() {
    let mut entries = BTreeMap::new();
    for index in 0..8 {
        cache(&mut entries, index, Some(pack(index)), &[]);
    }
    let resident = [160, 524];
    cache(&mut entries, 160, Some(pack(160)), &resident);
    cache(&mut entries, 524, Some(pack(524)), &resident);
    assert_eq!(entries.len(), 8);
    assert!(entries.contains_key(&160) && entries.contains_key(&524));
    // A further non-resident map evicts neither resident one.
    cache(&mut entries, 191, Some(pack(191)), &resident);
    assert!(entries.contains_key(&160) && entries.contains_key(&524));
    assert!(entries.contains_key(&191));
}

#[test]
fn full_cache_admits_new_maps_while_snapshots_keep_evicted_packs_alive() {
    let pinned: Vec<_> = (0..8).map(pack).collect();
    let oldest = Arc::downgrade(&pinned[0]);
    let mut entries = BTreeMap::new();
    for (index, pack) in pinned.iter().enumerate() {
        cache(&mut entries, index as u32, Some(Arc::clone(pack)), &[]);
    }
    let destination = pack(191);
    cache(&mut entries, 191, Some(Arc::clone(&destination)), &[]);
    assert_eq!(entries.len(), 8);
    assert!(!entries.contains_key(&0));
    assert!(
        entries
            .get(&191)
            .and_then(Option::as_ref)
            .is_some_and(|cached| Arc::ptr_eq(cached, &destination))
    );
    assert_eq!(
        Arc::strong_count(&pinned[0]),
        1,
        "only the snapshot owns the evicted pack"
    );
    assert_eq!(oldest.upgrade().map(|pack| pack.map), Some(0));
    for (index, pack) in pinned.iter().enumerate().skip(1) {
        assert!(
            entries
                .get(&(index as u32))
                .and_then(Option::as_ref)
                .is_some_and(|cached| Arc::ptr_eq(cached, pack))
        );
    }
    drop(pinned);
    assert!(
        oldest.upgrade().is_none(),
        "the evicted pack retires when its snapshot does"
    );
    cache(&mut entries, 0, Some(pack(0)), &[]);
    assert_eq!(entries.len(), 8);
    assert!(
        entries.contains_key(&0),
        "returning to an evicted map can prepare it again"
    );
}

#[test]
fn static_particle_root_store_moves_birth_and_follow_frames_without_accumulating() -> io::Result<()>
{
    let decoded = decode(241, "fixture/3~0".into(), renderer_package(0))?.unwrap();
    let mut pack =
        Arc::try_unwrap(decoded).map_err(|_| unsupported("fixture pack unexpectedly shared"))?;
    let mut root_name = [0; 16];
    root_name[..4].copy_from_slice(b"Root");
    pack.visibility_nodes = vec![
        ParticleVisibilityNode {
            name: root_name,
            parent: None,
        },
        ParticleVisibilityNode {
            name: [0; 16],
            parent: Some(0),
        },
        ParticleVisibilityNode {
            name: [0; 16],
            parent: None,
        },
    ];
    pack.tree[0].node_index = 1;
    let outside = {
        let mut entry = pack.tree[0].clone();
        entry.node_index = 2;
        entry
    };
    pack.tree.push(outside);
    let original_emitter = pack.tree[0].emitter_matrix;
    let original_engine = pack.tree[0].engine_matrix;
    let mut cache = None;
    let mut locals = Vec::new();
    for follow in [false, true] {
        pack.tree[0].parameters.follow_node = follow;
        for _ in 0..2 {
            let frames = sample_with_position(
                &mut cache,
                &pack,
                None,
                0.0,
                &[],
                &mut locals,
                &mut [0.0; 3],
                Some((0, [11.0, 22.0, 33.0])),
            )?;
            assert_eq!(frames.len(), 2);
            for axis in 0..3 {
                assert_eq!(
                    frames[0].emitter[3][axis],
                    original_emitter[3][axis] + [11.0, 22.0, 33.0][axis]
                );
                assert_eq!(
                    frames[0].engine.unwrap()[3][axis],
                    original_engine[3][axis]
                        + if follow {
                            [11.0, 22.0, 33.0][axis]
                        } else {
                            0.0
                        }
                );
            }
            assert_eq!(frames[1].emitter, original_emitter);
            assert!(frames[0].writes.is_empty());
            assert!(cache.is_none() && locals.is_empty());
        }
    }
    pack.tree[0].parameters.together = true;
    let frames = sample_with_position(
        &mut cache,
        &pack,
        None,
        0.0,
        &[],
        &mut locals,
        &mut [0.0; 3],
        Some((0, [11.0, 22.0, 33.0])),
    )?;
    assert_eq!(
        frames[0].engine, None,
        "shared engines retain their real native owner"
    );
    Ok(())
}
