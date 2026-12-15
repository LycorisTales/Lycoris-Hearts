//! Ordered local-coordinate calculations shared by prepared and ordinary terrain queries.
use crate::r5900::{
    add_register as add, div_register as div, mul_register as mul, operand, pattern_value,
};

#[inline]
pub fn sub(a: f32, b: f32) -> f32 {
    add(a, -b)
}
fn value(a: f32) -> f64 {
    pattern_value(operand(a).to_bits())
}
fn lt(a: f32, b: f32) -> bool {
    value(a) < value(b)
}
fn le(a: f32, b: f32) -> bool {
    value(a) <= value(b)
}
fn eq(a: f32, b: f32) -> bool {
    value(a) == value(b)
}

pub fn local_xz(point: [f32; 3], origin: [f32; 3]) -> [f32; 2] {
    [sub(point[0], origin[0]), sub(point[2], origin[2])]
}

pub fn directed_edge(p: [f32; 4], q: [f32; 4], [x, z]: [f32; 2]) -> f32 {
    sub(
        mul(sub(q[0], p[0]), sub(z, p[2])),
        mul(sub(q[2], p[2]), sub(x, p[0])),
    )
}
/// VU0 macro lanes then FPU: the plane through a, b, c at local x/z. A zero
/// is added before each product; a zero X/Z determinant divides by one.
pub fn cross_point_y(x: f32, z: f32, a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> f32 {
    let lift = |value| add(0.0, value);
    let first = [sub(b[0], a[0]), sub(b[1], a[1]), sub(b[2], a[2])];
    let second = [sub(c[0], a[0]), sub(c[1], a[1]), sub(c[2], a[2])];
    let determinant = sub(lift(mul(first[0], second[2])), mul(first[2], second[0]));
    let normal_x = sub(
        mul(lift(first[1]), lift(second[2])),
        mul(lift(first[2]), lift(second[1])),
    );
    let normal_z = sub(
        mul(lift(first[0]), lift(second[1])),
        mul(lift(first[1]), lift(second[0])),
    );
    let sum = add(
        lift(mul(sub(x, a[0]), normal_x)),
        mul(sub(z, a[2]), normal_z),
    );
    let divisor = if eq(0.0, determinant) {
        1.0
    } else {
        determinant
    };
    add(div(sum, divisor), a[1])
}

/// The mean of the lowest and highest Y.
pub fn middle_point(a: f32, b: f32, c: f32) -> f32 {
    let (mut low, mut high) = if lt(a, b) { (a, b) } else { (b, a) };
    if !le(low, c) {
        low = c;
    } else if lt(high, c) {
        high = c;
    }
    mul(0.5, add(low, high))
}

/// A cast is prepared once per group. Both ends must straddle strictly.
pub struct Cast {
    start: [f32; 2],
    end: [f32; 2],
    motion: [f32; 2],
}
impl Cast {
    pub fn new(start: [f32; 2], end: [f32; 2]) -> Self {
        Self {
            start,
            end,
            motion: [sub(end[0], start[0]), sub(end[1], start[1])],
        }
    }
    pub fn intersection(&self, first: [f32; 3], second: [f32; 3]) -> Option<[f32; 2]> {
        let Self { start, end, motion } = *self;
        // The edge's ends lie on both sides of the motion.
        let behind = sub(start[1], first[2]);
        let side_a = add(
            mul(motion[0], behind),
            mul(motion[1], sub(first[0], start[0])),
        );
        let side_b = add(
            mul(motion[0], sub(start[1], second[2])),
            mul(motion[1], sub(second[0], start[0])),
        );
        if !lt(mul(side_a, side_b), 0.0) {
            return None;
        }
        // The motion's ends lie on both sides of the edge.
        let span = [sub(second[0], first[0]), sub(second[2], first[2])];
        let across = mul(span[1], sub(start[0], first[0]));
        let side_from = add(mul(span[0], sub(first[2], start[1])), across);
        let side_to = add(
            mul(span[0], sub(first[2], end[1])),
            mul(span[1], sub(end[0], first[0])),
        );
        if !lt(mul(side_from, side_to), 0.0) {
            return None;
        }
        // The product divides, not a precomputed parameter.
        let denominator = sub(mul(motion[0], span[1]), mul(motion[1], span[0]));
        if eq(0.0, denominator) {
            return None;
        }
        let numerator = sub(mul(span[0], behind), across);
        let cross = [
            add(start[0], div(mul(motion[0], numerator), denominator)),
            add(start[1], div(mul(motion[1], numerator), denominator)),
        ];

        Some(cross)
    }

    pub fn distance(&self, cross: [f32; 2]) -> f32 {
        let dx = sub(cross[0], self.start[0]);
        let dz = sub(cross[1], self.start[1]);
        crate::r5900::sqrt_register(add(mul(dx, dx), mul(dz, dz)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_edge_preserves_an_inclusive_zero() {
        assert_eq!(
            directed_edge([0.; 4], [2049., 0., 2049.125, 0.], [2049.125, 2049.25]),
            0.0
        );
    }
    #[test]
    fn intersection_divides_each_motion_product_separately() {
        let cast = Cast::new([0., 0.], [7., 12.]);
        let [x, z] = cast.intersection([1., 0., -1.], [1., 0., 10.]).unwrap();
        assert_eq!((x, z.to_bits()), (1., 0x3fdb6db7));
        assert!(cast.intersection([7., 0., 11.], [7., 0., 13.]).is_none());
    }
}
