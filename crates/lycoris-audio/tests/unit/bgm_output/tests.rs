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
fn combined_ready_and_reordered_span_capacity_detaches_without_applying_a_credit() -> io::Result<()>
{
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    consumer.apply(&batch(1, 1, 1, vec![span(1, 1, 1, 1, 1024)]))?;
    for serial in 3..=9 {
        consumer.apply(&batch(1, serial, 1, vec![span(1, serial, 1, serial, 1024)]))?;
    }
    let before = consumer.inspection();
    assert_eq!(
        before.pending.len() + before.staged.len(),
        MAX_BGM_DELIVERY_SPANS
    );
    let refused = consumer.apply(&batch(1, 10, 1, vec![span(1, 10, 1, 10, 1024)]))?;
    assert_eq!(refused.disposition, BgmDeliveryDisposition::DeliveryOverrun);
    let after = consumer.inspection();
    assert_eq!(after.cut, before.cut);
    assert_eq!(after.pending, before.pending);
    assert_eq!(after.staged, before.staged);
    assert_eq!(after.consumed_source_frames, 0);
    assert_eq!(
        after.overrun.unwrap().reason,
        BgmDeliveryOverrunReason::Capacity
    );
    let mut detached = [[7; 2]; 800];
    assert_eq!(consumer.read_into(1, &mut detached), 0);
    assert!(detached.iter().all(|frame| *frame == [0; 2]));
    Ok(())
}

#[test]
fn empty_reordered_batches_are_bounded_and_malformed_pcm_is_transactional() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    let mut bad = span(1, 1, 1, 1, 800);
    bad.sha256 = [0; 32];
    let initial = consumer.inspection();
    assert!(consumer.apply(&batch(1, 1, 1, vec![bad])).is_err());
    assert_eq!(consumer.inspection(), initial);
    for serial in 2..=9 {
        consumer.apply(&batch(1, serial, 1, Vec::new()))?;
    }
    assert_eq!(consumer.inspection().staged.len(), 8);
    assert_eq!(
        consumer.apply(&batch(1, 10, 1, Vec::new()))?.disposition,
        BgmDeliveryDisposition::DeliveryOverrun
    );
    assert_eq!(consumer.inspection().cut, BgmConsumerCut::default());
    Ok(())
}

#[test]
fn malformed_gap_effect_envelopes_are_refused_before_retention() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    consumer.apply(&batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]))?;
    let before = consumer.inspection();
    let gap = batch(1, 3, 1, Vec::new());
    let effect = gap.effects[0].clone();
    let stamped = |serial| {
        let mut stamped = effect.clone();
        stamped.effect_serial = serial;
        stamped
    };
    let malformed = vec![
        (1..=33).map(stamped).collect::<Vec<_>>(),
        vec![stamped(3), stamped(2)],
        vec![stamped(3), stamped(3)],
        vec![stamped(0)],
    ];
    for effects in malformed {
        let mut request = gap.clone();
        request.effects = effects.into();
        assert!(consumer.apply(&request).is_err());
        assert_eq!(
            consumer.inspection(),
            before,
            "a malformed gap cannot acquire a retained body or alter the future hash"
        );
    }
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

#[test]
fn active_pcm_readiness_preserves_partial_frames_and_accepts_actual_inactive_credits()
-> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    assert!(
        consumer.render_ready(800),
        "initial native silence is valid"
    );
    let first = batch(1, 1, 20, vec![span(1, 1, 20, 1, 400)]);
    consumer.apply(&first)?;
    assert!(!consumer.render_ready(800));
    let retained = consumer.clone();
    assert_eq!(consumer.inspection().pending[0].frame_offset, 0);
    let second = batch(1, 2, 20, vec![span(1, 2, 20, 2, 400)]);
    consumer.apply(&second)?;
    assert!(consumer.render_ready(800));
    let mut pcm = [[0i16; 2]; 800];
    assert_eq!(consumer.read_into(0, &mut pcm), 800);
    let expected: Vec<_> = first.output[0]
        .pcm
        .iter()
        .chain(second.output[0].pcm.iter())
        .copied()
        .collect();
    assert_eq!(pcm.as_slice(), expected);
    assert_eq!(consumer.consumed_source_frames(), 800);
    assert!(!consumer.render_ready(800));
    assert!(
        !retained.render_ready(800),
        "checkpoint retains partial admission"
    );
    assert_eq!(retained.consumed_source_frames(), 0);
    consumer.apply(&batch(1, 3, 20, Vec::new()))?;
    assert!(
        consumer.render_ready(800),
        "a source-owned stop/idle cut allows silence"
    );
    assert!(!consumer.inspection().output_active);
    assert_eq!(consumer.read_into(0, &mut pcm), 0);
    assert!(pcm.iter().all(|frame| *frame == [0; 2]));
    Ok(())
}

#[test]
fn ready_pcm_capacity_defers_a_delivery_until_render_without_changing_fifo_or_budget()
-> io::Result<()> {
    let first = batch(
        1,
        1,
        50,
        (1..=8).map(|serial| span(1, 1, 50, serial, 100)).collect(),
    );
    let next = batch(1, 2, 50, vec![span(1, 2, 50, 9, 800)]);
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    consumer.apply(&first)?;
    let before = consumer.inspection();
    assert!(consumer.admission_waits_for_render(&next, 800));
    assert_eq!(consumer.inspection(), before);
    let mut pcm = [[0i16; 2]; 800];
    assert_eq!(consumer.read_into(0, &mut pcm), 800);
    let expected: Vec<_> = first
        .output
        .iter()
        .flat_map(|span| span.pcm.iter().copied())
        .collect();
    assert_eq!(pcm.as_slice(), expected);
    assert!(!consumer.admission_waits_for_render(&next, 800));
    assert_eq!(
        consumer.apply(&next)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert_eq!(consumer.read_into(0, &mut pcm), 800);
    assert_eq!(pcm.as_slice(), next.output[0].pcm.as_ref());
    let final_state = consumer.inspection();
    assert_eq!(final_state.consumed_source_frames, 1600);
    assert!(final_state.pending.is_empty() && final_state.overrun.is_none());
    Ok(())
}

#[test]
fn qualified_zero_ring_pcm_is_ready_and_consumed_rather_than_treated_as_missing() -> io::Result<()>
{
    let mut zero = span(1, 1, 90, 1, 800);
    zero.pcm = Arc::from(vec![[0i16; 2]; 800]);
    zero.sha256 = work::pcm_hash(&zero.pcm);
    let mut consumer = NativeBgmConsumer::new(1, 48000)?;
    consumer.apply(&batch(1, 1, 90, vec![zero]))?;
    assert!(consumer.render_ready(800));
    let mut pcm = [[7i16; 2]; 800];
    assert_eq!(consumer.read_into(0, &mut pcm), 800);
    assert!(pcm.iter().all(|frame| *frame == [0; 2]));
    assert_eq!(consumer.consumed_source_frames(), 800);
    assert!(!consumer.render_ready(800));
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
        sounding_se: 2,
        sounding_voice: 1,
        writes: Arc::from([]),
    });
    value
}

#[test]
fn sound_reconstruction_discards_source_pcm_and_replay_consumes_no_second_prefix() -> io::Result<()>
{
    let original = sound_batch(1, 1, 1, [17, -23], Some([29, -31]));
    let mut consumer = NativeBgmConsumer::new(1, 48_000)?;
    consumer.begin_reconstruction(2, 1);
    let mut rebuilt = original.clone();
    rebuilt.session_generation = 2;
    assert_eq!(
        consumer.apply(&rebuilt)?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert!(consumer.has_native_sound());
    assert_eq!(consumer.sound.ready_frames(), 0);
    let before = consumer.inspection();
    let mut primary = vec![99; 1600];
    let mut alternate = primary.clone();
    assert_eq!(
        consumer.read_sound(&mut primary, Some(&mut alternate))?,
        ([0; 2], 800)
    );
    assert!(primary.iter().chain(&alternate).all(|sample| *sample == 0));
    assert_eq!(consumer.inspection(), before);
    consumer.finish_reconstruction(2, before.cut)?;
    consumer.apply(&sound_batch(2, 2, 2, [41, -43], Some([47, -53])))?;
    assert_eq!(
        consumer.read_sound(&mut primary, Some(&mut alternate))?,
        ([2, 1], 800)
    );
    assert!(primary.chunks_exact(2).all(|pair| pair == [41, -43]));
    assert!(alternate.chunks_exact(2).all(|pair| pair == [47, -53]));
    Ok(())
}

#[test]
fn sound_short_delivery_is_atomic_and_joint_capacity_includes_both_languages() -> io::Result<()> {
    let mut consumer = NativeBgmConsumer::new(1, 48_000)?;
    consumer.apply(&sound_batch(1, 1, 1, [17, -23], Some([29, -31])))?;
    let before = consumer.inspection();
    let mut out = vec![99; 1602];
    assert_eq!(
        consumer.read_sound(&mut out, None).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(consumer.inspection(), before);
    assert!(out.iter().all(|sample| *sample == 99));
    for serial in 2..=8 {
        consumer.apply(&sound_batch(1, serial, serial, [17, -23], Some([29, -31])))?;
    }
    assert_eq!(
        consumer
            .receipt(8, BgmDeliveryDisposition::Accepted)
            .retained_pcm_bytes,
        8 * 800 * 8
    );
    assert_eq!(
        consumer
            .apply(&sound_batch(1, 9, 9, [17, -23], Some([29, -31])))?
            .disposition,
        BgmDeliveryDisposition::DeliveryOverrun,
    );
    Ok(())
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
    assert_eq!(consumer.read_sound(&mut primary, None)?, ([2, 1], 800));
    assert!(primary.chunks_exact(2).all(|pair| pair == [41, -43]));
    Ok(())
}
