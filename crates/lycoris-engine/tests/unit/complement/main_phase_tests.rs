use super::*;

#[test]
fn fractional_main_and_sub_clocks_end_on_the_expected_update() {
    let mut anim = CharacterAnim::new();
    anim.set_data_attached();
    anim.set_animation(AnimationRequest {
        index: 1,
        end_frame: 32.,
        play_speed: 0.2,
        ..Default::default()
    })
    .unwrap();
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 64.,
            ..Default::default()
        },
        1.,
    )
    .unwrap();
    let mut sub = SubAnimation::new();
    sub.set(
        SubAnimationData {
            index: 1,
            end_frame: 32.,
            play_speed: 0.2,
            ..Default::default()
        },
        64.,
        true,
    )
    .unwrap();
    for _ in 0..160 {
        assert_eq!(anim.advance(1.), TickState::Playing);
        assert!(!sub.advance(1.).unwrap().stopped);
    }
    assert_eq!(anim.counter(), 31.999895_f32);
    assert_eq!(sub.counter(), anim.counter());
    assert_eq!(anim.advance(1.), TickState::Finished);
    assert!(!sub.advance(1.).unwrap().stopped);
    assert_eq!(sub.counter(), 32.);
    assert!(sub.advance(1.).unwrap().stopped);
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
