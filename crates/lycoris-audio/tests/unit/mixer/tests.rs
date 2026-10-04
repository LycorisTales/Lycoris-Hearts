use super::*;
use crate::sequencer::VoiceEvent;
use crate::voice::VoiceKeyOn;
use std::io;

#[test]
fn a_block_with_no_voices_is_exact_silence() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut synth = Synth::new();
    let mut mixer = Mixer::new(48, 64);
    let mut out = vec![7i16; 128];
    let stats = mixer.render(&banks, &mut synth, &mut out);
    assert_eq!(stats.frames, 64);
    assert_eq!(stats.sounding, 0);
    assert_eq!(stats.peak, 0);
    assert!(out.iter().all(|sample| *sample == 0));
    Ok(())
}

#[test]
fn a_key_on_for_a_missing_bank_retires_the_slot_without_panicking() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut synth = Synth::new();
    let mut mixer = Mixer::new(48, 32);
    mixer.apply(&[VoiceEvent::KeyOn {
        voice: 3,
        sequence: 0,
        track: 0,
        note: 60,
        velocity: 127,
        program: 0x100f,
        zone_offset: 0,
        key: VoiceKeyOn {
            body_bank: 9,
            body_start: 0,
            pitch: 0x1000,
            adsr1: 0x053f,
            adsr2: 0x5fc3,
            voll: 0x3fff,
            volr: 0x3fff,
            wet: false,
        },
    }]);
    assert_eq!(mixer.sounding(), 1);
    let mut out = vec![0i16; 64];
    let stats = mixer.render(&banks, &mut synth, &mut out);
    assert_eq!(stats.sounding, 0);
    assert_eq!(mixer.sounding(), 0);
    Ok(())
}

#[test]
fn keyoff_release_keeps_source_referenced_until_the_mixer_retires_it() {
    let mut mixer = Mixer::new(48, 800);
    let key = VoiceKeyOn {
        body_bank: 9,
        body_start: 0,
        pitch: 0x0801,
        adsr1: 0x053f,
        adsr2: 0x5fc3,
        voll: 0x3fff,
        volr: 0x3fff,
        wet: false,
    };
    mixer.voices[3] = Some(crate::voice::Voice::key_on(key));
    assert!(mixer.references_bank(9));
    let mut before = Vec::new();
    mixer.fold_future(&mut |word| before.push(word));
    mixer.apply(&[VoiceEvent::KeyOff { voice: 3 }]);
    assert!(
        mixer.references_bank(9),
        "keyoff alone must not release body ownership"
    );
    let mut after = Vec::new();
    mixer.fold_future(&mut |word| after.push(word));
    assert_ne!(before, after);
    mixer.apply(&[VoiceEvent::Stolen { voice: 3 }]);
    assert!(!mixer.references_bank(9));
}
