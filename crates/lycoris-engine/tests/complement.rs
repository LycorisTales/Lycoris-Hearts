use lycoris_engine::complement::{
    CHAIN_TRANSITION_BLEND, CharacterAnim, ClipFacts, EZ_LASTING_DEFAULT_BLEND,
    FIELD_MOTION_SUBTABLES, NO_PENDING_BLEND, ParkError, RING_SLOTS, SubAnimation,
    SubAnimationData, SwitchArm, TickState, behaviour, ez_blend_frames, pending_blend_flags,
    running_flags, transition_row,
};
use std::io;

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

// ---------------------------------------------------------------------------
// The root-velocity ramp
// ---------------------------------------------------------------------------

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
// The second controller
// ---------------------------------------------------------------------------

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
