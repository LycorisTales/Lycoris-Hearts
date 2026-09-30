use super::*;

#[test]
fn adsr_fields_follow_the_spu2_register_layout() {
    let decoded = Adsr::decode(0x053f, 0x5fc3);
    assert_eq!(decoded.attack_mode, 0);
    assert_eq!(decoded.attack_shift, 1);
    assert_eq!(decoded.attack_step, 1);
    assert_eq!(decoded.decay_shift, 3);
    assert_eq!(decoded.sustain_level, 0x8000);
    assert_eq!(decoded.sustain_mode, 0);
    assert_eq!(decoded.sustain_down, 1);
    assert_eq!(decoded.sustain_shift, 0x1f);
    assert_eq!(decoded.sustain_step, 3);
    assert_eq!(decoded.release_mode, 0);
    assert_eq!(decoded.release_shift, 3);
}

#[test]
fn adsr_masks_preserve_unrelated_bits_and_reset_on_program_select() {
    let mut masks = AdsrOverride::default();
    assert_eq!(masks.apply(0x053f, 0x5fc3), (0x053f, 0x5fc3));
    assert!(masks.write(0x18, 0x20));
    assert_eq!(masks.override1, 0x2000);
    assert_eq!(masks.keep1, !0x7f00u16);
    assert_eq!(masks.apply(0xffff, 0xffff), (0xa0ff, 0xffff));
    assert!(!masks.write(0x07, 1));
    masks.reset();
    assert_eq!(masks, AdsrOverride::default());
    // Every controller in the family touches only its own bits.
    for field in ADSR_CONTROLLERS {
        let mut masks = AdsrOverride::default();
        assert!(masks.write(field.controller, 0));
        let (one, two) = masks.apply(0xffff, 0xffff);
        let expected = !field.mask;
        if field.word == 1 {
            assert_eq!(one, expected);
            assert_eq!(two, 0xffff);
        } else {
            assert_eq!(one, 0xffff);
            assert_eq!(two, expected);
        }
    }
}

#[test]
fn sequencer_controllers_and_status_classification() {
    assert_eq!(Sequencer::from_controller(0x7c), Some(Sequencer::LoopStart));
    assert_eq!(Sequencer::from_controller(0x79), None);
    assert_eq!(
        classify(0xc0, 0x38, 0x1e),
        CommandKind::ProgramChange {
            data1: 0x38,
            data2: 0x1e,
            program: 0x0f38
        }
    );
    assert_eq!(
        classify(0x90, 0x3c, 0),
        CommandKind::NoteOff {
            note: 0x3c,
            velocity: 0
        }
    );
    assert_eq!(
        classify(0xe1, 0xff, 0xff),
        CommandKind::PitchOffset { value: -1 }
    );
    assert!(matches!(classify(0xf3, 0, 0), CommandKind::System { .. }));
}
