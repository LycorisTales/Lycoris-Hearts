use super::*;
use std::collections::VecDeque;

fn context(y: f32, follows: bool) -> FallContext {
    FallContext {
        main_counter: 5.0,
        handler: Some(RigidHandlerFrame {
            position: NativeQuad::from_f32([0.0, y, 0.0, 1.0]),
            yaw: 0.0,
            world_to_local: crate::dynamics::root_matrix([0.0; 3], [0.0; 3]),
        }),
        character_flags08: if follows { 1 << 19 } else { 0 },
        character_flags0c: 0,
        blocking_owner_present: false,
        collision: Some(CollisionFallView {
            attribute: 2,
            group: 9,
            climb_limit: 100.0,
            last_height: 0.0,
            unlimited_once: false,
            previous_velocity: NativeQuad::IDENTITY,
        }),
        motion_speed: MotionSpeedState::default(),
    }
}

#[derive(Default)]
struct Queries {
    heights: VecDeque<f32>,
    crosses: VecDeque<FallCross>,
    height_points: Vec<NativeQuad>,
    cross_points: Vec<(u32, NativeQuad, NativeQuad)>,
}
impl FallQueries for Queries {
    fn height(&mut self, point: NativeQuad) -> io::Result<f32> {
        self.height_points.push(point);
        self.heights
            .pop_front()
            .ok_or_else(|| unsupported("fixture has no next height"))
    }
    fn cross(&mut self, selector: u32, from: NativeQuad, to: NativeQuad) -> io::Result<FallCross> {
        self.cross_points.push((selector, from, to));
        Ok(self.crosses.pop_front().unwrap_or(FallCross {
            out: to,
            accepted: true,
            selector: 0,
        }))
    }
}
fn armed(velocity: [f32; 4]) -> FallController {
    let mut fall = FallController::fresh();
    fall.inertia = NativeQuad::from_f32(velocity);
    fall.flags = 8;
    fall.drag_scale_bits = 0.0f32.to_bits();
    fall
}

#[test]
fn polar_hit_launch_uses_its_weight_and_moves_up_and_away() -> io::Result<()> {
    let mut fall = FallController::fresh();
    // The gravity scale is the launch weight; the drag scale is the drag.
    fall.gravity_scale_bits = 2.0f32.to_bits();
    fall.drag_scale_bits = 2.0f32.to_bits();
    let pitch = -crate::particles::math::PI / 4.0;
    let yaw = crate::particles::math::HALF_PI;
    fall.set_polar_inertia(100.0, pitch, yaw, true)?;
    assert_eq!(fall.parameter.to_f32(), [pitch, yaw, 0.0, 100.0]);
    let impulse = fall.inertia.to_f32();
    assert!((impulse[0] - 35.35534).abs() < 0.001);
    assert!((impulse[1] + 35.35534).abs() < 0.001);
    assert!(impulse[2].abs() < 0.001);
    assert_eq!(impulse[3], 0.5);
    let mut ctx = context(0.0, false);
    let mut queries = Queries::default();
    // Damage animations own FallStart. The hit only arms the impulse;
    // it must not discard that impulse or start a separate fallback motion.
    assert_eq!(fall.velocity, NativeQuad::IDENTITY);
    fall.start(None, &mut ctx, &mut queries)?;
    assert_eq!(fall.section, 2);
    assert_eq!(fall.flags & 8, 0);
    let mut position = [0.0; 3];
    for _ in 0..4 {
        fall.process(1.0, &mut ctx, &mut queries)?;
        for (lane, delta) in position.iter_mut().zip(fall.output.xyz()) {
            *lane += delta;
        }
    }
    assert!(
        position[0] > impulse[0],
        "horizontal launch did not continue: {position:?}"
    );
    assert!(
        position[1] < impulse[1],
        "upward launch became a ground impact: {position:?}"
    );
    assert!(queries.height_points.is_empty());
    Ok(())
}

#[test]
fn original_damage_a0_preserves_knockdown_phases_and_descent_speed() -> io::Result<()> {
    use crate::combat::script::auxiliary::MotionCommand;
    use crate::commands::DecodedCommand;

    // Jack (disk 1207) and enemy 1008 (disk 1519) from the USA disc, damage
    // motions 16/66.
    for (words, durations) in [
        ([-999.0f32, 10.0, 20.0, 30.0, 40.0], [10.0; 4]),
        ([-999.0f32, 7.0, 17.0, 22.0, 27.0], [7.0, 10.0, 5.0, 5.0]),
    ] {
        let command = DecodedCommand {
            offset: 0x14,
            header: 0x8001_05a0,
            opcode: 0xa0,
            argument: 1,
            operand_count: 5,
            keep_going: true,
            operands: words.map(f32::to_bits).to_vec(),
        };
        let MotionCommand::FallStart(params) = MotionCommand::decode(&command)? else {
            return Err(io::Error::other("damage A0 did not decode as FallStart"));
        };
        let mut ctx = context(-20.0, true);
        ctx.main_counter = 0.0;
        let mut queries = Queries::default();
        queries.heights.push_back(0.0);
        let mut fall = armed([0.0, 1.0, 0.0, 1.0]);
        fall.flags |= 4;
        fall.start(Some(params), &mut ctx, &mut queries)?;

        assert_eq!(fall.durations(), durations);
        assert_eq!(fall.section, 3);
        assert_eq!(fall.flags & 2, 2, "valid timing must preserve bounce");
        // This trajectory reaches the floor in eight simulation steps.
        // Descent spans ten authored frames, not 1009 (Jack) or 1006 (enemy).
        assert_eq!(queries.cross_points.len(), 8);
        assert_eq!(ctx.motion_speed.fall, 10.0 / 8.0);
    }
    Ok(())
}

#[test]
fn fractional_process_uses_rtz_old_velocity_and_future_join() -> io::Result<()> {
    let mut ctx = context(-100.0, false);
    let mut queries = Queries::default();
    let mut fall = armed([3.0, -7.0, 5.0, 1.0]);
    fall.start(None, &mut ctx, &mut queries)?;
    fall.process(0.6, &mut ctx, &mut queries)?;
    assert_eq!(fall.output, NativeQuad::IDENTITY);
    assert_eq!(fall.clock().to_bits(), 0.6f32.to_bits());
    let saved = fall.clone();
    let mut interrupted = fall.clone();
    let mut interrupted_ctx = ctx;
    fall.process(0.6, &mut ctx, &mut queries)?;
    assert_eq!(
        fall.output.xyz(),
        [3.0, -7.0, 5.0],
        "position advances by the pre-gravity velocity"
    );
    assert!(fall.velocity.lane(1) > -7.0);
    interrupted.process(0.6, &mut interrupted_ctx, &mut queries)?;
    assert_eq!(fall, interrupted);
    let mut two = saved;
    let mut two_ctx = interrupted_ctx;
    let mut one = two.clone();
    let mut one_ctx = two_ctx;
    two.process(2.0, &mut two_ctx, &mut queries)?;
    one.process(1.0, &mut one_ctx, &mut queries)?;
    one.process(1.0, &mut one_ctx, &mut queries)?;
    assert_eq!(two.accumulated, one.accumulated);
    assert_eq!(two.velocity, one.velocity);
    // Each float add/sub store is kept. Equal total sync with different
    // Run partitions does not promise equal rounded fractional clock bits.
    assert_eq!(two.clock_bits, 0x3f19_9998);
    assert_eq!(one.clock_bits, 0x3f19_999a);
    assert_eq!(two_ctx, one_ctx);
    Ok(())
}

#[test]
fn landing_reloads_collision_climb_and_does_not_immediately_rearm() -> io::Result<()> {
    let mut fall = FallController::fresh();
    fall.section = 3;
    fall.velocity = NativeQuad::from_f32([4.0, 2.0, 6.0, 1.0]);
    let mut ctx = context(-0.05, true);
    ctx.collision.as_mut().unwrap().climb_limit = 0.0;
    let mut reads = 0;
    assert_eq!(
        fall.check_start_with_motion(
            &mut ctx,
            &mut || {
                reads += 1;
                Err(unsupported("unexpected motion"))
            },
            &mut Queries::default()
        )?,
        None
    );
    assert_eq!(fall.section, 0);
    assert_eq!(fall.flags & 1, 1);
    assert_eq!(fall.velocity, NativeQuad::IDENTITY);
    assert_eq!(ctx.collision.unwrap().climb_limit, 100.0);
    assert_eq!(reads, 0);
    Ok(())
}

#[test]
fn automatic_kind1_present_queues_without_start_and_missing_starts_immediately() -> io::Result<()> {
    for present in [true, false] {
        let mut fall = FallController::fresh();
        let mut ctx = context(-150.0, false);
        let mut queries = Queries::default();
        let request = fall.check_start(
            &mut ctx,
            AutomaticMotion {
                kind: 1,
                clip7: Some(present),
            },
            &mut queries,
        )?;
        assert_eq!(
            request,
            if present {
                Some(MotionGroupRequest {
                    motion: 3,
                    group: 0,
                    priority: 8,
                    speed: 1.0,
                    flags: 0x16,
                })
            } else {
                None
            }
        );
        // fast_sincosf's cos(0) is its polynomial's 0x3F80001E, not 1.
        let [cos, _] = crate::particles::math::fast_sincos(0.0);
        assert_eq!(fall.inertia.xyz(), [0.0, -7.0, ee::mul(5.0, cos)]);
        assert_eq!(ctx.collision.unwrap().climb_limit, 0.0);
        assert_eq!(fall.section, if present { 0 } else { 2 });
        assert_eq!(fall.flags & 8, if present { 8 } else { 0 });
        assert!(queries.height_points.is_empty());
        assert!(queries.cross_points.is_empty());
    }
    Ok(())
}

#[test]
fn uncapped_jump_down_descends_by_the_three_unit_divisor() -> io::Result<()> {
    // f1 is stored, still the 3.0 divisor, when the speed is <= 1.5.
    let mut fall = FallController::fresh();
    fall.set_jump_speed(2.0);
    let mut ctx = context(-30.0, true);
    let mut queries = Queries::default();
    queries.heights.push_back(0.0);
    fall.change_section(12, &mut ctx, &mut queries)?;
    assert_eq!(fall.jump_term(), 3.0);
    assert_eq!(ctx.motion_speed.fall, ee::div(2.0, 10.0));
    fall.process(1.0, &mut ctx, &mut queries)?;
    assert_eq!(fall.output.lane(1), 3.0);
    Ok(())
}

#[test]
fn clamped_collision_velocity_starts_a_fall_instead_of_refusing() -> io::Result<()> {
    // A sync-0 Collision velocity lane is the EE's 0x7FFFFFFF. The normalization's
    // sum saturates, so X stays far past unit length, and x15 keeps it a
    // number: no lane is ever an IEEE infinity or NaN to refuse.
    let mut fall = FallController::fresh();
    let mut ctx = context(-150.0, false);
    ctx.collision.as_mut().unwrap().previous_velocity = NativeQuad([0x7fff_ffff, 0, 0, 0]);
    let motion = AutomaticMotion {
        kind: 3,
        clip7: Some(false),
    };
    fall.check_start(&mut ctx, motion, &mut Queries::default())?;
    let huge = f32::from_bits(0x7fff_ffff);
    let x = ee::mul(ee::mul(huge, ee::rsqrt(1.0, ee::mul(huge, huge))), 15.0);
    assert!(x.is_finite() && x > 15.0);
    assert_eq!(fall.inertia.0, [x.to_bits(), 0, 0, 0]);
    Ok(())
}
