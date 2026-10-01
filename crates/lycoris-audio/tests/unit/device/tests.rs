use super::*;
use crate::transport;

#[test]
fn listener_preview_changes_already_queued_pcm_without_moving_completion_or_clock()
-> Result<(), transport::Error> {
    let (mut tx, mut rx, control) = transport::channel(32)?;
    let generation = control.generation();
    tx.try_push(generation, &[[1200, -400]; 12])?;
    tx.finish(generation)?;
    let stats = DeviceStats::default();
    let committed = stats.listener.settings();
    stats.listener.set(ListenerSettings {
        speaker_mode: 1,
        volume: crate::recovery::UNITY_VOLUME / 2,
        ..committed
    });
    let mut output = [0i16; 8];
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [200; 8]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 4);
    stats.listener.set(ListenerSettings {
        mute: true,
        ..committed
    });
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [0; 8]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 8);
    stats.listener.set(committed);
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [1200, -400, 1200, -400, 1200, -400, 1200, -400]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 12);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 0);
    // An EOF marker exactly past a full callback is observed on the next.
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [0; 8]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 12);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 0);
    assert_eq!(
        stats.completion_generation.load(Ordering::Acquire),
        generation.value()
    );
    Ok(())
}

#[test]
fn listener_disabled_is_silent_and_mono_handles_full_scale_without_overflow() {
    assert_eq!(
        ListenerSettings {
            enabled: false,
            ..ListenerSettings::default()
        }
        .process([i16::MAX, i16::MIN]),
        [0; 2]
    );
    let mono = ListenerSettings {
        speaker_mode: 1,
        ..ListenerSettings::default()
    };
    assert_eq!(mono.process([i16::MAX; 2]), [i16::MAX; 2]);
    assert_eq!(mono.process([i16::MIN; 2]), [i16::MIN; 2]);
    assert_eq!(mono.process([i16::MAX, i16::MIN]), [0; 2]);
}

#[test]
fn native_event_mode_is_not_folded_again_while_movie_pcm_and_menu_preview_are_independent() {
    let movie = ListenerControl::default();
    movie.set(ListenerSettings {
        speaker_mode: 1,
        ..Default::default()
    });
    let event = movie.fork_pcm_stage(false);
    // Unequal zone speaker factors from Csm must stay unequal; Csd only
    // averages stream PCM. Both endpoint-local stages share listener edits.
    assert_eq!(event.settings().speaker_mode, 1);
    assert_eq!(event.callback_settings().process([1200, 400]), [1200, 400]);
    assert_eq!(movie.callback_settings().process([1200, 400]), [800, 800]);
    event.set(ListenerSettings {
        mute: true,
        speaker_mode: 3,
        ..Default::default()
    });
    assert!(movie.settings().mute);
    assert_eq!(movie.settings().speaker_mode, 3);
    assert_eq!(movie.callback_settings().process([1200, 400]), [0, 0]);
    event.set(ListenerSettings {
        speaker_mode: 1,
        ..Default::default()
    });
    assert_eq!(event.callback_settings().process([1200, 400]), [1200, 400]);
    assert_eq!(movie.callback_settings().process([1200, 400]), [800, 800]);
}

fn fill<T: DeviceSample>(consumer: &mut Consumer, output: &mut [T], stats: &DeviceStats) {
    fill_with_completion(consumer, output, stats, |_, _| {});
}

#[test]
fn completion_fence_uses_exact_tail_and_is_frozen_across_silent_callbacks()
-> Result<(), transport::Error> {
    let (mut tx, mut rx, mut control) = transport::channel(512)?;
    let generation = control.generation();
    tx.try_push(generation, &[[3, -3]; 300])?;
    tx.finish(generation)?;
    let stats = DeviceStats::default();
    let mut recorder = CompletionRecorder::default();
    let mut output = [0i16; 1024];
    fill_with_completion(&mut rx, &mut output, &stats, |generation, offset| {
        recorder.observe(
            &stats.drain_fence,
            generation,
            completion_deadline(1_000_000_000, offset, 48_000),
        );
    });
    assert_eq!(
        stats.drain_fence.read(generation.value()),
        Some(Ok(1_006_250_000))
    );
    assert_eq!(
        stats.completion_generation.load(Ordering::Acquire),
        generation.value()
    );
    fill_with_completion(&mut rx, &mut output, &stats, |generation, offset| {
        recorder.observe(
            &stats.drain_fence,
            generation,
            completion_deadline(2_000_000_000, offset, 48_000),
        );
    });
    assert_eq!(
        stats.drain_fence.read(generation.value()),
        Some(Ok(1_006_250_000))
    );
    let new = control.invalidate()?;
    tx.try_push(new, &[[4, -4]])?;
    fill_with_completion(&mut rx, &mut output, &stats, |_, _| {
        panic!("new stream has no EOF")
    });
    assert_eq!(stats.completion_generation.load(Ordering::Acquire), 0);
    assert_eq!(stats.drain_fence.read(new.value()), None);
    tx.finish(new)?;
    fill_with_completion(&mut rx, &mut output, &stats, |generation, offset| {
        recorder.observe(
            &stats.drain_fence,
            generation,
            completion_deadline(3_000_000_000, offset, 48_000),
        );
    });
    assert_eq!(stats.drain_fence.read(new.value()), Some(Ok(3_000_000_000)));
    assert_eq!(stats.drain_fence.read(generation.value()), None);
    Ok(())
}

#[test]
fn timestamp_boundaries_and_in_progress_publication_are_explicit() {
    assert_eq!(completion_deadline(100, 1, 48_000), Some(20_934));
    assert_eq!(completion_deadline(100, 0, 48_000), Some(100));
    assert_eq!(completion_deadline(100, 0, 0), None);
    assert_eq!(completion_deadline(u128::MAX, 1, 48_000), None);
    assert_eq!(completion_deadline(u128::from(u64::MAX), 1, 48_000), None);
    let fence = DrainFence::default();
    fence.publish(7, Some(100));
    assert_eq!(fence.read(7), Some(Ok(100)));
    fence.sequence.fetch_add(1, Ordering::SeqCst);
    assert_eq!(fence.read(7), None);
    fence.sequence.fetch_add(1, Ordering::SeqCst);
    fence.publish(8, None);
    assert_eq!(fence.read(8), Some(Err(())));
    assert_eq!(fence.read(7), None);
}

#[test]
fn formats_preserve_stereo_extrema_and_underflow_silence() -> Result<(), transport::Error> {
    let input = [[i16::MIN, i16::MAX], [0, -1]];
    let (mut tx, mut rx, control) = transport::channel(4)?;
    let stats = DeviceStats::default();
    tx.try_push(control.generation(), &input)?;
    let mut signed = [7i16; 6];
    fill(&mut rx, &mut signed, &stats);
    assert_eq!(signed, [i16::MIN, i16::MAX, 0, -1, 0, 0]);
    tx.try_push(control.generation(), &input)?;
    let mut unsigned = [7u16; 6];
    fill(&mut rx, &mut unsigned, &stats);
    assert_eq!(unsigned, [0, 65535, 32768, 32767, 32768, 32768]);
    tx.try_push(control.generation(), &input)?;
    let mut floats = [7f32; 6];
    fill(&mut rx, &mut floats, &stats);
    assert_eq!(
        floats,
        [-1.0, 32767.0 / 32768.0, 0.0, -1.0 / 32768.0, 0.0, 0.0]
    );
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 6);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 3);
    Ok(())
}

#[test]
fn callback_chunks_preserve_order_and_bad_buffer_preserves_queue() -> Result<(), transport::Error> {
    let (mut tx, mut rx, control) = transport::channel(512)?;
    let input: Vec<_> = (0..300i16).map(|v| [v, -v]).collect();
    tx.try_push(control.generation(), &input)?;
    let stats = DeviceStats::default();
    let mut invalid = [9u16; 3];
    fill(&mut rx, &mut invalid, &stats);
    assert_eq!(invalid, [32768; 3]);
    let mut output = [9i16; 604];
    fill(&mut rx, &mut output, &stats);
    for (actual, expected) in output[..600].as_chunks::<2>().0.iter().zip(input) {
        assert_eq!(*actual, expected);
    }
    assert_eq!(&output[600..], &[0; 4]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 300);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 2);
    assert_eq!(stats.errors.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn stream_errors_are_classified_before_anything_is_closed() {
    use cpal::ErrorKind;
    for kind in [
        ErrorKind::DeviceNotAvailable,
        ErrorKind::StreamInvalidated,
        ErrorKind::HostUnavailable,
    ] {
        assert_eq!(classify(&cpal::Error::new(kind)), DeviceLoss::Lost);
    }
    for kind in [ErrorKind::DeviceBusy, ErrorKind::ResourceExhausted] {
        assert_eq!(classify(&cpal::Error::new(kind)), DeviceLoss::Retry);
    }
    for kind in [ErrorKind::Xrun, ErrorKind::RealtimeDenied] {
        assert_eq!(classify(&cpal::Error::new(kind)), DeviceLoss::Glitch);
    }
    assert_eq!(
        classify(&cpal::Error::new(ErrorKind::DeviceChanged)),
        DeviceLoss::Rerouted
    );
    // An unrecognised kind is never assumed to be reopenable.
    assert_eq!(
        classify(&cpal::Error::new(ErrorKind::PermissionDenied)),
        DeviceLoss::Fatal
    );
    assert!(DeviceLoss::Lost.needs_reopen() && DeviceLoss::Retry.needs_reopen());
    assert!(!DeviceLoss::Glitch.needs_reopen() && !DeviceLoss::Rerouted.needs_reopen());
    assert!(!DeviceLoss::Fatal.needs_reopen());
    let stats = DeviceStats::default();
    assert_eq!(stats.loss(), None);
    stats
        .error_class
        .store(DeviceLoss::Lost.code(), Ordering::Release);
    assert_eq!(stats.loss(), Some(DeviceLoss::Lost));
}

#[test]
fn the_timestamp_log_is_bounded_and_ordered() {
    let stats = DeviceStats::with_timestamp_capacity(2);
    for index in 0..5u64 {
        stats.timestamps.record(TimestampSample {
            callback_nanos: index,
            playback_nanos: index + 10,
            frames_before: index * 100,
        });
    }
    let samples = stats.timestamp_samples();
    assert_eq!(samples.len(), 2, "a full log stops rather than wrapping");
    assert_eq!(samples[0].callback_nanos, 0);
    assert_eq!(samples[1].frames_before, 100);
    assert!(DeviceStats::default().timestamp_samples().is_empty());
}

#[test]
fn a_timestamp_run_is_summarised_without_a_device() {
    // A stream taking 480 frames every 10 ms at 48 kHz, with the write
    // running one buffer ahead and a constant 30 ms predicted delay.
    let samples: Vec<_> = (0..101u64)
        .map(|index| TimestampSample {
            callback_nanos: index * 10_000_000,
            playback_nanos: index * 10_000_000 + 30_000_000,
            frames_before: 480 + index * 480,
        })
        .collect();
    let summary = summarise_timestamps(&samples, 48_000);
    assert_eq!(summary.observations, 101);
    assert_eq!(summary.invalid, 0);
    assert_eq!(summary.callback_regressions, 0);
    assert_eq!(summary.playback_regressions, 0);
    assert_eq!(summary.delay_median_micros, 30_000);
    assert_eq!(summary.span_micros, 1_000_000);
    assert!((summary.implied_rate_hz - 48_000.0).abs() < 1e-6);
    assert!(summary.rate_deviation_ppm.abs() < 1e-6);
    assert!((summary.steady_rate_hz - 48_000.0).abs() < 1e-6);
    assert!(summary.steady_deviation_ppm.abs() < 1e-6);
    assert!(summary.lead_min_frames.abs() < 1e-6);
    assert!(summary.lead_max_frames.abs() < 1e-6);
    // A backwards clock and an unusable prediction are both counted, not
    // averaged away.
    let broken = [
        TimestampSample {
            callback_nanos: 100,
            playback_nanos: 100,
            frames_before: 0,
        },
        TimestampSample {
            callback_nanos: 50,
            playback_nanos: 40,
            frames_before: 10,
        },
    ];
    let summary = summarise_timestamps(&broken, 48_000);
    assert_eq!(summary.invalid, 2);
    assert_eq!(summary.callback_regressions, 1);
    assert_eq!(summary.playback_regressions, 1);
    assert_eq!(summary.implied_rate_hz, 0.0);
    assert_eq!(summarise_timestamps(&[], 48_000).observations, 0);
}

#[test]
fn an_underrun_is_counted_per_chunk_and_never_as_media() -> Result<(), transport::Error> {
    let (mut tx, mut rx, control) = transport::channel(512)?;
    tx.try_push(control.generation(), &[[1, -1]; 100])?;
    let stats = DeviceStats::default();
    let mut output = [0i16; 1024];
    fill(&mut rx, &mut output, &stats);
    assert_eq!(stats.output_frames.load(Ordering::Relaxed), 512);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 100);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 412);
    // 512 frames is two 256-frame chunks; both had to fill with silence.
    assert_eq!(stats.underrun_chunks.load(Ordering::Relaxed), 2);
    assert_eq!(stats.completion_silence_frames.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn unsupported_configuration_is_explicit() {
    assert!(validate_config(2, 48000, cpal::SampleFormat::F32, 48000).is_ok());
    assert!(validate_config(1, 48000, cpal::SampleFormat::F32, 48000).is_err());
    assert!(validate_config(2, 44100, cpal::SampleFormat::F32, 48000).is_err());
    assert!(validate_config(2, 48000, cpal::SampleFormat::I32, 48000).is_err());
    assert!(validate_config(2, 0, cpal::SampleFormat::I16, 0).is_err());
}

#[test]
fn finished_silence_is_not_missing_and_restart_clears_completion() -> Result<(), transport::Error> {
    let (mut tx, mut rx, mut control) = transport::channel(4)?;
    let generation = control.generation();
    tx.try_push(generation, &[[7, -7]])?;
    tx.finish(generation)?;
    let stats = DeviceStats::default();
    let mut output = [9i16; 6];
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [7, -7, 0, 0, 0, 0]);
    assert_eq!(stats.completed.load(Ordering::Relaxed), 1);
    assert_eq!(stats.completion_silence_frames.load(Ordering::Relaxed), 2);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 0);
    let new = control.invalidate()?;
    tx.try_push(new, &[[8, -8]])?;
    fill(&mut rx, &mut output, &stats);
    assert_eq!(output, [8, -8, 0, 0, 0, 0]);
    assert_eq!(stats.completed.load(Ordering::Relaxed), 0);
    assert_eq!(stats.missing_frames.load(Ordering::Relaxed), 2);
    Ok(())
}
