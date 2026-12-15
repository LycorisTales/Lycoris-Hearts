use super::*;

fn footprint(rect: [u32; 4], fba: bool) -> Footprint {
    Footprint {
        rect,
        fba,
        equation: Equation::Alpha,
        date: false,
    }
}

#[test]
fn a_full_batch_then_one_more_retains_every_input_and_resets_only_batch_slots() {
    let full = MAX_PRIMITIVES as u32;
    let inputs: Vec<_> = (0..=full)
        .map(|i| footprint([i % 64, i / 64, 1, 1], i % 2 != 0))
        .collect();
    let plans = plan_batches([64, 64], 4, &inputs, SOURCE_BYTES).unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!(
        (plans[0].first, plans[0].footprints.len()),
        (0, MAX_PRIMITIVES)
    );
    assert_eq!(
        (plans[1].first, plans[1].footprints.len()),
        (MAX_PRIMITIVES, 1)
    );
    assert_eq!(plans[0].bases, (0..full).collect::<Vec<_>>());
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
fn memory_limited_batches_preserve_all_ordinals_flags_and_disjoint_source_slots() {
    for samples in [1, 2, 4, 8] {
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
                        let address = plan.bases[ordinal] + row * width + column;
                        assert!(u64::from(address + 1) * SOURCE_RECORD_BYTES <= plan.source_bytes);
                        assert!(
                            addresses.insert(address),
                            "distinct source ownership aliases"
                        );
                    }
                }
            }
            assert_eq!(
                addresses.len() as u64 * SOURCE_RECORD_BYTES,
                plan.source_bytes
            );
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
    assert!(plan_batches([64, 64], 3, &[], SOURCE_BYTES).is_err());
    assert!(plan_batches([64, 64], 4, &[], 0).is_err());
    assert!(plan_batches([64, 64], 4, &[], SOURCE_BYTES + 1).is_err());
    // A pixel needs one source record at any sample count.
    let pixel = SOURCE_RECORD_BYTES;
    assert!(plan_batches([64, 64], 4, &[footprint([0, 0, 1, 1], false)], pixel - 1).is_err());
    assert!(plan_batches([64, 64], 4, &[footprint([0, 0, 1, 1], false)], pixel).is_ok());
    assert!(
        plan_batches([64, 64], 4, &[], SOURCE_BYTES)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_footprint_fills_the_arena_by_its_pixels_at_every_sample_count() {
    // 4096 x 2048 pixels fill the arena exactly; one more row does not fit.
    let full = [0, 0, 4096, 2048];
    let over = [0, 0, 4096, 2049];
    assert_eq!(footprint_source_bytes(full), Some(SOURCE_BYTES));
    assert!(footprint_source_bytes(over).is_some_and(|bytes| bytes > SOURCE_BYTES));
    assert_eq!(footprint_source_bytes([0, 0, u32::MAX, u32::MAX]), None);
    for samples in [1, 2, 4, 8] {
        let plans = plan_batches(
            [4096, 2049],
            samples,
            &[footprint(full, false)],
            SOURCE_BYTES,
        )
        .unwrap();
        assert_eq!((plans.len(), plans[0].source_bytes), (1, SOURCE_BYTES));
        assert!(
            plan_batches(
                [4096, 2049],
                samples,
                &[footprint(over, false)],
                SOURCE_BYTES
            )
            .is_err()
        );
    }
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
