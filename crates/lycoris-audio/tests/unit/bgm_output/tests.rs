use super::*;
use lycoris_engine::bgm_control::{BgmController, BgmOrigin, QualifiedBgmInit, StampedBgmEffect};
use lycoris_engine::bgm_source::{BgmBoundary, BgmBoundaryKind};
use lycoris_formats::sac::{pcm_window::OutputMarker, work};
use std::sync::Arc;

// These are transport fixtures. Retail source/table qualification and decoder
// PCM have separate source-owner tests; this adapter must never decode them.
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
        sha256: [0x51; 32],
        table_hashes: [[0x11; 32], [0x22; 32], [0x33; 32]],
        profile_hash: [0x44; 32],
        model_offset: 0x20,
        model_bytes: 0x10,
        first_frame: 0x40,
        frame_count: 1,
        final_sequence: 0,
        final_samples: 1024,
        loop_sequence: u16::MAX,
        loop_samples: 0,
        loop_cursor: None,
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
        sha256: work::pcm_hash(&pcm),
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
fn canonical_reconstruction_requires_credit_one_and_consumes_the_complete_prefix() -> io::Result<()>
{
    let first = batch(9, 1, 1, Vec::new());
    let second = batch(9, 2, 1, vec![span(9, 2, 1, 1, 800)]);
    let cut = BgmConsumerCut {
        ee_tick: 1,
        service_serial: 2,
        span_serial: 1,
    };
    let mut cold = NativeBgmConsumer::new(9, 48000)?;
    cold.begin_reconstruction(9, 1);
    let initial = cold.inspection();
    assert!(
        cold.apply(&second).is_err(),
        "credit 2 cannot stand for the missing credit 1"
    );
    assert_eq!(cold.inspection(), initial);
    assert!(cold.finish_reconstruction(9, cut).is_err());
    cold.apply(&first)?;
    cold.apply(&second)?;
    assert_eq!(cold.inspection().consumed_source_frames, 800);
    assert!(cold.inspection().pending.is_empty());
    cold.finish_reconstruction(9, cut)?;
    let mut reference = NativeBgmConsumer::new(1, 48000)?;
    for original in [&first, &second] {
        let mut original = original.clone();
        original.session_generation = 1;
        reference.apply(&original)?;
    }
    let mut discarded = [[0; 2]; 800];
    reference.read_into(1, &mut discarded);
    assert_eq!(cold.inspection().digest, reference.inspection().digest);
    let next = batch(9, 3, 2, vec![span(9, 3, 2, 2, 800)]);
    cold.apply(&next)?;
    let mut output = [[0; 2]; 800];
    assert_eq!(cold.read_into(2, &mut output), 800);
    assert_eq!(&output, &*next.output[0].pcm);
    Ok(())
}

#[test]
fn partial_span_checkpoint_shares_body_and_restores_exact_future_under_new_attachment()
-> io::Result<()> {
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
    restored.retag_attachment(4);
    let before = restored.inspection().digest;
    assert!(restored.apply(&first).is_err());
    assert_eq!(restored.inspection().digest, before);
    let mut actual = [[0; 2]; 887];
    restored.read_into(1, &mut actual);
    assert_eq!(actual, expected);
    assert_eq!(restored.inspection().digest, running.inspection().digest);
    Ok(())
}

#[test]
fn timeline_uses_committed_pcm_once_without_legacy_gain_admission_or_hold_ramp() -> io::Result<()> {
    let mut timeline = crate::timeline::AudioTimeline::try_new(48000, 60, 1, 800)
        .map_err(|error| io::Error::other(error.to_string()))?;
    timeline.arm_secondary_voice_lane();
    let banks = crate::bank::SeBankSet::new();
    let first = batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]);
    timeline.commit_bgm(&first, 1)?;
    let mut primary = [0i16; 1600];
    let mut secondary = primary;
    let report = timeline.render_tick_dual(&banks, &mut primary, Some(&mut secondary))?;
    let expected: Vec<i16> = first.output[0]
        .pcm
        .iter()
        .flat_map(|frame| frame.map(|sample| ((i32::from(sample) * 0x7ffe) >> 15) as i16))
        .collect();
    assert_eq!(primary.as_slice(), expected);
    assert_eq!(primary, secondary);
    assert_eq!(report.bgm_starved_frames, 0);
    assert!(
        timeline.bgm().is_none(),
        "native mode has no second legacy decoder"
    );
    // The real source has accepted this EE boundary even though an unrelated
    // SE/dialogue hold can leave the physical timeline at its prior EE tick.
    let held = batch(1, 2, 20, vec![span(1, 2, 20, 2, 800)]);
    timeline.commit_bgm(&held, 1)?;
    let before = timeline.clock();
    timeline.render_host_hold_dual(&banks, &mut primary, Some(&mut secondary))?;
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

// This is a transport fixture, not a retail source qualification witness.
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
        libsd_sha256: [0; 32],
        driver_sha256: [[0; 32]; 3],
        room_table_sha256: [0; 32],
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
        sha256: work::pcm_hash(&pcm),
        pcm,
        alternate_sha256: other.as_ref().map(|pcm| work::pcm_hash(pcm)),
        alternate_pcm: other,
        speech_pcm: None,
        sounding_se: 2,
        sounding_voice: 1,
        writes: Arc::from([]),
    });
    value
}

// The contract's rebind after a physical overrun: a newer epoch resumes at
// the producer's cut, the qualified sound lane stays enabled and continues
// from that credit, and the stalled epoch's PCM and gap are gone.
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
        consumer.read_sound(&mut primary, None, None)?,
        ([2, 1], 800)
    );
    assert!(primary.chunks_exact(2).all(|pair| pair == [41, -43]));
    Ok(())
}
