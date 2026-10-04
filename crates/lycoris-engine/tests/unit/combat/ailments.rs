use super::*;

fn observation(motion: u32, busy: bool) -> AilmentObservation {
    AilmentObservation {
        effect_motion: motion,
        effect_motion_busy: busy,
        owner_attached: true,
        ..Default::default()
    }
}

#[test]
fn poison_waits_for_onset_number_not_the_following_loop_to_end() {
    let mut control = AilmentControl::new(6, false).unwrap();
    let start = control.run(1.0, true, observation(0, false)).unwrap();
    assert!(start.contains(&AilmentOp::MakeEffect {
        number: 0xfa8,
        animation: 1
    }));
    assert!(start.contains(&motion(1, 7, 0, 1.0)));
    assert!(start.contains(&motion(2, 6, -1, 1.0)));
    assert!(!control.effective());
    control.run(1.0, true, observation(1, true)).unwrap();
    assert!(!control.effective());
    let activated = control.run(1.0, true, observation(2, true)).unwrap();
    assert_eq!(activated, [AilmentOp::Synchronize([4, 2, 0, 1])]);
    assert!(control.effective());
    assert_eq!(control.elapsed, 3.0);
}

#[test]
fn fire_and_death_use_inherited_effectiveness_without_an_onset_gate() {
    for q in [4, 10] {
        let mut control = AilmentControl::new(q, false).unwrap();
        assert!(control.effective());
        control.run(1.0, true, observation(1, true)).unwrap();
        assert!(control.effective());
        control.set_neglect(true);
        assert!(!control.effective());
    }
    let mut fire = AilmentControl::new(4, false).unwrap();
    fire.run(1.0, true, observation(0, false)).unwrap();
    for _ in 0..5 {
        fire.run(1.0, true, observation(0, false)).unwrap();
    }
    assert_eq!(fire.stage, 1);
}

#[test]
fn paralysis_waits_for_visual_motion_and_only_holds_after_it_finishes() {
    let mut control = AilmentControl::new(1, false).unwrap();
    control.run(1.0, true, observation(0, false)).unwrap();
    assert!(
        !control
            .run(1.0, true, observation(0, true))
            .unwrap()
            .contains(&AilmentOp::Persistence(true))
    );
    assert_eq!(
        control.run(1.0, true, observation(0, false)).unwrap(),
        [AilmentOp::Persistence(true)]
    );
    assert!(
        control
            .delete(true)
            .contains(&AilmentOp::Persistence(false))
    );
}

#[test]
fn bind_freezes_without_particle_halt_and_restores_palette_on_cure() {
    let mut control = AilmentControl::new(7, false).unwrap();
    control.run(1.0, true, observation(0, false)).unwrap();
    assert_eq!(
        control.run(1.0, true, observation(0, false)).unwrap(),
        [AilmentOp::OwnerFreeze {
            enabled: true,
            exclude_particles: true
        }]
    );
    let cure = control.delete(true);
    assert!(cure.contains(&AilmentOp::OwnerFreeze {
        enabled: false,
        exclude_particles: true
    }));
    assert!(cure.contains(&AilmentOp::Palette {
        index: 4,
        value: 0.0,
        immediate: false
    }));
    assert_eq!(
        cure.last(),
        Some(&AilmentOp::ReleaseEffect {
            finish_animation: true
        })
    );
}

#[test]
fn carried_freeze_uses_fast_onset_without_replaying_voice_sound() {
    let mut control = AilmentControl::new(3, true).unwrap();
    let ops = control.run(1.0, false, observation(0, false)).unwrap();
    assert!(ops.contains(&motion(1, 7, 0, 1000.0)));
    assert!(!ops.iter().any(|op| matches!(op, AilmentOp::Sound(_))));
    assert_eq!(control.elapsed, 0.0);
}

#[test]
fn death_initialization_and_deletion_toggle_actual_collision() {
    let mut control = AilmentControl::new(10, false).unwrap();
    assert_eq!(
        control.initialize(),
        [
            AilmentOp::ClearTeamTactics,
            AilmentOp::CollisionEnabled(false),
            AilmentOp::AbortBattleEffects
        ]
    );
    assert!(control.initialize().is_empty());
    assert_eq!(
        control.delete(true),
        [
            AilmentOp::CollisionEnabled(true),
            AilmentOp::ReleaseEffect {
                finish_animation: true
            }
        ]
    );
}

#[test]
fn model_change_waits_for_actual_attachment_then_reapplies_frozen_owner() {
    let mut control = AilmentControl::new(5, false).unwrap();
    control.stage = 3;
    let detached = AilmentObservation {
        owner_model_generation: 1,
        owner_attached: false,
        ..Default::default()
    };
    assert!(control.run(1.0, false, detached).unwrap().is_empty());
    let ops = control
        .run(
            1.0,
            false,
            AilmentObservation {
                owner_attached: true,
                ..detached
            },
        )
        .unwrap();
    assert!(ops.contains(&AilmentOp::OwnerFreeze {
        enabled: true,
        exclude_particles: false
    }));
    assert!(ops.contains(&AilmentOp::Palette {
        index: 3,
        value: 1.0,
        immediate: true
    }));
    assert!(
        control
            .run(
                1.0,
                false,
                AilmentObservation {
                    owner_attached: true,
                    ..detached
                }
            )
            .unwrap()
            .is_empty()
    );
}

// Append within tests/unit/combat/ailments.rs (the existing `use super::*`
// provides the pure controller and the qualified arithmetic helpers).
// Native evidence: USA387F10 (poison), 3B3690..3B36E8 (fire),
// constructors3B2A60/3B3800, and inherited Process3B5690.

#[test]
fn native_poison_damage_uses_status_level_then_one_of_three_rolls() -> std::io::Result<()> {
    // These are the unsigned level byte and already-drawn Random(3) lane,
    // not HP or HPMax. Random draw order is exercised by the live World test.
    for (level, roll, expected) in [
        (0, 0, 0),
        (0, 2, 2),
        (1, 0, 1),
        (1, 2, 3),
        (5, 0, 1),
        (10, 1, 3),
        (14, 2, 5),
        (255, 0, 51),
        (255, 2, 53),
    ] {
        assert_eq!(
            poison_damage(level, roll)?,
            expected,
            "level={level} roll={roll}"
        );
    }
    assert_eq!(
        poison_damage(10, 3).err().map(|error| error.kind()),
        Some(std::io::ErrorKind::InvalidData),
    );
    Ok(())
}

#[test]
fn native_fire_damage_keeps_mul_then_add_rounding_at_hundred_hp_boundaries() -> std::io::Result<()>
{
    // Native coefficient3C23D70A and bias3F7D70A4, with RTZ after MUL.S and
    // after ADD.S. Nearest host arithmetic would give2/3 for101/201.
    for (hp_max, expected) in [
        (0, 0),
        (1, 1),
        (99, 1),
        (100, 1),
        (101, 1),
        (199, 2),
        (200, 2),
        (201, 2),
        (9999, 100),
        (0x7fff_ffff, 21_474_834),
    ] {
        assert_eq!(fire_damage(hp_max)?, expected, "hp_max={hp_max}");
    }
    Ok(())
}

#[test]
fn native_unsigned_cvt_s_w_preserves_the_high_bit_split_and_rtz() {
    // The high-bit path converts ((word>>1)|(word&1)) as signed, then doubles;
    // it does not reinterpret a negative word or round UINT_MAX to2^32.
    for (word, expected_bits) in [
        (0, 0x0000_0000),
        (1, 0x3f80_0000),
        (0x00ff_ffff, 0x4b7f_ffff),
        (0x0100_0000, 0x4b80_0000),
        (0x0100_0001, 0x4b80_0000),
        (0x7fff_ffff, 0x4eff_ffff),
        (0x8000_0000, 0x4f00_0000),
        (0x8000_0001, 0x4f00_0000),
        (0xffff_ffff, 0x4f7f_ffff),
    ] {
        assert_eq!(
            unsigned_float(word).to_bits(),
            expected_bits,
            "word={word:08x}"
        );
    }
}

#[test]
fn ailment_intervals_belong_to_the_native_subclass_and_survive_the_onset_split()
-> std::io::Result<()> {
    let mut poison = AilmentControl::new(6, false)?;
    let fire = AilmentControl::new(4, false)?;
    let death = AilmentControl::new(10, false)?;
    assert_eq!(
        (
            poison.poison_timer,
            poison.fire_timer,
            poison.fire_jump_timer
        ),
        (180.0, 0.0, 0.0)
    );
    assert_eq!(
        (fire.poison_timer, fire.fire_timer, fire.fire_jump_timer),
        (0.0, 60.0, 180.0)
    );
    assert_eq!(
        (death.poison_timer, death.fire_timer, death.fire_jump_timer),
        (0.0, 0.0, 0.0)
    );

    poison.run_onset(observation(0, false));
    assert!(!poison.effective());
    poison.run_onset(observation(1, true));
    assert!(!poison.effective());
    poison.run_onset(observation(2, true));
    assert!(poison.effective());
    assert_eq!(poison.poison_timer, 180.0);
    assert_eq!(poison.elapsed, 0.0);
    // Damage and its KO response are deliberately absent from this pure
    // onset call. The World tests exercise timer reset/overshoot and early KO.
    Ok(())
}

#[test]
fn inherited_elapsed_uses_native_add_while_neglect_suppresses_effectiveness() -> std::io::Result<()>
{
    let mut poison = AilmentControl::new(6, false)?;
    poison.stage = 2;
    poison.elapsed = 10.0;
    poison.neglect = true;
    assert!(!poison.effective());
    assert!(
        poison
            .run_base(1.0, false, observation(2, true))?
            .is_empty()
    );
    assert_eq!(poison.elapsed.to_bits(), 10.0f32.to_bits());
    assert!(poison.run_base(0.1, true, observation(2, true))?.is_empty());
    assert_eq!(poison.elapsed.to_bits(), 0x4121_9999);
    assert_eq!(poison.poison_timer, 180.0);
    Ok(())
}

#[test]
fn ailment_checkpoint_digest_distinguishes_each_retained_periodic_timer() -> std::io::Result<()> {
    fn words(control: &AilmentControl) -> Vec<u32> {
        let mut out = Vec::new();
        control.fold_digest(&mut |word| out.push(word));
        out
    }
    let fire = AilmentControl::new(4, true)?;
    let baseline = words(&fire);
    assert_eq!(words(&fire.clone()), baseline);
    let mut reaction_due = fire.clone();
    reaction_due.fire_jump_timer = -0.5;
    assert_ne!(words(&reaction_due), baseline);
    let mut damage_due = fire.clone();
    damage_due.fire_timer = -0.5;
    assert_ne!(words(&damage_due), baseline);
    assert_ne!(words(&reaction_due), words(&damage_due));
    let poison = AilmentControl::new(6, true)?;
    let mut poison_due = poison.clone();
    poison_due.poison_timer = -0.5;
    assert_ne!(words(&poison_due), words(&poison));
    Ok(())
}
