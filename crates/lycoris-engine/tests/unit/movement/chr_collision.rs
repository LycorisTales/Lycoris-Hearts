use super::*;

fn walk(half_x: f32, half_z: f32, box_shape: bool) -> WalkVolume {
    WalkVolume {
        centre_x: 3.0,
        height: 10.0,
        centre_z: 4.0,
        radius: 2.0,
        half_x,
        half_z,
        box_shape,
    }
}

/// GetMoveCollisionPosition 2A1F78..2A1FF8: fast_sincosf of the yaw, the
/// mula.s/madd.s turn of (+0x0, +0x8), add.s onto the root.
#[test]
fn move_collision_position_turns_the_offset_with_fast_sincosf() {
    let world = [100.0, -7.0, 50.0];
    let yaw = 1.0;
    let [c, s] = crate::particles::math::fast_sincos(yaw);
    let x = ee::add(world[0], ee::add(ee::mul(3.0, c), ee::mul(4.0, s)));
    let z = ee::add(world[2], ee::add(ee::mul(3.0, ee::neg(s)), ee::mul(4.0, c)));
    let centre = get_move_collision_position(world, walk(0.0, 0.0, false), yaw);
    assert_eq!(centre.map(f32::to_bits), [x, -7.0, z].map(f32::to_bits));
    // A zero offset returns the root as it is.
    let zero = WalkVolume {
        centre_x: 0.0,
        centre_z: -0.0,
        ..walk(0.0, 0.0, false)
    };
    assert_eq!(get_move_collision_position(world, zero, yaw), world);
}

/// IsCrossLines 2A5660: strict straddling on both segments, a non-zero cross
/// product, and the VU0 crossing point.
#[test]
fn is_cross_lines_needs_a_strict_straddle() {
    assert_eq!(
        is_cross_lines([0.0, 0.0], [10.0, 0.0], [5.0, -5.0], [5.0, 5.0]),
        Some([5.0, 0.0])
    );
    // An end on the other line (product 0) is no crossing.
    assert_eq!(
        is_cross_lines([0.0, 0.0], [10.0, 0.0], [5.0, 0.0], [5.0, 5.0]),
        None
    );
    assert_eq!(
        is_cross_lines([0.0, 0.0], [10.0, 0.0], [0.0, 1.0], [10.0, 1.0]),
        None
    );
}

/// IsCrossLineAndCircle 2A54D0: the nearer root from the outside start, then
/// the IsCrossLines check through H +/- (dz, dx). A 45-degree line makes that
/// check degenerate (dx*dx - dz*dz = 0), so retail reports no crossing even
/// through the centre.
#[test]
fn is_cross_line_and_circle_takes_the_nearer_root_and_misses_diagonals() {
    assert_eq!(
        is_cross_line_and_circle([-10.0, 0.0], [10.0, 0.0], [0.0, 0.0], 5.0),
        Some([-5.0, 0.0])
    );
    // Inside start: the outside end becomes the base and the direction flips.
    assert_eq!(
        is_cross_line_and_circle([0.0, 0.0], [10.0, 0.0], [0.0, 0.0], 5.0),
        Some([5.0, 0.0])
    );
    // Both ends inside.
    assert_eq!(
        is_cross_line_and_circle([0.0, 0.0], [1.0, 0.0], [0.0, 0.0], 5.0),
        None
    );
    assert_eq!(
        is_cross_line_and_circle([10.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0),
        Some([5.0, 0.0])
    );
    assert_eq!(
        is_cross_line_and_circle([-10.0, -10.0], [10.0, 10.0], [0.0, 0.0], 5.0),
        None
    );
}

/// CreateCollisionSquare 2A1A00 and IsPointInSquare 2A53E0.
#[test]
fn collision_square_corners_follow_create_collision_square() {
    let volume = walk(10.0, 5.0, true);
    let angle = 0.25;
    let square = create_collision_square(volume, [1.0, 2.0], angle);
    let [c, s] = crate::head_look::precious_sincos(angle).unwrap();
    let x_cos = ee::mul(10.0, c);
    let z_sin = ee::mul(5.0, s);
    let x_sin = ee::mul(10.0, s);
    let z_cos = ee::mul(5.0, c);
    assert_eq!(
        square[0][0].to_bits(),
        ee::add(1.0, ee::sub(x_cos, z_sin)).to_bits()
    );
    assert_eq!(
        square[0][1].to_bits(),
        ee::add(2.0, ee::add(x_sin, z_cos)).to_bits()
    );
    assert_eq!(
        square[2][1].to_bits(),
        ee::add(2.0, ee::sub(ee::neg(x_sin), z_cos)).to_bits()
    );
    assert!(is_point_in_square(&square, [1.0, 2.0]));
    assert!(!is_point_in_square(&square, [20.0, 2.0]));
}

/// CollisionCheckOfChara2 2A4058..2A40F4: with no push length the differ
/// moves by the unit heading; SQUARE_RADIANT[15] is -1, so a box fully
/// containing a circle centre pushes along the centre line.
#[test]
fn contained_circle_moves_one_unit_along_the_centre_line() {
    let own = WalkVolume {
        centre_x: 0.0,
        centre_z: 0.0,
        ..walk(0.0, 0.0, false)
    };
    let other = CollisionCandidate {
        slot: 1,
        yaw: 0.0,
        centre: [0.0; 3],
        volume: WalkVolume {
            radius: 40.0,
            ..walk(30.0, 30.0, true)
        },
    };
    let mut differ = [3.0, 0.0, 4.0];
    assert!(collision_check_of_chara2(
        own,
        0.0,
        [0.0; 3],
        &mut differ,
        &other,
        true
    ));
    let length = ee::sqrt(ee::add(ee::mul(3.0, 3.0), ee::mul(4.0, 4.0)));
    assert_eq!(
        differ[0].to_bits(),
        ee::add(3.0, ee::div(3.0, length)).to_bits()
    );
    assert_eq!(
        differ[2].to_bits(),
        ee::add(4.0, ee::div(4.0, length)).to_bits()
    );
    let mut unresolved = [3.0, 0.0, 4.0];
    assert!(collision_check_of_chara2(
        own,
        0.0,
        [0.0; 3],
        &mut unresolved,
        &other,
        false
    ));
    assert_eq!(unresolved, [3.0, 0.0, 4.0]);
}
