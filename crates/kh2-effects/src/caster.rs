//! Where a caster row places its effect: the row's transform carried
//! through the bone it names, then the PDT header's own transform.

use crate::math::{self, IDENTITY, Mat4, vu0_sin_cos};
use crate::pax::PaxElement;
use crate::pdt::PdtHeader;

/// Row flag: the effect follows the bone (otherwise it stays where the row puts it).
pub const FOLLOW: u32 = 1;
/// Row flag: the bone is read only until the effect starts.
pub const PLACE_ONCE: u32 = 2;
/// Row flag: only the bone's position is taken; the row's own rotation stays.
pub const POSITION_ONLY: u32 = 4;
/// Row flag: the bone's scale multiplies the row's.
pub const BONE_SCALE: u32 = 0x100;
/// Bone ids with this bit name points on the owner instead of a bone.
pub const SPECIAL_BONE: i16 = 0x4000;

fn rot_x(a: f32) -> Mat4 {
    let (s, c) = vu0_sin_cos(a);
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, c, s, 0.0],
        [0.0, -s, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn rot_y(a: f32) -> Mat4 {
    let (s, c) = vu0_sin_cos(a);
    [
        [c, 0.0, -s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn rot_z(a: f32) -> Mat4 {
    let (s, c) = vu0_sin_cos(a);
    [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Rotation by radians applying X, then Y, then Z.
pub fn rotation(a: [f32; 3]) -> Mat4 {
    math::mul(&math::mul(&rot_z(a[2]), &rot_y(a[1])), &rot_x(a[0]))
}

/// Effect to world for a row on a bone (`bone` is the bone's world matrix).
/// `None` when the PDT header asks for a rotation, which is not ported.
pub fn effect_world(bone: &Mat4, row: &PaxElement, header: &PdtHeader) -> Option<Mat4> {
    let t = row.translation;
    let s = row.scale;
    if row.flags & POSITION_ONLY != 0 {
        let p = math::apply(bone, &[t[0], t[1], t[2], 1.0]);
        return placed([p[0], p[1], p[2]], row.rotation, s, header);
    }
    let mut world = rotation(row.rotation);
    world[3] = [t[0], t[1], t[2], 1.0];
    let m = math::mul(bone, &world);
    for i in 0..3 {
        let l = math::len_sq3(&m[i]).sqrt();
        let k = if row.flags & BONE_SCALE != 0 {
            s[i] * l
        } else {
            s[i]
        };
        world[i] = math::scale4(&math::normalize3(&m[i]), k);
    }
    world[3] = [m[3][0], m[3][1], m[3][2], 1.0];
    with_header(world, header)
}

/// Effect to world from the effect's own position, angles and scale (no
/// bone), then the PDT header's transform.
pub fn placed(
    position: [f32; 3],
    angle: [f32; 3],
    scale: [f32; 3],
    header: &PdtHeader,
) -> Option<Mat4> {
    let mut world = rotation(angle);
    for (r, k) in world.iter_mut().zip(scale).take(3) {
        *r = math::scale4(r, k);
    }
    world[3] = [position[0], position[1], position[2], 1.0];
    with_header(world, header)
}

fn with_header(world: Mat4, header: &PdtHeader) -> Option<Mat4> {
    if header.angle[..3] != [0, 0, 0] {
        return None;
    }
    let mut own = IDENTITY;
    for (i, row) in own.iter_mut().enumerate().take(3) {
        row[i] = header.scale[i];
    }
    own[3] = [header.offset[0], header.offset[1], header.offset[2], 1.0];
    Some(math::mul(&world, &own))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(flags: u32) -> PaxElement {
        PaxElement {
            effect: 0,
            id: 0,
            group: 0,
            fadeout_frame: 0,
            bone: 0,
            category: 0,
            flags,
            start_wait: 0.0,
            sound: -1,
            translation: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_PI_2],
            scale: [2.0, 2.0, 2.0],
            bone_a: 0,
            bone_b: 0,
            ratio_a: 0.0,
            ratio_b: 0.0,
            adjust: 0,
        }
    }

    fn header() -> PdtHeader {
        PdtHeader {
            bbox: [0.0; 32],
            offset: [0.0, 0.0, 0.0, 1.0],
            angle: [0; 4],
            scale: [1.0; 4],
            use_texture: [0; 16],
            use_shape: [0; 16],
            use_model: [0; 16],
            use_vsf: [0; 16],
            work_size: 0,
            packet_size: 0,
            view_clip_stop: 0,
            chr_scale: 0,
            bind_pos_only: 0,
            non_ambient: 0,
            se_number: 0,
            se_volume_add: 0,
            se_wait: 0.0,
            bone: 0,
            wait: 0.0,
            reserve: 0,
        }
    }

    fn close(a: &Mat4, b: &Mat4) -> bool {
        a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(x, y)| (x - y).abs() < 1e-5)
    }

    /// A bone turned a quarter about y, scaled 3, at (10, 0, 0).
    fn bone() -> Mat4 {
        [
            [0.0, 0.0, -3.0, 0.0],
            [0.0, 3.0, 0.0, 0.0],
            [3.0, 0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0, 1.0],
        ]
    }

    #[test]
    fn bone_rotation_carries_the_row() {
        let w = effect_world(&bone(), &row(FOLLOW), &header()).unwrap();
        // Row z-quarter then bone: x -> y -> y, y -> -x -> -(0,0,-1) = +z.
        let want = [
            [0.0, 2.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
            [2.0, 0.0, 0.0, 0.0],
            [19.0, 6.0, -3.0, 1.0],
        ];
        assert!(close(&w, &want), "{w:?}");
        // With the bone's scale kept.
        let w = effect_world(&bone(), &row(FOLLOW | BONE_SCALE), &header()).unwrap();
        assert!((w[0][1] - 6.0).abs() < 1e-5);
    }

    #[test]
    fn position_only_keeps_the_row_rotation() {
        let w = effect_world(&bone(), &row(FOLLOW | POSITION_ONLY), &header()).unwrap();
        let want = [
            [0.0, 2.0, 0.0, 0.0],
            [-2.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
            [19.0, 6.0, -3.0, 1.0],
        ];
        assert!(close(&w, &want), "{w:?}");
    }
}
