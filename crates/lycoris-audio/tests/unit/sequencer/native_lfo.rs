use super::*;

fn admitted_lfo_sequence() -> io::Result<(Synth, SeBankSet, usize)> {
    let mut banks = SeBankSet::new();
    banks.insert(crate::bank::SeBank::load(
        -1,
        "native LFO timing",
        crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]),
    )?);
    let mut synth = Synth::new();
    let slot = synth
        .play_se(&banks, &crate::voice_schedule::voice_play_se(-1))?
        .ok_or_else(|| io::Error::other("LFO fixture sequence did not start"))?;
    Ok((synth, banks, slot))
}

fn allocated_voice(synth: &mut Synth, banks: &SeBankSet, slot: usize) -> io::Result<usize> {
    synth.begin_frame();
    synth.frame(banks);
    synth
        .events()
        .iter()
        .find_map(|event| match event {
            VoiceEvent::KeyOn {
                voice, sequence, ..
            } if *sequence == slot => Some(*voice),
            _ => None,
        })
        .ok_or_else(|| io::Error::other("LFO fixture note did not allocate a voice"))
}

fn future(synth: &Synth) -> Vec<u32> {
    let mut words = Vec::new();
    synth.fold_future(&mut |word| words.push(word));
    words
}

fn fixture_sequence(synth: &mut Synth, slot: usize) -> io::Result<&mut SequenceSlot> {
    synth
        .sequences
        .get_mut(slot)
        .and_then(Option::as_mut)
        .ok_or_else(|| io::Error::other("native sound fixture sequence is not live"))
}

fn fixture_cursor(synth: &mut Synth, slot: usize) -> io::Result<&mut TrackCursor> {
    synth
        .cursor_mut(slot, 0)
        .ok_or_else(|| io::Error::other("native sound fixture cursor is not live"))
}

#[test]
fn usa_lfo_controller_delay_is_copied_on_note_allocation_and_disabled_counters_hold()
-> io::Result<()> {
    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    assert_eq!(TrackRecord::default().lfo_speed, 0x20);
    synth.controller(slot, 0, 0x02, 127);
    let voice = allocated_voice(&mut synth, &banks, slot)?;
    assert_eq!(synth.voices[voice].lfo.delay, 127);
    assert_eq!(synth.voices[voice].lfo.phase, 0);
    assert_eq!(synth.accuracy_gap(), None);
    synth.controller(slot, 0, 0x02, 9);
    // An already allocated voice keeps its own delay. Depth zero does not
    // consume it or emit a pitch write, even with the sequence clock stopped.
    fixture_sequence(&mut synth, slot)?.increment = 0;
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.voices[voice].lfo.delay, 127);
    assert!(
        !synth
            .events()
            .iter()
            .any(|event| matches!(event, VoiceEvent::Retune { .. }))
    );
    synth.controller(slot, 0, 0x01, 64);
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.voices[voice].lfo.delay, 126);
    assert_eq!(synth.voices[voice].lfo.phase, 0);
    let second = synth
        .play_se(&banks, &crate::voice_schedule::voice_play_se(-1))?
        .ok_or_else(|| io::Error::other("second LFO sequence did not start"))?;
    synth.controller(second, 0, 0x02, 9);
    synth.controller(second, 0, 0x01, 64);
    let next = allocated_voice(&mut synth, &banks, second)?;
    assert_eq!(
        synth.voices[next].lfo.delay, 8,
        "the key-on frame consumes one enabled delay frame"
    );
    assert_eq!(synth.voices[voice].lfo.delay, 125);
    Ok(())
}

#[test]
fn usa_lfo_frame_uses_the_new_dirty_base_pitch_then_emits_its_modulated_write() -> io::Result<()> {
    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    let voice = allocated_voice(&mut synth, &banks, slot)?;
    let record = synth.voices[voice].track;
    fixture_sequence(&mut synth, slot)?.increment = 0;
    synth.controller(slot, 0, 0x01, 64);
    synth.controller(slot, 0, 0x03, 64);
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.voices[voice].lfo.phase, 64);
    // detune=-64 changes the ordinary table note60 to59 on this same frame.
    synth.controller(slot, 0, 0x0c, 0);
    synth.begin_frame();
    synth.frame(&banks);
    let writes: Vec<_> = synth
        .events()
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::Retune {
                voice: index,
                pitch,
            } if *index == voice => Some(*pitch),
            _ => None,
        })
        .collect();
    assert_eq!(writes, [4045, 4165]);
    assert_eq!(synth.voices[voice].lfo.base_pitch, 4045);
    assert_eq!(synth.voices[voice].lfo.pitch_note, 59);
    assert_eq!(synth.voices[voice].lfo.phase, 128);
    assert_eq!(synth.tracks[record].dirty, 0);
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(
        synth.voices[voice].lfo.base_pitch, 4045,
        "modulation is not accumulated into the base register"
    );
    assert_eq!(
        synth.voices[voice].lfo.phase, 192,
        "LFO Run does not depend on a Csd sequence tick"
    );
    assert_eq!(
        synth
            .events()
            .iter()
            .filter(|event| matches!(event, VoiceEvent::Retune { .. }))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn usa_lfo_fade_and_negative_half_cycle_keep_native_arithmetic_shifts() {
    let mut state = lfo::LfoState::new(0);
    state.set_pitch(4286, 60);
    let mut random = lfo::CsmRandom::default();
    let writes: Vec<_> = (0..5)
        .map(|_| state.step(127, 64, 4, &mut random))
        .collect();
    assert_eq!(
        writes,
        [Some(4329), Some(4411), Some(4419), Some(4286), Some(4116)]
    );
    assert_eq!(state.fade_counter, 4);
    assert_eq!(random, lfo::CsmRandom::default());
    assert_eq!(lfo::sine(0), 0);
    assert_eq!(lfo::sine(128), 4096);
    assert_eq!(lfo::sine(256), 0);
    assert_eq!(lfo::sine(384), -4096);
    state.phase = u16::MAX;
    assert_eq!(state.step(127, 1, 0, &mut random), Some(4286));
    assert_eq!(state.phase, 0, "the source SH wraps phase to a halfword");
}

#[test]
fn usa_lfo_speed_zero_uses_signed_csm_remainders_and_retained_replay() -> io::Result<()> {
    let mut state = lfo::LfoState::new(0);
    state.set_pitch(4286, 60);
    let mut random = lfo::CsmRandom::default();
    assert_eq!(random.draw(0), 0);
    assert_eq!(random, lfo::CsmRandom::default());
    let writes: Vec<_> = (0..3).map(|_| state.step(127, 0, 0, &mut random)).collect();
    assert_eq!(writes, [Some(4412), Some(4286), Some(4030)]);
    assert_eq!((random.previous, random.current), (28194, 56388));
    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    let voice = allocated_voice(&mut synth, &banks, slot)?;
    synth.controller(slot, 0, 0x01, 127);
    synth.controller(slot, 0, 0x03, 0);
    synth.controller(slot, 0, 0x04, 7);
    let checkpoint = synth.clone();
    let before = future(&synth);
    let walk = |synth: &mut Synth| {
        let mut output = Vec::new();
        for _ in 0..12 {
            synth.begin_frame();
            synth.frame(&banks);
            output.push((synth.events().to_vec(), future(synth)));
        }
        output
    };
    let first = walk(&mut synth);
    assert_ne!(future(&synth), before);
    assert_eq!(synth.voices[voice].lfo.phase, 0);
    synth = checkpoint;
    assert_eq!(future(&synth), before);
    assert_eq!(walk(&mut synth), first);
    Ok(())
}

#[test]
fn usa_random_note_variation_runs_velocity_then_fine_for_each_allocated_wet_and_dry_voice()
-> io::Result<()> {
    let mut bytes = crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]);
    // Both allocations are selected with the original127 velocity. The second
    // allocation's randomized115 remains admitted despite the zone minimum120.
    bytes[0x6e] = 120;
    let mut banks = SeBankSet::new();
    banks.insert(crate::bank::SeBank::load(-1, "native random split", bytes)?);
    let mut synth = Synth::new();
    synth.set_qualified_reverb(true);
    let slot = synth
        .play_se(&banks, &crate::voice_schedule::voice_play_se(-1))?
        .ok_or_else(|| io::Error::other("random split sequence did not start"))?;
    synth.controller(slot, 0, 0x17, 10);
    synth.controller(slot, 0, 0x0d, 127);
    synth.controller(slot, 0, 0x5b, 64);
    synth.note_on(&banks, slot, 0, 60, 127, false);
    let keyed: Vec<_> = synth
        .events()
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn {
                voice,
                velocity,
                key,
                ..
            } => Some((*voice, *velocity, key.wet)),
            _ => None,
        })
        .collect();
    assert_eq!(keyed, [(0, 127, true), (1, 115, false)]);
    assert_eq!(synth.voices[0].random_fine, -63);
    assert_eq!(synth.voices[1].random_fine, -71);
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (56388, 33143)
    );
    assert_eq!(synth.accuracy_gap(), None);
    // Speed-zero LFO consumes the next word of the same generator. It cannot
    // restart a separate noise stream after the four allocation draws.
    let mut lfo = lfo::LfoState::new(0);
    lfo.set_pitch(4286, 60);
    assert_eq!(lfo.step(127, 0, 0, &mut synth.csm_random), Some(4022));
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (33143, 38092)
    );
    Ok(())
}

#[test]
fn usa_random_controls_do_not_draw_for_failed_allocation_and_fine_keeps_the_stored_byte()
-> io::Result<()> {
    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    synth.controller(slot, 0, 0x17, 10);
    synth.controller(slot, 0, 0x0d, 127);
    synth.free.clear();
    synth.note_on(&banks, slot, 0, 60, 127, false);
    assert!(synth.events().iter().any(|event| matches!(
        event,
        VoiceEvent::Dropped {
            reason: DropReason::NoVoice,
            ..
        }
    )));
    assert_eq!(synth.csm_random, lfo::CsmRandom::default());

    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    synth.csm_random.current = 0xc871;
    synth.controller(slot, 0, 0x0d, 127);
    synth.note_on(&banks, slot, 0, 60, 127, false);
    assert_eq!(
        synth.voices[0].random_fine, 67,
        "signed -126 remainder minus63 stores -189 through SB as67"
    );
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (0xc871, 65410)
    );
    synth.controller(slot, 0, 0x0d, 0);
    synth.controller(slot, 0, 0x17, 0);
    let before = synth.csm_random;
    synth.note_on(&banks, slot, 0, 61, 127, false);
    assert_eq!(synth.csm_random, before);
    assert_eq!(synth.voices[1].random_fine, 0);
    assert_eq!(synth.voices[1].velocity, 127);
    Ok(())
}

#[test]
fn usa_gate_humanise_preserves_signed_thresholds_and_reverses_retained_drift() -> io::Result<()> {
    let (mut synth, _, slot) = admitted_lfo_sequence()?;
    synth.sequencer_control(slot, 0, Sequencer::GateHumanise, 100);
    for (wait, gate) in [(5, 10), (10, 5), (0x8000_0000, 10), (10, 0x8000_0000)] {
        fixture_cursor(&mut synth, slot)?.wait = wait;
        assert_eq!(synth.humanise_gate(slot, 0, gate), gate);
        assert_eq!(synth.csm_random, lfo::CsmRandom::default());
    }
    fixture_cursor(&mut synth, slot)?.wait = 10;
    assert_eq!(synth.humanise_gate(slot, 0, 10), 9);
    assert_eq!(fixture_cursor(&mut synth, slot)?.wait, 9);
    assert_eq!(fixture_cursor(&mut synth, slot)?.gate_drift, -1);
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (14097, 28194)
    );
    // A negative signed Csm remainder satisfies probability1 as in SLT;
    // nonzero drift corrects itself with no second direction draw.
    synth.sequencer_control(slot, 0, Sequencer::GateHumanise, 1);
    fixture_cursor(&mut synth, slot)?.wait = 10;
    assert_eq!(synth.humanise_gate(slot, 0, 10), 11);
    assert_eq!(fixture_cursor(&mut synth, slot)?.wait, 11);
    assert_eq!(fixture_cursor(&mut synth, slot)?.gate_drift, 0);
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (28194, 56388)
    );
    fixture_cursor(&mut synth, slot)?.gate_drift = i8::MIN;
    synth.sequencer_control(slot, 0, Sequencer::GateHumanise, 0);
    let before = future(&synth);
    assert_eq!(synth.humanise_gate(slot, 0, 10), 10);
    assert_eq!(
        future(&synth),
        before,
        "disabled probability retains drift and RNG"
    );
    Ok(())
}

#[test]
fn usa_gate_humanise_precedes_repeated_note_refresh_and_checkpoints_the_shared_rng()
-> io::Result<()> {
    let (mut synth, banks, slot) = admitted_lfo_sequence()?;
    synth.sequencer_control(slot, 0, Sequencer::GateHumanise, 100);
    let command = Command {
        offset: 0,
        size: 4,
        status: 60,
        delay: 10,
        kind: CommandKind::GatedNote {
            note: 60,
            gate: 10,
            velocity: 127,
        },
    };
    fixture_cursor(&mut synth, slot)?.wait = command.delay;
    synth.execute(&banks, slot, 0, &command);
    assert_eq!(
        fixture_sequence(&mut synth, slot)?.note_offs[0].remaining,
        9
    );
    synth.begin_frame();
    let checkpoint = synth.clone();
    fixture_cursor(&mut synth, slot)?.wait = command.delay;
    synth.execute(&banks, slot, 0, &command);
    assert!(
        synth.events().is_empty(),
        "a repeated gated note refreshes instead of allocating another voice"
    );
    assert_eq!(
        fixture_sequence(&mut synth, slot)?.note_offs[0].remaining,
        11
    );
    let expected = future(&synth);
    synth = checkpoint;
    fixture_cursor(&mut synth, slot)?.wait = command.delay;
    synth.execute(&banks, slot, 0, &command);
    assert_eq!(future(&synth), expected);
    assert_eq!(
        (synth.csm_random.previous, synth.csm_random.current),
        (28194, 56388)
    );
    Ok(())
}
