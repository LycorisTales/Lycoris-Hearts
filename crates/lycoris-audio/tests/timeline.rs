//! Audio timeline scheduling, mixing, diagnostics and checkpoints. Synthetic cases use
//! hand-computed expectations. Source-backed cases read configured game files and SAC tables. Tests
//! never open an audio device.
use lycoris_audio::{
    bank::{SeBank, SeBankSet},
    bgm_schedule::{
        BgmAction, BgmRequest, BgmSchedule, BgmSource, BgmStream, MUSIC_MASTER_VOLUME,
        NATIVE_BGM_EE_ADMISSION_RUNS, NATIVE_SAC_FRESH_START_FRAMES, PLAYBACK_RAMP_TARGET,
        ScheduledBgm, music_disk_index, music_volume_register, stream_header_gain,
    },
    mixer::DEFAULT_BLOCK_FRAMES,
    se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest},
    sequencer::{PlaySe, VoiceEvent},
    timeline::{AudioClock, AudioTimeline, SourceLevels, mix_into},
    voice_schedule::{
        ScheduledVoice, VOICE_BANK_SLOT, VOICE_P6, VOICE_P7, VoiceRequest, VoiceStream,
    },
};
use lycoris_formats::{
    sac::{EncodedStream, decoder},
    seqw::{SOUND_KINDS, Seqw, SoundIndex},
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

/// Explicitly configured source from which the SAC coefficient tables are read.
fn retail_iso() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
}

fn sac_tables(iso: &std::path::Path) -> io::Result<decoder::Tables> {
    let [pass1, idct, pass3] = lycoris_audio::sac_tables::extract_payloads(iso)?;
    lycoris_audio::sac_tables::from_payloads(&pass1, &idct, &pass3)
}

#[test]
fn the_757_2_bgm_request_resolves_to_music_25_with_its_recorded_loop() -> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: no USA release; set LYCORIS_GAME_PATH to run this");
        return Ok(());
    };
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let mut schedule = BgmSchedule::try_new(48_000, ENGINE_TICK_RATE, 1).map_err(error)?;
    for (order, (tick, opcode, argument, operands)) in [
        (3u64, 0x70u8, 2u8, vec![1_638_400_000i64, 0]),
        (3, 0x71, 2, vec![]),
        (19, 0x72, 2, vec![15]),
        (19, 0x70, 2, vec![1_638_400_025, 0]),
        (20, 0x71, 2, vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let request = BgmRequest::decode(opcode, argument, &operands)
            .ok_or_else(|| io::Error::other("a 757/2 BGM command did not decode"))?;
        assert!(
            schedule
                .submit(ScheduledBgm {
                    tick,
                    order,
                    request
                })
                .is_none()
        );
    }
    let mut start = None;
    for tick in 0..300u64 {
        if let Some(BgmAction::Start { music, volume, .. }) = schedule.tick(tick, 1.0).action {
            start = Some((tick, music, volume));
        }
    }
    assert_eq!(start, Some((20, 25, 25_000)));
    assert_eq!(schedule.state().register(), 12_500);

    let disk = music_disk_index(25).ok_or_else(|| io::Error::other("music 25 has no disk file"))?;
    assert_eq!(disk, 66);
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let index = lycoris_core::DiskIndex(disk);
    let bytes = source.read_range(index, 0, source.size(index)?)?;
    let stream = EncodedStream::parse(&bytes)?;
    let entry = stream
        .loop_entry()?
        .ok_or_else(|| io::Error::other("music 25 has no loop entry"))?;
    // Music 25 loops to sequence 469 after skipping 767 samples; its target frame is independently decodable.
    assert_eq!(entry.sequence, 469);
    assert_eq!(entry.sample_offset, 767);

    let gain = stream_header_gain(schedule.state().register(), PLAYBACK_RAMP_TARGET);
    assert_eq!(gain, 12_402);
    assert_eq!(
        music_volume_register(25_000, MUSIC_MASTER_VOLUME),
        schedule.state().register()
    );
    Ok(())
}

/// Gain replay across a checkpoint, on the real music-25 stream: a checkpoint
/// taken before a volume change reproduces the same PCM after the change is
/// replayed, because the decoder's gain timeline is part of the checkpoint.
#[test]
fn bgm_gain_replay_survives_a_checkpoint_restore() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(
        music_disk_index(25).ok_or_else(|| io::Error::other("music 25 has no disk file"))?,
    );
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;
    let library_source = BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    };

    let register = music_volume_register(25_000, MUSIC_MASTER_VOLUME);
    let mut stream = BgmStream::start(library_source, register, PLAYBACK_RAMP_TARGET)?;
    assert_eq!(stream.gain(), 12_402);
    let mut block = vec![[0i16; 2]; 800];
    for _ in 0..4 {
        stream.read_into(&mut block)?;
    }
    let checkpoint = stream.checkpoint();
    let position = stream.position();
    assert_eq!(position, 3_200);

    // A `set_bgm_volume` half way down, then eight more blocks.
    stream.set_register(register / 2)?;
    assert_eq!(stream.gain(), stream_header_gain(register / 2, 127));
    let mut first = Vec::new();
    for _ in 0..8 {
        stream.read_into(&mut block)?;
        first.extend_from_slice(&block);
    }
    let changes = stream.gain_changes();

    stream.restore(&checkpoint)?;
    assert_eq!(stream.position(), position);
    assert_eq!(stream.gain(), 12_402);
    stream.set_register(register / 2)?;
    let mut second = Vec::new();
    for _ in 0..8 {
        stream.read_into(&mut block)?;
        second.extend_from_slice(&block);
    }
    assert_eq!(first, second);
    assert_eq!(stream.gain_changes(), changes);
    // The gain change is audible: the same eight blocks at the original gain
    // are not the same PCM.
    stream.restore(&checkpoint)?;
    let mut unchanged = Vec::new();
    for _ in 0..8 {
        stream.read_into(&mut block)?;
        unchanged.extend_from_slice(&block);
    }
    assert_ne!(first, unchanged);
    assert_eq!(stream.starved_frames(), 0);
    assert!(!stream.ended());
    Ok(())
}

/// Native BGM admission is delivered silence rather than decoder starvation.
/// It can end inside a render block, and a checkpoint retains the exact
/// remaining prefix without changing the immediate codec primitive above.
#[test]
fn bgm_native_admission_is_partial_and_checkpointed() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(
        music_disk_index(25).ok_or_else(|| io::Error::other("music 25 has no disk file"))?,
    );
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;
    let library_source = BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    };
    let register = music_volume_register(25_000, MUSIC_MASTER_VOLUME);
    let mut stream = BgmStream::start_with_native_admission(
        library_source,
        register,
        PLAYBACK_RAMP_TARGET,
        801,
    )?;
    let mut block = vec![[7i16; 2]; 800];
    assert_eq!(stream.read_into(&mut block)?, 0);
    assert!(block.iter().all(|frame| *frame == [0; 2]));
    assert_eq!(stream.startup_silence_remaining(), 1);
    assert_eq!(stream.position(), 0);
    assert_eq!(stream.starved_frames(), 0);

    let checkpoint = stream.checkpoint();
    stream.set_register(register / 2)?;
    assert_eq!(stream.read_into(&mut block)?, 799);
    assert_eq!(block[0], [0; 2]);
    assert_eq!(stream.startup_silence_remaining(), 0);
    assert_eq!(stream.position(), 799);
    assert_eq!(stream.starved_frames(), 0);
    let first = block.clone();

    stream.restore(&checkpoint)?;
    assert_eq!(stream.startup_silence_remaining(), 1);
    assert_eq!(stream.position(), 0);
    assert_eq!(
        stream.gain(),
        stream_header_gain(register, PLAYBACK_RAMP_TARGET)
    );
    stream.set_register(register / 2)?;
    assert_eq!(stream.read_into(&mut block)?, 799);
    assert_eq!(block, first);
    Ok(())
}

#[test]
fn a_real_voice_body_keys_on_at_the_engines_own_level() -> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: no USA release; set LYCORIS_GAME_PATH to run this");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let index = SoundIndex::load(source.as_ref(), 8 * 1024 * 1024)?;
    let kind = SOUND_KINDS
        .iter()
        .find(|entry| entry.kind == lycoris_audio::voice_schedule::VOICE_KIND)
        .ok_or_else(|| io::Error::other("kind 3 is missing from the sound-kind table"))?;
    let table = index.table(kind)?;

    // The 757/2 trace's own page-voice base: `0x74` mode 31 with 340201.
    let request =
        VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    assert_eq!(request.alias, 340_201_001);
    let slot = table.slot_of(request.alias)?;
    let disk_bytes = source.size(table.disk())?;
    let range = table
        .span(slot, disk_bytes)?
        .ok_or_else(|| io::Error::other("the voice entry is an empty slot"))?;
    let container = source.read_range(table.disk(), range.start, range.end - range.start)?;
    let record = Seqw::parse(&container)?.sequence_record(0)?;
    assert_eq!((record.field_06, record.field_08), (0x0300, 25));

    let mut stream = VoiceStream::new(DEFAULT_BLOCK_FRAMES);
    stream.begin_frame();
    assert!(stream.start(request, container.clone())?);
    let started = stream
        .current()
        .ok_or_else(|| io::Error::other("the voice did not start"))?;
    assert_eq!(started.alias, request.alias);

    let mut block = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    let stats = stream.render(&mut block);
    assert_eq!(stats.frames, DEFAULT_BLOCK_FRAMES);
    assert_eq!(stats.sounding, 1);
    assert_eq!(stats.clipped, 0);

    // Nothing was dropped and the key-on carries the documented registers.
    let key_ons: Vec<_> = stream
        .events()
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn {
                note,
                velocity,
                program,
                key,
                ..
            } => Some((*note, *velocity, *program, *key)),
            _ => None,
        })
        .collect();
    let (note, velocity, program, key) = key_ons
        .first()
        .copied()
        .ok_or_else(|| io::Error::other("the voice produced no key-on"))?;
    // Bank select contributes 1 << 14; the program bytes contribute (0x75 << 7) | 0x1E = 0x3A9E,
    // giving program 0x7A9E. Alias 10101001 selects 0x6000.
    assert_eq!(program, 0x7a9e);
    assert_eq!(note, 0x3c);
    assert_eq!(velocity, 0x7f);
    // Pitch 0x0801 gives 48000 * 0x801 / 0x1000 = 24011.7 Hz.
    assert_eq!(key.pitch, 0x0801);
    assert_eq!(key.voll, 8_599);
    assert_eq!(key.volr, 8_736);
    // The default articulation, which is what the voice bank ships.
    assert_eq!((key.adsr1, key.adsr2), (0x053f, 0x5fc3));
    assert_eq!(stream.started(), 1);
    assert_eq!(stream.cut(), 0);
    assert!(stream.refusals().is_empty());

    let next =
        VoiceRequest::new(340_201, 2).ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    let slot = table.slot_of(next.alias)?;
    let range = table
        .span(slot, disk_bytes)?
        .ok_or_else(|| io::Error::other("the second voice entry is empty"))?;
    let next_container = source.read_range(table.disk(), range.start, range.end - range.start)?;
    let next_record = Seqw::parse(&next_container)?.sequence_record(0)?;
    assert_eq!((next_record.field_06, next_record.field_08), (0x0300, 25));
    stream.begin_frame();
    let outgoing = stream.current().unwrap();
    assert_eq!(stream.stop(0x2000_0000, 0x7000_0000, 6), 1);
    let stopped = stream.sequence_info(outgoing.slot).unwrap();
    assert_eq!(stopped.volume, 127);
    assert!(stopped.stopping);
    assert!(stream.start(next, next_container)?);
    assert_eq!(stream.cut(), 1);
    // Both source records have kind 0x300 and priority 25. Same-kind admission
    // permits only one and marks the equal-priority predecessor for teardown,
    // even while its explicitly requested six-frame stop ramp is running.
    let stats = stream.render(&mut block);
    assert_eq!(stats.sounding, 1);
    assert!(stream.sequence_info(outgoing.slot).is_none());
    assert_eq!(stream.sources().len(), 1);
    assert_eq!(stream.live().len(), 1);
    assert_eq!(stream.current().map(|voice| voice.alias), Some(next.alias));
    let successor = stream
        .sequence_info(stream.current().unwrap().slot)
        .unwrap();
    assert_eq!((successor.kind, successor.priority), (0x0300, 25));
    assert_eq!(successor.volume, 127);
    assert!(!successor.stopping);
    let displaced: Vec<_> = stream
        .events()
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::Stolen { voice } => Some(*voice),
            _ => None,
        })
        .collect();
    assert_eq!(displaced, vec![0]);
    assert!(stream.events().iter().any(|event| matches!(
        event,
        VoiceEvent::SequenceEnd { sequence } if *sequence == outgoing.slot
    )));

    // Real alias 10101001 has native kind 0x305. Its outgoing body therefore
    // retains all six controller steps while alias 340201001 keys on.
    let long =
        VoiceRequest::new(10_101, 1).ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    let range = table
        .span(table.slot_of(long.alias)?, disk_bytes)?
        .ok_or_else(|| io::Error::other("the long voice entry is empty"))?;
    let long_container = source.read_range(table.disk(), range.start, range.end - range.start)?;
    let long_record = Seqw::parse(&long_container)?.sequence_record(0)?;
    assert_eq!((long_record.field_06, long_record.field_08), (0x0305, 25));
    let mut retained = VoiceStream::new(DEFAULT_BLOCK_FRAMES);
    retained.begin_frame();
    assert!(retained.start(long, long_container)?);
    assert_eq!(retained.render(&mut block).sounding, 1);
    let outgoing = retained.current().unwrap();
    retained.begin_frame();
    assert_eq!(retained.stop(0x2000_0000, 0x7000_0000, 6), 1);
    assert!(retained.start(request, container)?);
    let successor = retained.current().unwrap();
    assert_ne!(outgoing.bank, successor.bank);
    assert_ne!(outgoing.slot, successor.slot);
    assert_eq!(retained.cut(), 1);
    for (frame, volume) in [106, 85, 64, 43, 22, 0].into_iter().enumerate() {
        if frame != 0 {
            retained.begin_frame();
        }
        assert_eq!(retained.render(&mut block).sounding, 2);
        let tail = retained.sequence_info(outgoing.slot).unwrap();
        assert_eq!((tail.kind, tail.priority), (0x0305, 25));
        assert_eq!(tail.volume, volume);
        assert!(tail.stopping);
        let incoming = retained.sequence_info(successor.slot).unwrap();
        assert_eq!((incoming.kind, incoming.priority), (0x0300, 25));
        assert_eq!(incoming.volume, 127);
        assert!(!incoming.stopping);
        assert_eq!(retained.sources().len(), 2);
        assert_eq!(retained.live().len(), 2);
        assert!(
            !retained
                .events()
                .iter()
                .any(|event| matches!(event, VoiceEvent::Stolen { .. }))
        );
    }
    retained.begin_frame();
    assert_eq!(retained.render(&mut block).sounding, 1);
    assert!(retained.sequence_info(outgoing.slot).is_none());
    assert_eq!(retained.sources().len(), 1);
    assert_eq!(retained.live().len(), 1);
    assert_eq!(
        retained.current().map(|voice| voice.alias),
        Some(request.alias)
    );
    Ok(())
}

#[test]
fn real_voice_key_class_and_all_stops_preserve_unrelated_looping_se_and_dual_checkpoint_pcm()
-> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: no USA release; set LYCORIS_GAME_PATH to run this");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let index = SoundIndex::load(source.as_ref(), 8 * 1024 * 1024)?;
    let kind = SOUND_KINDS.iter().find(|kind| kind.kind == 3).unwrap();
    let table = index.table(kind)?;
    let disk_bytes = source.size(table.disk())?;
    let mut requests = [
        VoiceRequest::new(10_101, 1).unwrap(),
        VoiceRequest::new(340_201, 1).unwrap(),
    ];
    requests[0].key = 0x2123_4567;
    requests[1].key = 0x2000_0008;
    let mut containers = Vec::new();
    for request in requests {
        let range = table
            .span(table.slot_of(request.alias)?, disk_bytes)?
            .unwrap();
        containers.push(source.read_range(table.disk(), range.start, range.end - range.start)?);
    }
    let ambient = match lycoris_formats::seqw::map_bank(source.as_ref(), 6, 64 * 1024 * 1024)? {
        lycoris_formats::seqw::MapSlot::Bank(bytes) => bytes,
        other => {
            return Err(io::Error::other(format!(
                "qualified map6 ambience missing: {other:?}"
            )));
        }
    };
    source.validate_revision(&revision)?;
    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(8, "source map6 ambience", ambient)?);
    for (key, mask, affected) in [
        (0x2123_4567, 0x7fff_ffff, [true, false, false]),
        (0x2000_0000, 0x7000_0000, [true, true, false]),
        (0, 0, [true, true, true]),
        (0x3000_0000, 0x7000_0000, [false, false, false]),
    ] {
        let mut timeline =
            AudioTimeline::engine_default().map_err(|error| io::Error::other(error.to_string()))?;
        for (request, container) in requests.iter().zip(&containers) {
            timeline
                .voice_library_mut()
                .insert(request.alias, container.clone());
            timeline
                .arm_secondary_voice_lane()
                .insert(request.alias, container.clone());
        }
        timeline.submit_se(ScheduledRequest {
            tick: 0,
            order: 0,
            request: AudioRequest::PlaySe(PlaySe {
                bank: 8,
                id: 259,
                packed: 0x1000_0001,
                params: requests[0].params,
                positional: false,
                spatial: None,
            }),
        });
        for (order, request) in requests.iter().enumerate() {
            timeline.submit_voice(ScheduledVoice {
                tick: 0,
                order: order + 1,
                request: *request,
            });
        }
        timeline.submit_se(ScheduledRequest {
            tick: 1,
            order: 0,
            request: AudioRequest::StopSe { key, mask, fade: 6 },
        });
        let mut first = vec![0; 1600];
        let mut second = vec![0; 1600];
        let initial = timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        assert!(initial.se.peak > 0 && initial.voice.peak > 0);
        let mut checkpoint = None;
        let mut following = Vec::new();
        for (frame, volume) in [106, 85, 64, 43, 22, 0].into_iter().enumerate() {
            let report = timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
            let state = timeline.voice_future_inspection();
            for lane in [&state.primary, state.secondary.as_ref().unwrap()] {
                for (index, request) in requests.iter().enumerate() {
                    let info = lane
                        .sequences
                        .iter()
                        .find(|(_, info)| info.key == (request.key | 0x8000_0000))
                        .unwrap()
                        .1;
                    assert_eq!(info.volume, if affected[index] { volume } else { 127 });
                    assert_eq!(info.stopping, affected[index]);
                }
            }
            let info = timeline.se_synth().sequence_info(0).unwrap();
            assert_eq!(info.volume, if affected[2] { volume } else { 127 });
            if !affected[2] {
                assert!(
                    report.se.peak > 0,
                    "class/key dialogue stop must preserve actual ambience"
                );
            }
            if frame == 2 {
                checkpoint = Some((timeline.checkpoint(), timeline.voice_future_digest()));
            }
            if frame > 2 {
                following.push((
                    first.clone(),
                    second.clone(),
                    timeline.voice_future_digest(),
                ));
            }
        }
        let report = timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        following.push((
            first.clone(),
            second.clone(),
            timeline.voice_future_digest(),
        ));
        assert_eq!(
            timeline.voice_future_inspection().primary.sources.len(),
            2 - usize::from(affected[0]) - usize::from(affected[1])
        );
        if !affected[2] {
            assert!(report.se.peak > 0);
        }
        if affected == [true, true, true] {
            assert!(first.iter().all(|sample| *sample == 0));
        }
        let (checkpoint, future) = checkpoint.unwrap();
        timeline.restore(&checkpoint)?;
        assert_eq!(timeline.voice_future_digest(), future);
        for (expected_first, expected_second, expected_future) in following {
            timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
            assert_eq!(first, expected_first);
            assert_eq!(second, expected_second);
            assert_eq!(timeline.voice_future_digest(), expected_future);
        }
    }
    Ok(())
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

/// A checkpoint of a timeline that is actually carrying BGM reproduces the same
/// mixed blocks, sample for sample.
#[test]
fn a_timeline_checkpoint_reproduces_the_same_mixed_blocks_with_bgm() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(
        music_disk_index(25).ok_or_else(|| io::Error::other("music 25 has no disk file"))?,
    );
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;

    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(error)?;
    timeline.bgm_library_mut().insert(BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    });
    for (order, (tick, opcode, argument, operands)) in [
        (0u64, 0x70u8, 2u8, vec![1_638_400_025i64, 0]),
        (1, 0x71, 2, vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let request = BgmRequest::decode(opcode, argument, &operands)
            .ok_or_else(|| io::Error::other("BGM command did not decode"))?;
        timeline.submit_bgm(ScheduledBgm {
            tick,
            order,
            request,
        });
    }
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..4 {
        timeline.render_tick(&banks, &mut out)?;
    }
    let positions = timeline.positions();
    assert_eq!(positions.bgm_music, Some(25));
    assert_eq!(positions.bgm_gain, 12_402);
    assert_eq!(positions.bgm_register, 12_500);
    // It opened on tick 1, but these first three blocks belong to the native
    // cold-start admission. The immediate codec primitive is still at source
    // sample zero, and the checkpoint below lands in the middle of that state.
    assert_eq!(positions.bgm_sample, 0);
    assert_eq!(
        timeline.bgm().map(BgmStream::startup_silence_remaining),
        Some(25_664 - 2_400)
    );
    assert_eq!(positions.tick, 4);
    assert_eq!(positions.sample, 3_200);

    let checkpoint = timeline.checkpoint();
    assert_eq!(checkpoint.positions(), positions);
    let mut first = Vec::new();
    let mut reports = Vec::new();
    // Cross the partial-block admission boundary and retain enough source PCM
    // to prove restore reproduces both the boundary and audible decoding.
    for _ in 0..40 {
        reports.push(timeline.render_tick(&banks, &mut out)?);
        first.extend_from_slice(&out);
    }
    assert!(first.iter().any(|sample| *sample != 0));

    timeline.restore(&checkpoint)?;
    assert_eq!(timeline.positions(), positions);
    let mut second = Vec::new();
    for expected in &reports {
        let report = timeline.render_tick(&banks, &mut out)?;
        assert_eq!(&report, expected);
        second.extend_from_slice(&out);
    }
    assert_eq!(first, second);
    assert_eq!(timeline.diagnostics().starvation_frames_bgm, 0);
    Ok(())
}

/// A fresh inactive SAC player takes the source-derived EE plus IOP admission,
/// a repeated play of the current bank does not restart it, and a completed
/// stop makes the next play fresh again.
#[test]
fn timeline_bgm_admission_obeys_repeat_stop_and_restart_lifecycle() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let error = |error: lycoris_audio::clock::ClockError| io::Error::other(error.to_string());
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(
        music_disk_index(25).ok_or_else(|| io::Error::other("music 25 has no disk file"))?,
    );
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(error)?;
    timeline.bgm_library_mut().insert(BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    });
    for (order, (tick, request)) in [
        (
            0,
            BgmRequest::Set(lycoris_audio::bgm_schedule::BgmInfo {
                bank: 2,
                music: 25,
                volume: 25_000,
                ..Default::default()
            }),
        ),
        (1, BgmRequest::Play { bank: 2 }),
        // The native playing-bank guard makes this a no-op.
        (2, BgmRequest::Play { bank: 2 }),
        (3, BgmRequest::Stop { bank: 2, fade: 0 }),
        (5, BgmRequest::Play { bank: 2 }),
    ]
    .into_iter()
    .enumerate()
    {
        timeline.submit_bgm(ScheduledBgm {
            tick,
            order,
            request,
        });
    }

    let startup = NATIVE_BGM_EE_ADMISSION_RUNS * 800 + NATIVE_SAC_FRESH_START_FRAMES;
    assert_eq!(startup, 25_664);
    let mut out = vec![7i16; DEFAULT_BLOCK_FRAMES * 2];
    timeline.render_tick(&banks, &mut out)?;
    assert!(timeline.bgm().is_none());

    timeline.render_tick(&banks, &mut out)?;
    let stream = timeline
        .bgm()
        .ok_or_else(|| io::Error::other("fresh BGM did not start"))?;
    assert_eq!(stream.startup_silence_remaining(), startup - 800);
    assert_eq!(stream.position(), 0);
    assert!(out.iter().all(|sample| *sample == 0));

    timeline.render_tick(&banks, &mut out)?;
    let stream = timeline
        .bgm()
        .ok_or_else(|| io::Error::other("repeated play stopped the BGM"))?;
    assert_eq!(stream.startup_silence_remaining(), startup - 1_600);
    assert_eq!(stream.position(), 0);

    timeline.render_tick(&banks, &mut out)?;
    assert!(timeline.bgm().is_none());
    timeline.render_tick(&banks, &mut out)?;
    assert!(timeline.bgm().is_none());
    timeline.render_tick(&banks, &mut out)?;
    let stream = timeline
        .bgm()
        .ok_or_else(|| io::Error::other("BGM did not restart after stop"))?;
    assert_eq!(stream.startup_silence_remaining(), startup - 800);
    assert_eq!(stream.position(), 0);
    assert_eq!(timeline.diagnostics().starvation_frames_bgm, 0);
    Ok(())
}

/// Independent native split oracle: raw frames retain post-fade EE synthesis
/// while only pre-fade entropy/cursor returns. No restore helper builds expected PCM.
#[test]
fn native_push_pop_restores_producer_but_retains_post_fade_synthesis() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: USA source and retail tables required");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(music_disk_index(25).unwrap());
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;
    let prepared = BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    };
    let register = music_volume_register(25_000, MUSIC_MASTER_VOLUME);
    let mut actual = BgmStream::start(prepared, register, PLAYBACK_RAMP_TARGET)?;
    let mut lead = vec![[0; 2]; 64 * 1024 - 17];
    actual.read_into(&mut lead)?;
    let pushed = actual.producer_checkpoint();
    let full_rewind = actual.checkpoint();
    // The native output queue is not part of Push. Finish these17 already
    // produced samples, then let six lower-gain producer blocks run during fade.
    actual.read_into(&mut [[0; 2]; 17])?;
    let mut encoded = EncodedStream::parse(&bytes)?;
    let mut state = decoder::State::default();
    let mut arithmetic = lycoris_formats::sac::arithmetic::Portable::default();
    let mut parameters = decoder::FrameParameters {
        gain: stream_header_gain(register, PLAYBACK_RAMP_TARGET),
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    for _ in 0..64 {
        let frame = encoded
            .next_frame()?
            .ok_or_else(|| io::Error::other("short source"))?;
        state.decode_frame(
            encoded.model(),
            &frame,
            &tables,
            &parameters,
            &mut arithmetic,
        )?;
    }
    let producer_cursor = encoded.clone();
    let entropy = state.entropy.clone();
    let mut block = [[0; 2]; 1024];
    for numerator in (0..6).rev() {
        let volume = register * numerator / 6;
        actual.set_register(volume)?;
        actual.read_into(&mut block)?;
        parameters.gain = stream_header_gain(volume, PLAYBACK_RAMP_TARGET);
        let frame = encoded
            .next_frame()?
            .ok_or_else(|| io::Error::other("short fade source"))?;
        state.decode_frame(
            encoded.model(),
            &frame,
            &tables,
            &parameters,
            &mut arithmetic,
        )?;
    }
    state.entropy = entropy;
    encoded = producer_cursor;
    parameters.gain = stream_header_gain(register, PLAYBACK_RAMP_TARGET);
    let frame = encoded
        .next_frame()?
        .ok_or_else(|| io::Error::other("short resumed source"))?;
    let decoded = state.decode_frame(
        encoded.model(),
        &frame,
        &tables,
        &parameters,
        &mut arithmetic,
    )?;
    let mut expected = [0i16; 2048];
    decoded.write_output_interleaved(encoded.joint_stereo(), &mut expected);
    actual.restore_producer(&pushed, register)?;
    assert_eq!(
        actual.position(),
        64 * 1024,
        "resume uses producer boundary, excluding queued17 samples"
    );
    actual.read_into(&mut block)?;
    let got: Vec<i16> = block.into_iter().flatten().collect();
    assert_eq!(got.as_slice(), expected);
    let mut wrong = BgmStream::start(prepared, register, PLAYBACK_RAMP_TARGET)?;
    wrong.read_into(&mut block)?;
    assert_ne!(
        got,
        block.into_iter().flatten().collect::<Vec<_>>(),
        "not fresh sample zero"
    );
    wrong.restore(&full_rewind)?;
    wrong.read_into(&mut block)?;
    assert_ne!(
        got,
        block.into_iter().flatten().collect::<Vec<_>>(),
        "not a full pre-fade decoder rewind"
    );
    Ok(())
}

#[test]
fn native_push_pop_timeline_checkpoint_retains_single_pending_producer() -> io::Result<()> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        println!("skipped: USA source and retail tables required");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(music_disk_index(25).unwrap());
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = sac_tables(&iso)?;
    let banks = SeBankSet::new();
    let mut timeline =
        AudioTimeline::engine_default().map_err(|e| io::Error::other(e.to_string()))?;
    timeline.bgm_library_mut().insert(BgmSource {
        music: 25,
        input: &bytes,
        tables: &tables,
    });
    for (order, request) in [
        BgmRequest::Set(lycoris_audio::bgm_schedule::BgmInfo {
            bank: 2,
            music: 25,
            volume: 25_000,
            ..Default::default()
        }),
        BgmRequest::Play { bank: 2 },
    ]
    .into_iter()
    .enumerate()
    {
        timeline.submit_bgm(ScheduledBgm {
            tick: 0,
            order,
            request,
        });
    }
    let mut out = vec![0; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..100 {
        timeline.render_tick(&banks, &mut out)?;
    }
    let pause_position = timeline.positions().bgm_sample;
    assert!(pause_position > 1024);
    timeline.submit_bgm(ScheduledBgm {
        tick: 100,
        order: 0,
        request: BgmRequest::Pause { bank: 2, fade: 6 },
    });
    for _ in 0..10 {
        timeline.render_tick(&banks, &mut out)?;
    }
    assert!(timeline.bgm().is_none());
    let paused = timeline.checkpoint();
    let mut evidence = Vec::new();
    for replay in 0..3 {
        if replay != 0 {
            timeline.restore(&paused)?;
        }
        timeline.submit_bgm(ScheduledBgm {
            tick: 110,
            order: 0,
            request: BgmRequest::Play { bank: 2 },
        });
        timeline.render_tick(&banks, &mut out)?;
        let resumed = timeline.positions().bgm_sample;
        assert!(
            resumed >= pause_position && resumed <= pause_position + 1024 + 800,
            "producer resumes near pre-fade boundary, excluding six fade frames"
        );
        assert_eq!(timeline.bgm().unwrap().startup_silence_remaining(), 0);
        assert_eq!(timeline.bgm().unwrap().ramp(), 0);
        evidence.push((out.clone(), timeline.positions()));
        let held_clock = timeline.positions().tick;
        for update in 1..=60 {
            if replay == 2 {
                timeline.render_host_hold_dual(&banks, &mut out, None)?;
                assert_eq!(
                    timeline.positions().tick,
                    held_clock,
                    "host holds must not advance EE time"
                );
            } else {
                timeline.render_tick(&banks, &mut out)?;
            }
            assert_eq!(
                timeline.bgm().unwrap().ramp(),
                127 * update / 60,
                "IOP ramp advances once per VBlank, independently of decoded block count"
            );
        }
    }
    assert_eq!(evidence[0], evidence[1]);
    assert_eq!(evidence[0], evidence[2]);
    Ok(())
}
