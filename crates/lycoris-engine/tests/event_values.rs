use lycoris_engine::event_values::{EventValues, ScriptValues};

#[test]
fn value_scopes_mode_fields_and_delayed_random_publication() -> std::io::Result<()> {
    let mut values = EventValues { global: [0; 256] };
    let mut slot = ScriptValues {
        local: [0; 10],
        mode: 0xed,
    };
    values.set(0, 123, None);
    assert_eq!(values.get(0, None, || Ok(0xffff_ffff))?, 123);
    assert_eq!(values.global[0], 0x7fff_ffff);
    assert!(
        values
            .get(0, None, || Err(std::io::Error::other("RNG unavailable")))
            .is_err()
    );
    assert_eq!(values.global[0], 0x7fff_ffff);
    for id in [-1, 256, 999, 1010, 1100] {
        values.set(id, 42, Some(&mut slot));
    }
    values.set(255, 77, None);
    values.set(1009, 88, Some(&mut slot));
    assert_eq!(values.get(255, None, || unreachable!())?, 77);
    assert_eq!(values.get(1009, Some(&slot), || unreachable!())?, 88);
    assert_eq!(values.get(1009, None, || unreachable!())?, 0);
    for (id, expected) in [
        (1100, 1),
        (1101, 1),
        (1102, 1),
        (-1, 0),
        (256, 0),
        (1010, 0),
    ] {
        assert_eq!(values.get(id, Some(&slot), || unreachable!())?, expected);
    }
    Ok(())
}
