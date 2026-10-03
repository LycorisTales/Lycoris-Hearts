use super::*;
use std::io;

#[test]
fn a_page_voice_resolves_to_its_kind_3_alias() -> io::Result<()> {
    // Event 500 script 13's base, and the 757/2 trace's.
    assert_eq!(voice_alias(10_101, 1), Some(10_101_001));
    assert_eq!(voice_alias(10_101, 10), Some(10_101_010));
    assert_eq!(voice_alias(340_201, 2), Some(340_201_002));
    assert_eq!(voice_alias(u32::MAX, 0), None);
    let request =
        VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    assert_eq!(request.alias, 340_201_001);
    Ok(())
}

#[test]
fn the_engine_fixes_a_voices_level_and_pan() -> io::Result<()> {
    let request = voice_play_se(VOICE_BANK_SLOT);
    assert_eq!(request.bank, -1);
    assert_eq!(request.id, 0);
    assert_eq!(request.params.p6, 0x70);
    assert_eq!(request.params.p7, 0x40);
    assert_eq!(request.params.p8, 0);
    assert_eq!(request.params.p5, 0);
    Ok(())
}

#[test]
fn voice_requests_come_due_in_order_and_lateness_is_reported() -> io::Result<()> {
    let mut schedule = VoiceSchedule::try_new(48_000, 60, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let make = |tick: u64, page: u32, order: usize| -> io::Result<ScheduledVoice> {
        Ok(ScheduledVoice {
            tick,
            order,
            request: VoiceRequest::new(340_201, page)
                .ok_or_else(|| io::Error::other("alias overflow"))?,
        })
    };
    assert!(schedule.submit(make(30, 2, 1)?).is_none());
    assert!(schedule.submit(make(12, 1, 0)?).is_none());
    assert!(schedule.due(11).is_empty());
    assert_eq!(schedule.due(12).len(), 1);
    assert!(schedule.due(20).is_empty());
    let late = schedule.submit(make(15, 3, 2)?);
    let late = late.ok_or_else(|| io::Error::other("late voice was not reported"))?;
    assert_eq!(late.behind, 5);
    assert_eq!(late.reached, 20);
    assert_eq!(schedule.late().len(), 1);
    // The late one plays at tick 20 and the on-time one still plays at 30.
    let due: Vec<u32> = schedule
        .due(20)
        .iter()
        .filter_map(|entry| match entry.operation {
            VoiceOperation::Play(request) => Some(request.page_voice),
            VoiceOperation::Stop { .. } => None,
        })
        .collect();
    assert_eq!(due, vec![3]);
    let due: Vec<u32> = schedule
        .due(30)
        .iter()
        .filter_map(|entry| match entry.operation {
            VoiceOperation::Play(request) => Some(request.page_voice),
            VoiceOperation::Stop { .. } => None,
        })
        .collect();
    assert_eq!(due, vec![2]);
    Ok(())
}

#[test]
fn an_unparseable_container_is_refused_not_panicked() -> io::Result<()> {
    let mut stream = VoiceStream::new(64);
    let request =
        VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("alias overflow"))?;
    assert!(!stream.start(request, vec![0u8; 8])?);
    assert_eq!(stream.refusals().len(), 1);
    assert!(stream.current().is_none());
    let mut block = vec![7i16; 128];
    let stats = stream.render(&mut block);
    assert_eq!(stats.peak, 0);
    assert!(block.iter().all(|sample| *sample == 0));
    Ok(())
}

/// A bounded, audible, genuinely looping SEQW sequence with native tempo75.
pub(crate) fn looping_container(wave: [u8; 3]) -> Vec<u8> {
    let mut bytes = vec![0u8; 0xb0];
    bytes[..4].copy_from_slice(b"SEQW");
    for (at, value) in [
        (0x04, 0x40u32),
        (0x14, 0x30),
        (0x20, u32::MAX),
        (0x24, 8),
        (0x28, 0x18),
        (0x34, 4),
        (0x44, 0x70),
        (0x48, 0x40),
        (0x4c, 0x20),
        (0x54, 0x30),
        (0x58, 0x0001_0001),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[0x30..0x34].copy_from_slice(&[64, 1, 75, 1]);
    bytes[0x38..0x3f].copy_from_slice(&[60, 127, 127, 0xb0, 0, 0x7f, 0]);
    bytes[0x40..0x44].copy_from_slice(b"WAV ");
    bytes[0x60..0x62].copy_from_slice(&0x20u16.to_le_bytes());
    bytes[0x64..0x66].copy_from_slice(&(-1i16).to_le_bytes());
    bytes[0x6c..0x72].copy_from_slice(&[0, 127, 0, 127, 64, 64]);
    for (index, block) in bytes[0x80..].as_chunks_mut::<16>().0.iter_mut().enumerate() {
        block.fill(wave[index]);
        block[0] = 0;
        block[1] = if index == 0 {
            4
        } else if index == 2 {
            3
        } else {
            0
        };
    }
    bytes
}

#[test]
fn displaced_effective_ticks_keep_the_original_play_stop_order_and_stamps() -> io::Result<()> {
    let mut schedule = VoiceSchedule::try_new(48_000, 60, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let play = VoiceRequest::new(1, 1).unwrap();
    // Submit in reverse arrival order; both requests were displaced to102.
    let stop = ScheduledVoiceOperation {
        tick: 102,
        producer: VoiceProducerStamp {
            tick: 101,
            order: 0,
            generation: 7,
            serial: 11,
        },
        operation: VoiceOperation::Stop {
            key: 0x2000_0000,
            mask: 0x7000_0000,
            fade: 6,
        },
    };
    let start = ScheduledVoiceOperation {
        tick: 102,
        producer: VoiceProducerStamp {
            tick: 100,
            order: 5,
            generation: 7,
            serial: 10,
        },
        operation: VoiceOperation::Play(play),
    };
    schedule.submit_operation(stop);
    schedule.submit_operation(start);
    assert_eq!(schedule.pending(), &[start, stop]);
    assert_eq!(schedule.clone().due(102), &[start, stop]);
    let mut snapshot = schedule.clone();
    schedule.discard_from(102);
    assert_eq!(schedule.pending(), &[start, stop]);
    schedule.discard_from(101);
    assert_eq!(schedule.pending(), &[start]);
    assert_eq!(snapshot.due(102), &[start, stop]);
    Ok(())
}

#[test]
fn voice_queue_bound_refuses_without_reordering_pending_operations() -> io::Result<()> {
    let mut schedule = VoiceSchedule::try_new(48_000, 60, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    for order in 0..VOICE_OPERATION_LIMIT {
        schedule.submit(ScheduledVoice {
            tick: 1,
            order,
            request: VoiceRequest::new(1, 1).unwrap(),
        });
    }
    let before = schedule.pending().to_vec();
    schedule.submit_operation(ScheduledVoiceOperation {
        tick: 1,
        producer: VoiceProducerStamp {
            tick: 1,
            order: VOICE_OPERATION_LIMIT,
            generation: 3,
            serial: 99999,
        },
        operation: VoiceOperation::Stop {
            key: 0x2000_0000,
            mask: 0x7000_0000,
            fade: 6,
        },
    });
    assert_eq!(schedule.refused(), 1);
    assert_eq!(schedule.pending(), before);
    Ok(())
}

#[test]
fn an_explicit_stop_retains_audible_sources_through_native_zero_landing() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let mut first = VoiceRequest::new(1, 1).unwrap();
    first.key |= 1;
    let mut second = VoiceRequest::new(1, 2).unwrap();
    second.key |= 2;
    let mut pcm = vec![0; 1600];
    stream.begin_frame();
    assert!(stream.start(first, looping_container([0x77, 0x25, 0xb3]))?);
    let first_admission = stream.current().unwrap();
    assert!(stream.render(&mut pcm).peak > 0);
    stream.begin_frame();
    assert_eq!(stream.stop(0x2000_0001, 0x7fff_ffff, 6), 1);
    assert!(stream.start(second, looping_container([0x31, 0x43, 0x65]))?);
    let second_admission = stream.current().unwrap();
    assert_ne!(first_admission.bank, second_admission.bank);
    assert_eq!(stream.sources().len(), 2);
    for expected in [106, 85, 64, 43, 22, 0] {
        assert!(
            stream.render(&mut pcm).peak > 0,
            "the successor remains audible"
        );
        let info = stream.sequence_info(first_admission.slot).unwrap();
        assert_eq!(info.volume, expected);
        assert!(info.stopping);
        assert_eq!(
            stream.sources().len(),
            2,
            "zero landing retains the old source"
        );
        stream.begin_frame();
    }
    stream.render(&mut pcm);
    assert!(stream.sequence_info(first_admission.slot).is_none());
    assert_eq!(stream.sources().len(), 1);
    assert_eq!(stream.sources()[0].bank, second_admission.bank);
    assert_eq!(stream.cut(), 1, "only the explicit stop contributes");
    Ok(())
}

#[test]
fn source_identity_changes_retain_old_bytes_and_checkpoint_pcm() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let request = VoiceRequest::new(1, 1).unwrap();
    let mut pcm = vec![0; 1600];
    stream.begin_frame();
    stream.start(request, looping_container([0x77, 0x25, 0xb3]))?;
    stream.render(&mut pcm);
    let old = stream.current().unwrap();
    stream.begin_frame();
    stream.stop(0x2000_0000, 0x7000_0000, 6);
    stream.start(request, looping_container([0x31, 0x43, 0x65]))?;
    let new = stream.current().unwrap();
    assert_ne!(old.bank, new.bank);
    assert_ne!(stream.sources()[0].identity, stream.sources()[1].identity);
    let snapshot = stream.snapshot();
    let digest = stream.future_digest();
    let mut expected = Vec::new();
    for _ in 0..9 {
        stream.begin_frame();
        stream.render(&mut pcm);
        expected.push((pcm.clone(), stream.future_digest()));
    }
    stream.restore(&snapshot);
    assert_eq!(stream.future_digest(), digest);
    for (expected_pcm, expected_digest) in expected {
        stream.begin_frame();
        stream.render(&mut pcm);
        assert_eq!(pcm, expected_pcm);
        assert_eq!(stream.future_digest(), expected_digest);
    }
    Ok(())
}

#[test]
fn missing_or_bad_successor_does_not_cancel_a_pending_fade() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let request = VoiceRequest::new(1, 1).unwrap();
    let mut pcm = vec![0; 1600];
    stream.start(request, looping_container([0x77, 0x25, 0xb3]))?;
    stream.render(&mut pcm);
    let old = stream.current().unwrap();
    stream.begin_frame();
    stream.stop(0x2000_0000, 0x7000_0000, 6);
    assert!(!stream.start(VoiceRequest::new(1, 2).unwrap(), vec![0; 8])?);
    for expected in [106, 85, 64, 43, 22, 0] {
        stream.render(&mut pcm);
        assert_eq!(stream.sequence_info(old.slot).unwrap().volume, expected);
        stream.begin_frame();
    }
    stream.render(&mut pcm);
    assert!(stream.sources().is_empty());
    assert_eq!(stream.playing(), 0);
    Ok(())
}

#[test]
fn repeated_identical_admission_has_one_live_record_per_reused_slot() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let request = VoiceRequest::new(1, 1).unwrap();
    for _ in 0..SEQUENCE_SLOTS {
        assert!(stream.start(request, looping_container([0x77, 0x25, 0xb3]))?);
    }
    let full = stream.future_digest();
    for _ in 0..3 {
        assert!(!stream.start(request, looping_container([0x77, 0x25, 0xb3]))?);
        assert_eq!(
            stream.future_digest(),
            full,
            "native full-slot refusal preserves live state"
        );
    }
    assert_eq!(stream.live().len(), SEQUENCE_SLOTS);
    let slots = stream
        .live()
        .iter()
        .map(|voice| voice.slot)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(slots.len(), SEQUENCE_SLOTS);
    assert_eq!(stream.sources().len(), 1);
    Ok(())
}

#[test]
fn same_kind_priority_replacement_reuses_slots_without_duplicate_admissions() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let request = VoiceRequest::new(1, 1).unwrap();
    let mut bytes = looping_container([0x77, 0x25, 0xb3]);
    bytes[0x2e..0x30].copy_from_slice(&16u16.to_le_bytes());
    let mut pcm = vec![0; 1600];
    for _ in 0..20 {
        stream.begin_frame();
        assert!(stream.start(request, bytes.clone())?);
        stream.render(&mut pcm);
        assert_eq!(stream.live().len(), 1);
        assert_eq!(stream.sources().len(), 1);
        assert_eq!(stream.playing(), 1);
    }
    Ok(())
}

#[test]
fn completed_sources_reuse_vacant_indexes_without_unbounded_alias_retention() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let mut pcm = vec![0; 1600];
    for page in 1..250 {
        stream.begin_frame();
        stream.start(
            VoiceRequest::new(1, page).unwrap(),
            looping_container([0x77, 0x25, 0xb3]),
        )?;
        stream.render(&mut pcm);
        stream.begin_frame();
        stream.stop(0x2000_0000, 0x7000_0000, 0);
        stream.render(&mut pcm);
        assert!(stream.sources().is_empty());
    }
    assert_eq!(stream.source_index_capacity(), 1);
    Ok(())
}

#[test]
fn a_retained_tail_is_not_a_program_provider_for_the_successor() -> io::Result<()> {
    let mut stream = VoiceStream::new(800);
    let first = VoiceRequest::new(1, 1).unwrap();
    let second = VoiceRequest::new(1, 2).unwrap();
    let mut pcm = vec![0; 1600];
    stream.start(first, looping_container([0x77, 0x25, 0xb3]))?;
    stream.render(&mut pcm);
    stream.begin_frame();
    stream.stop(0x2000_0000, 0x7000_0000, 6);
    let mut incomplete = looping_container([0x31, 0x43, 0x65]);
    // Instrument1 exists, while the track asks for program0.
    incomplete[0x62..0x64].copy_from_slice(&1u16.to_le_bytes());
    stream.start(second, incomplete)?;
    stream.render(&mut pcm);
    assert!(
        !stream
            .events()
            .iter()
            .any(|event| matches!(event, crate::sequencer::VoiceEvent::KeyOn { .. }))
    );
    assert_eq!(stream.sounding(), 1, "only the outgoing fade sounds");
    Ok(())
}
