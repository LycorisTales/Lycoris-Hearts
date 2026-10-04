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

/// The keep-SE controller `0x1A` case: `Csm_ 0x002428` rewrites ADSR2 bits
/// 6..12, turning `5683` into `4D83` for the sound the legacy notes trace.
/// Both are decreasing linear sustains of step −6; the shift falls from 22
/// to 13, so the ramp goes from inaudibly slow to about half a second, which
/// is the audible tail difference the KEEPSE control tests assert.
#[test]
fn a_sustain_rate_override_shortens_the_tail() -> io::Result<()> {
    fn level_after(adsr2: u16, samples: usize) -> i32 {
        let mut envelope = Envelope::key_on(0x053e, adsr2);
        for _ in 0..8 {
            envelope.tick();
        }
        for _ in 0..samples {
            if !envelope.tick() {
                return 0;
            }
        }
        envelope.level()
    }
    // Half a second at the SPU2's 48 kHz.
    let held = level_after(0x5683, 24_000);
    let overridden = level_after(0x4d83, 24_000);
    assert_eq!(held, 30653);
    assert_eq!(overridden, 0);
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

fn future_words(voice: &Voice) -> Vec<u32> {
    let mut words = Vec::new();
    voice.fold_future(&mut |word| words.push(word));
    words
}

#[test]
fn physical_voice_fingerprint_tracks_decoder_interpolator_and_release_future() {
    let body = [block(0, 4, 0x77), block(0, 0, 0x25), block(0, 3, 0xb3)].concat();
    let mut voice = voice_at(0x0801);
    let mut pcm = vec![0; 74];
    voice.render_into(&body, &mut pcm);
    let checkpoint = voice.clone();
    let fingerprint = future_words(&voice);
    // Voice mixes additively. Each continuation must start with the same
    // empty accumulator, independent of the already rendered prefix.
    let mut expected = vec![0; 74];
    voice.render_into(&body, &mut expected);
    assert_ne!(future_words(&voice), fingerprint);
    let mut restored = checkpoint.clone();
    assert_eq!(future_words(&restored), fingerprint);
    pcm.fill(0);
    restored.render_into(&body, &mut pcm);
    assert_eq!(pcm, expected);
    assert_eq!(future_words(&restored), future_words(&voice));
    for changed in 0..4 {
        let mut altered = checkpoint.clone();
        match changed {
            0 => altered.sp ^= 1,
            1 => altered.fifo[altered.read % FIFO] ^= 1,
            2 => altered.repeat_block += 1,
            _ => altered.key_off(),
        }
        assert_ne!(future_words(&altered), fingerprint);
    }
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

#[test]
fn pitch_below_unity_consumes_fewer_samples_than_it_emits() -> io::Result<()> {
    let data = [block(0x0c, 0x00, 0x11); 8].concat();
    let mut half = voice_at(0x0800);
    let mut out = vec![0i32; 2 * 56];
    assert_eq!(half.render_into(&data, &mut out), 56);
    // 56 output frames at half rate consume 28 input samples, one block,
    // plus the four the interpolator keeps ahead.
    assert_eq!(half.next_block(), 2);
    assert_eq!(pitch_to_hz(0x0800), 24_000);
    assert_eq!(pitch_to_hz(0x1000), 48_000);
    assert_eq!(pitch_to_hz(2049), 24_011);
    Ok(())
}

#[test]
fn the_volume_register_is_the_stored_value_doubled() -> io::Result<()> {
    assert_eq!(volume_register(0x3fff), 0x7ffe);
    assert_eq!(volume_register(0), 0);
    assert_eq!(volume_register(0x2000), 0x4000);
    Ok(())
}
