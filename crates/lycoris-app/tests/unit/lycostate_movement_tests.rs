//! Actual-USA-source turning, root-travel gate and neutral-input acceptance.
//! Research exports use the ordinary app seed codec and strict replay digest.
use super::*;
use crate::playback::start_session;
use lycoris_core::Tick;
use lycoris_engine::{
    actors::Actor, field_control::camera_base_yaw, game_state::ReturnLocation,
    movement::CharacterRotate, placement::Posture, session::PlaybackSession,
};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

const POSITION: [f32; 4] = [1338.0, -461.0, 6221.0, 1.0];
// Euler publication reconstructs the native retained quaternion. Do not turn
// rounding at the strict RCAD comparison into a stronger movement restriction.
const ANGLE_MARGIN: f32 = 0.0001;
const TRAVEL_TOLERANCE: f32 = 0.005;

fn hero(session: &PlaybackSession) -> io::Result<&Actor> {
    session
        .world()
        .actors
        .find_any_variant(1)
        .and_then(|id| session.world().actors.get(id))
        .ok_or_else(|| invalid("movement source fixture lost Jack"))
}

fn yaw_distance(a: f32, b: f32) -> f32 {
    ((a - b + PI).rem_euclid(TAU) - PI).abs()
}

fn facing_gap(current: Posture, target: Posture) -> f32 {
    let forward = |posture: Posture| {
        let rows = lycoris_engine::dynamics::root_matrix(
            [posture.pitch, posture.yaw, posture.roll],
            [0.0; 3],
        );
        [rows[0][2], rows[1][2], rows[2][2]]
    };
    let a = forward(current);
    let b = forward(target);
    (a[2] * b[2] + (a[0] * b[0] + a[1] * b[1]))
        .clamp(-1.0, 1.0)
        .acos()
}

fn horizontal_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

fn observation(session: &PlaybackSession) -> io::Result<Value> {
    let actor = hero(session)?;
    let posture = |value: Posture| [value.pitch, value.yaw, value.roll];
    Ok(serde_json::json!({
        "tick": session.tick().0,
        "map": session.world().map.displayed,
        "position": actor.placement.position.as_array(),
        "position_bits": actor.placement.position.as_array().map(f32::to_bits),
        "posture": posture(actor.placement.posture),
        "posture_bits": actor.placement.posture.bits(),
        "rotate_current": posture(actor.rotate.current),
        "rotate_target": posture(actor.rotate.target),
        "post_rotation_facing_gap": facing_gap(actor.rotate.current, actor.rotate.target),
        "movement_angle_limit": actor.movement_angle_limit,
        "default_rotation_speed": actor.default_rotation_speed,
        "animation": actor.anim.running().map(|clip| clip.index),
        "animation_counter": actor.anim.counter(),
        "animation_rate": actor.anim.map_animation_rate(),
        "field_motion": actor.animation.field_lasting.map(|state| state.resolution.motion),
        "field_group": actor.animation.field_lasting.map(|state| state.resolution.group),
        "root_delta": actor.animation.root_delta,
        "land_exit": (actor.floor.land_normal >> 16) & 255,
        "flag0": session.interpreter().flags.get(0),
        "flag99": session.interpreter().flags.get(99),
    }))
}

fn source_request(source: PathBuf) -> io::Result<PlayRequest> {
    let (assets, build, _) = SourceAssets::open(&source)?;
    assert_eq!(build, GameBuild::Usa);
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(
        report.finished,
        "native 800/2 must finish before the fixture"
    );
    let ready = seed.ready_mut().ok_or_else(|| invalid("R2 seed absent"))?;
    // Same authored map524 slot5 RLF2 StandPos2 as movement_boundary_tests.
    // Only the initial location is selected. All later changes are pad input.
    let location = ReturnLocation {
        map: 524,
        position: [1338, -461, 6221],
    };
    let posture = [0.0, PI, 0.0, 0.0];
    ready.entry.active_map = Some(524);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = POSITION.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(POSITION);
    ready.state.config.set_hero_posture(posture);
    let world_clock_start_ticks = ready.state.config.world_clock().counters[0];
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path: source,
        file: 524,
        script: 0,
        mode: 3,
        seed: 17,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(524),
        session_seed: Some(seed),
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: Some(-1),
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

struct Probe {
    session: PlaybackSession,
    pad: Ps2PadState,
    trace: File,
    blocked_runs: usize,
    moving_runs: usize,
}

impl Probe {
    fn step(&mut self, phase: &str, yaw: Option<f32>, radius: f32) -> io::Result<()> {
        let before = hero(&self.session)?.placement;
        let mut sticks = [128; 4];
        if let Some(yaw) = yaw {
            let camera = self.session.world().camera;
            let base = camera_base_yaw(
                camera.target.x - camera.position.x,
                camera.target.z - camera.position.z,
            );
            let angle = yaw - base + FRAC_PI_2;
            let encode = |value: f32| {
                if value.abs() < 0.5 {
                    128
                } else {
                    (128.0 + value.signum() * (32.0 + value.abs()))
                        .round()
                        .clamp(0.0, 255.0) as u8
                }
            };
            sticks[0] = encode(radius * angle.cos());
            sticks[1] = encode(radius * angle.sin());
        }
        self.pad.sample(true, 0, sticks, [0; 12]);
        self.session.set_pad_state(self.pad);
        self.session.run()?;
        let actor = hero(&self.session)?;
        let position = actor.placement.position.as_array();
        let travel = horizontal_distance(before.position.as_array(), position);
        let gap = facing_gap(actor.rotate.current, actor.rotate.target);
        let warmup = phase == "initial-idle";
        let limit = actor.movement_angle_limit;
        if !warmup {
            assert!(limit.is_some(), "actual Jack RCAD+0x10 did not load");
        }
        let blocked = limit.is_some_and(|limit| gap >= limit + ANGLE_MARGIN);
        let row = serde_json::json!({
            "phase": phase,
            "requested_world_yaw": yaw,
            "requested_radius": radius,
            "sticks": sticks,
            "native_stick_position": self.pad.native_stick_position(),
            "horizontal_travel": travel,
            "facing_change": yaw_distance(before.posture.yaw, actor.placement.posture.yaw),
            "clearly_above_movement_limit": blocked,
            "observed": observation(&self.session)?,
        });
        serde_json::to_writer(&mut self.trace, &row).map_err(io::Error::other)?;
        self.trace.write_all(b"\n")?;
        self.trace.flush()?;
        assert_eq!(self.session.world().map.displayed, Some(524), "{row}");
        if !warmup {
            assert!(self.session.world().map.transition.is_none(), "{row}");
            assert!(!self.session.interpreter().flags.get(0), "{row}");
            assert!(!self.session.interpreter().flags.get(99), "{row}");
        }
        assert!(
            horizontal_distance(position, [POSITION[0], POSITION[1], POSITION[2]]) < 80.0,
            "bounded turn fixture left its local stand area: {row}"
        );
        if blocked {
            self.blocked_runs += 1;
            assert!(
                travel <= TRAVEL_TOLERANCE,
                "post-rotation gap above the actual RCAD limit must suppress horizontal travel: {row}"
            );
        }
        self.moving_runs += usize::from(travel > TRAVEL_TOLERANCE);
        Ok(())
    }
}

struct Capture {
    label: &'static str,
    state: LycoState,
    observed: Value,
    rotate: CharacterRotate,
}

fn capture(
    request: &PlayRequest,
    session: &PlaybackSession,
    label: &'static str,
) -> io::Result<Capture> {
    assert!(!session.world().movie.state().state_4c);
    assert!(session.world().dissolve_frame.is_none());
    let media = serde_json::json!({
        "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
        "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
        "widescreen": request.widescreen,
        "media": { "movie": null, "dissolve": null, "audio_holds": [] },
    });
    Ok(Capture {
        label,
        state: LycoState::capture(request, session.export_replay_transcript(), media)?,
        observed: observation(session)?,
        rotate: hero(session)?.rotate.clone(),
    })
}

fn assert_capture(session: &PlaybackSession, capture: &Capture) -> io::Result<()> {
    assert_eq!(session.tick().0, capture.state.saved_tick());
    assert_eq!(session.last_digest(), capture.state.saved_digest());
    assert_eq!(observation(session)?, capture.observed, "{}", capture.label);
    // Compare all persistent quaternion, ramp and timed-controller state too,
    // including private fields covered by CharacterRotate's PartialEq.
    assert_eq!(hero(session)?.rotate, capture.rotate, "{}", capture.label);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH original USA source and LYCORIS_MOVEMENT_OUT output directory"]
fn source_map524_turn_gate_and_neutral_stop_restore() -> io::Result<()> {
    let worker = std::thread::Builder::new()
        .name("native-movement-source-acceptance".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(run_source_acceptance)?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn run_source_acceptance() -> io::Result<()> {
    let source = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| invalid("LYCORIS_GAME_PATH original USA source is required"))?,
    );
    let output = std::env::var_os("LYCORIS_MOVEMENT_OUT")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("LYCORIS_MOVEMENT_OUT output directory is required"))?;
    fs::create_dir_all(&output)?;
    let request = source_request(source.clone())?;
    let (session, _) = start_session(&request, || false)?;
    let mut probe = Probe {
        session,
        pad: Ps2PadState::default(),
        trace: File::create(output.join("movement-trace.jsonl"))?,
        blocked_runs: 0,
        moving_runs: 0,
    };
    for _ in 0..118 {
        probe.step("initial-idle", None, 0.0)?;
    }
    let actor = hero(&probe.session)?;
    let limit = actor.movement_angle_limit.unwrap();
    let default_speed = actor
        .default_rotation_speed
        .ok_or_else(|| invalid("actual Jack RCAD+0x0C did not load"))?;
    assert!(limit > 0.0 && limit < PI && limit.is_finite());
    assert!(default_speed > 0.0 && default_speed.is_finite());
    assert!(yaw_distance(actor.placement.posture.yaw, PI) < 0.00001);
    let initial_yaw = actor.placement.posture.yaw;
    let opposite_yaw = initial_yaw + PI;
    eprintln!(
        "MOVEMENT_SOURCE RCAD movement_limit={limit} bits={:#010x} default_speed={default_speed} bits={:#010x}",
        limit.to_bits(),
        default_speed.to_bits()
    );

    // Turn across the ordinary tick120 checkpoint, release well before arrival.
    for _ in 0..2 {
        probe.step("turn-180", Some(opposite_yaw), 90.0)?;
    }
    let actor = hero(&probe.session)?;
    assert!(facing_gap(actor.rotate.current, actor.rotate.target) > limit + ANGLE_MARGIN);
    assert!(yaw_distance(actor.placement.posture.yaw, initial_yaw) > 0.01);
    let interrupted_yaw = actor.placement.posture.yaw;
    let mut captures = vec![capture(&request, &probe.session, "turn-180")?];
    let checkpoint = probe
        .session
        .checkpoints()
        .nearest_at_or_before(120)
        .ok_or_else(|| invalid("tick120 checkpoint absent"))?;
    assert_eq!(checkpoint.tick, 120);
    let checkpoint_actor = checkpoint
        .world
        .actors
        .find_any_variant(1)
        .and_then(|id| checkpoint.world.actors.get(id))
        .ok_or_else(|| invalid("turn checkpoint lost Jack"))?;
    assert_eq!(checkpoint_actor.rotate, captures[0].rotate);
    assert_eq!(checkpoint.digest, captures[0].state.saved_digest());
    for _ in 0..12 {
        probe.step("neutral-before-arrival", None, 0.0)?;
        assert!(
            yaw_distance(hero(&probe.session)?.placement.posture.yaw, interrupted_yaw) < 0.00001,
            "neutral input must freeze the interrupted facing: {}",
            observation(&probe.session)?
        );
    }
    captures.push(capture(
        &request,
        &probe.session,
        "neutral-interrupted-turn",
    )?);

    let resumed_start = hero(&probe.session)?.placement.position.as_array();
    let mut resumed = false;
    for _ in 0..90 {
        probe.step("resume-180-until-travel", Some(opposite_yaw), 90.0)?;
        let actor = hero(&probe.session)?;
        if horizontal_distance(resumed_start, actor.placement.position.as_array()) >= 12.0 {
            assert!(facing_gap(actor.rotate.current, actor.rotate.target) < limit + ANGLE_MARGIN);
            resumed = true;
            break;
        }
    }
    assert!(
        resumed,
        "held native pad direction must eventually permit root travel"
    );

    let quarter_yaw = hero(&probe.session)?.placement.posture.yaw + FRAC_PI_2;
    let slight_start = hero(&probe.session)?.placement.position.as_array();
    probe.step("turn-90-slight-stick", Some(quarter_yaw), 32.0)?;
    let actor = hero(&probe.session)?;
    assert!(facing_gap(actor.rotate.current, actor.rotate.target) > limit + ANGLE_MARGIN);
    assert_eq!(
        actor
            .animation
            .field_lasting
            .map(|state| state.resolution.group),
        Some(0)
    );
    assert_eq!(
        actor
            .animation
            .field_lasting
            .map(|state| state.resolution.motion),
        Some(2)
    );
    captures.push(capture(&request, &probe.session, "turn-90-slight-walk")?);
    let mut slight_walk = false;
    for _ in 0..60 {
        probe.step("slight-analog-walk", Some(quarter_yaw), 32.0)?;
        let actor = hero(&probe.session)?;
        if horizontal_distance(slight_start, actor.placement.position.as_array()) >= 8.0 {
            assert_eq!(
                actor
                    .animation
                    .field_lasting
                    .map(|state| state.resolution.group),
                Some(0)
            );
            slight_walk = true;
            break;
        }
    }
    assert!(
        slight_walk,
        "a slight processed analog input must produce native walking"
    );
    let stopped_yaw = hero(&probe.session)?.placement.posture.yaw;
    let mut settled_position = None;
    for index in 0..40 {
        probe.step("final-idle", None, 0.0)?;
        let actor = hero(&probe.session)?;
        assert!(yaw_distance(actor.placement.posture.yaw, stopped_yaw) < 0.00001);
        if index == 24 {
            settled_position = Some(actor.placement.position.as_array());
        }
    }
    let actor = hero(&probe.session)?;
    assert!(
        horizontal_distance(
            settled_position.unwrap(),
            actor.placement.position.as_array()
        ) < TRAVEL_TOLERANCE
    );
    assert!(
        actor
            .anim
            .running()
            .is_some_and(|clip| clip.index % 30 == 1)
    );
    assert!(probe.blocked_runs >= 3);
    assert!(probe.moving_runs > 0);
    captures.push(capture(&request, &probe.session, "final-idle")?);
    let final_tick = probe.session.tick().0;
    let blocked_runs = probe.blocked_runs;
    let moving_runs = probe.moving_runs;

    let mut seek_receipts = Vec::new();
    for index in [0usize, 2, 1, 3] {
        let capture = &captures[index];
        let report = probe
            .session
            .seek(Tick(capture.state.saved_tick()), |_| false)?;
        assert_capture(&probe.session, capture)?;
        seek_receipts.push(serde_json::json!({
            "label": capture.label, "target_tick": report.target.0,
            "from_checkpoint": report.from.0, "replayed_runs": report.replayed,
            "digest": report.digest,
        }));
    }
    drop(probe);

    let verified_output = output.join("verified-app-states");
    fs::create_dir_all(&verified_output)?;
    let game_exe = std::env::var_os("LYCORIS_FIELD_STATE_EXE").map(PathBuf::from);
    let game_hash = game_exe
        .as_deref()
        .map(|path| fs::read(path).map(|bytes| Sha256::digest_hex(&bytes)))
        .transpose()?;
    let mut exported = Vec::new();
    for capture in &captures {
        let verified_path = verified_output.join(format!("{}.lycostate", capture.label));
        LycoState::write(&verified_path, &capture.state)?;
        let verified = LycoState::read(&verified_path)?;
        let (restored_request, _) = verified.restore_request(Some(&source))?;
        let (mut restored, _) = start_session(&restored_request, || false)?;
        restored.install_replay_transcript(verified.transcript()?)?;
        while restored.tick().0 < verified.saved_tick() {
            restored.replay_transcript_step()?;
        }
        assert_capture(&restored, capture)?;
        let research_path = if let Some(hash) = game_hash.as_deref() {
            let path = output.join(format!("{}.lycostate", capture.label));
            super::field_fixture::write_game_research_copy(
                &verified_path,
                &path,
                &format!("{}:{hash}", env!("CARGO_PKG_VERSION")),
            )?;
            Some(path)
        } else {
            None
        };
        exported.push(serde_json::json!({
            "label": capture.label, "tick": verified.saved_tick(),
            "saved_digest": verified.saved_digest(), "verified_app_output": verified_path,
            "game_research_output": research_path,
            "strict_production_write_read_restore_and_replay_verified": true,
            "complete_rotation_state_equality_verified": true,
            "observed": capture.observed,
        }));
        eprintln!(
            "MOVEMENT_SOURCE verified {} tick={}",
            capture.label,
            verified.saved_tick()
        );
    }
    let receipt = serde_json::json!({
        "source": source,
        "seed": "actual debug_r2_executed 800/2; authored map524 StandPos2 and yaw PI",
        "initial_position": POSITION,
        "actual_jack_rcad": {
            "movement_angle_limit": limit, "movement_angle_limit_bits": limit.to_bits(),
            "default_rotation_speed": default_speed,
            "default_rotation_speed_bits": default_speed.to_bits(),
        },
        "posture_measurement_margin_radians": ANGLE_MARGIN,
        "blocked_runs_checked": blocked_runs, "moving_runs": moving_runs,
        "final_tick": final_tick, "trace": output.join("movement-trace.jsonl"),
        "retained_turn_checkpoint": 120, "seek_checks": seek_receipts,
        "game_executable": game_exe, "game_executable_sha256": game_hash,
        "research_adaptation": "optional application_build only; gzip and SHA256 regenerated in a separate test-only copy",
        "states": exported,
    });
    fs::write(
        output.join("movement-acceptance.json"),
        serde_json::to_vec_pretty(&receipt).map_err(io::Error::other)?,
    )?;
    eprintln!(
        "MOVEMENT_SOURCE passed tick={final_tick} blocked_runs={blocked_runs} output={}",
        output.display()
    );
    Ok(())
}
