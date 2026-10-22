//! Audio timeline scheduling, mixing, diagnostics and checkpoints. Synthetic cases use
//! hand-computed expectations. Source-backed cases read configured game files and SAC tables. Tests
//! never open an audio device.
use lycoris_audio::{
    bank::SeBankSet,
    bgm_schedule::{BgmRequest, ScheduledBgm},
    mixer::DEFAULT_BLOCK_FRAMES,
    se_schedule::ENGINE_TICK_RATE,
    timeline::{AudioClock, AudioTimeline, SourceLevels, mix_into},
    voice_schedule::{
        ScheduledVoice, VOICE_BANK_SLOT, VOICE_P6, VOICE_P7, VoiceRequest, VoiceStream,
    },
};
use lycoris_formats::{
    seqw::{SOUND_KINDS, SoundIndex},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{io, path::PathBuf};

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

// --- 3. diagnostics are separate counters ----------------------------------

#[test]
fn late_starvation_and_underrun_never_share_a_counter() -> io::Result<()> {
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..4 {
        timeline.render_tick(&banks, &mut out)?;
    }
    // Nothing has run late, nothing has starved and no device exists.
    let clean = timeline.diagnostics();
    assert_eq!(clean.late_se + clean.late_bgm + clean.late_voice, 0);
    assert_eq!(clean.starvation_frames_bgm, 0);
    assert_eq!(clean.device_underrun_frames, 0);

    // One late BGM request moves exactly one counter.
    assert!(
        timeline
            .submit_bgm(ScheduledBgm {
                tick: 1,
                order: 0,
                request: BgmRequest::Stop { bank: 2, fade: 0 },
            })
            .is_some()
    );
    let late = timeline.diagnostics();
    assert_eq!(late.late_bgm, 1);
    assert_eq!(late.late_se, 0);
    assert_eq!(late.late_voice, 0);
    assert_eq!(late.starvation_frames_bgm, 0);
    assert_eq!(late.device_underrun_frames, 0);

    // A device underrun is copied in from the transport, never derived.
    timeline.observe_device_underruns(64);
    let observed = timeline.diagnostics();
    assert_eq!(observed.device_underrun_frames, 64);
    assert_eq!(observed.starvation_frames_bgm, 0);
    assert_eq!(observed.late_bgm, 1);
    Ok(())
}

// --- real assets ------------------------------------------------------------

fn usa_release() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .or_else(|| std::env::var_os("LYCORIS_USA_FOLDER"))
        .map(PathBuf::from)
}

/// A real voice reaches the mixed block through the native core-1 master, and
/// the engine-fixed operands survive the trip.
#[test]
fn a_voice_on_the_timeline_reaches_the_mixed_block() -> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: no USA release; set LYCORIS_GAME_PATH to run this");
        return Ok(());
    };
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let index = SoundIndex::load(source.as_ref(), 8 * 1024 * 1024)?;
    let kind = SOUND_KINDS
        .iter()
        .find(|entry| entry.kind == lycoris_audio::voice_schedule::VOICE_KIND)
        .ok_or_else(|| io::Error::other("kind 3 is missing"))?;
    let table = index.table(kind)?;
    let request = VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("overflow"))?;
    let slot = table.slot_of(request.alias)?;
    let disk_bytes = source.size(table.disk())?;
    let range = table
        .span(slot, disk_bytes)?
        .ok_or_else(|| io::Error::other("empty voice slot"))?;
    let container = source.read_range(table.disk(), range.start, range.end - range.start)?;

    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(error)?;
    timeline
        .voice_library_mut()
        .insert(request.alias, container.clone());
    timeline.submit_voice(ScheduledVoice {
        tick: 2,
        order: 0,
        request,
    });
    let mut reference = VoiceStream::new(DEFAULT_BLOCK_FRAMES);
    let mut source_pcm = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    let mut expected = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    let mut sounding = 0;
    let mut audible = 0;
    // Alias 340201001 stores 292 whole ADPCM blocks, so it sounds 8,176 input
    // samples; at pitch 0x0801 that is about 16,340 output frames, a little
    // over twenty engine ticks after it starts.
    for tick in 0..20u64 {
        reference.begin_frame();
        if tick == 2 {
            assert!(reference.start(request, container.clone())?);
        }
        let reference_stats = reference.render(&mut source_pcm);
        // Fixed-volume master 0x3fff applies 0x7ffe/32768 after the saturated
        // source sum. Arithmetic shift rounds negative samples downward;
        // neither source peak nor energy must equal the resulting output.
        for (target, sample) in expected.iter_mut().zip(&source_pcm) {
            *target = ((i32::from(*sample) * 0x7ffe) >> 15) as i16;
        }
        let report = timeline.render_tick(&banks, &mut out)?;
        assert_eq!(report.tick, tick);
        assert_eq!(report.se.peak, 0);
        assert_eq!(report.bgm.peak, 0);
        assert_eq!(out, expected, "native master PCM at tick {tick}");
        assert_eq!(
            report.mix,
            levels_of(&expected),
            "mixed levels at tick {tick}"
        );
        assert_eq!(
            report.voice,
            SourceLevels {
                sounding: reference_stats.sounding,
                clipped: reference_stats.clipped,
                ..levels_of(&source_pcm)
            },
            "source levels at tick {tick}"
        );
        if tick < 2 {
            assert_eq!(report.mix.peak, 0);
            assert_eq!(report.voice.sounding, 0);
        } else {
            assert_eq!(report.voice.sounding, 1, "tick {tick} fell silent early");
            assert_eq!(report.mix.clipped, 0);
            sounding += 1;
            audible += usize::from(report.voice.peak > 0);
        }
    }
    // A dialogue line opens quietly, so the first block can be exact zeros;
    // the rest of it is not.
    assert_eq!(sounding, 18);
    assert!(audible >= 17, "voice was silent for {audible} of 18 blocks");
    let positions = timeline.positions();
    assert_eq!(positions.tick, 20);
    assert_eq!(positions.sample, 16_000);
    assert_eq!(positions.voice_alias, Some(request.alias));
    assert_eq!(positions.bgm_music, None);
    let diagnostics = timeline.diagnostics();
    assert_eq!(diagnostics.voice_alias_unavailable, 0);
    assert_eq!(diagnostics.late_voice, 0);
    assert_eq!(diagnostics.starvation_frames_bgm, 0);
    assert_eq!(diagnostics.voice_pool_over_capacity, 0);
    assert_eq!(VOICE_BANK_SLOT, -1);
    assert_eq!((VOICE_P6, VOICE_P7), (0x70, 0x40));
    Ok(())
}
