use lycoris_core::GameBuild;
use lycoris_engine::actor_session::ActorSession;
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_500_field_walk_publishes_motion_after_blending() -> io::Result<()> {
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
        world::EventAssets,
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let payload = assets
        .payload(false, 500, 13)?
        .ok_or_else(|| io::Error::other("500/13 absent"))?;
    let prepared = PreparedEvent::discover_with_maps(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 13,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |map, mode, script| match (map, mode) {
            (_, 1) => assets.payload(false, 500, script),
            (Some(map), 3) => assets.map_script(map, script),
            _ => Ok(None),
        },
    )?;
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let mut moving = 0;
    for tick in 1..=1100 {
        session.run_once()?;
        if tick >= 1045
            && let Some(actor) = session
                .world()
                .actors
                .iter()
                .find(|actor| actor.number == 1)
        {
            assert_eq!(
                actor.floor.attribute, 2,
                "500/13 opcode 0x2f must clear the authored collision mask"
            );
            if tick <= 1080 {
                eprintln!(
                    "M4SESSION tick={tick} frame={} running={:?} flags={:#x} root={:?} delta={:?} pos={:?} lasting={:?}",
                    actor.anim.counter(),
                    actor.anim.running(),
                    actor.anim.flags(),
                    actor.animation.pose.row(0).and_then(|row| row.position),
                    actor.animation.root_delta,
                    actor.placement.position,
                    actor.animation.field_lasting
                );
            }
            if actor.animation.root_delta[0] != 0.0 || actor.animation.root_delta[2] != 0.0 {
                moving += 1;
            }
        }
    }
    assert!(
        moving >= 10,
        "500/13 must publish walk displacement after the blend: {moving}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_jack_field_root_survives_the_runtime_pipeline() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let mut session = ActorSession::new(build, Box::new(assets));
    session.install(1, 0, 1)?;
    session.load_animation_set(0, 0x42b)?;
    session.switch_direct(0, 3, 0x47, 0, 0., 0., 1., 4.)?;
    let id = session.actor().ok_or_else(|| io::Error::other("no Jack"))?;
    let mut translating = 0;
    for tick in 0..16 {
        session.run()?;
        let actor = session
            .world()
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("Jack lost"))?;
        eprintln!(
            "M4ROOT tick={tick} frame={} behaviour={:?} flags={:#x} root={:?} delta={:?}",
            actor.anim.counter(),
            actor.anim.running().map(|r| r.behaviour),
            actor.anim.flags(),
            actor.animation.pose.row(0).and_then(|row| row.position),
            actor.animation.root_delta
        );
        if tick > 5 && actor.animation.root_delta[2] > 0.0 {
            translating += 1;
        }
    }
    assert!(
        translating >= 8,
        "post-blend root displacement missing: {translating}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_field_kick_uses_authored_contact_and_recovers() -> io::Result<()> {
    use lycoris_engine::{
        flags::EventFlags,
        pad::{CROSS, Ps2PadState},
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
        world::EventAssets,
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("initializer missing"))?;
    let map = ready
        .entry
        .active_map
        .ok_or_else(|| io::Error::other("map missing"))?;
    assets.prepare_map_for_script(map, &mut || false)?;
    let payload = assets
        .map_script(map, 0)?
        .ok_or_else(|| io::Error::other("map initializer missing"))?;
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: map as i32,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (nested_map, 3) => assets.map_script(nested_map.unwrap_or(map), entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(map);
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 5;
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    let hero = session.world().policy.current_character;
    for _ in 0..600 {
        session.run()?;
        if session.world().persons.rebuild_stage == 0 && session.world().tick() > 120 {
            break;
        }
    }
    let mut pad = Ps2PadState::default();
    let mut swings = 0;
    let mut contacts = 0;
    let mut previous = false;
    let mut middle = None;
    for tick in 0..240 {
        pad.sample(
            true,
            if tick < 100 || (120..220).contains(&tick) {
                CROSS
            } else {
                0
            },
            [128; 4],
            [0; 12],
        );
        session.set_pad_state(pad);
        session.run()?;
        let actor = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == u32::from(hero))
            .unwrap();
        let kicking = actor.anim.running().is_some_and(|clip| clip.index == 8);
        if kicking && session.tick().0 % 5 == 0 {
            middle.get_or_insert(session.tick());
        }
        if kicking && !previous {
            swings += 1
        }
        if actor.kick_contact {
            contacts += 1
        }
        previous = kicking;
        if tick < 45 {
            eprintln!(
                "KICK tick={} motion={:?} frame={} contact={} requested={}",
                session.tick().0,
                actor.anim.running().map(|clip| clip.index),
                actor.anim.counter(),
                actor.kick_contact,
                actor.kick_requested
            );
        }
    }
    assert_eq!(
        swings, 2,
        "held Cross must not repeat; two separate presses request two kicks"
    );
    assert!(
        contacts > 0,
        "actual field clip8 must run its authored A0/7 contact window"
    );
    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == u32::from(hero))
        .unwrap();
    assert_ne!(actor.anim.running().unwrap().index, 8, "kick must recover");
    let end = session.tick();
    let expected = (
        actor.anim.running(),
        actor.anim.counter().to_bits(),
        actor.kick_contact,
        actor.kick_requested,
        actor.placement.position,
    );
    let middle = middle.ok_or_else(|| io::Error::other("kick crossed no checkpoint"))?;
    session.seek(middle, |_| false)?;
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .find(|a| a.number == u32::from(hero))
            .unwrap()
            .anim
            .running()
            .unwrap()
            .index,
        8
    );
    session.seek(end, |_| false)?;
    let actor = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(hero))
        .unwrap();
    assert_eq!(
        (
            actor.anim.running(),
            actor.anim.counter().to_bits(),
            actor.kick_contact,
            actor.kick_requested,
            actor.placement.position
        ),
        expected
    );
    eprintln!(
        "KICK_ACCEPT swings={swings} contacts={contacts} checkpoint={} end={}",
        middle.0, end.0
    );
    Ok(())
}

// The Journey pig (event 800/4) names every warp destination. Admitting it
// during play prepares only its character; the maps load when the warp changes
// to one, and are still queued for the picture side.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn admitting_an_event_in_play_leaves_its_maps_to_the_map_change() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    assets
        .event_script(800, 4)?
        .ok_or_else(|| io::Error::other("800/4 absent"))?;
    let queued = assets.take_visual_map_dependencies();
    assert_eq!(queued.len(), 14, "{queued:?}");
    assert!(queued.contains(&49) && queued.contains(&761), "{queued:?}");
    // A prepared map bundle installs its exits; none was prepared here.
    let prepared: Vec<_> = queued
        .iter()
        .filter(|map| !assets.prepared_adjacent_map_candidates(**map).is_empty())
        .collect();
    assert!(
        prepared.is_empty(),
        "prepared inside the starting Run: {prepared:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_item_sort_keys_are_other_data_one_member_nine() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let keys = assets
        .camp_item_sort_keys()?
        .ok_or_else(|| io::Error::other("OtherData 1 member 9 absent"))?;
    // CCampOtherData::GetItemSortData 31BC30: one u16 key per item number.
    assert_eq!(keys.len(), 1024);
    assert_eq!(&keys[..4], &[0, 2049, 2050, 2051]);
    assert_eq!(keys[800], 1300);
    assert_eq!(keys.iter().max(), Some(&2128));
    Ok(())
}
