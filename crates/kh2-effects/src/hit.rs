//! Hit sparks: which caster row a landed hit starts, where it sits and which
//! way it faces.
//!
//! An attack names a spark category (1-based, 0 = none) and a spread. The
//! hit's mask is its mode bits plus one category bit; the spark is the first
//! row of the attack's effect table whose category holds the whole mask.

use crate::pax::PaxElement;

/// Mode bit of an ordinary hit.
pub const MODE_HIT: u64 = 1;
/// Mode bit of a clash between two attacks.
pub const MODE_CLASH: u64 = 0x10;

/// The shared random word the spread draws step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HitRandom(pub u32);

impl HitRandom {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(0x10dcd);
        self.0
    }
}

/// The mask a hit looks rows up with; `None` when the attack has no spark.
/// A spread `k` moves the category up by a draw in `0..k`.
pub fn spark_mask(category: u8, spread: u8, mode: u64, random: &mut HitRandom) -> Option<u64> {
    if category == 0 {
        return None;
    }
    let mut shift = u32::from(category) - 1;
    if spread != 0 {
        let k = u64::from(spread);
        let draw = u64::from(random.next()) / (1u64 << 32).div_ceil(k);
        shift = shift.wrapping_add(draw as u32);
    }
    Some(mode | (1u64 << 32).wrapping_shl(shift))
}

/// The row a mask starts: the first whose category holds every bit of the
/// mask, looked up again by its id.
pub fn spark_row(rows: &[PaxElement], mask: u64) -> Option<&PaxElement> {
    let id = rows.iter().find(|row| row.category & mask == mask)?.id;
    rows.iter().find(|row| row.id == id)
}

/// xyz made unit length; a zero vector stays zero.
fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
    if len == 0.0 {
        return [0.0; 3];
    }
    let q = 1.0 / len;
    v.map(|x| x * q)
}

/// The hit's direction: level, from the attacker's place toward the
/// target's, unit length.
pub fn hit_direction(attacker: [f32; 3], target: [f32; 3]) -> [f32; 3] {
    normalize([target[0] - attacker[0], 0.0, target[2] - attacker[2]])
}

/// The angles (x, y, z) that turn an effect to face along `dir`.
pub fn vector_to_angle(dir: [f32; 3]) -> [f32; 3] {
    let level = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt();
    [(-dir[1]).atan2(level), dir[0].atan2(dir[2]), 0.0]
}

/// The hit mark on a target's collision ellipsoid (`centre`, radius
/// `horizontal` across and `vertical` up and down), on the side facing the
/// attack's point `attack`.
pub fn hitmark_position(
    attack: [f32; 3],
    centre: [f32; 3],
    horizontal: f32,
    vertical: f32,
) -> [f32; 3] {
    let mut d = [
        attack[0] - centre[0],
        attack[1] - centre[1],
        attack[2] - centre[2],
    ];
    let r = vertical;
    let y = if d[1] < -r {
        -r
    } else if r < d[1] {
        r
    } else {
        d[1]
    };
    let c = (y / r).abs();
    let s = (1.0 - c * c).sqrt();
    d[1] = 0.0;
    let k = horizontal * s;
    let mut d = normalize(d).map(|v| v * k);
    d[1] = y;
    [centre[0] + d[0], centre[1] + d[1], centre[2] + d[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u16, category: u64) -> PaxElement {
        PaxElement {
            effect: id,
            id,
            group: 0,
            fadeout_frame: 0,
            bone: 0,
            category,
            flags: 0,
            start_wait: 0.0,
            sound: -1,
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            bone_a: 0,
            bone_b: 0,
            ratio_a: 0.0,
            ratio_b: 0.0,
            adjust: 0,
        }
    }

    #[test]
    fn masks_pick_the_first_row_holding_them() {
        let mut random = HitRandom::default();
        assert_eq!(spark_mask(0, 0, MODE_HIT, &mut random), None);
        assert_eq!(spark_mask(1, 0, MODE_HIT, &mut random), Some(0x1_0000_0001));
        assert_eq!(spark_mask(3, 0, MODE_HIT, &mut random), Some(0x4_0000_0001));
        // The weapon's table: categories 1 and 2 for ordinary hits.
        let rows = [
            row(10, 0),
            row(1, 0x1_0000_0001),
            row(2, 0x2_0000_0001),
            row(3, 0x3_0000_0102),
        ];
        let id = |mask| spark_row(&rows, mask).map(|r| r.id);
        assert_eq!(id(0x1_0000_0001), Some(1));
        assert_eq!(id(0x2_0000_0001), Some(2));
        assert_eq!(id(0x4_0000_0001), None);
        // Another mode finds no ordinary row.
        assert_eq!(id(0x1_0000_0004), None);
        assert_eq!(id(0x2_0000_0002), Some(3));
    }

    #[test]
    fn spread_steps_the_shared_word() {
        let mut random = HitRandom(1);
        // 0x10dcd / ceil(2^32 / 3) is 0: the category stays.
        assert_eq!(spark_mask(1, 3, 1, &mut random), Some(0x1_0000_0001));
        assert_eq!(random.0, 0x10dcd);
        // Near the top of the word the draw reaches k - 1.
        let mut random = HitRandom(0xffff_ffff_u32.wrapping_mul(0x5_e9e5));
        let before = random;
        let mask = spark_mask(2, 4, 1, &mut random).unwrap();
        let draw = u64::from(before.0.wrapping_mul(0x10dcd)) / ((3 + (1u64 << 32)) / 4);
        assert_eq!(mask, 1 | (1u64 << (33 + draw)));
        assert!(draw < 4);
    }

    #[test]
    fn marks_sit_on_the_side_facing_the_attack() {
        // Level with the centre: the full horizontal radius toward it.
        let p = hitmark_position([10.0, 0.0, 0.0], [0.0, 0.0, 0.0], 2.0, 4.0);
        assert_eq!(p, [2.0, 0.0, 0.0]);
        // Above the top: clamped to the pole.
        let p = hitmark_position([0.0, -9.0, 3.0], [0.0, 0.0, 0.0], 2.0, 4.0);
        assert_eq!(p, [0.0, -4.0, 0.0]);
        // Half way up: the ellipse's width there.
        let p = hitmark_position([0.0, 2.0, 5.0], [1.0, 0.0, 0.0], 2.0, 4.0);
        let k = 2.0 * (1.0f32 - 0.25).sqrt();
        let n = (1.0f32 + 25.0).sqrt();
        assert!((p[0] - (1.0 - k / n)).abs() < 1e-6 && p[1] == 2.0);
        assert!((p[2] - 5.0 * k / n).abs() < 1e-6);
    }

    #[test]
    fn directions_turn_about_y() {
        let d = hit_direction([0.0, 5.0, 0.0], [3.0, -2.0, 4.0]);
        assert!((d[0] - 0.6).abs() < 1e-6 && d[1] == 0.0 && (d[2] - 0.8).abs() < 1e-6);
        let a = vector_to_angle(d);
        assert_eq!(a[0], 0.0);
        assert!((a[1] - 0.6f32.atan2(0.8)).abs() < 1e-6 && a[2] == 0.0);
        assert_eq!(hit_direction([1.0, 0.0, 1.0], [1.0, 9.0, 1.0]), [0.0; 3]);
    }
}
