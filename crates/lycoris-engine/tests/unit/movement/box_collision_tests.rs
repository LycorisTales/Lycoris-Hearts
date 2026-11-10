use super::*;

fn cylinder(radius: f32) -> WalkVolume {
    WalkVolume {
        centre_x: 0.0,
        centre_z: 0.0,
        height: 10.0,
        radius,
        half_x: 0.0,
        half_z: 0.0,
        box_shape: false,
    }
}

fn rectangular(half_x: f32, half_z: f32) -> WalkVolume {
    WalkVolume {
        radius: half_x.hypot(half_z),
        half_x,
        half_z,
        box_shape: true,
        ..cylinder(0.0)
    }
}

fn obstacle(volume: WalkVolume) -> CollisionCandidate {
    CollisionCandidate {
        slot: 1,
        yaw: 0.0,
        centre: [0.0; 3],
        volume,
    }
}

fn context(volume: WalkVolume, candidates: &[CollisionCandidate]) -> CharacterCollision<'_> {
    CharacterCollision {
        slot: 0,
        yaw: 0.0,
        volume: Some(volume),
        candidates,
        resolve: true,
        enrolled: true,
    }
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
}

#[test]
fn cylinder_slides_along_box_face_with_clearance() {
    let candidates = [obstacle(rectangular(10.0, 5.0))];
    let collision = context(cylinder(2.0), &candidates);
    let position = [14.0, 0.0, -2.0];
    let result = collision_check_of_chara(&collision, position, [-3.0, -1.0, 3.0], true);
    assert!(!result.blocked);
    assert_eq!(result.hit, Some(1));
    close(position[0] + result.differ[0], 12.04);
    close(result.differ[1], -1.0);
    close(result.differ[2], 3.0);
    assert!(!collision_check_of_chara(&collision, position, result.differ, false).blocked);
}

#[test]
fn cylinder_clears_box_corner_diagonally() {
    let candidates = [obstacle(rectangular(10.0, 5.0))];
    let collision = context(cylinder(2.0), &candidates);
    let position = [13.0, 0.0, 8.0];
    let result = collision_check_of_chara(&collision, position, [-2.0, 0.0, -2.0], true);
    assert!(!result.blocked);
    assert_eq!(result.hit, Some(1));
    let from_corner = [
        position[0] + result.differ[0] - 10.0,
        position[2] + result.differ[2] - 5.0,
    ];
    // CollisionCheckOfChara2 2A3CB0..2A3DA8: the corner probe runs at 45
    // degrees, so IsCrossLineAndCircle's IsCrossLines check (2A560C) gets a
    // zero first side product and misses; with no push length retail adds
    // the unit SQUARE_RADIANT[9] heading (2A40C0..2A40F4): differ x/z
    // 0xBFA57D86, 1 + 1/sqrt(2) from the corner on each axis.
    close(from_corner[0], from_corner[1]);
    close(from_corner[0], 1.707_106_8);
    close(from_corner[0].hypot(from_corner[1]), 2.414_213_6);
}

#[test]
fn rotated_box_uses_its_face_normal() {
    let yaw = 0.61;
    let candidates = [CollisionCandidate {
        yaw,
        ..obstacle(rectangular(8.0, 3.0))
    }];
    let collision = context(cylinder(2.0), &candidates);
    let position = rotate_local_step([12.0, 0.0, 0.0], 0.0, yaw);
    let step = rotate_local_step([-3.0, 0.0, 0.0], 0.0, yaw);
    let result = collision_check_of_chara(&collision, position, step, true);
    assert!(!result.blocked);
    assert_eq!(result.hit, Some(1));
    let world = std::array::from_fn(|lane| position[lane] + result.differ[lane]);
    let local = rotate_local_step(world, 0.0, -yaw);
    close(local[0], 10.04);
    close(local[2], 0.0);
}

#[test]
fn push_into_another_obstacle_stops_the_walk() {
    let candidates = [
        obstacle(rectangular(10.0, 5.0)),
        CollisionCandidate {
            slot: 2,
            centre: [15.0, 0.0, 0.0],
            ..obstacle(cylinder(2.0))
        },
    ];
    let collision = context(cylinder(2.0), &candidates);
    let result = collision_check_of_chara(&collision, [14.0, 0.0, 0.0], [-3.0, -1.0, 0.0], true);
    assert!(result.blocked);
    assert_eq!(result.hit, Some(1));
    assert_eq!(result.differ, [0.0, -1.0, 0.0]);
}
