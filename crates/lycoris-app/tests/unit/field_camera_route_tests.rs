//! Test-only Fresh R1 pad recorder for Jack's house stairs.
use super::playback::{DEFAULT_WORLD_CLOCK_TICKS, PlayRequest, start_session};
use lycoris_engine::{field_control::camera_base_yaw, game_state::SeedSource, pad::Ps2PadState};
use std::{io, path::PathBuf};

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::FreshR1),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

fn run_with_capture_feedback(
    session: &mut lycoris_engine::session::PlaybackSession,
) -> io::Result<()> {
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

fn encode(component: f32) -> u8 {
    if component.abs() < 0.5 {
        128
    } else {
        (128.0 + component.signum() * (32.0 + component.abs()))
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; records Fresh R1 stair camera route"]
fn real_native_fresh_r1_records_stair_camera_route() -> io::Result<()> {
    const HOUSE: [[f32; 2]; 6] = [
        [-168.0, 208.0],
        [-144.0, 144.0],
        [-64.0, 88.0],
        [20.0, 88.0],
        [96.0, 16.0],
        [100.0, 8.0],
    ];
    // USA map740 RLF2 normal-group triangle centres along the connected
    // stair descent. The turn after triangle 5 stays west of its authored
    // edge instead of crossing into the wall-facing triangle 41.
    const STREET: [[f32; 2]; 12] = [
        [-3347.36, -803.36],
        [-3360.82, -878.20],
        [-3340.0, -900.0],
        [-3340.0, -980.0],
        [-3310.0, -1030.0],
        [-3342.20, -1191.20],
        [-3271.30, -1394.10],
        [-3171.10, -1386.00],
        [-3111.00, -1431.00],
        [-3094.10, -1386.80],
        [-3029.38, -1412.47],
        [-3006.24, -1373.75],
    ];

    let (mut session, _) = start_session(&request()?, || false)?;
    let mut pad = Ps2PadState::default();
    let (mut house_waypoint, mut street_waypoint) = (0usize, 0usize);
    let mut arrived740 = None;
    let mut last_progress = 0usize;
    let mut prior_sticks = [128; 4];
    let mut replay = Vec::<(usize, [u8; 4])>::new();
    let (mut switch_tick, mut switch_from, mut switch_to) = (None, None, None);

    for tick in 0usize..3_200 {
        let map = session.world().map.displayed;
        if map == Some(740) && arrived740.is_none() {
            arrived740 = Some(tick);
            last_progress = tick;
            eprintln!("STAIR_CAMERA_REACHED_740 field_tick={tick}");
        }
        let position = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .map(|hero| hero.placement.position);

        if let Some(transition) = session.world().camera_system.rail_transition
            && arrived740.is_some()
            && switch_tick.is_none()
        {
            switch_tick = Some(tick);
            switch_to = session.world().camera_system.rail_current;
            eprintln!(
                "STAIR_CAMERA_SWITCH field_tick={tick} from={switch_from:?} to={switch_to:?} elapsed={} duration={} position={position:?}",
                transition.elapsed(),
                transition.duration()
            );
        }
        if let Some(started) = switch_tick
            && tick >= started + 70
            && session.world().camera_system.rail_transition.is_none()
        {
            let from = switch_from
                .ok_or_else(|| io::Error::other("rail switch had no outgoing camera"))?;
            let to =
                switch_to.ok_or_else(|| io::Error::other("rail switch had no incoming camera"))?;
            if from == to {
                return Err(io::Error::other(format!("rail switch kept camera {to}")));
            }
            let field_pad = replay
                .iter()
                .map(|(at, sticks)| format!("{at}:0x0000:{}:{}", sticks[0], sticks[1]))
                .collect::<Vec<_>>()
                .join(",");
            let captures = [
                started.saturating_sub(10),
                started,
                started + 10,
                started + 30,
                started + 59,
                started + 70,
            ];
            eprintln!("STAIR_CAMERA_REPLAY --field-pad {field_pad}");
            eprintln!(
                "STAIR_CAMERA_CAPTURES field={}",
                captures.map(|at| at.to_string()).join(",")
            );
            eprintln!(
                "STAIR_CAMERA_COMPLETE field_tick={tick} from={from} to={to} position={position:?}"
            );
            return Ok(());
        }

        let mut sticks = [128; 4];
        if let Some(position) = position {
            let ready = session.world().field_transition.is_none()
                && match arrived740 {
                    Some(arrival) => map == Some(740) && tick >= arrival + 180,
                    None => map == Some(754) && tick >= 180,
                };
            if ready {
                let (waypoints, waypoint, tolerance) = if arrived740.is_some() {
                    (&STREET[..], &mut street_waypoint, 8.0)
                } else {
                    (&HOUSE[..], &mut house_waypoint, 4.0)
                };
                if *waypoint < waypoints.len() {
                    let mut goal = waypoints[*waypoint];
                    if (position.x - goal[0]).hypot(position.z - goal[1]) <= tolerance {
                        *waypoint += 1;
                        last_progress = tick;
                        eprintln!(
                            "STAIR_CAMERA_WAYPOINT field_tick={tick} map={map:?} waypoint={} position={position:?}",
                            *waypoint
                        );
                        if *waypoint < waypoints.len() {
                            goal = waypoints[*waypoint];
                        }
                    }
                    if *waypoint < waypoints.len() {
                        let camera = session.world().camera;
                        let base = camera_base_yaw(
                            camera.target.x - camera.position.x,
                            camera.target.z - camera.position.z,
                        );
                        let angle = (goal[0] - position.x).atan2(goal[1] - position.z) - base
                            + std::f32::consts::FRAC_PI_2;
                        sticks[0] = encode(24.0 * angle.cos());
                        sticks[1] = encode(24.0 * angle.sin());
                    }
                }
            }
        }

        if sticks != prior_sticks {
            eprintln!(
                "STAIR_CAMERA_PAD field_tick={tick} sample={tick}:0x0000:{}:{} position={position:?} map={map:?}",
                sticks[0], sticks[1]
            );
            replay.push((tick, sticks));
            prior_sticks = sticks;
        }
        if arrived740.is_some() && switch_tick.is_none() {
            switch_from = session.world().camera_system.rail_current;
        }
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;

        if arrived740.is_some() && tick.saturating_sub(last_progress) > 360 {
            return Err(io::Error::other(format!(
                "stair route made no waypoint progress at field tick {tick}; waypoint={street_waypoint} position={position:?} rail={:?} forced={:?}",
                session.world().camera_system.rail_current,
                session.world().camera_system.rail_forced
            )));
        }
    }
    Err(io::Error::other(format!(
        "stair camera route did not switch; map={:?} waypoint={street_waypoint} rail={:?} forced={:?}",
        session.world().map.displayed,
        session.world().camera_system.rail_current,
        session.world().camera_system.rail_forced
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; records verification entry camera"]
fn real_native_verification_entry_camera() -> io::Result<()> {
    let mut request = request()?;
    let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
    request.session_seed = Some(super::game::verification_field_seed(
        &mut assets,
        SeedSource::FreshR1,
        533,
        1,
    )?);
    let (mut session, _) = start_session(&request, || false)?;
    for tick in 1..=300 {
        run_with_capture_feedback(&mut session)?;
        if [1, 10, 60, 180, 300].contains(&tick) {
            super::simulation_worker::report_field_camera(session.world(), tick);
        }
    }
    assert_eq!(session.world().map.displayed, Some(533));
    assert!(session.world().camera_system.frame.is_some());
    let hero = session
        .world()
        .actors
        .find_any_variant(1)
        .and_then(|id| session.world().actors.get(id))
        .ok_or_else(|| io::Error::other("field hero missing"))?;
    let idle = hero
        .anim
        .running()
        .ok_or_else(|| io::Error::other("field idle missing"))?;
    eprintln!(
        "FIELD_ENTRY_IDLE running={idle:?} lasting={:?} direct={}",
        hero.animation.field_lasting,
        (hero.animation.direct_motion_count != 0)
    );
    assert_eq!(
        idle.index % 30,
        1,
        "stationary entry retained outgoing locomotion"
    );
    assert_eq!(
        idle.repeats, -1,
        "one-frame entry pose did not resume looping idle"
    );
    assert!(!(hero.animation.direct_motion_count != 0));
    assert!(hero.animation.field_immediate.is_none());
    Ok(())
}
