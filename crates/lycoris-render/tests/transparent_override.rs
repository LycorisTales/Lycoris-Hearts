use lycoris_formats::{
    chain, fas,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use lycoris_render::{
    blend::BlendMode,
    map_pose,
    scene::{self, BuildOptions},
};
use std::io;

const MAP_501_SLOT3: &str = "707/3~0";
const MAP_501_SLOT4: &str = "707/4~0";
const DAY_FRAME: f64 = 109.083_396;
const MAP_FRAME: f32 = 192.0;
/// `WLD_Lt01`, the untextured additive glow card: one record, PRIM `0x4C`,
/// ALPHA `0x48`, 32 vertices in two lobes, vertex colours `(0,0,0,64)` and
/// `(255,120,0,64)`. The console emits it as PRIM `0x6C` with `ALPHA_1 = 0x48`.
const GLOW_CARD_NODE: u32 = 220;
/// `WLD_WL01`, the window pane in the same opening: eight vertices, PRIM
/// `0x1C`, no ALPHA at all.
const PANE_NODE: u32 = 158;

fn game_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from)
}

struct Map501 {
    scene: Vec<u8>,
    saf: Vec<u8>,
}

fn load_map_501() -> io::Result<Option<Map501>> {
    let Some(path) = game_path() else {
        return Ok(None);
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    Ok(Some(Map501 {
        scene: vfs.read(&MAP_501_SLOT3.parse().map_err(io::Error::other)?)?,
        saf: vfs.read(&MAP_501_SLOT4.parse().map_err(io::Error::other)?)?,
    }))
}

type Row = (u32, u32, BlendMode, bool, u8);

/// Build map 501's tree with the savestate's pose, optionally faded.
fn build(map: &Map501, fade: Option<f32>) -> io::Result<Vec<Row>> {
    let segments = chain::segments(&map.scene, 65536)?;
    let mut pose = map_pose::sample_map_pose(
        &map.scene,
        Some(&map.saf),
        65536,
        fas::Limits::default(),
        DAY_FRAME,
        Some(MAP_FRAME),
    )?
    .ok_or_else(|| io::Error::other("map 501 has no slot-4 pose"))?;
    let node_count = pose.pose.node_count();
    if let Some(alpha) = fade {
        pose.pose.multiply_alpha(node_count, alpha)?;
    }
    let tree_index = segments
        .iter()
        .position(|segment| segment.offset == pose.tree_offset)
        .ok_or_else(|| io::Error::other("posed tree not in the chain"))?;
    let built = scene::build_tree_posed(
        &map.scene,
        &segments,
        tree_index,
        &BuildOptions::default(),
        &pose.pose,
    )?;
    Ok(built
        .list
        .items
        .iter()
        .map(|item| {
            (
                item.node_index,
                item.record_index,
                item.blend,
                item.textured,
                item.bucket,
            )
        })
        .collect())
}

fn find(rows: &[Row], node: u32) -> io::Result<Row> {
    rows.iter()
        .find(|row| row.0 == node)
        .copied()
        .ok_or_else(|| io::Error::other(format!("map 501 node {node} drew nothing")))
}

#[test]
fn the_glow_card_keeps_its_additive_equation_through_a_fade() -> io::Result<()> {
    let Some(map) = load_map_501()? else {
        println!("skipped: LYCORIS_GAME_PATH not set");
        return Ok(());
    };

    // Unfaded, at the savestate's own clocks. The card is authored additive and
    // untextured; the pane beside it is authored opaque and textured.
    let plain = build(&map, None)?;
    let card = find(&plain, GLOW_CARD_NODE)?;
    let pane = find(&plain, PANE_NODE)?;
    assert_eq!(card.2, BlendMode::Add, "authored glow-card equation");
    assert!(!card.3, "the glow card is untextured: PRIM 0x4C clears TME");
    assert_eq!(pane.2, BlendMode::Opaque, "authored pane equation");
    assert!(pane.3, "the pane is textured: PRIM 0x1C sets TME");

    let faded = build(&map, Some(0.25))?;
    let card = find(&faded, GLOW_CARD_NODE)?;
    let pane = find(&faded, PANE_NODE)?;
    assert_eq!(
        card.2,
        BlendMode::Add,
        " skips a slot whose GIFtag already carries PRIM.ABE, so the glow card must keep ALPHA 0x48 and must not become an alpha card"
    );
    assert_eq!(
        pane.2,
        BlendMode::Alpha,
        "0x0021F3A8 writes table entry 2 (0x044) into an ABE-clear slot"
    );

    assert_eq!(pane.4, 2, "the pane leaves bucket 0 under +0x210");
    Ok(())
}

/// Every map whose slot-4 animation drives a colour rate below 1.0, and how
/// many of the driven nodes' records already blend — the records this rule
/// stops flattening. Explicitly invoked; it opens the whole map corpus.
#[test]
#[ignore]
fn transparent_override_corpus_census() -> io::Result<()> {
    use lycoris_formats::datacenter;
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let (mut maps, mut faded_maps, mut faded_nodes) = (0usize, 0usize, 0usize);
    let (mut kept, mut forced) = (0usize, 0usize);
    let mut changed = Vec::new();
    for map in 0..1000u32 {
        if datacenter::map_file(source.as_ref(), map)?.is_none() {
            continue;
        }
        let Some(archive) =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
        else {
            continue;
        };
        let (Ok(Some(scene_bytes)), Ok(Some(saf))) = (
            archive.decode_attachment(3, limit),
            archive.decode_attachment(4, limit),
        ) else {
            continue;
        };
        maps += 1;
        let segments = match chain::segments(&scene_bytes, 65536) {
            Ok(segments) => segments,
            Err(_) => continue,
        };

        let mut map_faded = 0usize;
        let (mut map_kept, mut map_forced) = (0usize, 0usize);
        for day in [0.0f64, 30.0, 60.0, 90.0] {
            for frame in [0.0f32, 30.0, 60.0, 90.0] {
                let Ok(Some(pose)) = map_pose::sample_map_pose(
                    &scene_bytes,
                    Some(&saf),
                    65536,
                    fas::Limits::default(),
                    day,
                    Some(frame),
                ) else {
                    continue;
                };
                let Some(tree_index) = segments
                    .iter()
                    .position(|segment| segment.offset == pose.tree_offset)
                else {
                    continue;
                };
                let mut faded = Vec::new();
                for node in 0..pose.pose.node_count() {
                    if pose.pose.node(node).extends_transparent() {
                        faded.push(u32::try_from(node).map_err(io::Error::other)?);
                    }
                }
                if faded.is_empty() {
                    continue;
                }
                map_faded = map_faded.max(faded.len());
                let Ok(built) = scene::build_tree_posed(
                    &scene_bytes,
                    &segments,
                    tree_index,
                    &BuildOptions::default(),
                    &pose.pose,
                ) else {
                    continue;
                };
                let (mut this_kept, mut this_forced) = (0usize, 0usize);
                for item in &built.list.items {
                    if !faded.contains(&item.node_index) {
                        continue;
                    }
                    // After the fix a faded record is Alpha exactly when the
                    // override applied; anything else is a record the previous
                    // rule would have flattened.
                    if item.blend == BlendMode::Alpha {
                        this_forced += 1;
                    } else {
                        this_kept += 1;
                    }
                }
                map_kept = map_kept.max(this_kept);
                map_forced = map_forced.max(this_forced);
            }
        }
        if map_faded > 0 {
            faded_maps += 1;
            faded_nodes += map_faded;
            kept += map_kept;
            forced += map_forced;
            if map_kept > 0 {
                changed.push((map, map_faded, map_kept, map_forced));
            }
        }
    }
    println!(
        "maps with slot 3+4: {maps}; maps whose colour rate dips below 1.0 at a swept frame: \
         {faded_maps}; faded nodes: {faded_nodes}; records the override still forces to alpha: \
         {forced}; records that keep their authored equation: {kept}"
    );
    println!("map, faded nodes, records kept, records forced");
    for (map, nodes, keep, force) in &changed {
        println!("{map}, {nodes}, {keep}, {force}");
    }
    Ok(())
}
