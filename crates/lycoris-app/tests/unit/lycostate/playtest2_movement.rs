//! Read-only reconstruction of the playtest2 movement captures.
//! `open_source_state` adapts the historical executable/transcript envelope in
//! memory for research. This is not an unchanged production cold-restore proof.
use super::research_state::{open_source_state, replay_source_step};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[test]
#[ignore = "requires LYCORIS_GAME_PATH and the original capture0003 LYCORIS_RESEARCH_STATE"]
fn real_source_playtest2_sand_descent_from_recorded_input() -> io::Result<()> {
    use lycoris_engine::movement::move_state;
    let path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{name} required")))
    };
    let source = path("LYCORIS_GAME_PATH")?;
    let state = path("LYCORIS_RESEARCH_STATE")?;
    let (mut session, _, target) = open_source_state(&state, &source)?;
    assert_eq!(
        target, 1173,
        "this regression uses the original capture0003 transcript"
    );
    // Source600/2~0/197 authored throw targets; native +Y is down.
    let targets = [
        [2485.0, 3311.0, -1261.0],
        [2828.0, 4284.0, -1404.0],
        [3153.0, 5260.0, -1522.0],
        [3400.0, 6231.0, -1606.0],
    ];
    let mut reached = [false; 4];
    let mut throw_admitted = false;
    let mut finished = false;
    for _ in 0..target {
        replay_source_step(&mut session, target)?;
        let world = session.world();
        if world.map.displayed != Some(394) {
            continue;
        }
        let hero = world
            .actors
            .find(1, 0)
            .and_then(|id| world.actors.get(id))
            .ok_or_else(|| io::Error::other("source field Jack missing"))?;
        let position = hero.placement.position.as_array();
        let sand = session
            .interpreter()
            .slots()
            .iter()
            .find(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 197);
        if session.tick().0 == 427 {
            assert_eq!(hero.movement.state(), move_state::POSITION);
            assert_eq!(
                sand.and_then(|slot| slot.cursor.0),
                Some(280),
                "raw9900 wait must hold before throwing"
            );
        }
        if sand.is_some() {
            throw_admitted |= hero.movement.state() == move_state::THROW_TO_POINT;
            for (reached, target) in reached.iter_mut().zip(targets) {
                let distance2: f32 = position
                    .into_iter()
                    .zip(target)
                    .map(|(a, b)| (a - b) * (a - b))
                    .sum();
                *reached |= distance2 < 50.0 * 50.0;
            }
        } else if reached.iter().all(|reached| *reached) {
            assert!(
                hero.floor.landscape_follow,
                "sand cleanup must restore floor following"
            );
            assert!(
                !session.interpreter().flags.get(0),
                "sand input lock must settle"
            );
            finished = true;
        }
    }
    eprintln!(
        "PLAYTEST2_SAND throw_admitted={throw_admitted} targets_reached={reached:?} finished={finished}"
    );
    assert!(
        throw_admitted && finished && reached.into_iter().all(|reached| reached),
        "recorded sand descent must visit all four lower platforms"
    );
    Ok(())
}

/// Controlled source entries retain the historical normal-save seed, but put
/// Jack on supported terrain beside each RLF ladder endpoint. This is a route regression fixture,
/// not a claim that the original executable envelope cold-restores unchanged.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH and the original capture0003 LYCORIS_RESEARCH_STATE"]
fn real_source_playtest2_ladder_travels_both_directions() -> io::Result<()> {
    use crate::playback::start_session;
    use lycoris_engine::{
        game_state::{ReturnLocation, SeedSource, SessionSeed},
        pad::{CIRCLE, Ps2PadState},
        world::EventAssets,
    };
    let path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{name} required")))
    };
    let source = path("LYCORIS_GAME_PATH")?;
    let state = path("LYCORIS_RESEARCH_STATE")?;
    let (bootstrap, template, _) = open_source_state(&state, &source)
        .map_err(|error| io::Error::new(error.kind(), format!("ladder source launch: {error}")))?;
    // Installing the historical replay labels its runtime seed with the capture's
    // source revision. A fresh route uses the restored, locally qualified launch
    // seed, whose persistent normal-save data is otherwise the same.
    let seed = template
        .session_seed
        .as_ref()
        .and_then(|seed| seed.ready().cloned())
        .ok_or_else(|| io::Error::other("source launch has no ready normal-save seed"))?;
    let (mut assets, build, revision) = lycoris_session_assets::SourceAssets::open(&source)
        .map_err(|error| io::Error::new(error.kind(), format!("ladder source assets: {error}")))?;
    assert_eq!(
        template.game_path, source,
        "ladder launch must use the supplied source"
    );
    assert_eq!(
        seed.provenance.build, build,
        "ladder seed build must match the source"
    );
    assert_eq!(
        seed.provenance.source_revision, revision,
        "fresh ladder seed must retain the locally qualified source revision"
    );
    eprintln!(
        "PLAYTEST2_LADDER_SOURCE build={build:?} fresh_seed_current=true replay_seed_current={}",
        bootstrap
            .session_seed()
            .is_some_and(|seed| seed.provenance.source_revision == revision)
    );
    drop(bootstrap);
    let output = std::env::var_os("LYCORIS_RESEARCH_OUT").map(PathBuf::from);
    if let Some(output) = &output {
        fs::create_dir_all(output)?;
    }
    // Native field coordinates increase downward:80 is upper,30 is lower.
    for (from, to, clips) in [(80, 30, [11, 12, 13]), (30, 80, [8, 9, 10])] {
        let origin = assets
            .map_stand_position(394, from)?
            .filter(|pose| !pose.empty)
            .ok_or_else(|| io::Error::other("source origin stand missing"))?;
        let target = assets
            .map_stand_position(394, to)?
            .filter(|pose| !pose.empty)
            .ok_or_else(|| io::Error::other("source target stand missing"))?;
        let mut field_seed = SessionSeed::Ready(Box::new(seed.clone()));
        let ready = field_seed.ready_mut().unwrap();
        // The exact stand is the animation target, outside the thin terrain
        // strip which admits the ladder. Upper uses the recorded approach at
        // tick1117; lower uses source600/5~0 group39 triangle74's centroid.
        // Both have terrain byte30; no collision state is manufactured.
        let approach = if from == 80 {
            [2344.6746, 2301.1792, -668.6030]
        } else {
            [2465.4380, 3274.6764, -668.4351]
        };
        assert!(
            approach
                .into_iter()
                .zip(origin.authored)
                .map(|(a, b)| (a - b) * (a - b))
                .sum::<f32>()
                < 100.0 * 100.0,
            "supported approach must satisfy the source's stand-distance guard"
        );
        let position = [approach[0], approach[1], approach[2], 1.0];
        let posture = [
            origin.rotation[0],
            origin.rotation[1],
            origin.rotation[2],
            1.0,
        ];
        let location = ReturnLocation {
            map: 394,
            position: approach.map(|value| value as i32),
        };
        ready.entry.active_map = Some(394);
        ready.entry.return_location = Some(location);
        ready.entry.hero_position = position.map(f32::to_bits);
        ready.entry.hero_posture = posture.map(f32::to_bits);
        ready.state.config.set_field_map_and_stand(394, 0);
        ready.state.config.set_return_location(location);
        ready.state.config.set_hero_position(position);
        ready.state.config.set_hero_posture(posture);
        ready.state.config.set_startup_script(0, 0);
        ready.state.flags.set(0, false);
        ready.state.flags.set(99, false);
        let mut request = template.clone();
        request.file = 394;
        request.script = 0;
        request.mode = 3;
        request.field_entry = Some(SeedSource::DebugR2);
        request.session_seed = Some(field_seed);
        request.starting_map = Some(394);
        request.preload_trigger_map = false;
        request.ticks = None;
        request.witness = None;
        request.fast_forward = None;
        request.capture_hold = None;
        request.window_capture_holds.clear();
        request.window_capture_fast_forward_lead = None;
        request.window_auto_confirm = Some(-1);
        let (mut session, _) = start_session(&request, || false).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("ladder {from}->{to} field setup: {error}"),
            )
        })?;
        let mut observations = output
            .as_ref()
            .map(|output| fs::File::create(output.join(format!("ladder-{from}-{to}.jsonl"))))
            .transpose()?
            .map(io::BufWriter::new);
        let mut pad = Ps2PadState::default();
        let mut started = false;
        let mut started_tick = None;
        let mut completed = false;
        let mut seen_clips = std::collections::BTreeSet::new();
        let mut height_range = [f32::INFINITY, f32::NEG_INFINITY];
        for run in 0..1200 {
            let pressed = !started && run >= 80 && run % 16 == 0;
            let mut pressure = [0; 12];
            if pressed {
                pressure[5] = 255;
            }
            pad.sample(true, if pressed { CIRCLE } else { 0 }, [128; 4], pressure);
            session.set_pad_state(pad);
            if let Some(frame) = session
                .world()
                .dissolve_frame
                .filter(|frame| frame.capture_pending)
            {
                session.set_dissolve_capture_ready(frame.id);
            }
            session.run()?;
            let world = session.world();
            let hero = world
                .actors
                .find(1, 0)
                .and_then(|id| world.actors.get(id))
                .ok_or_else(|| io::Error::other("source field Jack missing"))?;
            let position = hero.placement.position.as_array();
            if run == 79 {
                assert_eq!(
                    (hero.floor.land_normal >> 16) & 255,
                    30,
                    "source ladder {from}->{to} must begin on its real selector terrain: {position:?}"
                );
            }
            let busy = session.interpreter().flags.get(99);
            // Map entry itself owns flag99 during its first29Runs. Only the
            // admitted ladder script identifies this route's lock ownership.
            let ladder_active = session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 1);
            if !started && busy && ladder_active {
                started = true;
                started_tick = Some(session.tick().0);
            }
            if started {
                height_range[0] = height_range[0].min(position[1]);
                height_range[1] = height_range[1].max(position[1]);
                if let Some(clip) = hero.anim.running() {
                    seen_clips.insert(clip.index & 0x00ff_ffff);
                }
            }
            if let Some(observations) = &mut observations {
                serde_json::to_writer(&mut *observations, &serde_json::json!({
                    "controlled_source_fixture": true, "from": from, "to": to, "tick": session.tick().0,
                    "position": position, "selector": (hero.floor.land_normal >> 16) & 255,
                    "clip": hero.anim.running().map(|clip| clip.index), "counter": hero.anim.counter(),
                    "flag99": busy, "reaction_disabled": hero.reaction_disabled,
                    "follow": hero.floor.landscape_follow, "movement": format!("{:?}", hero.movement),
                    "scripts": session.interpreter().slots().iter().filter(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 1)
                        .map(|slot| serde_json::json!({"cursor": slot.cursor.0, "locals": slot.values.local})).collect::<Vec<_>>(),
                })).map_err(io::Error::other)?;
                writeln!(observations)?;
            }
            if started && !busy {
                assert!(
                    (position[1] - target.authored[1]).abs() < 80.0,
                    "ladder {from}->{to} ended at {position:?}, expected {target:?}"
                );
                assert!(
                    hero.floor.landscape_follow,
                    "authored cleanup must reenable floor following"
                );
                assert!(
                    !hero.reaction_disabled,
                    "authored cleanup must reenable reactions"
                );
                assert_eq!(
                    hero.floor.attribute & 7,
                    7,
                    "authored cleanup must restore the three collision bits"
                );
                completed = true;
                break;
            }
        }
        if let Some(observations) = &mut observations {
            observations.flush()?;
        }
        eprintln!(
            "PLAYTEST2_LADDER {from}->{to} started={started} started_tick={started_tick:?} completed={completed} final_tick={} heights={height_range:?} clips={seen_clips:?}",
            session.tick().0
        );
        assert!(
            started && completed,
            "source ladder {from}->{to} did not finish"
        );
        assert!(
            height_range[1] - height_range[0] > 850.0,
            "climb must traverse the actual authored height"
        );
        assert!(
            clips.iter().all(|clip| seen_clips.contains(clip)),
            "source clip sequence {clips:?} missing from {seen_clips:?}"
        );
    }
    Ok(())
}
