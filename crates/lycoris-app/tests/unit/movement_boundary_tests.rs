//! Bounded actual-source probe around map524's authored StandPos2.
use super::playback::{PlayRequest, start_session};
use lycoris_engine::{
    field_control::camera_base_yaw,
    game_state::{ReturnLocation, SeedSource, SessionSeed},
    pad::Ps2PadState,
};
use std::{
    io,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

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
        world_clock_start_ticks: super::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::DebugR2),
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

enum Progress {
    Ready,
    Tick(usize),
    Done(io::Result<()>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    WallExit2,
    LeftExit20,
    ConditionalExit2,
    LeftApproachStand2,
}

fn probe(progress: &mpsc::Sender<Progress>, route: Route) -> io::Result<()> {
    let mut request = request()?;
    let (seed_session, _) = start_session(&request, || false)?;
    let mut seed = SessionSeed::Ready(Box::new(
        seed_session
            .world()
            .session_seed
            .clone()
            .ok_or_else(|| io::Error::other("missing native debug seed"))?,
    ));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("seed not ready"))?;

    const POSITION: [f32; 4] = [1338.0, -461.0, 6221.0, 1.0];
    let location = ReturnLocation {
        map: 524,
        position: [1338, -461, 6221],
    };
    ready.entry.active_map = Some(524);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = POSITION.map(f32::to_bits);
    ready.entry.hero_posture = [0.0, std::f32::consts::PI, 0.0, 0.0].map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(POSITION);
    // RBAD rows 1/2 select script113 instead of map160 when flag210/357 is
    // set. Keep the left-route seed otherwise unchanged, including schedules.
    if route == Route::ConditionalExit2 {
        ready.state.flags.set(210, true);
    }
    let person20 = ready
        .state
        .people
        .get(20)
        .ok_or_else(|| io::Error::other("native seed has no person20"))?;
    let schedule_list = u16::from_le_bytes([person20.prefix()[0x70], person20.prefix()[0x71]]);
    let expected_left_script = if schedule_list == 2 { 23 } else { 21 };
    eprintln!(
        "MOVEMENT524_BRANCH route={route:?} person20_list={schedule_list} expected_left_script={expected_left_script}"
    );
    request.session_seed = Some(seed);
    request.starting_map = Some(524);
    let (mut session, _) = start_session(&request, || false)?;
    let _ = progress.send(Progress::Ready);
    let mut pad = Ps2PadState::default();
    let mut maximum_run = Duration::ZERO;
    let mut maps = vec![524];
    let mut moved = false;
    let mut left_preload_seen = false;
    let mut route_script_seen = false;
    let mut previous_input = None;
    let mut confirmed_at = None;
    let mut door_denied = false;
    let mut previous_exit_byte = None;
    let mut departed_left = false;
    let mut returning_to_stand2 = false;
    let mut returned_to_stand2 = false;
    let mut outbound_raw120 = false;
    let mut inbound_raw120 = false;
    let ticks = match route {
        Route::WallExit2 => 900,
        Route::LeftExit20 => 720,
        Route::ConditionalExit2 => 900,
        Route::LeftApproachStand2 => 420,
    };
    for tick in 0usize..ticks {
        let _ = progress.send(Progress::Tick(tick));
        // Exercise the right wall, reverse past StandPos2, then approach its
        // authored exit2. Once a transition starts, use neutral input.
        let player_position = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .map(|hero| hero.placement.position);
        let direction: Option<[f32; 2]> = if session.world().map.displayed == Some(524) {
            match (route, tick) {
                (Route::WallExit2, 240..300) => Some([1.0, 0.0]),
                (Route::WallExit2, 360..410) => Some([-1.0, 0.0]),
                (Route::WallExit2, 470..560) => Some([0.0, 1.0]),
                (Route::LeftExit20, 90..250) if confirmed_at.is_none() => Some([-1.0, 0.0]),
                (Route::ConditionalExit2, 90..190) => Some([0.0, 1.0]),
                // Start on the authored stand, move far enough screen-left to
                // cross raw exit120, then return toward StandPos2. This is the
                // user's failing direction without seeding an arbitrary point
                // off the walkmesh or continuing into the exit20 door contact.
                (Route::LeftApproachStand2, 90..130) => Some([-1.0, 0.0]),
                (Route::LeftApproachStand2, 155..245) if !returned_to_stand2 => {
                    returning_to_stand2 = true;
                    player_position.map(|position| [1338.0 - position.x, 6221.0 - position.z])
                }
                _ => None,
            }
        } else {
            None
        };
        let mut sticks = [128; 4];
        if let Some([dx, dz]) = direction {
            let camera = session.world().camera;
            let base = camera_base_yaw(
                camera.target.x - camera.position.x,
                camera.target.z - camera.position.z,
            );
            let angle = dx.atan2(dz) - base + std::f32::consts::FRAC_PI_2;
            let encode = |value: f32| {
                if value.abs() < 0.5 {
                    128
                } else {
                    (128.0 + value.signum() * (32.0 + value.abs()))
                        .round()
                        .clamp(0.0, 255.0) as u8
                }
            };
            sticks[0] = encode(90.0 * angle.cos());
            sticks[1] = encode(90.0 * angle.sin());
        }
        let mut held = 0;
        if route == Route::LeftExit20 {
            // Leave an observable no-confirm segment at the door, then answer
            // the Circle decision the actual native script just requested.
            if tick >= 180
                && confirmed_at.is_none()
                && session.world().pad.decisions & lycoris_engine::pad::CIRCLE != 0
            {
                held = lycoris_engine::pad::CIRCLE;
                sticks = [128; 4];
                confirmed_at = Some(tick);
                eprintln!("MOVEMENT524_CONFIRM route={route:?} tick={tick} mask={held}");
            } else if confirmed_at.is_some()
                && session.world().talk.runtime.waits_forever()
                && tick % 30 == 0
            {
                // Real Cross edges dismiss only the live message's indefinite
                // input wait; no flag/window/transition state is bypassed.
                held = lycoris_engine::pad::CROSS;
            }
        }
        if previous_input != Some((held, sticks)) {
            eprintln!(
                "MOVEMENT524_PAD route={route:?} tick={tick} mask={held} left_x={} left_y={}",
                sticks[0], sticks[1]
            );
            previous_input = Some((held, sticks));
        }
        let mut pressure = [0; 12];
        pressure[5] = if held & lycoris_engine::pad::CIRCLE != 0 {
            255
        } else {
            0
        };
        pressure[6] = if held & lycoris_engine::pad::CROSS != 0 {
            255
        } else {
            0
        };
        pad.sample(true, held, sticks, pressure);
        session.set_pad_state(pad);
        let start = Instant::now();
        session.run()?;
        let elapsed = start.elapsed();
        maximum_run = maximum_run.max(elapsed);
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
        let map = session.world().map.displayed;
        let changed = map.is_some_and(|map| maps.last() != Some(&map));
        if changed && let Some(map) = map {
            maps.push(map);
        }
        let hero = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .ok_or_else(|| io::Error::other("probe lost hero"))?;
        moved |= (hero.placement.position.x - 1338.0).abs() > 5.0
            || (hero.placement.position.z - 6221.0).abs() > 5.0;
        left_preload_seen |= map == Some(524) && (hero.floor.land_normal >> 16) & 0xff == 120;
        let expected_script = if route == Route::ConditionalExit2 {
            113
        } else {
            expected_left_script
        };
        route_script_seen |= session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == expected_script && slot.payload.is_some());
        door_denied |= session
            .interpreter()
            .trace()
            .iter()
            .any(|entry| entry.mode == 3 && entry.script == 102 && entry.offset == 0x0490);
        let exit_byte = (hero.floor.land_normal >> 16) & 0xff;
        if route == Route::LeftApproachStand2 {
            departed_left |= hero.placement.position.x < 1120.0;
            outbound_raw120 |= !returning_to_stand2 && exit_byte == 120;
            inbound_raw120 |= returning_to_stand2 && exit_byte == 120;
            let stand2_dx = hero.placement.position.x - 1338.0;
            let stand2_dz = hero.placement.position.z - 6221.0;
            returned_to_stand2 |= returning_to_stand2
                && stand2_dx.mul_add(stand2_dx, stand2_dz * stand2_dz) < 45.0 * 45.0;
        }
        let contact_changed = previous_exit_byte != Some(exit_byte);
        previous_exit_byte = Some(exit_byte);
        if tick % 30 == 0 || changed || contact_changed || elapsed > Duration::from_millis(250) {
            eprintln!(
                "MOVEMENT524 route={route:?} tick={tick} run_ms={:.2} map={map:?} position={:?} flags0={} flags99={} running={:?} counter={} direct={} lasting={:?} floor={:?} move={:?}",
                elapsed.as_secs_f64() * 1000.0,
                hero.placement.position,
                session.interpreter().flags.get(0),
                session.interpreter().flags.get(99),
                hero.anim.running(),
                hero.anim.counter(),
                (hero.animation.direct_motion_count != 0),
                hero.animation.field_lasting,
                hero.floor,
                hero.movement
            );
        }
    }
    let hero = session
        .world()
        .actors
        .find_any_variant(1)
        .and_then(|id| session.world().actors.get(id))
        .ok_or_else(|| io::Error::other("missing settled hero"))?;
    eprintln!(
        "MOVEMENT524 complete route={route:?} maps={maps:?} left_preload={left_preload_seen} route_script={route_script_seen} confirmed_at={confirmed_at:?} door_denied={door_denied} maximum_run_ms={:.2}",
        maximum_run.as_secs_f64() * 1000.0
    );
    assert!(moved, "actual pad movement near StandPos2 must run");
    if route == Route::LeftExit20 {
        assert!(left_preload_seen, "must cross authored raw120 preload band");
        assert!(
            route_script_seen,
            "exit20 must admit native script{expected_left_script}"
        );
        assert!(
            confirmed_at.is_some(),
            "must answer the live door Circle decision"
        );
        // Script102's native list0 arm clears99 at0490, opens802/10, and
        // returns to the door cleanup. This is an authored denial, not travel.
        if schedule_list == 0 {
            assert!(
                door_denied,
                "list0 must take script102's authored denial arm"
            );
            assert_eq!(maps, [524], "a denied door must keep map524");
        } else {
            assert!(
                maps.contains(&536) || door_denied,
                "door must reach its authored destination or denial: maps={maps:?}"
            );
        }
    }
    if route == Route::ConditionalExit2 {
        assert!(
            route_script_seen,
            "config flag210 must admit map524/script113"
        );
        // External 506/11 reaches map524/script101's Command30 move through
        // abstraction stand1009. The invoked script inherits local event value9
        // as 2, so the authored target is StandPos2 [1338,-461,6221]. A missing
        // abstraction resolver instead armed a 1,622-frame walk to the origin
        // and the old fixture returned success while that move and flag0 lived.
        assert!(
            (hero.placement.position.x - 1338.0).abs() < 20.0
                && (hero.placement.position.z - 6221.0).abs() < 20.0,
            "conditional route must finish at authored StandPos2, not walk toward the origin: {:?}",
            hero.placement.position
        );
        assert!(
            hero.movement.position_rate().is_none(),
            "authored StandPos2 move must complete: {:?}",
            hero.movement.position_rate()
        );
    }
    if route == Route::LeftApproachStand2 {
        assert!(
            departed_left,
            "must first reach the authored screen-left side"
        );
        assert!(
            outbound_raw120 && inbound_raw120,
            "must cross raw exit120 in both directions: outbound={outbound_raw120} inbound={inbound_raw120}"
        );
        assert!(
            returned_to_stand2,
            "must approach authored StandPos2 from screen-left: {:?}",
            hero.placement.position
        );
        assert_eq!(maps, [524], "the reverse approach must remain in map524");
    }
    assert!(
        !session.interpreter().flags.get(0),
        "script still owns player after probe"
    );
    assert!(
        !session.interpreter().flags.get(99),
        "transition still owns player after probe"
    );
    assert!(
        hero.anim.running().is_some_and(|clip| {
            clip.index % 30 == 1
                && hero
                    .animation_sets
                    .get(usize::from(clip.slot))
                    .copied()
                    .flatten()
                    .is_some_and(|set| set >> 10 == 1)
        }),
        "neutral player must settle to field idle: {:?}",
        hero.anim.running()
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; bounded StandPos2 movement and idle probe"]
fn real_native_map524_stand2_movement_and_idle() -> io::Result<()> {
    watched_probe(Route::WallExit2)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; targeted left exit and conditional exit probes"]
fn real_native_map524_left_and_conditional_exits() -> io::Result<()> {
    watched_probe(Route::LeftExit20)?;
    watched_probe(Route::ConditionalExit2)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; screen-left reverse approach to StandPos2"]
fn real_native_map524_left_approach_to_stand2() -> io::Result<()> {
    watched_probe(Route::LeftApproachStand2)
}

fn watched_probe(route: Route) -> io::Result<()> {
    // Keep the watchdog outside the session thread: a single blocked Run
    // otherwise defeats a tick-count limit. A timeout returns an actionable
    // last-tick failure even if that worker cannot finish.
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe(&send, route)))
            .unwrap_or_else(|payload| {
                let reason = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| {
                        payload
                            .downcast_ref::<&str>()
                            .map(|text| (*text).to_owned())
                    })
                    .unwrap_or_else(|| "non-string panic payload".to_owned());
                Err(io::Error::other(format!(
                    "movement probe {route:?} assertion/panic: {reason}"
                )))
            });
        let _ = send.send(Progress::Done(result));
    });
    let mut timeout = Duration::from_secs(60);
    let mut last_tick = None;
    loop {
        match receive.recv_timeout(timeout) {
            Ok(Progress::Ready) => timeout = Duration::from_secs(10),
            Ok(Progress::Tick(tick)) => last_tick = Some(tick),
            Ok(Progress::Done(result)) => {
                worker
                    .join()
                    .map_err(|_| io::Error::other("movement probe worker panicked"))?;
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::other(format!(
                    "movement probe {route:?} timed out waiting for Run progress at tick {last_tick:?}"
                )));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(format!(
                    "movement probe {route:?} worker disconnected at tick {last_tick:?}; join={:?}",
                    worker
                        .join()
                        .map_err(|_| "worker panicked before reporting")
                )));
            }
        }
    }
}
