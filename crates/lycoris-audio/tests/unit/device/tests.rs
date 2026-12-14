use super::*;
use crate::transport;

#[test]
fn callback_anchor_stays_at_the_first_frame_across_chunks_and_underruns()
-> Result<(), transport::Error> {
    let (mut tx, mut rx, mut control) = transport::channel(1024)?;
    let generation = control.generation();
    let stats = DeviceStats::default();
    tx.try_push(generation, &[[42, 42]; 700])?;
    fill(&mut rx, &mut [0i16; 960], &stats);
    let before = stats.generation_frames.load(Ordering::Acquire);
    fill(&mut rx, &mut [0i16; 960], &stats);
    stats.publish_callback(before, 12_000);
    assert_eq!(stats.generation_rendered(generation), 700);
    assert_eq!(stats.callback_anchor(generation), (480, 12_000));
    assert_eq!(stats.callback_anchor(control.invalidate()?), (0, 0));
    Ok(())
}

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

fn fill<T: DeviceSample>(consumer: &mut Consumer, output: &mut [T], stats: &DeviceStats) {
    fill_with_completion(consumer, output, 2, stats, |_, _| {});
}

#[test]
fn one_channel_takes_the_mean_and_extra_channels_stay_silent() -> Result<(), transport::Error> {
    let input = [[1200, -400], [i16::MAX, i16::MAX], [i16::MIN, i16::MIN]];
    let (mut tx, mut rx, control) = transport::channel(8)?;
    let stats = DeviceStats::default();
    tx.try_push(control.generation(), &input)?;
    let mut mono = [7i16; 4];
    fill_with_completion(&mut rx, &mut mono, 1, &stats, |_, _| {});
    assert_eq!(mono, [400, i16::MAX, i16::MIN, 0]);
    assert_eq!(stats.rendered_frames.load(Ordering::Relaxed), 3);
    assert_eq!(stats.output_frames.load(Ordering::Relaxed), 4);
    tx.try_push(control.generation(), &input[..2])?;
    let mut wide = [7u16; 8];
    fill_with_completion(&mut rx, &mut wide, 4, &stats, |_, _| {});
    assert_eq!(
        wide,
        [33968, 32368, 32768, 32768, 65535, 65535, 32768, 32768]
    );
    assert_eq!(stats.output_frames.load(Ordering::Relaxed), 6);
    // A buffer that is not whole frames is silenced and counted.
    let mut ragged = [7i16; 7];
    fill_with_completion(&mut rx, &mut ragged, 4, &stats, |_, _| {});
    assert_eq!(ragged, [0; 7]);
    assert_eq!(stats.errors.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn a_long_one_channel_buffer_reports_the_end_at_its_frame() -> Result<(), transport::Error> {
    let (mut tx, mut rx, control) = transport::channel(512)?;
    let generation = control.generation();
    tx.try_push(generation, &[[3, -3]; 300])?;
    tx.finish(generation)?;
    let stats = DeviceStats::default();
    let mut output = [7i16; 512];
    let mut end = None;
    fill_with_completion(&mut rx, &mut output, 1, &stats, |_, offset| {
        end = Some(offset);
    });
    assert_eq!(end, Some(300));
    assert_eq!(output, [0; 512]);
    assert_eq!(stats.output_frames.load(Ordering::Relaxed), 512);
    Ok(())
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
    fill_with_completion(&mut rx, &mut output, 2, &stats, |generation, offset| {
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
    fill_with_completion(&mut rx, &mut output, 2, &stats, |generation, offset| {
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
    fill_with_completion(&mut rx, &mut output, 2, &stats, |_, _| {
        panic!("new stream has no EOF")
    });
    assert_eq!(stats.completion_generation.load(Ordering::Acquire), 0);
    assert_eq!(stats.drain_fence.read(new.value()), None);
    tx.finish(new)?;
    fill_with_completion(&mut rx, &mut output, 2, &stats, |generation, offset| {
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
