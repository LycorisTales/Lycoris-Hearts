use super::*;

const ORIGIN: [f32; 3] = [0.0; 3];

/// A point `radius` from the origin, `degrees` from +Z towards +X: the
/// heading CheckHit's atan2f(dx, dz) measures.
fn at(radius: f32, degrees: f32) -> [f32; 3] {
    let angle = f64::from(degrees).to_radians();
    let radius = f64::from(radius);
    [
        (radius * angle.sin()) as f32,
        0.0,
        (radius * angle.cos()) as f32,
    ]
}

fn contact(hero: [f32; 3], differ: [f32; 3]) -> Contact {
    Contact {
        hero,
        door: ORIGIN,
        distance: distance(hero, ORIGIN),
        yaw: 0.0,
        frame: 0.0,
        differ,
        differ_y: 0.25,
    }
}

fn near(actual: [f32; 3], expected: [f32; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| (actual - expected).abs() < 2.0e-3)
}

#[test]
fn door_names_patch_two_digits() {
    assert_eq!(&door_name(1)[..11], b"EVA_DOOR01\0");
    assert_eq!(&door_name(50)[..11], b"EVA_DOOR50\0");
}

#[test]
fn check_hit_reach_is_200_units() {
    assert_eq!(check_hit(at(199.0, 60.0), ORIGIN, 0.0, 0.0), 1);
    assert_eq!(check_hit(at(201.0, 60.0), ORIGIN, 0.0, 0.0), -1);
    // 2A17C0..2A17E8 measures all three lanes.
    assert_eq!(check_hit([86.0, 180.0, 50.0], ORIGIN, 0.0, 0.0), -1);
}

#[test]
fn check_hit_sector_opens_with_the_frame() {
    // Frame 0: 74 - (0 + 20) = 54 degrees up to a quarter turn.
    assert_eq!(check_hit(at(100.0, 60.0), ORIGIN, 0.0, 0.0), 1);
    assert_eq!(check_hit(at(100.0, 50.0), ORIGIN, 0.0, 0.0), -2);
    assert_eq!(check_hit(at(100.0, 95.0), ORIGIN, 0.0, 0.0), -2);
    // Frame 30: 74 - 50 = 24 degrees.
    assert_eq!(check_hit(at(100.0, 30.0), ORIGIN, 0.0, 30.0), 1);
    assert_eq!(check_hit(at(100.0, 20.0), ORIGIN, 0.0, 30.0), -2);
    // Frame 70 reaches the 90 clamp: 74 - 90 = -16 degrees; so does 500.
    for frame in [70.0, 500.0] {
        assert_eq!(check_hit(at(100.0, -10.0), ORIGIN, 0.0, frame), 1);
        assert_eq!(check_hit(at(100.0, -20.0), ORIGIN, 0.0, frame), -2);
    }
}

#[test]
fn check_hit_measures_from_the_door_yaw() {
    let quarter = f32::from_bits(0x3fc9_0fdb);
    // Yaw 90: a heading of 150 is 60 past it, 100 only 10.
    assert_eq!(check_hit(at(100.0, 150.0), ORIGIN, quarter, 0.0), 1);
    assert_eq!(check_hit(at(100.0, 100.0), ORIGIN, quarter, 0.0), -2);
    // Yaw 350 (and -10, which fmodf wraps to it): heading 50 is 60 past it
    // across the 2pi seam (2A1908..2A1938).
    for yaw in [350.0f32.to_radians(), (-10.0f32).to_radians()] {
        assert_eq!(check_hit(at(100.0, 50.0), ORIGIN, yaw, 0.0), 1);
        assert_eq!(check_hit(at(100.0, 30.0), ORIGIN, yaw, 0.0), -2);
    }
}

#[test]
fn check_hit_square_on_reads_libm_half_pi() {
    // dz == 0 hands atan2f a zero x (2A1858): __ieee754_atan2f 11F184 answers
    // 0x3FC90FDA, one step under the 0x3FC90FDB of 2A19B4, so it still hits.
    assert_eq!(check_hit([100.0, 0.0, 0.0], ORIGIN, 0.0, 0.0), 1);
    assert_eq!(check_hit([100.0, 0.0, -0.5], ORIGIN, 0.0, 0.0), -2);
}

#[test]
fn first_hit_stores_the_position_then_a_still_hero_is_stuck() {
    let mut state = HeroDoorHit::default();
    assert_eq!(state.last, [MAX, 0.0]);
    let hero = at(100.0, 60.0);
    let hit = contact(hero, [0.0; 3]);
    // 2A164C..2A165C stores X/Z; inside 192 units the push is 8 along the
    // door's yaw (0: +Z), replacing the differ.
    let Some(Push::Set(vector)) = state.resolve(&hit) else {
        panic!("first hit must set the differ");
    };
    assert!(near(vector, [0.0, 0.25, 8.0]), "{vector:?}");
    assert_eq!(state.last, [hero[0], hero[2]]);
    // 2A1660..2A1690: the same X/Z again arms +0x198 = MAX; the push is 16
    // and is added, on this Run and every later hit.
    for _ in 0..2 {
        let Some(Push::Add(vector)) = state.resolve(&hit) else {
            panic!("a hero who did not move must be added to");
        };
        assert!(near(vector, [0.0, 0.25, 16.0]), "{vector:?}");
        assert_eq!(state.last, [hero[0], MAX]);
    }
    // 2A1430..2A143C: a Run without a hit resets both words.
    assert_eq!(state.resolve(&contact(at(100.0, 10.0), [0.0; 3])), None);
    assert_eq!(state.last, [MAX, 0.0]);
}

#[test]
fn a_moving_hero_alternates_store_and_clear() {
    let mut state = HeroDoorHit::default();
    assert!(matches!(
        state.resolve(&contact(at(100.0, 60.0), [0.0; 3])),
        Some(Push::Set(_))
    ));
    // 2A1680: another X/Z clears +0x194 only; the next hit stores again.
    let moved = at(100.0, 62.0);
    assert!(matches!(
        state.resolve(&contact(moved, [0.0; 3])),
        Some(Push::Set(_))
    ));
    assert_eq!(state.last, [MAX, 50.0]);
    assert!(matches!(
        state.resolve(&contact(moved, [0.0; 3])),
        Some(Push::Set(_))
    ));
    assert_eq!(state.last, [moved[0], moved[2]]);
}

#[test]
fn push_is_one_unit_from_192_and_turns_with_the_yaw() {
    let quarter = f32::from_bits(0x3fc9_0fdb);
    let hero = at(195.0, 150.0);
    let mut state = HeroDoorHit::default();
    let hit = Contact {
        yaw: quarter,
        ..contact(hero, [0.0; 3])
    };
    // 2A16DC: 195 is not under 192. Yaw 90 turns (0, 1) onto +X.
    let Some(Push::Set(vector)) = state.resolve(&hit) else {
        panic!("first hit must set the differ");
    };
    assert!(near(vector, [1.0, 0.25, 0.0]), "{vector:?}");
}

#[test]
fn a_step_from_beside_the_sector_into_it_is_pushed() {
    let mut state = HeroDoorHit::default();
    // Heading 45 now (-2); (+20, -20) ends at heading 60.8, 103.9 units out.
    let hero = at(100.0, 45.0);
    let Some(Push::Set(vector)) = state.resolve(&contact(hero, [20.0, 0.0, -20.0])) else {
        panic!("2A1608 treats the step as a hit");
    };
    assert!(near(vector, [0.0, 0.25, 8.0]), "{vector:?}");
    assert_eq!(state.last, [hero[0], hero[2]]);
}

#[test]
fn a_step_from_outside_the_reach_ends_on_the_201_ring() {
    let shift = [1000.0, 40.0, -300.0];
    let moved =
        |point: [f32; 3]| -> [f32; 3] { std::array::from_fn(|lane| point[lane] + shift[lane]) };
    let hero = moved(at(210.0, 60.0));
    let mut state = HeroDoorHit::default();
    let step = at(-20.0, 60.0);
    let outside = Contact {
        hero,
        door: shift,
        distance: 210.0,
        yaw: 0.0,
        frame: 0.0,
        differ: step,
        differ_y: 0.25,
    };
    // 210 units out (-1); the step ends 190 out at heading 60. 2A1558..2A15F8
    // scales that offset to 201: 9 units back along the heading, which is
    // (-9 sin 60, -9 cos 60) = (-7.794, -4.5).
    let Some(Push::Set(vector)) = state.resolve(&outside) else {
        panic!("a step into the sector must be replaced");
    };
    assert!(near(vector, [-7.794_229, 0.25, -4.5]), "{vector:?}");
    assert_eq!(state.last, [MAX, 0.0]);
    // The same step beside the sector is left alone.
    let beside = Contact {
        hero: moved(at(210.0, 20.0)),
        differ: at(-20.0, 20.0),
        ..outside
    };
    assert_eq!(state.resolve(&beside), None);
}
