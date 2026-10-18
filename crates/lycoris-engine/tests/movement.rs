use lycoris_engine::movement::{
    self, AutoRate, CharacterMove, CrossSegment, Diagnostics, EzMotionRequest, FloorFollow,
    FloorInput, GroundHit, GroundQuery, MoveStartSource, MovementDiagnostic, TickInput, move_flags,
};
use lycoris_engine::placement::Posture;
use std::io;
use std::path::PathBuf;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn close(actual: f32, expected: f32, tolerance: f32) -> bool {
    (actual - expected).abs() <= tolerance
}

fn require(condition: bool, message: &str) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid(message))
    }
}

fn require_close(actual: f32, expected: f32, tolerance: f32, what: &str) -> io::Result<()> {
    if close(actual, expected, tolerance) {
        Ok(())
    } else {
        Err(invalid(&format!(
            "{what}: expected {expected}, found {actual}"
        )))
    }
}

fn base_input() -> TickInput {
    TickInput {
        sync_count: 1.0,
        position: [0.0; 3],
        posture_yaw: 0.0,
        root_delta: [0.0; 3],
        collision_attribute: 0,
        idle_request: Some(11),
        motion_switch_present: true,
    }
}

/// Build a one-point buffer taking its step from the point's own speed.
fn point_speed_walk(
    target: [f32; 3],
    speed_thousandths: u16,
    radius: u8,
) -> io::Result<CharacterMove> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, (move_flags::DROP_Y | move_flags::POINT_SPEED) as u8)?;
    moving.set_point_data(
        0,
        Some(target),
        radius,
        0,
        f32::from(speed_thousandths) / movement::SPEED_SCALE,
        0,
    )?;
    Ok(moving)
}

// ---------------------------------------------------------------------------
// The point record and its command mapping
// ---------------------------------------------------------------------------

#[test]
fn command_28_maps_its_operand_words_onto_point_records() -> io::Result<()> {
    // x = -364, y = 0, z = 307; no stand code; speed 1000; radius 32; motion 3.
    let operands = [
        // word 0: x in the low halfword, y = 0 in the high one.
        -364i16 as u16 as u32,
        307u32,
        (u32::from(0x0320u16) << 16) | 1000,
    ];
    let request = movement::decode_point_buffer(0x03, 3, &operands)?;
    require(request.flags == 1, "0x28 argument 0x03 gives flag nibble 1")?;
    let point = *request
        .points
        .first()
        .ok_or_else(|| invalid("one point decoded"))?;
    require(
        point.x == -364 && point.y == 0 && point.z == 307,
        "position",
    )?;
    require(!point.stand_code, "no stand code")?;
    require(point.speed == 1000, "speed halfword")?;
    require(point.radius == 0x20, "arrival radius 32")?;
    require(point.motion == 3, "motion request 3")?;
    require(point.point_type == 0, "point type 0")?;

    // A header that sizes more points than the operand slice carries is
    // refused rather than read past.
    require(
        movement::decode_point_buffer(0x03, 6, &operands).is_err(),
        "a short operand slice is refused",
    )?;
    Ok(())
}

#[test]
fn move_control_and_pause_arguments_decode() -> io::Result<()> {
    let request = movement::decode_move_control(0x00, &[0x0000_0000])?;
    require(request.mode == 0, "mode 0")?;
    match request.source {
        Some(MoveStartSource::Literal { percent, flags }) => {
            require(percent == 0.0 && flags == 0, "MoveStart(0, 0.0)")?;
        }
        other => {
            return Err(invalid(&format!(
                "expected the literal arm, found {other:?}"
            )));
        }
    }
    // `w >> 16 == 2` is not below 1.0, so the teleport flag arms.
    match movement::decode_move_control(0x00, &[0x0002_0000])?.source {
        Some(MoveStartSource::Literal { percent, flags }) => {
            require(percent == 2.0 && flags == 0x100, "the 0x100 teleport arm")?;
        }
        other => {
            return Err(invalid(&format!(
                "expected the literal arm, found {other:?}"
            )));
        }
    }
    require(
        movement::decode_move_control(0x50, &[0])?.mode == 5,
        "mode nibble",
    )?;
    require(movement::decode_move_pause(0x05) == 2, "0x29 arg 5 cancels")?;
    require(movement::decode_move_pause(0x03) == 1, "0x29 arg 3 pauses")?;
    require(movement::decode_move_pause(0x01) == 0, "0x29 arg 1 resumes")?;
    Ok(())
}

#[test]
fn move_start_distinguishes_the_running_and_idle_animation_arms() -> io::Result<()> {
    let mut running = CharacterMove::new();
    running.alloc_buffer(1, 0)?;
    running.set_point_data(0, Some([0.0, 0.0, 100.0]), 32, 2, 1.0, 0)?;
    let outcome = running.move_start_with_running_word(0, 0.0, &base_input(), 10);
    require(
        outcome.result == 0,
        "the running-controller start is accepted",
    )?;
    require(
        outcome.stop_running_animation,
        "a nonzero low-24-bit motion requests StopAnimation",
    )?;
    require(
        outcome.motion
            == Some(EzMotionRequest {
                request: 2,
                play_speed: 1.0,
                flags: 6,
            }),
        "the stopped-running arm preserves mflags 6",
    )?;

    let mut idle = CharacterMove::new();
    idle.alloc_buffer(1, 0)?;
    idle.set_point_data(0, Some([0.0, 0.0, 100.0]), 32, 2, 1.0, 0)?;
    let outcome = idle.move_start_with_running_word(0, 0.0, &base_input(), 0x0700_0000);
    require(outcome.result == 0, "the idle-controller start is accepted")?;
    require(
        !outcome.stop_running_animation,
        "a slot byte with a zero low-24-bit index is still idle",
    )?;
    require(
        outcome.motion
            == Some(EzMotionRequest {
                request: 2,
                play_speed: 1.0,
                flags: 7,
            }),
        "the nothing-running arm sets request bit 0",
    )?;

    let mut no_point_motion = CharacterMove::new();
    no_point_motion.alloc_buffer(1, 0)?;
    no_point_motion.set_point_data(0, Some([0.0, 0.0, 100.0]), 32, 0, 1.0, 0)?;
    let outcome = no_point_motion.move_start_with_running_word(0, 0.0, &base_input(), 10);
    require(
        !outcome.stop_running_animation && outcome.motion.is_none(),
        "point motion zero skips both StopAnimation and the Ez request",
    )?;
    Ok(())
}

#[test]
fn leg_lengths_drop_y_and_truncate() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(3, move_flags::DROP_Y as u8)?;
    moving.set_point_data(0, Some([0.0, 0.0, 0.0]), 32, 3, 1.0, 0)?;
    moving.set_point_data(1, Some([0.0, -50.0, 100.0]), 32, 3, 1.0, 0)?;
    moving.set_point_data(2, Some([63.0, -50.0, 230.0]), 32, 3, 1.0, 0)?;
    let legs: Vec<u16> = moving.points().iter().map(|point| point.leg).collect();
    // |(0,100)| = 100 exactly; |(63,130)| = 144.4645..., truncated.
    require(legs == vec![0, 100, 144], "XZ legs, truncated")?;
    require_close(moving.total_distance(), 244.0, 0.0, "total")?;

    let mut deep = CharacterMove::new();
    deep.alloc_buffer(2, 0)?;
    deep.set_point_data(0, Some([0.0, 0.0, 0.0]), 32, 3, 1.0, 0)?;
    deep.set_point_data(1, Some([0.0, -50.0, 100.0]), 32, 3, 1.0, 0)?;
    // sqrt(50^2 + 100^2) = 111.803...
    require(
        deep.points().get(1).map(|point| point.leg) == Some(111),
        "with bit 0 clear the leg keeps Y",
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The turn
// ---------------------------------------------------------------------------

#[test]
fn calc_rotate_unwraps_and_picks_its_duration() -> io::Result<()> {
    // A target 90 degrees to the left of +Z, reached from the origin.
    let mut quarter = CharacterMove::new();
    quarter.alloc_buffer(1, 0)?;
    quarter.set_point_data(0, Some([100.0, 0.0, 0.0]), 32, 0, 1.0, 0)?;
    let mut input = base_input();
    let outcome = quarter.move_start(0, 0.0, &input);
    require(outcome.result == 0, "MoveStart accepted")?;
    let rate = quarter.facing().ok_or_else(|| invalid("a facing rate"))?;
    // LookAt yaw for (+100, 0, 0) is atan2(100, 0) = pi/2, already positive.
    require_close(
        rate.value(),
        0.0,
        1e-6,
        "the ramp starts at the posture yaw",
    )?;
    // Root motion is zero, so the six-frame arm is taken; the ramp reaches its
    // target on frame 6 and holds.
    let mut stepped = rate;
    for _ in 0..6 {
        require(stepped.run(1.0), "the six-frame ramp keeps running")?;
    }
    require_close(
        stepped.value(),
        std::f32::consts::FRAC_PI_2,
        1e-6,
        "the ramp lands on the bearing",
    )?;

    // The unwrap: a bearing of 6.0 rad from a posture of 0.1 rad is 5.9 rad
    // apart, so `current <= pi` sends the target *down* by 2*pi.
    let mut behind = CharacterMove::new();
    behind.alloc_buffer(1, 0)?;
    let (sin_yaw, cos_yaw) = movement::sin_cos(6.0);
    behind.set_point_data(
        0,
        Some([(100.0 * sin_yaw).round(), 0.0, (100.0 * cos_yaw).round()]),
        32,
        0,
        1.0,
        0,
    )?;
    input.posture_yaw = 0.1;
    behind.move_start(0, 0.0, &input);
    let rate = behind.facing().ok_or_else(|| invalid("a facing rate"))?;
    let mut settled = rate;
    for _ in 0..8 {
        settled.run(1.0);
    }
    require(
        settled.value() < 0.0,
        "the unwrapped target is negative, i.e. the short way round",
    )?;
    require_close(settled.value(), 6.0 - std::f32::consts::TAU, 0.01, "target")?;

    // The scaled arm: a 45 degree turn is 15 + 30*(pi/4)/pi = 22.5 frames at
    // walking speed, and 22.5 * (1/10) = 2.25 once the root motion passes
    // 5 units a frame.
    let mut diagonal = CharacterMove::new();
    diagonal.alloc_buffer(1, 0)?;
    diagonal.set_point_data(0, Some([100.0, 0.0, 100.0]), 32, 0, 1.0, 0)?;
    let mut slow = base_input();
    slow.root_delta = [0.0, 0.0, 3.0];
    diagonal.move_start(0, 0.0, &slow);
    let mut rate = diagonal.facing().ok_or_else(|| invalid("a facing rate"))?;
    for _ in 0..22 {
        require(rate.run(1.0), "22.5 frames of turn")?;
    }
    require_close(rate.time(), 22.0, 1e-6, "the ramp's own clock")?;

    let mut sampled = diagonal.facing().ok_or_else(|| invalid("a facing rate"))?;
    for _ in 0..11 {
        sampled.run(1.0);
    }
    let s = 11.0f32 / 22.5;
    require_close(
        sampled.value(),
        (s * s) * (3.0 - 2.0 * s) * std::f32::consts::FRAC_PI_4,
        1e-5,
        "the smoothstep of a 0 -> pi/4 ramp",
    )?;
    // And exactly half way along it is the plain average of the two keys.
    let mut half_way = AutoRate::set_param(0x100, 4.0, 0.0, 8.0);
    half_way.run(2.0);
    require_close(half_way.value(), 4.0, 1e-6, "smoothstep(0.5) = 0.5")?;

    let mut fast = base_input();
    fast.root_delta = [0.0, 0.0, 10.0];
    let mut hurried = CharacterMove::new();
    hurried.alloc_buffer(1, 0)?;
    hurried.set_point_data(0, Some([100.0, 0.0, 100.0]), 32, 0, 1.0, 0)?;
    hurried.move_start(0, 0.0, &fast);
    let mut rate = hurried.facing().ok_or_else(|| invalid("a facing rate"))?;
    require(rate.run(1.0), "frame 1 of 2.25")?;
    require(rate.run(1.0), "frame 2 of 2.25")?;
    require(rate.run(1.0), "frame 3 crosses 2.25 but not 2.35")?;
    require(!rate.run(1.0), "and frame 4 finds the ramp finished")?;
    require(
        hurried.last_root_speed() == 10.0,
        "[move+0x38] holds the root magnitude",
    )?;
    Ok(())
}

#[test]
fn a_sub_frame_turn_snaps_to_its_target() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, 0)?;
    moving.set_point_data(0, Some([100.0, 0.0, 100.0]), 32, 0, 1.0, 0)?;
    let mut input = base_input();
    input.root_delta = [0.0, 0.0, 200.0];
    moving.move_start(0, 0.0, &input);
    let rate = moving.facing().ok_or_else(|| invalid("a facing rate"))?;
    require_close(
        rate.value(),
        std::f32::consts::FRAC_PI_4,
        1e-6,
        "the ramp already reads the target at t = 0",
    )?;
    Ok(())
}

#[test]
fn a_walk_re_aims_from_the_heading_it_committed() -> io::Result<()> {
    let mut moving = point_speed_walk([400.0, 0.0, 400.0], 2000, 32)?;
    let mut input = base_input();
    moving.move_start(0, 0.0, &input);
    for _ in 0..32 {
        let previous_time = moving.facing().unwrap().time();
        let outcome = moving.run(&input);
        let committed = outcome.posture.unwrap()[1];
        let next = moving.facing().unwrap();
        if previous_time > 0.0 && next.time() == 0.0 {
            require_close(
                next.value(),
                committed,
                1e-6,
                "re-aim starts at the committed heading",
            )?;
            require(
                (next.value() - input.posture_yaw).abs() > 0.01,
                "the drawn posture must not replace the newly committed heading",
            )?;
            return Ok(());
        }
        input.position = outcome.world_position.unwrap();
        // The drawn posture can still lag behind this Run's steering request.
        input.posture_yaw += 0.2 * (committed - input.posture_yaw);
    }
    Err(invalid("the first steering curve never completed"))
}

// ---------------------------------------------------------------------------
// The straight walk and its arrival
// ---------------------------------------------------------------------------

#[test]
fn authored_point_speed_turns_and_arrives_with_stationary_animation() -> io::Result<()> {
    // A script can supply path speed without requesting a walking animation.
    // Its zero animation differ must not repeatedly restart the path's turn.
    let target = [88.0, 0.0, 80.0];
    for speed in [2000, 7000, 12000] {
        for sync in [0.5, 1.0, 2.0] {
            let mut moving = point_speed_walk(target, speed, 32)?;
            let mut input = base_input();
            input.sync_count = sync;
            input.posture_yaw = std::f32::consts::FRAC_PI_2;
            moving.move_start(0, 0.0, &input);
            for _ in 0..160 {
                let outcome = moving.run(&input);
                assert!(
                    outcome.motion.is_none(),
                    "authored motion0 retains the animation"
                );
                if let Some(position) = outcome.world_position {
                    input.position = position;
                }
                if let Some(posture) = outcome.posture {
                    input.posture_yaw = posture[1];
                }
                if !moving.running() {
                    break;
                }
            }
            assert!(
                !moving.running(),
                "speed={speed} sync={sync}: path failed to arrive: {:?}",
                input.position
            );
            for lane in 0..3 {
                require_close(input.position[lane], target[lane], 1e-4, "path endpoint")?;
            }
        }
    }
    Ok(())
}

/// A whole one-leg walk, hand-derived: two units a frame down `+Z` to a point
/// 100 units away with a 32-unit arrival radius.
#[test]
fn a_straight_walk_steps_arrives_and_hands_off() -> io::Result<()> {
    let mut moving = point_speed_walk([0.0, 0.0, 100.0], 2000, 32)?;
    let mut input = base_input();
    let start = moving.move_start(0, 0.0, &input);
    require(start.result == 0, "MoveStart accepted")?;
    require(start.motion.is_none(), "motion id 0 asks for no clip")?;
    require(moving.state() == 1, "state 1")?;

    // Frame 1: remaining 100 > 32, so a full 2.0 step down +Z.
    let outcome = moving.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    require_close(world[2], 2.0, 1e-6, "the first step")?;
    require_close(world[0], 0.0, 1e-6, "no lateral drift")?;
    require_close(outcome.remaining, 100.0, 1e-4, "[move+0x28]")?;
    require(
        outcome.posture.is_some(),
        "the posture yaw is written every frame",
    )?;
    require(
        outcome
            .diagnostics
            .contains(MovementDiagnostic::TrigonometrySubstituted),
        "the sincos substitution is reported once",
    )?;
    input.position = world;

    // Frames 2..34 carry him to z = 68, where the remaining distance is
    // exactly the arrival radius and the walk hands over.
    let mut frames = 1;
    while moving.state() == 1 {
        let outcome = moving.run(&input);
        frames += 1;
        if let Some(world) = outcome.world_position {
            input.position = world;
        }
        require(frames < 200, "the walk terminates")?;
    }
    require(
        frames == 35,
        "arrival is tested before the step, on frame 35",
    )?;
    require_close(input.position[2], 68.0, 1e-4, "the arrival position")?;
    require(moving.state() == 2, "the transition re-armed the halfword")?;
    require(moving.index() == -1, "[move+0x1E] = -1")?;
    // frames = remaining / max(speed, 1.0) = 32 / 2.
    require_close(moving.transition_frames(), 16.0, 1e-4, "[move+0x2C]")?;

    let outcome = moving.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    require_close(world[2], 72.0, 1e-4, "68 + (2/16) * 32")?;
    input.position = world;
    while moving.state() == 2 {
        let outcome = moving.run(&input);
        if let Some(world) = outcome.world_position {
            input.position = world;
        }
        frames += 1;
        require(frames < 200, "the transition terminates")?;
    }
    require_close(input.position[2], 100.0, 1e-4, "it lands on the point")?;
    require(!moving.running(), "and the type-6 flag 0x002 wait releases")?;
    Ok(())
}

#[test]
fn arrival_is_inclusive_and_precedes_the_step() -> io::Result<()> {
    let input = base_input();
    let mut exact = point_speed_walk([0.0, 0.0, 32.0], 2000, 32)?;
    exact.move_start(0, 0.0, &input);
    exact.run(&input);
    require(exact.state() == 2, "32 <= 32 arrives on the first frame")?;

    let mut short = point_speed_walk([0.0, 0.0, 33.0], 2000, 32)?;
    short.move_start(0, 0.0, &input);
    let outcome = short.run(&input);
    require(short.state() == 1, "33 > 32 keeps walking")?;
    require_close(
        outcome
            .world_position
            .ok_or_else(|| invalid("a world position"))?[2],
        2.0,
        1e-6,
        "and takes a full step",
    )?;
    Ok(())
}

#[test]
fn a_slope_pitches_the_step_unless_the_floor_owns_y() -> io::Result<()> {
    // Y is down: the point is 50 units *above* the character.
    let mut sloped = point_speed_walk([0.0, -50.0, 100.0], 2000, 32)?;
    let mut input = base_input();
    sloped.move_start(0, 0.0, &input);
    let outcome = sloped.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    // pitch = atan2(50, 100); the step is 2 * (0, -sin p, cos p).
    let pitch = 50.0f32.atan2(100.0);
    require_close(world[1], -2.0 * pitch.sin(), 1e-5, "the step rises")?;
    require_close(world[2], 2.0 * pitch.cos(), 1e-5, "and shortens in Z")?;
    require_close(
        outcome.remaining,
        (50.0f32 * 50.0 + 100.0 * 100.0).sqrt(),
        1e-3,
        "the 3-D distance",
    )?;

    let mut flat = point_speed_walk([0.0, -50.0, 100.0], 2000, 32)?;
    input.collision_attribute = 2;
    flat.move_start(0, 0.0, &input);
    let outcome = flat.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    require_close(world[1], 0.0, 1e-6, "no Y in the step")?;
    require_close(world[2], 2.0, 1e-6, "the whole step is horizontal")?;
    require_close(outcome.remaining, 100.0, 1e-4, "the 2-D distance")?;
    Ok(())
}

#[test]
fn a_root_motion_walk_steps_by_the_published_differ() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, move_flags::DROP_Y as u8)?;
    moving.set_point_data(0, Some([0.0, 0.0, 400.0]), 32, 3, 1.2, 0)?;
    let mut input = base_input();
    input.root_delta = movement::published_root_delta([0.0, 0.0, 2.0], [0.0, 0.0, 0.333_333_3]);
    moving.move_start(0, 0.0, &input);
    let outcome = moving.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    require_close(world[2], 2.333_333_3, 1e-5, "the proxy delta plus the ramp")?;
    require(
        outcome.motion
            == Some(EzMotionRequest {
                request: 3,
                play_speed: 1.2,
                flags: 0x46,
            }),
        "PointMove re-issues the point's motion at speed/1000 with mflags|0x40",
    )?;
    require(!outcome.motion_data_arrival, "not the finish frame")?;
    Ok(())
}

#[test]
fn the_finish_frame_requests_the_idle_and_edits_the_switch_data() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, (move_flags::DROP_Y | move_flags::POINT_SPEED) as u8)?;
    moving.set_point_data(0, Some([0.0, 0.0, 10.0]), 32, 3, 2.0, 0)?;
    let input = base_input();
    moving.move_start(0, 0.0, &input);
    let outcome = moving.run(&input);
    require(
        outcome.motion
            == Some(EzMotionRequest {
                request: 11,
                play_speed: 1.0,
                flags: 0x44,
            }),
        "the idle request, rate 1.0, mflags 4 | 0x40",
    )?;
    require(outcome.motion_data_arrival, "the [msd+0xC4] edit is armed")?;

    let mut blind = CharacterMove::new();
    blind.alloc_buffer(1, (move_flags::DROP_Y | move_flags::POINT_SPEED) as u8)?;
    blind.set_point_data(0, Some([0.0, 0.0, 10.0]), 32, 3, 2.0, 0)?;
    let mut without = base_input();
    without.idle_request = None;
    blind.move_start(0, 0.0, &without);
    let outcome = blind.run(&without);
    require(
        outcome
            .diagnostics
            .contains(MovementDiagnostic::IdleRequestUnavailable),
        "a missing GetIdleRequestID is reported, not invented",
    )?;
    Ok(())
}

/// Native missing-buffer refusal and exhausted percentage-path endpoint.
#[test]
fn move_start_refuses_what_it_cannot_answer() -> io::Result<()> {
    let input = base_input();
    let mut empty = CharacterMove::new();
    let outcome = empty.move_start(0, 0.0, &input);
    require(outcome.result == -1, "error 0x18D returns -1")?;
    require(empty.state() == 0, "and leaves [move+0x14] alone")?;
    require(
        outcome
            .diagnostics
            .contains(MovementDiagnostic::MoveStartWithoutPoints),
        "reported",
    )?;

    let mut moving = point_speed_walk([0.0, 0.0, 100.0], 1000, 32)?;
    let outcome = moving.move_start(0, 40.0, &input);
    require(outcome.result == 0, "single-point seek reaches endpoint")?;
    require(
        moving.index() == -1 && moving.state() == 0,
        "endpoint leaves movement inactive",
    )?;
    require(
        outcome
            .teleport
            .is_some_and(|p| p.position == [0.0, 0.0, 100.0]),
        "endpoint position",
    )?;
    Ok(())
}

#[test]
fn only_the_cancel_releases_a_walk_wait() -> io::Result<()> {
    let input = base_input();
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, move_flags::POINT_SPEED as u8)?;
    moving.set_point_data(0, Some([0.0, 0.0, 400.0]), 32, 3, 1.0, 0)?;
    moving.move_start(0, 0.0, &input);

    let paused = moving.move_pause(1, &input);
    require(paused.result == 1, "pause returns the flag it set")?;
    require(moving.running(), "and the wait still holds")?;
    require(
        paused.motion
            == Some(EzMotionRequest {
                request: 11,
                play_speed: 1.0,
                flags: 4,
            }),
        "the pause switches to the idle at rate 1.0 with flags 4",
    )?;
    let outcome = moving.run(&input);
    require(
        outcome.world_position.is_none(),
        "flag bit 15 makes Run do nothing at all",
    )?;

    let resumed = moving.move_pause(0, &input);
    require(resumed.result == 0, "resume clears the flag")?;
    require(
        moving.run(&input).world_position.is_some(),
        "and steps again",
    )?;

    let cancelled = moving.move_pause(2, &input);
    require(cancelled.result == -1, "the cancel returns -1")?;
    require(!moving.running(), "and clears [move+0x14]")?;
    require(moving.index() == -1, "and the point index")?;
    require(cancelled.motion_data_arrival, "with the [msd+0xC4] edit")?;
    Ok(())
}

/// `Run` reports the four vector states it does not model.
#[test]
fn unmodelled_run_states_are_reported() -> io::Result<()> {
    let input = base_input();
    let mut moving = point_speed_walk([0.0, 0.0, 100.0], 1000, 32)?;
    moving.move_start(0, 0.0, &input);

    let request = movement::decode_move_control(0x50, &[0])?;
    require(request.mode == 5 && request.source.is_none(), "mode 5")?;
    require(
        movement::SUBMANAGER_ORDER
            .iter()
            .position(|(name, _, _)| *name == "chara move manager")
            < movement::SUBMANAGER_ORDER
                .iter()
                .position(|(name, _, _)| *name == "chr collision manager"),
        "movement runs before the floor follow",
    )?;
    require(
        movement::SUBMANAGER_ORDER
            .iter()
            .position(|(name, _, _)| *name == "chara option manager")
            < movement::SUBMANAGER_ORDER
                .iter()
                .position(|(name, _, _)| *name == "chr collision manager"),
        "and head-look runs between them",
    )?;
    let mut sorted = movement::SUBMANAGER_ORDER;
    sorted.sort_by_key(|(_, _, priority)| *priority);
    require(
        sorted == movement::SUBMANAGER_ORDER,
        "the table is ascending",
    )?;
    Ok(())
}

struct ScriptedGround {
    /// (accepted, height, payload) keyed by the X of the query.
    floor: Vec<([f32; 3], GroundHit)>,
    default: GroundHit,
    segment: Option<CrossSegment>,
    queries: Vec<[f32; 3]>,
}

impl GroundQuery for ScriptedGround {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        self.queries.push(point);
        Ok(self
            .floor
            .iter()
            .find(|(at, _)| close(at[0], point[0], 0.5) && close(at[2], point[2], 0.5))
            .map_or(self.default, |(_, hit)| *hit))
    }

    fn cross_line(
        &mut self,
        _group: u8,
        _from: [f32; 3],
        _to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        Ok(self.segment)
    }
}

fn hit(height: f32, payload: u32) -> GroundHit {
    GroundHit {
        height,
        accepted: true,
        payload,
        group: 0,
        land_event: 0,
        camera_payload: 0,
    }
}

fn miss() -> GroundHit {
    GroundHit {
        height: 0.0,
        accepted: false,
        payload: 0,
        group: 0,
        land_event: 0,
        camera_payload: 0,
    }
}

#[test]
fn cross_vector_takes_the_height_blocks_or_slides() -> io::Result<()> {
    // The common case: a floor at the destination, taken outright.
    let mut ground = ScriptedGround {
        floor: vec![([10.0, 0.0, 10.0], hit(90.0, 0))],
        default: miss(),
        segment: None,
        queries: Vec::new(),
    };
    let answer =
        movement::cross_vector(&mut ground, [0.0, 100.0, 0.0], [10.0, 100.0, 10.0], 0x100)?;
    require(answer.hit, "accepted")?;
    require_close(answer.out[1], 90.0, 0.0, "the destination's height")?;

    // Payload bit 7 set with the `flags>>8` bit 0 override still takes it.
    require(movement::take_height(0x80, 1), "bit 0 overrides")?;
    require(!movement::take_height(0x80, 0), "without it, no")?;
    require(
        movement::take_height(0x80, 2),
        "bit 1 with payload bit 6 clear",
    )?;
    require(!movement::take_height(0xC0, 2), "payload bit 6 refuses")?;

    // No floor at the destination and no slide permission: blocked, but still
    // grounded at the origin.
    let mut ground = ScriptedGround {
        floor: vec![([0.0, 0.0, 0.0], hit(100.0, 0))],
        default: miss(),
        segment: Some(CrossSegment {
            a: [5.0, 0.0, -5.0],
            b: [5.0, 0.0, 5.0],
            cross: [5.0, 0.0, 0.0],
        }),
        queries: Vec::new(),
    };
    let answer = movement::cross_vector(&mut ground, [0.0, 100.0, 0.0], [10.0, 100.0, 0.0], 0x100)?;
    require(!answer.hit, "blocked")?;
    require_close(answer.out[0], 0.0, 0.0, "held at the origin")?;
    require_close(answer.out[1], 100.0, 0.0, "and grounded there")?;

    // With the slide permission the same wall is head-on — the motion runs
    // along +X and the edge along +Z, a 90 degree arc inside the rejection
    // band — so it is still blocked.
    ground.queries.clear();
    let answer = movement::cross_vector(&mut ground, [0.0, 100.0, 0.0], [10.0, 100.0, 0.0], 0x500)?;
    require(
        !answer.hit,
        "a head-on wall blocks even with the slide armed",
    )?;
    require(
        answer
            .diagnostics
            .contains(MovementDiagnostic::SlideUnverified),
        "the slide arm reports itself",
    )?;

    // A shallow edge slides. The cross point is 5 units along, the leftover
    // distance is 5, and the slid point is grounded.
    let mut oblique = ScriptedGround {
        floor: vec![
            ([0.0, 0.0, 0.0], hit(100.0, 0)),
            // 5 units along `pi/4 + 0.15` from the crossing at (5, 0).
            ([7.962, 0.0, 4.028], hit(96.0, 0)),
        ],
        default: miss(),
        segment: Some(CrossSegment {
            a: [5.0, 0.0, 0.0],
            b: [10.0, 0.0, 5.0],
            cross: [5.0, 0.0, 0.0],
        }),
        queries: Vec::new(),
    };
    let answer =
        movement::cross_vector(&mut oblique, [0.0, 100.0, 0.0], [10.0, 100.0, 0.0], 0x500)?;
    // The edge runs at +45 degrees to the motion, outside the band, and the
    // bias adds 0.15 rad; the leftover 5 units go along that heading.
    let heading = std::f32::consts::FRAC_PI_4 + movement::SLIDE_BIAS;
    require(answer.hit, "the slide is accepted")?;
    require_close(answer.out[0], 5.0 + 5.0 * heading.cos(), 1e-3, "slid X")?;
    require_close(answer.out[2], 5.0 * heading.sin(), 1e-3, "slid Z")?;
    require_close(answer.out[1], 96.0, 0.0, "and takes the new floor")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The floor follow over a synthetic RLF2 landscape
// ---------------------------------------------------------------------------

/// A single-group RLF2 whose one quad is a ramp: Y 100 at `z = 0` falling to
/// Y 60 at `z = 200` over `0 <= x <= 200`. Y is down, so the character climbs
/// as Z grows.
fn synthetic_landscape() -> Vec<u8> {
    let vertices: [[f32; 4]; 4] = [
        [0.0, 100.0, 0.0, 1.0],
        [200.0, 100.0, 0.0, 1.0],
        [200.0, 60.0, 200.0, 1.0],
        [0.0, 60.0, 200.0, 1.0],
    ];
    let triangles: [[u16; 4]; 2] = [[0, 1, 2, 0], [0, 2, 3, 0]];
    let edges: [[u16; 2]; 2] = [[1, 2], [0, 3]];
    let group_bytes = 48 + triangles.len() * 12 + edges.len() * 4;
    let vertex_offset = 16 + group_bytes;

    let mut data = Vec::new();
    data.extend_from_slice(b"RLF2");
    data.push(1); // group count
    data.push(0);
    data.extend_from_slice(&(vertices.len() as u16).to_le_bytes());
    data.extend_from_slice(&(vertex_offset as u32).to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes()); // no stand table

    let mut header = vec![0u8; 48];
    header[0..2].copy_from_slice(&0u16.to_le_bytes()); // kind 0, enabled
    header[2] = 1; // id
    header[4..6].copy_from_slice(&(triangles.len() as u16).to_le_bytes());
    header[6..8].copy_from_slice(&(edges.len() as u16).to_le_bytes());
    for (lane, value) in [0.0f32, 0.0, 0.0].into_iter().enumerate() {
        header[8 + lane * 4..12 + lane * 4].copy_from_slice(&value.to_le_bytes());
    }
    // Bounds: min at +0x18, max at +0x24, both as x/y/z triples.
    for (offset, value) in [
        (0x18usize, -1.0f32),
        (0x1C, 0.0),
        (0x20, -1.0),
        (0x24, 201.0),
        (0x28, 0.0),
        (0x2C, 201.0),
    ] {
        header[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&header);
    for triangle in triangles {
        for index in triangle {
            data.extend_from_slice(&index.to_le_bytes());
        }
        data.extend_from_slice(&0u32.to_le_bytes()); // payload
    }
    for edge in edges {
        for index in edge {
            data.extend_from_slice(&index.to_le_bytes());
        }
    }
    for vertex in vertices {
        for lane in vertex {
            data.extend_from_slice(&lane.to_le_bytes());
        }
    }
    data
}

struct NoScene;

impl lycoris_assets::landscape::TerrainScene for NoScene {
    type ObjectId = ();
    fn attach(&mut self, _: usize, _: bool, _: f32) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no scene"))
    }
    fn flags(&self, _: ()) -> io::Result<u16> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no scene"))
    }
    fn world_position(&mut self, _: ()) -> io::Result<[f32; 3]> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no scene"))
    }
}

/// The integration contract a session implements: `movement::GroundQuery` over
/// `lycoris_assets::landscape`.
struct AssetGround<'a, 'data> {
    landscape: &'a lycoris_formats::rlf::Landscape<'data>,
    states: Vec<lycoris_assets::landscape::GroupState>,
}

impl GroundQuery for AssetGround<'_, '_> {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        let result = lycoris_assets::landscape::query_background(
            Some(self.landscape),
            &mut self.states,
            lycoris_assets::landscape::BackgroundQuery {
                point,
                top_parent_y: None,
                enabled: true,
                max_triangles_per_group: 64,
            },
            |_, _| Ok(()),
        )?;
        let selection = result
            .cache_update
            .ok_or_else(|| invalid("the query ran with a landscape"))?;
        Ok(GroundHit {
            height: result.height,
            accepted: selection.hit_flags & 1 != 0,
            payload: selection.normal_payload,
            group: (selection.normal_payload >> 24) as u8,
            land_event: selection.event_payload,
            camera_payload: selection.camera_payload,
        })
    }

    fn cross_line(
        &mut self,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let index = usize::from(group);
        let (Some(record), Some(state)) = (
            self.landscape.groups.get(index),
            self.states.get(index).copied(),
        ) else {
            return Ok(None);
        };
        Ok(lycoris_assets::landscape::search_cross_line(
            record,
            self.landscape.vertices,
            state,
            from,
            to,
            64,
        )?
        .map(|segment| CrossSegment {
            a: segment.a,
            b: segment.b,
            cross: segment.cross,
        }))
    }
}

/// A ground-following character is re-grounded every frame, and the climb rule
/// is a **descent** cap: it may rise by any amount and fall by at most
/// `[col+0x60]` a frame.
#[test]
fn the_floor_follow_climbs_a_synthetic_ramp() -> io::Result<()> {
    let bytes = synthetic_landscape();
    let landscape = lycoris_formats::rlf::parse(&bytes, 8, 64)?;
    let mut states = Vec::new();
    for group in &landscape.groups {
        states.push(lycoris_assets::landscape::GroupState::from_authored(group)?);
    }
    let _ = NoScene;
    let mut ground = AssetGround {
        landscape: &landscape,
        states,
    };

    // The ramp reads 90 at z = 50 and 86 at z = 70.
    require_close(
        ground.height([100.0, 90.0, 50.0])?.height,
        90.0,
        1e-3,
        "z = 50",
    )?;
    require_close(
        ground.height([100.0, 90.0, 70.0])?.height,
        86.0,
        1e-3,
        "z = 70",
    )?;

    let mut follow = FloorFollow {
        attribute: 0x0000_0002,
        landscape_follow: true,
        ..FloorFollow::default()
    };
    let outcome = movement::character_run_field(
        &mut follow,
        &FloorInput {
            sync_count: 1.0,
            world_position: [100.0, 90.0, 50.0],
            differ: [0.0, 0.0, 20.0],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require(outcome.hit, "the destination has a floor")?;
    require_close(outcome.differ[1], -4.0, 1e-3, "the climb the ramp asks for")?;
    require_close(outcome.world_position[1], 86.0, 1e-3, "and the new height")?;
    require_close(follow.last_height, 86.0, 1e-3, "[col+0x64]")?;

    // A standing character is re-grounded too: the cast runs with from == to.
    let outcome = movement::character_run_field(
        &mut follow,
        &FloorInput {
            sync_count: 1.0,
            world_position: [100.0, 0.0, 50.0],
            differ: [0.0; 3],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require_close(
        outcome.world_position[1],
        90.0,
        1e-3,
        "standing still snaps",
    )?;

    let mut flat = FloorFollow {
        attribute: 0,
        landscape_follow: true,
        ..FloorFollow::default()
    };
    let outcome = movement::character_run_field(
        &mut flat,
        &FloorInput {
            sync_count: 1.0,
            world_position: [100.0, 90.0, 50.0],
            differ: [0.0, 0.0, 20.0],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require_close(outcome.differ[1], 0.0, 0.0, "no Y follow")?;
    require_close(outcome.differ[2], 20.0, 1e-3, "but X and Z are the cast's")?;

    // The descent cap: a 150-unit fall in one frame is refused by the 100-unit
    // limit, and one frame of `[col+0x68]` bit 0 lets it through.
    let mut falling = FloorFollow {
        attribute: 0x0000_0002,
        landscape_follow: true,
        ..FloorFollow::default()
    };
    let outcome = movement::character_run_field(
        &mut falling,
        &FloorInput {
            sync_count: 1.0,
            // 150 units above the z = 50 floor of 90.
            world_position: [100.0, -60.0, 50.0],
            differ: [0.0; 3],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require_close(
        outcome.differ[1],
        0.0,
        0.0,
        "the 100-unit descent cap holds",
    )?;
    falling.unlimited_once = true;
    let outcome = movement::character_run_field(
        &mut falling,
        &FloorInput {
            sync_count: 1.0,
            world_position: [100.0, -60.0, 50.0],
            differ: [0.0; 3],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require_close(
        outcome.differ[1],
        150.0,
        1e-3,
        "one frame of unlimited climb",
    )?;
    require(!falling.unlimited_once, "and the bit is consumed")?;

    // The master switch off: no cast at all, and the sentinel height.
    let mut off = FloorFollow {
        attribute: 0x0000_0002,
        landscape_follow: false,
        ..FloorFollow::default()
    };
    let outcome = movement::character_run_field(
        &mut off,
        &FloorInput {
            sync_count: 1.0,
            world_position: [100.0, 90.0, 50.0],
            differ: [0.0, 0.0, 20.0],
            yaw: 0.0,
        },
        &movement::CharacterCollision::default(),
        &mut ground,
    )?;
    require_close(outcome.world_position[1], 90.0, 0.0, "Y is untouched")?;
    require(off.last_height == movement::FOLLOW_OFF_HEIGHT, "[col+0x64]")?;
    Ok(())
}

#[test]
fn the_segment_cast_finds_the_first_crossing_edge() -> io::Result<()> {
    let bytes = synthetic_landscape();
    let landscape = lycoris_formats::rlf::parse(&bytes, 8, 64)?;
    let group = landscape
        .groups
        .first()
        .ok_or_else(|| invalid("one group"))?;
    let state = lycoris_assets::landscape::GroupState::from_authored(group)?;
    // Edge 0 is the x = 200 side; a segment crossing it at z = 100.
    let segment = lycoris_assets::landscape::search_cross_line(
        group,
        landscape.vertices,
        state,
        [150.0, 90.0, 100.0],
        [250.0, 90.0, 100.0],
        64,
    )?
    .ok_or_else(|| invalid("the +X edge is crossed"))?;
    require_close(segment.cross[0], 200.0, 1e-3, "the crossing X")?;
    require_close(segment.cross[1], 0.0, 0.0, "the Y lane is stored as zero")?;
    require_close(segment.cross[2], 100.0, 1e-3, "the crossing Z")?;

    let none = lycoris_assets::landscape::search_cross_line(
        group,
        landscape.vertices,
        state,
        [50.0, 90.0, 100.0],
        [150.0, 90.0, 100.0],
        64,
    )?;
    require(none.is_none(), "a segment inside the quad crosses nothing")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Captured animation state
// ---------------------------------------------------------------------------

fn extracted_savestate() -> io::Result<PathBuf> {
    crate::common::references::path("walk-finished/eeMemory.bin")
}

fn word(memory: &[u8], address: usize) -> io::Result<u32> {
    memory
        .get(address..address + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}

fn float(memory: &[u8], address: usize) -> io::Result<f32> {
    Ok(f32::from_bits(word(memory, address)?))
}

fn half(memory: &[u8], address: usize) -> io::Result<u16> {
    memory
        .get(address..address + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}

fn byte(memory: &[u8], address: usize) -> io::Result<u8> {
    memory
        .get(address)
        .copied()
        .ok_or_else(|| invalid("address outside EE RAM"))
}

struct LiveCharacter {
    id: u32,
    position: [f32; 3],
    character_flags: u8,
    move_class: usize,
    collision_class: usize,
}

fn live_characters(memory: &[u8]) -> io::Result<Vec<LiveCharacter>> {
    let manager = word(memory, 0x003B_2CF8)? as usize & 0x01FF_FFFF;
    let slots = word(memory, manager + 0x14)? as usize & 0x01FF_FFFF;
    let move_manager = word(memory, manager + 0x3C)? as usize & 0x01FF_FFFF;
    let collision_manager = word(memory, manager + 0x44)? as usize & 0x01FF_FFFF;
    let mut characters = Vec::new();
    for index in 0..196usize {
        let slot = slots + index * 0x80;
        let id = word(memory, slot)?;
        if id == 0 {
            continue;
        }
        let object = word(memory, slot + 0x5C)? as usize & 0x01FF_FFFF;
        if object == 0 {
            continue;
        }
        characters.push(LiveCharacter {
            id,
            position: [
                float(memory, object + 0x9C)?,
                float(memory, object + 0xAC)?,
                float(memory, object + 0xBC)?,
            ],
            character_flags: byte(memory, slot + 0x0A)?,
            move_class: word(memory, move_manager + 0x20 + index * 4)? as usize & 0x01FF_FFFF,
            collision_class: word(memory, collision_manager + 0x1C0 + index * 4)? as usize
                & 0x01FF_FFFF,
        });
    }
    Ok(characters)
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_finish_walk_savestate_pins_the_transition_and_the_floor() -> io::Result<()> {
    let path = extracted_savestate()?;
    let memory = std::fs::read(&path)?;
    let characters = live_characters(&memory)?;
    require(characters.len() >= 8, "the state holds its live cast")?;

    let mut checked_transition = 0;
    let mut checked_follow_off = 0;
    for character in &characters {
        if character.move_class == 0 {
            continue;
        }
        let state = half(&memory, character.move_class + 0x14)?;
        require(state == 0, "no walk is in flight in this state")?;
        let last = half(&memory, character.move_class + 0x20)? as i16;
        if last < 0 {
            continue;
        }
        let flags = half(&memory, character.move_class + 0x1C)?;
        require(
            flags & move_flags::ALLOCATED != 0,
            "AllocBuffer's 0x4000 is present",
        )?;
        require(
            flags & move_flags::DROP_Y != 0 && flags & move_flags::POINT_SPEED == 0,
            "both walkers take flag nibble 1: XZ legs, root-motion steps",
        )?;
        let remaining = float(&memory, character.move_class + 0x28)?;
        let transition = float(&memory, character.move_class + 0x2C)?;
        let root_speed = float(&memory, character.move_class + 0x38)?;
        require(
            transition > 0.0 && root_speed > 0.0,
            "a finished transition",
        )?;
        require_close(
            remaining / transition,
            root_speed,
            root_speed * 1e-4,
            "remaining / transition frames is the root-motion magnitude",
        )?;
        checked_transition += 1;

        let buffer = word(&memory, character.move_class + 0x18)? as usize & 0x01FF_FFFF;
        let capacity = half(&memory, character.move_class + 0x22)?;
        let mut rebuilt = CharacterMove::new();
        rebuilt.alloc_buffer(usize::from(capacity), (flags & 0xFF) as u8)?;
        let mut authored_y = Vec::new();
        for index in 0..usize::from(capacity) {
            let record = buffer + index * 12;
            let position = [
                f32::from(half(&memory, record)? as i16),
                f32::from(half(&memory, record + 2)? as i16),
                f32::from(half(&memory, record + 4)? as i16),
            ];
            authored_y.push(position[1]);
            rebuilt.set_point_data(
                index,
                Some(position),
                byte(&memory, record + 0x0A)?,
                byte(&memory, record + 0x0B)? & 0x3F,
                f32::from(half(&memory, record + 8)?) / movement::SPEED_SCALE,
                byte(&memory, record + 0x0B)? >> 6,
            )?;
        }
        for index in 0..usize::from(capacity) {
            let console = half(&memory, buffer + index * 12 + 6)?;
            let ours = rebuilt
                .points()
                .get(index)
                .map(|point| point.leg)
                .ok_or_else(|| invalid("a rebuilt point"))?;
            require(
                console == ours,
                &format!(
                    "character {} leg {index}: console {console}, ours {ours}",
                    character.id
                ),
            )?;
        }
        require_close(
            rebuilt.total_distance(),
            float(&memory, character.move_class + 0x24)?,
            0.0,
            "[move+0x24]",
        )?;

        // The last point, and the floor over it.
        if capacity >= 2 {
            let last_record = buffer + (usize::from(capacity) - 1) * 12;
            let point = [
                f32::from(half(&memory, last_record)? as i16),
                f32::from(half(&memory, last_record + 2)? as i16),
                f32::from(half(&memory, last_record + 4)? as i16),
            ];
            require_close(
                character.position[0],
                point[0],
                0.01,
                "the transition lands on X",
            )?;
            require_close(character.position[2], point[2], 0.01, "and on Z")?;
            require(
                character.collision_class != 0,
                "the walker has a collision class",
            )?;
            let cast = float(&memory, character.collision_class + 0x64)?;
            require_close(character.position[1], cast, 0.01, "Y is the cast's height")?;
            require(
                (cast - point[1]).abs() > 1.0,
                "and not the authored point height",
            )?;
        }
    }
    require(checked_transition >= 2, "both walkers were checked")?;

    for character in &characters {
        if character.collision_class == 0 {
            continue;
        }
        let follow = character.character_flags & 0x08 != 0;
        let cast = float(&memory, character.collision_class + 0x64)?;
        if !follow {
            require_close(
                cast,
                movement::FOLLOW_OFF_HEIGHT,
                1.0,
                "the follow-off sentinel",
            )?;
            checked_follow_off += 1;
        }
        require(
            float(&memory, character.collision_class + 0x60)? == movement::CLIMB_LIMIT_DEFAULT,
            "[col+0x60] is 100.0 on every attached character",
        )?;
    }
    require(checked_follow_off >= 1, "at least one follow-off character")?;
    Ok(())
}

/// The module's own bookkeeping: the diagnostic sink never allocates and
/// reports its own overflow.
#[test]
fn the_diagnostic_sink_is_bounded_and_deduplicating() -> io::Result<()> {
    let mut diagnostics = Diagnostics::default();
    require(diagnostics.is_empty(), "empty to start")?;
    diagnostics.push(MovementDiagnostic::FallProcUnported);
    diagnostics.push(MovementDiagnostic::FallProcUnported);
    require(diagnostics.iter().count() == 1, "duplicates collapse")?;
    for state in 0..12u16 {
        diagnostics.push(MovementDiagnostic::UnmodelledRunState(state));
    }
    require(
        diagnostics.overflowed(),
        "overflow is reported, not dropped",
    )?;
    require(
        MovementDiagnostic::FallProcUnported.code() == "movement.run.fall_proc_unported",
        "codes are stable",
    )?;
    let rate = AutoRate::set_param(0, 4.0, 0.0, 8.0);
    require_close(rate.value(), 0.0, 0.0, "a linear rate starts at from")?;
    let mut linear = rate;
    linear.run(2.0);
    require_close(linear.value(), 4.0, 1e-6, "and is linear in between")?;
    Ok(())
}

#[test]
fn the_float_to_unsigned_split_matches_the_two_arms() -> io::Result<()> {
    require(movement::float_to_u32(0.0) == 0, "zero")?;
    require(
        movement::float_to_u32(12.75) == 12,
        "truncation toward zero",
    )?;
    require(
        movement::float_to_u32(2147483648.0) == 0x8000_0000,
        "exactly 2^31 takes the high arm",
    )?;
    require(
        movement::float_to_u32(3000000000.0) == 3000000000,
        "and the high arm reassembles the value",
    )?;
    Ok(())
}

#[test]
fn the_vibration_block_takes_three_magnitudes() -> io::Result<()> {
    let lanes = [-1.0, -2.0, 3.0, -4.0, -5.0, 6.0];
    let params = movement::vibration_set_param(0, 7, lanes);
    require(params.field_10 == 1.0, "lane 0 is a magnitude")?;
    require(params.field_14 == -2.0, "lane 1 is verbatim")?;
    require(params.field_18 == 3.0, "lane 2 is verbatim")?;
    require(params.field_1c == -4.0, "lane 3 is verbatim")?;
    require(params.field_20 == 5.0, "lane 4 is a magnitude")?;
    require(params.field_24 == 6.0, "lane 5 is a magnitude")?;
    require(params.field_0c == 0.0, "+0x0C is zeroed")?;
    require(
        params.count == movement::VibrationCount::Frames(7.0),
        "count mode 0 is the float form",
    )?;
    require(
        movement::vibration_set_param(0x100, 7, lanes).count == movement::VibrationCount::Raw(7),
        "count mode 1 is the raw integer",
    )?;
    require(
        movement::vibration_set_param(0x300, 7, lanes).count == movement::VibrationCount::One,
        "count mode 3 is the literal one",
    )?;
    Ok(())
}

#[test]
fn the_scalar_throw_block_clamps_its_pitch() -> io::Result<()> {
    let params = movement::throw_set_param(0, 1.0, -2.0, 0.0, 5.0, 6.0);
    require(params.field_18 == 1.0, "the heading is verbatim")?;
    require(params.field_14 == 0.0, "the pitch is inside the band")?;
    require(params.field_10 == 5.0, "+0x10 is argument 4")?;
    require(params.field_24 == 6.0, "+0x24 is argument 5")?;
    require(params.field_0c == -1.0, "+0x0C is the literal -1.0")?;
    // sin(0) = 0, cos(0) = 1, both scaled by |-2.0|.
    require_close(params.field_1c, 0.0, 1e-6, "+0x1C is sine * magnitude")?;
    require_close(params.field_20, 2.0, 1e-6, "+0x20 is cosine * magnitude")?;
    let high = movement::throw_set_param(0, 0.0, 1.0, 3.0, 0.0, 0.0);
    require_close(
        high.field_14,
        std::f32::consts::FRAC_PI_2,
        0.0,
        "above the band the pitch is pi/2",
    )?;
    let low = movement::throw_set_param(0, 0.0, 1.0, -3.0, 0.0, 0.0);
    require_close(
        low.field_14,
        -std::f32::consts::FRAC_PI_2,
        0.0,
        "and below it is -pi/2",
    )?;
    Ok(())
}

#[test]
fn the_to_a_point_throw_block_solves_for_one_lane() -> io::Result<()> {
    // A level throw: y = 0 takes the short arm, `[+0x20] = rise*L / (2*speed)`.
    let level = movement::throw_set_param_to_point(0, [3.0, 0.0, 4.0], false, 2.0, 8.0, 0.5);
    require_close(level.field_18, 3.0f32.atan2(4.0), 1e-6, "the heading")?;
    require(level.field_1c == 2.0, "[+0x1C] is |speed|")?;
    require_close(level.field_20, 10.0, 1e-5, "[+0x20] is rise*L/(2*speed)")?;
    require_close(level.field_0c, 0.5, 1e-6, "[+0x0C] is L / [+0x20]")?;
    require(level.field_10 == 8.0, "[+0x10] is the rise")?;
    require(level.field_14 == 0.0, "[+0x14] is zeroed")?;
    require(level.field_24 == 0.5, "[+0x24] is the third float")?;

    // The `bool` arm keeps `[+0x20] = |speed|` and solves `[+0x1C]`.
    let solved = movement::throw_set_param_to_point(0, [3.0, 2.0, 4.0], true, 2.0, 8.0, 0.5);
    require(solved.field_20 == 2.0, "[+0x20] is |speed|")?;
    // (2 * -(2*2) + 0.5 * (5 * (8*5))) / (2*5) = (-8 + 100) / 10.
    require_close(solved.field_1c, 9.2, 1e-5, "and [+0x1C] is the quotient")?;

    // The degenerate heading: a zero z lane reaches for the lane the engine
    // has just cleared, so the answer is atan2(x, 0.0), not atan2(x, z).
    let degenerate = movement::throw_set_param_to_point(0, [1.0, 0.0, 0.0], false, 1.0, 1.0, 0.0);
    require_close(
        degenerate.field_18,
        std::f32::consts::FRAC_PI_2,
        1e-6,
        "atan2(1, 0)",
    )?;
    Ok(())
}

#[test]
fn the_straight_block_substitutes_three_bounds() -> io::Result<()> {
    let params = movement::straight_set_param([1.0, 2.0, 3.0, 1.0], None, None, None, -1.0);
    require(params.second == [0.0, 0.0, 0.0, 1.0], "the second vector")?;
    require(
        params.low == [f32::MIN, f32::MIN, f32::MIN, 1.0],
        "the low bound",
    )?;
    require(
        params.high == [f32::MAX, f32::MAX, f32::MAX, 1.0],
        "the high bound",
    )?;
    require(params.duration == -1.0, "and the duration")?;
    Ok(())
}

#[test]
fn the_throw_heading_and_target_come_off_the_root_node() -> io::Result<()> {
    require(
        movement::throw_heading([0.0, 0.0, 1.0, 1.0]) == 0.0,
        "the substituted look vector is +Z",
    )?;
    require_close(
        movement::throw_heading([1.0, 0.0, 1.0, 1.0]),
        std::f32::consts::FRAC_PI_4,
        1e-6,
        "atan2(x, z)",
    )?;
    // z == 0 falls to the y lane, which is the engine's own quirk.
    require_close(
        movement::throw_heading([1.0, 1.0, 0.0, 1.0]),
        std::f32::consts::FRAC_PI_4,
        1e-6,
        "z == 0 takes atan2(x, y)",
    )?;
    require(
        movement::throw_target([7.0, 8.0, 9.0], [1.0, 2.0, 3.0]) == [6.0, 6.0, 6.0],
        "the target is operand - root position",
    )?;
    Ok(())
}

#[test]
fn the_catch_camera_block_gates_on_its_first_float() -> io::Result<()> {
    require(
        movement::catch_camera_params([0.0, 1.0, 2.0, 3.0]).is_none(),
        "a zero first float deletes the object",
    )?;
    let params = movement::catch_camera_params([9.0, 1.0, 2.0, 3.0])
        .ok_or_else(|| invalid("expected a catch-camera block"))?;
    require(params.field_40 == 9.0, "+0x40 is the gate itself")?;
    require(params.field_3c == 1.0, "+0x3C is argument 2")?;
    require(params.field_30 == 2.0, "+0x30 is argument 3")?;
    require(params.field_34 == 3.0, "+0x34 is argument 4")?;
    require(params.field_38 == 0.0, "+0x38 is zeroed")?;
    require(params.field_44 == 1, "+0x44 is the literal one")?;
    Ok(())
}

#[test]
fn the_vibration_states_refuse_while_a_walk_runs() -> io::Result<()> {
    let mut move_state = CharacterMove::new();
    let params = movement::vibration_set_param(0, 1, [0.0; 6]);
    require(move_state.vibration_position(params), "an idle mover arms")?;
    require(
        move_state.state() == movement::move_state::VIBRATION,
        "state 3",
    )?;
    require(
        move_state.vibration() == Some(params),
        "and keeps the block",
    )?;
    let throw = movement::throw_set_param(0, 0.0, 0.0, 0.0, 0.0, 0.0);
    require(
        !move_state.throw_position(throw),
        "a second arm is refused outright",
    )?;
    require(
        !move_state.straight_move(movement::straight_set_param(
            [0.0; 4], None, None, None, 0.0,
        )),
        "and so is the straight move",
    )?;
    require(
        !move_state.throw_position_to_point(throw),
        "and the to-a-point throw",
    )?;
    require(
        move_state.state() == movement::move_state::VIBRATION,
        "the live state is untouched",
    )?;
    // The catch-camera slot is the exception.
    move_state.catch_camera_position(movement::catch_camera_params([1.0, 0.0, 0.0, 0.0]));
    require(
        move_state.catch_camera().is_some() && move_state.state() == 3,
        "the catch camera never reads the state",
    )?;

    let mut fresh = CharacterMove::new();
    require(fresh.throw_position(throw), "a fresh mover throws")?;
    require(fresh.state() == movement::move_state::THROW, "state 4")?;
    let mut fresh = CharacterMove::new();
    require(
        fresh.straight_move(movement::straight_set_param(
            [0.0; 4], None, None, None, 0.0,
        )),
        "a fresh mover moves straight",
    )?;
    require(fresh.state() == movement::move_state::STRAIGHT, "state 5")?;
    let mut fresh = CharacterMove::new();
    require(
        fresh.throw_position_to_point(throw),
        "a fresh mover throws to a point",
    )?;
    require(
        fresh.state() == movement::move_state::THROW_TO_POINT,
        "state 6",
    )?;
    Ok(())
}

#[test]
fn the_rotate_post_process_product_is_the_hamilton_product() -> io::Result<()> {
    let identity = [0.0, 0.0, 0.0, 1.0];
    let q = [0.1, 0.2, 0.3, 0.4];
    require(
        movement::rotate_posture_product(identity, q) == q,
        "the identity on the left is a no-op",
    )?;
    require(
        movement::rotate_posture_product(q, identity) == q,
        "and so is the identity on the right",
    )?;
    // A quarter turn about +Y composed with itself is a half turn about +Y.
    let root = std::f32::consts::FRAC_1_SQRT_2;
    let quarter = [0.0, root, 0.0, root];
    let half = movement::rotate_posture_product(quarter, quarter);
    require_close(half[0], 0.0, 1e-6, "x")?;
    require_close(half[1], 1.0, 1e-6, "y")?;
    require_close(half[2], 0.0, 1e-6, "z")?;
    require_close(half[3], 0.0, 1e-6, "w")?;
    // The product is not commutative, which is what pins the lane order.
    let a = [1.0, 0.0, 0.0, 0.0];
    let b = [0.0, 1.0, 0.0, 0.0];
    require(
        movement::rotate_posture_product(a, b) == [0.0, 0.0, 1.0, 0.0],
        "i * j = k",
    )?;
    require(
        movement::rotate_posture_product(b, a) == [0.0, 0.0, -1.0, 0.0],
        "and j * i = -k",
    )?;
    let unit = movement::rotate_posture_normalize([0.0, 0.0, 0.0, 2.0])?;
    require(
        unit == [0.0, 0.0, 0.0, 1.0],
        "normalising divides by length",
    )?;
    require(
        movement::rotate_posture_normalize([0.0; 4]).is_err(),
        "and a zero-length product is refused",
    )?;
    Ok(())
}

#[test]
fn the_move_posture_request_is_a_two_key_ramp() -> io::Result<()> {
    let current = [0.0, 0.0, 0.0, 1.0];
    let target = [0.0, 1.0, 0.0, 0.0];
    require(
        movement::move_posture(0, 0, current, target, 15.0).is_none(),
        "selector 0 runs the other arm",
    )?;
    require(
        movement::move_posture(1, 0, current, target, 15.0).is_none(),
        "selector 1 runs neither",
    )?;
    let linear = movement::move_posture(2, 7, current, target, 15.0)
        .ok_or_else(|| invalid("expected a posture ramp"))?;
    require(linear.keys == [current, target], "the key order")?;
    require(linear.times == [0.0, 15.0], "the time pair")?;
    require(linear.flags == 7, "the flags are masked to three bits")?;
    require(
        linear.controller == movement::PostureController::Linear,
        "selector 2 is linear",
    )?;
    let hermite = movement::move_posture(3, 7, current, target, 15.0)
        .ok_or_else(|| invalid("expected a posture ramp"))?;
    require(hermite.flags == 0xF, "selector 3 adds bit 3")?;
    require(
        hermite.controller == movement::PostureController::Hermite,
        "which is the Hermite controller",
    )?;
    require(
        movement::posture_controller(0x10) == movement::PostureController::Squad,
        "bit 4 alone would be the squad controller",
    )?;
    require(
        movement::posture_controller(0x18) == movement::PostureController::Keep,
        "and both bits keep the existing one",
    )?;
    Ok(())
}

#[test]
fn character_rotate_eases_one_fifth_of_the_remaining_yaw() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(0.0));
    rotate.arm(
        movement::RotateCapture::Posture(Posture::from_yaw(1.0)),
        10.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    rotate.set_resolved_target(Posture::from_yaw(1.0));
    require_close(rotate.run(1.0).yaw, 0.2, 1e-7, "first fifth")?;
    require_close(rotate.run(1.0).yaw, 0.36, 1e-7, "second fifth")?;
    Ok(())
}

/// BodySlopeProcess29EF70: mode 1 tilts only on land type 2 (land word byte
/// 1), flat ground is level, and the tilt eases at +0x90's 0.2 per frame.
#[test]
fn body_slope_follows_type_two_land_and_eases_in() -> io::Result<()> {
    let tilted = [0.0, -0.98, 0.2];
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.body_slope(Some((0x0200, tilted)), 1.0);
    if rotate.body_slope_quaternion() != [0.0, 0.0, 0.0, 1.0] {
        return Err(io::Error::other("mode 0 must stay level"));
    }
    rotate.set_body_slope_mode(1);
    rotate.body_slope(Some((0x0100, tilted)), 1.0);
    if rotate.body_slope_quaternion() != [0.0, 0.0, 0.0, 1.0] {
        return Err(io::Error::other("mode 1 must ignore land type 1"));
    }
    rotate.body_slope(Some((0x0200, [0.0, -1.0, 0.0])), 1.0);
    require_close(rotate.body_slope_quaternion()[3], 1.0, 1e-6, "flat type 2")?;
    let mut previous = 0.0f32;
    for frame in 0..3 {
        rotate.body_slope(Some((0x0200, tilted)), 1.0);
        let pitch = rotate.body_slope_quaternion()[0].abs();
        if pitch <= previous {
            return Err(io::Error::other(format!(
                "frame {frame} did not ease further"
            )));
        }
        previous = pitch;
    }
    // Half a frame of sync banks the clock without stepping the slerp.
    let held = rotate.body_slope_quaternion();
    rotate.body_slope(Some((0x0200, tilted)), 0.5);
    if rotate.body_slope_quaternion() != held {
        return Err(io::Error::other("a partial frame must not step the slope"));
    }
    Ok(())
}

#[test]
fn character_rotate_slerps_mixed_axes_as_one_quaternion() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture {
        pitch: std::f32::consts::FRAC_PI_2,
        yaw: std::f32::consts::FRAC_PI_2,
        roll: 0.0,
    });
    rotate.rate = 0.5;
    let posture = rotate.run(1.0);
    require_close(posture.pitch, (2.0_f32 / 3.0).asin(), 1e-6, "coupled pitch")?;
    require_close(posture.yaw, 0.5_f32.atan(), 1e-6, "coupled yaw")?;
    require_close(posture.roll, 0.5_f32.atan(), 1e-6, "induced roll")?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_uses_forward_difference_for_mixed_axes() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture {
        pitch: std::f32::consts::FRAC_PI_2,
        yaw: std::f32::consts::FRAC_PI_2,
        roll: 0.0,
    });
    rotate.set_speed_limit(std::f32::consts::FRAC_PI_4, 0.0, None);
    let posture = rotate.run(1.0);
    require_close(posture.pitch, (2.0_f32 / 3.0).asin(), 1e-6, "limited pitch")?;
    require_close(posture.yaw, 0.5_f32.atan(), 1e-6, "limited yaw")?;
    require_close(posture.roll, 0.5_f32.atan(), 1e-6, "limited roll")?;
    Ok(())
}

#[test]
fn character_rotate_wraparound_keeps_the_short_quaternion_arc() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(170.0_f32.to_radians()));
    rotate.set_chara_posture_smooth(Posture::from_yaw(-170.0_f32.to_radians()));
    rotate.rate = 0.5;
    require_close(
        rotate.run(1.0).yaw.abs(),
        std::f32::consts::PI,
        1e-6,
        "halfway rear",
    )?;
    require_close(
        rotate.run(1.0).yaw.to_degrees(),
        -175.0,
        0.0001,
        "second half",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_preserves_a_zero_forward_difference() -> io::Result<()> {
    let target = Posture {
        pitch: 0.0,
        yaw: 0.0,
        roll: 1.0,
    };
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(target);
    rotate.set_speed_limit(0.1, 0.0, None);
    require_close(rotate.run(1.0).roll, 0.0, 1e-7, "zero denominator")?;
    require(
        !rotate.rotation_pending(),
        "forward arrival ignores pure roll",
    )?;
    rotate.set_chara_posture_smooth(target);
    require_close(rotate.run(1.0).roll, 0.2, 1e-6, "ordinary roll easing")?;
    Ok(())
}

#[test]
fn a_smooth_rotate_target_leads_the_drawn_posture() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(0.0));
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    require_close(
        rotate.target.yaw,
        1.0,
        1e-7,
        "[rotate+0x20] is the commanded heading",
    )?;
    require_close(rotate.run(1.0).yaw, 0.2, 1e-7, "[rotate+0x30] lags by 0.2")?;
    require_close(
        rotate.target.yaw,
        1.0,
        1e-7,
        "and the target the live arm reads is unmoved by the slerp",
    )?;
    Ok(())
}

#[test]
fn a_hard_posture_write_moves_the_rotate_target_with_the_body() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(0.0));
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    rotate.run(1.0);
    require(
        (rotate.target.yaw - rotate.current.yaw).abs() > 0.1,
        "the smooth rotate has the two halves apart",
    )?;
    rotate.set_chara_posture(Posture::from_yaw(-0.5));
    require_close(rotate.target.yaw, -0.5, 1e-7, "[+0x20] took the write")?;
    require_close(rotate.current.yaw, -0.5, 1e-7, "[+0x30] took it too")?;
    Ok(())
}

#[test]
fn character_rotate_capture_expiry_keeps_converging_to_the_last_target() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(1.5));
    rotate.arm(
        movement::RotateCapture::Character {
            character: 280,
            variant: 0,
            offset: [0.0; 3],
            copy_posture: false,
        },
        1.0,
        2,
        Posture::default(),
        Posture::from_yaw(1.5),
    );
    rotate.set_resolved_target(Posture::from_yaw(0.9));
    require_close(rotate.run(1.0).yaw, 1.38, 1e-6, "last capture Run")?;
    require(!rotate.capture_running(), "the one-Run capture has expired")?;
    require_close(
        rotate.run(1.0).yaw,
        1.284,
        1e-6,
        "controller continues after capture expiry",
    )?;
    require(rotate.active, "the rotate controller itself remains live")?;
    Ok(())
}

#[test]
fn a_path_heading_replaces_an_older_character_capture() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(0.0));
    rotate.arm(
        movement::RotateCapture::Character {
            character: 1,
            variant: 0,
            offset: [0.0; 3],
            copy_posture: false,
        },
        -1.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    rotate.set_resolved_target(Posture::from_yaw(-2.0));

    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));

    require(rotate.capture.is_none(), "the walk clears the live capture")?;
    require_close(rotate.target.yaw, 1.0, 1e-7, "walk target")?;
    require_close(rotate.run(1.0).yaw, 0.2, 1e-7, "ordinary smooth rate")?;
    Ok(())
}

#[test]
fn state_zero_absorbs_an_animated_root_turn_but_capture_state_does_not() -> io::Result<()> {
    let start = Posture::from_yaw(0.163_138_88);
    let previous = lycoris_engine::dynamics::root_quaternion([0.0, 0.0, 0.0]);
    let current = lycoris_engine::dynamics::root_quaternion([0.0, std::f32::consts::PI, 0.0]);
    let differ = lycoris_engine::animation_driver::root_rotation_differ(previous, current);
    let mut idle = movement::CharacterRotate::new(start);
    require(
        idle.absorb_root_rotation(start, differ),
        "state zero absorbs",
    )?;
    require_close(
        idle.current.yaw.abs(),
        std::f32::consts::PI - start.yaw,
        1.0e-5,
        "the drawn posture turns by pi",
    )?;
    require_close(idle.current.yaw, idle.target.yaw, 1.0e-6, "both rows")?;

    let mut captured = movement::CharacterRotate::new(start);
    captured.arm(
        movement::RotateCapture::Posture(start),
        10.0,
        2,
        Posture::default(),
        start,
    );
    require(
        !captured.absorb_root_rotation(start, differ),
        "capture state has precedence",
    )?;
    require_close(captured.current.yaw, start.yaw, 1.0e-7, "capture posture")?;
    Ok(())
}

#[test]
fn character_rotate_postprocess_zero_snaps_the_drawn_posture() {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(-1.0));
    rotate.arm(
        movement::RotateCapture::Posture(Posture::from_yaw(0.75)),
        1.0,
        2,
        Posture::default(),
        Posture::from_yaw(-1.0),
    );
    rotate.set_resolved_target(Posture::from_yaw(0.75));
    rotate.snap();
    assert_eq!(rotate.current, Posture::from_yaw(0.75));
}

#[test]
fn character_rotate_linear_controller_uses_its_full_duration() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(0.0));
    rotate.arm(
        movement::RotateCapture::Posture(Posture::from_yaw(1.5)),
        1.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    rotate.set_resolved_target(Posture::from_yaw(1.5));
    rotate.timed_linear(150.0);
    for _ in 0..75 {
        rotate.run(1.0);
    }

    require_close(rotate.current.yaw, 0.74, 1e-6, "old-clock sample 74")?;
    require_close(rotate.target.yaw, 0.74, 1e-6, "target is the sampled key")?;
    for _ in 0..75 {
        rotate.run(1.0);
    }
    require_close(rotate.current.yaw, 1.49, 1e-6, "old-clock sample 149")?;
    // On Run 151, sampling t=150 is followed by ++clock>end. State 2
    // clears before Run's state dispatch, which now eases toward the last key.
    require_close(rotate.run(1.0).yaw, 1.492, 1e-6, "final key enters easing")?;
    require_close(rotate.target.yaw, 1.5, 1e-6, "final key retained")?;
    require(rotate.active, "state zero keeps the final target alive")?;
    require_close(rotate.run(1.0).yaw, 1.4936, 1e-6, "later easing continues")?;
    Ok(())
}

#[test]
fn character_rotate_hermite_curve_differs_from_linear_and_keeps_raw_ffff_span() -> io::Result<()> {
    let make = |hermite: bool, frames| {
        let mut rotate = movement::CharacterRotate::new(Posture::default());
        rotate.arm(
            movement::RotateCapture::Posture(Posture::from_yaw(2.0)),
            -1.0,
            2,
            Posture::default(),
            Posture::default(),
        );
        rotate.set_resolved_target(Posture::from_yaw(2.0));
        if hermite {
            rotate.timed_hermite(frames);
        } else {
            rotate.timed_linear(frames);
        }
        rotate
    };
    let mut linear = make(false, 4.0);
    let mut hermite = make(true, 4.0);
    // Both sample the old clock: tick 2 samples 1/4.
    linear.run(1.0);
    hermite.run(1.0);
    require_close(linear.run(1.0).yaw, 0.5, 1e-6, "linear quarter")?;
    require_close(hermite.run(1.0).yaw, 0.3125, 1e-6, "Hermite quarter")?;
    require_close(hermite.run(1.0).yaw, 1.0, 1e-6, "Hermite midpoint")?;
    let mut continuous = make(true, 65535.0);
    continuous.run(1.0);
    let early = continuous.run(1.0).yaw;
    require(
        early > 0.0 && early < 1.0e-7,
        "raw 0xFFFF remains a long two-key curve",
    )?;
    require(
        continuous.capture.is_none(),
        "controller replaces live capture",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_survives_capture_expiry_and_matches_console() -> io::Result<()> {
    let from = Posture::from_yaw(352.0_f32.to_radians());
    let target = Posture::from_yaw(171.08508_f32.to_radians());
    let mut rotate = movement::CharacterRotate::new(from);
    rotate.arm(
        movement::RotateCapture::Posture(target),
        1.0,
        2,
        Posture::default(),
        from,
    );
    rotate.set_resolved_target(target);
    rotate.set_speed_limit(f32::from_bits(0x3d8e_fa35), 0.0, None);
    for _ in 0..12 {
        rotate.run(1.0);
    }
    assert!(rotate.capture.is_none());
    require_close(
        rotate.current.yaw.to_degrees(),
        40.0,
        0.001,
        "twelve four-degree Runs",
    )?;
    require_close(
        rotate.current.yaw.to_degrees(),
        39.998_65,
        0.003,
        "console quaternion yaw",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_scales_sync_and_stops_at_target() -> io::Result<()> {
    let from = Posture::from_yaw(170.0_f32.to_radians());
    let target = Posture::from_yaw(-170.0_f32.to_radians());
    let mut rotate = movement::CharacterRotate::new(from);
    rotate.arm(
        movement::RotateCapture::Posture(target),
        1.0,
        2,
        Posture::default(),
        from,
    );
    rotate.set_resolved_target(target);
    rotate.set_speed_limit(4.0_f32.to_radians(), 0.0, None);
    for degrees in [178.0, -174.0, -170.0, -170.0] {
        require_close(
            rotate.run(2.0).yaw.to_degrees(),
            degrees,
            0.0001,
            "sync-scaled short arc",
        )?;
    }
    Ok(())
}

#[test]
fn character_rotate_speed_ramp_samples_before_increment_and_reaches_endpoint() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(3.0));
    rotate.set_speed_limit(0.1, 0.0, None);
    rotate.set_speed_limit(0.3, 2.0, None);
    for yaw in [0.1, 0.3, 0.6, 0.9] {
        require_close(rotate.run(1.0).yaw, yaw, 1e-6, "linear speed integral")?;
    }
    // A new target returns to ordinary easing without forgetting the speed.
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.9));
    require_close(
        rotate.run(1.0).yaw,
        1.1,
        1e-6,
        "new target clears speed mode",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_ramp_keeps_its_clock_while_inactive() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(3.0));
    rotate.set_speed_limit(0.1, 0.0, None);
    rotate.set_speed_limit(0.3, 2.0, None);
    rotate.run(1.0);
    rotate.reset();
    rotate.run(1.0);
    rotate.run(1.0);
    rotate.set_chara_posture_smooth(Posture::from_yaw(3.0));
    rotate.set_speed_limit(0.5, 2.0, None);
    require_close(
        rotate.run(1.0).yaw,
        0.4,
        1e-6,
        "retained speed before new ramp",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_uses_rcad_default_null_and_positive_cap() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(2.0));
    rotate.set_speed_limit(-1.0, 0.0, Some(0.125));
    require_close(rotate.run(1.0).yaw, 0.125, 1e-6, "RCAD default")?;
    rotate.set_speed_limit(-1.0, 0.0, None);
    require_close(rotate.run(1.0).yaw, 0.25, 1e-6, "null RCAD retains speed")?;
    rotate.set_speed_limit(10.0, 0.0, None);
    require_close(
        rotate.run(0.25).yaw,
        0.25 + std::f32::consts::FRAC_PI_4,
        1e-6,
        "pi cap",
    )?;
    Ok(())
}

#[test]
fn idle_request_id_reads_the_current_real_index() -> io::Result<()> {
    require(movement::idle_request_id(3, 0) == 31, "battle answers 31")?;
    require(movement::idle_request_id(3, 151) == 31, "index-independent")?;

    for category in [0u8, 2, 4, 5, 6] {
        require(
            movement::idle_request_id(category, 4) == 0,
            "only categories 1 and 3 answer a request id",
        )?;
    }
    // The field arm. An ordinary walk cycles motions 2, 3 and 4 of group 0.
    for real in [0u8, 1, 2, 3, 4, 5, 6, 7, 10, 12, 29] {
        require(
            movement::idle_request_id(1, real) == 0,
            "a group 0 motion below 11 asks for no idle request at all",
        )?;
    }
    // Group 5 — real 150..179 — answers 11, which is the group 5 idle itself.
    require(
        movement::idle_request_id(1, 150) == 11,
        "group 5 motion 0 is in group 5",
    )?;
    require(
        movement::idle_request_id(1, 151) == 11,
        "and so is the group 5 idle",
    )?;
    require(
        movement::idle_request_id(1, 179) == 11,
        "up to the last of the group",
    )?;
    require(
        movement::idle_request_id(1, 180) == 0,
        "group 6 is outside it again",
    )?;
    // Motion 11 ("fly switch") inverts the test in both directions.
    require(
        movement::idle_request_id(1, 11) == 11,
        "motion 11 outside group 5 asks for the group 5 idle",
    )?;
    require(
        movement::idle_request_id(1, 41) == 11,
        "and so does group 1's motion 11",
    )?;
    require(
        movement::idle_request_id(1, 161) == 0,
        "while motion 11 inside group 5 flips back to no request",
    )?;
    Ok(())
}

#[test]
fn walk_finish_issues_no_request_when_the_idle_id_is_zero() -> io::Result<()> {
    let mut walking = point_speed_walk([0.0, 0.0, 10.0], 3000, 4)?;
    let mut input = base_input();
    // A field character cycling group 0's move-2 clip: real index 4.
    input.idle_request = Some(movement::idle_request_id(1, 4));
    walking.move_start(0, 0.0, &input);
    let mut outcome = walking.run(&input);
    for _ in 0..8 {
        if outcome.motion_data_arrival && outcome.state != 1 {
            break;
        }
        outcome = walking.run(&input);
    }
    require(
        outcome.motion.is_none(),
        "no Ez request leaves the walk clip to check no motion move stop, rather than asking for the group 5 idle (member 302)",
    )?;
    require(
        !outcome
            .diagnostics
            .contains(MovementDiagnostic::IdleRequestUnavailable),
        "an answered 0 is the source's own answer, not a missing one",
    )?;
    Ok(())
}

fn cylinder(radius: f32, height: f32) -> movement::WalkVolume {
    movement::WalkVolume {
        centre_x: 0.0,
        height,
        centre_z: 0.0,
        radius,
        half_x: 0.0,
        half_z: 0.0,
        box_shape: false,
    }
}

#[test]
fn a_walker_stops_or_is_pushed_out_of_another_character() -> io::Result<()> {
    let self_volume = cylinder(25.0, 168.917);
    let other = movement::CollisionCandidate {
        slot: 1,
        yaw: 0.0,
        // Y is down and both bodies stand on y = 0.
        centre: [40.0, 0.0, 0.0],
        volume: cylinder(22.5, 179.208),
    };
    let candidates = [other];
    let collision = movement::CharacterCollision {
        slot: 0,
        yaw: 0.0,
        volume: Some(self_volume),
        candidates: &candidates,
        resolve: false,
        enrolled: true,
    };

    // Far enough apart that the sum of radii does not reach: nothing happens.
    let clear =
        movement::collision_check_of_chara(&collision, [-20.0, 0.0, 0.0], [1.0, 0.0, 0.0], false);
    require(!clear.blocked, "59 units apart is outside 47.5")?;
    require(clear.hit.is_none(), "and nothing was touched")?;
    require_close(clear.differ[0], 1.0, 0.0, "the differ is untouched")?;

    let stopped =
        movement::collision_check_of_chara(&collision, [0.0, 0.0, 0.0], [10.0, -3.0, 0.0], false);
    require(stopped.blocked, "the walk is refused")?;
    require(
        stopped.hit == Some(1),
        "[mgr+0x1D54] names the character hit",
    )?;
    require_close(stopped.differ[0], 0.0, 0.0, "X is zeroed")?;
    require_close(stopped.differ[2], 0.0, 0.0, "Z is zeroed")?;
    require_close(stopped.differ[1], -3.0, 0.0, "Y survives the stop")?;

    // The same step with `resolve` set: placed at r1 + r2 + 0.2 on the line
    // from the other centre.
    let pushed = movement::collision_check_of_chara(
        &movement::CharacterCollision {
            resolve: true,
            ..collision
        },
        [0.0, 0.0, 0.0],
        [10.0, -3.0, 0.0],
        true,
    );
    require(!pushed.blocked, "a clean push-out returns 0")?;
    require_close(
        pushed.differ[0] - other.centre[0],
        -(25.0 + 22.5 + movement::CHARACTER_PUSH_MARGIN),
        1e-3,
        "the push-out distance",
    )?;
    require_close(pushed.differ[1], -3.0, 0.0, "Y is not pushed")?;

    // Vertical separation: a body a whole height above is not in the way.
    let above = [movement::CollisionCandidate {
        centre: [40.0, -400.0, 0.0],
        ..other
    }];
    let high = movement::CharacterCollision {
        candidates: &above,
        ..collision
    };
    let miss = movement::collision_check_of_chara(&high, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], false);
    require(!miss.blocked, "the Y interval does not overlap")?;
    Ok(())
}

#[test]
fn the_walk_volume_centre_is_the_yaw_rotated_local_offset() -> io::Result<()> {
    let plain = cylinder(25.0, 100.0);
    let centre = movement::move_collision_position([10.0, -5.0, 20.0], plain, 1.234);
    require_close(centre[0], 10.0, 0.0, "no offset, no rotation")?;
    require_close(centre[2], 20.0, 0.0, "no offset, no rotation")?;
    let offset = movement::WalkVolume {
        centre_x: 3.0,
        centre_z: 4.0,
        ..plain
    };
    let quarter =
        movement::move_collision_position([0.0, -5.0, 0.0], offset, std::f32::consts::FRAC_PI_2);
    // cos = 0, sin = 1: x += cz, z += -cx.
    require_close(quarter[0], 4.0, 1e-4, "x takes +cz at a quarter turn")?;
    require_close(quarter[1], -5.0, 0.0, "Y is never rotated")?;
    require_close(quarter[2], -3.0, 1e-4, "z takes -cx at a quarter turn")?;
    Ok(())
}

#[test]
fn an_overlapping_walker_is_not_frozen_in_place() -> io::Result<()> {
    let candidates = [movement::CollisionCandidate {
        slot: 1,
        yaw: 0.0,
        centre: [10.0, 0.0, 0.0],
        volume: cylinder(22.5, 179.208),
    }];
    let collision = movement::CharacterCollision {
        slot: 0,
        yaw: 0.0,
        volume: Some(cylinder(25.0, 168.917)),
        candidates: &candidates,
        resolve: false,
        enrolled: true,
    };
    // Standing 10 units from a body whose radii sum to 47.5: already inside.
    let standing = movement::collision_check_of_chara(&collision, [0.0, 0.0, 0.0], [0.0; 3], false);
    require(
        standing.blocked,
        "the zero-differ probe reports the overlap",
    )?;

    let mut follow = FloorFollow {
        attribute: 0x0000_0002,
        landscape_follow: false,
        ..FloorFollow::default()
    };
    struct NoGround;
    impl GroundQuery for NoGround {
        fn height(&mut self, _point: [f32; 3]) -> io::Result<GroundHit> {
            Err(invalid("no cast is expected"))
        }
        fn cross_line(
            &mut self,
            _group: u8,
            _from: [f32; 3],
            _to: [f32; 3],
        ) -> io::Result<Option<CrossSegment>> {
            Err(invalid("no cast is expected"))
        }
    }
    let outcome = movement::character_run_field(
        &mut follow,
        &FloorInput {
            sync_count: 1.0,
            world_position: [0.0, 0.0, 0.0],
            differ: [-8.0, 0.0, 0.0],
            yaw: 0.0,
        },
        &collision,
        &mut NoGround,
    )?;
    require_close(
        outcome.differ[0],
        -8.0,
        0.0,
        "walking away from the overlap is not clipped",
    )?;
    Ok(())
}

/// Event 501/16: Donovitch (collision attribute 2, no row of his own) walks
/// past the wagon's box corner. The debug console dump shows his slot
/// unenrolled while the wagon's row is live, and he walks on.
#[test]
fn an_unenrolled_walker_skips_character_collision() -> io::Result<()> {
    let wagon = [movement::CollisionCandidate {
        slot: 11,
        yaw: 0.855_210_9,
        centre: [-1749.659_3, -0.191_186_9, -3240.848_4],
        volume: movement::WalkVolume {
            centre_x: 0.0,
            height: 210.0,
            centre_z: 60.0,
            radius: 200.786_68,
            half_x: 90.0,
            half_z: 175.0,
            box_shape: true,
        },
    }];
    let walker = movement::CharacterCollision {
        slot: 8,
        yaw: 0.177_4,
        volume: Some(cylinder(37.5, 92.503_65)),
        candidates: &wagon,
        resolve: false,
        enrolled: false,
    };
    struct NoGround;
    impl GroundQuery for NoGround {
        fn height(&mut self, _point: [f32; 3]) -> io::Result<GroundHit> {
            Err(invalid("no cast is expected"))
        }
        fn cross_line(
            &mut self,
            _group: u8,
            _from: [f32; 3],
            _to: [f32; 3],
        ) -> io::Result<Option<CrossSegment>> {
            Err(invalid("no cast is expected"))
        }
    }
    let input = FloorInput {
        sync_count: 1.0,
        world_position: [-1973.132_8, 0.486_228_94, -3306.813_5],
        differ: [0.305_171_88, 0.0, 1.703_369_7],
        yaw: 0.177_4,
    };
    let mut follow = FloorFollow {
        attribute: 0x0000_0002,
        landscape_follow: false,
        ..FloorFollow::default()
    };
    let enrolled = movement::character_run_field(
        &mut follow,
        &input,
        &movement::CharacterCollision {
            enrolled: true,
            ..walker
        },
        &mut NoGround,
    )?;
    require(
        enrolled.differ[0] == 0.0 && enrolled.differ[2] == 0.0,
        "an enrolled walker is stopped at the wagon corner",
    )?;
    let outcome = movement::character_run_field(&mut follow, &input, &walker, &mut NoGround)?;
    require(
        outcome.differ == input.differ,
        "0x002A29F0: no row of its own, no character check",
    )?;
    require(
        outcome.character_contacts == [None, None],
        "and no contact is reported",
    )?;
    Ok(())
}

#[test]
fn a_walker_with_no_volume_reports_the_engines_own_null_arm() -> io::Result<()> {
    let outcome = movement::collision_check_of_chara(
        &movement::CharacterCollision::default(),
        [0.0; 3],
        [5.0, 0.0, 5.0],
        true,
    );
    require(!outcome.blocked, "the null arm answers 0")?;
    require_close(outcome.differ[0], 5.0, 0.0, "and clips nothing")?;
    require(
        outcome
            .diagnostics
            .contains(MovementDiagnostic::CharacterCollisionUnported),
        "and says so",
    )?;
    Ok(())
}

#[test]
fn a_box_volume_stops_an_overlapping_walker() -> io::Result<()> {
    let candidates = [movement::CollisionCandidate {
        slot: 1,
        yaw: 0.0,
        centre: [10.0, 0.0, 0.0],
        volume: movement::WalkVolume {
            box_shape: true,
            half_x: 20.0,
            half_z: 20.0,
            ..cylinder(32.28, 100.0)
        },
    }];
    let collision = movement::CharacterCollision {
        slot: 0,
        yaw: 0.0,
        volume: Some(cylinder(25.0, 168.917)),
        candidates: &candidates,
        resolve: false,
        enrolled: true,
    };
    let outcome = movement::collision_check_of_chara(&collision, [0.0; 3], [5.0, 0.0, 0.0], false);
    require(outcome.blocked, "the overlapping box stops the walk")?;
    require(outcome.hit == Some(1), "the box is recorded as the hit")?;
    require(
        !outcome
            .diagnostics
            .contains(MovementDiagnostic::CharacterBoxCollisionUnported),
        "box geometry is handled",
    )?;
    Ok(())
}

#[test]
fn the_arrival_tail_needs_the_motion_switch_data() -> io::Result<()> {
    let mut with = CharacterMove::new();
    with.alloc_buffer(1, (move_flags::DROP_Y | move_flags::POINT_SPEED) as u8)?;
    with.set_point_data(0, Some([0.0, 0.0, 10.0]), 32, 3, 2.0, 0)?;
    let input = base_input();
    with.move_start(0, 0.0, &input);
    require(
        with.run(&input).motion_data_arrival,
        "0x002B1018: the arrival frame arms the [anim+0xC4] edit",
    )?;

    let mut without = CharacterMove::new();
    without.alloc_buffer(1, (move_flags::DROP_Y | move_flags::POINT_SPEED) as u8)?;
    without.set_point_data(0, Some([0.0, 0.0, 10.0]), 32, 3, 2.0, 0)?;
    let mut blind = base_input();
    blind.motion_switch_present = false;
    without.move_start(0, 0.0, &blind);
    let outcome = without.run(&blind);
    require(
        !outcome.motion_data_arrival,
        "0x002B0FF0: a null [ch+0x74] skips the tail entirely",
    )?;

    let _ = outcome.motion;
    Ok(())
}

#[test]
fn the_land_event_word_issues_three_scripts_lsb_first_behind_attribute_bit_three() -> io::Result<()>
{
    let word = 0x1D70_C900;
    require(
        movement::check_land_event(10, word) == [None, Some(201), Some(112)],
        "0x002B9B78-0x002B9BAC: three bytes, LSB first, zero bytes skipped",
    )?;
    require(
        movement::LAND_EVENT_SCRIPTS == 3,
        "0x002B9BA4 bounds the loop at three",
    )?;
    require(
        movement::LAND_EVENT_SCRIPT_MODE == 3,
        "0x002B9B90: addiu a2, zero, 3",
    )?;

    require(
        movement::check_land_event(2, word) == [None; 3],
        "0x002B9B60: collision attribute bit 3 gates the whole routine",
    )?;

    require(
        movement::check_land_event(10, 0) == [None; 3],
        "0x002B9B54: a zero land-event word starts nothing",
    )?;
    Ok(())
}

#[test]
fn the_follow_off_arm_carries_no_land_event() -> io::Result<()> {
    let mut follow = FloorFollow {
        attribute: 10,
        landscape_follow: false,
        ..FloorFollow::default()
    };
    let input = FloorInput {
        sync_count: 1.0,
        world_position: [0.0, 0.0, 0.0],
        differ: [0.0; 3],
        yaw: 0.0,
    };
    let ground = GroundHit {
        height: 0.0,
        accepted: true,
        payload: 0,
        group: 0,
        land_event: 0xC9,
        camera_payload: 0,
    };
    let mut query = ScriptedGround {
        floor: Vec::new(),
        default: ground,
        segment: None,
        queries: Vec::new(),
    };
    let collision = movement::CharacterCollision {
        slot: 0,
        yaw: 0.0,
        volume: None,
        candidates: &[],
        resolve: false,
        enrolled: false,
    };
    let outcome = movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    require(
        outcome.land_event == 0,
        "0x002BA318: the follow-off arm memsets CHRCOL_CHECKDATA+0x10..+0x40",
    )?;

    follow.landscape_follow = true;
    let outcome = movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    require(
        outcome.hit && outcome.land_event == 0xC9,
        "0x002BA2D0/0x002BA2D4: the cache copy carries +0x1434 into +0x14",
    )?;
    require(
        movement::check_land_event(follow.attribute, outcome.land_event) == [Some(201), None, None],
        "the copied word is what CheckLandEvent reads",
    )?;
    Ok(())
}

#[test]
fn move_pause_asks_for_the_idle_even_when_the_request_id_is_zero() -> io::Result<()> {
    require(
        movement::idle_request_id(1, 3) == 0,
        "an ordinary field walk (real index 3) answers 0",
    )?;
    require(
        movement::idle_request_id(1, 151) == 11,
        "group 5's own idle (real index 1 + 30*5) answers 11",
    )?;
    require(
        movement::idle_request_id(1, 11) == 11,
        "and so does motion 11 outside group 5",
    )?;

    let walking = TickInput {
        idle_request: Some(movement::idle_request_id(1, 3)),
        ..base_input()
    };
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(1, move_flags::POINT_SPEED as u8)?;
    moving.set_point_data(0, Some([0.0, 0.0, 400.0]), 32, 3, 1.0, 0)?;
    moving.move_start(0, 0.0, &walking);

    let paused = moving.move_pause(1, &walking);
    require(
        paused.motion
            == Some(EzMotionRequest {
                request: 0,
                play_speed: 1.0,
                flags: 4,
            }),
        ": the zero id still reaches switch motion ez lasting, with the literal 1.0 and the literal flags byte 4",
    )?;
    require(paused.result == 1, "and the pause flag is set")?;

    let resumed = moving.move_pause(0, &walking);
    require(
        resumed.motion.is_none(),
        "0x002B2318-0x002B234C: the resume raises no switch at all",
    )?;

    let mut cancelling = CharacterMove::new();
    cancelling.alloc_buffer(1, move_flags::POINT_SPEED as u8)?;
    cancelling.set_point_data(0, Some([0.0, 0.0, 400.0]), 32, 3, 1.0, 0)?;
    cancelling.move_start(0, 0.0, &walking);
    let cancelled = cancelling.move_pause(2, &walking);
    require(
        cancelled.motion
            == Some(EzMotionRequest {
                request: 0,
                play_speed: 1.0,
                flags: 4,
            }),
        "0x002B245C/0x002B246C: mode 2's copy of the same call",
    )?;
    require(
        cancelled.motion_data_arrival,
        "and the differ edit that follows it",
    )?;

    let mut motionless = CharacterMove::new();
    motionless.alloc_buffer(1, move_flags::POINT_SPEED as u8)?;
    motionless.set_point_data(0, Some([0.0, 0.0, 400.0]), 32, 0, 1.0, 0)?;
    motionless.move_start(0, 0.0, &walking);
    require(
        motionless.move_pause(1, &walking).motion.is_none(),
        "0x002B2394: [point+0x0B] & 0x3F == 0 skips the switch",
    )?;
    Ok(())
}

/// Debug2B26E8..2B29C8 chooses authored vertices, not interpolated positions.
#[test]
fn move_start_schedule_seek_selects_native_vertex_and_motion_source() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(4, 0)?;
    for i in 0..4 {
        moving.set_point_data(
            i,
            Some([0.0, 0.0, (i * 100) as f32]),
            0,
            3 + i as u8,
            1.0,
            0,
        )?;
    }
    let input = base_input();
    // 5/33.33 < .25 backs the source pointer to point0, index remains1.
    let early = moving.move_start_with_running_word(0x100, 5.0, &input, 1);
    assert_eq!(moving.index(), 1);
    assert_eq!(moving.remaining(), 100.0);
    assert_eq!(early.teleport.unwrap().position, [0.0, 0.0, 0.0]);
    assert_eq!(
        early.motion.unwrap(),
        EzMotionRequest {
            request: 3,
            play_speed: 1.0,
            flags: 7
        }
    );
    assert!(early.stop_running_animation);
    let later = moving.move_start(0x100, 20.0, &input);
    assert_eq!(moving.index(), 2);
    assert_eq!(later.teleport.unwrap().position, [0.0, 0.0, 100.0]);
    assert_eq!(later.motion.unwrap().request, 4);
    let forced = moving.move_start(0x300, 20.0, &input);
    assert_eq!(moving.index(), 1);
    assert_eq!(forced.teleport.unwrap().position, [0.0, 0.0, 0.0]);
    let end = moving.move_start(0, 90.0, &input);
    assert_eq!(moving.index(), -1);
    assert_eq!(end.teleport.unwrap().position, [0.0, 0.0, 300.0]);
    assert_eq!(
        end.motion.unwrap(),
        EzMotionRequest {
            request: 11,
            play_speed: 1.0,
            flags: 1
        }
    );
    Ok(())
}

#[test]
fn move_start_teleport_uses_source_vertex_motion() -> io::Result<()> {
    let mut moving = CharacterMove::new();
    moving.alloc_buffer(2, 0)?;
    moving.set_point_data(0, Some([0.0; 3]), 0, 3, 1.0, 0)?;
    moving.set_point_data(1, Some([100.0, 0.0, 0.0]), 0, 5, 2.0, 0)?;
    let start = moving.move_start(0x100, 0.0, &base_input());
    assert_eq!(moving.index(), 1);
    assert_eq!(
        start.motion.unwrap(),
        EzMotionRequest {
            request: 3,
            play_speed: 1.0,
            flags: 7
        }
    );
    Ok(())
}

// Command_2d post-process 2 with a speed limit (415/1 Leona's turn to Jack,
// control 0x110A8): SetMovePosture 29DE40 starts a one-frame posture move,
// then SetSpeedLimit 29DCB0 (2D1F08, always last) sets +0x0C again. The move
// only drives the target; Run then turns the facing at the limit.
#[test]
fn character_rotate_move_posture_keeps_the_trailing_speed_limit() -> io::Result<()> {
    let from = Posture::from_yaw(0.0);
    let target = Posture::from_yaw(f32::from_bits(0x4017_e9da));
    let speed = f32::from_bits(0x3d8e_fa35);
    let mut rotate = movement::CharacterRotate::new(from);
    rotate.arm(
        movement::RotateCapture::Posture(target),
        1.0,
        2,
        Posture::default(),
        from,
    );
    rotate.set_resolved_target(target);
    rotate.timed_linear(1.0);
    rotate.set_speed_limit(speed, 1.0, None);
    require_close(rotate.run(1.0).yaw, 0.0, 1e-6, "the move's first key")?;
    require_close(rotate.run(1.0).yaw, speed, 1e-4, "one limited step")?;
    let mut frames = 2;
    while (rotate.current.yaw - target.yaw).abs() > 1e-4 {
        rotate.run(1.0);
        frames += 1;
        if frames > 60 {
            return Err(io::Error::other("the limited turn never arrived"));
        }
    }
    // 2.3736 rad at 0.0698 rad a frame: about 34 frames, not one.
    require(frames > 30, "the turn spans the speed limit's frames")?;
    Ok(())
}
