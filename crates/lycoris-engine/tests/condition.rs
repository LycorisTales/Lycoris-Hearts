use lycoris_engine::{
    condition::{
        BaseResult, Comparator, ConditionContext, check_condition, check_condition_with,
        check_condition_with_policy, pack_control,
    },
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
};

struct Fixture {
    flags: EventFlags,
    values: EventValues,
    slot: ScriptValues,
    draws: u32,
}

/// Unknown state is a stated pre-invert predicate assumption. It cannot change
/// the owned comparison path or consume randomness on behalf of a missing base.
#[test]
fn unowned_handler_policy_folds_invert_once_and_preserves_owned_answers() -> std::io::Result<()> {
    for policy in [false, true] {
        for id in [0x10, 0x90] {
            let mut fixture = Fixture::new();
            let default = fixture.check(id, 0x0035_0000, 0);
            let mut draws = 0;
            let mut calls = 0;
            let mut random = || {
                draws += 1;
                0
            };
            let mut context = ConditionContext {
                flags: &fixture.flags,
                values: &mut fixture.values,
                slot: Some(&fixture.slot),
                random: &mut random,
            };
            let outcome = check_condition_with_policy(
                id,
                0x0035_0000,
                &mut context,
                &mut |base, _, _| {
                    assert_eq!(base, 0x10);
                    calls += 1;
                    None
                },
                policy,
            );
            assert_eq!(outcome.result, policy != (id & 0x80 != 0));
            if !policy {
                assert_eq!(outcome.result, default.result);
                assert_eq!(outcome.comparator, default.comparator);
            }
            let diagnostic = outcome
                .diagnostic
                .ok_or_else(|| std::io::Error::other("missing unknown-condition diagnostic"))?;
            assert_eq!(diagnostic.code, "script.condition.base_unimplemented");
            assert!(diagnostic.message.contains("condition base 0x10"));
            assert!(diagnostic.message.contains(&format!(
                "PlaybackPolicy::unowned_condition_handler_result is {policy}"
            )));
            assert_eq!(calls, 1);
            assert_eq!(draws, 0);
        }

        let mut fixture = Fixture::new();
        let mut context = ConditionContext {
            flags: &fixture.flags,
            values: &mut fixture.values,
            slot: Some(&fixture.slot),
            random: &mut || 0,
        };
        let owned = check_condition_with_policy(
            0x92,
            0,
            &mut context,
            &mut |_, _, _| Some(BaseResult::compared(0x80, 7, 7)),
            policy,
        );
        assert!(!owned.result, "the owned inverted equality remains false");
        assert_eq!(owned.comparator, Some(Comparator::NotEqual));
        assert!(owned.diagnostic.is_none());
    }
    Ok(())
}

impl Fixture {
    fn new() -> Self {
        Self {
            flags: EventFlags::from_words([0; 256]),
            values: EventValues { global: [0; 256] },
            slot: ScriptValues {
                local: [0; 10],
                mode: 0,
            },
            draws: 0,
        }
    }
    fn check(
        &mut self,
        id: u8,
        word0: u32,
        word1: u32,
    ) -> lycoris_engine::condition::ConditionOutcome {
        let draws = &mut self.draws;
        let mut random = || {
            *draws += 1;
            0
        };
        let mut context = ConditionContext {
            flags: &self.flags,
            values: &mut self.values,
            slot: Some(&self.slot),
            random: &mut random,
        };
        check_condition(
            id,
            u64::from(word0) | (u64::from(word1) << 32),
            &mut context,
        )
    }
    /// [`Self::check`] with a session that answers the base, standing in for
    /// `crate::world::conditions` without dragging a whole `World` in.
    fn check_with(
        &mut self,
        id: u8,
        word0: u32,
        word1: u32,
        answer: BaseResult,
    ) -> lycoris_engine::condition::ConditionOutcome {
        let draws = &mut self.draws;
        let mut random = || {
            *draws += 1;
            0
        };
        let mut context = ConditionContext {
            flags: &self.flags,
            values: &mut self.values,
            slot: Some(&self.slot),
            random: &mut random,
        };
        check_condition_with(
            id,
            u64::from(word0) | (u64::from(word1) << 32),
            &mut context,
            &mut |_, _, _| Some(answer),
        )
    }
}

#[test]
fn the_invert_bit_selects_the_negated_operator() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.values.global[7] = 5;
    // byte3 bits 5-6 = 0 -> `==` plain, `!=` inverted.
    let plain = fixture.check(0x02, 0x0000_0007, 5);
    assert!(plain.result);
    assert_eq!(plain.comparator, Some(Comparator::Equal));
    let inverted = fixture.check(0x82, 0x0000_0007, 5);
    assert!(!inverted.result);
    assert_eq!(inverted.comparator, Some(Comparator::NotEqual));
    // bits 5-6 = 2 -> `>=` plain, `<` inverted.
    let ge = fixture.check(0x02, 0x4000_0007, 5);
    assert_eq!(ge.comparator, Some(Comparator::GreaterOrEqual));
    assert!(ge.result);
    let lt = fixture.check(0x82, 0x4000_0007, 5);
    assert_eq!(lt.comparator, Some(Comparator::Less));
    assert!(!lt.result);
    // bits 5-6 = 1 -> the table's `return 0` leaf, in both halves.
    assert!(!fixture.check(0x02, 0x2000_0007, 5).result);
    assert!(!fixture.check(0x82, 0x2000_0007, 5).result);
    Ok(())
}

/// The substitution reads *any* event value, including id 0, which draws.
#[test]
fn a_substituted_zero_id_consumes_one_draw() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    let outcome = fixture.check(0x02, 0x8000_0007, 0);
    assert!(outcome.substituted_event_value);
    assert_eq!(fixture.draws, 1);
    Ok(())
}

// ---------------------------------------------------------------------------
// The transcribed base table, 0x03..=0x13
// ---------------------------------------------------------------------------

/// A comparing base still runs the whole ladder: `pack_control` sets bit 7,
/// byte 3 bits 5-6 pick the leaf, the invert seed folds into bit 2 and bit 7 of
/// byte 3 substitutes the right side with an event value.
#[test]
fn an_answered_comparing_base_uses_the_ladder_and_the_substitution() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.values.global[7] = 41;
    // byte3 = 0x80: bit 7 set -> control bit 4 -> right = event value [right].
    let control = pack_control(0, 0x80);
    let outcome = fixture.check_with(0x10, 0, 0, BaseResult::compared(control, 41, 7));
    assert!(outcome.substituted_event_value);
    assert_eq!(outcome.right, 41);
    assert_eq!(outcome.comparator, Some(Comparator::Equal));
    assert!(outcome.result);
    // The same base inverted folds `==` into `!=` rather than negating.
    let inverted = fixture.check_with(
        0x90,
        0,
        0,
        BaseResult::compared(pack_control(4, 0x80), 41, 7),
    );
    assert_eq!(inverted.comparator, Some(Comparator::NotEqual));
    assert!(!inverted.result);

    let folded = fixture.check_with(
        0x90,
        0,
        0,
        BaseResult::compared(pack_control(0, 0x80), 41, 7),
    );
    assert_eq!(folded.comparator, Some(Comparator::NotEqual));
    assert!(!folded.result);
    Ok(())
}
