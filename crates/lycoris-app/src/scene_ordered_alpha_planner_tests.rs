use super::*;

fn footprint(rect: [u32; 4], fba: bool) -> Footprint {
    Footprint { rect, fba }
}

#[test]
fn forty_four_then_forty_five_retains_every_input_and_resets_only_batch_slots() {
    let inputs: Vec<_> = (0..45)
        .map(|i| footprint([i, 0, 1, 1], i % 2 != 0))
        .collect();
    let plans = plan_batches([64, 64], 4, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!((plans[0].first, plans[0].footprints.len()), (0, 44));
    assert_eq!((plans[1].first, plans[1].footprints.len()), (44, 1));
    assert_eq!(plans[0].bases, (0..44).map(|i| i * 4).collect::<Vec<_>>());
    assert_eq!(plans[1].bases, [0]);
    assert_eq!(
        plans
            .iter()
            .flat_map(|p| p.footprints.iter().copied())
            .collect::<Vec<_>>(),
        inputs
    );
}

#[test]
fn exact_sixty_four_mib_fits_and_next_primitive_starts_fresh_batch() {
    let inputs = [
        footprint([0, 0, 1024, 1024], false),
        footprint([1024, 1024, 1, 1], true),
    ];
    let plans = plan_batches([2048, 2048], 4, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].source_bytes, SOURCE_BYTES);
    assert_eq!(plans[1].source_bytes, 64);
    assert_eq!(plans[1].first, 1);
    assert_eq!(plans[1].bases, [0]);
}

#[test]
fn late_oversized_input_returns_error_without_a_partial_plan() {
    let inputs = [
        footprint([0, 0, 1, 1], false),
        footprint([0, 0, 1920, 1080], true),
    ];
    assert!(plan_batches([1920, 1080], 4, &inputs, SOURCE_BYTES).is_err());
    let short = plan_batches([1920, 1080], 4, &inputs[..1], SOURCE_BYTES).unwrap();
    assert_eq!(short.len(), 1);
    assert_eq!(short[0].footprints, inputs[..1]);
}

#[test]
fn requested_720p_unknown_full_bounds_fit_without_dropping_second_occurrence() {
    let inputs = [footprint([0, 0, 1280, 720], true); 2];
    let plans = plan_batches([1280, 720], 4, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].source_bytes, 58_982_400);
    assert_eq!(plans[1].first, 1);
    assert_eq!(plans[0].region, [0, 0, 1280, 720]);
}

#[test]
fn larger_targets_still_plan_small_real_footprints() {
    let inputs: Vec<_> = (0..130)
        .map(|i| footprint([i * 7, 700, 7, 9], i % 3 == 0))
        .collect();
    let plans = plan_batches([1920, 1080], 4, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans.len(), 3);
    assert_eq!(plans.iter().map(|p| p.footprints.len()).sum::<usize>(), 130);
    assert!(plans.iter().all(|p| p.source_bytes <= SOURCE_BYTES));
}

#[test]
fn memory_limited_batches_preserve_all_ordinals_flags_and_disjoint_source_slots() {
    for samples in [1, 4] {
        let inputs: Vec<_> = (0..130)
            .map(|i| footprint([i, i % 17, 1 + i % 7, 1 + i % 5], i % 3 == 0))
            .collect();
        let plans = plan_batches([256, 64], samples, &inputs, 2304).unwrap();
        let mut next = 0;
        for plan in plans {
            assert_eq!(plan.first, next);
            assert!(plan.footprints.len() <= MAX_PRIMITIVES);
            assert!(plan.source_bytes <= 2304);
            let mut addresses = std::collections::BTreeSet::new();
            for (ordinal, input) in plan.footprints.iter().enumerate() {
                assert_eq!(*input, inputs[next]);
                next += 1;
                let [x, y, width, height] = input.rect;
                assert!(x >= plan.region[0] && y >= plan.region[1]);
                assert!(x + width <= plan.region[0] + plan.region[2]);
                assert!(y + height <= plan.region[1] + plan.region[3]);
                for row in 0..height {
                    for column in 0..width {
                        for sample in 0..samples {
                            let address =
                                plan.bases[ordinal] + (row * width + column) * samples + sample;
                            assert!(u64::from(address) * 16 + 16 <= plan.source_bytes);
                            assert!(
                                addresses.insert(address),
                                "distinct source ownership aliases"
                            );
                        }
                    }
                }
            }
            assert_eq!(addresses.len() as u64 * 16, plan.source_bytes);
        }
        assert_eq!(next, inputs.len());
    }
}

#[test]
fn rectangle_and_configuration_errors_are_rejected_before_planning() {
    for rect in [
        [0, 0, 0, 1],
        [0, 0, 1, 0],
        [63, 0, 2, 1],
        [0, 63, 1, 2],
        [u32::MAX, 0, 1, 1],
    ] {
        assert!(plan_batches([64, 64], 4, &[footprint(rect, false)], SOURCE_BYTES).is_err());
    }
    assert!(plan_batches([0, 64], 4, &[], SOURCE_BYTES).is_err());
    assert!(plan_batches([64, 64], 2, &[], SOURCE_BYTES).is_err());
    assert!(plan_batches([64, 64], 4, &[], 0).is_err());
    assert!(plan_batches([64, 64], 4, &[], SOURCE_BYTES + 1).is_err());
    assert!(plan_batches([64, 64], 4, &[footprint([0, 0, 1, 1], false)], 63).is_err());
    assert!(
        plan_batches([64, 64], 4, &[], SOURCE_BYTES)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn maximum_target_endpoint_is_checked_without_wrapping_union() {
    let inputs = [
        footprint([u32::MAX - 2, 0, 1, 1], false),
        footprint([u32::MAX - 1, 0, 1, 1], true),
    ];
    let plans = plan_batches([u32::MAX, 1], 1, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans[0].region, [u32::MAX - 2, 0, 2, 1]);
}
