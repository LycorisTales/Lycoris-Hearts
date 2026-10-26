use super::*;
fn n(name: &[u8], class: AutoRateNodeClass) -> AutoRateModelNode {
    let mut bytes = [0; 16];
    bytes[..name.len()].copy_from_slice(name);
    AutoRateModelNode {
        name: bytes,
        node_type: match class {
            AutoRateNodeClass::Unqualified { node_type, .. } => node_type,
            AutoRateNodeClass::Ignored => 7,
            AutoRateNodeClass::Renderer => 1,
        },
        class,
        category: 0,
        parent: None,
        children: Vec::new(),
    }
}
#[test]
fn prefix_inverse_empty_and_unqualified_selection() {
    let layout = AutoRateModelLayout {
        nodes: vec![
            n(b"arm_left", AutoRateNodeClass::Renderer),
            n(b"arm_right", AutoRateNodeClass::Renderer),
            n(b"hat", AutoRateNodeClass::Renderer),
            n(b"hidden", AutoRateNodeClass::Ignored),
            n(
                b"unbound",
                AutoRateNodeClass::Unqualified {
                    category: 3,
                    node_type: 8,
                },
            ),
        ],
    };
    let mut name = [0; 16];
    name[..3].copy_from_slice(b"arm");
    assert_eq!(layout.select(name, 0).unwrap(), [0, 1]);
    assert_eq!(
        layout.select(name, 0x0400_0000),
        Err(AutoRateSelectionGap {
            ordinal: 4,
            category: 3,
            node_type: 8
        })
    );
    assert_eq!(layout.select([0; 16], 0x0400_0000).unwrap(), []);
    assert_eq!(
        layout.select([0; 16], 0),
        Err(AutoRateSelectionGap {
            ordinal: 4,
            category: 3,
            node_type: 8
        })
    );
    let mut exact = [0; 16];
    exact[..3].copy_from_slice(b"hat");
    assert_eq!(layout.select(exact, 0).unwrap(), [2]);
}

/// One named FSS node record (header flags bit 0): the name at +0x90 and the
/// child array right after it, where GetChildArray (24D4D0) finds it.
fn fss_record(parent: i32, node_type: u8, name: &[u8], children: &[u32]) -> Vec<u8> {
    let size = 0xA0 + children.len() * 4;
    let mut node = vec![0u8; size];
    node[0..2].copy_from_slice(&(size as u16).to_le_bytes());
    node[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    node[4..8].copy_from_slice(&parent.to_le_bytes());
    node[12..14].copy_from_slice(&(children.len() as i16).to_le_bytes());
    node[15] = node_type;
    node[0x90..0x90 + name.len()].copy_from_slice(name);
    for (ordinal, child) in children.iter().enumerate() {
        let at = 0xA0 + ordinal * 4;
        node[at..at + 4].copy_from_slice(&child.to_le_bytes());
    }
    node
}

#[test]
fn a_child_list_that_disagrees_with_the_parent_words_is_walked_as_listed() -> io::Result<()> {
    // A modded tree (Remix): node 1 lists node 2, whose own parent word says
    // node 0. Node 0 also lists an index past the node array.
    let records = [
        fss_record(-1, 6, b"ROOT", &[1, 9]),
        fss_record(0, 1, b"MESH", &[2]),
        fss_record(0, 1, b"LIGHT", &[]),
    ];
    let body: usize = records.iter().map(Vec::len).sum();
    let length = 32 + body + 4;
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&((length - 16) as u32).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    // Opcode 2: the tree header, names on; opcode 3: the node records.
    package.extend_from_slice(&2u32.to_le_bytes());
    package.extend_from_slice(&1u32.to_le_bytes());
    package.extend_from_slice(&(records.len() as u32).to_le_bytes());
    package.extend_from_slice(&3u32.to_le_bytes());
    for record in &records {
        package.extend_from_slice(record);
    }
    // Opcode 1 ends the stream.
    package.extend_from_slice(&1u32.to_le_bytes());

    let layout = AutoRateModelLayout::from_package(&package)?;
    assert_eq!(layout.nodes[0].children, [1]);
    assert_eq!(layout.nodes[1].children, [2]);
    assert_eq!(layout.nodes[2].parent, Some(0));
    Ok(())
}
