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
