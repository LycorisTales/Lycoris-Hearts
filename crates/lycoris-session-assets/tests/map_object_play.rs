use lycoris_engine::{
    flags::EventFlags,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

fn session(file: u32, script: u32) -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let payload = assets
        .payload(false, file, script)?
        .ok_or_else(|| io::Error::other("event absent"))?;
    let prepared = PreparedEvent::discover_with_maps(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: i32::try_from(file).map_err(io::Error::other)?,
            script,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |map, mode, nested| match (map, mode) {
            (_, 1) => assets.payload(false, file, nested),
            (Some(map), 3) => assets.map_script(map, nested),
            _ => Ok(None),
        },
    )?;
    assets.prewarm(&prepared.dependencies, || false)?;
    PlaybackSession::start(
        prepared,
        Box::new(assets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
    )
}

#[test]
#[ignore = "requires original USA source"]
fn named_map_play_opens_and_holds_the_door_in_real_500() -> io::Result<()> {
    let mut playback = session(500, 13)?;
    for tick in 1..=1383 {
        playback.run_once()?;
        if matches!(tick, 1079 | 1080 | 1100 | 1135 | 1383) {
            let state = &playback.world().map.object_animation;
            let door = state
                .frames
                .iter()
                .find(|frame| frame.name.starts_with(b"EVA_DOOR02"));
            println!(
                "DOOR tick={tick} applied={door:?} entries={:?}",
                state.entries.iter().flatten().collect::<Vec<_>>()
            );

            if tick != 1079 {
                let expected = ((tick - 1079) as f32).min(60.0);
                assert_eq!(door.map(|frame| frame.frame), Some(expected));
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source"]
fn map_object_state_replays_in_501_and_757_openings() -> io::Result<()> {
    for (file, script) in [(501, 1), (757, 2)] {
        let mut playback = session(file, script)?;
        for _ in 0..300 {
            playback.run_once()?;
        }
        let state = &playback.world().map.object_animation;
        println!(
            "REGRESSION {file}/{script} entries={} held={}",
            state.entries.iter().flatten().count(),
            state.frames.len()
        );
        println!("REGRESSION frames={:?}", state.frames);
        let expected = state.clone();
        playback.seek(lycoris_core::Tick(150), |_| false)?;
        for _ in 150..300 {
            playback.run_once()?;
        }
        assert_eq!(playback.world().map.object_animation, expected);
    }
    Ok(())
}
