use lycoris_assets::secondary_shadow::SecondaryShadows;

#[test]
fn slots_age_only_after_gates_and_expire_before_reassignment() -> std::io::Result<()> {
    let mut state = SecondaryShadows::default();
    let mut created = 0usize;
    let mut released = Vec::new();
    state.prepare(
        &[3, 2, 1],
        3,
        1.,
        2,
        |_| {
            created += 1;
            Ok(Some(created))
        },
        |id| {
            released.push(id);
            Ok(())
        },
    )?;
    assert_eq!(created, 2);
    state.prepare(&[], 0, 1., 2, |_| unreachable!(), |_| unreachable!())?;
    state.prepare(&[3], 1, 0., 2, |_| unreachable!(), |_| unreachable!())?;
    assert_eq!(state.slots()[0].map(|s| s.remaining), Some(2));
    state.prepare(&[3, 0], 2, 1., 2, |_| unreachable!(), |_| unreachable!())?;
    assert_eq!(
        state.slots()[0].map(|s| (s.object, s.light_row, s.remaining)),
        Some((1, Some(0), 2))
    );
    assert_eq!(
        state.slots()[1].map(|s| (s.light_row, s.remaining)),
        Some((None, 1))
    );
    state.prepare(
        &[3, 0, 2],
        3,
        1.,
        2,
        |_| {
            created += 1;
            Ok(Some(created))
        },
        |id| {
            released.push(id);
            Ok(())
        },
    )?;
    assert_eq!(released, [2]);
    assert_eq!(state.slots()[1].map(|s| s.object), Some(3));
    Ok(())
}

#[test]
fn failed_creation_and_zero_retention_preserve_engine_boundaries() -> std::io::Result<()> {
    let mut state = SecondaryShadows::<u8>::default();
    state.prepare(
        &[0, 1, 2],
        3,
        1.,
        0,
        |slot| Ok((slot == 0).then_some(9)),
        |_| unreachable!(),
    )?;
    assert!(state.slots()[1].is_none());
    state.prepare(&[0], 1, 1., 0, |_| unreachable!(), |_| unreachable!())?;
    assert_eq!(state.slots()[0].map(|s| s.remaining), Some(u32::MAX));
    state.prepare(&[], 1, 1., 0, |_| unreachable!(), |_| unreachable!())?;
    assert_eq!(state.slots()[0].map(|s| s.remaining), Some(u32::MAX - 1));
    assert!(
        state
            .prepare(&[4], 1, 1., 2, |_| unreachable!(), |_| unreachable!())
            .is_err()
    );
    Ok(())
}
