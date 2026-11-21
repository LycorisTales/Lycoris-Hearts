use super::*;
use std::io;

#[test]
fn gaussian_table_is_symmetric_and_sums_to_unity() -> io::Result<()> {
    for phase in 0..256 {
        let row = GAUSS_TABLE[phase];
        let mirror = GAUSS_TABLE[255 - phase];
        for tap in 0..4 {
            assert_eq!(row[tap], mirror[3 - tap], "phase {phase} tap {tap}");
        }
        // The generator rounds each tap after subtracting the row's own
        // error, so a row lands on 0x7F80 give or take one unit.
        let sum: i32 = row.iter().map(|value| i32::from(*value)).sum();
        assert!(sum.abs_diff(0x7f80) <= 1, "phase {phase} sums to {sum}");
    }
    assert_eq!(GAUSS_TABLE[0], [4807, 22963, 4871, -1]);
    assert_eq!(GAUSS_TABLE[128], [412, 15855, 15948, 424]);
    Ok(())
}

/// Hand-computed from the module default articulation `053F/5FC3`
/// (`Csm_ .rodata 0x57E8`). Attack is linear, shift 1, step field 1, so
/// `counter_increment` is `0x8000` — one step per output sample — and
/// `level_increment` is `(7 - 1) << (11 - 1)` = 6144.
#[test]
fn default_articulation_attack_is_six_steps_of_6144() -> io::Result<()> {
    let mut envelope = Envelope::key_on(0x053f, 0x5fc3);
    assert_eq!(envelope.phase(), Phase::Attack);
    assert_eq!(envelope.level(), 0);
    let mut levels = Vec::new();
    for _ in 0..6 {
        envelope.tick();
        levels.push(envelope.level());
    }
    assert_eq!(levels, vec![6144, 12288, 18432, 24576, 30720, 0x7fff]);
    assert_eq!(envelope.phase(), Phase::Decay);
    Ok(())
}

/// `053F`'s sustain level is `(0xF + 1) * 0x800` = 0x8000, above the
/// ceiling, so decay is satisfied on its first tick — but the generator
/// applies that tick's own step before testing the target, exactly as the
/// hardware does, so the held level is `0x7FFF - 2048`.
#[test]
fn decay_applies_one_step_before_reaching_an_unreachable_target() -> io::Result<()> {
    let mut envelope = Envelope::key_on(0x053f, 0x5fc3);
    for _ in 0..6 {
        envelope.tick();
    }
    assert_eq!(envelope.phase(), Phase::Decay);
    envelope.tick();
    assert_eq!(envelope.level(), 30719);
    assert_eq!(envelope.phase(), Phase::Sustain);
    // Sustain shift 31 is one counter unit per sample against a 0x8000
    // threshold, so the level holds for 32768 samples before it moves.
    for _ in 0..32_000 {
        assert!(envelope.tick());
    }
    assert_eq!(envelope.level(), 30719);
    Ok(())
}

/// `5FC3` releases linearly at shift 3: `-8 << (11 - 3)` is −2048 per output
/// sample, so a held 30719 empties on the fifteenth tick.
#[test]
fn default_articulation_release_takes_fifteen_samples() -> io::Result<()> {
    let mut envelope = Envelope::key_on(0x053f, 0x5fc3);
    for _ in 0..8 {
        envelope.tick();
    }
    assert_eq!(envelope.level(), 30719);
    envelope.key_off();
    assert_eq!(envelope.phase(), Phase::Release);
    let mut calls = 0;
    loop {
        calls += 1;
        if !envelope.tick() {
            break;
        }
        assert!(calls < 64, "release never finished");
    }
    assert_eq!(calls, 15);
    assert_eq!(envelope.level(), 0);
    assert_eq!(envelope.phase(), Phase::Stopped);
    Ok(())
}

fn block(control: u8, flags: u8, payload: u8) -> [u8; BLOCK_BYTES] {
    let mut bytes = [payload; BLOCK_BYTES];
    bytes[0] = control;
    bytes[1] = flags;
    bytes
}

fn voice_at(pitch: u16) -> Voice {
    Voice::key_on(VoiceKeyOn {
        body_bank: 0,
        body_start: 0,
        pitch,
        adsr1: 0x053f,
        adsr2: 0x5fc3,
        voll: 0x3fff,
        volr: 0x3fff,
        wet: false,
    })
}

#[test]
fn a_repeating_end_returns_to_the_marker_and_a_plain_end_stops() -> io::Result<()> {
    // Three blocks: a plain one, a marked one, then a repeating end.
    let looping = [
        block(0x0c, 0x00, 0x11),
        block(0x0c, 0x04, 0x11),
        block(0x0c, 0x03, 0x11),
    ]
    .concat();
    let mut voice = voice_at(0x1000);
    let mut out = vec![0i32; 2 * 28 * 8];
    assert_eq!(voice.render_into(&looping, &mut out), 28 * 8);
    assert!(!voice.finished(), "a repeating end must not stop the voice");
    // The chain never walks past the end block: it is back inside the loop.
    assert!(
        voice.next_block() <= 2,
        "left the loop at {}",
        voice.next_block()
    );
    assert!(
        out.iter().any(|sample| *sample != 0),
        "looped body is silent"
    );

    let one_shot = [block(0x0c, 0x00, 0x11), block(0x0c, 0x01, 0x11)].concat();
    let mut voice = voice_at(0x1000);
    let mut out = vec![0i32; 2 * 28 * 8];
    let frames = voice.render_into(&one_shot, &mut out);
    assert!(
        frames <= 28 * 2 + 4,
        "one-shot ran {frames} frames past its end"
    );
    assert!(voice.finished());
    Ok(())
}

// The per-sample voice path before the block mixer, kept to pin the
// rewritten loops to the same samples and state.

fn reference_tick(envelope: &mut Envelope) -> bool {
    let spec = match envelope.phase {
        Phase::Attack => envelope.attack,
        Phase::Decay => envelope.decay,
        Phase::Sustain => envelope.sustain,
        Phase::Release => envelope.release,
        Phase::Stopped => {
            envelope.value = 0;
            return false;
        }
    };
    let mut counter_increment = 0x8000u32 >> (i32::from(spec.shift) - 11).max(0);
    let mut level_increment = spec.step << (11 - i32::from(spec.shift)).max(0);
    if spec.exponential {
        if !spec.decrease && envelope.value > 0x6000 {
            counter_increment >>= 2;
        }
        if spec.decrease {
            level_increment = i32::from(((level_increment * envelope.value) >> 15) as i16);
        }
    }
    envelope.counter += counter_increment.max(1);
    if envelope.counter >= 0x8000 {
        envelope.counter = 0;
        envelope.value = (envelope.value + level_increment).clamp(0, ENVELOPE_MAX);
    }
    if envelope.phase == Phase::Sustain {
        if envelope.value == 0 {
            envelope.phase = Phase::Stopped;
            return false;
        }
        return true;
    }
    let reached = if spec.decrease {
        envelope.value <= spec.target
    } else {
        envelope.value >= spec.target
    };
    if reached {
        envelope.phase = match envelope.phase {
            Phase::Attack => Phase::Decay,
            Phase::Decay => Phase::Sustain,
            Phase::Sustain | Phase::Release | Phase::Stopped => Phase::Stopped,
        };
    }
    if envelope.phase == Phase::Stopped {
        envelope.value = 0;
        return false;
    }
    true
}

fn reference_fill(voice: &mut Voice, body: &[u8]) {
    let mut block = [0i16; BLOCK_SAMPLES];
    while voice.written < voice.read + 4 {
        if voice.ended {
            for index in voice.written..voice.read + 4 {
                voice.fifo[index % FIFO] = 0;
            }
            voice.written = voice.read + 4;
            return;
        }
        let start = voice.next_block * BLOCK_BYTES;
        let Some(bytes) = body
            .get(start..start.saturating_add(BLOCK_BYTES))
            .and_then(|slice| <&[u8; BLOCK_BYTES]>::try_from(slice).ok())
        else {
            voice.ended = true;
            voice.envelope.stop();
            continue;
        };
        let Ok(header) = adpcm::decode_block(bytes, &mut voice.state, &mut block) else {
            voice.ended = true;
            voice.envelope.stop();
            continue;
        };
        if header.flags.loop_start() {
            voice.repeat_block = voice.next_block;
        }
        for (index, sample) in block.iter().enumerate() {
            voice.fifo[(voice.written + index) % FIFO] = *sample;
        }
        voice.written += BLOCK_SAMPLES;
        if header.flags.loop_end() {
            if header.flags.loop_repeat() {
                voice.next_block = voice.repeat_block;
            } else {
                voice.ended = true;
                voice.envelope.stop();
            }
        } else {
            voice.next_block += 1;
        }
    }
}

fn reference_sample(voice: &mut Voice, body: &[u8]) -> Option<i32> {
    if voice.envelope.stopped() {
        return None;
    }
    reference_fill(voice, body);
    let phase = ((voice.sp & 0x0ff0) >> 4) as usize;
    let taps = GAUSS_TABLE[phase & 0xff];
    let mut value = 0i32;
    for (index, tap) in taps.iter().enumerate() {
        let sample = voice.fifo[(voice.read + index) % FIFO];
        value += (i32::from(*tap) * i32::from(sample)) >> 15;
    }
    reference_tick(&mut voice.envelope);
    let value = (voice.envelope.level() * value) >> 15;
    voice.sp += u32::from(voice.key.pitch);
    voice.read += (voice.sp >> 12) as usize;
    voice.sp &= 0xfff;
    Some(value)
}

fn reference_render(
    voice: &mut Voice,
    body: &[u8],
    out: &mut [i32],
    mut wet: Option<&mut [i32]>,
) -> usize {
    let left = i32::from(volume_register(voice.key.voll));
    let right = i32::from(volume_register(voice.key.volr));
    let mut frames = 0;
    for (index, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let Some(value) = reference_sample(voice, body) else {
            break;
        };
        let stereo = [(left * value) >> 15, (right * value) >> 15];
        frame[0] += stereo[0];
        frame[1] += stereo[1];
        if voice.key.wet
            && let Some(wet) = wet.as_deref_mut()
        {
            wet[index * 2] += stereo[0];
            wet[index * 2 + 1] += stereo[1];
        }
        frames += 1;
    }
    frames
}

/// Deterministic xorshift test noise.
fn noise(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn words(voice: &Voice) -> Vec<u32> {
    let mut words = Vec::new();
    voice.fold_future(&mut |word| words.push(word));
    words
}

#[test]
fn inlined_envelope_tick_matches_the_copied_phase_spec() {
    let mut state = 0x853c_49e6_748f_ea9b;
    for case in 0..256 {
        let (adsr1, adsr2) = if case == 0 {
            (0x053f, 0x5fc3)
        } else {
            (noise(&mut state) as u16, noise(&mut state) as u16)
        };
        let label = format!("{adsr1:#06x}/{adsr2:#06x}");
        let mut envelope = Envelope::key_on(adsr1, adsr2);
        let mut reference = envelope;
        let release = noise(&mut state) % 3000;
        for tick in 0..6000 {
            if tick == release {
                envelope.key_off();
                reference.key_off();
            }
            if case % 16 == 1 && tick == 4500 {
                envelope.stop();
                reference.stop();
            }
            assert_eq!(
                envelope.tick(),
                reference_tick(&mut reference),
                "{label} tick {tick}"
            );
            assert_eq!(envelope, reference, "{label} tick {tick}");
        }
    }
}

#[test]
fn split_route_loops_match_the_single_loop_render() {
    let mut state = 0x2545_f491_4f6c_dd1d;
    let looping = [
        block(0x0c, 0x04, 0x11),
        block(0x0c, 0x00, 0x93),
        block(0x0c, 0x03, 0x5a),
    ]
    .concat();
    let one_shot = [block(0x0c, 0x00, 0x11), block(0x2c, 0x01, 0xe7)].concat();
    // Random headers, reserved shifts and filters included, ending in a
    // truncated block.
    let mut random = vec![0u8; BLOCK_BYTES * 9 + 7];
    for (index, byte) in random.iter_mut().enumerate() {
        let value = noise(&mut state) as u8;
        *byte = if index % BLOCK_BYTES == 1 {
            value & 0x07
        } else {
            value
        };
    }
    let bodies = [looping, one_shot, random, Vec::new()];
    for case in 0..192 {
        let body = &bodies[case % bodies.len()];
        let key = VoiceKeyOn {
            body_bank: 0,
            body_start: 0,
            pitch: [0, 1, 0x0800, 0x1000, 0x2345, 0x3fff][case % 6],
            adsr1: if case.is_multiple_of(5) {
                0x053f
            } else {
                noise(&mut state) as u16
            },
            adsr2: noise(&mut state) as u16,
            voll: noise(&mut state) as i16,
            volr: noise(&mut state) as i16,
            wet: !case.is_multiple_of(3),
        };
        let mut voice = Voice::key_on(key);
        let mut reference = voice.clone();
        for call in 0..12 {
            if call == 6 {
                voice.key_off();
                reference.key_off();
            }
            let frames = (noise(&mut state) % 97) as usize;
            let out = (0..frames * 2)
                .map(|_| (noise(&mut state) % 2_000_001) as i32 - 1_000_000)
                .collect::<Vec<_>>();
            let bus = out.iter().map(|sample| sample / 3).collect::<Vec<_>>();
            let routed = !noise(&mut state).is_multiple_of(4);
            let (mut out, mut bus, mut expected_out, mut expected_bus) =
                (out.clone(), bus.clone(), out, bus);
            let rendered = voice.render_into_buses(body, &mut out, routed.then_some(&mut bus[..]));
            let expected = reference_render(
                &mut reference,
                body,
                &mut expected_out,
                routed.then_some(&mut expected_bus[..]),
            );
            assert_eq!(rendered, expected, "case {case} call {call}");
            assert_eq!(out, expected_out, "case {case} call {call}");
            assert_eq!(bus, expected_bus, "case {case} call {call}");
            assert_eq!(words(&voice), words(&reference), "case {case} call {call}");
        }
    }
}
