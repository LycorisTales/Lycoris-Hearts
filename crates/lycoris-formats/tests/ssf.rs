use lycoris_formats::{chain::segments, ssf::parse};

#[test]
fn volume_shadow_extension_preserves_loader_fields_and_checks_bounds() -> std::io::Result<()> {
    let mut data = [0u8; 0xc0];
    data[15] = 1;
    data[0x1c] = 0x80;
    data[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    data[0x91..0x98].copy_from_slice(&[2, 3, 2, 255, 19, 51, 43]);
    data[0x98..0x9c].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    data[0xa0..0xa4].copy_from_slice(&(-1f32).to_le_bytes());
    data[0xb8..0xbc].copy_from_slice(&100f32.to_le_bytes());
    data[0xbc..0xc0].copy_from_slice(&0x7fc0_0042u32.to_le_bytes());
    fn node(data: &[u8]) -> lycoris_formats::ssf::Node<'_> {
        lycoris_formats::ssf::Node {
            offset: 0,
            data,
            name: None,
        }
    }
    let fields = node(&data)
        .volume_shadow_parameters()?
        .ok_or_else(|| std::io::Error::other("missing shadow fields"))?;
    assert_eq!(fields.caster_node, -1);
    assert!(fields.flag_91 && fields.height_fade_enabled);
    assert_eq!((fields.max_shadows, fields.projection_mode), (3, 2));
    assert_eq!(fields.colour_rgb, [19, 51, 43]);
    assert_eq!(fields.plane, [0., -1., 0., 0.]);
    assert_eq!(fields.colour_scale, 100.);
    assert_eq!(fields.parameter_98.to_bits(), 0x8000_0000);
    assert_eq!(fields.height_fade_scale.to_bits(), 0x7fc0_0042);
    for length in 0..data.len() {
        assert!(node(&data[..length]).volume_shadow_parameters().is_err());
    }
    data[0x1c] = 0;
    assert!(node(&data[..0x90]).volume_shadow_parameters()?.is_none());
    Ok(())
}
#[test]
fn attachment_and_transform_channels_preserve_authored_values() -> std::io::Result<()> {
    let mut raw = [0u8; 144];
    raw[0x34..0x38].copy_from_slice(&12.0f32.to_le_bytes());
    raw[0x64..0x68].copy_from_slice(&(-3.0f32).to_le_bytes());
    raw[0x24..0x28].copy_from_slice(&0x80000000u32.to_le_bytes());
    let node = lycoris_formats::ssf::Node {
        offset: 0,
        data: &raw,
        name: None,
    };
    assert_eq!(node.local_transform()?.position, [12.0, 0.0, 0.0]);
    assert_eq!(node.pivot_transform()?.position, [-3.0, 0.0, 0.0]);
    assert_eq!(node.local_transform()?.scale, [0.0; 3]);
    assert_eq!(node.local_transform()?.rotation[0].to_bits(), 0x80000000);
    let data = package(&1u32.to_le_bytes());
    let chain = segments(&data, 1)?;
    assert_eq!(node.referenced_segment(&chain)?, Some(0));
    assert!(!node.suppresses_spf_attach()?);
    raw[8..12].copy_from_slice(&17u32.to_le_bytes());
    raw[0x18] = 1;
    let node = lycoris_formats::ssf::Node {
        offset: 0,
        data: &raw,
        name: None,
    };
    assert_eq!(node.referenced_segment(&chain)?, None);
    assert!(node.suppresses_spf_attach()?);
    Ok(())
}
#[test]
fn parent_order_roots_cycles_and_invalid_indices() -> std::io::Result<()> {
    use lycoris_formats::ssf::{Node, Tree};
    fn records(parents: &[i32]) -> Vec<[u8; 144]> {
        parents
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut data = [0; 144];
                data[4..8].copy_from_slice(&p.to_le_bytes());
                if *p == i as i32 {
                    data[14] = 3;
                }
                data
            })
            .collect()
    }
    for (parents, valid) in [
        (vec![2, 0, 2, -1], true),
        (vec![1, 0], false),
        (vec![9], false),
    ] {
        let data = records(&parents);
        let tree = Tree {
            flags: 0,
            commands: vec![],
            nodes: data
                .iter()
                .map(|data| Node {
                    offset: 0,
                    data,
                    name: None,
                })
                .collect(),
        };
        let result = tree.hierarchy();
        assert_eq!(result.is_ok(), valid);
        if let Ok(graph) = result {
            assert_eq!(graph.order, [2, 0, 1, 3]);
            assert_eq!(graph.parents[2], None);
        }
    }
    Ok(())
}
fn package(payload: &[u8]) -> Vec<u8> {
    let mut b = b"FSS\0".to_vec();
    b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(payload);
    b
}
#[test]
fn preserves_node_and_unknown_commands_and_rejects_truncation() -> std::io::Result<()> {
    let mut payload = Vec::new();
    for word in [99u32, 2, 1, 1, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    let mut node = [0u8; 160];
    node[..2].copy_from_slice(&160u16.to_le_bytes());
    node[2..4].copy_from_slice(&144u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[15] = 10;
    node[144..148].copy_from_slice(b"dust");
    payload.extend_from_slice(&node);
    payload.extend_from_slice(&1u32.to_le_bytes());
    let bytes = package(&payload);
    let list = segments(&bytes, 1)?;
    let tree = parse(&list[0], 1, 10)?;
    assert_eq!(tree.commands[0].opcode, 99);
    assert_eq!(tree.nodes[0].parent()?, -1);
    assert_eq!(tree.nodes[0].node_type(), 10);
    assert_eq!(tree.nodes[0].floats::<3>(0x44)?, [0.0; 3]);
    assert_eq!(tree.nodes[0].name.map(|n| &n[..4]), Some(&b"dust"[..]));
    assert!(parse(&list[0], 0, 10).is_err());
    let short = package(&payload[..payload.len() - 4]);
    let list = segments(&short, 1)?;
    assert!(parse(&list[0], 1, 10).is_err());
    Ok(())
}
