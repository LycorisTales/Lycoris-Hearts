use lycoris_formats::rta;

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
