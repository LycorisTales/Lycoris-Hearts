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
fn polar_hit_launch_uses_native_weight_and_moves_up_and_away() -> io::Result<()> {
    let mut fall = FallController::fresh();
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
fn zero_weight_polar_hit_preserves_inertia_and_suppresses_one_start() -> io::Result<()> {
    let mut fall = armed([1.0, -2.0, 3.0, 1.0]);
    let before = fall.clone();
    // USA2B2CF4 branches before reading the supplied polar operands.
    fall.set_polar_inertia(f32::NAN, f32::NAN, f32::NAN, true)?;
    assert_eq!(fall.inertia, before.inertia);
    assert_eq!(fall.parameter, before.parameter);
    assert_eq!(fall.flags, before.flags | 16);
    fall.start(None, &mut context(0.0, false), &mut Queries::default())?;
    assert_eq!(fall.flags, before.flags);
    assert_eq!(fall.velocity, before.velocity);
    fall.drag_scale_bits = 1.0f32.to_bits();
    fall.set_polar_inertia(10.0, 0.0, 0.0, false)?;
    assert_eq!(fall.flags & (4 | 8 | 16), 8);
    Ok(())
}

#[test]
fn fresh_clear_and_destructor_keep_native_undefined_and_unwritten_fields() {
    let mut fall = FallController::fresh();
    assert_eq!(fall.definition_mask, 0);
    fall.accumulated = NativeQuad([1, 2, 3, 4]);
    fall.jump_speed_bits = 0x8000_0000;
    fall.jump_term_bits = 0x3e00_0000;
    fall.gravity_scale_bits = 2.0f32.to_bits();
    fall.drag_scale_bits = 3.0f32.to_bits();
    fall.definition_mask = 7;
    fall.flags = 63;
    fall.section = 12;
    let mut ctx = context(0.0, false);
    ctx.character_flags0c = 0x7ff;
    ctx.motion_speed.fall = 2.0;
    ctx.motion_speed.restore = 0.75;
    fall.clear(&mut ctx);
    assert_eq!(fall.accumulated, NativeQuad([1, 2, 3, 4]));
    assert_eq!(
        (fall.jump_speed_bits, fall.jump_term_bits),
        (0x8000_0000, 0x3e00_0000)
    );
    assert_eq!(
        (fall.gravity_scale_bits, fall.drag_scale_bits),
        (2.0f32.to_bits(), 3.0f32.to_bits())
    );
    assert_eq!(fall.definition_mask, 7);
    assert_eq!((fall.section, fall.flags, fall.clock_bits), (0, 0, 0));
    assert_eq!(fall.velocity, NativeQuad::IDENTITY);
    assert_eq!(ctx.character_flags0c, 0x7ff & !33);
    assert_eq!(
        (ctx.motion_speed.fall, ctx.motion_speed.restore),
        (0.0, 0.75)
    );
}

#[test]
fn start_parent_one_shot_and_unarmed_gates_do_not_query_or_consume_arm() -> io::Result<()> {
    let mut queries = Queries::default();
    let mut ctx = context(0.0, true);
    let mut fall = armed([0.0, -7.0, 5.0, 1.0]);
    let before = fall.clone();
    ctx.blocking_owner_present = true;
    fall.start(Some([15.0, 50.0, -1.0, -1.0]), &mut ctx, &mut queries)?;
    assert_eq!(fall, before);
    ctx.blocking_owner_present = false;
    fall.flags |= 16;
    fall.start(None, &mut ctx, &mut queries)?;
    assert_eq!(fall, before, "the inhibit bit alone is consumed");
    fall.flags = 0;
    let before = fall.clone();
    fall.start(Some([15.0, 50.0, -1.0, -1.0]), &mut ctx, &mut queries)?;
    ctx.main_counter = f32::NAN;
    fall.start(
        Some([f32::INFINITY, f32::NAN, f32::NEG_INFINITY, -1.0]),
        &mut ctx,
        &mut queries,
    )?;
    assert_eq!(fall, before);
    assert!(queries.cross_points.is_empty());
    assert!(queries.height_points.is_empty());
    Ok(())
}

#[test]
fn authored_start_uses_live_counter_and_copies_quad_before_selector_alias() -> io::Result<()> {
    let mut ctx = context(-20.0, false);
    let mut queries = Queries::default();
    let mut fall = armed([0.0, -7.0, 5.0, 1.0]);
    fall.flags |= 4;
    fall.start(Some([15.0, 50.0, -1.0, -1.0]), &mut ctx, &mut queries)?;
    assert_eq!(fall.durations(), [10.0, 35.0, -1.0, -1.0]);
    assert_eq!(fall.velocity.0[3], 1.0f32.to_bits());
    assert_eq!(fall.inertia.0[3], 1.0f32.to_bits() | 9);
    assert_eq!(fall.selector(), 9);
    assert_eq!(
        fall.flags & 10,
        0,
        "invalid later interval clears bounce and Start consumes arm"
    );
    assert_eq!(fall.section, 2);
    assert_eq!(fall.clock(), 0.0);
    assert_eq!(ctx.character_flags0c & 33, 1);
    assert_eq!(ctx.collision.unwrap().climb_limit, 0.0);
    assert!(ctx.motion_speed.fall > 0.0);
    assert!(queries.height_points.is_empty());
    assert!(queries.cross_points.is_empty());
    Ok(())
}

#[test]
fn original_damage_a0_preserves_knockdown_phases_and_descent_speed() -> io::Result<()> {
    use crate::combat::script::auxiliary::MotionCommand;
    use crate::commands::DecodedCommand;

    // USA Jack (disk1207) and enemy1008 (disk1519), damage motions 16/66.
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
        // This trajectory reaches the floor in eight native simulation steps.
        // Descent spans ten authored frames, not 1009 (Jack) or 1006 (enemy).
        assert_eq!(queries.cross_points.len(), 8);
        assert_eq!(ctx.motion_speed.fall, 10.0 / 8.0);
    }
    Ok(())
}

#[test]
fn valid_negative_timestamps_use_native_order_comparison() -> io::Result<()> {
    let mut ctx = context(0.0, false);
    ctx.main_counter = -5.0;
    let mut queries = Queries::default();
    let mut fall = armed([0.0, -1.0, 0.0, 1.0]);
    fall.flags |= 4;
    fall.start(Some([-4.0, -3.0, -2.0, -1.0]), &mut ctx, &mut queries)?;
    assert_eq!(fall.durations(), [1.0; 4]);
    assert_eq!(fall.flags & 2, 2);
    Ok(())
}

#[test]
fn zero_vertical_start_preserves_section_durations_and_selector() -> io::Result<()> {
    let mut ctx = context(0.0, true);
    let mut queries = Queries::default();
    let mut fall = armed([3.0, 0.0, 4.0, 1.0]);
    fall.section = 11;
    fall.set_selector(0x7c);
    let selector = fall.inertia.0[3];
    ctx.main_counter = f32::NAN;
    fall.start(
        Some([f32::INFINITY, f32::NAN, -1.0, -1.0]),
        &mut ctx,
        &mut queries,
    )?;
    assert_eq!(fall.section, 11);
    assert_eq!(fall.durations(), [-1.0; 4]);
    assert_eq!(fall.inertia.0[3], selector);
    assert_eq!(fall.velocity.0[3], selector);
    assert_eq!(fall.accumulated, NativeQuad::IDENTITY);
    assert_eq!(fall.definition_mask, DEFINED_ACCUMULATED);
    assert!(queries.height_points.is_empty());
    assert!(queries.cross_points.is_empty());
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
    // Native keeps each float add/sub store. Equal total sync with different
    // Run partitions does not promise equal rounded fractional clock bits.
    assert_eq!(two.clock_bits, 0x3f19_9998);
    assert_eq!(one.clock_bits, 0x3f19_999a);
    assert_eq!(two_ctx, one_ctx);
    Ok(())
}

#[test]
fn controller_pause_bit_preserves_output_clock_and_all_context() -> io::Result<()> {
    let mut fall = armed([1.0, -1.0, 1.0, 1.0]);
    fall.flags |= 32;
    fall.output = NativeQuad::from_f32([2.0, 3.0, 4.0, 1.0]);
    fall.clock_bits = 0.75f32.to_bits();
    let before = fall.clone();
    let mut ctx = context(0.0, true);
    let before_ctx = ctx;
    fall.process(f32::NAN, &mut ctx, &mut Queries::default())?;
    assert_eq!(fall, before);
    assert_eq!(ctx, before_ctx);
    Ok(())
}

#[test]
fn prediction_pretest_has_one_denominator_without_an_iteration() -> io::Result<()> {
    let fall = FallController::fresh();
    let ctx = context(0.0, true);
    let mut queries = Queries::default();
    assert_eq!(fall.progress_to_over(&ctx, false, 0.0, &mut queries)?, 1.0);
    assert_eq!(fall.progress_to_over(&ctx, true, 0.0, &mut queries)?, 1.0);
    assert!(queries.cross_points.is_empty());
    assert!(queries.height_points.is_empty());
    Ok(())
}

#[test]
fn prediction_cross_changes_nonzero_threshold_and_reloads_rejected_selector() -> io::Result<()> {
    let mut fall = FallController::fresh();
    fall.drag_scale_bits = 0;
    fall.velocity = NativeQuad::from_f32([0.0, 1.0, 0.0, 1.0]);
    let ctx = context(0.0, true);
    let mut queries = Queries::default();
    queries.crosses.push_back(FallCross {
        out: NativeQuad::from_f32([99.0, 0.5, 99.0, 1.0]),
        accepted: true,
        selector: 7,
    });
    assert_eq!(
        fall.progress_to_over(&ctx, true, 3.0, &mut queries)?,
        1.0,
        "Cross outY replaces threshold, never positionY"
    );
    fall.velocity = NativeQuad::from_f32([0.0, -1.0, 0.0, 1.0]);
    fall.set_selector(5);
    let mut queries = Queries::default();
    queries.crosses.push_back(FallCross {
        out: NativeQuad::from_f32([99.0, -999.0, 99.0, 1.0]),
        accepted: false,
        selector: 7,
    });
    assert_eq!(fall.progress_to_over(&ctx, false, 0.0, &mut queries)?, 2.0);
    assert_eq!(
        queries
            .cross_points
            .iter()
            .map(|row| row.0)
            .collect::<Vec<_>>(),
        [0x405, 0x407]
    );
    assert_eq!(
        queries.cross_points[1].1.lane(0),
        0.0,
        "rejection does not adopt outXZ"
    );
    Ok(())
}

#[test]
fn descending_anim_speed_reads_initial_height_before_prediction_cross() -> io::Result<()> {
    let mut fall = FallController::fresh();
    fall.duration_bits[1] = 12.0f32.to_bits();
    fall.velocity = NativeQuad::from_f32([0.0, 1.0, 0.0, 1.0]);
    fall.drag_scale_bits = 0;
    let mut ctx = context(0.0, true);
    let mut queries = Queries::default();
    queries.heights.push_back(3.0);
    queries.crosses.push_back(FallCross {
        out: NativeQuad::from_f32([0.0, 0.5, 0.0, 1.0]),
        accepted: true,
        selector: 1,
    });
    fall.change_section(3, &mut ctx, &mut queries)?;
    assert_eq!(ctx.motion_speed.fall, 12.0);
    assert_eq!(queries.height_points, [ctx.handler.unwrap().position]);
    assert_eq!(queries.cross_points.len(), 1);
    Ok(())
}

#[test]
fn jump_speed_cap_retains_term_on_nonpositive_speed_and_clears_on_negative_distance()
-> io::Result<()> {
    let mut fall = FallController::fresh();
    let mut ctx = context(0.0, false);
    let mut queries = Queries::default();
    fall.set_jump_speed(2.0);
    queries.heights.push_back(3.0);
    fall.change_section(12, &mut ctx, &mut queries)?;
    assert_eq!(ctx.motion_speed.fall, 1.5);
    assert_eq!(fall.jump_term(), 2.25);
    fall.set_jump_speed(0.0);
    fall.change_section(12, &mut ctx, &mut queries)?;
    assert_eq!(ctx.motion_speed.fall, 0.0);
    assert_eq!(fall.jump_term(), 2.25);
    fall.set_jump_speed(2.0);
    queries.heights.push_back(-1.0);
    fall.change_section(12, &mut ctx, &mut queries)?;
    assert_eq!(fall.jump_term_bits, 0);
    assert_eq!(queries.height_points.len(), 2);
    Ok(())
}

#[test]
fn option_early_gates_clear_contact_without_reading_lazy_motion_or_ground() -> io::Result<()> {
    for gate in 0..4 {
        let mut fall = FallController::fresh();
        fall.flags = 1;
        let mut ctx = context(-200.0, true);
        match gate {
            0 => ctx.blocking_owner_present = true,
            1 => ctx.character_flags0c |= 1 << 10,
            2 => ctx.collision.as_mut().unwrap().unlimited_once = true,
            _ => ctx.collision.as_mut().unwrap().last_height = f32::from_bits(0xcb18_9680),
        }
        let mut queries = Queries::default();
        let mut reads = 0;
        let result = fall.check_start_with_motion(
            &mut ctx,
            &mut || {
                reads += 1;
                Err(unsupported("must not read motion"))
            },
            &mut queries,
        )?;
        assert_eq!(result, None);
        assert_eq!(fall.flags & 1, 0);
        assert_eq!(reads, 0);
        assert!(queries.height_points.is_empty());
        assert!(queries.cross_points.is_empty());
    }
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
        assert_eq!(fall.inertia.xyz(), [0.0, -7.0, 5.0]);
        assert_eq!(ctx.collision.unwrap().climb_limit, 0.0);
        assert_eq!(fall.section, if present { 0 } else { 2 });
        assert_eq!(fall.flags & 8, if present { 8 } else { 0 });
        assert!(queries.height_points.is_empty());
        assert!(queries.cross_points.is_empty());
    }
    Ok(())
}

#[test]
fn automatic_kind3_caps_full_collision_quad_and_already_armed_skips_clip_qualification()
-> io::Result<()> {
    let mut fall = FallController::fresh();
    let mut ctx = context(-150.0, false);
    ctx.collision.as_mut().unwrap().previous_velocity =
        NativeQuad::from_f32([0.0, -40.0, 30.0, 2.0]);
    let mut queries = Queries::default();
    let request = fall.check_start(
        &mut ctx,
        AutomaticMotion {
            kind: 3,
            clip7: Some(true),
        },
        &mut queries,
    )?;
    assert!(request.is_some());
    let capped = fall.inertia.to_f32();
    assert_eq!(capped[0], 0.0);
    assert!((capped[1] + 12.0).abs() < 0.00001 && (capped[2] - 9.0).abs() < 0.00001);
    assert!(
        (capped[3] - 0.6).abs() < 0.000001,
        "cap scales the full source quad, including W"
    );
    assert_eq!(fall.flags & 8, 8);
    ctx.collision.as_mut().unwrap().climb_limit = 100.0;
    let before = fall.clone();
    assert_eq!(
        fall.check_start(
            &mut ctx,
            AutomaticMotion {
                kind: 3,
                clip7: None
            },
            &mut queries
        )?,
        None
    );
    assert_eq!(fall, before);
    assert_eq!(ctx.collision.unwrap().climb_limit, 0.0);
    Ok(())
}

#[test]
fn prediction_and_process_have_explicit_budget_refusals() {
    let mut fall = FallController::fresh();
    fall.velocity = NativeQuad::from_f32([0.0, -1.0, 0.0, 1.0]);
    fall.drag_scale_bits = f32::MAX.to_bits();
    let ctx = context(-1.0, false);
    let mut queries = Queries::default();
    assert_eq!(
        fall.progress_to_over(&ctx, true, 0.0, &mut queries)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    let mut ctx = ctx;
    assert_eq!(
        fall.process((MAX_FALL_STEPS + 1) as f32, &mut ctx, &mut queries)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
}
