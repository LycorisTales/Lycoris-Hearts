use super::*;
use crate::{bank::SeBank, sequencer::VoiceEvent, voice::VoiceKeyOn};
use std::io;

fn fixture() -> io::Result<(SeBankSet, VoiceKeyOn)> {
    let bytes = crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]);
    let body_start = crate::bank::Bank::parse(&bytes)?.adpcm_offset();
    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(0, "native bus fixture", bytes)?);
    let body_bank = banks.index_of_slot(0).unwrap();
    Ok((
        banks,
        VoiceKeyOn {
            body_bank,
            body_start,
            pitch: 0x1000,
            adsr1: 0x053f,
            adsr2: 0x5fc3,
            voll: 0x3fff,
            volr: 0x2000,
            wet: false,
        },
    ))
}

fn event(voice: usize, key: VoiceKeyOn) -> VoiceEvent {
    VoiceEvent::KeyOn {
        voice,
        sequence: 0,
        track: 0,
        note: 60,
        velocity: 127,
        program: 0,
        zone_offset: 0,
        key,
    }
}

fn future(mixer: &Mixer) -> Vec<u32> {
    let mut words = Vec::new();
    mixer.fold_future(&mut |word| words.push(word));
    words
}

#[test]
fn native_wet_routes_use_slot_core_and_keep_every_voice_in_dry_mix() -> io::Result<()> {
    let (banks, base) = fixture()?;
    let mut mixer = Mixer::new(48, 96);
    let mut expected = vec![0i32; 192];
    let mut expected_wet = [vec![0i32; 192], vec![0i32; 192]];
    for (slot, wet, voll) in [
        (0, true, 0x3fff),
        (23, false, 0x2000),
        (24, true, 0x1800),
        (47, false, 0x1000),
    ] {
        let key = VoiceKeyOn { wet, voll, ..base };
        mixer.apply(&[event(slot, key)]);
        let mut voice = Voice::key_on(key);
        let body = &banks.bank(key.body_bank).unwrap().bytes()[key.body_start..];
        let mut contribution = vec![0; 192];
        voice.render_into(body, &mut contribution);
        for (index, value) in contribution.into_iter().enumerate() {
            expected[index] += value;
            if wet {
                expected_wet[slot / 24][index] += value;
            }
        }
    }
    let mut legacy = mixer.clone();
    let buses = mixer.render_buses(&banks, &mut Synth::new(), 96)?;
    assert_eq!(buses.frames, 96);
    assert_eq!(buses.sounding, 4);
    assert_eq!(buses.dry, expected);
    assert_eq!(buses.wet[0], expected_wet[0]);
    assert_eq!(buses.wet[1], expected_wet[1]);
    assert!(buses.wet[0].iter().any(|sample| *sample != 0));
    assert_ne!(buses.wet[0], buses.wet[1]);
    let mut pcm = vec![0i16; 192];
    legacy.render(&banks, &mut Synth::new(), &mut pcm);
    assert_eq!(
        pcm,
        expected
            .iter()
            .map(|sample| (*sample).clamp(-32768, 32767) as i16)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        future(&mixer),
        future(&legacy),
        "dual routing advances every physical voice once"
    );
    Ok(())
}

#[test]
fn native_buses_preserve_unclamped_48_voice_and_24_voice_sums() -> io::Result<()> {
    let (banks, base) = fixture()?;
    let key = VoiceKeyOn { wet: true, ..base };
    let mut mixer = Mixer::new(48, 96);
    for slot in 0..48 {
        mixer.apply(&[event(slot, key)]);
    }
    let body = &banks.bank(key.body_bank).unwrap().bytes()[key.body_start..];
    let mut one = vec![0i32; 192];
    Voice::key_on(key).render_into(body, &mut one);
    let buses = mixer.render_buses(&banks, &mut Synth::new(), 96)?;
    assert_eq!(buses.sounding, 48);
    for (index, value) in one.into_iter().enumerate() {
        assert_eq!(buses.dry[index], value * 48);
        assert_eq!(buses.wet[0][index], value * 24);
        assert_eq!(buses.wet[1][index], value * 24);
    }
    assert!(buses.dry.iter().any(|sample| *sample > 32767));
    assert!(buses.wet[0].iter().any(|sample| *sample > 32767));
    Ok(())
}

#[test]
fn native_bus_cuts_clone_release_and_missing_bank_retirement_match_dry_path() -> io::Result<()> {
    let (banks, key) = fixture()?;
    let mut mixer = Mixer::new(48, 96);
    mixer.apply(&[event(24, VoiceKeyOn { wet: true, ..key })]);
    let mut synth = Synth::new();
    mixer.render_buses(&banks, &mut synth, 17)?;
    let mut checkpoint = mixer.clone();
    let mut expected = Vec::new();
    for cut in [1, 11, 67] {
        let bus = mixer.render_buses(&banks, &mut synth, cut)?;
        expected.push((bus.dry.to_vec(), bus.wet[0].to_vec(), bus.wet[1].to_vec()));
    }
    for (cut, (dry, wet0, wet1)) in [1, 11, 67].into_iter().zip(expected) {
        let bus = checkpoint.render_buses(&banks, &mut Synth::new(), cut)?;
        assert_eq!(bus.dry, dry);
        assert_eq!(bus.wet[0], wet0);
        assert_eq!(bus.wet[1], wet1);
    }
    assert_eq!(future(&mixer), future(&checkpoint));
    mixer.apply(&[VoiceEvent::KeyOff { voice: 24 }]);
    assert!(mixer.references_bank(key.body_bank));
    let mut legacy = mixer.clone();
    let empty = SeBankSet::new();
    let bus = mixer.render_buses(&empty, &mut synth, 13)?;
    assert_eq!(bus.sounding, 0);
    assert!(
        bus.dry
            .iter()
            .chain(bus.wet[0])
            .chain(bus.wet[1])
            .all(|sample| *sample == 0)
    );
    legacy.render(&empty, &mut Synth::new(), &mut [0i16; 26]);
    assert_eq!(mixer.sounding(), 0);
    assert!(!mixer.references_bank(key.body_bank));
    assert_eq!(future(&mixer), future(&legacy));
    Ok(())
}

#[test]
fn native_bus_extent_errors_do_not_advance_the_physical_voices() -> io::Result<()> {
    let (banks, key) = fixture()?;
    let mut mixer = Mixer::new(48, 17);
    mixer.apply(&[event(47, key)]);
    let before = future(&mixer);
    assert!(mixer.render_buses(&banks, &mut Synth::new(), 18).is_err());
    assert_eq!(future(&mixer), before);
    let mut oversized = Mixer::new(49, 17);
    oversized.apply(&[event(48, key)]);
    let before = future(&oversized);
    assert!(
        oversized
            .render_buses(&banks, &mut Synth::new(), 1)
            .is_err()
    );
    assert_eq!(future(&oversized), before);
    Ok(())
}

#[test]
fn native_bus_render_reuses_accounted_scratch_and_clone_allocations() -> io::Result<()> {
    let (banks, key) = fixture()?;
    let mut mixer = Mixer::new(48, 96);
    mixer.apply(&[event(0, VoiceKeyOn { wet: true, ..key })]);
    let retained = mixer.retained_bytes();
    assert!(
        retained
            >= size_of::<Mixer>()
                + 48 * size_of::<Option<Voice>>()
                + 3 * 192 * size_of::<i32>()
                + 48 * size_of::<usize>()
    );
    let capacities = (
        mixer.accumulator.capacity(),
        mixer.wet_accumulator[0].capacity(),
        mixer.wet_accumulator[1].capacity(),
        mixer.retired.capacity(),
    );
    for cut in [1, 37, 96, 17] {
        mixer.render_buses(&banks, &mut Synth::new(), cut)?;
    }
    assert_eq!(mixer.retained_bytes(), retained);
    assert_eq!(
        (
            mixer.accumulator.capacity(),
            mixer.wet_accumulator[0].capacity(),
            mixer.wet_accumulator[1].capacity(),
            mixer.retired.capacity()
        ),
        capacities
    );
    assert!(mixer.clone().retained_bytes() >= size_of::<Mixer>() + 3 * 192 * size_of::<i32>());
    Ok(())
}
