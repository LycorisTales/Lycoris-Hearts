use lycoris_engine::movement::{
    self, AutoRate, CharacterMove, CrossSegment, EzMotionRequest, FloorFollow, FloorInput,
    GroundHit, GroundQuery, MovementDiagnostic, TickInput, move_flags,
};
use lycoris_engine::placement::Posture;
use std::io;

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
    require(outcome.result == 0, "the move start is accepted")?;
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
        "the move holds the root magnitude",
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

/// A whole one-leg walk, hand-derived: two units a frame down `+Z` to a point
/// 100 units away with a 32-unit arrival radius.
#[test]
fn a_straight_walk_steps_arrives_and_hands_off() -> io::Result<()> {
    let mut moving = point_speed_walk([0.0, 0.0, 100.0], 2000, 32)?;
    let mut input = base_input();
    let start = moving.move_start(0, 0.0, &input);
    require(start.result == 0, "the move start is accepted")?;
    require(start.motion.is_none(), "motion id 0 asks for no clip")?;
    require(moving.state() == 1, "state 1")?;

    // Frame 1: remaining 100 > 32, so a full 2.0 step down +Z.
    let outcome = moving.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    assert_eq!(world[2].to_bits(), 0x4000_003c);
    require_close(world[0], 0.0, 1e-6, "no lateral drift")?;
    require_close(outcome.remaining, 100.0, 1e-4, "the remaining distance")?;
    require(
        outcome.posture.is_some(),
        "the posture yaw is written every frame",
    )?;
    require(
        !outcome
            .diagnostics
            .contains(MovementDiagnostic::TrigonometrySubstituted),
        "movement uses the ordered trigonometric lanes",
    )?;
    input.position = world;

    // Frames 2..34 carry him to z = 68, where the remaining distance is
    // just inside the arrival radius and the walk hands over.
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
    require_close(input.position[2], 68.00042, 1e-5, "the arrival position")?;
    require(moving.state() == 2, "the transition re-armed the halfword")?;
    require(moving.index() == -1, "the point index is -1")?;
    // frames = remaining / max(speed, 1.0) = 32 / 2.
    require_close(
        moving.transition_frames(),
        15.99979,
        1e-5,
        "transition frames",
    )?;

    let outcome = moving.run(&input);
    let world = outcome
        .world_position
        .ok_or_else(|| invalid("a world position"))?;
    require_close(world[2], 72.00041, 1e-5, "second transition sample")?;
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
    assert_eq!(
        outcome
            .world_position
            .ok_or_else(|| invalid("a world position"))?[2]
            .to_bits(),
        0x4000_003c
    );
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
    assert_eq!(world[2].to_bits(), 0x4000_003c);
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
    assert_eq!(world[2].to_bits(), 0x4015_559a);
    require(
        outcome.motion
            == Some(EzMotionRequest {
                request: 3,
                play_speed: 1.2,
                flags: 0x46,
            }),
        "the point move re-issues the point's motion at speed/1000 with mflags|0x40",
    )?;
    require(!outcome.motion_data_arrival, "not the finish frame")?;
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
    require(!moving.running(), "and clears the running flag")?;
    require(moving.index() == -1, "and the point index")?;
    require(cancelled.motion_data_arrival, "with the arrival edit")?;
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
    // The slide is the cross-vector arm: no diagnostic.
    require(
        answer.diagnostics.is_empty(),
        "the slide arm reports nothing",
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
/// the collision data's descent limit a frame.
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
    require_close(follow.last_height, 86.0, 1e-3, "the follow's last height")?;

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
    // limit, and one frame of the collision flags' bit 0 lets it through.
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
    require(off.last_height == movement::FOLLOW_OFF_HEIGHT, "sentinel")?;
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

#[test]
fn character_rotate_wraparound_keeps_the_short_quaternion_arc() -> io::Result<()> {
    let mut rotate = movement::CharacterRotate::new(Posture::from_yaw(170.0_f32.to_radians()));
    rotate.set_chara_posture_smooth(Posture::from_yaw(-170.0_f32.to_radians()));
    rotate.rate = 0.5;
    // The fast slerp takes its angle from the polynomial fast acos, so the
    // halfway point is that approximation, not the ideal pi.
    require_close(
        rotate.run(1.0).yaw.abs(),
        std::f32::consts::PI,
        2e-5,
        "halfway rear",
    )?;
    require_close(
        rotate.run(1.0).yaw.to_degrees(),
        -175.0,
        0.002,
        "second half",
    )?;
    Ok(())
}

#[test]
fn character_rotate_speed_limit_survives_capture_expiry_and_matches_reference() -> io::Result<()> {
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
        39.998_65,
        0.003,
        "the quaternion yaw",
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
        "the manager names the character hit",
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

#[test]
fn the_land_event_word_issues_three_scripts_lsb_first_behind_attribute_bit_three() -> io::Result<()>
{
    let word = 0x1D70_C900;
    require(
        movement::check_land_event(10, word) == [None, Some(201), Some(112)],
        "three bytes, LSB first, zero bytes skipped",
    )?;
    require(
        movement::LAND_EVENT_SCRIPTS == 3,
        "the loop is bounded at three",
    )?;
    require(
        movement::LAND_EVENT_SCRIPT_MODE == 3,
        "each script starts in mode 3",
    )?;

    require(
        movement::check_land_event(2, word) == [None; 3],
        "collision attribute bit 3 gates the whole check",
    )?;

    require(
        movement::check_land_event(10, 0) == [None; 3],
        "a zero land-event word starts nothing",
    )?;
    Ok(())
}

/// The move-start schedule chooses authored vertices, not interpolated
/// positions.
#[test]
fn move_start_schedule_seek_selects_authored_vertex_and_motion_source() -> io::Result<()> {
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
fn straight_motion_runs_the_last_fractional_step_before_release() {
    let mut moving = CharacterMove::default();
    assert!(moving.straight_move(movement::straight_set_param(
        [0.2, 0., 0., 1.],
        None,
        None,
        None,
        1.
    )));
    let input = base_input();
    for _ in 0..6 {
        assert_eq!(moving.run(&input).state, movement::move_state::STRAIGHT);
    }
    assert_eq!(moving.run(&input).state, movement::move_state::IDLE);
}

#[test]
fn zero_angle_basis_preserves_root_displacement() {
    let delta = [1., -2., 4.];
    assert_eq!(movement::rotate_local_step(delta, 0., 0.), delta);
}
