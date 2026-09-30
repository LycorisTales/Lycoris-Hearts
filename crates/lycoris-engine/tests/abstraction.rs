use lycoris_engine::{
    abstraction::{character, item},
    defaults::ScriptDefaults,
    event_values::ScriptValues,
};

#[test]
fn common_party_order_retains_empty_slots_and_stable_ties() -> std::io::Result<()> {
    use lycoris_engine::abstraction::CommonCharacters;
    let state = CommonCharacters {
        current: 3,
        party: [4, 0, 3, 7, 9],
    };
    assert_eq!(
        state.resolve(9900, || unreachable!(), |_| unreachable!())?,
        3
    );
    assert_eq!(
        state.resolve(9902, || unreachable!(), |_| unreachable!())?,
        0
    );
    assert_eq!(state.resolve(9906, || Ok(None), |_| unreachable!())?, 9906);
    assert_eq!(
        state.resolve(9906, || Ok(Some(0x12345678)), |_| unreachable!())?,
        0x12345678
    );
    for (number, expected) in [(9907, 0), (9908, 7), (9909, 4), (9910, 3), (9911, 9)] {
        let mut reads = Vec::new();
        assert_eq!(
            state.resolve(
                number,
                || unreachable!(),
                |id| {
                    reads.push(id);
                    Ok(match id {
                        0 => None,
                        7 => Some(1),
                        _ => Some(2),
                    })
                }
            )?,
            expected
        );
        assert_eq!(reads, [4, 0, 3, 7, 9]);
    }
    assert!(
        state
            .resolve(9912, || unreachable!(), |_| unreachable!())
            .is_err()
    );
    assert!(
        state
            .resolve(
                9907,
                || unreachable!(),
                |_| Err(std::io::Error::other("person unavailable"))
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn script_indirection_preserves_width_and_variant_byte_order() -> std::io::Result<()> {
    let defaults = ScriptDefaults {
        status: 0,
        character: 3,
        variant: 4,
        object_name: [0; 16],
    };
    let mut values = ScriptValues {
        local: [0; 10],
        mode: 0,
    };
    values.local[0] = 0xaabbccdd;
    values.local[9] = 0x11223344;
    assert_eq!(item(9899, &values)?, 9899);
    assert_eq!(item(9900, &values)?, 0xaabbccdd);
    assert_eq!(item(9909, &values)?, 0x11223344);
    assert!(item(9910, &values).is_err());
    assert_eq!(
        character(
            0,
            99,
            &defaults,
            &values,
            |_| unreachable!(),
            |_| unreachable!()
        )?,
        (3, 4)
    );
    assert_eq!(
        character(
            9953,
            0,
            &defaults,
            &values,
            |_| unreachable!(),
            |_| unreachable!()
        )?,
        (0xccdd, 0xbb)
    );
    assert_eq!(
        character(
            9962,
            0,
            &defaults,
            &values,
            |_| unreachable!(),
            |_| unreachable!()
        )?,
        (0x3344, 0x22)
    );
    for (variant, result) in [
        (199, 199),
        (200, 0x11),
        (201, 0x22),
        (239, 0xdd),
        (240, 41),
        (u32::MAX, u32::MAX - 199),
    ] {
        assert_eq!(
            character(
                3,
                variant,
                &defaults,
                &values,
                |_| unreachable!(),
                |_| unreachable!()
            )?,
            (3, result)
        );
    }
    assert_eq!(
        character(
            9900,
            7,
            &defaults,
            &values,
            |id| {
                assert_eq!(id, 9900);
                Ok(0xffffffff)
            },
            |_| unreachable!()
        )?,
        (0xffffffff, 7)
    );
    assert_eq!(
        character(
            9970,
            0,
            &defaults,
            &values,
            |_| unreachable!(),
            |id| {
                assert_eq!(id, 9970);
                Ok((1001, 2))
            }
        )?,
        (1001, 2)
    );
    assert!(
        character(
            9963,
            0,
            &defaults,
            &values,
            |_| unreachable!(),
            |_| unreachable!()
        )
        .is_err()
    );
    Ok(())
}
