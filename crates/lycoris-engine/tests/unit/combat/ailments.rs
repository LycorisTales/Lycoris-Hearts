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

#[test]
fn myopia_places_its_effect_only_while_look_is_resolved() -> std::io::Result<()> {
    // USA Myopia::Process 3B1D00: stage0 MakeEffect(0xFAA), sound 0x50, then
    // the LOOK placement (3B1FA0) while +0x24 is live. ModelingChanged
    // 3B5C20 clears LOOK; ModelingChangeFinished 3B5C50 only resolves it
    // again after base Process (3B56A0) sees the owner attached. Neither it
    // nor SetNeglect 3B1C90 touches the mosaic filter or places the effect.
    let seen = |generation: u32, attached: bool| AilmentObservation {
        owner_attached: attached,
        owner_model_generation: generation,
        ..Default::default()
    };
    let mut control = AilmentControl::new(8, false)?;
    let onset = control.run_onset(seen(0, true));
    for op in [
        AilmentOp::MakeEffect {
            number: 0xfaa,
            animation: 1,
        },
        AilmentOp::VisualSetup(8),
        AilmentOp::Sound(0x50),
    ] {
        assert!(onset.contains(&op), "{op:?}");
    }
    assert_eq!(onset.last(), Some(&AilmentOp::VisualRun(8)));
    assert_eq!(control.run_onset(seen(0, true)), [AilmentOp::VisualRun(8)]);
    assert!(control.effective());
    // The owner's model changes: no placement until reattachment finishes.
    assert!(control.run_onset(seen(1, false)).is_empty());
    assert!(control.run_model_change(seen(1, false)).is_empty());
    assert!(control.run_onset(seen(1, false)).is_empty());
    assert!(control.run_onset(seen(1, true)).is_empty());
    assert_eq!(
        control.run_model_change(seen(1, true)),
        [AilmentOp::Synchronize([0; 4]), AilmentOp::Scale(1)]
    );
    assert_eq!(control.run_onset(seen(1, true)), [AilmentOp::VisualRun(8)]);
    assert_eq!(control.set_neglect(true), [AilmentOp::VisualNeglect(true)]);
    assert_eq!(
        control.set_neglect(false),
        [AilmentOp::VisualNeglect(false)]
    );
    Ok(())
}
