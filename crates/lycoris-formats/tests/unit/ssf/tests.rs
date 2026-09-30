use super::*;

fn node(data: &[u8]) -> Node<'_> {
    Node {
        offset: 0,
        data,
        name: None,
    }
}

#[test]
fn node_attribute_bit_two_suppresses_tree_fog() -> io::Result<()> {
    let mut data = [0u8; 0x90];
    assert!(!node(&data).suppresses_tree_fog()?);
    data[0x1c..0x20].copy_from_slice(&SUPPRESS_TREE_FOG.to_le_bytes());
    assert!(node(&data).suppresses_tree_fog()?);
    data[0x1c..0x20].copy_from_slice(&0x100u32.to_le_bytes());
    assert!(!node(&data).suppresses_tree_fog()?);
    Ok(())
}
