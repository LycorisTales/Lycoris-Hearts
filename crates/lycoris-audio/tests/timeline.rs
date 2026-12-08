//! Audio timeline clock arithmetic and mixing, with hand-computed expectations. Tests never open
//! an audio device.
use lycoris_audio::{
    se_schedule::ENGINE_TICK_RATE,
    timeline::{AudioClock, SourceLevels, mix_into},
};
use std::io;

// --- 1. scheduling arithmetic ----------------------------------------------

/// A tick is 800 frames at 48 kHz and 60/1, and the NTSC field rate stays exact
/// over a long run instead of drifting.
#[test]
fn tick_to_sample_is_exact_at_the_engine_rate_and_at_ntsc() -> io::Result<()> {
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let engine = AudioClock::try_new(48_000, ENGINE_TICK_RATE, 1).map_err(error)?;
    for tick in [0u64, 1, 17, 20, 151, 300] {
        assert_eq!(engine.sample_of_tick(tick).map_err(error)?, tick * 800);
        assert_eq!(engine.frames_in_tick(tick).map_err(error)?, 800);
    }
    // The 757/2 window is exactly five seconds of media.
    assert_eq!(engine.sample_of_tick(300).map_err(error)?, 240_000);

    let mut ntsc = AudioClock::try_new(48_000, 60_000, 1001).map_err(error)?;
    let mut frames = Vec::new();
    for _ in 0..18_000 {
        frames.push(ntsc.advance().map_err(error)?);
    }
    // 18000 fields at 60000/1001 Hz is 300.3 s, which is 14,414,400 frames.
    assert_eq!(frames.iter().sum::<u64>(), 14_414_400);
    assert_eq!(ntsc.sample(), 14_414_400);
    assert_eq!(ntsc.tick(), 18_000);
    // No tick is ever off by more than one frame from the 800.8 average.
    assert!(frames.iter().all(|count| (800..=801).contains(count)));
    // A different media rate is the same rational, not a resample.
    let half = AudioClock::try_new(24_000, ENGINE_TICK_RATE, 1).map_err(error)?;
    assert_eq!(half.sample_of_tick(300).map_err(error)?, 120_000);
    assert_eq!(half.frames_in_tick(0).map_err(error)?, 400);
    Ok(())
}

// --- 2. mixing order and saturation ----------------------------------------

fn levels_of(block: &[i16]) -> SourceLevels {
    let mut levels = SourceLevels {
        frames: block.len() / 2,
        ..SourceLevels::default()
    };
    for sample in block {
        let value = i32::from(*sample);
        levels.peak = levels.peak.max(value.abs());
        levels.energy += (i64::from(value) * i64::from(value)) as u64;
    }
    levels.sounding = usize::from(levels.peak > 0);
    levels
}

#[test]
fn the_mix_sums_in_i32_and_saturates_exactly_once() -> io::Result<()> {
    let frames = 8;
    let samples = frames * 2;
    let mut accumulator = vec![0i32; samples];
    let mut out = vec![0i16; samples];

    // Three sources at 20,000 sum to 60,000, which one clamp turns into 32767.
    // A per-source clamp would have produced 32767 as well but from a different
    // sum; the test that separates them is the two-sided one below.
    let se = vec![20_000i16; samples];
    let voice = vec![20_000i16; samples];
    let bgm = vec![[20_000i16, 20_000]; frames];
    let mix = mix_into(&mut accumulator, &se, &voice, &bgm, &mut out);
    assert!(out.iter().all(|sample| *sample == i16::MAX));
    assert_eq!(mix.clipped, samples);
    assert_eq!(mix.peak, i32::from(i16::MAX));

    // Opposite signs cancel in i32 and never clip: a per-source clamp before
    // the sum would still be exact here, but a per-source *saturating add*
    // would not.
    let voice = vec![-20_000i16; samples];
    let bgm = vec![[-20_000i16, -20_000]; frames];
    let mix = mix_into(&mut accumulator, &se, &voice, &bgm, &mut out);
    assert!(out.iter().all(|sample| *sample == -20_000));
    assert_eq!(mix.clipped, 0);
    assert_eq!(mix.peak, 20_000);

    // Order does not change the mix; it only changes what the report says each
    // source contributed.
    let loud = vec![1_000i16; samples];
    let quiet = vec![0i16; samples];
    let silent_bgm = vec![[0i16, 0]; frames];
    let mut first = vec![0i16; samples];
    let mut second = vec![0i16; samples];
    let a = mix_into(&mut accumulator, &loud, &quiet, &silent_bgm, &mut first);
    let b = mix_into(&mut accumulator, &quiet, &loud, &silent_bgm, &mut second);
    assert_eq!(first, second);
    assert_eq!(a, b);
    assert_eq!(levels_of(&loud).rms(), 1_000);
    assert_eq!(levels_of(&quiet).rms(), 0);

    // The BGM block is stereo frames, so its left and right land on the right
    // interleaved slots.
    let bgm = vec![[100i16, -100]; frames];
    mix_into(&mut accumulator, &quiet, &quiet, &bgm, &mut out);
    assert!(
        out.as_chunks::<2>()
            .0
            .iter()
            .all(|pair| *pair == [100, -100])
    );
    Ok(())
}
