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
fn category_three_type_zero_root_recurses_but_ordinary_type_zero_is_null() {
    let mut layout = AutoRateModelLayout {
        nodes: vec![
            node(b"null", 0, None, AutoRateNodeClass::Ignored),
            node(b"null_child", 1, Some(0), AutoRateNodeClass::Renderer),
            node(b"root", 0, None, AutoRateNodeClass::Ignored),
            node(b"root_b", 9, Some(2), AutoRateNodeClass::Ignored),
            node(b"root_a", 1, Some(2), AutoRateNodeClass::Renderer),
        ],
    };
    layout.nodes[0].children = vec![1];
    layout.nodes[2].category = 3;
    layout.nodes[2].children = vec![4, 3];
    let mut null = [0; 16];
    null[..4].copy_from_slice(b"null");
    assert_eq!(layout.select_visibility(null, 0x0200_0000).unwrap(), [1]);
    let mut root = [0; 16];
    root[..4].copy_from_slice(b"root");
    assert_eq!(
        layout.select_visibility(root, 0x0200_0000).unwrap(),
        [2, 4, 3, 3, 4]
    );
    assert_eq!(
        layout.select_visibility([0; 16], 0x0200_0000).unwrap(),
        [1, 2, 3, 4]
    );
    let mut category_one = layout.clone();
    category_one.nodes[3].category = 1;
    assert_eq!(
        category_one
            .select_visibility([0; 16], 0x0200_0000)
            .unwrap(),
        [1, 2, 4]
    );
    category_one.nodes[3].node_type = 4;
    assert_eq!(
        category_one.select_visibility(root, 0x0200_0000).unwrap(),
        [2, 4, 3, 4]
    );
    category_one.nodes[3].category = 0;
    category_one.nodes[3].node_type = 2;
    assert_eq!(
        category_one.select_visibility(root, 0x0200_0000).unwrap(),
        [2, 4, 3, 4]
    );
}
#[test]
fn scale_selects_type_nine_hierarchy_without_renderer_requirement() {
    let mut layout = AutoRateModelLayout {
        nodes: vec![
            node(b"root", 0, None, AutoRateNodeClass::Ignored),
            node(b"root_child", 9, Some(0), AutoRateNodeClass::Ignored),
            node(b"mesh", 1, Some(0), AutoRateNodeClass::Renderer),
        ],
    };
    layout.nodes[0].category = 3;
    layout.nodes[0].children = vec![2, 1];
    let mut root = [0; 16];
    root[..4].copy_from_slice(b"root");
    assert_eq!(
        layout
            .select_for(root, 0x0200_0000, AutoRateChannel::Scale)
            .unwrap(),
        [0, 2, 1, 1]
    );
    assert_eq!(
        layout
            .select_for(root, 0, AutoRateChannel::ColorRate)
            .unwrap(),
        []
    );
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
