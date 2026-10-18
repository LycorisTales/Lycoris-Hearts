use lycoris_engine::{
    condition::{
        BASE_COUNT, BaseResult, Comparator, ConditionContext, base_info, bases, check_condition,
        check_condition_with, check_condition_with_policy, flag_run, pack_control,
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
fn the_selector_table_is_the_eight_leaves() -> std::io::Result<()> {
    let table = [
        Comparator::Equal,
        Comparator::AlwaysFalse,
        Comparator::GreaterOrEqual,
        Comparator::Greater,
        Comparator::NotEqual,
        Comparator::AlwaysFalse,
        Comparator::Less,
        Comparator::LessOrEqual,
    ];
    for (selector, expected) in table.into_iter().enumerate() {
        assert_eq!(
            Comparator::from_selector(selector as u8),
            expected,
            "selector {selector}"
        );
    }

    assert!(Comparator::Less.apply(-1, 0));
    assert!(!Comparator::Less.apply(0, -1));
    assert!(Comparator::Greater.apply(0, -1));
    Ok(())
}

#[test]
fn the_control_word_is_rebuilt_from_byte_3() -> std::io::Result<()> {
    for byte3 in 0u8..=255 {
        for invert in [false, true] {
            let seed = u8::from(invert) << 2;
            let control = pack_control(seed, byte3);
            assert_eq!(control & 0x80, 0x80);
            assert_eq!((control >> 4) & 1, byte3 >> 7);
            assert_eq!(control & 3, (byte3 >> 5) & 3);
            assert_eq!((control >> 2) & 1, u8::from(invert));
        }
    }
    Ok(())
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

#[test]
fn byte3_bit_7_resolves_the_compare_value_as_an_event_value() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.values.global[7] = 11;
    fixture.values.global[9] = 11;
    let direct = fixture.check(0x02, 0x0000_0007, 9);
    assert!(!direct.result, "9 is the id, not the value, without bit 7");
    assert!(!direct.substituted_event_value);
    let resolved = fixture.check(0x02, 0x8000_0007, 9);
    assert!(resolved.substituted_event_value);
    assert_eq!(resolved.right, 11);
    assert!(resolved.result);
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

#[test]
fn base_one_packs_a_config_flag_run() -> std::io::Result<()> {
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(100, true);
    flags.set(102, true);
    assert_eq!(flag_run(&flags, 0x0002_0064), 0b101);

    assert_eq!(flag_run(&flags, 0x001f_0064), 0b101);
    let mut fixture = Fixture::new();
    fixture.flags = flags;
    let outcome = fixture.check(0x01, 0x0002_0064, 5);
    assert_eq!(outcome.left, 5);
    assert!(outcome.result);
    Ok(())
}

#[test]
fn a_base_above_0x13_is_false() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    for base in [0x14u8, 0x20, 0x7f] {
        let plain = fixture.check(base, 0, 0);
        assert!(!plain.result);
        assert!(plain.diagnostic.is_some());
        let inverted = fixture.check(base | 0x80, 0, 0);
        assert!(!inverted.result, "base {base:#04x} inverted");
    }
    assert_eq!(BASE_COUNT, 20);
    assert_eq!(bases().len(), 20);
    Ok(())
}

#[test]
fn base_zero_returns_one_xor_the_invert_flag() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    assert!(fixture.check(0x00, 0xffff_ffff, 0xffff_ffff).result);
    assert!(!fixture.check(0x80, 0xffff_ffff, 0xffff_ffff).result);
    // The operand is never read: two instructions, no `lw`.
    assert!(fixture.check(0x00, 0, 0).result);
    Ok(())
}

/// Every base the engine dispatches must be present with its address, and the
/// ones this port has not transcribed must report rather than decide.
#[test]
fn unported_bases_report_instead_of_deciding() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    for base in 0x03u8..BASE_COUNT {
        let row = base_info(base).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("base {base:#04x} has no row"),
            )
        })?;
        assert!(!row.implemented);
        assert_eq!(row.base, base);
        let outcome = fixture.check(base, 0, 0);
        let diagnostic = outcome.diagnostic.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("base {base:#04x} decided silently"),
            )
        })?;
        assert_eq!(diagnostic.code, "script.condition.base_unimplemented");
        // Reported, and the engine's own control-bit-7-clear answer given.
        assert_eq!(outcome.result, outcome.invert);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The transcribed base table, 0x03..=0x13
// ---------------------------------------------------------------------------

#[test]
fn every_base_row_has_its_index_and_summary() -> std::io::Result<()> {
    assert_eq!(bases().len(), usize::from(BASE_COUNT));
    for base in 0..BASE_COUNT {
        let row = base_info(base).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("base {base:#04x} has no row"),
            )
        })?;
        assert_eq!(row.base, base);
        assert!(!row.summary.is_empty(), "base {base:#04x} summary");
    }
    Ok(())
}

#[test]
fn the_predicate_bases_are_the_ones_that_never_write_control() -> std::io::Result<()> {
    const PREDICATES: [u8; 12] = [
        0x00, 0x03, 0x06, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x11,
    ];
    for row in bases() {
        let expected = PREDICATES.contains(&row.base);
        assert_eq!(
            row.compares, !expected,
            "base {:#04x} compares flag",
            row.base
        );
    }
    Ok(())
}

#[test]
fn a_predicate_base_folds_its_return_value_with_the_invert() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    for (answer, invert, expected) in [
        (false, false, false),
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let outcome = fixture.check_with(
            if invert { 0x8a } else { 0x0a },
            0,
            0,
            BaseResult::returned(answer),
        );
        assert_eq!(outcome.result, expected, "answer {answer} invert {invert}");
        assert!(
            outcome.comparator.is_none(),
            "a predicate base reaches no comparator leaf"
        );
        assert!(
            outcome.diagnostic.is_none(),
            "an answered base is not reported"
        );
    }
    Ok(())
}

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

/// The unanswered-base fallback states its assumption: it reports, and it
/// answers as though the handler's `v0` were zero, which is what every
/// predicate base returns when its subject is missing.
#[test]
fn an_unanswered_base_reports_the_operand_it_could_not_decide() -> std::io::Result<()> {
    let mut fixture = Fixture::new();
    let outcome = fixture.check(0x11, 0x1234_5678, 0x9abc_def0);
    let diagnostic = outcome
        .diagnostic
        .ok_or_else(|| std::io::Error::other("base 0x11 decided silently"))?;
    assert_eq!(diagnostic.code, "script.condition.base_unimplemented");
    assert!(diagnostic.message.contains("0x12345678"));
    assert!(diagnostic.message.contains("0x9abcdef0"));
    assert!(diagnostic.message.contains("condition base 0x11"));
    assert_eq!(outcome.result, outcome.invert);
    Ok(())
}

/// The census finds every condition carrier with the interpreter's decoders
/// and keys each operand by the handler arm it selects.
#[test]
fn the_census_walks_every_condition_carrier() -> std::io::Result<()> {
    use crate::common::{command, evd};
    use lycoris_engine::condition_census::{
        Carrier, ConditionForm, character_references, ownership, script_conditions,
    };
    let words = [
        vec![0, 0],
        // Command02 branch on inverted base 0x09, selector 1 orientation.
        command(0x02, 0, &[0x8900_0000, 0x0500_0001, 0x9000_0002]),
        // Command05 end-if on base 0x10 with an item from caller local 3.
        command(0x05, 0x10, &[(9903 << 14) | 1, 0]),
        // Command04 start with a base 0x06 stand-target condition, stand 1012.
        command(0x04, 3, &[0x0600_0007, 0xf400_0001, 0x4000_0003]),
        // Command0B stop without a condition.
        command(0x0b, 3, &[7]),
        command(0x00, 0, &[]),
    ]
    .concat();
    let scan = script_conditions(&evd(&words))?;
    assert_eq!(scan.stopped, None);
    let carriers: Vec<_> = scan
        .sites
        .iter()
        .map(|site| (site.carrier, site.id))
        .collect();
    assert_eq!(
        carriers,
        [
            (Carrier::Command(0x02), 0x89),
            (Carrier::Command(0x05), 0x10),
            (Carrier::Command(0x04), 0x06),
        ]
    );
    let forms: Vec<_> = scan.sites.iter().map(|site| site.form()).collect();
    // Facing selector 1 | orientation bit 3.
    assert_eq!(forms[0], ConditionForm::new(0x09, 0x9));
    assert_eq!(forms[1], ConditionForm::new(0x10, 2));
    // Stand class 4 (1012) on the 0x10 stand-target flag.
    assert_eq!(forms[2], ConditionForm::new(0x06, 0x14));
    assert!(ownership(forms[0]).is_ok());
    assert!(ownership(forms[2]).is_err());
    assert_eq!(
        character_references(0x89, scan.sites[0].operand),
        [1, 0x0205]
    );
    Ok(())
}
