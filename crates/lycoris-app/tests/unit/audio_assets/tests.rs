use super::*;

use lycoris_audio::playback_service::{AssetInbox, asset_channel};

/// Spawn a loader over a path that holds no game, which is enough to
/// exercise the record-and-refuse half without reading the disc.
fn loader(delivery: AssetDelivery) -> Option<AssetLoader> {
    AssetLoader::spawn_with_second_voice_source(
        PathBuf::from("this-path-holds-no-game"),
        None,
        delivery,
    )
    .ok()
}

fn wait_until(deadline: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if ready() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    ready()
}

#[test]
fn a_demand_the_loader_cannot_answer_is_refused_by_name_not_dropped() {
    let (delivery, inbox): (AssetDelivery, AssetInbox) = asset_channel();
    let Some(mut loader) = loader(delivery) else {
        panic!("the loader thread starts");
    };
    let sender = loader.demand_sender();
    assert!(
        sender
            .send(AssetDemand {
                tick: 4,
                key: AssetKey::Bgm(25),
                alias: 25,
                hold_ticks: 0,
                fresh: true,
                bank: None,
            })
            .is_ok()
    );
    let ready = wait_until(Duration::from_secs(10), || {
        !loader.report().facts.notes.is_empty()
    });
    assert!(ready, "a demand the loader cannot answer is named");
    let report = loader.finish();
    assert_eq!(report.outcome.music, vec![25]);
    assert_eq!(report.outcome.ticks, 0, "no probe ran");
    assert!(report.outcome.seconds >= 0.0);
    drop(inbox);
}

#[test]
fn a_voice_page_is_recorded_once_per_page_and_read_once() {
    let (delivery, inbox): (AssetDelivery, AssetInbox) = asset_channel();
    let Some(mut loader) = loader(delivery) else {
        panic!("the loader thread starts");
    };
    let sender = loader.demand_sender();
    for (tick, fresh) in [(79u64, true), (400, false)] {
        assert!(
            sender
                .send(AssetDemand {
                    tick,
                    key: AssetKey::Voice(340_201_001),
                    alias: 340_201_001,
                    hold_ticks: 21,
                    fresh,
                    bank: None,
                })
                .is_ok()
        );
    }
    let ready = wait_until(Duration::from_secs(10), || {
        loader.report().outcome.voices.len() >= 2
    });
    assert!(ready, "both pages were recorded");
    let report = loader.finish();
    assert_eq!(
        report.outcome.voices.len(),
        2,
        "a page spoken twice is two voiced pages in the report"
    );
    assert_eq!(
        report.outcome.voice_aliases,
        vec![340_201_001],
        "and one alias, read once"
    );
    assert_eq!(report.outcome.voices[0].hold_ticks, 21);
    assert_eq!(report.outcome.voices[0].tick, 79);
    drop(inbox);
}

#[test]
fn a_primary_speech_switch_reads_an_already_read_voice_again() {
    let (delivery, inbox): (AssetDelivery, AssetInbox) = asset_channel();
    let Some(mut loader) = loader(delivery) else {
        panic!("the loader thread starts");
    };
    let sender = loader.demand_sender();
    let voice = |tick| AssetDemand {
        tick,
        key: AssetKey::Voice(340_201_001),
        alias: 340_201_001,
        hold_ticks: 0,
        fresh: true,
        bank: None,
    };
    // Every read of this pathless loader is a refusal named in the notes.
    let reads = |loader: &AssetLoader| {
        loader
            .report()
            .facts
            .notes
            .iter()
            .filter(|note| note.contains("was not prepared"))
            .count()
    };
    for tick in [1, 2] {
        assert!(sender.send(voice(tick)).is_ok());
    }
    let ready = wait_until(Duration::from_secs(10), || {
        loader.report().outcome.voices.len() >= 2
    });
    assert!(ready, "both demands were recorded");
    assert_eq!(reads(&loader), 1, "an alias already read is not read again");
    loader.switch_primary_voice_source(Some(PathBuf::from("this-path-holds-no-speech")));
    assert!(sender.send(voice(3)).is_ok());
    let ready = wait_until(Duration::from_secs(10), || reads(&loader) >= 2);
    assert!(ready, "the switch makes the alias fresh again");
    let report = loader.finish();
    assert_eq!(report.outcome.voices.len(), 3);
    assert!(
        report
            .facts
            .notes
            .iter()
            .any(|note| note.contains("primary speech switched to")),
        "the switch is named"
    );
    drop(inbox);
}
