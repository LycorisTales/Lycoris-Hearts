// Saved-next native traversal and synchronous portable Finish invariants.
#[test]
fn saved_next_tail_admission_defers_only_the_original_last_callback() {
    let mut list = EffectRunList::new(vec![1, 2]);
    assert_eq!(list.next(), Some(1));
    list.after_callback(vec![1, 2, 3]);
    assert_eq!(list.next(), Some(2));
    // A removed saved-next element remains a cursor sentinel, not a callback.
    list.after_callback(vec![1, 4]);
    assert_eq!(list.next(), Some(3));
    list.after_callback(vec![1, 4]);
    assert_eq!(list.next(), Some(4));
    list.after_callback(vec![1, 4, 5]);
    assert_eq!(
        list.next(),
        None,
        "tail added by the original current-last callback waits next Run"
    );
    let mut only = EffectRunList::new(vec![7]);
    assert_eq!(only.next(), Some(7));
    only.after_callback(vec![7, 8]);
    assert_eq!(only.next(), None);
}

#[test]
fn native_abort_finish_is_discharged_before_unconditional_empty_owner_cleanup() {
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(7);
    let rng = random.state();
    manager
        .execute(
            request(0xb01a, 0x0001_001e, &s),
            &s,
            None,
            frame(0.0),
            &mut random,
        )
        .unwrap();
    let aborted = manager.abort(s.identity, 0xb01a, 0xffff, None, true);
    assert_eq!(
        aborted
            .commands
            .iter()
            .filter(|command| matches!(command,
                EffectCommand::OwnerCallback { identity, command }
                if *identity == s.identity && matches!(command.as_ref(),
                    EffectCommand::BonusDelta { amount: -30, .. })))
            .count(),
        1
    );
    assert!(manager.owners[0].elements.is_empty());
    manager.cleanup_finished().unwrap();
    assert!(manager.owners.is_empty());
    manager.cleanup_finished().unwrap();
    assert_eq!(random.state(), rng);
}

#[test]
fn cleanup_cannot_silently_discard_an_unfinished_zero_id_runtime() {
    let s = subject();
    let mut manager = EffectManager::default();
    manager.owners.push(EffectOwner {
        identity: s.identity,
        revision_owner: s.revision_owner,
        revisions: s.revisions,
        elements: vec![EffectElement {
            serial: 1,
            id: 0,
            value: 5,
            runtime: EffectRuntime::AllParamUp { amount: 5 },
            buff_blinked: false,
        }],
    });
    let before = manager.clone();
    assert_eq!(
        manager.cleanup_finished().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        manager, before,
        "a violated Finish invariant must preserve the diagnostic owner"
    );
}

#[test]
fn blink_latches_outside220_even_when_native_actor_is_null() -> io::Result<()> {
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(17);
    manager.execute(
        request(0xb01a, 0x012c_0005, &s),
        &s,
        None,
        frame(0.0),
        &mut random,
    )?;
    let key = manager.owner_run_keys()[0];
    let serial = manager.element_run_serials(key)[0];
    let mut outside = frame(125.0);
    outside.in_battle = false;
    assert!(
        manager
            .tick_element(key, serial, None, outside, &mut random)?
            .commands
            .is_empty()
    );
    assert!(manager.owners[0].elements[0].buff_blinked);
    outside.battle_clock = 400.0;
    manager.tick_element(key, serial, None, outside, &mut random)?;
    assert_eq!(
        manager.owners[0].elements.len(),
        1,
        "LifeSpan expiry is separately220-gated"
    );
    assert_eq!(random.state(), EngineRandom::from_seed(17).state());
    Ok(())
}

#[test]
fn genuine_btlstart_resets_auto_cure_clocks_without_reconstructing_elements() -> io::Result<()> {
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(17);
    for (id, value) in [(0x2036, 10f32.to_bits()), (0x2037, 4), (0x9038, 200)] {
        manager.execute(request(id, value, &s), &s, None, frame(0.0), &mut random)?;
    }
    let serials = manager.element_run_serials(manager.owner_run_keys()[0]);
    for element in &mut manager.owners[0].elements {
        match &mut element.runtime {
            EffectRuntime::AutoCure { end, .. } => *end = 12.0,
            EffectRuntime::AutoCureHp { next, .. } | EffectRuntime::AutoCureHp2 { next, .. } => {
                *next = 40.0
            }
            _ => unreachable!(),
        }
    }
    let mut second = s;
    second.identity.instance = 1;
    second.identity.actor.index += 1;
    manager.battle_start(&second, frame(50.0))?;
    assert_eq!(
        manager.element_run_serials(manager.owner_run_keys()[0]),
        serials
    );
    for element in &manager.owners[0].elements {
        match element.runtime {
            EffectRuntime::AutoCure { end, .. } => assert_eq!(end, -1.0),
            EffectRuntime::AutoCureHp { next, .. } | EffectRuntime::AutoCureHp2 { next, .. } => {
                assert_eq!(next, -1.0)
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}
