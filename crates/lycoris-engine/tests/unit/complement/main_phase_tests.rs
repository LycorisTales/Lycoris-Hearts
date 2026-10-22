use super::*;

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
