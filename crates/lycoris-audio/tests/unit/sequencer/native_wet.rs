use super::*;
use crate::bank::SeBank;

fn fixture() -> io::Result<(SeBankSet, PlaySe)> {
    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(
        0,
        "native wet fixture",
        crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]),
    )?);
    Ok((banks, crate::voice_schedule::voice_play_se(0)))
}

fn future(synth: &Synth) -> Vec<u32> {
    let mut words = Vec::new();
    synth.fold_future(&mut |word| words.push(word));
    words
}

#[test]
fn native_rpc_reverb_byte_initializes_locked_send_before_first_note() -> io::Result<()> {
    let (banks, request) = fixture()?;
    let mut synth = Synth::new();
    synth.set_qualified_reverb(true);
    let slot = synth.play_native_se(&banks, &request, 0xa0)?.unwrap();
    let record = synth.sequences[slot].as_ref().unwrap().tracks[0].record;
    assert_eq!(
        (
            synth.tracks[record].reverb_lock,
            synth.tracks[record].reverb_send
        ),
        (1, 32)
    );
    synth.controller(slot, 0, 0x5b, 0);
    assert_eq!(
        synth.tracks[record].reverb_send, 32,
        "locked bound send survives the authored default controller"
    );
    synth.begin_frame();
    let keys: Vec<_> = synth
        .frame(&banks)
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { key, .. } => Some(*key),
            _ => None,
        })
        .collect();
    assert_eq!(
        keys.len(),
        2,
        "partial send retains both native physical voices"
    );
    assert_eq!([keys[0].wet, keys[1].wet], [true, false]);
    assert!(synth.accuracy_gap().is_none());
    assert!(
        !synth
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code == "se.reverb.wet_not_synthesised")
    );
    Ok(())
}

#[test]
fn qualified_wet_capability_preserves_legacy_fault_and_other_accuracy_guards() -> io::Result<()> {
    let (banks, request) = fixture()?;
    let mut legacy = Synth::new();
    legacy.play_native_se(&banks, &request, 0xff)?;
    legacy.begin_frame();
    legacy.frame(&banks);
    assert_eq!(legacy.accuracy_gap().unwrap().0, "MA05");
    let before = future(&legacy);
    legacy.set_qualified_reverb(true);
    assert_ne!(future(&legacy), before);
    legacy.set_qualified_reverb(false);
    assert_eq!(future(&legacy), before);

    let mut qualified = Synth::new();
    qualified.set_qualified_reverb(true);
    let slot = qualified.play_native_se(&banks, &request, 0xff)?.unwrap();
    qualified.begin_frame();
    qualified.frame(&banks);
    assert!(qualified.accuracy_gap().is_none());
    qualified.controller(slot, 0, 0x0d, 1);
    assert!(qualified.accuracy_gap().is_none());
    let record = qualified.sequences[slot].as_ref().unwrap().tracks[0].record;
    assert_eq!(qualified.tracks[record].random_fine, 1);
    // Random-fine control is now implemented. Qualifying wet output still
    // must not admit an unrelated, undecoded sequence status.
    qualified.execute(
        &banks,
        slot,
        0,
        &Command {
            offset: 0,
            size: 3,
            status: 0xa0,
            delay: 0,
            kind: CommandKind::Aftertouch {
                data1: 60,
                data2: 1,
            },
        },
    );
    assert_eq!(qualified.accuracy_gap().unwrap().0, "MA06");
    Ok(())
}

#[test]
fn native_unlocked_send_can_be_replaced_and_dry_keys_retain_legacy_folding() -> io::Result<()> {
    let (banks, request) = fixture()?;
    let mut native = Synth::new();
    let slot = native.play_native_se(&banks, &request, 0x20)?.unwrap();
    let record = native.sequences[slot].as_ref().unwrap().tracks[0].record;
    assert_eq!(
        (
            native.tracks[record].reverb_lock,
            native.tracks[record].reverb_send
        ),
        (0, 0),
        "Csm TrackInit leaves both cold fields when argument7 bit7 is clear"
    );
    native.controller(slot, 0, 0x5b, 0);
    let mut legacy = Synth::new();
    legacy.play_se(&banks, &request)?;
    native.begin_frame();
    legacy.begin_frame();
    let native_keys: Vec<_> = native
        .frame(&banks)
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { key, .. } => Some(*key),
            _ => None,
        })
        .collect();
    let legacy_keys: Vec<_> = legacy
        .frame(&banks)
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { key, .. } => Some(*key),
            _ => None,
        })
        .collect();
    assert_eq!(native_keys, legacy_keys);
    assert_eq!(native_keys.len(), 1);
    assert!(!native_keys[0].wet);
    assert_eq!(future(&native), future(&legacy));
    Ok(())
}

#[test]
fn native_slot_stack_and_stop_do_not_fan_out_duplicate_keys_or_regate_class5() -> io::Result<()> {
    let (banks, mut request) = fixture()?;
    request.packed = 0x5000_1234;
    let mut synth = Synth::new();
    let first = synth.play_native_se(&banks, &request, 0)?.unwrap();
    let second = synth.play_native_se(&banks, &request, 0)?.unwrap();
    assert_eq!(
        synth.stack_se(true, 0),
        0,
        "legacy manager class5 exclusion is retained"
    );
    synth.stack_native_se(first, true, 0)?;
    assert!(synth.sequences[first].as_ref().unwrap().pushed);
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .current(),
        0x70,
        "RPC writes a trigger; it does not step the ramp"
    );
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .target(),
        0
    );
    synth.step_field_volume_ramp(first);
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .current(),
        0
    );
    assert!(!synth.sequences[second].as_ref().unwrap().pushed);
    assert_eq!(
        synth.sequences[second]
            .as_ref()
            .unwrap()
            .field_volume
            .current(),
        0x70
    );
    let before = future(&synth);
    synth.stack_native_se(first, true, 17)?;
    assert_eq!(
        future(&synth),
        before,
        "native latch refuses repeated stack"
    );
    synth.stack_native_se(first, false, 0)?;
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .current(),
        0
    );
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .target(),
        0x70
    );
    synth.step_field_volume_ramp(first);
    assert_eq!(
        synth.sequences[first]
            .as_ref()
            .unwrap()
            .field_volume
            .current(),
        0x70
    );
    synth.stop_native_se(second, 0)?;
    assert!(!synth.sequence_info(first).unwrap().stopping);
    assert!(synth.sequence_info(second).unwrap().stopping);
    assert!(synth.stack_native_se(SEQUENCE_SLOTS, false, 0).is_err());
    assert!(synth.stop_native_se(SEQUENCE_SLOTS, 0).is_err());
    Ok(())
}

#[test]
fn native_driver_retained_memory_includes_commands_events_and_owned_diagnostics() -> io::Result<()>
{
    let (banks, request) = fixture()?;
    let mut synth = Synth::new();
    let cold = synth.retained_bytes();
    synth.play_native_se(&banks, &request, 0xff)?;
    assert!(
        synth.retained_bytes() > cold,
        "admitted cursors and decoded commands own heap memory"
    );
    synth.begin_frame();
    synth.frame(&banks);
    let rendered = synth.retained_bytes();
    assert!(rendered > cold);
    assert!(!synth.diagnostics.is_empty());
    let diagnostic_capacity = synth.diagnostics[0].detail.capacity();
    synth.diagnostics[0].detail.reserve(2048);
    let growth = synth.diagnostics[0].detail.capacity() - diagnostic_capacity;
    assert_eq!(
        synth.retained_bytes() - rendered,
        growth,
        "diagnostic text is owned independently of its vector record"
    );
    Ok(())
}

#[test]
fn native_query_handle_remains_live_during_fade_until_the_frame_marks_bit31() -> io::Result<()> {
    let (banks, request) = fixture()?;
    let mut synth = Synth::new();
    let slot = synth.play_native_se(&banks, &request, 0)?.unwrap();
    synth.stop_native_se(slot, 3)?;
    assert!(synth.sequence_info(slot).unwrap().stopping);
    assert!(synth.native_handle_active(slot));
    for expected in [85, 43] {
        synth.begin_frame();
        synth.frame(&banks);
        assert_eq!(synth.sequence_info(slot).unwrap().volume, expected);
        assert!(synth.native_handle_active(slot));
    }
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.sequence_info(slot).unwrap().volume, 0);
    assert!(!synth.native_handle_active(slot));
    synth.begin_frame();
    synth.frame(&banks);
    assert!(synth.sequence_info(slot).is_none());
    assert!(!synth.native_handle_active(slot));
    let next = synth.play_native_se(&banks, &request, 0)?.unwrap();
    synth.stop_native_se(next, 0)?;
    assert!(
        !synth.native_handle_active(next),
        "zero-stop marks the handle before another frame"
    );
    assert!(!synth.native_handle_active(SEQUENCE_SLOTS));
    Ok(())
}

#[test]
fn native_spatial_batch_updates_future_send_without_rerouting_keyed_voices() -> io::Result<()> {
    use lycoris_engine::world::audio::SpatialVolume;

    let (banks, mut request) = fixture()?;
    let original = SpatialVolume {
        token: 7,
        left: 12_000,
        right: 6_000,
        reverb: 0xa0,
    };
    request.positional = true;
    request.spatial = Some(original);
    let mut synth = Synth::new();
    synth.set_qualified_reverb(true);
    let slot = synth
        .play_native_se(&banks, &request, original.reverb)?
        .unwrap();
    let record = synth.sequences[slot].as_ref().unwrap().tracks[0].record;
    let other_spatial = SpatialVolume {
        token: 8,
        reverb: 0,
        ..original
    };
    request.spatial = Some(other_spatial);
    let other_slot = synth.play_native_se(&banks, &request, 0)?.unwrap();
    let other_record = synth.sequences[other_slot].as_ref().unwrap().tracks[0].record;

    synth.begin_frame();
    let keyed: Vec<_> = synth
        .frame(&banks)
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn {
                sequence,
                voice,
                key,
                ..
            } if *sequence == slot => Some((*voice, *key)),
            _ => None,
        })
        .collect();
    assert_eq!(keyed.len(), 2);
    assert_eq!([keyed[0].1.wet, keyed[1].1.wet], [true, false]);
    let retained_routes: Vec<_> = keyed
        .iter()
        .map(|(voice, _)| {
            let value = synth.voices[*voice];
            (*voice, value.wet, value.level_factor)
        })
        .collect();

    synth.begin_frame();
    let updated = SpatialVolume {
        token: 7,
        left: 600,
        right: 300,
        reverb: 0xff,
    };
    synth.update_native_spatial(updated);
    assert_eq!(
        (
            synth.tracks[record].reverb_lock,
            synth.tracks[record].reverb_send
        ),
        (1, 127)
    );
    assert_eq!(synth.tracks[other_record].spatial, Some(other_spatial));
    assert_eq!(
        (
            synth.tracks[other_record].reverb_lock,
            synth.tracks[other_record].reverb_send
        ),
        (0, 0)
    );
    assert!(
        synth.events().is_empty(),
        "the batch does not emit an immediate hardware key event"
    );
    for &(voice, wet, factor) in &retained_routes {
        assert_eq!(
            (synth.voices[voice].wet, synth.voices[voice].level_factor),
            (wet, factor)
        );
    }
    let events = synth.frame(&banks);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, VoiceEvent::KeyOn { .. }))
    );
    for &(voice, before) in &keyed {
        let after = events
            .iter()
            .find_map(|event| match event {
                VoiceEvent::Relevel {
                    voice: updated_voice,
                    voll,
                    volr,
                } if *updated_voice == voice => Some((*voll, *volr)),
                _ => None,
            })
            .expect("the next hardware phase refreshes each matching keyed voice's stereo gain");
        assert!(after.0 < before.voll / 15 && after.1 < before.volr / 15);
    }

    synth.begin_frame();
    synth.note_on(&banks, slot, 0, 62, 127, false);
    let future_keys: Vec<_> = synth
        .events()
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { key, .. } => Some(*key),
            _ => None,
        })
        .collect();
    assert_eq!(future_keys.len(), 1);
    assert!(
        future_keys[0].wet,
        "the subsequent source note uses the new full-wet send"
    );
    for &(voice, wet, factor) in &retained_routes {
        assert_eq!(
            (synth.voices[voice].wet, synth.voices[voice].level_factor),
            (wet, factor)
        );
    }
    synth.update_native_spatial(SpatialVolume {
        reverb: 0x20,
        ..updated
    });
    assert_eq!(
        (
            synth.tracks[record].reverb_lock,
            synth.tracks[record].reverb_send
        ),
        (1, 127),
        "a bit7-clear byte is not a new controller5C write"
    );
    let mut replay = synth.clone();
    for reverb in [0x80, 0xa0] {
        let update = SpatialVolume { reverb, ..updated };
        synth.update_native_spatial(update);
        replay.update_native_spatial(update);
        synth.begin_frame();
        replay.begin_frame();
        assert_eq!(synth.frame(&banks), replay.frame(&banks));
        assert_eq!(future(&synth), future(&replay));
    }
    synth.stop_native_se(slot, 0)?;
    let before = future(&synth);
    synth.update_native_spatial(SpatialVolume {
        left: 42,
        reverb: 0x80,
        ..updated
    });
    assert_eq!(
        future(&synth),
        before,
        "marked handles cannot accept another spatial batch"
    );
    Ok(())
}
