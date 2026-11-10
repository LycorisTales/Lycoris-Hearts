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
fn move_speed_down_expires_by_its_battle_lifespan_and_restores_speed() -> io::Result<()> {
    // Person 243 set 28 carries 0x1054 value 60 (file 183, USA and ReMiX).
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(23);
    let speed_down = |output: &EffectOutput| {
        output
            .commands
            .iter()
            .map(operation)
            .find_map(|command| match command {
                EffectCommand::Revisions { revisions, .. } => Some(revisions.move_speed_down),
                _ => None,
            })
    };
    let slow = request(0x1054, 60, &s);
    let applied = manager.execute(slow, &s, None, frame(10.0), &mut random)?;
    assert_eq!(speed_down(&applied), Some(1));
    let tick = [EffectTickSubject {
        subject: s,
        struggle: 0.0,
        ailment_effective: true,
    }];
    let running = manager.tick(&tick, frame(69.0), 1.0, &mut random)?;
    assert_eq!(speed_down(&running), None);
    assert!(manager.contains(s.identity, 0x1054, 0xffff));
    let expired = manager.tick(&tick, frame(70.0), 1.0, &mut random)?;
    assert_eq!(speed_down(&expired), Some(0));
    assert!(!manager.contains(s.identity, 0x1054, 0xffff));
    Ok(())
}

#[test]
fn defence_zero_moves_the_def_bonus_and_skips_formation_members() -> io::Result<()> {
    // Defence0 Init2E71A0 / Finish2E7200; case2E2848 IsFormationMember2 skip.
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(29);
    let defence = |output: &EffectOutput| {
        output
            .commands
            .iter()
            .map(operation)
            .filter_map(|command| match command {
                EffectCommand::BonusDelta {
                    stat: BonusStat::Defence,
                    amount,
                    ..
                } => Some(*amount),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let applied = manager.execute(request(0xb059, 0, &s), &s, None, frame(0.0), &mut random)?;
    assert_eq!(defence(&applied), [-9990]);
    assert!(manager.contains(s.identity, 0xb059, 0xffff));
    let finished = manager.abort(s.identity, 0xb059, 0xffff, None, true);
    assert_eq!(defence(&finished), [9990]);
    let order: Vec<_> = finished.commands.iter().map(operation).collect();
    let restored = order
        .iter()
        .position(|command| matches!(command, EffectCommand::BonusDelta { .. }))
        .unwrap();
    assert!(
        matches!(order[restored + 1], EffectCommand::Recalculate { .. }),
        "Finish recalculates after the +9990 restore"
    );
    let mut member = s;
    member.formation_member2 = true;
    let skipped = manager.execute(
        request(0xb059, 0, &member),
        &member,
        None,
        frame(0.0),
        &mut random,
    )?;
    assert!(defence(&skipped).is_empty());
    assert!(!manager.contains(s.identity, 0xb059, 0xffff));
    Ok(())
}

#[test]
fn formation_member_skip_still_replace_aborts_the_existing_type() -> io::Result<()> {
    // Case2E2028 reaches tail2E43E8 with s1 zero: 0xB03D strips 0x903D.
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(31);
    manager.execute(request(0x903d, 3600, &s), &s, None, frame(0.0), &mut random)?;
    assert!(manager.contains(s.identity, 0x903d, 0xffff));
    let mut member = s;
    member.formation_member2 = true;
    let output = manager.execute(
        request(0xb03d, 3600 << 16, &member),
        &member,
        None,
        frame(5.0),
        &mut random,
    )?;
    assert!(!manager.contains(s.identity, 0x3d, 0xfff));
    assert!(output.commands.iter().map(operation).any(|command| matches!(
        command,
        EffectCommand::BuffFinished { id: 0x903d, .. }
    )));
    assert_eq!(output.result_flags[0] & 2, 0);
    Ok(())
}

#[test]
fn ailment_btlstart_rearms_timer_and_threshold_but_keeps_struggle() -> io::Result<()> {
    // QueerState BtlStart2E9A50 runs again for a second actor attachment.
    let s = subject();
    let mut manager = EffectManager::default();
    manager.execute_forced_ailment(&s, 3, -1.0, frame(10.0))?;
    manager.execute_forced_ailment(&s, 7, -2.0, frame(10.0))?;
    for element in &mut manager.owners[0].elements {
        match &mut element.runtime {
            EffectRuntime::Ailment {
                struggle,
                threshold,
                ..
            } => {
                *struggle = 40.0;
                *threshold = 0.0;
            }
            _ => unreachable!(),
        }
    }
    let mut second = s;
    second.identity.instance = 1;
    second.identity.actor.index += 1;
    manager.battle_start(&second, frame(50.0))?;
    let ailments: Vec<_> = manager.owners[0]
        .elements
        .iter()
        .filter_map(|element| match element.runtime {
            EffectRuntime::Ailment {
                ailment,
                end,
                struggle,
                threshold,
                ..
            } => Some((ailment, end, struggle, threshold)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ailments,
        [(3, 1850.0, 40.0, 90.0), (7, f32::MAX, 40.0, 60.0)],
        "table372FA0 duration from the new clock; FLT_MAX stays permanent"
    );
    Ok(())
}

#[test]
fn absorb_heals_by_the_executor_damage_and_rejects_a_missing_executor() -> io::Result<()> {
    // Case2E28E0: GetExecBtlChr, vt+124 below zero skips, NULL returns -1.
    let target = subject();
    let mut executor = subject();
    executor.identity.actor.index = 4;
    executor.identity.character = 2;
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(37);
    let heal = |output: &EffectOutput| {
        output.commands.iter().find_map(|command| match command {
            EffectCommand::CureHp { amount, .. } => Some(*amount),
            _ => None,
        })
    };
    executor.last_attack_damage = 30;
    let healed = manager.execute(
        request(0xb05a, 0, &target),
        &target,
        Some(&executor),
        frame(0.0),
        &mut random,
    )?;
    assert_eq!(heal(&healed), Some(30));
    assert_eq!(healed.result_flags[0], 1, "bit1 only; no 0x10 heal bit");
    executor.last_attack_damage = -1;
    let skipped = manager.execute(
        request(0xb05a, 0, &target),
        &target,
        Some(&executor),
        frame(0.0),
        &mut random,
    )?;
    assert_eq!(heal(&skipped), None);
    assert_ne!(skipped.disposition, EffectDisposition::RejectedNative);
    let missing = manager.execute(
        request(0x5a, 0, &target),
        &target,
        None,
        frame(0.0),
        &mut random,
    )?;
    assert_eq!(missing.disposition, EffectDisposition::RejectedNative);
    assert_eq!(heal(&missing), None);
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

/// ExecuteSkillSpecialEffect 2DF8CC..2DF908 reads row + level * 4 with no
/// bound: the 3-bit level 6 of row 1 is row 2's first word.
#[test]
fn innate_skill_level_six_reads_into_the_next_row() {
    let s = subject();
    let mut manager = EffectManager::default();
    let mut random = EngineRandom::from_seed(7);
    let table = [[0x1a, 3, 6, 10, 15, 20], [0x20, 4, 7, 11, 16, 21]];
    manager
        .execute_skill(&s, 1, 6, &table, frame(0.0), &mut random)
        .unwrap();
    assert!(
        manager
            .owners
            .iter()
            .flat_map(|owner| &owner.elements)
            .any(|element| element.id == 0xc01a && element.value == 0x20)
    );
}
