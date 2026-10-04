use super::*;
#[test]
fn published_manager_retains_bank_during_twenty_of_fortyfive_fade_ticks() {
    use lycoris_engine::world::audio::{AudioPublication, AudioRequestKind, AudioRequestRecord};
    let (sender, _source, link) = session_publication_channel(1);
    let publish = |tick, requests: Vec<AudioRequestKind>| {
        sender
            .publish(&AudioPublication {
                tick,
                generation: 1,
                sync: 1.0,
                requests: requests
                    .into_iter()
                    .enumerate()
                    .map(|(order, kind)| AudioRequestRecord {
                        tick,
                        generation: 1,
                        order,
                        kind,
                    })
                    .collect(),
                ..Default::default()
            })
            .unwrap()
    };
    publish(
        1,
        vec![
            AudioRequestKind::BgmSet {
                bank: 0,
                music: 23,
                volume: 100,
                field_08: 0,
                field_0c: 0,
                flags: 0,
            },
            AudioRequestKind::BgmPlay { bank: 0 },
        ],
    );
    publish(2, vec![AudioRequestKind::BgmStop { bank: 0, fade: 45 }]);
    for tick in 3..=22 {
        publish(tick, vec![]);
    }
    let held = link.published_bgm_state().unwrap().unwrap();
    assert_eq!((held.tick, held.bank, held.music), (22, 0, Some(23)));
    for _ in 0..60 {
        publish(22, vec![AudioRequestKind::BgmStop { bank: 0, fade: 0 }]);
    }
    assert_eq!(
        link.published_bgm_state().unwrap(),
        Some(held),
        "duplicates must not mutate or advance the manager"
    );
    publish(7, vec![]);
    assert_eq!(
        link.last_submitted_tick(),
        Some(22),
        "stale publication must not regress transition origin"
    );
    for tick in 23..=80 {
        publish(tick, vec![]);
    }
    assert_eq!(link.published_bgm_state().unwrap().unwrap().bank, -1);
}
#[test]
fn transition_uses_submitted_watermark_before_consumer_catches_up() {
    let (sender, mut source, link) = session_publication_channel(1);
    sender
        .publish(&EngineAudioPublication {
            tick: 800,
            generation: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(link.last_submitted_tick(), Some(800));
    let menu = sender.clone().with_tick_origin(801);
    menu.publish(&EngineAudioPublication {
        tick: 0,
        generation: 1,
        ..Default::default()
    })
    .unwrap();
    let resumed = sender.with_tick_origin(801);
    resumed
        .publish(&EngineAudioPublication {
            tick: 1,
            generation: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(link.last_submitted_tick(), Some(802));
    for expected in [800, 801, 802] {
        assert_eq!(source.next_tick().unwrap().tick, expected);
    }
    assert_eq!(link.stats().out_of_order, 0);
}
#[test]
fn retained_publication_origin_preserves_request_order_and_rejects_overflow() {
    use lycoris_engine::world::audio::{AudioPublication, AudioRequestKind, AudioRequestRecord};
    let p = AudioPublication {
        tick: 3,
        generation: 7,
        sync: 1.0,
        requests: vec![
            AudioRequestRecord {
                tick: 3,
                generation: 7,
                order: 2,
                kind: AudioRequestKind::BgmPause { bank: 1, fade: 60 },
            },
            AudioRequestRecord {
                tick: 3,
                generation: 7,
                order: 3,
                kind: AudioRequestKind::BgmPlay { bank: 1 },
            },
        ],
        ..Default::default()
    };
    let mapped = translate_publication(&p, 100).unwrap();
    assert_eq!(mapped.tick, 103);
    assert_eq!(mapped.generation, 7);
    assert_eq!(mapped.state, p.state);
    for (before, after) in p.requests.iter().zip(&mapped.requests) {
        assert_eq!(after.tick, 103);
        assert_eq!(after.kind, before.kind);
        assert_eq!(after.order, before.order);
    }
    assert!(translate_publication(&p, u64::MAX).is_err());
    assert_eq!(p.tick, 3);
}

#[test]
fn sound_delivery_translation_preserves_credit_pcm_and_logical_controller() -> io::Result<()> {
    let original = crate::bgm_output::tests::sound_batch(1, 1, 3, [17, -23], Some([29, -31]));
    let translated = translate_bgm_batch_for_delivery(&original, 100, 7)?;
    assert_eq!(translated.ee_tick, 103);
    assert_eq!(translated.sound_output.as_ref().unwrap().ee_tick, 103);
    assert_eq!(translated.sound_output.as_ref().unwrap().service_serial, 1);
    assert_eq!(translated.sound_output.as_ref().unwrap().iop_frame, 1);
    assert_eq!(
        translated.sound_output.as_ref().unwrap().sha256,
        original.sound_output.as_ref().unwrap().sha256
    );
    assert_eq!(translated.control, original.control);
    assert!(translate_bgm_batch_for_delivery(&original, u64::MAX, 7).is_err());
    assert_eq!(original.sound_output.as_ref().unwrap().ee_tick, 3);
    Ok(())
}
