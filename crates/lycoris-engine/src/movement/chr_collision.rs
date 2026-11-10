//! USA step0_00 `CChrCollisionManager` field geometry (r_collision.cpp), in
//! retail instruction order: the walk centre (GetMoveCollisionPosition
//! 2A1EF0), the walk square (CHRCOL_WALK::CreateCollisionSquare 2A1A00), the
//! 2D tests (IsCrossLines 2A5660 on VU0, IsCrossLineAndCircle 2A54D0,
//! IsPointInSquare 2A53E0), the box push-out (CollisionCheckOfChara2 2A35D0)
//! and the kick line test (CheckCollisionAndLine 2A3080).
//!
//! COP1 steps use `fall_control::ee` (`add.s`/`sub.s`/`mul.s` truncating with
//! the guard bit, `div.s`/`sqrt.s` nearest); VU0 macro steps use `crate::vu0`.
//! `mula.s`/`madd.s`/`msub.s` are the chopped product followed by the add.

use super::{CollisionCandidate, WalkVolume};
use crate::fall_control::ee;

/// A `C2DVector` (x, z).
pub type Point = [f32; 2];

const TAU: f32 = f32::from_bits(0x40c9_0fdb);

/// `SQUARE_RADIANT` 372580: the edge-mask push heading (-1 = use the line
/// between the centres).
pub const SQUARE_RADIANT: [u32; 16] = [
    0xbf80_0000,
    0x3fc9_0fdb,
    0x4049_0fdb,
    0x4016_cbe4,
    0x4096_cbe4,
    0xbf80_0000,
    0x407b_53d2,
    0x4049_0fdb,
    0x0000_0000,
    0x3f49_0fdb,
    0xbf80_0000,
    0x3fc9_0fdb,
    0x40af_ede0,
    0x0000_0000,
    0x4096_cbe4,
    0xbf80_0000,
];

/// The push-out clearance CollisionCheckOfChara2 adds (2A4078, 0x3D23D70A).
const BOX_CLEARANCE: f32 = f32::from_bits(0x3d23_d70a);

/// fmodf 1216A8 by 2pi, then `add.s` 2pi when `c.lt.s` 0 (2A3670..2A369C).
pub(crate) fn wrap_angle(angle: f32) -> f32 {
    let angle = crate::world::fall_ground::fmodf(angle, TAU);
    if ee::lt(angle, 0.0) {
        ee::add(angle, TAU)
    } else {
        angle
    }
}

/// precious_sincosf 1E8D30 as `[cos, sin]` (out +8, +0xC). Every caller here
/// passes an fmodf-wrapped angle in [0, 2pi], inside the model's range, so
/// its range refusal is never reached.
fn precious(angle: f32) -> [f32; 2] {
    crate::head_look::precious_sincos(angle).unwrap_or([0.0; 2])
}

/// CCharacterCollision::GetMoveCollisionPosition 2A1EF0..2A1FF8: the root
/// translation plus the walk offset turned by fast_sincosf 1E8E60 of `yaw`.
/// A zero offset (`c.eq.s` 0 on x, then on z) returns the root unchanged.
#[must_use]
pub fn get_move_collision_position(world: [f32; 3], volume: WalkVolume, yaw: f32) -> [f32; 3] {
    if ee::eq(0.0, volume.centre_x) && ee::eq(0.0, volume.centre_z) {
        return world;
    }
    let [cosine, sine] = crate::particles::math::fast_sincos(yaw);
    let x = ee::add(
        ee::mul(volume.centre_x, cosine),
        ee::mul(volume.centre_z, sine),
    );
    let z = ee::add(
        ee::mul(volume.centre_x, ee::neg(sine)),
        ee::mul(volume.centre_z, cosine),
    );
    [
        ee::add(world[0], x),
        ee::add(world[1], 0.0),
        ee::add(world[2], z),
    ]
}

/// CHRCOL_WALK::CreateCollisionSquare 2A1A00 (box walks only, shape byte 0):
/// precious_sincosf of `angle`, half extents +0x10/+0x14.
#[must_use]
pub fn create_collision_square(volume: WalkVolume, centre: Point, angle: f32) -> [Point; 4] {
    let [cosine, sine] = precious(angle);
    let (cx, cz) = (centre[0], centre[1]);
    let x_sin = ee::mul(volume.half_x, sine);
    let z_sin = ee::mul(volume.half_z, sine);
    let x_cos = ee::mul(volume.half_x, cosine);
    let z_cos = ee::mul(volume.half_z, cosine);
    [
        [
            ee::add(cx, ee::sub(x_cos, z_sin)),
            ee::add(cz, ee::add(x_sin, z_cos)),
        ],
        [
            ee::add(cx, ee::sub(ee::neg(x_cos), z_sin)),
            ee::add(cz, ee::add(ee::neg(x_sin), z_cos)),
        ],
        [
            ee::add(cx, ee::add(ee::neg(x_cos), z_sin)),
            ee::add(cz, ee::sub(ee::neg(x_sin), z_cos)),
        ],
        [
            ee::add(cx, ee::add(x_cos, z_sin)),
            ee::add(cz, ee::sub(x_sin, z_cos)),
        ],
    ]
}

/// IsCrossLines 2A5660 (VU0 macro): segment AB against segment CD. Both side
/// products must be strictly negative and the cross product non-zero; the
/// crossing point is A + (cross(C - A, v) * u) / cross(u, v) per lane (VDIV).
#[must_use]
pub fn is_cross_lines(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    use crate::vu0::{add, div, mul, sub};
    let zero = 0.0;
    let vf1 = [a[0], a[1], c[0], c[1]];
    let vf2 = [b[0], b[1], d[0], d[1]];
    let vf3: [f32; 4] = std::array::from_fn(|lane| sub(vf2[lane], vf1[lane]));
    // 2A56BC..2A5700: (Cy, Ax, Dy, Ax) and (Ay, Cx, Ay, Dx) against u.
    let vf4 = [
        add(zero, vf1[3]),
        add(zero, vf1[0]),
        add(zero, vf2[3]),
        add(zero, vf1[0]),
    ];
    let vf5 = [
        add(zero, vf1[1]),
        add(zero, vf1[2]),
        add(zero, vf1[1]),
        add(zero, vf2[2]),
    ];
    let vf6 = [
        add(zero, vf3[0]),
        add(zero, vf3[1]),
        add(zero, vf3[0]),
        add(zero, vf3[1]),
    ];
    let vf7: [f32; 4] = std::array::from_fn(|lane| sub(vf5[lane], vf4[lane]));
    let mut vf8: [f32; 4] = std::array::from_fn(|lane| mul(vf7[lane], vf6[lane]));
    vf8[0] = add(vf8[0], vf8[1]);
    vf8[2] = add(vf8[2], vf8[3]);
    vf8[0] = mul(vf8[0], vf8[2]);
    if !ee::lt(vf8[0], 0.0) {
        return None;
    }
    // 2A571C..2A576C: (Ay, Cx, By, Cx) and (Cy, Ax, Cy, Bx) against v.
    let mut vf4 = [
        add(zero, vf1[1]),
        add(zero, vf1[2]),
        add(zero, vf2[1]),
        add(zero, vf1[2]),
    ];
    let vf5 = [
        add(zero, vf1[3]),
        add(zero, vf1[0]),
        add(zero, vf1[3]),
        add(zero, vf2[0]),
    ];
    let vf6 = [
        add(zero, vf3[2]),
        add(zero, vf3[3]),
        add(zero, vf3[2]),
        add(zero, vf3[3]),
    ];
    let vf9: [f32; 4] = std::array::from_fn(|lane| sub(vf5[lane], vf4[lane]));
    let mut vf8: [f32; 4] = std::array::from_fn(|lane| mul(vf9[lane], vf6[lane]));
    vf8[0] = add(vf8[0], vf8[1]);
    vf8[2] = add(vf8[2], vf8[3]);
    vf8[0] = mul(vf8[0], vf8[2]);
    vf4[3] = mul(vf3[3], vf3[0]);
    vf4[1] = mul(vf3[1], vf3[2]);
    vf8[3] = sub(vf4[3], vf4[1]);
    if !ee::lt(vf8[0], 0.0) || ee::eq(0.0, vf8[3]) {
        return None;
    }
    // 2A579C..2A57E8: the crossing point.
    let divisor = [add(zero, vf8[3]), add(zero, vf8[3])];
    let mut numerator = [mul(vf7[0], vf3[2]), mul(vf9[1], vf3[3])];
    numerator[0] = sub(numerator[0], numerator[1]);
    numerator[1] = add(zero, numerator[0]);
    numerator = [mul(numerator[0], vf3[0]), mul(numerator[1], vf3[1])];
    Some([
        add(vf1[0], div(numerator[0], divisor[0])),
        add(vf1[1], div(numerator[1], divisor[1])),
    ])
}

/// IsCrossLineAndCircle 2A54D0: both ends inside (`c.lt.s` r*r) is no
/// crossing; an inside start swaps to the end with the direction negated.
/// The nearer root t = (-b - sqrt.s(b*b - 4a*c)) / 2a (`div.s`) gives H, and
/// IsCrossLines(start, end, H + (dz, dx), H - (dz, dx)) decides.
#[must_use]
pub fn is_cross_line_and_circle(
    start: Point,
    end: Point,
    centre: Point,
    radius: f32,
) -> Option<Point> {
    let radius_square = ee::mul(radius, radius);
    let mut dx = ee::sub(end[0], start[0]);
    let mut rel_x = ee::sub(start[0], centre[0]);
    let mut rel_z = ee::sub(start[1], centre[1]);
    let mut square_x = ee::mul(rel_x, rel_x);
    let mut square_z = ee::mul(rel_z, rel_z);
    let mut dz = ee::sub(end[1], start[1]);
    let mut base = start;
    if ee::lt(ee::add(square_x, square_z), radius_square) {
        rel_x = ee::sub(end[0], centre[0]);
        rel_z = ee::sub(end[1], centre[1]);
        square_x = ee::mul(rel_x, rel_x);
        square_z = ee::mul(rel_z, rel_z);
        if ee::lt(ee::add(square_x, square_z), radius_square) {
            return None;
        }
        base = end;
        dx = ee::neg(dx);
        dz = ee::neg(dz);
    }
    let c = ee::sub(ee::add(square_x, square_z), radius_square);
    let a = ee::add(ee::mul(dx, dx), ee::mul(dz, dz));
    let half_b = ee::add(ee::mul(dx, rel_x), ee::mul(dz, rel_z));
    let b = ee::add(half_b, half_b);
    let four_a = ee::mul(4.0, a);
    let discriminant = ee::sub(ee::mul(b, b), ee::mul(four_a, c));
    if ee::lt(discriminant, 0.0) {
        return None;
    }
    let root = ee::sqrt(discriminant);
    let t = ee::div(ee::sub(ee::neg(b), root), ee::add(a, a));
    let hit = [
        ee::add(base[0], ee::mul(dx, t)),
        ee::add(base[1], ee::mul(dz, t)),
    ];
    let across_start = [ee::add(hit[0], dz), ee::add(hit[1], dx)];
    let across_end = [ee::sub(hit[0], dz), ee::sub(hit[1], dx)];
    is_cross_lines(start, end, across_start, across_end)?;
    Some(hit)
}

/// IsPointInSquare 2A53E0: every edge's `mula.s`/`msub.s` side value
/// (e.x * (p.z - s.z) - e.z * (p.x - s.x)) must not be `c.lt.s` 0.
#[must_use]
pub fn is_point_in_square(square: &[Point; 4], point: Point) -> bool {
    (0..4).all(|edge| {
        let start = square[edge];
        let end = square[(edge + 1) & 3];
        let along = ee::mul(ee::sub(end[0], start[0]), ee::sub(point[1], start[1]));
        let side = ee::sub(
            along,
            ee::mul(ee::sub(end[1], start[1]), ee::sub(point[0], start[0])),
        );
        !ee::lt(side, 0.0)
    })
}

fn edge(square: &[Point; 4], index: usize) -> (Point, Point) {
    (square[index], square[(index + 1) & 3])
}

fn squared(d: Point) -> f32 {
    ee::add(ee::mul(d[0], d[0]), ee::mul(d[1], d[1]))
}

/// CChrCollisionManager::CollisionCheckOfChara2 2A35D0 (at least one walk is
/// a box). `position + differ` is the walker's centre; on a resolved hit
/// `differ` x/z gain the push-out. Returns whether the walks touch.
pub fn collision_check_of_chara2(
    walk: WalkVolume,
    yaw: f32,
    position: [f32; 3],
    differ: &mut [f32; 3],
    other: &CollisionCandidate,
    resolve: bool,
) -> bool {
    let own_circle = !walk.box_shape;
    let other_circle = !other.volume.box_shape;
    let own_radius = walk.radius;
    let other_radius = other.volume.radius;
    // 2A3638..2A36B0.
    let own = [
        ee::add(position[0], differ[0]),
        ee::add(position[2], differ[2]),
    ];
    let own_angle = wrap_angle(ee::sub(TAU, yaw));
    // CreateCollisionSquare writes nothing for a circle walk, and no circle
    // square is read below.
    let own_square = if own_circle {
        [[0.0; 2]; 4]
    } else {
        create_collision_square(walk, own, own_angle)
    };
    // 2A36B4..2A3720.
    let centre = [other.centre[0], other.centre[2]];
    let other_angle = wrap_angle(ee::sub(TAU, other.yaw));
    let other_square = if other_circle {
        [[0.0; 2]; 4]
    } else {
        create_collision_square(other.volume, centre, other_angle)
    };

    // 2A3724..2A387C: the edge mask.
    let mut edges = 0usize;
    if !own_circle && !other_circle {
        for own_edge in 0..4 {
            let (a, b) = edge(&own_square, own_edge);
            for other_edge in 0..4 {
                let (c, d) = edge(&other_square, other_edge);
                if is_cross_lines(a, b, c, d).is_some() {
                    edges |= 1 << other_edge;
                }
            }
        }
    } else if own_circle {
        for index in 0..4 {
            let (a, b) = edge(&other_square, index);
            if is_cross_line_and_circle(a, b, own, own_radius).is_some() {
                edges |= 1 << index;
            }
        }
    } else {
        for index in 0..4 {
            let (a, b) = edge(&own_square, index);
            if is_cross_line_and_circle(a, b, centre, other_radius).is_some() {
                edges |= 1 << index;
            }
        }
    }
    // 2A3880..2A38C4.
    if edges == 0 {
        if !own_circle && is_point_in_square(&own_square, centre) {
            edges = 15;
        }
        if !other_circle && is_point_in_square(&other_square, own) {
            edges = 15;
        }
    }
    if edges == 0 {
        return false;
    }
    if !resolve {
        return true;
    }

    // 2A38F0..2A39D4: the push heading.
    let reach = ee::mul(2.0, other_radius);
    let heading = f32::from_bits(SQUARE_RADIANT[edges]);
    let direction = if ee::eq(-1.0, heading) {
        [ee::sub(own[0], centre[0]), ee::sub(own[1], centre[1])]
    } else {
        let base = if !own_circle && other_circle {
            own_angle
        } else {
            other_angle
        };
        let [cosine, sine] = precious(wrap_angle(ee::add(heading, base)));
        [ee::mul(reach, cosine), ee::mul(reach, sine)]
    };

    let mut best = 0.0f32;
    // sp+0x168/0x16C. Every arm below writes it before reading it except the
    // circle arm's IsCrossLineAndCircle miss (2A3C64 ignores its result).
    let mut push: Point = [0.0; 2];
    if !own_circle && !other_circle {
        // 2A39EC..2A3B94.
        for corner in own_square {
            let tip = [
                ee::add(corner[0], direction[0]),
                ee::add(corner[1], direction[1]),
            ];
            for index in 0..4 {
                let (c, d) = edge(&other_square, index);
                if let Some(hit) = is_cross_lines(corner, tip, c, d) {
                    let delta = [ee::sub(hit[0], corner[0]), ee::sub(hit[1], corner[1])];
                    let square = squared(delta);
                    if ee::lt(best, square) {
                        push = delta;
                        best = square;
                    }
                }
            }
        }
        for corner in other_square {
            let tip = [
                ee::sub(corner[0], direction[0]),
                ee::sub(corner[1], direction[1]),
            ];
            for index in 0..4 {
                let (c, d) = edge(&own_square, index);
                if let Some(hit) = is_cross_lines(corner, tip, c, d) {
                    let delta = [ee::sub(hit[0], corner[0]), ee::sub(hit[1], corner[1])];
                    let square = squared(delta);
                    if ee::lt(best, square) {
                        best = square;
                        push = [ee::neg(delta[0]), ee::neg(delta[1])];
                    }
                }
            }
        }
    } else if own_circle {
        // 2A3BA0..2A3CAC: the first box edge the inward probe crosses.
        for index in 0..4 {
            let far = other_square[(index + 2) & 3];
            let near = other_square[(index + 1) & 3];
            let probe = [
                ee::add(ee::mul(ee::sub(far[0], near[0]), own_radius), own[0]),
                ee::add(ee::mul(ee::sub(far[1], near[1]), own_radius), own[1]),
            ];
            let (c, d) = edge(&other_square, index);
            if let Some(hit) = is_cross_lines(probe, own, c, d) {
                if let Some(boundary) = is_cross_line_and_circle(probe, own, own, own_radius) {
                    push = boundary;
                }
                push = [ee::sub(hit[0], push[0]), ee::sub(hit[1], push[1])];
                best = squared(push);
                break;
            }
        }
        // 2A3CB0..2A3DA8: box corners inside the circle.
        let radius_square = ee::mul(own_radius, own_radius);
        if ee::eq(0.0, best) {
            for corner in other_square {
                let away = [ee::sub(own[0], corner[0]), ee::sub(own[1], corner[1])];
                if !ee::le(squared(away), radius_square) {
                    continue;
                }
                let from = [
                    ee::sub(corner[0], direction[0]),
                    ee::sub(corner[1], direction[1]),
                ];
                if let Some(hit) = is_cross_line_and_circle(from, corner, own, own_radius) {
                    let delta = [ee::sub(hit[0], corner[0]), ee::sub(hit[1], corner[1])];
                    let square = squared(delta);
                    if ee::lt(best, square) {
                        best = square;
                        push = [ee::neg(delta[0]), ee::neg(delta[1])];
                    }
                }
            }
        }
    } else {
        // 2A3DB0..2A3F64: the shortest own edge crossing of the probe from
        // the circle boundary.
        for index in 0..4 {
            let far = own_square[(index + 2) & 3];
            let near = own_square[(index + 1) & 3];
            let probe = [
                ee::add(ee::mul(ee::sub(far[0], near[0]), other_radius), centre[0]),
                ee::add(ee::mul(ee::sub(far[1], near[1]), other_radius), centre[1]),
            ];
            let Some(boundary) = is_cross_line_and_circle(probe, centre, centre, other_radius)
            else {
                continue;
            };
            let back = [
                ee::mul(ee::sub(centre[0], boundary[0]), own_radius),
                ee::mul(ee::sub(centre[1], boundary[1]), own_radius),
            ];
            let from = [ee::add(boundary[0], back[0]), ee::add(boundary[1], back[1])];
            let (c, d) = edge(&own_square, index);
            if let Some(hit) = is_cross_lines(from, boundary, c, d) {
                let first = ee::eq(0.0, best);
                let delta = [ee::sub(boundary[0], hit[0]), ee::sub(boundary[1], hit[1])];
                let square = squared(delta);
                if first || !ee::le(best, square) {
                    best = square;
                    push = delta;
                }
            }
        }
        // 2A3F68..2A4054: own corners inside the circle.
        let radius_square = ee::mul(other_radius, other_radius);
        if ee::eq(0.0, best) {
            for corner in own_square {
                let away = [ee::sub(centre[0], corner[0]), ee::sub(centre[1], corner[1])];
                if !ee::le(squared(away), radius_square) {
                    continue;
                }
                let from = [
                    ee::sub(corner[0], direction[0]),
                    ee::sub(corner[1], direction[1]),
                ];
                if let Some(hit) = is_cross_line_and_circle(from, corner, centre, other_radius) {
                    let delta = [ee::sub(hit[0], corner[0]), ee::sub(hit[1], corner[1])];
                    let square = squared(delta);
                    if ee::lt(best, square) {
                        push = delta;
                        best = square;
                    }
                }
            }
        }
    }

    // 2A4058..2A40F4.
    if ee::le(best, 0.0) {
        let length = ee::sqrt(squared(direction));
        differ[0] = ee::add(differ[0], ee::div(direction[0], length));
        differ[2] = ee::add(differ[2], ee::div(direction[1], length));
    } else {
        let root = ee::sqrt(best);
        let reach = ee::add(BOX_CLEARANCE, root);
        differ[0] = ee::add(differ[0], ee::mul(reach, ee::div(push[0], root)));
        differ[2] = ee::add(differ[2], ee::mul(reach, ee::div(push[1], root)));
    }
    true
}

/// CChrCollisionManager::CheckCollisionAndLine 2A3080..2A3224: the line's
/// x/z against the walk at its GetMoveCollisionPosition centre (`yaw`
/// unwrapped there). Circle walks use IsCrossLineAndCircle; box walks wrap
/// 2pi - yaw once each way (no fmodf, 2A3190..2A31B4) and test the four
/// square edges with IsCrossLines.
#[must_use]
pub fn check_collision_and_line(
    world: [f32; 3],
    yaw: f32,
    volume: WalkVolume,
    start: Point,
    end: Point,
) -> bool {
    let centre = get_move_collision_position(world, volume, yaw);
    let centre = [centre[0], centre[2]];
    if !volume.box_shape {
        return is_cross_line_and_circle(start, end, centre, volume.radius).is_some();
    }
    let mut angle = ee::sub(TAU, yaw);
    if ee::lt(angle, 0.0) {
        angle = ee::add(angle, TAU);
    } else if ee::le(TAU, angle) {
        angle = ee::sub(angle, TAU);
    }
    let square = create_collision_square(volume, centre, angle);
    (0..4).any(|index| {
        let (a, b) = edge(&square, index);
        is_cross_lines(a, b, start, end).is_some()
    })
}

#[cfg(test)]
#[path = "../../tests/unit/movement/chr_collision.rs"]
mod tests;
