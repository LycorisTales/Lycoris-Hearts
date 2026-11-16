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
fn new_colour_play_after_clone_replaces_first_record_and_appends() {
    let mut rates = CharaAutoRate::default();
    rates.play_colour_rate_nodes(&[2, 4], 0x0e, 0, 4.0, Some([1.0; 3]), [0.2; 3]);
    rates.rebind_named_for_clone(&[(2, 9), (4, 9)]).unwrap();
    assert_eq!(
        rates
            .clone_records
            .iter()
            .map(|row| row.node)
            .collect::<Vec<_>>(),
        [9, 9]
    );
    assert!(rates.play_colour_rate_nodes(&[9], 0x0e, 0, 8.0, Some([1.0; 3]), [0.7; 3]));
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
fn a_clone_stops_records_played_without_the_copy_flag() {
    // The battle flash: index 1 up to white over five frames, flags 0xE.
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_colour_rate_nodes(&[18], 0x0e, 1, 5.0, None, [2.0; 3]));
    rates.run(1.0);
    rates.run(1.0);
    let mut clone = rates.clone();
    clone.retain_clone_copied_records();
    assert!(clone.active_record_targets().is_empty());
    assert!(!clone.named_colour_is_working());
    let held = clone.named_rate(18).unwrap().colour_rate(1);
    assert!(held[0] > 1.0 && held[0] < 2.0);
    // The portrait's full-colour play then holds.
    assert!(clone.play_colour_rate(0x0e, 1, 0.0, None, [1.0; 3]));
    for _ in 0..10 {
        clone.run(1.0);
    }
    assert_eq!(clone.named_rate(18).unwrap().colour_rate(1), [1.0; 3]);
    assert!(rates.named_colour_is_working());
}

#[test]
fn a_copied_record_follows_the_clone_until_an_object_wide_play_replaces_it() {
    let mut rates = CharaAutoRate::default();
    assert!(rates.play_colour_rate_nodes(&[18], 0x8e, 1, 5.0, None, [2.0; 3]));
    rates.run(1.0);
    rates.run(1.0);
    let mut clone = rates.clone();
    clone.retain_clone_copied_records();
    assert_eq!(clone.active_record_targets(), [(18, COLOUR_RATE_KIND)]);
    clone.rebind_named_for_clone(&[(18, 18)]).unwrap();
    assert!(clone.named_colour_is_working());
    // A keep-running play leaves the copied record and its object alone.
    assert!(!clone.play_colour_rate(COLOUR_FLAG_KEEP_RUNNING | 0x0e, 1, 0.0, None, [1.0; 3]));
    assert!(clone.named_colour_is_working());
    assert!(clone.named_rate(18).unwrap().colour_rate(1)[0] > 1.0);
    // Without it the play removes the record and sets the object.
    assert!(clone.play_colour_rate(0x0e, 1, 0.0, None, [1.0; 3]));
    assert!(!clone.named_colour_is_working());
    for _ in 0..10 {
        clone.run(1.0);
    }
    assert_eq!(clone.named_rate(18).unwrap().colour_rate(1), [1.0; 3]);
}

#[test]
fn an_object_wide_play_leaves_a_copied_record_whose_curve_bit_differs() {
    let mut rates = CharaAutoRate::default();
    // A Hermite record (flags bit 0) with the copy flag.
    assert!(rates.play_colour_rate_nodes(&[18], 0x8f, 1, 5.0, None, [2.0; 3]));
    let mut clone = rates.clone();
    clone.retain_clone_copied_records();
    clone.rebind_named_for_clone(&[(18, 18)]).unwrap();
    // A linear play compares a different curve bit, so the record runs on.
    assert!(clone.play_colour_rate(0x0e, 1, 0.0, None, [0.5; 3]));
    assert_eq!(clone.active_record_targets(), [(18, COLOUR_RATE_KIND)]);
    assert_eq!(clone.named_rate(18).unwrap().colour_rate(1), [0.5; 3]);
}
