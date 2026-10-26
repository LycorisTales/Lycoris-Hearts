use super::*;

fn shape(streaks: i32, rays: i32) -> FlareShape {
    FlareShape {
        centre: 0x00FF_FFFF,
        edge: 0x0080_8080,
        streaks,
        rays,
        length: [30.0, 40.0],
        width: [2.0, 3.0],
        length_jitter: 6.0,
        width_jitter: 1.0,
        step: 0.25,
    }
}

#[test]
fn first_streak_takes_one_angle_draw_then_base_and_per_ray_jitter() {
    let mut random = EngineRandom::from_seed(0x1234_5678);
    let mut expected = random.clone();
    let layout = make_flare(&shape(1, 2), &mut random);

    let pi = f32::from_bits(0x4049_0fdb);
    let angle = mul(pi, mul(2.0, expected.draw_float()));
    let length = add(30.0, mul(10.0, expected.draw_float()));
    let width = add(2.0, mul(1.0, expected.draw_float()));
    let lengths = [add(length, mul(6.0, expected.draw_float())), 0.0];
    let widths_0 = add(width, mul(1.0, expected.draw_float()));
    let length_1 = add(length, mul(6.0, expected.draw_float()));
    let width_1 = add(width, mul(1.0, expected.draw_float()));

    assert_eq!(layout.streaks.len(), 1);
    let streak = layout.streaks[0];
    // The stored angle is offset by half the two-ray fan, 0.5 * 0.25 * 2.
    assert_eq!(streak.angle, sub(angle, 0.25));
    assert_eq!(streak.lengths[0], lengths[0]);
    assert_eq!(streak.widths[0], widths_0);
    assert_eq!(streak.lengths[1], length_1);
    assert_eq!(streak.widths[1], width_1);
    assert_eq!(&streak.lengths[2..], &[0.0; 6]);
    assert_eq!(layout.extent, streak.lengths[0].max(streak.lengths[1]));
    // Exactly seven draws: the next one matches.
    assert_eq!(random.draw(), expected.draw());
}

#[test]
fn later_streaks_keep_the_folded_gap_from_stored_angles() {
    let mut random = EngineRandom::from_seed(0x0BAD_F00D);
    let layout = make_flare(&shape(4, 1), &mut random);
    assert_eq!(layout.streaks.len(), 4);
    let pi = f32::from_bits(0x4049_0fdb);
    let two_pi = f32::from_bits(0x40c9_0fdb);
    let fan = mul(0.5, 0.25);
    for (index, streak) in layout.streaks.iter().enumerate() {
        let drawn = add(streak.angle, fan);
        // Every gap the search can settle on is pi/2 halved some times.
        let nearest = layout.streaks[..index]
            .iter()
            .map(|earlier| {
                let mut difference = sub(earlier.angle, drawn);
                if !(difference <= pi) {
                    difference = sub(difference, two_pi);
                }
                difference.abs()
            })
            .fold(f32::INFINITY, f32::min);
        assert!(nearest > 0.0, "streak {index} repeats an earlier angle");
    }
    let extent = layout
        .streaks
        .iter()
        .flat_map(|streak| [streak.lengths[0], streak.widths[0]])
        .fold(0.0f32, f32::max);
    assert_eq!(layout.extent, extent);
}

#[test]
fn no_streaks_draw_nothing() {
    let mut random = EngineRandom::from_seed(7);
    let mut expected = random.clone();
    let layout = make_flare(&shape(0, 3), &mut random);
    assert!(layout.streaks.is_empty());
    assert_eq!(layout.extent, 0.0);
    assert_eq!(random.draw(), expected.draw());
}
