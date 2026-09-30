use super::*;

fn playing(repeats: i32) -> CharacterAnim {
    let mut anim = CharacterAnim::new();
    anim.set_data_attached();
    anim.set_animation(AnimationRequest {
        index: 1,
        repeats,
        ..Default::default()
    })
    .unwrap();
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 5.0,
            ..Default::default()
        },
        1.0,
    )
    .unwrap();
    anim
}

#[test]
fn callback_queue_replaces_provisional_loop_without_consuming_repeat_or_clock() {
    let mut anim = playing(1);
    anim.advance_clock(5.5);
    assert_eq!(anim.transition_state(), TickState::Looped);
    assert_eq!(anim.counter(), 5.5);
    assert_eq!(anim.running.unwrap().remaining, 1);
    let saved = anim.clone();
    for _ in 0..2 {
        anim.set_animation(AnimationRequest {
            index: 2,
            behaviour: behaviour::REPLACE,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            anim.resolve_boundary(),
            TickState::Switch(SwitchArm::ForcedReplace)
        );
        assert_eq!(anim.counter(), 5.5);
        assert_eq!(anim.previous_counter(), 0.0);
        assert_eq!(anim.running.unwrap().remaining, 1);
        anim = saved.clone();
    }
    assert_eq!(anim.resolve_boundary(), TickState::Looped);
    assert_eq!(anim.counter(), 0.5);
    assert_eq!(anim.running.unwrap().remaining, 0);
}

#[test]
fn loop_previous_bound_is_start_not_last_lap_frame() {
    let mut anim = CharacterAnim::new();
    anim.set_data_attached();
    anim.set_animation(AnimationRequest {
        index: 1,
        repeats: 1,
        start_frame: 2.0,
        ..Default::default()
    })
    .unwrap();
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 5.0,
            ..Default::default()
        },
        1.0,
    )
    .unwrap();
    // First move within the old lap, then cross its end by half a frame.
    assert_eq!(anim.advance(2.0), TickState::Playing);
    assert_eq!(anim.counter(), 4.0);
    let saved = anim.clone();
    for _ in 0..2 {
        assert_eq!(anim.advance(1.5), TickState::Looped);
        assert_eq!(anim.counter(), 2.5);
        assert_eq!(
            anim.previous_counter(),
            2.0,
            "native f22 is loop start, not old counter4"
        );
        assert_eq!(anim.running.unwrap().remaining, 0);
        anim = saved.clone();
    }
}

#[test]
fn callback_frame_cancels_provisional_finish_and_stop_flag_survives_resolution() {
    let mut anim = playing(0);
    anim.advance_clock(5.0);
    assert_eq!(anim.transition_state(), TickState::Finished);
    assert_eq!(anim.flags() & running_flags::FINISHED, 0);
    anim.request_frame(2.0);
    assert_eq!(anim.resolve_boundary(), TickState::Playing);
    assert_eq!(anim.counter(), 2.0);
    assert!(anim.frame_pending());
    anim.begin_script_step();
    assert!(anim.defer_script_stop());
    anim.end_script_step();
    assert_eq!(anim.resolve_boundary(), TickState::Playing);
    assert_ne!(anim.flags() & running_flags::FINISHED, 0);
}
