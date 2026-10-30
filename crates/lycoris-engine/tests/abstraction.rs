use lycoris_engine::{
    abstraction::{character, item},
    defaults::ScriptDefaults,
    event_values::ScriptValues,
};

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
    // USA 2C7538: above 9909 the number is kept as the item.
    assert_eq!(item(9910, &values)?, 9910);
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
    // USA 2C7A80: unused abstraction numbers resolve to character 0.
    assert_eq!(
        character(
            9963,
            7,
            &defaults,
            &values,
            |_| unreachable!(),
            |_| unreachable!()
        )?,
        (0, 0)
    );
    Ok(())
}
