use lycoris_audio::bgm_schedule::{BgmAction, BgmInfo, BgmPending, BgmState};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    rng::EngineRandom,
    session::{
        EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent, PreparedIdentity,
        SessionOptions,
    },
    world::{AudioRequestKind, EventAssets, PlaybackPolicy},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

fn map_740_requests(
    clock: i32,
    world_clock_running: bool,
    runs: u64,
) -> io::Result<Vec<AudioRequestKind>> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    if build != GameBuild::Usa {
        return Err(io::Error::other(
            "BGM source regression requires USA retail data",
        ));
    }
    assets.prepare_map_for_script(740, || false)?;
    let payload = assets
        .map_script(740, 297)?
        .ok_or_else(|| io::Error::other("USA map 740 script 297 absent"))?;
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 297,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    options.policy = PlaybackPolicy {
        world_clock_start_ticks: Some(clock),
        world_clock_running,
        ..PlaybackPolicy::default()
    };
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    Ok(session
        .advance(runs)?
        .into_iter()
        .flat_map(|outcome| {
            outcome
                .audio
                .requests
                .into_iter()
                .map(|request| request.kind)
        })
        .collect())
}

fn first_map_740_selection(clock: i32) -> io::Result<AudioRequestKind> {
    map_740_requests(clock, false, 20)?
        .into_iter()
        .find(|request| matches!(request, AudioRequestKind::BgmSet { .. }))
        .ok_or_else(|| io::Error::other("map 740 script 297 issued no BGM selection in 20 Runs"))
}

fn map_754_script_0_requests(runs: u64) -> io::Result<(Vec<AudioRequestKind>, bool)> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    if build != GameBuild::Usa {
        return Err(io::Error::other(
            "BGM source regression requires USA retail data",
        ));
    }
    assets.prepare_map_for_script(754, || false)?;
    let payload = assets
        .map_script(754, 0)?
        .ok_or_else(|| io::Error::other("USA map 754 script 0 absent"))?;
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let requests = session
        .advance(runs)?
        .into_iter()
        .flat_map(|outcome| {
            outcome
                .audio
                .requests
                .into_iter()
                .map(|request| request.kind)
        })
        .collect();
    let stale_297 = session.interpreter().script_running(3, 297);
    Ok((requests, stale_297))
}

/// Script 297 is the live field scheduler, not an entry-time inference. Its
/// USA source reads clock 0, reduces it modulo 5,184,000 and selects music 67
/// before 07:00, then music 7 at the boundary. Both requests retain the
/// authored 30-frame transition field and argument-bit-7 flag.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_740_script_297_switches_music_at_the_authored_clock_boundary() -> io::Result<()> {
    assert!(matches!(
        first_map_740_selection(1_512_000 - 1)?,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 67,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        }
    ));
    assert!(matches!(
        first_map_740_selection(1_512_000)?,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 7,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        }
    ));
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_740_script_297_crosses_dusk_with_one_fade_30_replacement() -> io::Result<()> {
    let requests = map_740_requests(3_996_000 - 180, true, 12)?;
    let selections = requests
        .iter()
        .filter_map(|request| match *request {
            AudioRequestKind::BgmSet {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            } => Some(BgmInfo {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    let day = selections
        .iter()
        .copied()
        .find(|info| info.music == 7)
        .ok_or_else(|| io::Error::other("no day selection before dusk"))?;
    let night = selections
        .iter()
        .copied()
        .skip_while(|info| info.music != 7)
        .find(|info| info.music == 67)
        .ok_or_else(|| io::Error::other("no night selection after dusk"))?;
    assert_eq!((day.field_08, night.field_08), (30, 30));
    assert!(
        requests
            .iter()
            .filter(|request| matches!(request, AudioRequestKind::BgmPlay { bank: 0 }))
            .count()
            >= 2
    );

    let mut state = BgmState::new();
    state.set_bgm(day);
    state.play_bgm(0);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 7,
            ..
        })
    ));
    state.set_bgm(night);
    state.play_bgm(0);
    assert_eq!(
        state.pending(),
        Some(BgmPending {
            bank: 0,
            music: 67,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        })
    );
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 30 })
    );
    for _ in 0..=30 {
        let step = state.run(1.0);
        assert_eq!(step.action, None);
    }
    assert!(!state.ramp().running());
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 67,
            flags: 2,
            ..
        })
    ));
    Ok(())
}

/// USA map 754 owns its silence request. Its real script 0 checks for a running
/// mode-3/script-297 slot, and with no stale outside scheduler reaches the
/// authored bank-0 music-0 request carrying field_08=30.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_754_script_0_requests_silence_when_script_297_is_absent() -> io::Result<()> {
    let (requests, stale_297) = map_754_script_0_requests(120)?;
    assert!(!stale_297);
    assert!(requests.iter().any(|request| matches!(
        request,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 0,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 0,
        }
    )));
    Ok(())
}
