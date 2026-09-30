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
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn event_500_character_rotation_reaches_the_drawn_posture() -> io::Result<()> {
    let mut session = session(500, 13)?;
    for _ in 0..3800 {
        session.run_once()?;
    }
    let jack = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("Jack absent"))?;
    eprintln!(
        "ROTATION500 tick=3800 position={:?} yaw={} target={:?}",
        jack.placement.position, jack.placement.posture.yaw, jack.rotate_target
    );
    let adele = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 280)
        .ok_or_else(|| io::Error::other("Adele absent"))?;
    eprintln!(
        "MOVEMENT500 tick=3800 position={:?} yaw={} remaining={}",
        adele.placement.position,
        adele.placement.posture.yaw,
        adele.movement.remaining()
    );
    assert!(
        (jack.placement.posture.yaw - 1.509_453).abs() > 0.1,
        "the old target-only yaw must not survive the manager stage"
    );
    assert!((adele.placement.position.x - -109.287_34).abs() < 0.01);
    assert!((adele.placement.position.z - -80.014_084).abs() < 0.01);
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn event_500_expired_capture_retains_the_last_rotation_target() -> io::Result<()> {
    let mut session = session(500, 13)?;
    for _ in 0..1383 {
        session.run_once()?;
    }
    let jack = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("Jack absent"))?;
    eprintln!(
        "ROTATION500 tick=1383 position={:?} yaw={} target={:?}",
        jack.placement.position, jack.placement.posture.yaw, jack.rotate_target
    );
    assert!((jack.placement.posture.yaw - 0.908_103).abs() < 1e-5);
    assert!((jack.rotate.target.yaw - 0.908_103).abs() < 1e-5);
    assert!(!jack.rotate.capture_running());
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn event_501_clive_publishes_the_captured_indexed_look() -> io::Result<()> {
    let mut session = session(501, 1)?;
    for _ in 0..4161 {
        session.run_once()?;
    }
    let clive = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 68)
        .ok_or_else(|| io::Error::other("Clive absent"))?;
    eprintln!(
        "LOOK501 tick=4161 posture={:?} current={:?} target={:?} joints={}",
        clive.placement.posture,
        clive.head_look.current,
        clive.head_look.target,
        clive.head_look_output.joints().len()
    );
    assert_eq!(clive.head_look_output.joints().len(), 3);
    assert!(clive.head_look.current[0] != 0.0 || clive.head_look.current[1] != 0.0);
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn event_500_head_look_graph_locks_consumed_root_motion() -> io::Result<()> {
    let mut session = session(500, 13)?;
    for _ in 0..2084 {
        session.run_once()?;
    }
    let jack = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("Jack absent"))?;
    let adele = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 280)
        .ok_or_else(|| io::Error::other("Adele absent"))?;
    eprintln!(
        "ROOTLOCK500 tick=2084 jack_yaw={} adele_root={:?} raw={:?} current={:?} gaze={:?} joints={}",
        jack.placement.posture.yaw,
        adele.placement.position,
        jack.head_look.raw,
        jack.head_look.current,
        jack.head_look_output.gaze,
        jack.head_look_output.joints().len()
    );
    assert!((jack.placement.posture.yaw - 0.908_103_1).abs() < 1e-6);
    assert!((adele.placement.position.x - -178.253_28).abs() < 1e-4);
    assert!((adele.placement.position.z - 452.866_82).abs() < 1e-4);
    assert!((jack.head_look.raw[0] - -0.014_793_281).abs() < 1e-6);
    assert!((jack.head_look.raw[1] - 0.000_676_989_56).abs() < 1e-6);
    assert_eq!(jack.head_look_output.gaze, [0.0, 0.0]);
    assert_eq!(jack.head_look_output.joints().len(), 3);
    Ok(())
}
