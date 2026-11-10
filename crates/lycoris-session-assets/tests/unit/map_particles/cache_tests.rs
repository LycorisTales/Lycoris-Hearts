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
    // A staged tree has no SAF clock: BackGroundProcess sets only slot 0.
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
    // Map 68: EVA_Plight01 is authored twice; PlayAnimation resolved the copy
    // at node 127, and the console leaves node 116's emitter at rate 0.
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

fn renderer_package(renderer: u8) -> Vec<u8> {
    let scene_size = 16 + 16 + 144 + 4;
    let mut package = b"FSS\0".to_vec();
    for value in [164u32, 0, scene_size as u32, 2, 0, 1, 3] {
        package.extend_from_slice(&value.to_le_bytes());
    }
    let mut node = [0u8; 144];
    node[..2].copy_from_slice(&144u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[8..12].copy_from_slice(&(scene_size as u32).to_le_bytes());
    node[15] = 10;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        node[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    package.extend_from_slice(&node);
    package.extend_from_slice(&1u32.to_le_bytes());
    package.extend_from_slice(b"LCTP");
    for value in [parameters::PAYLOAD_BYTES as u32, scene_size as u32, 0] {
        package.extend_from_slice(&value.to_le_bytes());
    }
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::RENDERER] = renderer;
    package.extend_from_slice(&payload);
    package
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
            accepts_named_visibility: true,
        },
        ParticleVisibilityNode {
            name: [0; 16],
            parent: Some(0),
            accepts_named_visibility: true,
        },
        ParticleVisibilityNode {
            name: [0; 16],
            parent: None,
            accepts_named_visibility: true,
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
