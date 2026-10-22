use super::*;

#[test]
fn scale_clone_aliases_keep_append_order_and_checkpoint_identity() {
    let mut rates = CharaAutoRate::default();
    for node in [2, 4] {
        rates.sync_node_scale_value(node, [1.0; 3]);
    }
    assert!(rates.play_scale_nodes(&[2, 4], 0, 4.0, None, [3.0; 3]));
    rates.rebind_named_for_clone(&[(2, 9), (4, 9)]).unwrap();
    assert_eq!(
        rates.active_record_targets(),
        [(9, SCALE_KIND), (9, SCALE_KIND)]
    );
    assert!(rates.scale_is_working());
    let saved = rates.clone();
    let mut before = Vec::new();
    rates.fold_named_digest(|word| before.push(word));
    let first = rates.run_named_writes(1.0);
    assert_eq!(
        first,
        [
            NamedRateWrite::Scale {
                node: 9,
                value: [1.0; 3]
            },
            NamedRateWrite::Scale {
                node: 9,
                value: [1.0; 3]
            },
        ]
    );
    let mut after = Vec::new();
    rates.fold_named_digest(|word| after.push(word));
    assert_ne!(
        before, after,
        "timer words enter the digest before visible scale moves"
    );
    rates = saved;
    let mut restored = Vec::new();
    rates.fold_named_digest(|word| restored.push(word));
    assert_eq!(before, restored);
    assert_eq!(rates.run_named_writes(1.0), first);
    // A replacement removes the first same-key active record only.
    rates.sync_node_scale_value(9, [1.0; 3]);
    assert!(rates.play_scale_nodes(&[9], 0, 4.0, None, [5.0; 3]));
    assert_eq!(
        rates.active_record_targets(),
        [(9, SCALE_KIND), (9, SCALE_KIND)]
    );
    rates.stop_visibility();
    assert_eq!(
        rates.active_record_targets(),
        [(9, SCALE_KIND), (9, SCALE_KIND)]
    );
    rates.stop_scale();
    assert!(rates.active_record_targets().is_empty());
}
