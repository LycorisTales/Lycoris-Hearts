use super::*;

#[test]
fn retail_keep_and_map_residency_reads_the_proven_sources() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_PATH or LYCORIS_USA_ISO for audio sources");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    for (slot, origin, expected) in [
        (0, BankSource::Keep, Some("keep")),
        (8, BankSource::Map(303), Some("map:303")),
        (8, BankSource::Map(1_000), None),
    ] {
        let stamp = lycoris_audio::playback_service::BankStamp {
            tick: 4,
            generation: 1,
            revision: 0,
            slot,
        };
        let demand = AssetDemand {
            tick: 4,
            key: AssetKey::Bank(slot),
            alias: 0,
            hold_ticks: 0,
            fresh: true,
            bank: Some(lycoris_audio::playback_service::BankLoad {
                stamp,
                source: origin,
            }),
        };
        // No SoundIndex: KEEPSE and map archives must not use event aliases.
        let result =
            load_one(Some(source.as_ref()), None, None, &demand).map_err(io::Error::other)?;
        let AssetEvent::BankReady {
            stamp: delivered,
            bank,
            reason,
        } = result
        else {
            return Err(io::Error::other("typed bank delivery expected"));
        };
        assert_eq!(delivered, stamp);
        assert_eq!(bank.as_ref().map(SeBank::label), expected);
        assert!(reason.is_none());
    }
    Ok(())
}
use lycoris_audio::playback_service::{AssetInbox, asset_channel};

/// Spawn a loader over a path that holds no game, which is enough to
/// exercise the record-and-refuse half without reading the disc.
fn loader(delivery: AssetDelivery) -> Option<AssetLoader> {
    AssetLoader::spawn_with_second_voice_source(
        PathBuf::from("this-path-holds-no-game"),
        None,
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
