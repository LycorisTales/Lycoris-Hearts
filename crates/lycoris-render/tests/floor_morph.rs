use lycoris_assets::transform::{self, ScaleFlagMode};
use lycoris_formats::{
    chain, fas,
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs,
};
use lycoris_render::{
    map_pose,
    pose::{self, PackageUnpack},
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

#[test]
fn fireplace_floor_morph_changes_retained_vertices() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(&"212/3~0".parse().map_err(io::Error::other)?)?;
    let animation = files.read(&"212/4~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&scene, 65536)?;
    let mut cache = PackageUnpack::default();
    let mut pictures = Vec::new();
    for frame in [283.0, 343.0] {
        let sampled = map_pose::sample_map_pose(
            &scene,
            Some(&animation),
            65536,
            fas::Limits::default(),
            34.29516,
            Some(frame),
        )?
        .ok_or_else(|| other("no pose"))?;
        let node = sampled
            .rows
            .iter()
            .find(|row| row.name == "kasann02")
            .and_then(|row| row.node)
            .ok_or_else(|| other("floor node unbound"))?;
        println!(
            "frame {frame} floor node {node} morph {:?}",
            sampled.pose.morph_writes()
        );

        let instances = pose::prepare_posed_retained(
            &segments,
            transform::translated_root([0.0; 3])?,
            ScaleFlagMode::Authored,
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 4_000_000,
                triangles: 4_000_000,
            },
            &sampled.pose,
            &mut cache,
        )?;
        let instance = instances
            .iter()
            .find(|instance| {
                instance
                    .attachment
                    .is_some_and(|source| source.node == node)
            })
            .ok_or_else(|| other("floor mesh absent"))?;
        let positions: Vec<_> = instance
            .prepared
            .meshes
            .iter()
            .flat_map(|mesh| mesh.geometry.positions.iter().copied())
            .collect();
        println!(
            "frame {frame} positions {} first {:?}",
            positions.len(),
            positions.first()
        );
        pictures.push(positions);
        cache.recycle(instances);
    }
    let changed = pictures[0]
        .iter()
        .zip(&pictures[1])
        .filter(|(a, b)| a != b)
        .count();
    println!("changed floor vertices {changed}");
    assert_eq!(pictures[0].len(), 16);
    assert_eq!(
        changed, 12,
        "sampled morph must move the retained floor geometry"
    );
    Ok(())
}
