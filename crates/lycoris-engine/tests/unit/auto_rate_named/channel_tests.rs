use super::*;
fn node(
    name: &[u8],
    node_type: u8,
    parent: Option<u32>,
    class: AutoRateNodeClass,
) -> AutoRateModelNode {
    let mut bytes = [0; 16];
    bytes[..name.len()].copy_from_slice(name);
    AutoRateModelNode {
        name: bytes,
        class,
        node_type,
        category: 0,
        parent,
        children: Vec::new(),
    }
}

#[test]
fn root_noop_recurses_and_overlapping_selection_revisits_child() {
    let mut layout = AutoRateModelLayout {
        nodes: vec![
            node(b"body", 0, None, AutoRateNodeClass::Ignored),
            node(b"body_arm", 1, Some(0), AutoRateNodeClass::Renderer),
            node(b"engine", 10, None, AutoRateNodeClass::Renderer),
            node(
                b"other_bad",
                8,
                Some(0),
                AutoRateNodeClass::Unqualified {
                    category: 3,
                    node_type: 8,
                },
            ),
        ],
    };
    layout.nodes[0].children = vec![1, 3];
    let mut body = [0; 16];
    body[..4].copy_from_slice(b"body");
    assert_eq!(
        layout
            .select_for(body, 0, AutoRateChannel::ColorRate)
            .unwrap(),
        [1]
    );
    assert_eq!(
        layout.select_for(body, 0x0200_0000, AutoRateChannel::ColorRate),
        Err(AutoRateSelectionGap {
            ordinal: 3,
            category: 3,
            node_type: 8
        })
    );
    let mut engine = [0; 16];
    engine[..6].copy_from_slice(b"engine");
    assert_eq!(
        layout
            .select_for(engine, 0, AutoRateChannel::PaletteMorph)
            .unwrap(),
        []
    );
    assert_eq!(
        layout
            .select_for(engine, 0, AutoRateChannel::Transparent)
            .unwrap(),
        [2]
    );
    let mut safe = AutoRateModelLayout {
        nodes: layout.nodes[..3].to_vec(),
    };
    safe.nodes[0].children = vec![1];
    assert_eq!(
        safe.select_for(body, 0x0200_0000, AutoRateChannel::ColorRate)
            .unwrap(),
        [1, 1]
    );
}
