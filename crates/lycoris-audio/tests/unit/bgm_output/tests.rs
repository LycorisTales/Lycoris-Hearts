use super::*;
use lycoris_engine::bgm_control::{BgmController, BgmOrigin, QualifiedBgmInit, StampedBgmEffect};
use lycoris_engine::bgm_source::{BgmBoundary, BgmBoundaryKind};
use lycoris_formats::sac::{pcm_window::OutputMarker, work};
use std::sync::Arc;

// These are transport fixtures. Disc data, tables and decoder PCM have
// separate sound service tests; this adapter must never decode them.
pub(crate) fn span(
    _attachment: u64,
    service_serial: u64,
    tick: u64,
    span_serial: u64,
    frames: usize,
) -> BgmOutputSpan {
    let identity = work::SourceIdentity {
        version: work::VERSION,
        bytes: 1024,
        model_offset: 0x20,
        model_bytes: 0x10,
        first_frame: 0x40,
        final_sequence: 0,
        final_samples: 1024,
        loop_sequence: u16::MAX,
        loop_samples: 0,
        joint_stereo: false,
    };
    let pcm: Arc<[[i16; 2]]> = (0..frames)
        .map(|index| {
            let seed = index as i32 + span_serial as i32 * 97;
            [
                ((seed * 13) % 10000 - 5000) as i16,
                ((seed * 23) % 14000 - 7000) as i16,
            ]
        })
        .collect::<Vec<_>>()
        .into();
    let source_frame_start = (span_serial - 1) * 1024;
    let ring_before = (source_frame_start * 4 % work::RING_BYTES as u64) as u32;
    BgmOutputSpan {
        token: BgmToken {
            reset_id: 1,
            source_incarnation: 1,
            slot_incarnation: 1,
            request_serial: 1,
        },
        source_identity: identity.clone(),
        ee_tick: tick,
        iop_frame: service_serial,
        service_serial,
        span_serial,
        source_rate: 48000,
        ring_before,
        ring_after: ((ring_before as usize + frames * 4) % work::RING_BYTES) as u32,
        source_frame_start,
        pcm,
        provenance: vec![work::PcmOrigin {
            origin: Some(work::FrameOrigin {
                identity,
                serial: span_serial,
                sequence: 0,
                loop_cycle: 0,
                marker: OutputMarker::Ordinary,
            }),
            start: 0,
            frames: frames as u16,
        }],
    }
}

pub(crate) fn batch(
    attachment: u64,
    serial: u64,
    tick: u64,
    output: Vec<BgmOutputSpan>,
) -> BgmCommittedBatch {
    let mut control = BgmController::new(QualifiedBgmInit::usa_small_ring(false))
        .unwrap()
        .snapshot();
    control.register = 14_000;
    control.next_serial = serial + 1;
    control.last_boundary = BgmBoundary {
        ee_tick: tick,
        iop_frame: serial,
        service_serial: serial,
        kind: BgmBoundaryKind::Service,
    };
    BgmCommittedBatch {
        session_generation: attachment,
        ee_tick: tick,
        service_serial: serial,
        effects: Arc::from([StampedBgmEffect {
            effect_serial: serial,
            origin: BgmOrigin {
                tick,
                ..Default::default()
            },
            boundary: control.last_boundary,
            token: None,
            effect: BgmEffect::Register { register: 0 },
        }]),
        control,
        output: output.into(),
        sound_output: None,
    }
}

#[test]
fn interleaved_normal_and_held_batches_retain_then_apply_in_credit_order_once() -> io::Result<()> {
    let first = batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]);
    let held = batch(1, 2, 1, vec![span(1, 2, 1, 2, 800)]);
    let mut reference = NativeBgmConsumer::new(1, 48000)?;
    reference.apply(&first)?;
    reference.apply(&held)?;
    let mut interleaved = NativeBgmConsumer::new(1, 48000)?;
    assert_eq!(
        interleaved.apply(&held)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    let pending = interleaved.inspection();
    assert_eq!(pending.cut, BgmConsumerCut::default());
    assert_eq!(pending.consumed_source_frames, 0);
    assert_eq!(pending.staged.len(), 1);
    assert_eq!(
        interleaved.apply(&held)?.disposition,
        BgmDeliveryDisposition::Duplicate
    );
    assert_eq!(interleaved.inspection(), pending);
    interleaved.apply(&first)?;
    assert_eq!(interleaved.inspection(), reference.inspection());
    let mut actual = vec![[0; 2]; 1600];
    let mut expected = actual.clone();
    assert_eq!(interleaved.read_into(1, &mut actual), 1600);
    assert_eq!(reference.read_into(1, &mut expected), 1600);
    assert_eq!(actual, expected);
    assert_eq!(&actual[..800], &*first.output[0].pcm);
    assert_eq!(&actual[800..], &*held.output[0].pcm);
    let future = interleaved.inspection();
    for retry in [&first, &held] {
        assert_eq!(
            interleaved.apply(retry)?.disposition,
            BgmDeliveryDisposition::Duplicate
        );
        assert_eq!(interleaved.inspection(), future);
    }
    Ok(())
}

#[test]
fn partial_span_checkpoint_shares_body_and_restores_exact_future() -> io::Result<()> {
    let first = batch(1, 1, 1, vec![span(1, 1, 1, 1, 1024)]);
    let mut running = NativeBgmConsumer::new(1, 48000)?;
    running.apply(&first)?;
    let mut prefix = [[0; 2]; 137];
    running.read_into(1, &mut prefix);
    let saved = running.clone();
    assert!(Arc::ptr_eq(
        &saved.queue[0].span.pcm,
        &running.queue[0].span.pcm
    ));
    assert_eq!(saved.inspection().pending[0].frame_offset, 137);
    let mut expected = [[0; 2]; 887];
    running.read_into(1, &mut expected);
    let mut restored = saved;
    let mut actual = [[0; 2]; 887];
    restored.read_into(1, &mut actual);
    assert_eq!(actual, expected);
    assert_eq!(restored.inspection().digest, running.inspection().digest);
    Ok(())
}

#[test]
fn timeline_uses_committed_pcm_once_without_gain_admission_or_hold_ramp() -> io::Result<()> {
    let mut timeline = crate::timeline::AudioTimeline::try_new(48000, 60, 1, 800)
        .map_err(|error| io::Error::other(error.to_string()))?;
    timeline.arm_secondary_voice_lane(0);
    let first = batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]);
    timeline.commit_bgm(&first, 1)?;
    let mut primary = [0i16; 1600];
    let mut secondary = primary;
    timeline.render_tick_dual(&mut primary, [Some(&mut secondary), None, None])?;
    let expected: Vec<i16> = first.output[0]
        .pcm
        .iter()
        .flat_map(|frame| frame.map(|sample| ((i32::from(sample) * 0x7ffe) >> 15) as i16))
        .collect();
    assert_eq!(primary.as_slice(), expected);
    assert_eq!(primary, secondary);
    // The real source has accepted this EE boundary even though the physical
    // timeline can still stand at its prior EE tick.
    let held = batch(1, 2, 20, vec![span(1, 2, 20, 2, 800)]);
    timeline.commit_bgm(&held, 1)?;
    let before = timeline.clock();
    timeline.render_host_hold_dual(&mut primary, [Some(&mut secondary), None, None])?;
    assert_eq!(timeline.clock(), before);
    let expected: Vec<i16> = held.output[0]
        .pcm
        .iter()
        .flat_map(|frame| frame.map(|sample| ((i32::from(sample) * 0x7ffe) >> 15) as i16))
        .collect();
    assert_eq!(primary.as_slice(), expected);
    assert_eq!(primary, secondary);
    let future = timeline.bgm_consumer_inspection().unwrap();
    assert_eq!(future.cut.ee_tick, 20);
    assert_eq!(future.consumed_source_frames, 1600);
    assert!(!timeline.native_bgm_ready_for_render());
    assert!(future.pending.is_empty());
    Ok(())
}

#[test]
fn mono_speaker_mode_folds_the_music_block_to_its_mean() -> io::Result<()> {
    let first = batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]);
    let mut blocks = Vec::new();
    for mode in [0, 1] {
        let mut timeline = crate::timeline::AudioTimeline::try_new(48000, 60, 1, 800)
            .map_err(|error| io::Error::other(error.to_string()))?;
        timeline.set_speaker_mode(mode);
        timeline.commit_bgm(&first, 1)?;
        let mut block = [0i16; 1600];
        timeline.render_tick(&mut block)?;
        blocks.push(block);
    }
    let master = |sample: i32| ((sample * 0x7ffe) >> 15) as i16;
    for (frame, (stereo, mono)) in first.output[0].pcm.iter().zip(
        blocks[0]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(blocks[1].as_chunks::<2>().0),
    ) {
        let [left, right] = frame.map(i32::from);
        assert_eq!(*stereo, [master(left), master(right)]);
        assert_eq!(*mono, [master((left + right) / 2); 2]);
    }
    Ok(())
}

// This is a transport fixture, not real disc data.
pub(crate) fn sound_batch(
    attachment: u64,
    serial: u64,
    tick: u64,
    primary: [i16; 2],
    alternate: Option<[i16; 2]>,
) -> BgmCommittedBatch {
    use lycoris_engine::native_sound::{
        NativeSoundControl, NativeSoundPcm, NativeSoundProfile, RoomParameters,
    };
    let mut value = batch(attachment, serial, tick, Vec::new());
    value.control.sound = Some(NativeSoundControl::new(NativeSoundProfile {
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    }));
    let pcm: Arc<[[i16; 2]]> = vec![primary; 800].into();
    let other: Option<Arc<[[i16; 2]]>> = alternate.map(|pair| vec![pair; 800].into());
    value.sound_output = Some(NativeSoundPcm {
        ee_tick: tick,
        iop_frame: serial,
        service_serial: serial,
        pcm,
        alternate_pcm: [other, None, None],
        speech_pcm: None,
        felt_pcm: None,
        sounding_se: 2,
        sounding_voice: 1,
        writes: Arc::from([]),
    });
    value
}

#[test]
fn eight_music_spans_plus_sound_cannot_fit_even_after_rendering() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48_000)?;
    consumer.apply(&sound_batch(1, 1, 1, [1, -1], None))?;
    let mut incoming = sound_batch(1, 2, 2, [2, -2], None);
    incoming.output = (1..=8).map(|n| span(1, 2, 2, n, 100)).collect();
    assert!(consumer.render_ready(800));
    assert!(!consumer.admission_waits_for_render(&incoming, 800));
    assert_eq!(
        consumer.apply(&incoming)?.disposition,
        BgmDeliveryDisposition::DeliveryOverrun
    );
    Ok(())
}

#[test]
fn music_preserves_empty_credits_across_lookahead_and_partial_reads() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48_000)?;
    let mut expected = Vec::new();
    let mut serial = 0;
    for credit in 1..=4 {
        // Credits two and three share a held picture.
        let tick = [1, 2, 2, 3][credit as usize - 1];
        let mut batch = sound_batch(1, credit, tick, [credit as i16, 0], None);
        if credit % 2 == 0 {
            let mut pieces = Vec::new();
            for frames in [300, 500] {
                serial += 1;
                let part = span(1, credit, tick, serial, frames);
                expected.extend_from_slice(&part.pcm);
                pieces.push(part);
            }
            batch.output = pieces.into();
        } else {
            expected.extend([[0, 0]; 800]);
        }
        assert_eq!(
            consumer.apply(&batch)?.disposition,
            BgmDeliveryDisposition::Accepted
        );
    }
    let mut actual = Vec::new();
    for frames in [799, 201, 800, 800, 600] {
        assert!(consumer.render_ready(frames));
        let mut primary = vec![0; frames * 2];
        consumer.read_sound(&mut primary, Default::default(), None, None)?;
        let mut music = vec![[99, 99]; frames];
        consumer.read_into(0, &mut music);
        actual.extend(music);
    }
    assert_eq!(actual, expected);
    assert_eq!(consumer.consumed_source_frames(), 1600);
    assert!(!consumer.render_ready(1));
    Ok(())
}

// Rebind after an overrun: a newer connection resumes at the producer's cut,
// the sound lane stays enabled and continues from that credit, and the
// stalled connection's PCM and gap are gone.
#[test]
fn rebind_after_an_overrun_resumes_sound_at_the_producer_cut() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48_000)?;
    for serial in 1..=8 {
        consumer.apply(&sound_batch(1, serial, serial, [17, -23], None))?;
    }
    assert_eq!(
        consumer
            .apply(&sound_batch(1, 9, 9, [17, -23], None))?
            .disposition,
        BgmDeliveryDisposition::DeliveryOverrun,
    );
    assert!(
        !consumer.render_ready(800),
        "a sound owner waits for rebind"
    );
    // The producer went on to service 12 while the old epoch was detached.
    let cut = BgmConsumerCut {
        ee_tick: 12,
        service_serial: 12,
        span_serial: 0,
    };
    assert!(consumer.rebind(1, cut, 12).is_err(), "stale attachment");
    consumer.rebind(2, cut, 12)?;
    let rebound = consumer.inspection();
    assert_eq!(rebound.overrun, None);
    assert_eq!(rebound.cut, cut);
    assert!(rebound.pending.is_empty() && rebound.staged.is_empty());
    assert!(consumer.has_native_sound());
    assert_eq!(consumer.sound.ready_frames(), 0);
    assert_eq!(
        consumer
            .apply(&sound_batch(2, 13, 13, [41, -43], None))?
            .disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert!(consumer.render_ready(800));
    let mut primary = vec![99; 1600];
    assert_eq!(
        consumer.read_sound(&mut primary, Default::default(), None, None)?,
        ([2, 1], 800)
    );
    assert!(primary.chunks_exact(2).all(|pair| pair == [41, -43]));
    Ok(())
}

// A snapshot load restores the source owner at its saved cut under a new
// attachment, with nothing held: the consumer starts there, not at credit 1.
#[test]
fn a_restored_consumer_continues_after_its_cut_with_no_history() -> io::Result<()> {
    let cut = BgmConsumerCut {
        ee_tick: 300,
        service_serial: 40,
        span_serial: 76,
    };
    let next = batch(5, 41, 301, vec![span(5, 41, 301, 77, 800)]);
    let mut fresh = NativeBgmConsumer::new(5, 48_000)?;
    fresh.apply(&next)?;
    assert_eq!(
        fresh.inspection().staged.len(),
        1,
        "a cold consumer waits for credit 1"
    );

    let mut restored = NativeBgmConsumer::restored(5, 48_000, cut)?;
    assert_eq!(restored.inspection().cut, cut);
    assert!(restored.render_ready(800), "nothing is owed before a batch");
    assert_eq!(
        restored.apply(&next)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    let future = restored.inspection();
    assert!(future.staged.is_empty() && future.overrun.is_none());
    assert_eq!(
        (future.cut.service_serial, future.cut.span_serial),
        (41, 77)
    );
    let mut output = [[0; 2]; 800];
    assert_eq!(restored.read_into(301, &mut output), 800);
    assert_eq!(&output, &*next.output[0].pcm);
    let before = restored.inspection();
    let reused_span = batch(5, 42, 302, vec![span(5, 42, 302, 77, 800)]);
    assert!(
        restored.apply(&reused_span).is_err(),
        "spans continue after the cut"
    );
    assert_eq!(restored.inspection(), before);

    // The source sound lane knows the restored service credit, not its IOP
    // ordinal: the first body supplies it, and the chain is strict after.
    let mut sounding = NativeBgmConsumer::restored(5, 48_000, cut)?;
    assert!(!sounding.has_native_sound());
    let mut first = sound_batch(5, 41, 301, [17, -23], None);
    let mut second = sound_batch(5, 42, 302, [17, -23], None);
    let mut skipped = sound_batch(5, 42, 302, [17, -23], None);
    for (value, iop) in [
        (&mut first, 9_041),
        (&mut second, 9_042),
        (&mut skipped, 9_043),
    ] {
        if let Some(body) = value.sound_output.as_mut() {
            body.iop_frame = iop;
        }
    }
    sounding.apply(&first)?;
    assert!(sounding.has_native_sound());
    assert!(sounding.apply(&skipped).is_err(), "IOP gap after anchoring");
    assert_eq!(
        sounding.apply(&second)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert_eq!(sounding.sound.ready_frames(), 1600);
    Ok(())
}

// A held credit of the restored owner can reach the cold service before the
// restore: it is staged (and acknowledged) waiting for credit 1. The restore
// carries it over as the continuation of its cut instead of losing it.
#[test]
fn credits_staged_before_a_restore_continue_the_restored_cut() -> io::Result<()> {
    let mut timeline = crate::timeline::AudioTimeline::try_new(48000, 60, 1, 800)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let pristine = timeline.checkpoint();
    let early = batch(5, 41, 301, vec![span(5, 41, 301, 77, 800)]);
    assert_eq!(
        timeline.commit_bgm(&early, 5)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert_eq!(timeline.bgm_consumer_inspection().unwrap().staged.len(), 1);
    let cut = BgmConsumerCut {
        ee_tick: 300,
        service_serial: 40,
        span_serial: 76,
    };
    timeline.restart_from_snapshot(&pristine, 300, Some((5, cut)))?;
    assert_eq!(timeline.clock().tick(), 300);
    let future = timeline.bgm_consumer_inspection().unwrap();
    assert!(future.staged.is_empty());
    assert_eq!(future.cut.service_serial, 41);
    let mut output = [0i16; 1600];
    let report = timeline.render_tick(&mut output)?;
    assert_eq!((report.tick, report.start_sample), (300, 240_000));
    let expected: Vec<i16> = early.output[0]
        .pcm
        .iter()
        .flat_map(|frame| frame.map(|sample| ((i32::from(sample) * 0x7ffe) >> 15) as i16))
        .collect();
    assert_eq!(output.as_slice(), expected);
    Ok(())
}

#[test]
fn the_second_lane_is_silent_when_source_sound_has_no_second_language_bus() -> io::Result<()> {
    for (alternate, silent) in [(None, true), (Some([300, -200]), false)] {
        let mut timeline = crate::timeline::AudioTimeline::try_new(48000, 60, 1, 800)
            .map_err(|error| io::Error::other(error.to_string()))?;
        timeline.arm_secondary_voice_lane(0);
        let mut value = sound_batch(1, 1, 1, [100, -100], alternate);
        value.output = vec![span(1, 1, 1, 1, 800)].into();
        timeline.commit_bgm(&value, 1)?;
        let mut primary = [0i16; 1600];
        let mut secondary = [0i16; 1600];
        timeline.render_tick_dual(&mut primary, [Some(&mut secondary), None, None])?;
        assert!(primary.iter().any(|sample| *sample != 0));
        assert_eq!(
            secondary.iter().all(|sample| *sample == 0),
            silent,
            "alternate bus {alternate:?}"
        );
    }
    Ok(())
}
