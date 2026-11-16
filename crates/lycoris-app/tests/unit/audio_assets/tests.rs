use super::*;

use lycoris_audio::playback_service::{AssetInbox, asset_channel};

/// Spawn a loader over a path that holds no game, which is enough to
/// exercise the record-and-refuse half without reading the disc.
fn loader(delivery: AssetDelivery) -> Option<AssetLoader> {
    AssetLoader::spawn_with_voice_sources(
        PathBuf::from("this-path-holds-no-game"),
        None,
        VoicePlan::default(),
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
    loader.switch_primary_voice_source(
        Some(PathBuf::from("this-path-holds-no-speech")),
        Default::default(),
    );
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

/// Mixed and Custom: each spoken demand goes to the selected source only
/// when the plan gives its speaker to it. A story line is sound kind 3, a
/// file vocal kind 1 or 2 by its bank, a battle bank its own kind; an event
/// vocal bank's crowd voices have no speaker and follow the rest.
#[test]
fn a_plan_routes_each_spoken_demand_by_its_speaker() {
    use lycoris_audio::playback_service::{BankLoad, BankStamp};
    use lycoris_formats::voice_cast::{VoicePlan, cast};
    let demand = |key: AssetKey, alias: u32, bank: Option<BankSource>| AssetDemand {
        tick: 1,
        key,
        alias,
        hold_ticks: 0,
        fresh: true,
        bank: bank.map(|source| BankLoad {
            stamp: BankStamp {
                tick: 1,
                generation: 1,
                revision: 1,
                slot: 0,
            },
            source,
        }),
    };
    let story = |alias| demand(AssetKey::Voice(alias), alias, None);
    let file = |bank, alias| demand(AssetKey::FileSe { bank, alias }, alias, None);
    let battle = |kind, alias| {
        demand(
            AssetKey::Bank(0),
            alias,
            Some(BankSource::Battle { kind, alias }),
        )
    };
    assert_eq!(spoken_sound(&story(10101003)), Some((3, 10101003)));
    assert_eq!(spoken_sound(&file(-2, 70001)), Some((1, 70001)));
    assert_eq!(spoken_sound(&file(-3, 70001)), Some((2, 70001)));
    assert_eq!(spoken_sound(&battle(4, 10001)), Some((4, 10001)));
    assert_eq!(
        spoken_sound(&demand(
            AssetKey::Bank(0),
            515060,
            Some(BankSource::Event(515060))
        )),
        None
    );

    // Mixed on an English game: the non-humans come from the other source.
    let cast = cast();
    let zane = u32::from(cast.rows()[cast.row_named("Zane").unwrap()].characters[0]);
    let speech = |plan: VoicePlan| PrimarySpeech {
        selected: Some(PathBuf::from("the-other-language")),
        plan,
        source: None,
        index: None,
    };
    let mixed = speech(VoicePlan::new(|row| !cast.mixed_human(row), false));
    // Jack's lines and voices stay on the game's own source...
    assert!(mixed.routing_for(&story(10101003)).is_none());
    assert!(mixed.routing_for(&file(-2, 1)).is_none());
    assert!(mixed.routing_for(&battle(0, 10001)).is_none());
    // ...Zane's go to the other one, and the crowd stays.
    assert!(mixed.routing_for(&file(-3, zane)).is_some());
    assert!(mixed.routing_for(&battle(0, 10000 + zane)).is_some());
    assert!(
        mixed
            .routing_for(&demand(
                AssetKey::Bank(0),
                515060,
                Some(BankSource::Event(515060))
            ))
            .is_none()
    );
    // A whole language sends everything.
    let whole = speech(VoicePlan::default());
    assert!(whole.routing_for(&story(10101003)).is_some());
    assert!(whole.routing_for(&battle(0, 11061)).is_some());
}
