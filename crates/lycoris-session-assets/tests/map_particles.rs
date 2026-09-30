use lycoris_core::DiskIndex;
use lycoris_engine::{particles::ParticleWorld, world::EventAssets};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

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
