use super::*;

fn input() -> DamageInput {
    DamageInput {
        attacker: DamageStats {
            level: 10,
            attack: 100,
            ..DamageStats::default()
        },
        target: DamageStats {
            level: 10,
            defence: 100,
            ..DamageStats::default()
        },
        owner: Some(DamageOwner::default()),
        attack: DamageAttack {
            power: 1.0,
            damage_type: 1,
            ..DamageAttack::default()
        },
        ..DamageInput::default()
    }
}

fn words(draws: &[u32]) -> io::Result<EngineRandom> {
    let mut table = [0; crate::rng::TABLE_WORDS];
    table[2..draws.len() + 2].copy_from_slice(draws);
    EngineRandom::from_state(table, 1)
}

fn assert_consumed(random: &EngineRandom, initial: &EngineRandom, count: usize) {
    let mut expected = initial.clone();
    for _ in 0..count {
        let _ = expected.draw();
    }
    assert_eq!(random.state(), expected.state());
}

#[test]
fn status2_uses_clamped_signed_core_stats_and_unsigned_integer_terms() {
    let core = CoreStats::from_base_bonus([[90, 10], [30, 3], [50, 1], [40, -1]]);
    let equipment = EquipmentStats {
        weapon_attack: 250,
        armour_defence: 40,
    };
    assert_eq!(
        Status2::calculate(core, equipment, false),
        Status2 {
            attack: 350,
            defence: 105,
            queer_resist: 6,
            dexterous: 6,
            luck: 4,
        }
    );
    assert_eq!(Status2::calculate(core, equipment, true).defence, 0);

    let capped = CoreStats::from_base_bonus([[i16::MAX, i16::MAX]; 4]);
    let derived = Status2::calculate(capped, equipment, false);
    assert_eq!(derived.attack, 999);
    assert_eq!(derived.defence, 999);
    assert_eq!(derived.dexterous, 148);
    assert_eq!(derived.queer_resist, 148);
    assert_eq!(derived.luck, 124);
    assert_eq!(
        CoreStats::from_base_bonus([[-20, 10]; 4]),
        CoreStats::default()
    );
}

#[test]
fn physical_hit_thresholds_include_equal_rolls_and_preserve_miss_result() -> io::Result<()> {
    for (difference, threshold) in [
        (1, 100),
        (0, 95),
        (-20, 95),
        (-21, 90),
        (-50, 90),
        (-51, 85),
        (-100, 85),
        (-101, 75),
    ] {
        let mut case = input();
        if difference > 0 {
            case.attacker.luck = difference as u16;
        } else {
            case.target.avoidance = (-difference) as u16;
        }
        let initial = words(&[threshold.min(99), 0, 0])?;
        let mut random = initial.clone();
        let result = calculate_damage(&case, &mut random)?;
        assert_eq!(result.damage, 24, "difference {difference}");
        assert_eq!(result.aux, 100);
        assert_consumed(&random, &initial, 3);

        if threshold < 99 {
            let initial = words(&[threshold + 1])?;
            let mut random = initial.clone();
            assert_eq!(
                calculate_damage(&case, &mut random)?,
                DamageResult {
                    damage: -1,
                    aux: -1,
                    element: 0,
                    critical: false,
                },
                "difference {difference}"
            );
            assert_consumed(&random, &initial, 1);
        }
    }
    Ok(())
}

#[test]
fn every_hit_check_bypass_omits_its_rng_draw() -> io::Result<()> {
    let base = input();
    let mut no_owner = base;
    no_owner.owner = None;
    let mut never_miss = base;
    never_miss.owner = Some(DamageOwner {
        never_miss: true,
        ..DamageOwner::default()
    });
    let mut nonphysical_class = base;
    nonphysical_class.attack.attack_class = 3;
    let mut flag = base;
    flag.attack.flags = 0x80;
    for case in [no_owner, never_miss, nonphysical_class, flag] {
        let initial = words(&[0, 0])?;
        let mut random = initial.clone();
        assert_eq!(calculate_damage(&case, &mut random)?.damage, 24);
        assert_consumed(&random, &initial, 2);
    }
    Ok(())
}

#[test]
fn common_tail_resolves_weapon_element_caps_chain_and_reports_unmultiplied_crit() -> io::Result<()>
{
    let mut case = input();
    case.attacker.dexterous = 10;
    case.attacker.equipment_element = 2;
    case.attacker.luck = 20;
    case.target.luck = 19;
    case.target.defence_element = 3;
    case.attack.element = 5;
    case.attack.power = 2.0;
    case.damage_chain = 500;
    case.volty = true;
    case.owner = Some(DamageOwner {
        never_miss: true,
        volty_damage_bonus: 50,
        ..DamageOwner::default()
    });
    let initial = words(&[0, 94])?;
    let mut random = initial.clone();
    let result = calculate_damage(&case, &mut random)?;
    // ((25 * .98 + 10) * 1.99 * 2 * 1.4 * 1.5), then truncate.
    assert_eq!(result.damage, 288);
    assert_eq!(result.aux, 100);
    assert_eq!(result.element, 2);
    // unsigned integer Luk/Lv: 20/10 - 19/10 + 94 = 95.
    assert!(result.critical);
    assert_consumed(&random, &initial, 2);

    case.damage_chain = 99;
    let mut random = initial;
    assert_eq!(calculate_damage(&case, &mut random)?, result);
    Ok(())
}

#[test]
fn guard_chain_and_guard_break_round_after_the_common_integer_damage() -> io::Result<()> {
    for (mode, guard_chain, damage) in [
        (DamageMode::Guarded, 0, 20),
        (DamageMode::Guarded, 1, 10),
        (DamageMode::Guarded, 2, 0),
        (DamageMode::Guarded, u32::MAX, 0),
        (DamageMode::GuardBroken, 0, 79),
    ] {
        let mut case = input();
        case.attacker.attack = 200;
        case.attack.damage_type = 5;
        case.mode = mode;
        case.guard_chain = guard_chain;
        let initial = words(&[0])?;
        let mut random = initial.clone();
        let result = calculate_damage(&case, &mut random)?;
        assert_eq!(result.damage, damage);
        assert_eq!(result.aux, 200);
        assert!(!result.critical);
        assert_consumed(&random, &initial, 1);
    }
    Ok(())
}

#[test]
fn elements_change_damage_for_matching_opposed_and_other_pairs() -> io::Result<()> {
    for (attack, defence, damage) in [(1, 1, 49), (1, 4, 137), (2, 3, 137), (1, 2, 98), (0, 4, 98)]
    {
        let mut case = input();
        case.attack.damage_type = 5;
        case.attack.element = attack;
        case.target.defence_element = defence;
        let mut random = words(&[0, 0])?;
        assert_eq!(calculate_damage(&case, &mut random)?.damage, damage);
    }
    Ok(())
}

#[test]
fn guarded_scaled_damage_does_not_divide_by_level() -> io::Result<()> {
    let mut case = input();
    case.attack.damage_type = 5;
    case.attacker.level = 0;
    case.target.level = 0;
    case.mode = DamageMode::Guarded;
    let mut random = words(&[0])?;
    assert_eq!(calculate_damage(&case, &mut random)?.damage, 10);
    Ok(())
}

#[test]
fn seeded_branches_preserve_exact_rng_state() -> io::Result<()> {
    let mut normal = input();
    normal.attacker.attack = 999;
    normal.target.defence = 0;
    let mut never_miss = normal;
    never_miss.owner = Some(DamageOwner {
        never_miss: true,
        ..DamageOwner::default()
    });
    let mut no_owner = normal;
    no_owner.owner = None;
    let mut guard = never_miss;
    guard.mode = DamageMode::Guarded;
    let mut floor = input();
    floor.attack.damage_type = 5;
    floor.attacker.attack = 0;
    let mut fixed = input();
    fixed.attack.damage_type = 4;
    fixed.attack.power = 17.9;
    let mut none = input();
    none.attack.damage_type = 0;
    let mut miss = input();
    miss.target.avoidance = 101;
    for (seed, case, expected_damage, count) in [
        (7, normal, 504, 3),
        (7, never_miss, 502, 2),
        (7, no_owner, 502, 2),
        (7, guard, 51, 1),
        (7, floor, 1, 3),
        (7, fixed, 17, 0),
        (7, none, 0, 0),
        (1, miss, -1, 1),
    ] {
        let initial = EngineRandom::from_seed(seed);
        let mut random = initial.clone();
        assert_eq!(
            calculate_damage(&case, &mut random)?.damage,
            expected_damage
        );
        assert_consumed(&random, &initial, count);
    }
    Ok(())
}

#[test]
fn scaled_damage_rounds_before_truncation_and_before_the_fallback_draw() -> io::Result<()> {
    for (seed, attack, power, damage, cursor) in [
        (57, 561, 1.0, 550, 2),
        (0, 137, f32::from_bits(0x3c6c_a607), 1, 3),
    ] {
        let mut input = DamageInput::default();
        input.attacker.level = 1;
        input.target.level = 1;
        input.attacker.attack = attack;
        input.attack.damage_type = 5;
        input.attack.power = power;
        let mut rng = EngineRandom::from_seed(seed);
        assert_eq!(calculate_damage(&input, &mut rng)?.damage, damage);
        assert_eq!(rng.state().1, cursor);
    }
    Ok(())
}
