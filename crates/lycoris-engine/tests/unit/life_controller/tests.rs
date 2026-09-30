use super::*;
fn id() -> ActorId {
    ActorId {
        index: 195,
        generation: 7,
    }
}
#[test]
fn native_any_all_short_circuit_empty_and_delete_flags() -> io::Result<()> {
    let mut s = LifeState::new(id());
    assert_eq!(
        s.poll_equipment(|_, _| panic!("empty"))?,
        Some(DeleteDecision {
            include_children: false
        })
    );
    for n in [3001, 3002] {
        s.append_equipment_transparency(n, 0, 1, 0)?;
    }
    let mut visited = Vec::new();
    assert!(
        s.poll_equipment(|n, _| {
            visited.push(n);
            Ok(false)
        })?
        .is_some()
    );
    assert_eq!(visited, [3001]);
    s.flags = 3;
    visited.clear();
    assert_eq!(
        s.poll_equipment(|n, _| {
            visited.push(n);
            Ok(n == 3002)
        })?,
        None
    );
    assert_eq!(visited, [3001, 3002]);
    assert_eq!(
        s.poll_equipment(|_, _| Ok(false))?,
        Some(DeleteDecision {
            include_children: true
        })
    );
    Ok(())
}
#[test]
fn append_preserves_state_and_uses_full_word_zero_fallback() -> io::Result<()> {
    let mut s = LifeState::new(id());
    s.flags = 0x83;
    s.field18 = 17;
    s.conditions.push(LifeCondition {
        kind: 0,
        subkind: 2,
        flags: 7,
        value: 9,
    });
    s.append_equipment_transparency(0, 0, 3001, 0xab)?;
    s.append_equipment_transparency(3002, 0x100, 999, 0xcd)?;
    assert_eq!(s.flags, 0x83);
    assert_eq!(s.field18, 17);
    assert_eq!(s.conditions.len(), 3);
    assert_eq!(s.conditions[1].value, 3001 | (0xab << 16));
    assert_eq!(
        s.conditions[2].value, 3002,
        "nonzero packed word with low byte0 does not fallback"
    );
    Ok(())
}
#[test]
fn unsupported_conditions_refuse_and_poll_errors_propagate() -> io::Result<()> {
    for (kind, flags) in [(1, 0), (6, 1), (6, 0x30), (7, 0)] {
        let mut s = LifeState::new(id());
        s.conditions.push(LifeCondition {
            kind,
            subkind: 0,
            flags,
            value: 0,
        });
        assert_eq!(
            s.poll_equipment(|_, _| Ok(false)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
    let mut s = LifeState::new(id());
    s.append_equipment_transparency(3001, 0, 1, 0)?;
    assert!(
        s.poll_equipment(|_, _| Err(io::Error::other("source unowned")))
            .is_err()
    );
    Ok(())
}
#[test]
fn generation_release_retention_and_clone_restore() -> io::Result<()> {
    let mut slots = LifeControllers::default();
    assert!(slots.is_pristine());
    slots
        .ensure(id())?
        .append_equipment_transparency(3001, 0, 1, 0)?;
    let saved = slots.clone();
    let mut before = Vec::new();
    slots.fold_digest(&mut |b| before.extend_from_slice(b));
    assert!(slots.retained_bytes() >= std::mem::size_of::<LifeCondition>());
    let next = ActorId {
        generation: 8,
        ..id()
    };
    assert!(slots.ensure(next).is_err());
    slots.release(id())?;
    assert!(slots.is_pristine());
    slots.ensure(next)?;
    let mut after = Vec::new();
    slots.fold_digest(&mut |b| after.extend_from_slice(b));
    assert_ne!(before, after);
    slots = saved;
    let mut restored = Vec::new();
    slots.fold_digest(&mut |b| restored.extend_from_slice(b));
    assert_eq!(before, restored);
    Ok(())
}
