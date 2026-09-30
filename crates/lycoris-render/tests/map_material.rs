use lycoris_assets::material_animation::ScrollAnimation;
use lycoris_formats::{
    fis::{AlphaScale, RgbaImage},
    texture_order::ScrollRecord,
};
use lycoris_render::{map_material, map_pose};
use std::io;

fn scroll(mode: u8) -> ScrollAnimation {
    ScrollAnimation::new(
        ScrollRecord {
            index: 0,
            offset: 0,
            slot: 0,
            window: [0, 0, 4, 2],
            far: [0, 0],
            mode,
            id: 99,
            rate_bits: 0,
        },
        1,
    )
}

#[test]
fn set_tag_four_rectangles_roll_pristine_pixels_and_preserve_alpha() -> io::Result<()> {
    let mut animation = scroll(0);
    animation.write_counter(0, 1);
    animation.write_counter(7, -1);
    let mut image = RgbaImage {
        dimensions: [4, 2],
        alpha: AlphaScale::GsStored,
        pixels: (0..8).map(|i| [i, 0, 0, 19 + i]).collect(),
    };
    map_material::scroll_image(&mut image, &animation)?;
    assert_eq!(
        image.pixels.iter().map(|p| p[0]).collect::<Vec<_>>(),
        [5, 6, 7, 4, 1, 2, 3, 0]
    );
    assert_eq!(image.pixels[0][3], 24);
    Ok(())
}

#[test]
fn set_tag_mode_one_is_one_transfer_not_a_roll_or_clamp() -> io::Result<()> {
    let mut animation = scroll(1);
    animation.record.window = [0, 0, 2, 1];
    animation.record.far = [2, 1];
    animation.write_counter(0, 1);
    let mut image = RgbaImage {
        dimensions: [4, 2],
        alpha: AlphaScale::GsStored,
        pixels: (0..8).map(|i| [i; 4]).collect(),
    };
    map_material::scroll_image(&mut image, &animation)?;
    assert_eq!(
        image.pixels.iter().map(|p| p[0]).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5, 1, 2]
    );
    animation.record.window = [2, 0, 3, 1];
    assert!(map_material::scroll_image(&mut image, &animation).is_err());
    Ok(())
}

#[test]
fn camera_mode_set_tag_moves_actual_texels_for_two_eyes() -> io::Result<()> {
    let pristine = RgbaImage {
        dimensions: [8, 8],
        alpha: AlphaScale::GsStored,
        pixels: (0..64).map(|value| [value, 0, 0, 128]).collect(),
    };
    let mut first = scroll(2);
    first.record.window = [0, 0, 8, 8];
    first.record.rate_bits = 1.0f32.to_bits();
    first.camera_counters([0.0, 1.0, 0.0], [1.0, 0.0, 0.0])?;
    let mut second = first;
    second.camera_counters([0.0, 1.0, 0.0], [0.0, 0.0, 1.0])?;
    assert_ne!(first.offset, second.offset);
    let mut first_image = RgbaImage {
        dimensions: pristine.dimensions,
        alpha: pristine.alpha,
        pixels: pristine.pixels.clone(),
    };
    let mut second_image = pristine;
    map_material::scroll_image(&mut first_image, &first)?;
    map_material::scroll_image(&mut second_image, &second)?;
    assert_ne!(first_image.pixels, second_image.pixels);
    Ok(())
}

#[test]
fn nuevo_saf_scroll_reaches_the_actual_texture_slot_at_two_map_frames() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, texture,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH not set");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"207/3~0".parse().map_err(io::Error::other)?)?;
    let saf = vfs.read(&"207/4~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let mut results = Vec::new();
    for frame in [0.0, 30.0, 60.0] {
        let pose = map_pose::sample_map_pose(
            &bytes,
            Some(&saf),
            65536,
            fas::Limits::default(),
            12.0,
            Some(frame),
        )?
        .ok_or_else(|| io::Error::other("Nuevo map pose absent"))?;
        let tree_segment = segments
            .iter()
            .find(|s| s.offset == pose.tree_offset)
            .ok_or_else(|| io::Error::other("tree absent"))?;
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        println!("frame {frame} writes {:?}", pose.pose.texture_writes());
        let mut images = Vec::new();
        for (node_index, node) in tree.nodes.iter().enumerate() {
            let Some(index) = node.referenced_segment(&segments)? else {
                continue;
            };
            let segment = &segments[index];
            if segment.magic != *b"FPS\0" {
                continue;
            }
            let entries = texture::entries(&bytes, segment, 65536)?;
            for entry in &entries {
                let Some(binding) = map_material::binding(
                    &bytes,
                    segment,
                    &entries,
                    node_index,
                    entry.id as u32,
                    pose.pose.texture_writes(),
                )?
                else {
                    continue;
                };
                let mut image = entry.decode_rgba(
                    &bytes,
                    0,
                    64 * 1024 * 1024,
                    16 * 1024 * 1024,
                    4 * 1024 * 1024,
                )?;
                for scroll in &binding.scrolls {
                    map_material::scroll_image(&mut image, scroll)?;
                }
                println!(
                    "frame {frame} node {node_index} slot {} scroll {:?}",
                    entry.id, binding.scrolls
                );
                images.push((node_index, entry.id, image));
            }
        }
        assert!(
            !images.is_empty(),
            "no SAF material write reached a texture slot"
        );
        results.push(images);
    }
    assert_eq!(results[0].len(), results[1].len());
    assert!(
        results[0]
            .iter()
            .zip(&results[1])
            .any(|(a, b)| a.2.pixels != b.2.pixels),
        "half the authored sixty-frame cycle must move the river texels"
    );
    assert_eq!(
        results[0], results[2],
        "authored sixty-frame cycle returns to frame zero"
    );
    Ok(())
}

#[test]
fn order_binding_uses_texture_name_and_redirects_whole_fis_payload() -> io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        texture::{Entry, ImageReference},
    };
    use lycoris_render::pose::TextureWrite;
    let mut bytes = vec![0u8; 0x300];
    for (at, word) in [
        (0x58, 0x80u32),
        (0x90, 1),
        (0x9c, 7),
        (0xa0, 999),
        (0x10c, 0x80),
        (0x114, 0x1234),
        (0x118, 0x5678),
        (0x194, 4),
        (0x198, 0x10),
        (0x19c, 2),
        (0x1a0, 0x110),
        (0x1a4, 2),
    ] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[0x100..0x104].copy_from_slice(b"FIS\0");
    bytes[0x180..0x184].copy_from_slice(b"FISA");
    bytes[0x190..0x192].copy_from_slice(&2u16.to_le_bytes());
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let entries = [Entry {
        package_offset: 0xd0,
        id: 7,
        kind: 0,
        raw: &bytes[0xd0..0x100],
        image: ImageReference::ClutHeader {
            package_offset: 0x110,
        },
    }];
    let mut write = TextureWrite {
        node: 3,
        name: [0x1234, 0x5678],
        type_id: 33,
        axis: 0,
        value: 2.0,
    };
    let selected = map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?
        .ok_or_else(|| io::Error::other("order not bound"))?;
    assert_eq!(selected.texture, Some(0x210));
    let retained = map_material::binding_live(
        &bytes,
        &segment,
        &entries,
        7,
        &[map_material::LiveTextureRecord {
            offset: 0x84,
            value: map_material::LiveTextureValue::Order(2),
        }],
    )?
    .ok_or_else(|| io::Error::other("retained order not bound"))?;
    assert_eq!(retained.texture, Some(0x210));
    assert!(
        map_material::binding_live(
            &bytes,
            &segment,
            &entries,
            7,
            &[map_material::LiveTextureRecord {
                offset: 0x85,
                value: map_material::LiveTextureValue::Order(2),
            }],
        )
        .is_err(),
        "a nearby attachment cannot silently bind"
    );
    write.type_id = 36;
    write.value = 1.9;
    assert_eq!(
        map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?
            .and_then(|binding| binding.texture),
        Some(0x110)
    );
    write.name = [999, 0];
    assert!(map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?.is_none());
    Ok(())
}

#[test]
fn retained_scrolls_keep_duplicate_attachment_identity_and_camera_mode() -> io::Result<()> {
    use lycoris_formats::chain::Segment;
    let mut bytes = vec![0u8; 0x200];
    let mut put = |at: usize, word: u32| {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    };
    // SPF payload pointer +0x44 -> count+two 48-byte records. Both own slot 7;
    // only the second attachment receives the retained controller value.
    put(0x54, 0x80);
    put(0x90, 2);
    put(0x9c, 7);
    put(0xcc, 7);
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let row = map_material::LiveTextureRecord {
        offset: 0xb4,
        value: map_material::LiveTextureValue::Scroll([3, -4]),
    };
    let binding = map_material::binding_live(&bytes, &segment, &[], 7, &[row])?
        .ok_or_else(|| io::Error::other("retained scroll not bound"))?;
    assert_eq!(binding.scrolls.len(), 1);
    assert_eq!(binding.scrolls[0].index, 2);
    assert_eq!(binding.scrolls[0].offset, [3, -4]);
    // A mode-2 attachment still binds with its retained counters. The draw
    // camera updates those counters immediately before SetTag copies texels.
    let mut camera_bytes = bytes.clone();
    camera_bytes[0xe8..0xec].copy_from_slice(&2u32.to_le_bytes());
    let camera_segment = Segment {
        data: &camera_bytes,
        ..segment
    };
    let camera = map_material::binding_live(&camera_bytes, &camera_segment, &[], 7, &[row])?
        .ok_or_else(|| io::Error::other("camera scroll not bound"))?;
    assert_eq!(camera.scrolls[0].record.mode, 2);
    assert_eq!(camera.scrolls[0].offset, [3, -4]);
    Ok(())
}

#[test]
#[ignore = "read-only USA map material census; requires game source"]
fn map_material_corpus_census() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        texture_order,
        vfs::{Address, Vfs},
    };
    use std::collections::BTreeMap;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("game path missing"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut types = BTreeMap::<i16, usize>::new();
    let mut modes = BTreeMap::<u8, usize>::new();
    let mut maps = 0;
    for map in 0..1000 {
        let address: Address = format!("{}/4~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let Ok(saf) = vfs.read(&address) else {
            continue;
        };
        let Ok(Some(animation)) = fas::parse(&saf, 65536, fas::Limits::default()) else {
            continue;
        };
        maps += 1;
        let mut map_types = BTreeMap::<i16, usize>::new();
        for track in &animation.tracks {
            let name = String::from_utf8_lossy(track.name_bytes());
            let clock = map_pose::MapTrackClock::for_name(&name);
            if clock == map_pose::MapTrackClock::Halted
                || (clock == map_pose::MapTrackClock::MapAnimation && track.script_only())
            {
                continue;
            }
            let ids: Vec<_> = track.channels.iter().map(|c| c.type_id).collect();
            if (ids.iter().any(|id| (0..=2).contains(id))
                && ids.iter().any(|id| matches!(id, 10 | 11)))
                || (ids.iter().any(|id| (3..=6).contains(id))
                    && ids.iter().any(|id| matches!(id, 12 | 13)))
            {
                println!("MIXED map{map} track{name} ids{ids:?}");
            }
            for channel in &track.channels {
                *types.entry(channel.type_id).or_default() += 1;
                *map_types.entry(channel.type_id).or_default() += 1;
                if (33..=36).contains(&channel.type_id) || (76..=78).contains(&channel.type_id) {
                    println!("MATERIAL map{map} track{name} type{}", channel.type_id);
                }
            }
        }
        println!("MAP {map} live_channel_types={map_types:?}");
        let address: Address = format!("{}/3~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let bytes = vfs.read(&address)?;
        for segment in chain::segments(&bytes, 65536)?
            .iter()
            .filter(|s| s.magic == *b"FPS\0")
        {
            for scroll in texture_order::scroll_records(segment, 65536)? {
                *modes.entry(scroll.mode).or_default() += 1;
                if scroll.mode != 0 {
                    println!("SCROLL map{map} segment{} record{scroll:?}", segment.offset);
                }
            }
        }
    }
    println!("CENSUS parsed_maps={maps} live_channel_types={types:?} scroll_modes={modes:?}");
    assert!(maps > 0);
    Ok(())
}

#[test]
fn the_only_map_camera_scroller_has_no_saf_controller_destination() -> io::Result<()> {
    // SetTag0x0027FD70's mode2 branch is camera driven independently of SAF.
    // Census finds exactly one authored map instance, map311's slot0.
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, texture, texture_order,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"517/3~0".parse().map_err(io::Error::other)?)?;
    let saf = vfs.read(&"517/4~0".parse().map_err(io::Error::other)?)?;
    let pose = map_pose::sample_map_pose(
        &bytes,
        Some(&saf),
        65536,
        fas::Limits::default(),
        12.0,
        Some(30.0),
    )?
    .ok_or_else(|| io::Error::other("map311 pose absent"))?;
    let segments = chain::segments(&bytes, 65536)?;
    let mut camera_nodes = 0;
    let mut camera_record = None;
    for tree_segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let Some(segment_index) = node.referenced_segment(&segments)? else {
                continue;
            };
            let segment = &segments[segment_index];
            if segment.magic != *b"FPS\0" {
                continue;
            }
            if texture_order::scroll_records(segment, 65536)?
                .iter()
                .any(|s| s.mode == 2)
            {
                camera_nodes += 1;
                let record = texture_order::scroll_records(segment, 65536)?
                    .into_iter()
                    .find(|record| record.mode == 2)
                    .ok_or_else(|| io::Error::other("mode2 record vanished"))?;
                camera_record = Some((segment_index, record));
                let tracks: Vec<_> = pose
                    .rows
                    .iter()
                    .filter(|row| row.node == Some(index))
                    .collect();
                println!(
                    "map311 camera-scroll node{index} name{:?} tracks{tracks:?}",
                    node.name.map(String::from_utf8_lossy)
                );
                assert!(
                    !pose
                        .pose
                        .texture_writes()
                        .iter()
                        .any(|write| write.node == index),
                    "camera-driven scroller is also an actual SAF material destination"
                );
            }
        }
    }
    assert_eq!(camera_nodes, 1);
    let prepared = lycoris_render::scene::build_package(
        &bytes,
        &segments,
        &lycoris_render::scene::BuildOptions::default(),
    )?;
    let draws: Vec<_> = prepared
        .list
        .items
        .iter()
        .filter(|item| item.node_index == 42 && item.textured)
        .map(|item| {
            (
                item.record_index,
                item.texture.map(|texture| texture.reference),
            )
        })
        .collect();
    assert_eq!(draws, [(0, Some([0, 0]))]);
    let (segment_index, record) =
        camera_record.ok_or_else(|| io::Error::other("camera scroll record absent"))?;
    assert_eq!(
        (record.slot, record.window, record.mode, record.rate()),
        (0, [0, 0, 64, 64], 2, 1.0)
    );
    let segment = &segments[segment_index];
    let entries = texture::entries(&bytes, segment, 65536)?;
    let live = [map_material::LiveTextureRecord {
        offset: record.offset,
        value: map_material::LiveTextureValue::Scroll([0; 2]),
    }];
    let binding = map_material::binding_live(&bytes, segment, &entries, 0, &live)?
        .ok_or_else(|| io::Error::other("map311 camera scroll material not bound"))?;
    let source = texture::by_id(&entries, 0)?.decode_rgba(
        &bytes,
        0,
        64 * 1024 * 1024,
        16 * 1024 * 1024,
        4 * 1024 * 1024,
    )?;
    println!(
        "map311 camera-scroll texture dimensions={:?}",
        source.dimensions
    );
    let mut first = binding.scrolls[0];
    first.camera_counters([0.0, 1.0, 0.0], [1.0, 0.0, 0.0])?;
    let mut second = binding.scrolls[0];
    second.camera_counters([0.0, 1.0, 0.0], [0.0, 0.0, 1.0])?;
    assert_ne!(first.offset, second.offset);
    let mut first_image = source.clone();
    let mut second_image = source;
    map_material::scroll_image(&mut first_image, &first)?;
    map_material::scroll_image(&mut second_image, &second)?;
    assert_ne!(first_image.pixels, second_image.pixels);
    Ok(())
}

#[test]
#[ignore = "read-only UV modifier binding audit"]
fn uv_modifier_binding_audit() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::{Address, Vfs},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("game path missing"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    for map in [45, 250, 257, 284, 285, 286, 287, 441, 697, 762] {
        let scene: Address = format!("{}/3~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let animation: Address = format!("{}/4~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let bytes = vfs.read(&scene)?;
        let saf = vfs.read(&animation)?;
        let pose = map_pose::sample_map_pose(
            &bytes,
            Some(&saf),
            65536,
            fas::Limits::default(),
            12.0,
            Some(30.0),
        )?
        .ok_or_else(|| io::Error::other("pose absent"))?;
        let segments = chain::segments(&bytes, 65536)?;
        let tree_segment = segments
            .iter()
            .find(|s| s.offset == pose.tree_offset)
            .ok_or_else(|| io::Error::other("tree absent"))?;
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        let hierarchy = tree.hierarchy()?;
        for row in pose
            .rows
            .iter()
            .filter(|row| row.channel_types.contains(&67))
        {
            println!("UV67 map{map} row{row:?}");
            if let Some(node) = row.node {
                let mesh = tree.nodes[node]
                    .referenced_segment(&segments)?
                    .ok_or_else(|| io::Error::other("UV67 parent FPS absent"))?;
                let mut prepared = lycoris_formats::model::prepare(
                    &segments[mesh],
                    lycoris_formats::fps::POSITION_DIVISOR,
                    lycoris_formats::fps::Record::polygon_vif_profile(),
                    lycoris_formats::model::Limits {
                        records: 65536,
                        vertices: 65536,
                        triangles: 65536,
                    },
                )?;
                lycoris_render::uv_modifier::apply(
                    &tree,
                    &hierarchy,
                    &segments,
                    node,
                    &pose.pose,
                    &segments[mesh],
                    &mut prepared,
                )?;
                println!(
                    "UVAPPLY map{map} node{node} records{}",
                    prepared.meshes.len()
                );
                for (child, candidate) in tree
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| hierarchy.parents[*i] == Some(node))
                {
                    println!(
                        " child{child} kind{:x} name{:?}",
                        candidate.node_type(),
                        candidate.name.map(String::from_utf8_lossy)
                    );
                    if let Some(si) = candidate.referenced_segment(&segments)? {
                        println!(
                            " segment{} tag{:?} payload{:?}",
                            segments[si].offset,
                            segments[si].magic,
                            &segments[si].payload()[..segments[si].payload().len().min(64)]
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn authored_map_uv_modifier_changes_selected_vertex_uvs_on_the_live_pose() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas, fps, model,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"251/3~0".parse().map_err(io::Error::other)?)?;
    let saf = vfs.read(&"251/4~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let mut frames = Vec::new();
    for frame in [0., 30.] {
        let pose = map_pose::sample_map_pose(
            &bytes,
            Some(&saf),
            65536,
            fas::Limits::default(),
            12.,
            Some(frame),
        )?
        .ok_or_else(|| io::Error::other("pose absent"))?;
        let tree_segment = segments
            .iter()
            .find(|s| s.offset == pose.tree_offset)
            .ok_or_else(|| io::Error::other("tree absent"))?;
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        let hierarchy = tree.hierarchy()?;
        let node = pose
            .rows
            .iter()
            .find(|row| row.channel_types.contains(&67))
            .and_then(|row| row.node)
            .ok_or_else(|| io::Error::other("UV node absent"))?;
        let mesh = tree.nodes[node]
            .referenced_segment(&segments)?
            .ok_or_else(|| io::Error::other("FPS absent"))?;
        let mut prepared = model::prepare(
            &segments[mesh],
            fps::POSITION_DIVISOR,
            fps::Record::polygon_vif_profile(),
            model::Limits {
                records: 65536,
                vertices: 65536,
                triangles: 65536,
            },
        )?;
        lycoris_render::uv_modifier::apply(
            &tree,
            &hierarchy,
            &segments,
            node,
            &pose.pose,
            &segments[mesh],
            &mut prepared,
        )?;
        let uvs: Vec<_> = prepared
            .meshes
            .iter()
            .flat_map(|mesh| mesh.geometry.uvs.as_deref().unwrap_or(&[]).iter().copied())
            .collect();
        println!(
            "UV67 map45 frame{frame} shift{:?} vertices{} first{:?}",
            pose.pose.node(node).uv_modifier,
            uvs.len(),
            uvs.first()
        );
        assert!(!uvs.is_empty());
        frames.push(uvs);
    }
    assert_ne!(frames[0], frames[1]);
    assert!(
        frames
            .iter()
            .flatten()
            .flatten()
            .all(|v| (*v * 4096.).fract() == 0.)
    );
    Ok(())
}

#[test]
#[ignore = "read-only real map FISA binding/decode audit"]
fn all_censused_map_order_destinations_decode_the_selected_fis() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, texture,
        vfs::{Address, Vfs},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("game path missing"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut decoded = 0;
    // Named fixtures are every map with live33/36 from material-census.log.
    for map in [
        45, 46, 47, 138, 166, 167, 220, 221, 223, 229, 250, 254, 259, 508, 680, 782, 987,
    ] {
        let scene: Address = format!("{}/3~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let animation: Address = format!("{}/4~0", map + 206)
            .parse()
            .map_err(io::Error::other)?;
        let bytes = vfs.read(&scene)?;
        let saf = vfs.read(&animation)?;
        let segments = chain::segments(&bytes, 65536)?;
        for frame in [0., 30.] {
            let pose = map_pose::sample_map_pose(
                &bytes,
                Some(&saf),
                65536,
                fas::Limits::default(),
                frame as f64,
                Some(frame),
            )?
            .ok_or_else(|| io::Error::other("pose absent"))?;
            let tree_segment = segments
                .iter()
                .find(|s| s.offset == pose.tree_offset)
                .ok_or_else(|| io::Error::other("tree absent"))?;
            let tree = ssf::parse(tree_segment, 65536, 65536)?;
            for row in pose.rows.iter().filter(|row| {
                row.frame.is_some() && row.channel_types.iter().any(|id| (33..=36).contains(id))
            }) {
                let Some(node) = row.node else {
                    continue;
                };
                let Some(mesh) = tree.nodes[node].referenced_segment(&segments)? else {
                    continue;
                };
                let segment = &segments[mesh];
                let entries = texture::entries(&bytes, segment, 65536)?;
                let mut matched = false;
                for entry in &entries {
                    if let Some(payload) = map_material::binding(
                        &bytes,
                        segment,
                        &entries,
                        node,
                        entry.id as u32,
                        pose.pose.texture_writes(),
                    )?
                    .and_then(|binding| binding.texture)
                    {
                        let selected = texture::Entry {
                            package_offset: entry.package_offset,
                            id: entry.id,
                            kind: 4,
                            raw: entry.raw,
                            image: texture::ImageReference::ClutHeader {
                                package_offset: payload,
                            },
                        };
                        let image = selected.decode_with_options(
                            &bytes,
                            0,
                            texture::DecodeOptions {
                                max_image_bytes: 64 * 1024 * 1024,
                                max_pixels: 16 * 1024 * 1024,
                                max_vram_bytes: 4 * 1024 * 1024,
                                texa: Some(lycoris_formats::gs::Texa::initial_camera_profile()),
                            },
                        )?;
                        println!(
                            "ORDER map{map} node{node} frame{frame} slot{} payload{payload} dimensions{:?}",
                            entry.id, image.dimensions
                        );
                        decoded += 1;
                        matched = true;
                    }
                }
                if !matched {
                    let orders = lycoris_formats::texture_order::order_records(segment, 65536)?;
                    println!(
                        "ORDER_NULL map{map} node{node} frame{frame} attachments{orders:?} writes{:?}",
                        pose.pose
                            .texture_writes()
                            .iter()
                            .filter(|write| write.node == node)
                            .collect::<Vec<_>>()
                    );
                    for entry in &entries {
                        println!(
                            " ENTRY id{} kind{} image{:?} name{:?}",
                            entry.id,
                            entry.kind,
                            entry.image,
                            map_material::texture_name(&bytes, entry)
                        );
                    }
                    for order in orders {
                        let entry = texture::by_id(&entries, order.slot as u32)?;
                        let linked = match entry.image {
                            texture::ImageReference::ClutHeader { package_offset }
                                if entry.kind != 0 =>
                            {
                                Some(package_offset)
                            }
                            _ => None,
                        };
                        assert!(
                            lycoris_formats::texture_order::find_attachment(
                                &bytes,
                                entry.package_offset,
                                linked,
                                entry.kind == 0,
                                65536,
                                65536
                            )?
                            .is_none(),
                            "unexplained live order destination did not bind"
                        );
                    }
                }
            }
        }
    }
    println!("ORDER decoded={decoded}");
    assert!(decoded > 0);
    Ok(())
}

#[test]
fn direct_palette_binding_uses_name_variant_first_attachment_and_last_write() -> io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        texture::{Entry, ImageReference},
    };
    use lycoris_render::pose::PaletteWrite;
    let mut bytes = vec![0u8; 0x300];
    bytes[..4].copy_from_slice(b"FPS\0");
    let word = |bytes: &mut [u8], at: usize, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    // Offsets below are payload-relative, so add the 16-byte segment header.
    word(&mut bytes, 0x10 + 0x4c, 0x80);
    word(&mut bytes, 0x10 + 0x80, 2);
    for (index, at) in [0x94usize, 0xb4].into_iter().enumerate() {
        word(&mut bytes, at + 8, index as u32);
        word(&mut bytes, at + 0x0c, 0.1f32.to_bits());
        bytes[at + 0x10..at + 0x12].copy_from_slice(&7u16.to_le_bytes());
        bytes[at + 0x12..at + 0x14].copy_from_slice(&1u16.to_le_bytes());
        bytes[at + 0x14..at + 0x16].copy_from_slice(&1u16.to_le_bytes());
        bytes[at + 0x16..at + 0x18].copy_from_slice(&3u16.to_le_bytes());
        word(&mut bytes, at + 0x18, 0x100);
        word(&mut bytes, at + 0x1c, 0x20);
    }
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let entries = [Entry {
        package_offset: 0,
        id: 7,
        kind: 1,
        raw: &[],
        image: ImageReference::Named([12, 34]),
    }];
    let mut write = PaletteWrite {
        track: 0,
        channel: 0,
        node: 5,
        name: [12, 34],
        variant: 3,
        value: 0.25,
    };
    assert!(map_material::palette_records(&bytes, &segment, &entries, 6, &[write])?.is_empty());
    write.name[0] = 13;
    assert!(map_material::palette_records(&bytes, &segment, &entries, 5, &[write])?.is_empty());
    write.name[0] = 12;
    write.variant = 4;
    assert!(map_material::palette_records(&bytes, &segment, &entries, 5, &[write])?.is_empty());
    write.variant = 3;
    let mut later = write;
    later.value = 0.0;
    let resolved = map_material::palette_records(&bytes, &segment, &entries, 5, &[write, later])?;
    assert_eq!(resolved.len(), 1, "first attached matching record wins");
    assert_eq!(resolved[0].offset, 0x84);
    assert_eq!(resolved[0].value(), 0.0, "explicit later zero must persist");
    Ok(())
}

#[test]
fn usa_ridley_palette_record_direct_binding_changes_actual_clut_bytes() -> io::Result<()> {
    use lycoris_formats::{
        chain, palette_morph,
        source::{DEFAULT_READ_LIMIT, open_source},
        texture,
        vfs::Vfs,
    };
    use lycoris_render::pose::PaletteWrite;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"1209#0.7/1~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FPS\0")
        .ok_or_else(|| io::Error::other("Ridley FPS absent"))?;
    let records = palette_morph::records(segment, 4096)?;
    let blush = records
        .iter()
        .find(|record| record.word_08 == 1 && record.slot == 1)
        .ok_or_else(|| io::Error::other("Ridley blush record absent"))?;
    let entries = texture::entries(&bytes, segment, 65536)?;
    let entry = texture::by_id(&entries, blush.slot as u32)?;
    let name = map_material::texture_name(&bytes, entry)?;
    let writes = [PaletteWrite {
        track: 0,
        channel: 0,
        node: 17,
        name,
        variant: i32::from(blush.variant),
        value: 1.0,
    }];
    let selected = map_material::palette_records(&bytes, segment, &entries, 17, &writes)?;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].offset, blush.offset);
    let stored = vec![0u8; 1024];
    let (cold, _) = palette_morph::effective_clut(
        segment.payload(),
        &records,
        blush.slot,
        &stored,
        palette_morph::Limits::default(),
    )?;
    let (hot, _) = palette_morph::effective_clut_with_record_values(
        segment.payload(),
        &records,
        blush.slot,
        &stored,
        palette_morph::Limits::default(),
        &palette_morph::LiveParameters::default(),
        &selected,
    )?;
    assert_ne!(
        cold, hot,
        "selected +0x5C writes must change original-source CLUT bytes"
    );
    Ok(())
}
