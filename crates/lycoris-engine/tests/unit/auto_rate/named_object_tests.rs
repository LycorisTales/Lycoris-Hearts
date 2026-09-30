use super::*;

#[test]
fn clone_of_clone_retains_linked_order_and_visibility_replaces_first_match() {
    let mut rates = CharaAutoRate::default();
    rates.play_visibility(0, &[2, 4], 6.0, None, 0.0);
    rates.rebind_named_for_clone(&[(2, 9), (4, 9)]).unwrap();
    assert_eq!(
        rates
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [9, 9]
    );
    let mut second = rates.clone();
    second.rebind_named_for_clone(&[(9, 11)]).unwrap();
    assert_eq!(
        second
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [11, 11]
    );
    assert!(second.play_visibility(0, &[11], 4.0, None, 0.5));
    assert_eq!(
        second
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [11, 11]
    );
    let writes = second.run_named_writes(1.0);
    assert_eq!(
        writes
            .iter()
            .filter_map(|write| match write {
                NamedRateWrite::Visibility { node, .. } => Some(*node),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [11, 11]
    );
    assert!(
        second
            .active_record_targets()
            .contains(&(11, VISIBILITY_KIND))
    );
}

#[test]
fn first_clone_uses_manager_append_order_not_renderer_cache_order() {
    let mut rates = CharaAutoRate::default();
    rates.play_colour_rate_nodes(&[2], 0, 0, 0.0, None, [1.0; 3]);
    rates.play_colour_rate_nodes(&[4], 0, 0, 4.0, Some([0.8; 3]), [0.1; 3]);
    rates.play_colour_rate_nodes(&[2], 0, 0, 4.0, Some([0.4; 3]), [0.2; 3]);
    assert_eq!(
        rates
            .named_rates()
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [2, 4]
    );
    assert_eq!(
        rates.active_record_targets(),
        [(4, COLOUR_RATE_KIND), (2, COLOUR_RATE_KIND)]
    );
    rates.rebind_named_for_clone(&[(2, 9), (4, 9)]).unwrap();
    let writes = rates.run_named_writes(1.0);
    let values = writes
        .iter()
        .filter_map(|write| match write {
            NamedRateWrite::Colour {
                node: 9,
                rgb: Some(value),
                ..
            } => Some(*value),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(values, [[0.8; 3], [0.4; 3]]);
    assert_eq!(rates.named_rate(9).unwrap().colour_rate(0), [0.4; 3]);
}

#[test]
fn new_colour_play_after_clone_replaces_first_record_and_appends() {
    let mut rates = CharaAutoRate::default();
    rates.play_colour_rate_nodes(&[2, 4], 0, 0, 4.0, Some([1.0; 3]), [0.2; 3]);
    rates.rebind_named_for_clone(&[(2, 9), (4, 9)]).unwrap();
    assert_eq!(
        rates
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [9, 9]
    );
    assert!(rates.play_colour_rate_nodes(&[9], 0, 0, 8.0, Some([1.0; 3]), [0.7; 3]));
    assert_eq!(
        rates
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [9, 9]
    );
    let writes = rates.run_named_writes(1.0);
    assert_eq!(
        writes
            .iter()
            .filter_map(|write| match write {
                NamedRateWrite::Colour { node, rgb, .. } if *node == 9 => *rgb,
                _ => None,
            })
            .collect::<Vec<_>>(),
        [[1.0; 3], [1.0; 3]]
    );
    let writes = rates.run_named_writes(1.0);
    let values = writes
        .iter()
        .filter_map(|write| match write {
            NamedRateWrite::Colour { node, rgb, .. } if *node == 9 => *rgb,
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(values.len(), 2);
    assert!(values[0][0] < values[1][0]);
    assert_eq!(rates.named_rate(9).unwrap().colour_rate(0), values[1]);
}

#[test]
fn clone_rebind_preserves_duplicate_target_records_and_live_cache() {
    let mut rates = CharaAutoRate::default();
    rates.play_transparency_nodes(&[2, 4, 6], 0, 1, 4.0, None, 0.2);
    assert_eq!(rates.active_record_nodes(), [2, 4, 6]);
    rates
        .rebind_named_for_clone(&[(2, 9), (4, 9), (6, 8)])
        .unwrap();
    assert_eq!(
        rates
            .named_rates()
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [2, 4, 6]
    );
    assert!(
        rates
            .named_rates()
            .iter()
            .all(|row| !row.rates.transparency_is_working(1))
    );
    assert_eq!(
        rates
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [9, 9, 8]
    );
    assert!(rates.named_transparency_is_working());
    let writes = rates.run_named_writes(2.0);
    assert_eq!(
        writes
            .iter()
            .map(|event| match event {
                NamedRateWrite::Colour { node, .. } => *node,
                _ => unreachable!(),
            })
            .collect::<Vec<_>>(),
        [9, 9, 8]
    );
    assert_eq!(rates.named_rate(9).unwrap().transparency(1), 1.0);
    let writes = rates.run_named_writes(1.0);
    assert_eq!(writes.len(), 3);
    assert!(rates.named_rate(9).unwrap().transparency(1) < 1.0);
    let mut copy = rates.clone();
    copy.stop_transparency(Some(1));
    assert!(!copy.named_transparency_is_working());
    assert!(rates.named_transparency_is_working());
}

#[test]
fn named_overlap_replaces_only_the_selected_renderer_object() {
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_colour_rate_nodes(&[2, 4], 0, 0, 0.0, None, [0.5; 3]));
    assert!(rates.play_colour_rate_nodes(&[4], 0, 0, 12.0, None, [0.2; 3]));
    assert_eq!(rates.named_rate(2).unwrap().colour_rate(0), [0.5; 3]);
    assert_eq!(rates.named_rate(4).unwrap().colour_rate(0), [0.5; 3]);
    assert!(!rates.named_rate(2).unwrap().colour_is_working(0));
    assert!(rates.named_rate(4).unwrap().colour_is_working(0));
    assert_eq!(rates.colour_rate(0), [1.0; 3]);
    rates.run(6.0);
    assert_eq!(rates.named_rate(4).unwrap().colour_rate(0), [0.5; 3]);
    rates.run(1.0);
    assert_eq!(rates.named_rate(2).unwrap().colour_rate(0), [0.5; 3]);
    let changing = rates.named_rate(4).unwrap().colour_rate(0);
    assert!(changing[0] < 0.5 && changing[0] > 0.2);
    rates.stop_colour_rate(Some(0));
    assert!(!rates.named_colour_is_working());
}

#[test]
fn rgba_lanes_and_palette_are_independent_per_node_and_clone() {
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_palette_morph_nodes(&[1, 3], 0, 7, 0.0, None, 0.8));
    assert!(rates.play_transparency_nodes(&[3], 0, 0, 10.0, None, 0.0));
    assert!(rates.play_colour_rate_nodes(&[3], 0, 0, 10.0, None, [0.1; 3]));
    assert_eq!(rates.named_rate(1).unwrap().value(7), 0.8);
    assert_eq!(rates.named_rate(3).unwrap().value(7), 0.8);
    assert_eq!(rates.named_rate(1).unwrap().transparency(0), 1.0);
    assert!(rates.named_transparency_is_working());
    let saved = rates.clone();
    rates.run(4.0);
    assert_ne!(rates, saved);
    rates = saved;
    assert_eq!(rates.named_rate(3).unwrap().transparency(0), 1.0);
    assert!(rates.named_rate(3).unwrap().transparency_is_working(0));
    rates.clear_node_visibilities();
    assert!(rates.named_rates().is_empty());
}

#[test]
fn keep_running_and_stopped_rows_read_the_latest_shared_slot() {
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_colour_rate_nodes(&[3], 0, 0, 8.0, None, [0.2; 3]));
    rates.sync_node_colour_value(3, 0, [0.4, 0.5, 0.6, 0.7]);
    assert!(!rates.play_colour_rate_nodes(&[3], COLOUR_FLAG_KEEP_RUNNING, 0, 1.0, None, [0.9; 3]));
    assert_eq!(rates.named_rate(3).unwrap().colour_rate(0), [0.4, 0.5, 0.6]);
    assert!(rates.named_rate(3).unwrap().colour_is_working(0));
    rates.stop_colour_rate(Some(0));
    rates.sync_node_colour_value(3, 0, [0.3, 0.4, 0.5, 0.6]);
    assert!(rates.play_colour_rate_nodes(&[3], 0, 0, 5.0, None, [0.8; 3]));
    assert_eq!(rates.named_rate(3).unwrap().colour_rate(0), [0.3, 0.4, 0.5]);
    assert_eq!(rates.named_rate(3).unwrap().transparency(0), 0.6);
}

#[test]
fn refreshing_shared_slot_tracks_later_saf_write_and_keeps_pending_curve() {
    let mut rates = CharaAutoRate::default();
    rates.play_colour_rate_nodes(&[7], 0, 0, 8.0, None, [0.2; 3]);
    assert!(rates.named_rate(7).unwrap().colour_is_working(0));
    rates.sync_node_colour_value(7, 0, [0.4, 0.5, 0.6, 0.7]);
    assert_eq!(rates.named_rate(7).unwrap().colour_rate(0), [0.4, 0.5, 0.6]);
    assert_eq!(rates.named_rate(7).unwrap().transparency(0), 0.7);
    assert!(rates.named_rate(7).unwrap().colour_is_working(0));
    rates.run(1.0);
    assert_ne!(rates.named_rate(7).unwrap().colour_rate(0), [0.4, 0.5, 0.6]);
}

#[test]
fn attached_model_extra_product_excludes_shared_saf_slot_zero() {
    let mut rates = CharaAutoRate::default();
    rates.seed_node_colour_if_absent(7, 0, [0.2, 0.3, 0.4, 0.6]);
    rates.play_colour_rate_nodes(&[7], 0, 1, 0.0, None, [0.5, 0.25, 0.75]);
    rates.play_transparency_nodes(&[7], 0, 2, 0.0, None, 0.5);
    assert_eq!(
        rates.named_rate(7).unwrap().programmable_extra_rate(),
        [0.5, 0.25, 0.75, 0.5]
    );
    assert_eq!(rates.named_rate(7).unwrap().colour_rate_product()[0], 0.1);
    assert_eq!(rates.programmable_extra_rate(), [1.0; 4]);
}

#[test]
fn first_use_colour_seed_preserves_saf_quad_and_existing_auto_rate_row() {
    let mut rates = CharaAutoRate::default();
    rates.seed_node_colour_if_absent(7, 0, [0.2, 0.3, 0.4, 0.6]);
    assert_eq!(rates.named_rate(7).unwrap().colour_rate(0), [0.2, 0.3, 0.4]);
    assert_eq!(rates.named_rate(7).unwrap().transparency(0), 0.6);
    assert_eq!(rates.colour_rate(0), [1.0; 3]);
    rates.play_colour_rate_nodes(&[7], 0, 0, 0.0, None, [0.8; 3]);
    rates.seed_node_colour_if_absent(7, 0, [0.9; 4]);
    assert_eq!(rates.named_rate(7).unwrap().colour_rate(0), [0.8; 3]);
    assert_eq!(rates.named_rate(7).unwrap().transparency(0), 0.6);
}

#[test]
fn unnamed_model_selection_and_later_named_play_share_the_same_slot() {
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_transparency_nodes(&[0, 1], 0, 1, 0.0, None, 0.7));
    assert!(rates.play_transparency_nodes(&[1], 0, 1, 0.0, None, 0.1));
    assert_eq!(rates.named_rate(0).unwrap().transparency(1), 0.7);
    assert_eq!(rates.named_rate(1).unwrap().transparency(1), 0.1);
    assert_eq!(rates.transparency(1), 1.0);
    assert_eq!(
        rates
            .named_rates()
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [0, 1]
    );
}
