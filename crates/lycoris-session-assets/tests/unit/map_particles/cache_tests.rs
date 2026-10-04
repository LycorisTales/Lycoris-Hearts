use super::*;
use lycoris_engine::world::map_object_animation::Frame as PlayFrame;

#[test]
fn setvalue_002345d4_euler_scratch_and_partial_writes_follow_control_order() -> io::Result<()> {
    use lycoris_assets::animation::{PoseKind, Sample, max_euler_quaternion};
    let mut local = ssf::TransformChannels {
        position: [1., 2., 3.],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
    };
    let mut euler = [0.; 3];

    apply_transform(
        PoseKind::PositionAxis(1),
        Sample::Scalar(9.),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.position, [1., 9., 3.]);
    apply_transform(
        PoseKind::Position,
        Sample::Vector([4., 5., 6.]),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.position, [4., 5., 6.]);
    apply_transform(
        PoseKind::PositionAxis(0),
        Sample::Scalar(7.),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.position, [7., 5., 6.]);

    apply_transform(
        PoseKind::RotationAxis(0),
        Sample::Scalar(0.1),
        &mut local,
        &mut euler,
    )?;
    apply_transform(
        PoseKind::RotationAxis(1),
        Sample::Scalar(0.2),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.rotation, [0., 0., 0., 1.]);
    apply_transform(
        PoseKind::RotationAxis(2),
        Sample::Scalar(0.3),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.rotation, max_euler_quaternion([0.1, 0.2, 0.3])?);
    let saved = (local, euler);
    apply_transform(
        PoseKind::Rotation,
        Sample::Quaternion([0., 1., 0., 0.]),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.rotation, [0., 1., 0., 0.]);
    (local, euler) = saved;
    apply_transform(
        PoseKind::RotationAxis(2),
        Sample::Scalar(0.4),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.rotation, max_euler_quaternion([0.1, 0.2, 0.4])?);
    apply_transform(
        PoseKind::Scale,
        Sample::Vector([2., 3., 4.]),
        &mut local,
        &mut euler,
    )?;
    assert_eq!(local.scale, [2., 3., 4.]);
    Ok(())
}

#[test]
#[ignore = "explicit original-source map controller census"]
fn map_particle_controller_census() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Err(unsupported("LYCORIS_GAME_PATH required"));
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let mut ids: BTreeMap<i16, Vec<(u32, String)>> = BTreeMap::new();
    let mut other: BTreeMap<i16, Vec<(u32, u8, u8, String)>> = BTreeMap::new();
    for map in 0..1000 {
        let archive = match lycoris_assets::map_archive::PreparedMapArchive::load(
            source.as_ref(),
            map,
            128 * 1024 * 1024,
        ) {
            Ok(Some(archive)) => archive,
            Ok(None) => continue,
            Err(error) => {
                println!("map{map} archive refusal {error}");
                continue;
            }
        };
        let (scene, animation) = match (
            archive.decode_attachment(3, 32 * 1024 * 1024),
            archive.decode_attachment(4, 32 * 1024 * 1024),
        ) {
            (Ok(Some(scene)), Ok(Some(animation))) => (scene, animation),
            (scene, animation) => {
                println!(
                    "map{map} attachment absence/refusal scene={} saf={}",
                    scene.is_ok(),
                    animation.is_ok()
                );
                continue;
            }
        };
        let animation = match lycoris_formats::fas::parse(&animation, 65536, Default::default()) {
            Ok(Some(animation)) => animation,
            Ok(None) => continue,
            Err(error) => {
                println!("map{map} SAF refusal {error}");
                continue;
            }
        };
        let segments = chain::segments(&scene, 65536)?;
        let Some(segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
            continue;
        };
        let tree = ssf::parse(segment, 65536, 65536)?;
        let bindings = bind(&tree, &animation);
        for (track, node) in animation.tracks.iter().zip(&bindings) {
            let Some(node) = node.and_then(|index| tree.nodes.get(index)) else {
                continue;
            };
            if track_frame(
                track.name_bytes(),
                track.script_only(),
                Some(407.),
                34.29516,
                &[],
            )
            .is_none()
            {
                continue;
            };
            for channel in &track.channels {
                let name = String::from_utf8_lossy(track.name_bytes()).into_owned();
                if node.node_type() == 10 {
                    ids.entry(channel.type_id).or_default().push((map, name));
                } else if matches!(channel.type_id, 218 | 220 | 228 | 302 | 304) {
                    other.entry(channel.type_id).or_default().push((
                        map,
                        node.category(),
                        node.node_type(),
                        name,
                    ));
                }
            }
        }
    }
    println!("BOUND_PARTICLE_IDS {ids:?}");
    println!("OTHER_OBJECT_IDS {other:?}");
    // Every active emitter field reached by this source corpus has a
    // SetValue0x002340B0 destination above; new IDs must be transcribed.
    assert_eq!(
        ids.keys().copied().collect::<Vec<_>>(),
        [
            0, 2, 3, 5, 92, 96, 112, 114, 154, 156, 164, 168, 170, 172, 174, 176, 178, 180, 184,
            188
        ]
    );
    Ok(())
}

fn play_record(name: &str, frame: f32, written_this_run: bool) -> PlayFrame {
    let mut bytes = [0u8; 16];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    PlayFrame {
        node: 0,
        name: bytes,
        frame,
        written_this_run,
    }
}

#[test]
fn setting_map_00289e34_and_setonevalue_00233ff4_select_particle_clocks() {
    assert_eq!(
        track_frame(b"WLD_particle", true, Some(45.0), 12.0, &[]),
        Some(12.0)
    );
    assert_eq!(
        track_frame(b"P_fire", false, Some(45.0), 12.0, &[]),
        Some(45.0)
    );
    assert_eq!(track_frame(b"P_fire", true, Some(45.0), 12.0, &[]), None);
    assert_eq!(track_frame(b"P_fire", false, None, 12.0, &[]), None);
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
            track_frame(name.as_bytes(), false, Some(45.0), 12.0, &[]),
            None
        );
    }
}

#[test]
fn setonevalue_00287b1c_gives_a_halted_particle_node_its_own_play_record_frame() {
    let objects = [
        play_record("EVA_Plight01", 123.0, false),
        play_record("WLD_cloud01", 400.0, true),
        play_record("P_fire01", 77.0, false),
        play_record("P_hinoko01", 88.0, true),
    ];

    assert_eq!(
        track_frame(b"EVA_Plight01", false, Some(45.0), 12.0, &objects),
        Some(123.0)
    );

    assert_eq!(
        track_frame(b"P_fire01", false, Some(45.0), 12.0, &objects),
        Some(45.0)
    );
    // Not halted and written this Run: stage 2 runs after stage 1.
    assert_eq!(
        track_frame(b"P_hinoko01", false, Some(45.0), 12.0, &objects),
        Some(88.0)
    );
    // A WLD_ node keeps the day frame whatever record it holds.
    assert_eq!(
        track_frame(b"WLD_cloud01", false, Some(45.0), 12.0, &objects),
        Some(12.0)
    );
    // A halted node with no record is evaluated in neither stage.
    assert_eq!(
        track_frame(b"EVA_Pdust09", false, Some(45.0), 12.0, &objects),
        None
    );
    // The name test is exact over the record's sixteen bytes.
    assert_eq!(
        track_frame(b"EVA_Plight0", false, Some(45.0), 12.0, &objects),
        None
    );
}

fn source_pack(map: u32) -> io::Result<Option<MapParticlePack>> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped original-source map particles: LYCORIS_GAME_PATH unset");
        return Ok(None);
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
        source.as_ref(),
        map,
        128 * 1024 * 1024,
    )?
    .ok_or_else(|| unsupported("fixture map archive absent"))?;
    let bytes = archive
        .decode_attachment(3, 32 * 1024 * 1024)?
        .ok_or_else(|| unsupported("fixture scene absent"))?;
    let pack = decode(map, "fixture-map".into(), bytes)?
        .ok_or_else(|| unsupported("fixture particle tree absent"))?;
    let mut pack = Arc::try_unwrap(pack).map_err(|_| unsupported("fixture pack shared"))?;
    pack.animation = archive
        .decode_attachment(4, 32 * 1024 * 1024)?
        .map(|bytes| prepare_animation(&pack, bytes))
        .transpose()?
        .flatten();
    Ok(Some(pack))
}

#[test]
fn emit_0020c7a4_map_saf_matches_console_locals_and_separate_engine_frames() -> io::Result<()> {
    let Some(pack) = source_pack(6)? else {
        return Ok(());
    };
    let mut cache = None;
    let mut locals = Vec::new();
    let Some(root) = std::env::var_os("LYCORIS_PARTICLE_SAVESTATES").map(std::path::PathBuf::from)
    else {
        return Ok(());
    };
    for state in ["500_13 - 1 - Room", "500_13 - 2 - Char"] {
        let path = root.join(state).join("eeMemory.bin");
        if !path.exists() {
            println!("skipped extracted savestate {}", path.display());
            continue;
        }
        let ee = std::fs::read(path)?;
        let word = |at: usize| -> io::Result<u32> {
            Ok(u32::from_le_bytes(
                ee.get(at..at + 4)
                    .ok_or_else(|| unsupported("EE read bounds"))?
                    .try_into()
                    .map_err(io::Error::other)?,
            ))
        };
        let background = word(0x003b2ce8)? as usize;
        let counter = f32::from_bits(word(background + 0x718)?);
        let handler = word(background + 12)? as usize;
        let table = word(handler + 24)? as usize;
        let frames = sample(
            &mut cache,
            &pack,
            Some(counter - 1.0),
            34.29516,
            &[],
            &mut locals,
            &mut [0.0; 3],
        )?;
        for frame in &frames {
            let node = pack.tree[frame.slot].node_index;
            let emitter = word(table + node * 16 + 8)? as usize;
            let engine = word(emitter + 0x3e4)? as usize;
            // SetValues0x002879E8 writes +0x30; Emit0x0020C7A4 later
            // refreshes cached +0x90 only when it births. Compare live locals.
            for (axis, value) in locals[node].rotation.iter().enumerate() {
                let want = f32::from_bits(word(emitter + 0x30 + axis * 4)?);
                assert!(
                    (value - want).abs() < 1e-6,
                    "{state} node{node} local axis{axis}: {value} vs{want}"
                );
            }
            if let Some(matrix) = frame.engine {
                for (row, values) in matrix.iter().enumerate() {
                    for (column, value) in values.iter().enumerate() {
                        let want = f32::from_bits(word(engine + 0x90 + column * 16 + row * 4)?);
                        assert!(
                            (value - want).abs() < 0.001,
                            "{state} engine node{node} [{row}][{column}]: {value} vs{want}"
                        );
                    }
                }
            }
        }
        let checkpoint = locals.clone();
        let again = sample(
            &mut cache,
            &pack,
            Some(counter - 1.0),
            34.29516,
            &[],
            &mut locals,
            &mut [0.0; 3],
        )?;
        for (a, b) in frames.iter().zip(&again) {
            assert_eq!(a.emitter, b.emitter);
            assert_eq!(a.engine, b.engine);
        }
        sample(
            &mut cache,
            &pack,
            None,
            34.29516,
            &[],
            &mut locals,
            &mut [0.0; 3],
        )?;
        assert_eq!(
            locals, checkpoint,
            "SetValues halt keeps mutable local fields"
        );
    }
    Ok(())
}

#[test]
fn setvalue_002340b0_map_one_particle_controllers_reach_birth_parameters() -> io::Result<()> {
    let Some(pack) = source_pack(1)? else {
        return Ok(());
    };
    let frames = sample(
        &mut None,
        &pack,
        Some(407.0),
        34.29516,
        &[],
        &mut Vec::new(),
        &mut [0.0; 3],
    )?;
    let mut ids = std::collections::BTreeSet::new();
    for frame in frames {
        let mut parameters = pack.tree[frame.slot].parameters.clone();
        for write in frame.writes {
            assert!(write.apply(&mut parameters));
            let id = match write {
                lycoris_engine::world::map_particles::ParticleWrite::Scalar { id, .. }
                | lycoris_engine::world::map_particles::ParticleWrite::Vector { id, .. } => id,
            };
            ids.insert(id);
        }
    }
    assert_eq!(
        ids,
        [92, 154, 156, 164, 168, 170, 174, 176]
            .into_iter()
            .collect()
    );
    Ok(())
}

#[test]
fn additional_map_saf_fields_002373a8_00237998_002391a8_reach_the_live_sampler() -> io::Result<()> {
    use lycoris_engine::world::map_particles::ParticleWrite;
    for (map, expected) in [
        (154, vec![92, 96, 112, 114, 170, 172, 178, 180, 184]),
        (240, vec![92, 188]),
    ] {
        let Some(pack) = source_pack(map)? else {
            return Ok(());
        };
        let frames = sample(
            &mut None,
            &pack,
            Some(407.),
            34.29516,
            &[],
            &mut Vec::new(),
            &mut [0.; 3],
        )?;
        let mut ids = std::collections::BTreeSet::new();
        for frame in frames {
            let mut parameters = pack.tree[frame.slot].parameters.clone();
            for write in frame.writes {
                assert!(write.apply(&mut parameters));
                let id = match write {
                    ParticleWrite::Scalar { id, .. } | ParticleWrite::Vector { id, .. } => id,
                };
                ids.insert(id);
            }
        }
        assert_eq!(ids, expected.into_iter().collect(), "map{map}");
    }
    Ok(())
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
        package: Arc::new(Vec::new()),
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
