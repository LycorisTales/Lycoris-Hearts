use lycoris_engine::complement::{
    CHAIN_TRANSITION_BLEND, CharacterAnim, ClipFacts, Command23, EZ_LASTING_DEFAULT_BLEND,
    FIELD_MOTION_SUBTABLES, NO_PENDING_BLEND, ParkError, RING_SLOTS, SUB_WRAP_LIMIT, SubAnimation,
    SubAnimationData, SubParkError, SwitchArm, SwitchRequest, TickState, VelocityRamp, behaviour,
    ez_blend_frames, pending_blend_flags, running_flags, transition_row,
};
use std::io;
use std::path::PathBuf;

#[test]
fn field_motion_presence_selects_authored_start_cycle_and_stop_branches() {
    use lycoris_engine::complement::field_locomotion_plan as plan;
    // Same request and current idle, with and without the optional start.
    assert_eq!(
        plan(1, 0, 2, 0, 0x40, 0x11, 0x11, false).map(|p| p.row.start_motion),
        Some(2)
    );
    assert_eq!(
        plan(1, 0, 2, 0, 0x40, 2, 2, false).map(|p| (p.row.start_motion, p.row.blend_frames)),
        Some((3, 4))
    );
    // A continued walk in the same group waits for the finite half's end,
    // then alternates.
    assert!(plan(3, 0, 2, 0, 0x40, 1, 1, false).is_none());
    assert_eq!(
        plan(3, 0, 2, 0, 0x40, 1, 1, true).map(|p| p.row.start_motion),
        Some(4)
    );
    assert_eq!(
        plan(3, 0, 2, 0, 0x40, 2, 2, true).map(|p| p.row.start_motion),
        Some(3)
    );
    // A different requested group is not the same-cycle arm above. The table
    // row's bit 4 reaches the new animation; it is not a transition gate.
    assert_eq!(
        plan(3, 2, 2, 1, 0x40, 1, 1, false).map(|p| {
            (
                p.row.start_motion,
                p.row.blend_flags,
                p.row.blend_frames,
                p.group,
            )
        }),
        Some((4, 5, 4, 1))
    );
    assert_eq!(
        plan(4, 1, 2, 2, 0x40, 1, 1, false).map(|p| {
            (
                p.row.start_motion,
                p.row.blend_flags,
                p.row.blend_frames,
                p.group,
            )
        }),
        Some((3, 5, 4, 2))
    );

    assert_eq!(
        plan(3, 0, 1, 0, 0x40, 0, 0, false).map(|p| (p.row.start_motion, p.row.blend_frames)),
        Some((1, 10))
    );
    assert_eq!(
        plan(3, 0, 1, 0, 0x40, 4, 4, false).map(|p| (p.row.start_motion, p.row.blend_frames)),
        Some((5, 10))
    );
    for presence in [8, 12] {
        assert_eq!(
            plan(3, 0, 1, 0, 0x40, presence, presence, false)
                .map(|p| (p.row.start_motion, p.row.blend_flags)),
            Some((6, 4))
        );
    }
    assert_eq!(
        plan(6, 0, 1, 0, 0x40, 12, 12, true).map(|p| p.row.start_motion),
        Some(1)
    );
}

#[test]
fn forced_field_return_accepts_a_direct_clip_outside_the_transition_table() {
    use lycoris_engine::complement::field_locomotion_plan_on_slot as plan;
    for now in [12, 24, 29] {
        for same_slot in [false, true] {
            let forced = plan(now, 0, 1, 0, 1, 0, 0, false, same_slot).unwrap();
            assert_eq!(
                (
                    forced.row.start_motion,
                    forced.row.blend_flags,
                    forced.row.blend_frames,
                    forced.group
                ),
                (1, 0, 0, 0)
            );
            assert!(plan(now, 0, 1, 0, 0, 0, 0, false, same_slot).is_none());
            assert!(plan(now, 0, 0, 0, 1, 0, 0, false, same_slot).is_none());
            assert!(plan(now, 0, 1, 0, 1, 0, 0, true, same_slot).is_none());
        }
    }
}

/// Event 419/4 tick 1035: Jack plays direct clip 3 from slot 3, then the
/// script asks for a forced stand (Command23 flags 7) with a 20-frame blend.
/// The forced request reads row zero, so CheckNoMotion leaves StartingProcess's
/// pending blend alone. A real stop request that finds no stop clip is
/// rewritten to stand with flags 2 and 10 frames, pending or not.
#[test]
fn a_pending_blend_survives_unless_check_no_motion_rewrites_the_row() {
    use lycoris_engine::complement::field_locomotion_plan_pending as plan;
    let twenty = pending_blend_flags(20.0);
    let forced = plan(3, 0, 1, 0, 7, 1, 1, false, false, twenty).unwrap();
    assert_eq!(
        (
            forced.row.start_motion,
            forced.row.blend_flags,
            forced.row.blend_frames
        ),
        (1, 1, 20)
    );
    assert_eq!(
        ez_blend_frames(7, forced.row.blend_flags, forced.row.blend_frames),
        20.0
    );

    for (presence, start) in [(0, 1), (4, 5)] {
        let stop = plan(3, 0, 1, 0, 0x40, presence, presence, false, false, twenty).unwrap();
        assert_eq!(
            (
                stop.row.start_motion,
                stop.row.blend_flags,
                stop.row.blend_frames
            ),
            (start, 2, 10)
        );
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

fn close(got: f32, want: f32, tolerance: f32, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: got {got}, want {want}"
    );
}

fn facts(length: f32) -> ClipFacts {
    ClipFacts {
        length,
        root_position_type: Some(2),
        root_rotation_type: Some(3),
        root_velocity: [0.0; 3],
        had_controller: true,
    }
}

fn direct(index: u32, blend: f32) -> lycoris_engine::complement::AnimationRequest {
    lycoris_engine::complement::AnimationRequest {
        index,
        slot: 3,
        behaviour: behaviour::REPLACE,
        blend,
        ..Default::default()
    }
}

#[test]
fn command_23_keeps_its_register_defaults_and_the_bit_two_rule() {
    let bare = Command23 {
        animation_word: 0x0400_0001,
        behaviour_word: 6,
        ..Default::default()
    };
    assert_eq!(bare.floats(), (0.0, 0.0, 0.0, 1.0));
    // Only +0x18 (anim_float_a) is a blend; +0x0C is a start frame, +0x10 an
    // end frame, +0x14 the play speed.
    let full = Command23 {
        animation_word: 0x0400_0001,
        behaviour_word: 6,
        optional_float0: Some(10.0),
        optional_float2: Some(60.0),
        play_speed: Some(0.5),
        extra: Some(-1),
        ..Default::default()
    };
    assert_eq!(full.floats(), (10.0, 0.0, 60.0, 0.5));

    let both = Command23 {
        optional_float0: Some(10.0),
        optional_float1: Some(4.0),
        ..full
    };
    assert_eq!(both.floats(), (0.0, 4.0, 60.0, 0.5));

    match full.request() {
        SwitchRequest::Direct(request) => {
            assert_eq!(request.index, 1);
            assert_eq!(request.slot, 3);
            assert_eq!(request.behaviour, 6);
            assert_eq!(request.repeats, -1);
            close(request.blend, 10.0, 0.0, "direct blend");
            close(request.play_speed, 0.5, 0.0, "direct speed");
        }
        other => panic!("expected the direct arm, got {other:?}"),
    }
    // Byte 3 zero is the Ez arm; the script's non-zero float becomes the
    // pending [msd+0x374] that overrides the 10-frame default.
    let ez = Command23 {
        animation_word: 0x0000_0002,
        behaviour_word: 4,
        optional_float0: Some(-6.0),
        ..Default::default()
    };
    match ez.request() {
        SwitchRequest::Ez(request) => {
            assert_eq!(request.request, 2);
            assert_eq!(request.flags, 4);
            assert_eq!(request.pending_blend, Some(-6.0));
        }
        other => panic!("expected the Ez arm, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// SetAnimation: parking
// ---------------------------------------------------------------------------

#[test]
fn set_animation_parks_or_rejects_the_way_the_engine_does() -> io::Result<()> {
    let mut anim = CharacterAnim::new();

    assert_eq!(
        anim.set_animation(lycoris_engine::complement::AnimationRequest {
            slot: 9,
            index: 1,
            ..Default::default()
        }),
        Err(ParkError::SlotOutOfRange)
    );
    assert_eq!(
        anim.set_animation(lycoris_engine::complement::AnimationRequest {
            slot: 0,
            index: 0,
            ..Default::default()
        }),
        Err(ParkError::ZeroIndex)
    );

    let mut with_start = direct(1, 10.0);
    with_start.start_frame = 4.0;
    anim.set_animation(with_start).map_err(io::Error::from)?;
    anim.advance(1.0);
    let outcome = anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    close(outcome.blend, 0.0, 0.0, "start frame cancels the blend");
    close(outcome.counter, 4.0, 0.0, "a cut starts at the start frame");
    assert!(!outcome.stamp_complement);

    // The ring is eight blocks; the ninth park is refused (returns -1).
    let mut anim = CharacterAnim::new();
    for index in 1..=RING_SLOTS as u32 {
        let mut request = direct(index, 0.0);
        request.behaviour = 0;
        anim.set_animation(request).map_err(io::Error::from)?;
    }
    assert_eq!(anim.parked(), RING_SLOTS);
    let mut ninth = direct(99, 0.0);
    ninth.behaviour = 0;
    assert_eq!(anim.set_animation(ninth), Err(ParkError::RingFull));
    // Behaviour bit 0 deletes every parked block and zeroes both cursors.
    anim.set_animation(direct(42, 0.0))
        .map_err(io::Error::from)?;
    assert_eq!(anim.parked(), 1);
    assert!(anim.flags() & running_flags::RING_CLEARED != 0);
    Ok(())
}

#[test]
fn behaviour_bit_three_rejects_a_request_for_the_running_clip() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(7, 0.0))
        .map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    let mut duplicate = direct(7, 0.0);
    duplicate.behaviour = behaviour::DEDUPE;
    assert_eq!(anim.set_animation(duplicate), Err(ParkError::Duplicate));
    // A different index is not a duplicate.
    let mut other = direct(8, 0.0);
    other.behaviour = behaviour::DEDUPE;
    assert!(anim.set_animation(other).is_ok());
    Ok(())
}

// ---------------------------------------------------------------------------
// ChangeAnimation_sub: the three-way decision on T
// ---------------------------------------------------------------------------

#[test]
fn the_sign_of_t_selects_the_arm_and_the_counter_starts_at_minus_t() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(1, 0.0))
        .map_err(io::Error::from)?;
    anim.advance(1.0);
    let cut = anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    close(cut.counter, 0.0, 0.0, "hard cut counter");
    assert!(anim.flags() & running_flags::POSITIVE_BLEND == 0);
    assert!(!anim.blending());
    assert_eq!(anim.serial(), 0, "a cut arms no complement point");

    // T > 0: root-velocity integration armed, counter at -T.
    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(1, 10.0))
        .map_err(io::Error::from)?;
    anim.advance(1.0);
    let positive = anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            root_velocity: [2.0, 0.0, 0.0],
            ..facts(120.0)
        },
        1.0,
    )?;
    close(positive.counter, -10.0, 0.0, "positive blend counter");
    close(positive.blend, 10.0, 0.0, "positive blend length");
    assert!(positive.stamp_complement);
    assert!(anim.blending());
    assert_eq!(anim.serial(), 1);
    assert!(anim.flags() & running_flags::POSITIVE_BLEND != 0);
    assert_eq!(
        anim.velocity_ramp().points().len(),
        2,
        "point A at t = T and point B at t = 0"
    );

    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(1, -6.0))
        .map_err(io::Error::from)?;
    anim.advance(1.0);
    let negative = anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            root_velocity: [2.0, 0.0, 0.0],
            ..facts(120.0)
        },
        1.0,
    )?;
    close(negative.counter, -6.0, 0.0, "negative blend counter");
    close(negative.blend, 6.0, 0.0, "|T| after the negation");
    assert!(negative.stamp_complement, "a negative T still blends");
    assert!(anim.flags() & running_flags::POSITIVE_BLEND == 0);
    assert!(
        anim.velocity_ramp().points().is_empty(),
        "no ramp for a negative T"
    );
    assert_eq!(anim.blend_root_delta(), [0.0; 3]);
    Ok(())
}

#[test]
fn the_end_frame_is_replaced_or_clamped_by_the_controller_length() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 0.0);
    request.end_frame = 0.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    assert_eq!(anim.end_frame(), Some(120.0), "0.0 takes the clip length");

    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 0.0);
    request.end_frame = 500.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    assert_eq!(anim.end_frame(), Some(120.0), "a longer end frame clamps");

    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 0.0);
    request.end_frame = 0.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(0.0), 1.0)?;
    assert_eq!(anim.end_frame(), Some(1.0), "a zero length becomes 1.0");
    Ok(())
}

#[test]
fn command_23_bit_three_is_the_end_frame_the_knight_walks_one_frame_on() -> io::Result<()> {
    let knight = Command23 {
        animation_word: 0x0400_0002,
        behaviour_word: 0x07,
        optional_float2: Some(1.0),
        ..Default::default()
    };
    assert_eq!(
        knight.floats(),
        (0.0, 0.0, 1.0, 1.0),
        "bit 0x08's operand is $f21, the end frame; $f20 keeps its 1.0 default"
    );
    let SwitchRequest::Direct(request) = knight.request() else {
        return Err(invalid("0x04000002 is the direct arm: byte 3 is non-zero"));
    };
    assert_eq!((request.index, request.slot), (2, 3));
    assert_eq!(request.behaviour, 0x07);
    assert_eq!(request.repeats, 0, "no bit 0x20: the block plays once");
    close(request.end_frame, 1.0, 0.0, "CHR_ANIMDAT+0x10");
    close(request.play_speed, 1.0, 0.0, "$f20's register default");
    close(request.blend, 0.0, 0.0, "no bit 0x02, a hard cut");

    let mut anim = CharacterAnim::new();
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(70.0), 1.0)?;
    assert_eq!(
        anim.end_frame(),
        Some(1.0),
        "1.0 is below the 70-frame controller length, so it survives the clamp"
    );
    Ok(())
}

#[test]
fn an_already_queued_successor_starts_its_full_blend_without_overshoot() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut first = direct(1, 0.0);
    first.end_frame = 10.0;
    anim.set_animation(first).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    // Park a follower that carries its own blend, with the replace bit clear so
    // it waits for the lap end.
    let mut follower = direct(2, 10.0);
    follower.behaviour = behaviour::POSITION_DIFFER;
    anim.set_animation(follower).map_err(io::Error::from)?;
    // Step to10.3: queued arm2 retains f24=0, so the full blend starts at-10.
    for _ in 0..3 {
        assert_eq!(anim.advance(3.0), TickState::Playing);
    }
    assert_eq!(
        anim.advance(1.3),
        TickState::Switch(SwitchArm::ForcedReplace)
    );
    let outcome = anim.switch(SwitchArm::ForcedReplace, &facts(120.0), 1.0)?;
    close(outcome.counter, -10.0, 1e-5, "queued arm2 has zero f24");
    assert_eq!(
        outcome.root_sample_frame,
        Some(10.0),
        "the root is re-sampled at the old end frame"
    );
    Ok(())
}

#[test]
fn looping_preserves_fractional_overshoot_and_authored_start() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 0.0);
    request.start_frame = 2.0;
    request.end_frame = 6.0;
    request.play_speed = 2.5;
    request.repeats = -1;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    for (counter, state) in [
        (4.5, TickState::Playing),
        (3.0, TickState::Looped),
        (5.5, TickState::Playing),
        (4.0, TickState::Looped),
        (2.5, TickState::Looped),
    ] {
        assert_eq!(anim.advance(1.0), state);
        assert_eq!(anim.counter(), counter);
    }

    assert_eq!(anim.advance(-1.0), TickState::Playing);
    assert_eq!(anim.counter(), 0.0);
    Ok(())
}

#[test]
fn finite_repeat_preserves_overshoot_then_finishes_without_an_extra_lap() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 0.0);
    request.end_frame = 4.0;
    request.play_speed = 1.5;
    request.repeats = 1;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    for expected in [1.5, 3.0] {
        assert_eq!(anim.advance(1.0), TickState::Playing);
        assert_eq!(anim.counter(), expected);
    }
    assert_eq!(anim.advance(1.0), TickState::Looped);
    assert_eq!(anim.counter(), 0.5);
    for expected in [2.0, 3.5] {
        assert_eq!(anim.advance(1.0), TickState::Playing);
        assert_eq!(anim.counter(), expected);
    }
    assert_eq!(anim.advance(1.0), TickState::Finished);
    assert_eq!(anim.counter(), 5.0);
    Ok(())
}

#[test]
fn an_already_queued_hard_cut_starts_at_the_authored_frame() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut first = direct(1, 0.0);
    first.end_frame = 4.0;
    anim.set_animation(first).map_err(io::Error::from)?;
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    let mut follower = direct(2, 0.0);
    follower.behaviour = 0;
    follower.start_frame = 8.0;
    anim.set_animation(follower).map_err(io::Error::from)?;
    assert_eq!(anim.advance(3.0), TickState::Playing);
    assert_eq!(
        anim.advance(1.5),
        TickState::Switch(SwitchArm::ForcedReplace)
    );
    // USA28CC80 resets f24; queued arm2 skips the subtraction at28CD80.
    let outcome = anim.switch(SwitchArm::ForcedReplace, &facts(120.0), 1.0)?;
    assert_eq!(outcome.counter, 8.0);
    assert_eq!(outcome.root_sample_frame, Some(4.0));
    assert!(!outcome.stamp_complement);
    Ok(())
}

#[test]
fn a_finish_created_successor_still_carries_the_finish_arms_overshoot() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut first = direct(1, 0.0);
    first.end_frame = 4.0;
    anim.set_animation(first).map_err(io::Error::from)?;
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    assert_eq!(anim.advance(4.5), TickState::Finished);
    // The native finish virtual callback supplies the successor only after
    // Main's no-queued-successor decision computed f24=0.5.
    let mut follower = direct(2, 0.0);
    follower.behaviour = 0;
    follower.start_frame = 8.0;
    anim.set_animation(follower).map_err(io::Error::from)?;
    let outcome = anim.switch(SwitchArm::NaturalSuccession, &facts(120.0), 1.0)?;
    assert_eq!(outcome.counter, 8.5);
    Ok(())
}

#[test]
fn the_counter_runs_minus_ten_to_zero_then_one() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 10.0);
    request.end_frame = 100.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    let mut counters = vec![anim.counter()];
    for _ in 0..11 {
        assert_eq!(anim.advance(1.0), TickState::Playing);
        counters.push(anim.counter());
    }
    assert_eq!(
        counters,
        vec![
            -10.0, -9.0, -8.0, -7.0, -6.0, -5.0, -4.0, -3.0, -2.0, -1.0, 0.0, 1.0
        ]
    );

    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 10.0);
    request.play_speed = 0.5;
    request.end_frame = 100.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    let mut ticks = 0;
    while anim.blending() {
        anim.advance(1.0);
        ticks += 1;
    }
    assert_eq!(ticks, 20);
    Ok(())
}

#[test]
fn a_stop_rewinds_the_counter_and_drops_the_blend() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(1, 10.0))
        .map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    anim.advance(1.0);

    anim.stop();
    assert_eq!(anim.advance(1.0), TickState::Idle);
    close(anim.counter(), 0.0, 0.0, "the counter is rewound to zero");
    close(anim.blend(), 0.0, 0.0, "no blend survives a stop");
    assert_eq!(anim.flags(), 0);
    assert_eq!(anim.parked(), 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// The root-velocity ramp
// ---------------------------------------------------------------------------

#[test]
fn the_velocity_ramp_answers_v_old_at_t_and_v_new_at_zero() {
    let mut ramp = VelocityRamp::new();
    assert_eq!(ramp.value(0.0), [0.0; 3], "no points answers zero");
    ramp.add(10.0, [1.0, 0.0, 0.0]);
    assert_eq!(ramp.value(4.0), [1.0, 0.0, 0.0], "one point answers itself");
    ramp.add(0.0, [3.0, 0.0, 0.0]);

    close(ramp.value(10.0)[0], 1.0, 1e-6, "V(T) is V_old");
    close(ramp.value(0.0)[0], 3.0, 1e-6, "V(0) is V_new");
    close(ramp.value(5.0)[0], 2.0, 1e-6, "V is linear between them");

    assert!(!ramp.add(20.0, [9.0, 0.0, 0.0]));
    // A stale pair extrapolates past its own span and clamps from 2T on.
    close(ramp.value(15.0)[0], 0.0, 1e-6, "extrapolates on (T, 2T)");
    close(ramp.value(20.0)[0], 1.0, 1e-6, "answers V_old from 2T on");
    close(ramp.value(25.0)[0], 1.0, 1e-6, "and stays there");
}

#[test]
fn the_blend_trapezoid_integrates_the_ramp_over_the_blend() -> io::Result<()> {
    // A static clip's last tick displaced nothing, so V_old = 0; the incoming
    // clip's root moves 2 units a frame at the old counter, so V_new = 2. The
    // trapezoid of a linear ramp over unit steps is its exact integral: the
    // triangle 2 * 10 / 2 = 10 units of root travel across the blend.
    let mut anim = CharacterAnim::new();
    let mut request = direct(1, 10.0);
    request.behaviour = behaviour::REPLACE | behaviour::POSITION_DIFFER;
    request.end_frame = 100.0;
    anim.set_animation(request).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.set_root_delta([0.0; 3]);
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            root_velocity: [2.0, 0.0, 0.0],
            ..facts(120.0)
        },
        1.0,
    )?;
    // The switch tick itself moves nothing: `$f22 = +0xCC - +0xD8` seeds
    // `t_prev = T`, which is `t_now`.
    close(anim.blend_root_delta()[0], 0.0, 0.0, "the switch tick");
    let mut total = 0.0f32;
    for _ in 0..10 {
        anim.advance(1.0);
        total += anim.blend_root_delta()[0];
    }
    close(total, 10.0, 1e-4, "the trapezoid over the whole blend");
    assert!(anim.crossed_zero(), "the last tick crossed zero");
    // Past the crossing the term stops.
    anim.advance(1.0);
    close(anim.blend_root_delta()[0], 0.0, 0.0, "after the crossing");
    Ok(())
}

// ---------------------------------------------------------------------------
// The Ez path's blend length
// ---------------------------------------------------------------------------

#[test]
fn the_transition_sub_tables_and_the_f21_rule() -> io::Result<()> {
    let row = transition_row(1, 2).ok_or_else(|| invalid("idle -> move start has a row"))?;
    assert_eq!(row.start_motion, 0x02);
    assert_eq!(row.blend_flags, 0x02);
    assert_eq!(row.blend_frames, 0x03);

    close(
        ez_blend_frames(2, row.blend_flags, row.blend_frames),
        -3.0,
        0.0,
        "signed",
    );
    close(
        ez_blend_frames(0, row.blend_flags, row.blend_frames),
        3.0,
        0.0,
        "unsigned",
    );
    // Bit 0 wins over bit 1 wherever both are tested.
    close(ez_blend_frames(2, 1, 10), 10.0, 0.0, "flags bit 0");
    close(
        ez_blend_frames(2, 3, 10),
        10.0,
        0.0,
        "bit 0 is tested first",
    );
    close(ez_blend_frames(2, 0, 10), 0.0, 0.0, "no flag, no blend");
    close(ez_blend_frames(0, 0, 10), 0.0, 0.0, "no flag either way");

    for requested in 1..=7u8 {
        let row = transition_row(0, requested).ok_or_else(|| invalid("row 0 has every column"))?;
        assert_eq!((row.blend_flags, row.blend_frames), (0, 0));
    }
    // Motions 7 and 11 have no sub-table, and a now motion past the twelve the
    // table holds is UNKNOWN and refused rather than guessed.
    assert_eq!(transition_row(7, 3), None);
    assert_eq!(transition_row(11, 3), None);
    assert_eq!(transition_row(12, 3), None);
    assert_eq!(FIELD_MOTION_SUBTABLES.len(), 12);
    // A requested motion of 0 has no row (the index is `requested - 1`).
    assert_eq!(transition_row(1, 0), None);

    assert_eq!(pending_blend_flags(NO_PENDING_BLEND), None);
    assert_eq!(pending_blend_flags(10.0), Some((1, 10)));
    assert_eq!(pending_blend_flags(-6.0), Some((2, 6)));
    assert_eq!(pending_blend_flags(0.0), Some((1, 0)), "T >= 0 sets bit 0");

    close(EZ_LASTING_DEFAULT_BLEND, 10.0, 0.0, "the Ez default");
    close(CHAIN_TRANSITION_BLEND, 0.0, 0.0, "the chain transition");
    // A script's -6 on a row whose flags carry bit 0 comes out +6, because the
    // pending flags are OR'd onto the table's and bit 0 is tested first.
    let row = transition_row(1, 1).ok_or_else(|| invalid("idle -> idle has a row"))?;
    assert_eq!((row.blend_flags, row.blend_frames), (0x01, 0x0A));
    let (pending_flags, pending_frames) =
        pending_blend_flags(-6.0).ok_or_else(|| invalid("a pending blend is armed"))?;
    close(
        ez_blend_frames(2, row.blend_flags | pending_flags, pending_frames),
        6.0,
        0.0,
        "the table's bit 0 turns a script's -6 into +6",
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Captured animation state
// ---------------------------------------------------------------------------

fn extracted_savestate() -> io::Result<PathBuf> {
    crate::common::references::path("scene-animation/eeMemory.bin")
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

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn jacks_savestate_shows_a_hard_cut_and_a_leftover_t_of_twenty() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;
    const ANIM: usize = 0x0073_3550;

    // The running block: counter 40.0 (non-negative, so no blend is running),
    // slot 3 index 1, end frame 120.0, and +0xD8 = 0.0 — a hard cut.
    close(float(&memory, ANIM + 0x98)?, 40.0, 0.0, "+0x98 counter");
    close(float(&memory, ANIM + 0x9C)?, 1.0, 0.0, "+0x9C multiplier");
    assert_eq!(word(&memory, ANIM + 0xC0)?, 0x0300_0001, "+0xC0 clip word");
    assert_eq!(word(&memory, ANIM + 0xC4)?, 0x000C_0001, "+0xC4 behaviour");
    assert_eq!(word(&memory, ANIM + 0xC8)?, 0, "+0xC8 plays once");
    close(float(&memory, ANIM + 0xCC)?, 0.0, 0.0, "+0xCC start frame");
    close(float(&memory, ANIM + 0xD0)?, 120.0, 0.0, "+0xD0 end frame");
    close(float(&memory, ANIM + 0xD4)?, 1.0, 0.0, "+0xD4 speed");
    close(float(&memory, ANIM + 0xD8)?, 0.0, 0.0, "+0xD8 blend T");

    // +0xC6 = 0x0C: bits 2 and 3, the root channel gates; bit 1 clear, so no
    // positive blend is armed.
    let running = ((word(&memory, ANIM + 0xC4)? >> 16) & 0xFF) as u8;
    assert_eq!(running & running_flags::POSITIVE_BLEND, 0);
    assert!(running & running_flags::ROOT_POSITION_TYPE_ZERO != 0);
    assert!(running & running_flags::ROOT_ROTATION_GATE != 0);

    // The ring: read cursor 1, write cursor 2, one parked block whose own
    // +0x18 is 0.0 — when it takes over at frame 120 the console cuts too.
    assert_eq!(half(&memory, ANIM + 0x2F0)?, 1, "read cursor");
    assert_eq!(half(&memory, ANIM + 0x2F2)?, 2, "write cursor");
    let parked = word(&memory, ANIM + 0xA0 + 4)? as usize;
    assert_eq!(parked, 0x0092_7070, "the parked block's address");
    assert_eq!(word(&memory, parked)?, 0x0300_0014, "slot 3, index 20");
    assert_eq!(word(&memory, parked + 4)?, 0, "behaviour 0: queued behind");
    assert_eq!(word(&memory, parked + 8)?, 0xFFFF_FFFF, "loops for ever");
    close(
        float(&memory, parked + 0x14)?,
        1.0,
        0.0,
        "opcode 0x23's default",
    );
    close(float(&memory, parked + 0x18)?, 0.0, 0.0, "no anim_float_a");

    let controller = word(&memory, ANIM + 0x94)? as usize;
    assert_eq!(controller, 0x0092_7110);
    assert_eq!(word(&memory, controller + 0x38)?, 220);
    close(
        float(&memory, controller + 0x64)?,
        120.0,
        0.0,
        "+0x64 length",
    );
    assert_eq!(memory.get(controller + 0x6A).copied(), Some(1));
    assert_eq!(memory.get(controller + 0x6F).copied(), Some(1));

    // The velocity controller still holds a `T = 20` pair with both velocities
    // zero, in the order §4b predicts, and `+0x24 = -T`.
    let velocity = word(&memory, ANIM + 0x300)? as usize;
    assert_eq!(velocity, 0x0055_C3A0);
    assert_eq!(word(&memory, velocity + 0x28)?, 0x0002_0002, "count word");
    close(float(&memory, velocity + 0x24)?, -20.0, 0.0, "+0x24 = -T");
    let buffer = word(&memory, velocity + 4)? as usize;
    assert_eq!(buffer, 0x0072_65D0);
    for lane in 0..3 {
        close(
            float(&memory, buffer + 4 * lane)?,
            0.0,
            0.0,
            "point A value",
        );
        close(
            float(&memory, buffer + 0x10 + 4 * lane)?,
            0.0,
            0.0,
            "point B value",
        );
    }
    close(
        float(&memory, buffer + 0x0C)?,
        20.0,
        0.0,
        "point A time is T",
    );
    close(
        float(&memory, buffer + 0x1C)?,
        0.0,
        0.0,
        "point B time is 0",
    );

    let mut ramp = VelocityRamp::new();
    ramp.add(20.0, [0.0; 3]);
    ramp.add(0.0, [0.0; 3]);
    assert_eq!(
        ramp.points(),
        &[([0.0; 3], 20.0), ([0.0; 3], 0.0)],
        "the unsorted append order the savestate holds"
    );

    // And the state machine arms no blend on that pair: both `T`s read 0.
    let mut anim = CharacterAnim::new();
    let mut running_block = direct(1, float(&memory, ANIM + 0xD8)?);
    running_block.end_frame = float(&memory, ANIM + 0xD0)?;
    anim.set_animation(running_block).map_err(io::Error::from)?;
    anim.advance(1.0);
    let outcome = anim.switch(SwitchArm::NothingRunning, &facts(120.0), 1.0)?;
    assert!(!outcome.stamp_complement, "Jack's clip is a hard cut");
    close(anim.blend(), 0.0, 0.0, "no blend armed");
    Ok(())
}

// ---------------------------------------------------------------------------
// The idle clock and the velocity ramp's zero point — 750/1's approach
// ---------------------------------------------------------------------------

#[test]
fn a_stopped_animation_rewinds_its_counter_and_keeps_it_running() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut block = direct(1, 0.0);
    block.end_frame = 20.0;
    anim.set_animation(block).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(20.0), 1.0)?;
    for _ in 0..5 {
        anim.advance(1.0);
    }
    close(anim.counter(), 5.0, 0.0, "five Runs of the running clip");

    anim.stop();
    close(
        anim.counter(),
        0.0,
        0.0,
        "StopAnimation rewinds +0x98 (0x002A4E10)",
    );
    assert!(!anim.data_attached());
    for _ in 0..10 {
        anim.advance(1.0);
    }
    close(
        anim.counter(),
        0.0,
        0.0,
        "no animation data attached, no clock",
    );

    // With the data attached the counter runs forward at +0xD4 = 1.0.
    anim.set_data_attached();
    for _ in 0..10 {
        anim.advance(1.0);
    }
    close(
        anim.counter(),
        10.0,
        0.0,
        "ten Runs after StopAnimation restored +0xD4 to 1.0 (0x002A4E40)",
    );
    Ok(())
}

#[test]
fn a_missing_old_controller_still_adds_the_ramps_zero_point() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut block = direct(1, 4.0);
    block.behaviour |= behaviour::POSITION_DIFFER;
    anim.set_animation(block).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            root_velocity: [0.0, 0.0, 8.0],
            had_controller: false,
            ..facts(120.0)
        },
        1.0,
    )?;
    assert_eq!(
        anim.velocity_ramp().points(),
        &[([0.0; 3], 4.0), ([0.0, 0.0, 8.0], 0.0)],
        "the zero point at t = T, then the incoming velocity at t = 0"
    );
    // The trapezoid over the whole blend is the ramp's integral, `T * B / 2`,
    // not `T * B`: four Runs of 1.0, 3.0, 5.0 and 7.0 eighths of 8.0.
    let mut travelled = 0.0;
    for _ in 0..4 {
        anim.advance(1.0);
        travelled += anim.blend_root_delta()[2];
    }
    close(travelled, 16.0, 1.0e-4, "T * B / 2 over the blend");
    Ok(())
}

// ---------------------------------------------------------------------------
// The second controller
// ---------------------------------------------------------------------------

#[test]
fn set_sub_animation_copies_the_attach_data_block_and_clamps_the_end_frame() -> io::Result<()> {
    let mut sub = SubAnimation::new();

    assert_eq!(
        sub.set(SubAnimationData::attach_data_block(), 99.0, false),
        Err(SubParkError::NoHandler)
    );

    assert_eq!(
        sub.set(
            SubAnimationData {
                slot: 9,
                ..SubAnimationData::attach_data_block()
            },
            99.0,
            true
        ),
        Err(SubParkError::SlotOutOfRange)
    );

    assert_eq!(
        sub.set(
            SubAnimationData {
                index: 0,
                ..SubAnimationData::attach_data_block()
            },
            99.0,
            true
        ),
        Err(SubParkError::ZeroIndex)
    );
    // The light elves' own arm: clip word `(7 << 24) | 1`, repeat -1, start 0,
    // end 0 -> the controller's whole 99-frame length, speed 1.0, blend 0.
    let block = sub
        .set(SubAnimationData::attach_data_block(), 99.0, true)
        .map_err(io::Error::other)?;
    assert_eq!(block.clip_word(), 0x0700_0001);
    assert_eq!(block.slot, 7);
    assert_eq!(block.index, 1);
    assert_eq!(block.repeats, -1);
    assert_eq!(block.start_frame, 0.0);
    assert_eq!(
        block.end_frame, 99.0,
        "0x002A5030: end frame 0 -> the length"
    );
    assert_eq!(block.play_speed, 1.0);
    assert_eq!(
        sub.counter(),
        0.0,
        "0x002A5090: a hard cut starts at +0x31C"
    );
    assert_eq!(sub.speed_multiplier(), 1.0, "Initilize's 0x002A5D78");

    let mut sub = SubAnimation::new();
    let block = sub
        .set(
            SubAnimationData {
                end_frame: 400.0,
                ..SubAnimationData::attach_data_block()
            },
            99.0,
            true,
        )
        .map_err(io::Error::other)?;
    assert_eq!(block.end_frame, 99.0);

    let mut sub = SubAnimation::new();
    let block = sub
        .set(SubAnimationData::attach_data_block(), 0.0, true)
        .map_err(io::Error::other)?;
    assert_eq!(block.end_frame, 1.0);

    let mut sub = SubAnimation::new();
    let block = sub
        .set(
            SubAnimationData {
                start_frame: 12.0,
                blend: 8.0,
                ..SubAnimationData::attach_data_block()
            },
            99.0,
            true,
        )
        .map_err(io::Error::other)?;
    assert_eq!(block.blend, 0.0);
    assert_eq!(sub.counter(), 12.0);

    let mut sub = SubAnimation::new();
    sub.set(
        SubAnimationData {
            blend: -8.0,
            ..SubAnimationData::attach_data_block()
        },
        99.0,
        true,
    )
    .map_err(io::Error::other)?;
    assert_eq!(sub.counter(), -8.0);
    Ok(())
}

#[test]
fn the_sub_counter_evaluates_the_previous_frame_and_wraps_through_the_start() -> io::Result<()> {
    let mut sub = SubAnimation::new();
    sub.set(SubAnimationData::attach_data_block(), 99.0, true)
        .map_err(io::Error::other)?;
    let mut frames = Vec::new();
    for _ in 0..64 {
        let advance = sub
            .advance(1.0)
            .ok_or_else(|| io::Error::other("the sub controller stopped"))?;
        frames.push(advance.sample_frame);
    }
    assert_eq!(frames.first().copied(), Some(0.0));
    assert_eq!(
        frames.get(61).copied(),
        Some(61.0),
        "the savestate's frame 61"
    );
    assert_eq!(
        sub.counter(),
        64.0,
        "the counter is one step ahead of the last sample"
    );

    let mut sampled = Vec::new();
    for _ in 0..40 {
        let advance = sub
            .advance(1.0)
            .ok_or_else(|| io::Error::other("the sub controller stopped"))?;
        sampled.push(advance.sample_frame);
        assert!(!advance.stopped, "repeat -1 never reaches the stop arm");
    }
    let wrap = sampled
        .iter()
        .position(|frame| *frame == 99.0)
        .ok_or_else(|| io::Error::other("the end frame was never sampled"))?;
    assert_eq!(
        sampled.get(wrap + 1).copied(),
        Some(1.0),
        "0x002A4718: the lap restarts at start + (counter - end), not at start"
    );
    assert_eq!(
        sub.running().map(|block| block.repeats),
        Some(-1),
        "0x002A474C leaves -1 alone"
    );
    Ok(())
}

#[test]
fn a_one_shot_sub_animation_holds_its_end_frame_then_stops() -> io::Result<()> {
    let mut sub = SubAnimation::new();
    sub.set(
        SubAnimationData {
            repeats: 0,
            ..SubAnimationData::attach_data_block()
        },
        4.0,
        true,
    )
    .map_err(io::Error::other)?;
    let mut sampled = Vec::new();
    let mut stopped_at = None;
    for step in 0..10 {
        let Some(advance) = sub.advance(1.0) else {
            break;
        };
        sampled.push(advance.sample_frame);
        if advance.stopped {
            stopped_at = Some(step);
            break;
        }
    }

    assert_eq!(sampled, vec![0.0, 1.0, 2.0, 3.0, 4.0]);
    assert_eq!(stopped_at, Some(4), "0x002A46D0: repeat 0 at the end frame");
    assert!(sub.running().is_none(), "0x002A4C8C cleared +0x304");
    assert_eq!(sub.counter(), 0.0, "0x002A4CA0 zeroed +0x308");
    assert!(sub.advance(1.0).is_none(), "0x002A463C: nothing to step");

    let mut sub = SubAnimation::new();
    sub.set(
        SubAnimationData {
            repeats: 2,
            ..SubAnimationData::attach_data_block()
        },
        4.0,
        true,
    )
    .map_err(io::Error::other)?;
    let mut sampled = Vec::new();
    let mut remaining = Vec::new();
    for _ in 0..24 {
        let Some(advance) = sub.advance(1.0) else {
            break;
        };
        sampled.push(advance.sample_frame);
        remaining.push(sub.running().map(|block| block.repeats));
        if advance.stopped {
            break;
        }
    }
    assert_eq!(
        sampled,
        vec![0.0, 1.0, 2.0, 3.0, 4.0, 1.0, 2.0, 3.0, 4.0],
        "one full pass, then one lap from start + overshoot, then the stop"
    );
    assert_eq!(
        remaining,
        vec![
            Some(2),
            Some(2),
            Some(2),
            Some(1),
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            None
        ],
        "0x002A4750 decrements at each boundary and 0x002A46DC stops at zero"
    );
    assert!(sub.running().is_none());
    Ok(())
}

#[test]
fn the_sub_play_speed_scales_the_step_and_the_wrap_loop_is_bounded() -> io::Result<()> {
    let mut sub = SubAnimation::new();
    sub.set(SubAnimationData::attach_data_block(), 99.0, true)
        .map_err(io::Error::other)?;
    assert!(sub.set_play_speed(2.0));
    let first = sub
        .advance(1.0)
        .ok_or_else(|| io::Error::other("stopped"))?;
    assert_eq!(first.sample_frame, 0.0);
    assert_eq!(sub.counter(), 2.0);
    // Nothing armed: there is no block to store into.
    let mut idle = SubAnimation::new();
    assert!(!idle.set_play_speed(2.0));

    // The engine's wrap loop is unbounded. A clip whose end frame is not above
    // its start frame would spin for ever in it, so this port stops at
    // `SUB_WRAP_LIMIT` and says so instead.
    let mut sub = SubAnimation::new();
    sub.set(
        SubAnimationData {
            start_frame: 10.0,
            end_frame: 10.0,
            ..SubAnimationData::attach_data_block()
        },
        10.0,
        true,
    )
    .map_err(io::Error::other)?;
    let advance = sub
        .advance(1.0)
        .ok_or_else(|| io::Error::other("stopped"))?;
    assert!(advance.wrap_exhausted, "SUB_WRAP_LIMIT is what stopped it");
    assert_eq!(sub.counter(), 10.0, "clamped at the end frame, not spun");
    const { assert!(SUB_WRAP_LIMIT >= 1) };
    Ok(())
}

#[test]
fn a_move_end_takes_the_running_blocks_position_differ_and_gives_it_the_rotation_one()
-> io::Result<()> {
    let mut anim = CharacterAnim::new();
    let mut walk = direct(33, 0.0);
    walk.behaviour = behaviour::REPLACE | behaviour::POSITION_DIFFER | behaviour::ROTATION_DIFFER;
    anim.set_animation(walk).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(20.0), 1.0)?;
    let before = anim
        .running()
        .ok_or_else(|| io::Error::other("no running block"))?;
    assert!(before.behaviour & behaviour::POSITION_DIFFER != 0);

    assert!(anim.move_end_differ_bits(), "a running block was edited");
    let after = anim
        .running()
        .ok_or_else(|| io::Error::other("no running block"))?;
    assert_eq!(
        after.behaviour & behaviour::POSITION_DIFFER,
        0,
        "0x002B1050/0x002B1058: and with -3, then store"
    );
    assert_eq!(
        after.behaviour & behaviour::ROTATION_DIFFER,
        behaviour::ROTATION_DIFFER,
        "0x002B1060/0x002B1068: and with -5, or with 4, then store"
    );
    assert_eq!(
        after.behaviour & behaviour::REPLACE,
        behaviour::REPLACE,
        "no other bit of the byte moves"
    );
    assert_eq!(after.index, before.index, "the clip word is untouched");

    // The edit is idempotent: a second arrival Run writes the same byte.
    assert!(anim.move_end_differ_bits());
    let twice = anim
        .running()
        .ok_or_else(|| io::Error::other("no running block"))?;
    assert_eq!(twice.behaviour, after.behaviour);

    // A block whose behaviour never carried the position differ is unchanged
    // except for bit 2 — the engine ORs it in unconditionally.
    let mut anim = CharacterAnim::new();
    let mut still = direct(1, 0.0);
    still.behaviour = behaviour::REPLACE;
    anim.set_animation(still).map_err(io::Error::from)?;
    anim.advance(1.0);
    anim.switch(SwitchArm::NothingRunning, &facts(100.0), 1.0)?;
    assert!(anim.move_end_differ_bits());
    assert_eq!(
        anim.running().map(|block| block.behaviour),
        Some(behaviour::REPLACE | behaviour::ROTATION_DIFFER)
    );

    let mut empty = CharacterAnim::new();
    assert!(
        !empty.move_end_differ_bits(),
        "[anim+0xC0] & 0x00FFFFFF == 0 skips the edit"
    );
    Ok(())
}

#[test]
fn a_scripted_clip_switch_replaces_the_previous_field_rate() -> io::Result<()> {
    let mut anim = CharacterAnim::new();
    anim.set_animation(direct(7, 0.0))
        .map_err(io::Error::from)?;
    anim.switch(SwitchArm::NothingRunning, &facts(100.0), 1.0)?;
    anim.set_play_speed(0.56);
    anim.advance(1.0);
    assert!((anim.counter() - 0.56).abs() < 0.000001);
    let mut scripted = direct(8, 10.0);
    scripted.play_speed = 1.0;
    anim.set_animation(scripted).map_err(io::Error::from)?;
    anim.switch(SwitchArm::ForcedReplace, &facts(100.0), 1.0)?;
    assert_eq!(anim.counter(), -10.0);
    anim.advance(1.0);
    assert_eq!(anim.counter(), -9.0, "incoming door clip uses its own D4=1");
    anim.set_play_speed(0.56);
    anim.advance(1.0);
    assert!((anim.counter() + 8.44).abs() < 0.000001);
    Ok(())
}

#[test]
fn field_flight_group_plays_entry_and_exit_before_its_idle() {
    use lycoris_engine::complement::field_locomotion_plan as plan;

    let takeoff = plan(1, 0, 1, 5, 0, 255, 255, false).unwrap();
    assert_eq!((takeoff.row.start_motion, takeoff.group), (11, 0));
    assert!(plan(11, 0, 1, 5, 0, 255, 255, false).is_none());
    let hover = plan(11, 0, 1, 5, 0, 255, 255, true).unwrap();
    assert_eq!((hover.row.start_motion, hover.group), (1, 5));
    assert!(plan(1, 5, 1, 5, 0, 255, 255, false).is_none());
    let land = plan(1, 5, 1, 0, 0, 255, 255, false).unwrap();
    assert_eq!((land.row.start_motion, land.group), (11, 5));
    let idle = plan(11, 5, 1, 0, 0, 255, 255, true).unwrap();
    assert_eq!((idle.row.start_motion, idle.group), (1, 0));
}
