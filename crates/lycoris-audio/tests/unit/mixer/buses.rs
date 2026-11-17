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
fn wet_routes_use_slot_core_and_keep_every_voice_in_dry_mix() -> io::Result<()> {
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
fn buses_preserve_unclamped_48_voice_and_24_voice_sums() -> io::Result<()> {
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

/// The free-voice ring, read from the synth's future words: four master
/// words, the qualified-reverb tag and two random words come first.
fn free_ring(synth: &Synth) -> Vec<usize> {
    let mut words = Vec::new();
    synth.fold_future(&mut |word| words.push(word));
    assert_eq!(words[4], 0x5256_4231, "qualified reverb tag");
    let count = words[7] as usize;
    (0..count)
        .map(|entry| words[9 + entry * 2] as usize)
        .collect()
}

fn synth_future(synth: &Synth) -> Vec<u32> {
    let mut words = Vec::new();
    synth.fold_future(&mut |word| words.push(word));
    words
}

/// Four synth-allocated voices, so retiring each one really returns it to
/// the free ring: `[slow, stopped, missing, fast]` in slot order. The slow
/// and fast voices are released from their held level and end on frames 59
/// and 14; the stopped voice and the one whose bank is gone end on frame 0.
/// Two voices the synth never keyed sit beside them: one whose body runs out
/// mid-block and one that keeps sounding on core 1.
fn retiring() -> io::Result<(SeBankSet, Synth, Mixer, [usize; 4])> {
    let (banks, base) = fixture()?;
    let mut synth = Synth::new();
    synth.set_qualified_reverb(true);
    let request = crate::voice_schedule::voice_play_se(0);
    for _ in 0..2 {
        // A partial send keys a wet and a dry voice for each play.
        synth.play_native_se(&banks, &request, 0xa0)?;
    }
    synth.begin_frame();
    let events = synth.frame(&banks).to_vec();
    let mut keyed = events
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { voice, .. } => Some(*voice),
            _ => None,
        })
        .collect::<Vec<_>>();
    keyed.sort_unstable();
    assert!(keyed.len() >= 4, "two plays keyed {keyed:?}");
    let slots = [keyed[0], keyed[1], keyed[2], keyed[3]];
    let [slow, stopped, missing, fast] = slots;
    let mut mixer = Mixer::new(48, 120);
    mixer.apply(&events);
    let bytes = banks
        .bank(base.body_bank)
        .ok_or_else(|| io::Error::other("fixture bank"))?
        .bytes();
    let body = &bytes[base.body_start..];
    let released = |adsr2: u16, routed: bool| {
        let mut voice = Voice::key_on(VoiceKeyOn {
            adsr2,
            wet: routed,
            ..base
        });
        // Attack, decay and one held frame.
        voice.render_into(body, &mut [0; 16]);
        voice.key_off();
        voice
    };
    mixer.voices[slow] = Some(released(0x5fc5, true));
    mixer.voices[fast] = Some(released(0x5fc3, false));
    let mut silent = Voice::key_on(base);
    silent.stop();
    mixer.voices[stopped] = Some(silent);
    mixer.voices[missing] = Some(Voice::key_on(VoiceKeyOn {
        body_bank: 9,
        ..base
    }));
    mixer.voices[30] = Some(Voice::key_on(VoiceKeyOn {
        body_start: bytes.len() - 17,
        wet: true,
        ..base
    }));
    mixer.voices[47] = Some(Voice::key_on(VoiceKeyOn {
        wet: true,
        voll: -0x2000,
        ..base
    }));
    mixer.set_speech_mask((1 << slow) | (1 << 30) | (1 << 47));
    Ok((banks, synth, mixer, slots))
}

#[test]
fn one_bus_block_matches_frame_by_frame_renders_and_their_retire_order() -> io::Result<()> {
    let (banks, mut synth, mut mixer, [slow, stopped, missing, fast]) = retiring()?;
    let mut expected_ring = free_ring(&synth);
    let mut single = mixer.clone();
    let mut single_synth = synth.clone();
    let frames = 120;
    let mut routes: [Vec<i32>; 4] = Default::default();
    for _ in 0..frames {
        let buses = single.render_buses(&banks, &mut single_synth, 1)?;
        for (route, samples) in
            routes
                .iter_mut()
                .zip([buses.dry, buses.wet[0], buses.wet[1], buses.speech])
        {
            route.extend_from_slice(samples);
        }
    }
    let buses = mixer.render_buses(&banks, &mut synth, frames)?;
    assert_eq!(buses.frames, frames);
    assert_eq!(buses.dry, routes[0]);
    assert_eq!(buses.wet[0], routes[1]);
    assert_eq!(buses.wet[1], routes[2]);
    assert_eq!(buses.speech, routes[3]);
    for route in &routes {
        assert!(route.iter().any(|sample| *sample != 0));
    }
    assert_eq!(future(&mixer), future(&single));
    // One-frame renders hand voices back by the frame they finished on, then
    // by slot: the higher fast voice comes back before the slow one.
    expected_ring.extend([stopped, missing, fast, slow]);
    assert_eq!(free_ring(&single_synth), expected_ring);
    assert_eq!(free_ring(&synth), expected_ring);
    assert_eq!(synth_future(&synth), synth_future(&single_synth));
    for slot in [slow, stopped, missing, fast, 30] {
        assert!(mixer.voices()[slot].is_none(), "slot {slot} finished");
    }
    assert!(mixer.voices()[47].is_some());
    Ok(())
}

#[test]
fn a_plain_render_still_retires_in_slot_order() -> io::Result<()> {
    let (banks, mut synth, mut mixer, slots) = retiring()?;
    let mut expected_ring = free_ring(&synth);
    let mut pcm = vec![0i16; 240];
    mixer.render(&banks, &mut synth, &mut pcm);
    expected_ring.extend(slots);
    assert_eq!(free_ring(&synth), expected_ring);
    Ok(())
}
