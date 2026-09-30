use lycoris_formats::{chain, rta};

struct Fixture {
    nodes: Vec<[u8; 0x20]>,
    names: Vec<[u8; 20]>,
    volumes: Vec<[u8; 0x20]>,
    trailing: Vec<u8>,
}

impl Fixture {
    fn bytes(&self) -> Vec<u8> {
        let name_offset = 0x30 + self.nodes.len() * 0x20;
        let volume_offset = name_offset + self.names.len() * 20;
        let mut bytes = vec![0u8; 0x30];
        bytes[0] = 2;
        bytes[1] = 1;
        bytes[2..4].copy_from_slice(&(self.nodes.len() as i16).to_le_bytes());
        bytes[4..8].copy_from_slice(&(self.volumes.len() as u32).to_le_bytes());
        bytes[8..12].copy_from_slice(&(name_offset as u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&(volume_offset as u32).to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&(-1f32).to_le_bytes());
        bytes[0x20..0x24].copy_from_slice(&2f32.to_le_bytes());
        for node in &self.nodes {
            bytes.extend_from_slice(node);
        }
        for name in &self.names {
            bytes.extend_from_slice(name);
        }
        for volume in &self.volumes {
            bytes.extend_from_slice(volume);
        }
        bytes.extend_from_slice(&self.trailing);
        bytes
    }
}

fn node(child: u32, flags: [u8; 4], name: i16, volume: i16) -> [u8; 0x20] {
    let mut bytes = [0u8; 0x20];
    bytes[..4].copy_from_slice(&child.to_le_bytes());
    bytes[4..8].copy_from_slice(&0xdead_beefu32.to_le_bytes());
    bytes[8..12].copy_from_slice(&flags);
    bytes[12..14].copy_from_slice(&name.to_le_bytes());
    bytes[14..16].copy_from_slice(&volume.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&3029.8f32.to_le_bytes());
    bytes
}

fn name(weight: f32, text: &[u8]) -> [u8; 20] {
    let mut bytes = [0u8; 20];
    bytes[..4].copy_from_slice(&weight.to_le_bytes());
    bytes[4..4 + text.len()].copy_from_slice(text);
    bytes
}

fn volume(tag: u8) -> [u8; 0x20] {
    let mut bytes = [0u8; 0x20];
    bytes[0..4].copy_from_slice(&5f32.to_le_bytes());
    bytes[0xc] = tag;
    bytes[0x1c..0x20].copy_from_slice(&1f32.to_le_bytes());
    bytes
}

fn tree() -> Fixture {
    Fixture {
        // Root, then two siblings; the second ends the child list.
        nodes: vec![
            node(0x50, [0x80, 0x40, 0x00, 0x77], 0, -1),
            node(0, [0x80, 0x01, 0x00, 0], 1, 0),
            node(0, [0x00, 0x00, 0x20, 0], 2, 1),
        ],
        names: vec![
            name(0.0, b"Root"),
            name(0.68, b"ADummy01"),
            name(2.85, b"EVA_chair03"),
        ],
        volumes: vec![volume(0x20), volume(0x31)],
        trailing: vec![0xcd; 8],
    }
}

#[test]
fn root_nodes_names_and_volumes_keep_unread_fields() -> std::io::Result<()> {
    let bytes = tree().bytes();
    let parsed = rta::parse(&bytes, 64, 64)?;
    assert_eq!((parsed.version, parsed.flags), (2, 1));
    assert!(!parsed.relocated());
    assert_eq!((parsed.node_count, parsed.volume_count), (3, 2));
    assert_eq!(parsed.aabb_min[0], -1.0);
    assert_eq!(parsed.aabb_max[0], 2.0);
    let root = parsed
        .nodes
        .first()
        .ok_or_else(|| std::io::Error::other("missing root"))?;
    // The runtime pointer slot and +0x0B are retained, not zeroed.
    assert_eq!(root.bound_object, 0xdead_beef);
    assert_eq!(root.reserved_b, 0x77);
    assert_eq!((root.broad_channel, root.volume_channel), (0x80, 0x40));
    assert_eq!(root.sphere[3], 3029.8);
    assert_eq!(parsed.children(0)?, vec![1, 2]);
    assert_eq!(parsed.children(1)?, Vec::<usize>::new());
    assert_eq!(parsed.name_of(2)?.text(), &b"EVA_chair03"[..]);
    assert_eq!(parsed.names.first().map(|name| name.weight), Some(0.0));
    assert_eq!(parsed.names.get(1).map(|name| name.weight), Some(0.68));
    let last = parsed
        .volumes
        .get(1)
        .ok_or_else(|| std::io::Error::other("missing volume"))?;
    assert_eq!((last.kind(), last.disabled(), last.last()), (1, true, true));
    assert_eq!(parsed.trailing, &[0xcd; 8][..]);
    Ok(())
}

#[test]
fn rejects_truncation_bad_counts_and_out_of_buffer_offsets() -> std::io::Result<()> {
    let bytes = tree().bytes();
    for end in 0..bytes.len() - 8 {
        let short = rta::parse(&bytes[..end], 64, 64);
        assert!(short.is_err(), "accepted {end} bytes");
        assert_eq!(
            short.err().map(|error| error.kind()),
            Some(std::io::ErrorKind::InvalidData)
        );
    }
    assert!(rta::parse(&bytes, 2, 64).is_err());
    assert!(rta::parse(&bytes, 64, 1).is_err());
    let mut negative = bytes.clone();
    negative[2..4].copy_from_slice(&(-1i16).to_le_bytes());
    assert!(rta::parse(&negative, 64, 64).is_err());
    let mut far_names = bytes.clone();
    far_names[8..12].copy_from_slice(&0x0010_0000u32.to_le_bytes());
    assert!(rta::parse(&far_names, 64, 64).is_err());
    let mut far_volumes = bytes.clone();
    far_volumes[12..16].copy_from_slice(&0xffff_fff0u32.to_le_bytes());
    assert!(rta::parse(&far_volumes, 64, 64).is_err());
    let mut bad_volume_index = bytes.clone();
    bad_volume_index[0x30 + 14..0x30 + 16].copy_from_slice(&9i16.to_le_bytes());
    assert!(rta::parse(&bad_volume_index, 64, 64).is_err());
    let mut bad_child = bytes.clone();
    bad_child[..4].copy_from_slice(&0x51u32.to_le_bytes());
    assert!(rta::parse(&bad_child, 64, 64)?.children(0).is_err());
    Ok(())
}

/// Map 754 is disc file 960: two DNAL grids in slot 3 and one RTA tree in slot 8.
#[test]
fn shipped_map_754_records_decode() -> std::io::Result<()> {
    use lycoris_formats::{chain, dnal, source, vfs::Vfs};
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        println!("skipped: set LYCORIS_GAME_SOURCE to a game folder or ISO to run this");
        return Ok(());
    };
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), source::DEFAULT_READ_LIMIT as usize);
    let scene = vfs.read(&"960/3~0".parse()?)?;
    let segments = chain::segments(&scene, 65536)?;
    let grids = segments
        .iter()
        .filter(|segment| segment.magic == dnal::MAGIC)
        .map(|segment| dnal::from_segment(segment, 4_000_000))
        .collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(grids.len(), 2);
    for grid in &grids {
        assert_eq!((grid.cell_x, grid.cell_z), (50, 50));
        assert_eq!(grid.sample_count(), (grid.stride * grid.rows) as usize);
    }
    let collision = vfs.read(&"960/8~0".parse()?)?;

    assert!(chain::segments(&collision, 65536).is_err());
    let tree = rta::from_collision_chain(&collision, 1024, 65536, 65536)?;
    assert_eq!(tree.version, 2);
    assert!(!tree.relocated());
    for index in 0..tree.nodes.len() {
        tree.children(index)?;
        tree.name_of(index)?;
    }
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn chain_walk_requires_the_rta_tag() -> std::io::Result<()> {
    let payload = tree().bytes();
    let mut package = Vec::new();
    for (magic, delta) in [(b"FSS\0", 16 + payload.len() as u32), (b"RTA\0", 0)] {
        package.extend_from_slice(magic);
        package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        package.extend_from_slice(&0u32.to_le_bytes());
        package.extend_from_slice(&delta.to_le_bytes());
        package.extend_from_slice(&payload);
    }
    let segments = chain::segments(&package, 8)?;
    assert_eq!(rta::from_chain(&segments, 64, 64)?.node_count, 3);
    let first = segments
        .first()
        .ok_or_else(|| std::io::Error::other("missing segment"))?;
    assert!(rta::from_chain(std::slice::from_ref(first), 64, 64).is_err());
    // The buffer walk finds the same tree without consulting either size word,
    // and refuses a chain whose links never reach an RTA tag.
    assert_eq!(
        rta::from_collision_chain(&package, 8, 64, 64)?.node_count,
        3
    );
    assert!(rta::from_collision_chain(&package, 1, 64, 64).is_err());
    let mut leading_only = package.clone();
    leading_only[12..16].copy_from_slice(&0u32.to_le_bytes());
    assert!(rta::from_collision_chain(&leading_only, 8, 64, 64).is_err());
    let mut short_link = package.clone();
    short_link[12..16].copy_from_slice(&8u32.to_le_bytes());
    assert!(rta::from_collision_chain(&short_link, 8, 64, 64).is_err());
    Ok(())
}
