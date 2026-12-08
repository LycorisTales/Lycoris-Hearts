use super::*;
#[test]
fn repeated_and_stale_publications_do_not_move_the_submitted_watermark() {
    let (sender, _source, link) = session_publication_channel(1);
    let publish = |tick| {
        sender
            .publish(&EngineAudioPublication {
                tick,
                generation: 1,
                sync: 1.0,
                ..Default::default()
            })
            .unwrap()
    };
    for tick in 1..=22 {
        publish(tick);
    }
    assert_eq!(link.last_submitted_tick(), Some(22));
    for _ in 0..60 {
        publish(22);
    }
    publish(7);
    assert_eq!(
        link.last_submitted_tick(),
        Some(22),
        "stale publication must not regress transition origin"
    );
    publish(23);
    assert_eq!(link.last_submitted_tick(), Some(23));
    // No sound service has committed a music state on this lane.
    assert_eq!(link.published_bgm_state().unwrap(), None);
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
