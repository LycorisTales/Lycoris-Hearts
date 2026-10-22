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
