use lycoris_core::DiskIndex;
use lycoris_engine::{particles::ParticleWorld, world::EventAssets};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn playtest3_map404_mist_relative_colour_acceleration_matches_native_storage() -> io::Result<()> {
    use lycoris_engine::particles::{parameters::ColourAcceleration, step::FRAME_DT};

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let pack = assets
        .map_particle_pack(404)?
        .ok_or_else(|| io::Error::other("map404 particle source missing"))?;
    assert_eq!(pack.source_address, "610/3~0");
    let tree_slot = pack
        .tree
        .iter()
        .position(|node| node.node_index == 70)
        .ok_or_else(|| io::Error::other("map404 fog emitter missing"))?;
    let parameters = &pack.tree[tree_slot].parameters;
    assert_eq!((parameters.kind, parameters.renderer), (2, 3));
    assert_eq!(
        parameters.colour_accel_mode,
        ColourAcceleration::RelativeToInitialSpeed
    );
    assert_eq!(parameters.colour_speed[3], 115.2);
    assert_eq!(parameters.colour_accel[3], -1.92);
    let mut world = ParticleWorld::new(31, 32);
    let emitters = world.add_tree(&pack.tree)?;
    for emitter in &mut world.emitters {
        emitter.parameters.rate = 0.0;
    }
    let emitter = emitters[tree_slot];
    let engine = world.emitters[emitter].engine;
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    let slot = world.engines[engine].pool.live_slots().next().unwrap();
    // Original Map404.p2s: native ColourTexture object15DBA0, element+70.w.
    // This value is the coefficient multiplied by the sampled birth speed.
    assert_eq!(
        world.engines[engine].pool.colour_accel[slot][3].to_bits(),
        0xc35d_2f19
    );
    let mut restored = world.clone();
    let mut peak_alpha = 0.0_f32;
    let mut death_tick = None;
    for tick in 1..=120 {
        world.tick(FRAME_DT);
        restored.tick(FRAME_DT);
        assert_eq!(world.report().events, restored.report().events);
        assert_eq!(world.random().parts(), restored.random().parts());
        assert_eq!(
            world.engines[engine].pool.colour,
            restored.engines[engine].pool.colour
        );
        peak_alpha = peak_alpha.max(world.engines[engine].pool.colour[slot][3]);
        if !world.engines[engine].pool.is_alive(slot) {
            death_tick = Some(tick);
            break;
        }
    }
    assert!((30.0..32.0).contains(&peak_alpha));
    assert!(death_tick.is_some_and(|tick| (60..=64).contains(&tick)));
    eprintln!(
        "PLAYTEST3PARTICLE map=404 node=70 native_alpha_accel=-221.18398 peak_alpha={peak_alpha} death_tick={death_tick:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn playtest3_map404_plane_life_retires_at_the_world_boundary_after_motion() -> io::Result<()> {
    use lycoris_engine::particles::{ParticleEvent, parameters::Life, step::DeathCause};

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let pack = assets
        .map_particle_pack(404)?
        .ok_or_else(|| io::Error::other("map404 particle source missing"))?;
    assert_eq!(pack.source_address, "610/3~0");
    let tree_slot = pack
        .tree
        .iter()
        .position(|node| node.node_index == 68)
        .ok_or_else(|| io::Error::other("map404 plane emitter missing"))?;
    let node = &pack.tree[tree_slot];
    assert_eq!(node.parameters.life, Life::Plane);
    assert_eq!(node.parameters.life_param, 1438.0);
    assert!(node.parameters.follow_node);
    assert!(node.engine_matrix[3][1] < -670.0);
    let mut world = ParticleWorld::new(31, 32);
    let emitters = world.add_tree(&pack.tree)?;
    for emitter in &mut world.emitters {
        emitter.parameters.rate = 0.0;
    }
    let emitter = emitters[tree_slot];
    let engine = world.emitters[emitter].engine;
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    let slot = world.engines[engine]
        .pool
        .live_slots()
        .next()
        .ok_or_else(|| io::Error::other("plane source emitted no element"))?;
    let world_y = |world: &ParticleWorld| {
        let point = world.engines[engine].pool.position[slot];
        let matrix = &world.engines[engine].matrix;
        point[0] * matrix[0][1] + point[1] * matrix[1][1] + point[2] * matrix[2][1] + matrix[3][1]
    };
    assert!(world_y(&world) < node.parameters.life_param);

    // Restore the full particle owner during the flight; both continuations
    // must consume the same RNG and retire the same native slot.
    for _ in 0..60 {
        world.tick(1.0 / 60.0);
    }
    assert!(world.engines[engine].pool.is_alive(slot));
    let mut restored = world.clone();
    let mut crossed = None;
    for tick in 61..=360 {
        let previous_y = world_y(&world);
        world.tick(1.0 / 60.0);
        restored.tick(1.0 / 60.0);
        assert_eq!(world.report().events, restored.report().events);
        assert_eq!(world.random().parts(), restored.random().parts());
        assert_eq!(world_y(&world), world_y(&restored));
        let current_y = world_y(&world);
        if world.report().events.iter().any(|event| {
            matches!(event,
            ParticleEvent::Died { engine: owner, slot: dead, cause: DeathCause::Plane }
                if *owner == engine && *dead == slot)
        }) {
            assert!(previous_y < node.parameters.life_param);
            assert!(current_y >= node.parameters.life_param);
            assert!(!world.engines[engine].pool.is_alive(slot));
            assert_eq!(world.engines[engine].pool.live(), 0);
            crossed = Some((tick, previous_y, current_y));
            break;
        }
        assert!(world.engines[engine].pool.is_alive(slot));
        assert!(current_y < node.parameters.life_param);
    }
    let (tick, previous_y, current_y) = crossed
        .ok_or_else(|| io::Error::other("native plane source never reached its death boundary"))?;
    eprintln!(
        "PLAYTEST3PARTICLE map=404 node=68 plane=1438 death_tick={tick} previous_world_y={previous_y} world_y={current_y}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn map_six_constructs_the_console_fireplace_pair() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let pack = assets
        .map_particle_pack(6)?
        .ok_or_else(|| io::Error::other("map 6 has no particle pack"))?;
    assert_eq!(pack.tree.len(), 3);
    assert_eq!(
        pack.tree
            .iter()
            .map(|entry| entry.parameters.rate)
            .collect::<Vec<_>>(),
        [25.0, 3.0, 8.0]
    );
    assert!(pack.tree[1].parameters.together);
    assert_eq!(
        usize::try_from(pack.tree[1].parameters.partner_node).map_err(io::Error::other)?,
        pack.tree[2].node_index
    );
    assert!(pack.materials[0].is_some());
    assert!(pack.materials[1].is_none());
    assert!(pack.materials[2].is_some());
    for material in pack.materials.iter().flatten() {
        assert!(!material.sequences.is_empty());
        assert_eq!(material.alpha.len(), material.sequences.len());
        assert!(
            pack.package
                .get(material.fis_offset..material.fis_offset + 4)
                == Some(b"FIS\0")
        );
        eprintln!(
            "M4PARTICLE material image={} CSA={} passes={} alpha={:?}",
            material.fis_offset,
            material.csa,
            material.sequences.len(),
            material.alpha
        );
    }
    let mut world = ParticleWorld::new(0, 0);
    world.add_tree(&pack.tree)?;
    assert_eq!(world.engines.len(), 2);
    for _ in 0..180 {
        world.tick(1.0 / 60.0);
    }
    assert!(world.live_elements() > 0);
    eprintln!(
        "M4PARTICLE map6 nodes={:?} live={} diagnostics={:?}",
        pack.tree
            .iter()
            .map(|entry| entry.node_index)
            .collect::<Vec<_>>(),
        world.live_elements(),
        world.diagnostics()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn quasar_mesh_wing_emitter_produces_a_nonempty_shared_pool() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let pack = assets
        .actor_particle_pack(DiskIndex(1367), Some(1))?
        .ok_or_else(|| io::Error::other("Quasar model 1 has no particle tree"))?;
    let name = |slot: usize| {
        pack.names.get(slot).map(|name| {
            String::from_utf8_lossy(name.split(|byte| *byte == 0).next().unwrap_or_default())
                .into_owned()
        })
    };
    let wr = (0..pack.tree.len())
        .find(|slot| name(*slot).as_deref() == Some("P_WR"))
        .ok_or_else(|| io::Error::other("Quasar P_WR emitter missing"))?;
    let wl = (0..pack.tree.len())
        .find(|slot| name(*slot).as_deref() == Some("P_WL"))
        .ok_or_else(|| io::Error::other("Quasar P_WL emitter missing"))?;
    assert!(pack.tree[wr].parameters.together);
    assert!(!pack.tree[wl].parameters.together);
    assert_eq!(pack.tree[wr].parameters.rate, 45.0);
    assert_eq!(pack.tree[wl].parameters.rate, 45.0);
    for slot in [wr, wl] {
        let mesh = pack.tree[slot]
            .mesh
            .as_ref()
            .ok_or_else(|| io::Error::other("Quasar wing mesh source was not bound"))?;
        assert!(!mesh.records.is_empty());
        assert!(mesh.records.iter().all(|record| {
            !record.positions.is_empty() && record.positions.len() == record.normals.len()
        }));
    }

    let mut world = ParticleWorld::new(0, 0);
    let emitters = world.add_tree(&pack.tree)?;
    let wing_engine = world.emitters[emitters[wl]].engine;
    assert_eq!(world.emitters[emitters[wr]].engine, wing_engine);
    for _ in 0..180 {
        world.tick(1.0 / 60.0);
    }
    assert!(
        world.live(wing_engine).next().is_some(),
        "two 45/s mesh emitters must not remain empty after three seconds"
    );
    assert!(
        !world
            .diagnostics()
            .contains(&lycoris_engine::particles::Diagnostic::MeshVolumeUnsupported)
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn map_six_particle_ancestors_include_one_rotation_track() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let source = open_source(Path::new(&path), DEFAULT_READ_LIMIT)?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
        source.as_ref(),
        6,
        DEFAULT_READ_LIMIT as usize,
    )?
    .ok_or_else(|| io::Error::other("missing map6"))?;
    let package = archive
        .decode_attachment(3, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("missing map6 scene"))?;
    let segments = chain::segments(&package, 65536)?;
    let tree = ssf::parse(
        segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| io::Error::other("missing map6 FSS"))?,
        65536,
        65536,
    )?;
    let hierarchy = tree.hierarchy()?;
    let mut relevant = std::collections::BTreeSet::new();
    for mut node in [37, 38, 39] {
        loop {
            relevant.insert(node);
            match hierarchy.parents[node] {
                Some(parent) => node = parent,
                None => break,
            }
        }
    }
    assert_eq!(relevant, [0, 37, 38, 39].into_iter().collect());
    let names: Vec<_> = relevant
        .iter()
        .filter_map(|index| tree.nodes[*index].name)
        .map(|name| {
            name.split(|byte| *byte == 0)
                .next()
                .unwrap_or_default()
                .to_vec()
        })
        .collect();
    assert_eq!(
        names,
        ["Root", "P_fire01", "P_hinoko01", "P_firelight01"].map(|name| name.as_bytes().to_vec())
    );
    let animation_bytes = archive
        .decode_attachment(4, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("missing map6 ambient animation"))?;
    let animation = fas::parse(&animation_bytes, 65536, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("map6 slot4 has no FAS"))?;
    assert_eq!(animation.tracks.len(), 31);
    let affected: Vec<_> = animation
        .tracks
        .iter()
        .filter(|track| names.iter().any(|name| name == track.name_bytes()))
        .collect();
    assert_eq!(
        affected
            .iter()
            .map(|track| (
                track.name_bytes(),
                track
                    .channels
                    .iter()
                    .map(|channel| channel.type_id)
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>(),
        [(b"P_fire01".as_slice(), vec![5])]
    );

    for channel in affected.iter().flat_map(|track| &track.channels) {
        assert!(matches!(
            lycoris_assets::animation::pose_kind(channel),
            lycoris_assets::animation::PoseKind::Rotation
        ));
    }
    Ok(())
}
