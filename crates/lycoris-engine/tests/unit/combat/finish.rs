use super::*;

fn character(team: u8, leader: bool, hero: bool) -> FinishCharacter {
    FinishCharacter {
        team,
        leader,
        hero,
        hp: 100,
        hp_max: 100,
        ..Default::default()
    }
}

fn roster() -> [FinishCharacter; 6] {
    let mut effect = character(1, true, false);
    effect.effect = true;
    [
        character(0, true, true),
        character(0, false, false),
        character(1, true, false),
        character(1, false, false),
        character(2, true, false),
        effect,
    ]
}

fn frame(characters: &[FinishCharacter]) -> FinishFrame<'_> {
    FinishFrame {
        characters,
        hero_action: Some(HeroActionEvidence {
            investigator: Some(FinishInvestigator::default()),
            action_status: 1,
        }),
        ..Default::default()
    }
}

fn check(code: u8, parameter: u32) -> FinishCheck {
    FinishCheck::new(
        [
            FinishCondition::new(code, parameter),
            FinishCondition::default(),
            FinishCondition::default(),
        ],
        false,
    )
}

fn evaluate(code: u8, parameter: u32, frame: &FinishFrame<'_>) -> FinishEvaluation {
    check(code, parameter).process(frame)
}

fn word(evaluation: &FinishEvaluation) -> Option<u16> {
    evaluation.result.map(FinishResult::word)
}

fn effects(evaluation: &FinishEvaluation) -> Vec<FinishEffect> {
    evaluation.effects.iter().copied().collect()
}

#[test]
fn unset_and_out_of_range_codes_never_create_a_finish_term() {
    for code in std::iter::once(0).chain(0x26..=0xff) {
        let mut state = check(code, u32::MAX);
        let result = state.process(&FinishFrame::default());
        assert_eq!(result.result, None, "code {code:#x}");
        assert!(result.effects.is_empty());
        assert_eq!(state.escape_enabled(), [false; 4]);
    }
}

#[test]
fn party_death_waits_for_action_completion_and_distinguishes_leaders() {
    let mut characters = roster();
    characters[0].hp = 0;
    characters[1].hp = 0;
    let input = frame(&characters);
    for code in [0x01, 0x03, 0x05, 0x0a, 0x0e, 0x0f, 0x15, 0x25] {
        assert_eq!(evaluate(code, 600, &input).result, None, "code {code:#x}");
    }
    for code in 0x16..=0x1f {
        assert_eq!(evaluate(code, 600, &input).result, None, "code {code:#x}");
    }

    characters[0].dying_process_finished = true;
    let input = frame(&characters);
    assert_eq!(evaluate(0x01, 0, &input).result, None); // The other party member is unfinished.
    for code in [0x03, 0x05, 0x0a, 0x0e, 0x0f, 0x15, 0x25] {
        assert_eq!(
            word(&evaluate(code, 600, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
    for code in 0x16..=0x1f {
        assert_eq!(
            word(&evaluate(code, 600, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
    characters[1].dying_process_finished = true;
    assert_eq!(word(&evaluate(0x01, 0, &frame(&characters))), Some(0x0101));
}

#[test]
fn enemy_leaders_team_one_and_all_other_teams_are_distinct_objectives() {
    let mut characters = roster();
    characters[2].dying_process_finished = true;
    let input = frame(&characters);
    for code in [0x08, 0x0b] {
        assert_eq!(
            word(&evaluate(code, 600, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
    for code in [0x02, 0x09, 0x0c, 0x0d, 0x0f, 0x10] {
        assert_eq!(evaluate(code, 600, &input).result, None, "code {code:#x}");
    }
    characters[3].dying_process_finished = true;
    assert_eq!(word(&evaluate(0x02, 0, &frame(&characters))), Some(0x0102));
    assert_eq!(evaluate(0x09, 0, &frame(&characters)).result, None);
    characters[4].dying_process_finished = true;
    // The living effect object never prevents a wipe objective from succeeding.
    for code in [0x09, 0x0c, 0x0d, 0x0f, 0x10] {
        assert_eq!(
            word(&evaluate(code, 600, &frame(&characters))),
            Some(0x0100 | u16::from(code))
        );
    }
}

#[test]
fn empty_death_sets_succeed_but_empty_escape_sets_do_not() {
    let input = FinishFrame::default();
    for code in [0x01, 0x02, 0x03, 0x05, 0x08, 0x09, 0x0a, 0x0b, 0x0c] {
        assert_eq!(
            word(&evaluate(code, 0, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
    for code in [0x06, 0x07, 0x24] {
        assert_eq!(evaluate(code, 0, &input).result, None);
    }

    let mut only_effect = character(0, true, true);
    only_effect.effect = true;
    assert_eq!(
        word(&evaluate(0x03, 0, &frame(&[only_effect]))),
        Some(0x0103)
    );
}

#[test]
fn escape_requires_every_selected_character_and_latches_result_bit() {
    let mut characters = roster();
    characters[0].escaped = true;
    for code in [0x05, 0x06, 0x24] {
        assert_eq!(evaluate(code, 0, &frame(&characters)).result, None);
    }
    characters[1].escaped = true;
    for code in [0x05, 0x06, 0x24] {
        let result = evaluate(code, 0, &frame(&characters));
        assert_eq!(word(&result), Some(0x8100 | u16::from(code)));
        assert_eq!(effects(&result), [FinishEffect::LatchEscaped]);
    }

    characters[2].escaped = true;
    assert_eq!(word(&evaluate(0x0b, 0, &frame(&characters))), Some(0x810b));
    assert_eq!(evaluate(0x07, 0, &frame(&characters)).result, None);
    characters[3].escaped = true;
    assert_eq!(word(&evaluate(0x07, 0, &frame(&characters))), Some(0x8107));
    assert_eq!(evaluate(0x0c, 0, &frame(&characters)).result, None); // Team 2 is still present.
    characters[4].escaped = true;
    assert_eq!(word(&evaluate(0x0c, 0, &frame(&characters))), Some(0x810c));
}

#[test]
fn dead_or_escaped_does_not_union_partial_death_and_escape_sets() {
    let mut characters = roster();
    characters[2].dying_process_finished = true;
    characters[3].escaped = true;
    characters[4].escaped = true;
    assert_eq!(evaluate(0x0c, 0, &frame(&characters)).result, None);
    // Code 0x0C is OR(all died, all escaped), not all(died OR escaped).
    characters[2].escaped = true;
    assert_eq!(word(&evaluate(0x0c, 0, &frame(&characters))), Some(0x810c));
}

#[test]
fn all_terms_run_in_a_satisfied_list_before_later_lists_are_skipped() {
    let mut characters = roster();
    for character in &mut characters[..5] {
        character.escaped = true;
    }
    let result = evaluate(0x24, 0, &frame(&characters));
    assert_eq!(word(&result), Some(0x8124));
    assert_eq!(
        effects(&result),
        [FinishEffect::LatchEscaped, FinishEffect::LatchEscaped]
    );

    let mut input = frame(&characters);
    input.elapsed = 600.0;
    input
        .hero_action
        .as_mut()
        .unwrap()
        .investigator
        .as_mut()
        .unwrap()
        .flags = 0x10;
    let result = evaluate(0x16, 600, &input);
    assert_eq!(word(&result), Some(0x0116));
    assert_eq!(
        effects(&result),
        [
            FinishEffect::WriteCountdown(CountdownValue::Known(0)),
            FinishEffect::AnnulHeroChain,
        ]
    );

    let mut state = FinishCheck::new(
        [
            FinishCondition::new(0x24, 0),
            FinishCondition::new(0x04, 10),
            FinishCondition::default(),
        ],
        true,
    );
    let result = state.process(&input);
    assert_eq!(word(&result), Some(0x8124));
    assert_eq!(state.countdown(), Some(CountdownValue::Known(10))); // List 2 did not run.
}

#[test]
fn result_priority_and_codes_follow_selected_lists_before_fixed_hero_death() {
    let mut characters = roster();
    for character in &mut characters[..5] {
        character.dying_process_finished = true;
    }
    let input = frame(&characters);
    let mut state = FinishCheck::new(
        [
            FinishCondition::new(0x09, 0),
            FinishCondition::new(0x01, 0),
            FinishCondition::new(0x03, 0),
        ],
        true,
    );
    assert_eq!(word(&state.process(&input)), Some(0x0109));

    let mut second = FinishCheck::new(
        [
            FinishCondition::default(),
            FinishCondition::new(0x01, 0),
            FinishCondition::new(0x03, 0),
        ],
        true,
    );
    assert_eq!(word(&second.process(&input)), Some(0x0201));

    let mut third = FinishCheck::new(
        [
            FinishCondition::default(),
            FinishCondition::default(),
            FinishCondition::new(0x03, 0),
        ],
        true,
    );
    assert_eq!(word(&third.process(&input)), Some(0x0303));

    let mut fixed = FinishCheck::new([FinishCondition::default(); 3], true);
    assert_eq!(word(&fixed.process(&input)), Some(0x0400));
    let mut absent_at_init = FinishCheck::new([FinishCondition::default(); 3], false);
    assert_eq!(absent_at_init.process(&input).result, None);
    assert_eq!(word(&fixed.process(&FinishFrame::default())), Some(0x0400));
}

#[test]
fn fixed_hero_death_suppresses_an_earlier_escape_latch_without_clearing_it() {
    let mut characters = roster();
    characters[0].escaped = true;
    characters[1].escaped = true;
    let mut state = FinishCheck::new(
        [
            FinishCondition::new(0x06, 0),
            FinishCondition::default(),
            FinishCondition::default(),
        ],
        true,
    );
    assert_eq!(word(&state.process(&frame(&characters))), Some(0x8106));
    characters[0].escaped = false;
    characters[0].dying_process_finished = true;
    let result = state.process(&frame(&characters));
    assert_eq!(word(&result), Some(0x0400));
    assert!(!result.result.unwrap().escaped);
    assert!(state.escaped());
}

#[test]
fn escape_permission_flags_are_setup_properties_for_flee_ball() {
    for code in [0x05, 0x06] {
        assert_eq!(check(code, 0).escape_enabled(), [true, false, false, false]);
    }
    for code in [0x07, 0x0b] {
        assert_eq!(check(code, 0).escape_enabled(), [false, true, false, false]);
    }
    assert_eq!(check(0x0c, 0).escape_enabled(), [false, true, true, true]);
    assert_eq!(check(0x24, 0).escape_enabled(), [true, true, false, false]);
    let state = FinishCheck::new(
        [
            FinishCondition::new(0x06, 0),
            FinishCondition::new(0x0c, 0),
            FinishCondition::default(),
        ],
        true,
    );
    assert_eq!(state.escape_enabled(), [true; 4]);
}

#[test]
fn countdown_init_and_each_visited_time_term_write_in_native_order() {
    let conditions = [
        FinishCondition::new(0x04, 100),
        FinishCondition::new(0x04, 200),
        FinishCondition::new(0x04, 300),
    ];
    let mut state = FinishCheck::new(conditions, false);
    assert_eq!(state.countdown(), Some(CountdownValue::Known(300)));
    assert_eq!(
        state.initial_effects().iter().copied().collect::<Vec<_>>(),
        [
            FinishEffect::WriteCountdown(CountdownValue::Known(100)),
            FinishEffect::WriteCountdown(CountdownValue::Known(200)),
            FinishEffect::WriteCountdown(CountdownValue::Known(300)),
        ]
    );
    let characters = roster();
    let mut input = frame(&characters);
    input.elapsed = 1.75;
    let result = state.process(&input);
    assert_eq!(result.result, None);
    assert_eq!(
        effects(&result),
        [
            FinishEffect::WriteCountdown(CountdownValue::Known(98)),
            FinishEffect::WriteCountdown(CountdownValue::Known(198)),
            FinishEffect::WriteCountdown(CountdownValue::Known(298)),
        ]
    );
    input.elapsed = 100.0;
    let result = state.process(&input);
    assert_eq!(word(&result), Some(0x0104));
    assert_eq!(
        effects(&result),
        [FinishEffect::WriteCountdown(CountdownValue::Known(0))]
    );
    assert_eq!(state.countdown(), Some(CountdownValue::Known(0)));
}

#[test]
fn every_time_objective_uses_inclusive_limit_and_full_unsigned_parameter() {
    let characters = roster();
    let mut input = frame(&characters);
    let codes = [0x04, 0x0d, 0x0e, 0x0f, 0x15]
        .into_iter()
        .chain(0x16..=0x1f);
    for code in codes {
        input.elapsed = 599.75;
        assert_eq!(evaluate(code, 600, &input).result, None, "code {code:#x}");
        input.elapsed = 600.0;
        assert_eq!(
            word(&evaluate(code, 600, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
    input.elapsed = 0.0;
    assert_eq!(word(&evaluate(0x04, 0, &input)), Some(0x0104));
    input.elapsed = 1.0;
    assert_eq!(evaluate(0x04, 0x0001_0000, &input).result, None);
    input.elapsed = 16_777_216.0;
    // The unsigned parameter is converted to f32 before the comparison.
    assert_eq!(word(&evaluate(0x04, 16_777_217, &input)), Some(0x0104));
}

#[test]
fn countdown_float_conversion_boundaries_are_explicit() {
    let characters = roster();
    let mut input = frame(&characters);
    input.elapsed = 100.75;
    assert_eq!(
        effects(&evaluate(0x04, 100, &input)),
        [FinishEffect::WriteCountdown(CountdownValue::Known(0)),]
    );
    for elapsed in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        input.elapsed = elapsed;
        assert!(matches!(
            effects(&evaluate(0x04, 100, &input))[0],
            FinishEffect::WriteCountdown(CountdownValue::UnqualifiedConversion { .. })
        ));
    }
    input.elapsed = 0.0;
    assert_eq!(
        check(0x04, u32::MAX).countdown(),
        Some(CountdownValue::Known(-1))
    );
    assert!(matches!(
        effects(&evaluate(0x04, u32::MAX, &input))[0],
        FinishEffect::WriteCountdown(CountdownValue::UnqualifiedConversion { .. })
    ));
}

#[test]
fn hero_boolean_objectives_read_distinct_investigator_bits_without_committing() {
    let characters = roster();
    for (code, flag) in [(0x10, 1), (0x11, 8), (0x15, 2), (0x15, 4), (0x25, 0x20)] {
        let mut input = frame(&characters);
        input.hero_action.as_mut().unwrap().action_status = 0x0d;
        assert_eq!(evaluate(code, 600, &input).result, None);
        input
            .hero_action
            .as_mut()
            .unwrap()
            .investigator
            .as_mut()
            .unwrap()
            .flags = flag;
        let result = evaluate(code, 600, &input);
        assert_eq!(word(&result), Some(0x0100 | u16::from(code)));
        assert!(
            !result
                .effects
                .iter()
                .any(|effect| *effect == FinishEffect::AnnulHeroChain)
        );
    }
    let mut input = frame(&characters);
    input
        .hero_action
        .as_mut()
        .unwrap()
        .investigator
        .as_mut()
        .unwrap()
        .flags = 8;
    assert_eq!(evaluate(0x25, 600, &input).result, None); // Using Volty is not being its target.
    input
        .hero_action
        .as_mut()
        .unwrap()
        .investigator
        .as_mut()
        .unwrap()
        .flags = 0x20;
    assert_eq!(evaluate(0x11, 600, &input).result, None);
}

#[test]
fn hero_counter_objectives_commit_even_while_action_status_delays_finish() {
    let characters = roster();
    for code in [0x12, 0x13, 0x14] {
        let mut input = frame(&characters);
        let investigator = input
            .hero_action
            .as_mut()
            .unwrap()
            .investigator
            .as_mut()
            .unwrap();
        investigator.guard_breaks = 3;
        investigator.guard_revenges = 3;
        investigator.best_chain = 3;
        assert_eq!(evaluate(code, 4, &input).result, None);
        let result = evaluate(code, 0xa1b2_0003, &input);
        assert_eq!(word(&result), Some(0x0100 | u16::from(code)));
        assert_eq!(effects(&result), [FinishEffect::AnnulHeroChain]);
        input.hero_action.as_mut().unwrap().action_status = 0x0d;
        let mut state = check(code, 3);
        for _ in 0..2 {
            let result = state.process(&input);
            assert_eq!(result.result, None);
            assert_eq!(effects(&result), [FinishEffect::AnnulHeroChain]);
        }
        let investigator = input
            .hero_action
            .as_mut()
            .unwrap()
            .investigator
            .as_mut()
            .unwrap();
        investigator.guard_breaks = 255;
        investigator.guard_revenges = 255;
        investigator.best_chain = 255;
        assert!(evaluate(code, 256, &input).effects.is_empty());
    }
    assert_eq!(
        effects(&evaluate(0x12, 0, &frame(&characters))),
        [FinishEffect::AnnulHeroChain]
    );
}

#[test]
fn attack_restrictions_cover_all_ten_attack_ids_and_ignore_other_word_bits() {
    let characters = roster();
    for allowed in 0..10 {
        let code = 0x16 + allowed;
        let mut input = frame(&characters);
        let investigator = input
            .hero_action
            .as_mut()
            .unwrap()
            .investigator
            .as_mut()
            .unwrap();
        investigator.used_attacks = (1 << allowed) | (1 << 10) | (1 << 31);
        assert_eq!(
            evaluate(code, 600, &input).result,
            None,
            "allowed attack {allowed}"
        );
        input
            .hero_action
            .as_mut()
            .unwrap()
            .investigator
            .as_mut()
            .unwrap()
            .used_attacks |= 1 << ((allowed + 1) % 10);
        let result = evaluate(code, 600, &input);
        assert_eq!(word(&result), Some(0x0100 | u16::from(code)));
        assert_eq!(
            effects(&result),
            [
                FinishEffect::WriteCountdown(CountdownValue::Known(600)),
                FinishEffect::AnnulHeroChain,
            ]
        );

        for flag in [8, 0x10] {
            let hero = input.hero_action.as_mut().unwrap();
            hero.investigator.as_mut().unwrap().used_attacks = 0;
            hero.investigator.as_mut().unwrap().flags = flag;
            hero.action_status = 0x0d;
            let result = evaluate(code, 600, &input);
            assert_eq!(result.result, None);
            assert_eq!(
                effects(&result),
                [
                    FinishEffect::WriteCountdown(CountdownValue::Known(600)),
                    FinishEffect::AnnulHeroChain,
                ]
            );
        }
    }
}

#[test]
fn missing_hero_and_failed_investigator_allocation_have_different_semantics() {
    let characters = roster();
    let codes = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x25]
        .into_iter()
        .chain(0x16..=0x1f);
    for code in codes {
        let mut input = frame(&characters);
        input.hero_action = None;
        assert_eq!(evaluate(code, 600, &input).result, None, "code {code:#x}");
        input.hero_action = Some(HeroActionEvidence {
            investigator: None,
            action_status: 0x0d,
        });
        let result = evaluate(code, 600, &input);
        assert_eq!(word(&result), Some(0x0100 | u16::from(code)));
        assert!(
            !result
                .effects
                .iter()
                .any(|effect| *effect == FinishEffect::AnnulHeroChain)
        );
    }
}

#[test]
fn hp_objectives_require_field_lookup_and_link_then_use_strict_percent_comparison() {
    let mut characters = roster();
    let class_ids = [1, 0x0a, 0xa1, 0x9f];
    for (index, class_id) in class_ids.into_iter().enumerate() {
        let code = 0x20 + index as u8;
        characters[0].hp = 50;
        characters[0].hp_max = 100;
        let mut input = frame(&characters);
        assert_eq!(evaluate(code, 51, &input).result, None);
        let unlinked = [FieldClassEvidence {
            class_id,
            battle_character: None,
        }];
        input.field_classes = &unlinked;
        assert_eq!(evaluate(code, 51, &input).result, None);
        let linked = [FieldClassEvidence {
            class_id,
            battle_character: Some(0),
        }];
        input.field_classes = &linked;
        assert_eq!(evaluate(code, 50, &input).result, None);
        assert_eq!(
            word(&evaluate(code, 0xffff_0033, &input)),
            Some(0x0100 | u16::from(code))
        );
        assert_eq!(evaluate(code, 0, &input).result, None);

        characters[0].hp_max = 0;
        let mut input = frame(&characters);
        input.field_classes = &linked;
        assert_eq!(
            word(&evaluate(code, 0, &input)),
            Some(0x0100 | u16::from(code))
        );
    }
}

#[test]
fn hp_values_are_unsigned_and_percent_parameters_are_not_clamped() {
    let mut characters = roster();
    characters[0].hp = 0x8000_0000;
    characters[0].hp_max = 0xffff_ffff;
    let linked = [FieldClassEvidence {
        class_id: 1,
        battle_character: Some(0),
    }];
    let mut input = frame(&characters);
    input.field_classes = &linked;
    assert_eq!(evaluate(0x20, 50, &input).result, None);
    assert_eq!(word(&evaluate(0x20, 51, &input)), Some(0x0120));
    characters[0].hp = 100;
    characters[0].hp_max = 100;
    let mut input = frame(&characters);
    input.field_classes = &linked;
    assert_eq!(word(&evaluate(0x20, 101, &input)), Some(0x0120));
}

#[test]
fn native_must_byte_resets_the_accumulator_only_on_exact_one() {
    let characters = roster();
    let mut state = check(0x0f, 0); // Time succeeds, but living enemies and hero do not.
    state.lists[0].must[1] = 1;
    let result = state.process(&frame(&characters));
    assert_eq!(result.result, None);
    assert_eq!(
        effects(&result),
        [FinishEffect::WriteCountdown(CountdownValue::Known(0))]
    );
    state.lists[0].must[1] = 2;
    assert_eq!(word(&state.process(&frame(&characters))), Some(0x010f));

    state.lists[0].must[1] = 1;
    state.lists[0].terms[2] = Some(FinishTerm::TimePassing(0));
    assert_eq!(word(&state.process(&frame(&characters))), Some(0x010f));
}

#[test]
fn unsupported_hero_action_cases_follow_the_native_true_default() {
    let characters = roster();
    for case in 8..=u8::MAX {
        let mut state = check(0, 0);
        state.lists[0].terms[0] = Some(FinishTerm::HeroAction {
            case,
            threshold: u16::MAX,
        });
        let result = state.process(&frame(&characters));
        assert_eq!(word(&result), Some(0x0100));
        assert!(result.effects.is_empty());
    }
}

#[test]
fn reset_clears_native_latches_and_recreates_setup_writes_deterministically() {
    let mut characters = roster();
    characters[0].escaped = true;
    characters[1].escaped = true;
    let mut state = check(0x06, 0);
    assert_eq!(word(&state.process(&frame(&characters))), Some(0x8106));
    let conditions = [
        FinishCondition::new(0x04, 600),
        FinishCondition::default(),
        FinishCondition::default(),
    ];
    let reset_effects = state.reset(conditions, true);
    assert!(!state.escaped());
    assert_eq!(state.escape_enabled(), [false; 4]);
    assert_eq!(state.conditions(), &conditions);
    assert_eq!(state.countdown(), Some(CountdownValue::Known(600)));
    assert_eq!(
        reset_effects.iter().copied().collect::<Vec<_>>(),
        [FinishEffect::WriteCountdown(CountdownValue::Known(600)),]
    );
    let mut restored = state.clone();
    let mut input = frame(&characters);
    input.elapsed = 25.5;
    assert_eq!(state.process(&input), restored.process(&input));
    assert_eq!(state, restored);
    assert_eq!(state.retained_bytes(), 0);
}

#[test]
fn digest_words_include_settings_hero_list_and_mutable_latches() {
    fn digest(state: &FinishCheck) -> Vec<u32> {
        let mut words = Vec::new();
        state.fold_digest(&mut |word| words.push(word));
        words
    }
    let conditions = [
        FinishCondition::new(0x06, 0),
        FinishCondition::default(),
        FinishCondition::default(),
    ];
    let mut state = FinishCheck::new(conditions, false);
    let original = digest(&state);
    assert_eq!(original, digest(&state.clone()));
    assert_ne!(original, digest(&FinishCheck::new(conditions, true)));
    let mut characters = roster();
    characters[0].escaped = true;
    characters[1].escaped = true;
    state.process(&frame(&characters));
    assert_ne!(original, digest(&state));

    let mut countdown = check(0x04, 600);
    let initial = digest(&countdown);
    let mut input = frame(&characters);
    input.elapsed = 100.0;
    countdown.process(&input);
    assert_ne!(initial, digest(&countdown));
    assert_ne!(digest(&check(0x04, 600)), digest(&check(0x04, 601)));
}
