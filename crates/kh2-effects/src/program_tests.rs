//! Per-program checks against values worked out from the game code.

use std::sync::Arc;

use crate::math::{self, IDENTITY, Mat4};
use crate::pdt::FRAME_ONE;
use crate::testutil::*;
use crate::{Instance, Rng, Scene, monochrome, pack_colour};

fn inst(entries: Vec<Ent>) -> Instance {
    Instance::new(Arc::new(pdt(100, false, entries)))
}

fn st(fx: &Instance) -> &[u8] {
    &fx.part(fx.part_ids()[0]).unwrap().state
}

fn f3(s: &[u8], o: usize) -> [f32; 3] {
    [0, 4, 8].map(|k| f32::from_le_bytes(s[o + k..o + k + 4].try_into().unwrap()))
}

fn i3(s: &[u8], o: usize) -> [i32; 3] {
    [0, 4, 8].map(|k| i32::from_le_bytes(s[o + k..o + k + 4].try_into().unwrap()))
}

fn u4(s: &[u8], o: usize) -> [u16; 4] {
    [0, 2, 4, 6].map(|k| u16::from_le_bytes(s[o + k..o + k + 2].try_into().unwrap()))
}

fn mat(s: &[u8], o: usize) -> Mat4 {
    let mut m = [[0.0; 4]; 4];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            let a = o + 16 * r + 4 * c;
            *v = f32::from_le_bytes(s[a..a + 4].try_into().unwrap());
        }
    }
    m
}

fn close(a: &Mat4, b: &Mat4) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(x, y)| (x - y).abs() < 1e-5)
}

fn local(fx: &Instance) -> Mat4 {
    fx.part(fx.part_ids()[0]).unwrap().local
}

fn draw(fx: &Instance) -> Mat4 {
    fx.part(fx.part_ids()[0]).unwrap().draw
}

fn translate(x: f32, y: f32, z: f32) -> Mat4 {
    let mut m = IDENTITY;
    m[3] = [x, y, z, 1.0];
    m
}

/// Point, Angle and Scale add their record when its frame comes up.
#[test]
fn point_angle_scale() {
    let mut fx = inst(vec![ent(
        36,
        vec![
            it(
                40,
                16,
                vec![(0, f(&[1.5, -2.0, 3.0])), (2, f(&[0.25, 0.0, 0.0]))],
                &[0],
            ),
            it(
                41,
                16,
                vec![(0, i(&[0x100, -5, 7])), (1, i(&[i32::MAX, 0, 0]))],
                &[12],
            ),
            it(42, 16, vec![(0, f(&[1.0, 1.0, 0.5]))], &[24]),
        ],
    )]);
    let want_pos = [
        [1.5, -2.0, 3.0],
        [1.5, -2.0, 3.0],
        [1.75, -2.0, 3.0],
        [1.75, -2.0, 3.0],
    ];
    let want_ang = [[0x100, -5, 7], [0x100i32.wrapping_add(i32::MAX), -5, 7]];
    for t in 0..4 {
        fx.calc_tick();
        assert_eq!(f3(st(&fx), 0), want_pos[t], "tick {t}");
        assert_eq!(i3(st(&fx), 12), want_ang[t.min(1)], "tick {t}");
        assert_eq!(f3(st(&fx), 24), [1.0, 1.0, 0.5]);
        fx.draw_tick(false);
    }
}

/// Move, Accele, SclMove, SclAccele: rate += record when due, value += rate.
#[test]
fn float_steps() {
    for prog in [28, 30, 36, 38] {
        let mut fx = inst(vec![ent(
            24,
            vec![it(
                prog,
                16,
                vec![(0, f(&[1.0, 0.0, 0.0])), (2, f(&[0.0, 2.0, 0.0]))],
                &[0, 12],
            )],
        )]);
        let want = [
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 2.0, 0.0],
            [4.0, 4.0, 0.0],
        ];
        for (t, w) in want.iter().enumerate() {
            fx.tick(false);
            assert_eq!(f3(st(&fx), 0), *w, "program {prog} tick {t}");
        }
    }
}

/// AngMove, AngAccele: the same with wrapping integers.
#[test]
fn int_steps() {
    for prog in [29, 37] {
        let mut fx = inst(vec![ent(
            24,
            vec![it(
                prog,
                16,
                vec![(0, i(&[0x4000, -1, i32::MAX]))],
                &[0, 12],
            )],
        )]);
        fx.tick(false);
        fx.tick(false);
        assert_eq!(
            i3(st(&fx), 0),
            [0x8000, -2, i32::MAX.wrapping_mul(2)],
            "program {prog}"
        );
    }
}

/// ColMove, ColAccele: four u16 channels that wrap.
#[test]
fn colour_steps() {
    for prog in [31, 39] {
        let mut fx = inst(vec![ent(
            16,
            vec![it(prog, 12, vec![(0, h(&[1, 0xffff, 0, 2]))], &[0, 8])],
        )]);
        fx.tick(false);
        assert_eq!(u4(st(&fx), 0), [1, 0xffff, 0, 2]);
        fx.tick(false);
        assert_eq!(u4(st(&fx), 0), [2, 0xfffe, 0, 4], "program {prog}");
    }
}

/// Color adds its record, then packs 4.7 fixed channels to bytes at +8.
#[test]
fn color_packs() {
    let mut fx = inst(vec![ent(
        12,
        vec![it(
            43,
            12,
            vec![
                (0, h(&[0x4000, 0x2000, 0x1000, 0x4000])),
                (1, h(&[0x3fff, 0, 0, 0])),
            ],
            &[0],
        )],
    )]);
    fx.colour = [0.5, 1.0, 1.0, 1.0];
    fx.calc_tick();
    assert_eq!(&st(&fx)[8..12], &[0x40, 0x40, 0x20, 0x80]);
    fx.draw_tick(false);
    fx.colour = [1.0; 4];
    fx.calc_tick();
    // 0x7fff caps at 32767 -> 255.
    assert_eq!(&st(&fx)[8..12], &[0xff, 0x40, 0x20, 0x80]);

    // Green at 0x8000 or more sign-extends into blue and alpha.
    assert_eq!(
        pack_colour([0x100, 0x8000, 0x80, 0x80], [1.0; 4]),
        [2, 255, 255, 255]
    );
    assert_eq!(
        pack_colour([0x100, 0x7fff, 0x80, 0x80], [1.0; 4]),
        [2, 255, 1, 1]
    );
    // 100*0.3 + 200*0.59 + 50*0.11 = 153.5 -> 153.
    assert_eq!(monochrome([100, 200, 50, 7]), [153, 153, 153, 7]);
}

/// Paused: nothing moves, but Color still packs.
#[test]
fn paused_holds() {
    let mut fx = inst(vec![ent(
        36,
        vec![
            it(36, 16, vec![(0, f(&[1.0, 0.0, 0.0]))], &[0, 12]),
            it(43, 12, vec![(0, h(&[0x4000, 0, 0, 0]))], &[24]),
        ],
    )]);
    fx.paused = true;
    for _ in 0..3 {
        fx.tick(false);
    }
    let p = fx.part(fx.part_ids()[0]).unwrap();
    assert_eq!((p.frame, fx.frame), (0, 0));
    assert_eq!(f3(&p.state, 0), [0.0; 3]);
    assert_eq!(p.state[32], 0);
    fx.colour = [0.5; 4];
    fx.paused = false;
    fx.calc_tick();
    assert_eq!(p_state(&fx)[32], 0x40);
    assert!(fx.errors().is_empty());
}

/// Steps take two fields: one-field frames alternate held and stepped
/// (the held one still spawns its parts), a four-field frame takes two steps,
/// and the stop mask holds a stepped frame too.
#[test]
fn steps_take_two_fields() {
    let entry = || {
        ent(
            36,
            vec![
                it(36, 16, vec![(0, f(&[1.0, 0.0, 0.0]))], &[0, 12]),
                it(43, 12, vec![(0, h(&[0x4000, 0, 0, 0]))], &[24]),
            ],
        )
    };
    let mut fx = inst(vec![entry()]);
    let mut frames = Vec::new();
    for _ in 0..4 {
        fx.run_fields(1.0, false);
        frames.push(fx.frame);
    }
    assert_eq!(frames, [0, FRAME_ONE, FRAME_ONE, 2 * FRAME_ONE]);
    let mut held = inst(vec![entry()]);
    held.run_fields(1.0, false);
    assert_eq!((held.frame, held.part_ids().len()), (0, 1));
    let mut fast = inst(vec![entry()]);
    fast.run_fields(4.0, false);
    assert_eq!((fast.frame, fast.pace), (2 * FRAME_ONE, 0.0));
    let mut stopped = inst(vec![entry()]);
    stopped.stopped = true;
    stopped.run_fields(2.0, false);
    assert_eq!(stopped.frame, 0);
    assert!(stopped.stopped);
}

fn p_state(fx: &Instance) -> Vec<u8> {
    st(fx).to_vec()
}

/// A part looping at frame 2 from frame 0: reset clears the rate only and the
/// fast-forward tick replays frame 0, so the value keeps growing by one.
#[test]
fn loop_reset_and_fast_forward() {
    let mut e = ent(
        24,
        vec![it(36, 16, vec![(0, f(&[1.0, 0.0, 0.0]))], &[0, 12])],
    );
    e.loop_start = 0;
    e.loop_end = 2 * FRAME_ONE;
    let mut fx = inst(vec![e]);
    let mut seen = Vec::new();
    for _ in 0..5 {
        fx.calc_tick();
        seen.push(f3(st(&fx), 0)[0]);
        fx.draw_tick(false);
    }
    // Each loop's fast-forward replays frame 0 once more.
    assert_eq!(seen, [1.0, 2.0, 4.0, 5.0, 7.0]);
}

/// One draw of the inline generator from R = 0x3f800000, worked by hand.
#[test]
fn rng_sample_by_hand() {
    let mut g = Rng::default();
    assert_eq!(g.sample(), 0x7f_ffea as f32 / 8_388_608.0);
    assert_eq!(g.r, 0x3fff_ffea);
    assert_eq!(g.sample(), 0x2bf as f32 / 8_388_608.0);
    assert_eq!(g.r, 0x3f80_02bf);
}

/// RandFloat: r = 2·r1 drawn at frame 0, target += s·r − s; reapplied when a
/// later record comes due.
#[test]
fn rand_float() {
    let mut fx = inst(vec![ent(
        8,
        vec![it(
            51,
            16,
            vec![
                (0, [i(&[4]), f(&[2.0]), vec![0]].concat()),
                (2, [i(&[-1]), f(&[1.0]), vec![0]].concat()),
            ],
            &[0],
        )],
    )]);
    let r1 = 0x7f_ffea as f32 / 8_388_608.0;
    fx.tick(false);
    let s = st(&fx);
    assert_eq!(f32::from_le_bytes(s[0..4].try_into().unwrap()), r1 + r1);
    assert_eq!(
        f32::from_le_bytes(s[4..8].try_into().unwrap()),
        0x3f_ffea as f32 / 2_097_152.0
    );
    fx.tick(false);
    fx.tick(false);
    // Frame 2 applies the stored value to the scratch target.
    assert_eq!(
        f32::from_le_bytes(fx.scratch[0..4].try_into().unwrap()),
        (r1 + r1) - 1.0
    );
    assert_eq!(fx.rng.r, 0x3fff_ffea);
}

/// RandFV with two samples: r = r1 + r2 for all three components.
#[test]
fn rand_fv() {
    let rec = [i(&[4]), f(&[1.0, 2.0, 0.5]), vec![1]].concat();
    let mut fx = inst(vec![ent(16, vec![it(63, 24, vec![(0, rec)], &[0])])]);
    fx.tick(false);
    let s = st(&fx);
    let ulp = 1.0 / 8_388_608.0;
    assert_eq!(
        f32::from_le_bytes(s[0..4].try_into().unwrap()),
        0x80_02a9 as f32 * ulp
    );
    assert_eq!(
        f3(s, 4),
        [
            0x2a9 as f32 * ulp,
            0x2a9 as f32 * ulp * 2.0,
            0x2a9 as f32 * ulp * 0.5
        ]
    );
}

/// RandIV: integer targets get trunc(s·r − s), drawn when the record is due.
#[test]
fn rand_iv() {
    let rec = [i(&[4]), i(&[100, -50, 0]), vec![0]].concat();
    let mut fx = inst(vec![ent(16, vec![it(66, 24, vec![(1, rec)], &[0])])]);
    fx.tick(false);
    assert_eq!(i3(st(&fx), 4), [0, 0, 0]);
    fx.tick(false);
    // r = 2·0x7fffea/2^23 = 1.9999948: 99.99948 -> 99, -49.99974 -> -49.
    assert_eq!(i3(st(&fx), 4), [99, -49, 0]);
}

fn trs(angle: [i32; 3], scale: [f32; 3], pos: [f32; 3], matrix: u32) -> Vec<It> {
    vec![
        it(40, 16, vec![(0, f(&pos))], &[0]),
        it(41, 16, vec![(0, i(&angle))], &[12]),
        it(42, 16, vec![(0, f(&scale))], &[24]),
        it(matrix, 4, vec![(0, vec![])], &[0, 12, 24]),
    ]
}

/// MatrixXYZ: rotation rows scaled per row, translation from the position.
#[test]
fn matrix_xyz() {
    let mut fx = inst(vec![ent(
        36,
        trs([0x4000, 0, 0], [2.0, 3.0, 4.0], [5.0, 6.0, 7.0], 87),
    )]);
    fx.calc_tick();
    // cos 90° is the table's sin(π) entry.
    let c = f32::from_bits(0x250d_3000);
    let want = [
        [2.0, 0.0, 0.0, 0.0],
        [0.0, 3.0 * c, 3.0, 0.0],
        [0.0, -4.0, 4.0 * c, 0.0],
        [5.0, 6.0, 7.0, 1.0],
    ];
    assert_eq!(local(&fx), want);
}

/// Rotation orders: X then Y sends +x to −z; Y then X sends it to +y.
#[test]
fn matrix_orders() {
    for (prog, want) in [
        (87, [0.0, 0.0, -1.0]),
        (90, [0.0, 1.0, 0.0]),
        (91, [0.0, 0.0, -1.0]),
    ] {
        let mut fx = inst(vec![ent(
            36,
            trs([0x4000, 0x4000, 0], [1.0; 3], [0.0; 3], prog),
        )]);
        fx.calc_tick();
        let v = math::apply(&local(&fx), &[1.0, 0.0, 0.0, 0.0]);
        assert!(
            v.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6),
            "{prog}: {v:?}"
        );
    }
}

/// MatrixScl: a diagonal scale with the translation.
#[test]
fn matrix_scl_and_smatrix() {
    let mut fx = inst(vec![ent(
        24,
        vec![
            it(40, 16, vec![(0, f(&[1.0, 2.0, 3.0]))], &[0]),
            it(42, 16, vec![(0, f(&[4.0, 5.0, 6.0]))], &[12]),
            it(94, 4, vec![(0, vec![])], &[0, 12]),
            it(84, 4, vec![(0, vec![])], &[12]),
        ],
    )]);
    fx.calc_tick();
    let mut want = IDENTITY;
    want[0][0] = 4.0;
    want[1][1] = 5.0;
    want[2][2] = 6.0;
    want[3] = [1.0, 2.0, 3.0, 1.0];
    assert_eq!(local(&fx), want);
    assert_eq!(fx.s_matrix, Some((fx.part_ids()[0], 12)));
}

/// RyjMatrixNoRot: the inverse view rotation, scaled and placed.
#[test]
fn matrix_no_rot() {
    let mut fx = inst(vec![ent(
        36,
        trs([0; 3], [2.0, 3.0, 4.0], [7.0, 8.0, 9.0], 96),
    )]);
    let mut view = math::rot_z(0x4000);
    view[3] = [1.0, 2.0, 3.0, 1.0];
    fx.set_scene(&Scene {
        view,
        ..Scene::default()
    });
    fx.calc_tick();
    let c = f32::from_bits(0x250d_3000);
    let want = [
        [2.0 * c, -2.0, 0.0, 0.0],
        [3.0, 3.0 * c, 0.0, 0.0],
        [0.0, 0.0, 4.0, 0.0],
        [7.0, 8.0, 9.0, 1.0],
    ];
    assert_eq!(local(&fx), want);
}

/// ParMatrix and KeParMatR on a part an emitter would have spawned.
#[test]
fn parent_matrices() {
    let child = |prog| {
        let mut e = ent(
            24,
            vec![
                it(40, 16, vec![(0, f(&[1.0, 0.0, 0.0]))], &[0]),
                it(42, 16, vec![(0, f(&[1.0, 1.0, 1.0]))], &[12]),
                it(94, 4, vec![(0, vec![])], &[0, 12]),
                it(prog, 4, vec![(0, vec![])], &[]),
            ],
        );
        e.start = 0x7fff_ffff;
        e
    };
    for prog in [105, 106] {
        let mut fx = inst(vec![
            ent(36, trs([0, 0, 0x4000], [2.0; 3], [10.0, 0.0, 0.0], 87)),
            child(prog),
        ]);
        fx.tick(false);
        let parent = fx.part_ids()[0];
        let kid = fx.spawn(1, Some(parent));
        fx.tick(false);
        assert_eq!(
            fx.part(kid).unwrap().local,
            IDENTITY,
            "skipped on its birth tick"
        );
        fx.tick(false);
        let l = fx.part(kid).unwrap().local;
        let c = f32::from_bits(0x250d_3000);
        // Parent row 0 is (2c, 2, 0): (1,0,0,1) -> (10 + 2c, 2, 0, 1).
        assert_eq!(l[3], [10.0 + 2.0 * c, 2.0, 0.0, 1.0], "program {prog}");
        if prog == 105 {
            assert_eq!(l[0], [1.0, 0.0, 0.0, 0.0]);
        } else {
            // Rotation follows the parent's (unit) rows.
            assert!(close(
                &[l[0], l[1], l[2], [0.0; 4]],
                &[
                    [0.0, 1.0, 0.0, 0.0],
                    [-1.0, 0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0; 4]
                ]
            ));
        }
    }
    // Without a parent the program reports and leaves the matrix alone.
    let mut fx = inst(vec![ent(36, trs([0; 3], [1.0; 3], [0.0; 3], 105))]);
    fx.tick(false);
    assert_eq!(fx.errors().len(), 1);
}

fn scene() -> Scene {
    let mut world = IDENTITY;
    world[0][0] = 2.0;
    world[1][1] = 2.0;
    world[2][2] = 2.0;
    world[3] = [10.0, 0.0, 0.0, 1.0];
    Scene {
        world,
        view: translate(0.0, 0.0, -5.0),
        proj: IDENTITY,
    }
}

/// DrawMatrix / DrawMatrixLoop: local · world · view · proj.
#[test]
fn draw_matrix() {
    for prog in [112, 217] {
        let mut items = trs([0; 3], [1.0; 3], [1.0, 0.0, 0.0], 87);
        items.push(it(prog, 4, vec![(0, vec![])], &[]));
        let mut fx = inst(vec![ent(36, items)]);
        let mut s = scene();
        let mut proj = IDENTITY;
        proj[0][0] = 3.0;
        s.proj = proj;
        fx.set_scene(&s);
        fx.calc_tick();
        let want = [
            [6.0, 0.0, 0.0, 0.0],
            [0.0, 2.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
            [36.0, 0.0, -5.0, 1.0],
        ];
        assert_eq!(draw(&fx), want, "program {prog}");
    }
}

/// DrawMatrixFront keeps the local rotation (times the effect scale) and
/// moves only the position through world and view.
#[test]
fn draw_matrix_front() {
    let mut items = trs([0, 0, 0x2000], [1.0; 3], [1.0, 2.0, 3.0], 87);
    items.push(it(113, 4, vec![(0, vec![])], &[]));
    let mut fx = inst(vec![ent(36, items)]);
    let mut s = scene();
    s.view = math::mul(&translate(0.0, 0.0, -5.0), &math::rot_y(0x4000));
    fx.set_scene(&s);
    fx.calc_tick();
    let l = local(&fx);
    let d = draw(&fx);
    assert_eq!(d[0], math::scale4(&l[0], 2.0));
    assert_eq!(d[1], math::scale4(&l[1], 2.0));
    assert_eq!(d[3], math::apply(&fx.frames().world_view, &l[3]));
    // (1,2,3)·2 + (10,0,0) = (12,4,6); rotate Y 90: (12,4,6)·rotY = (12c+6, 4, -12+6c); then z-5.
    let c = f32::from_bits(0x250d_3000);
    assert!(
        (d[3][0] - (12.0 * c + 6.0)).abs() < 1e-5
            && (d[3][2] - (-12.0 + 6.0 * c - 5.0)).abs() < 1e-5
    );
}

/// DrawMatrixWood: rotation by the effect's camera-facing up-axis frame.
#[test]
fn draw_matrix_wood() {
    let mut items = trs([0; 3], [1.0; 3], [1.0, 2.0, 3.0], 87);
    items.push(it(115, 4, vec![(0, vec![])], &[]));
    let mut fx = inst(vec![ent(36, items)]);
    fx.set_scene(&Scene {
        view: math::rot_x(0x2000),
        ..Scene::default()
    });
    fx.calc_tick();
    let d = draw(&fx);
    // Up (0,1,0) seen tilted 45°: the billboard is the view tilt itself.
    let r = std::f32::consts::FRAC_1_SQRT_2;
    let want = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, r, r, 0.0],
        [0.0, -r, r, 0.0],
        [0.0; 4],
    ];
    assert!(close(&[d[0], d[1], d[2], [0.0; 4]], &want), "{d:?}");
    assert_eq!(
        d[3],
        math::apply(&fx.frames().world_view_proj, &[1.0, 2.0, 3.0, 1.0])
    );
}

/// RyjDrawMatrixWorld uses the effect matrix captured at birth.
#[test]
fn draw_matrix_world_captures() {
    let mut items = trs([0; 3], [1.0; 3], [1.0, 2.0, 3.0], 87);
    items.push(it(120, 4, vec![(0, vec![])], &[0, 36]));
    let mut fx = inst(vec![ent(100, items)]);
    fx.set_scene(&Scene {
        world: translate(5.0, 0.0, 0.0),
        ..Scene::default()
    });
    fx.tick(false);
    fx.set_scene(&Scene {
        world: translate(100.0, 0.0, 0.0),
        view: translate(0.0, 0.0, -1.0),
        ..Scene::default()
    });
    fx.tick(false);
    assert_eq!(draw(&fx)[3], [6.0, 2.0, 2.0, 1.0]);
}

fn zc(prog: u32, modes: &[u8]) -> Instance {
    let mut items = vec![
        it(40, 16, vec![(0, f(&[1.0, 2.0, 3.0]))], &[0]),
        it(42, 16, vec![(0, f(&[1.0, 1.0, 1.0]))], &[12]),
        it(94, 4, vec![(0, vec![])], &[0, 12]),
    ];
    for (n, &m) in modes.iter().enumerate() {
        let rec = [f(&[0.0, 0.0, 1.0, 2.0, 2.0, 2.0]), vec![m]].concat();
        items.push(it(prog, 32, vec![(0, rec)], &[24 + 64 * n as i32]));
    }
    let mut fx = inst(vec![ent(24 + 64 * modes.len() as i32, items)]);
    fx.set_scene(&scene());
    fx.calc_tick();
    fx
}

fn diag(d: f32, row3: [f32; 4]) -> Mat4 {
    [
        [d, 0.0, 0.0, 0.0],
        [0.0, d, 0.0, 0.0],
        [0.0, 0.0, d, 0.0],
        row3,
    ]
}

/// KeZCrct per mode, with world = 2·I at (10,0,0) and view at z −5.
#[test]
fn z_correct() {
    let fx = zc(124, &[0, 1, 2, 3, 5]);
    let s = st(&fx);
    assert_eq!(mat(s, 24), diag(4.0, [12.0, 4.0, 3.0, 1.0]));
    assert_eq!(mat(s, 88), diag(4.0, [12.0, 4.0, 2.0, 1.0]));
    assert_eq!(mat(s, 152), diag(4.0, [12.0, 4.0, 3.0, 1.0]));
    assert!(close(&mat(s, 216), &diag(2.0, [11.0, 2.0, -1.0, 1.0])));
    assert_eq!(mat(s, 280), diag(2.0, [1.0, 2.0, 3.0, 1.0]));
}

/// KeZCrctShp per mode: rows by the effect scale, position by the record.
#[test]
fn z_correct_shape() {
    let fx = zc(125, &[0, 1, 2, 3]);
    let s = st(&fx);
    assert_eq!(mat(s, 24), diag(2.0, [14.0, 8.0, 9.0, 1.0]));
    assert_eq!(mat(s, 88), diag(2.0, [14.0, 8.0, 8.0, 1.0]));
    assert_eq!(mat(s, 152), diag(2.0, [14.0, 8.0, 9.0, 1.0]));
    assert_eq!(mat(s, 216), diag(2.0, [0.0; 4]));
}

/// Unknown and unported programs are listed and skipped.
#[test]
fn unported_listed() {
    let mut fx = inst(vec![ent(
        16,
        vec![
            it(208, 32, vec![(0, vec![])], &[0]),
            it(999, 4, vec![(0, vec![])], &[0]),
        ],
    )]);
    fx.tick(true);
    let u: Vec<_> = fx.unported().map(|u| (u.program, u.slot)).collect();
    use crate::Slot::*;
    assert!(u.contains(&(208, Calc)) && u.contains(&(208, Construct)));
    assert!(u.contains(&(208, Draw)));
    assert_eq!(fx.draws().len(), 1);
    // An unknown id is listed once, when the instance is made.
    assert!(u.contains(&(999, Calc)));
}

fn shape(frames: usize) -> crate::dpd::Shape {
    crate::dpd::Shape {
        number: 0,
        tex_base: 0,
        clut_base: 0,
        packet_size: 0,
        anim_id: 0,
        anim_version: 0,
        anim_flag: 0,
        seq_count: frames as i16,
        x: 0,
        y: 0,
        size: 0,
        frames: (0..frames)
            .map(|k| crate::dpd::ShapeFrame {
                address: 0,
                wait: 512,
                seq_flag: if k + 1 == frames { 0x80 } else { 0 },
                flag: 0,
                vu_address: 0,
                tex0: crate::dpd::Tex0::new(0),
                sprites: Vec::new(),
            })
            .collect(),
    }
}

/// DrawShapeX: speed 256 against waits of 512 steps a frame every two
/// ticks; the frame drawn lags the counter by one tick; the last frame's
/// head loops back to 0.
#[test]
fn shape_animation() {
    let mut rec = i(&[0]);
    rec.extend(h(&[256, 0]));
    rec.extend([0, 0, 0, 1, 0, 0, 0, 0]);
    let mut fx = inst(vec![ent(
        32,
        vec![it(142, 20, vec![(0, rec)], &[0, 8, 0, 0])],
    )]);
    fx.set_assets(vec![shape(3)], Vec::new(), Vec::new());
    let mut shown = Vec::new();
    for _ in 0..7 {
        fx.tick(true);
        match fx.draws() {
            [crate::DrawRequest::Shape(s)] => shown.push(s.frame),
            d => panic!("{d:?}"),
        }
    }
    assert_eq!(shown, [0, 0, 1, 1, 2, 2, 0]);
    assert_eq!(u4(st(&fx), 0)[..3], [256, 0, 0]);
}

/// VertexApLc: three parts per burst from the set's vertices in order,
/// wrapping, then a two-tick wait.
#[test]
fn vertex_emitter_births() {
    let mut rec = h(&[0]);
    rec.extend([3, 2, 0, 0]);
    rec.extend(&[0, 0][..]);
    rec.extend(i(&[1, 16]));
    let child = Ent {
        start: 0x7fff_0000,
        ..ent(32, vec![it(1, 4, vec![(0, vec![])], &[0])])
    };
    let mut fx = inst(vec![ent(8, vec![it(177, 20, vec![(0, rec)], &[0])]), child]);
    let mut model = crate::model::Model::parse(&model_blob()).unwrap();
    model.positions = vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    let vsf = crate::dpd::Vsf {
        number: 0,
        model: 0,
        indices: vec![2, 0],
    };
    fx.set_assets(Vec::new(), vec![Some(vsf)], vec![model]);
    let born = |fx: &Instance| -> Vec<[f32; 3]> {
        fx.part_ids()
            .into_iter()
            .filter_map(|id| fx.part(id).filter(|p| p.group == 1))
            .map(|p| f3(&p.state, 16))
            .collect()
    };
    fx.tick(true);
    let mut b = born(&fx);
    b.sort_by(|a, c| a.partial_cmp(c).unwrap());
    assert_eq!(b, [[1.0, 2.0, 3.0], [7.0, 8.0, 9.0], [7.0, 8.0, 9.0]]);
    // Next vertex 1, one tick left.
    let emitter = fx
        .part_ids()
        .into_iter()
        .find_map(|id| fx.part(id).filter(|p| p.group == 0))
        .unwrap();
    assert_eq!(u4(&emitter.state, 0)[..2], [1, 1]);
    fx.tick(true);
    assert_eq!(born(&fx).len(), 3);
    fx.tick(true);
    assert_eq!(born(&fx).len(), 6);
}

/// DrawMdlTs3's scroll: rates step, positions step, then a due record adds.
#[test]
fn model_scroll() {
    let mut rec = i(&[0xffff]);
    rec.extend(f(&[1.0, 2.0, 0.5, 0.0, 0.0, 1.0]));
    let mut fx = inst(vec![ent(
        48,
        vec![it(139, 40, vec![(0, rec)], &[0, 8, 16, 0])],
    )]);
    fx.tick(true);
    let s = st(&fx);
    assert_eq!((f3(s, 16), f3(s, 28)), ([1.0, 2.0, 0.5], [0.0, 0.0, 1.0]));
    fx.tick(true);
    let s = st(&fx);
    assert_eq!((f3(s, 16), f3(s, 28)), ([3.5, 2.5, 0.5], [1.0, 1.0, 1.0]));
}

/// A one-quad untextured model blob (kind 4) with three vertices.
fn model_blob() -> Vec<u8> {
    let mut v = vec![0u8; 16 + 0x20 + 16 + 24 + 16 + 18 + 8];
    let d = 16;
    v[d + 4..d + 8].copy_from_slice(&0x20i32.to_le_bytes());
    let pos = 0x20 + 16 + 24 + 16;
    v[d + 8..d + 12].copy_from_slice(&(pos as i32).to_le_bytes());
    v[d + 12..d + 16].copy_from_slice(&((pos + 18) as i32).to_le_bytes());
    v[d + 0x12..d + 0x14].copy_from_slice(&3i16.to_le_bytes());
    let p = d + 0x20;
    v[p + 1] = 4;
    v[p + 2..p + 4].copy_from_slice(&1i16.to_le_bytes());
    v[p + 16 + 24 + 1] = 0xff;
    v
}

/// KeDMat keeps local · world · view in its variable before the
/// projection; KeDMatFr scales the local rows by the effect scale and moves
/// only the position through world and view.
#[test]
fn draw_matrix_kept() {
    for prog in [116, 117] {
        let mut items = trs([0; 3], [1.0; 3], [1.0, 0.0, 0.0], 87);
        items.push(it(prog, 4, vec![(0, vec![])], &[0, 36]));
        let mut fx = inst(vec![ent(100, items)]);
        let mut s = scene();
        let mut proj = IDENTITY;
        proj[0][0] = 3.0;
        s.proj = proj;
        fx.set_scene(&s);
        fx.calc_tick();
        let kept = mat(st(&fx), 36);
        let want = [
            [2.0, 0.0, 0.0, 0.0],
            [0.0, 2.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
            [12.0, 0.0, -5.0, 1.0],
        ];
        assert_eq!(kept, want, "program {prog}");
        assert_eq!(draw(&fx), math::mul(&proj, &want), "program {prog}");
    }
}

/// The first draws of the generator from its reset state, in order.
fn samples(n: usize) -> Vec<f32> {
    let mut g = Rng::default();
    (0..n).map(|_| g.sample()).collect()
}

/// RandDownFV: r = -r1, or (-r1 - r2) / 2 with two samples; target += s * r.
#[test]
fn rand_down_fv() {
    let r = samples(2);
    for (two, want) in [(0u8, -r[0]), (1, (-r[0] - r[1]) * 0.5)] {
        let rec = [i(&[4]), f(&[1.0, 2.0, 0.5]), vec![two]].concat();
        let mut fx = inst(vec![ent(16, vec![it(65, 24, vec![(0, rec)], &[0])])]);
        fx.tick(false);
        let s = st(&fx);
        assert_eq!(f32::from_le_bytes(s[0..4].try_into().unwrap()), want);
        assert_eq!(f3(s, 4), [want, 2.0 * want, 0.5 * want]);
    }
}

/// SRandFV draws one value per component (r1 + r1, or r1 + r2) and adds
/// s * r - s; SRandUpFV draws r1, or (r1 + r2) / 2, and adds s * r.
#[test]
fn srand_fv() {
    let r = samples(6);
    let cases = [
        (75, 0u8, [r[0] + r[0], r[1] + r[1], r[2] + r[2]]),
        (75, 1, [r[0] + r[1], r[2] + r[3], r[4] + r[5]]),
        (76, 0, [r[0], r[1], r[2]]),
        (
            76,
            1,
            [
                (r[0] + r[1]) * 0.5,
                (r[2] + r[3]) * 0.5,
                (r[4] + r[5]) * 0.5,
            ],
        ),
    ];
    for (prog, two, want) in cases {
        let rec = [i(&[12]), f(&[1.0, 2.0, 0.5]), vec![two]].concat();
        let mut fx = inst(vec![ent(24, vec![it(prog, 24, vec![(0, rec)], &[0])])]);
        fx.tick(false);
        let s = st(&fx);
        assert_eq!(f3(s, 0), want, "program {prog} two {two}");
        let add = |k: usize, sc: f32| {
            if prog == 76 {
                sc * want[k]
            } else {
                sc * want[k] - sc
            }
        };
        assert_eq!(f3(s, 12), [add(0, 1.0), add(1, 2.0), add(2, 0.5)]);
    }
}

/// The Move loops leave the value alone while a loop replays its first
/// tick (plain Move grows by one more each loop: see
/// `loop_reset_and_fast_forward`).
#[test]
fn move_loops_hold_while_replaying() {
    for prog in [210, 211, 212] {
        let rec = if prog == 211 {
            i(&[1, 0, 0])
        } else {
            f(&[1.0, 0.0, 0.0])
        };
        let mut e = ent(24, vec![it(prog, 16, vec![(0, rec)], &[0, 12])]);
        e.loop_start = 0;
        e.loop_end = 2 * FRAME_ONE;
        let mut fx = inst(vec![e]);
        let mut seen = Vec::new();
        for _ in 0..5 {
            fx.calc_tick();
            seen.push(if prog == 211 {
                i3(st(&fx), 0)[0] as f32
            } else {
                f3(st(&fx), 0)[0]
            });
            fx.draw_tick(false);
        }
        assert_eq!(seen, [1.0, 2.0, 3.0, 4.0, 5.0], "program {prog}");
    }
}

/// PointLoop and ScaleLoop add their records; a loop's reset takes the
/// first record back out before the replay adds it again.
#[test]
fn point_loops() {
    for prog in [213, 215] {
        let mut e = ent(
            16,
            vec![it(
                prog,
                16,
                vec![(0, f(&[1.0, 2.0, 3.0])), (1, f(&[10.0, 0.0, 0.0]))],
                &[0],
            )],
        );
        e.loop_start = 0;
        e.loop_end = 2 * FRAME_ONE;
        let mut fx = inst(vec![e]);
        let mut seen = Vec::new();
        for _ in 0..4 {
            fx.calc_tick();
            seen.push(f3(st(&fx), 0));
            fx.draw_tick(false);
        }
        assert_eq!(
            seen,
            [
                [1.0, 2.0, 3.0],
                [11.0, 2.0, 3.0],
                [11.0, 2.0, 3.0],
                [21.0, 2.0, 3.0]
            ],
            "program {prog}"
        );
    }
}

/// AngleLoop: angles above 0x10000 come down by whole turns; 0x10000 stays.
#[test]
fn angle_loop_wraps() {
    let mut fx = inst(vec![ent(
        16,
        vec![it(214, 16, vec![(0, i(&[0x28000, 0x10000, -5]))], &[0])],
    )]);
    fx.calc_tick();
    assert_eq!(i3(st(&fx), 0), [0x8000, 0x10000, -5]);
}

/// MatrixLoop and MatrixLoopYXZ build the same matrices as Matrix and
/// MatrixYXZ.
#[test]
fn matrix_loops() {
    for (prog, same) in [(216, 87), (232, 90)] {
        let build = |p: u32| {
            let mut fx = inst(vec![ent(
                36,
                trs([0x1000, 0x2400, 0x300], [2.0, 3.0, 4.0], [5.0, 6.0, 7.0], p),
            )]);
            fx.calc_tick();
            local(&fx)
        };
        assert_eq!(build(prog), build(same), "program {prog}");
    }
}

/// KeMatSN: the rotation by how far the angles moved back since the last
/// tick, at +0x40 of variable 0, which becomes the S matrix.
#[test]
fn ke_mat_sn() {
    let mut fx = inst(vec![ent(
        0xa0,
        vec![
            it(
                41,
                16,
                vec![(0, i(&[0x4000, 0, 0])), (1, i(&[0, 0x1000, 0]))],
                &[0x90],
            ),
            it(85, 4, vec![(0, vec![])], &[0, 0x90]),
        ],
    )]);
    let want = |a: [i32; 3]| {
        let mut m = math::rot_xyz(a);
        m[3] = [0.0, 0.0, 0.0, 1.0];
        m
    };
    fx.tick(false);
    assert_eq!(mat(st(&fx), 0x40), want([-0x4000, 0, 0]));
    assert_eq!(i3(st(&fx), 0x80), [0x4000, 0, 0]);
    assert_eq!(fx.s_matrix, Some((fx.part_ids()[0], 0)));
    fx.tick(false);
    assert_eq!(mat(st(&fx), 0x40), want([0, -0x1000, 0]));
}

/// VertexApLcLoop runs VertexApLc's code, which bursts nothing while a loop
/// replays: a part looping every tick bursts once a tick.
#[test]
fn vertex_emitter_loop() {
    let mut rec = h(&[0]);
    rec.extend([1, 1, 0, 0]);
    rec.extend(&[0, 0][..]);
    rec.extend(i(&[1, 16]));
    for (prog, bursts) in [(236, 3), (177, 3)] {
        let mut e = ent(8, vec![it(prog, 20, vec![(0, rec.clone())], &[0])]);
        e.loop_start = 0;
        e.loop_end = FRAME_ONE;
        let child = Ent {
            start: 0x7fff_0000,
            ..ent(32, vec![it(1, 4, vec![(0, vec![])], &[0])])
        };
        let mut fx = inst(vec![e, child]);
        let mut model = crate::model::Model::parse(&model_blob()).unwrap();
        model.positions = vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]];
        let vsf = crate::dpd::Vsf {
            number: 0,
            model: 0,
            indices: vec![2, 0],
        };
        fx.set_assets(Vec::new(), vec![Some(vsf)], vec![model]);
        for _ in 0..3 {
            fx.tick(true);
        }
        let born = fx
            .part_ids()
            .into_iter()
            .filter(|&id| fx.part(id).unwrap().group == 1)
            .count();
        assert_eq!(born, bursts, "program {prog}");
    }
}

/// DrawMdlLoop and DrawMdlLoopZ start at the record's position, then step;
/// a loop's replay adds the record's rate without stepping.
#[test]
fn model_loop_scroll_holds_while_replaying() {
    for prog in [218, 219] {
        let mut rec = i(&[0xffff]);
        rec.extend(f(&[1.0, 2.0, 0.0, 0.0, 0.0, 0.0]));
        rec.extend([0xff, 0, 1, 0, 0, 0, 0, 0]);
        let mut e = ent(48, vec![it(prog, 40, vec![(0, rec)], &[0, 0, 16, 0])]);
        e.loop_start = 0;
        e.loop_end = FRAME_ONE;
        let mut fx = inst(vec![e]);
        let mut seen = Vec::new();
        for _ in 0..3 {
            fx.tick(true);
            seen.push(f3(st(&fx), 20)[0]);
        }
        assert_eq!(seen, [3.0, 5.0, 7.0], "program {prog}");
    }
}

/// A shape with one sprite from (0, 0) to (1, 1).
fn unit_shape() -> crate::dpd::Shape {
    let mut s = shape(1);
    s.frames[0].sprites = vec![crate::dpd::Sprite {
        corners: vec![[0, 0], [16, 16]],
        s: 0,
        t: 0,
        w: 16,
        h: 16,
        colour: [0x80; 4],
        alpha: 0x48,
        alpha_fix: 0,
        alpha_code: 0,
        pad: 0,
    }];
    s
}

/// Position moving 10 along x a tick (Move into MatrixScl), a white Color
/// block at 36, and the tail program's block at 48.
fn tail_items(tail: It) -> Vec<It> {
    vec![
        it(36, 16, vec![(0, f(&[10.0, 0.0, 0.0]))], &[0, 12]),
        it(42, 16, vec![(0, f(&[1.0, 1.0, 1.0]))], &[24]),
        it(43, 12, vec![(0, h(&[0x4000; 4]))], &[36]),
        it(94, 4, vec![(0, vec![])], &[0, 24]),
        tail,
    ]
}

/// Four ticks; the x of each copy's first corner (the eye 300 back).
fn tail_copies(fx: &mut Instance) -> Vec<f32> {
    let mut view = IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    fx.set_scene(&Scene {
        view,
        ..Default::default()
    });
    fx.set_assets(vec![unit_shape()], Vec::new(), Vec::new());
    for _ in 0..4 {
        fx.tick(true);
    }
    fx.draws()
        .iter()
        .map(|d| match d {
            crate::DrawRequest::Shape(s) => {
                let v = s.quads[0].vertices[0].position;
                assert_eq!((v[1], v[2]), (0.0, 300.0));
                v[0]
            }
            d => panic!("{d:?}"),
        })
        .collect()
}

/// KeShpTail2X: samples at x 10, 20, 30, 40 (the first tick fills all 31);
/// copies 15 apart from the newest until the samples run out after the
/// third of the four.
#[test]
fn shape_tail_2x() {
    let mut rec = i(&[0]);
    rec.extend(h(&[0x100, 0]));
    rec.extend(f(&[1.0, 1.0]));
    rec.extend([0x80; 8]);
    rec.extend(f(&[15.0]));
    rec.extend(h(&[4]));
    rec.extend([1, 0, 0, 0, 0, 1, 0, 0]);
    let mut fx = inst(vec![ent(
        560,
        tail_items(it(155, 44, vec![(0, rec)], &[48, 36, 0, 0])),
    )]);
    assert_eq!(tail_copies(&mut fx), [40.0, 25.0, 10.0]);
    let s = st(&fx);
    assert_eq!((s[48], s[49]), (31, 27));
    // Four ticks of 0x100 against waits of 512 loop the one frame twice.
    assert_eq!(u4(s, 50)[..3], [0, 0, 0]);
    assert_eq!(f3(s, 48 + 0x10 + 16 * 30), [10.0, 0.0, 0.0]);
}

/// KeShpTail3X: the same walk over its 28 samples, its clock stepping by
/// the record and its seed the C library's first `rand`; the colour's rate
/// steps by its acceleration before the colour steps by the rate.
#[test]
fn shape_tail_3x() {
    let mut rec = i(&[0]);
    rec.extend(i(&[0x100]));
    rec.extend(f(&[1.0, 1.0, 0.0, 15.0]));
    rec.extend([4, 1, 0, 0]);
    let mut colours = [0u16; 24];
    colours[0] = 0x4000;
    colours[8] = 0x10;
    colours[16] = 1;
    rec.extend(h(&colours));
    rec.extend([0, 0, 0, 0, 1, 0, 0, 0]);
    let mut fx = inst(vec![ent(
        560,
        tail_items(it(157, 88, vec![(0, rec)], &[48, 36, 0, 0])),
    )]);
    assert_eq!(tail_copies(&mut fx), [40.0, 25.0, 10.0]);
    let s = st(&fx);
    let b = 48;
    assert_eq!(s[b + 0x1fa], 24);
    let clock = u32::from_le_bytes(s[b + 0x1f0..b + 0x1f4].try_into().unwrap());
    assert_eq!(clock, 0x400);
    let seed = ((0x5851_f42d_4c95_7f2du64 + 1) >> 32) as u16;
    assert_eq!(u4(s, b + 0x1f8)[0], seed);
    // Rate 0x10 + 1, + 2, + 3; colour 0x4000 + 0x11 + 0x12 + 0x13.
    let h16 = |k: usize| u16::from_le_bytes([s[b + 2 * k], s[b + 2 * k + 1]]);
    assert_eq!((h16(0), h16(8), h16(16)), (0x4036, 0x13, 1));
}
