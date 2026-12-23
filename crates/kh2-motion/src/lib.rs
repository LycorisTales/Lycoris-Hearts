//! KH2 motion evaluation: a port of the game's interpolated motion (`kn::MotionPrototype0`).

mod fcurve;
pub mod math;

use kh2_formats::anb::{Constraint, InterpolatedMotion, Limiter};
use kh2_formats::mdlx::Bone;
use math::*;
use std::io;

pub use math::Matrix;

const DEG2RAD: f32 = 0.017_453_292;
const RAD2DEG: f32 = 57.295_776;
const NONE: u32 = u32::MAX;

const F_IK: u32 = 0x3_0000;
const F_TRANS: u32 = 0x4_0000;
const F_ROTATION: u32 = 0x8_0000;
const F_CALCULATED: u32 = 0x20_0000;
const F_MATRIX_TO_ROT: u32 = 0x40_0000;
const F_EXT_EFFECTOR: u32 = 0x80_0000;

/// World matrices in model space (y up), row-vector convention, translation in row 3.
#[derive(Clone, Debug)]
pub struct Pose {
    pub bones: Vec<Matrix>,
    pub helpers: Vec<Matrix>,
}

pub fn frame_start(motion: &InterpolatedMotion) -> f32 {
    motion.frame.start
}

pub fn frame_end(motion: &InterpolatedMotion) -> f32 {
    motion.frame.end
}

pub fn fps(motion: &InterpolatedMotion) -> f32 {
    motion.frame.fps
}

/// Frame a looping motion returns to.
pub fn frame_return(motion: &InterpolatedMotion) -> f32 {
    motion.frame.ret
}

/// Game time (60 Hz ticks since the motion's start frame) of a local frame.
pub fn time_of_frame(motion: &InterpolatedMotion, frame: f32) -> f32 {
    (frame - motion.frame.start) * 60.0 / motion.frame.fps
}

/// One motion evaluated on fresh state at `frame` (local frames, start..end).
pub fn evaluate(skeleton: &[Bone], motion: &InterpolatedMotion, frame: f32) -> io::Result<Pose> {
    let mut e = Evaluator::new(skeleton, motion)?;
    Ok(e.evaluate(frame))
}

/// The game's per-model motion state. Calling it frame after frame reproduces playback,
/// including the values the game carries from one evaluation to the next.
pub struct Evaluator<'a> {
    motion: &'a InterpolatedMotion,
    bones: usize,
    parent: Vec<i32>,
    len: Vec<f32>,
    bind: Vec<[Vec4; 3]>,
    s: Vec<Vec4>,
    r: Vec<Vec4>,
    t: Vec<Vec4>,
    local: Vec<Matrix>,
    world: Vec<Matrix>,
    work: Vec<Matrix>,
    scl: Vec<Vec4>,
    active: Vec<u8>,
    frame_var: f32,
    constants_set: bool,
}

impl<'a> Evaluator<'a> {
    pub fn new(skeleton: &[Bone], motion: &'a InterpolatedMotion) -> io::Result<Self> {
        let bones = motion.bone_count as usize;
        let total = motion.joint_count as usize;
        let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
        if skeleton.len() < bones {
            return Err(bad(format!(
                "motion animates {bones} bones, skeleton has {}",
                skeleton.len()
            )));
        }
        let mut parent = Vec::with_capacity(total);
        let mut len = Vec::with_capacity(total);
        let mut bind = Vec::with_capacity(bones);
        let (mut s, mut r, mut t) = (Vec::new(), Vec::new(), Vec::new());
        for b in &skeleton[..bones] {
            parent.push(b.parent as i32);
            len.push(b.scale_w);
            let sv = [b.scale[0], b.scale[1], b.scale[2], b.scale_w];
            let rv = [b.rotation[0], b.rotation[1], b.rotation[2], b.rotation_w];
            let tv = [
                b.translation[0],
                b.translation[1],
                b.translation[2],
                b.translation_w,
            ];
            bind.push([sv, rv, tv]);
            s.push(sv);
            r.push(rv);
            t.push(tv);
        }
        for h in &motion.ik_helpers {
            parent.push(h.parent as i32);
            len.push(h.scale[3]);
            s.push(h.scale);
            r.push(h.rotation);
            t.push(h.translation);
        }
        let ok = |i: usize| i < total;
        if parent.iter().any(|&p| p >= total as i32) {
            return Err(bad("parent index out of range".into()));
        }
        if motion.joints.iter().any(|j| !ok(j.id() as usize)) {
            return Err(bad("joint id out of range".into()));
        }
        for c in &motion.constraints {
            let lim_ok = match c.kind {
                5 => ok(c.limiter as usize),
                12 | 13 => (c.limiter as usize) < motion.limiters.len(),
                _ => true,
            };
            if !ok(c.joint as usize) || !ok(c.source as usize) || !lim_ok {
                return Err(bad("constraint index out of range".into()));
            }
        }
        if motion
            .external_effectors
            .iter()
            .any(|&j| j < 0 || !ok(j as usize))
        {
            return Err(bad("external effector out of range".into()));
        }
        Ok(Self {
            motion,
            bones,
            parent,
            len,
            bind,
            s,
            r,
            t,
            local: vec![IDENTITY; total],
            world: vec![IDENTITY; total],
            work: vec![IDENTITY; total],
            scl: vec![[1.0; 4]; total],
            active: motion.constraints.iter().map(|c| c.active).collect(),
            frame_var: 0.0,
            constants_set: false,
        })
    }

    /// Evaluates the motion at a local frame and returns the pose.
    pub fn evaluate(&mut self, frame: f32) -> Pose {
        self.calc(time_of_frame(self.motion, frame));
        self.pose()
    }

    pub fn pose(&self) -> Pose {
        Pose {
            bones: self.world[..self.bones].to_vec(),
            helpers: self.world[self.bones..].to_vec(),
        }
    }

    /// Whether constraint `i` was active in the last evaluation.
    pub fn constraint_active(&self, i: usize) -> bool {
        self.active.get(i).is_some_and(|&a| a != 0)
    }

    /// `MotionPrototype0::calc` with an identity world matrix, no ToFace and no IKAdjust.
    /// `t` is game time: 60 Hz ticks since the start frame.
    pub fn calc(&mut self, t: f32) {
        let fd = self.motion.frame;
        let t = t + fd.start * 60.0 / fd.fps;
        self.frame_var = fd.start + t * fd.fps / 60.0;
        if !self.constants_set {
            self.set_constant_value();
            self.constants_set = true;
        }
        self.set_fcurve_value(t);
        self.set_constraint_activation(t);
        let scaled = self.motion.header.sub_type != 1;
        self.calc_matrix(scaled);
    }

    /// `MotionPrototype0::getPosition`: the root position matrix at game time `t`.
    pub fn position(&self, t: f32) -> Matrix {
        let m = self.motion;
        let rp = &m.root_position;
        let mut out = IDENTITY;
        if rp.not_unit == 0 {
            return out;
        }
        let t = t + m.frame.start * 60.0 / m.frame.fps;
        let (lo, hi) = fcurve::time_index(&m.key_times, t);
        let mut v = [
            rp.scale[0],
            rp.scale[1],
            rp.scale[2],
            rp.rotation[0],
            rp.rotation[1],
            rp.rotation[2],
            rp.translation[0],
            rp.translation[1],
            rp.translation[2],
        ];
        for (i, &id) in rp.fcurve.iter().enumerate() {
            if id == -1 {
                continue;
            }
            if let Some(c) = curve_by_id(m, id as usize) {
                v[i] = fcurve::value(m, c, lo, hi, t);
            }
        }
        rotate_x(&mut out, v[3]);
        rotate_y(&mut out, v[4]);
        rotate_z(&mut out, v[5]);
        out[3][0] += v[6];
        out[3][1] += v[7];
        out[3][2] += v[8];
        scale_rows(&mut out, [v[0], v[1], v[2], 0.0]);
        out
    }

    fn set_constant_value(&mut self) {
        for i in 0..self.bones {
            let [s, r, t] = self.bind[i];
            self.s[i] = s;
            self.r[i] = r;
            self.t[i] = t;
        }
        for p in &self.motion.initial_poses {
            let b = p.bone as usize;
            if b >= self.bones {
                continue;
            }
            match p.channel {
                0..=2 => self.s[b][p.channel as usize] = p.value,
                3..=5 => self.r[b][p.channel as usize - 3] = p.value,
                6..=8 => self.t[b][p.channel as usize - 6] = p.value,
                _ => {}
            }
        }
    }

    fn set_fcurve_value(&mut self, t: f32) {
        let m = self.motion;
        let (lo, hi) = fcurve::time_index(&m.key_times, t);
        for c in &m.fcurves_forward {
            let v = fcurve::value(m, c, lo, hi, t);
            let i = c.joint as usize;
            if i < self.bones {
                self.set_channel(i, c.channel, v);
            }
        }
        for c in &m.fcurves_inverse {
            let v = fcurve::value(m, c, lo, hi, t);
            let i = self.bones + c.joint as usize;
            if i < self.s.len() {
                self.set_channel(i, c.channel, v);
            }
        }
    }

    fn set_channel(&mut self, i: usize, ch: u8, v: f32) {
        match ch {
            0..=2 => self.s[i][ch as usize] = v,
            3..=5 => self.r[i][ch as usize - 3] = v,
            6..=8 => self.t[i][ch as usize - 6] = v,
            _ => {}
        }
    }

    fn set_constraint_activation(&mut self, t: f32) {
        let keys = &self.motion.activations;
        for (i, c) in self.motion.constraints.iter().enumerate() {
            if c.activation_count == 0 {
                continue;
            }
            let mut lo = c.activation_start as usize;
            let mut hi = lo + c.activation_count as usize - 1;
            if t < keys[lo].time {
                self.active[i] = (keys[lo].active == 0) as u8;
                continue;
            }
            if keys[hi].time <= t {
                self.active[i] = (keys[hi].active != 0) as u8;
                continue;
            }
            while hi - lo >= 2 {
                let mid = (lo + hi) / 2;
                if t < keys[mid].time {
                    hi = mid;
                } else if keys[mid].time < t {
                    lo = mid;
                } else {
                    lo = mid;
                    break;
                }
            }
            self.active[i] = (keys[lo].active != 0) as u8;
        }
    }

    fn world_or_m0(&self, i: i32) -> Matrix {
        if i < 0 {
            IDENTITY
        } else {
            self.world[i as usize]
        }
    }

    fn work_or_m0(&self, i: i32) -> Matrix {
        if i < 0 {
            IDENTITY
        } else {
            self.work[i as usize]
        }
    }

    /// `getCnsPos`: the constraint's source position (or midpoint of two sources),
    /// and that position through `m`.
    fn cns_pos(&self, i: u32, j: u32, m: &Matrix) -> (Vec4, Vec4) {
        let out = if (j as i32) >= 0 {
            scale(
                add(self.world[i as usize][3], self.world[j as usize][3]),
                0.5,
            )
        } else {
            self.world[i as usize][3]
        };
        (out, xform(m, out))
    }

    fn cns_pos_of(&self, c: &Constraint, m: &Matrix) -> (Vec4, Vec4) {
        let j = if c.kind == 5 { c.limiter as u32 } else { NONE };
        self.cns_pos(c.source as u32, j, m)
    }

    /// The joint solver (`calcMatrix`, or `calcMatrix_ignoreScale` when `scaled` is false).
    fn calc_matrix(&mut self, scaled: bool) {
        let m = self.motion;
        let cons = &m.constraints;
        let exprs = &m.expressions;
        let m0 = IDENTITY;
        let mut m40 = IDENTITY;
        let mut con = 0usize;
        let mut expr = 0usize;
        let mut ext = 0usize;
        for n in 0..m.joint_count as usize {
            let mut flags = m.joints[n].raw;
            let idx = (flags & 0xffff) as usize;
            let parent = self.parent[idx];

            while expr < exprs.len() && exprs[expr].joint as usize == idx {
                let e = exprs[expr];
                let v = self.eval_expression(e.node);
                match e.channel {
                    0..=2 if scaled => self.s[idx][e.channel as usize] = v,
                    3..=5 => self.r[idx][e.channel as usize - 3] = v * DEG2RAD,
                    6..=8 => self.t[idx][e.channel as usize - 6] = v,
                    _ => {}
                }
                expr += 1;
                flags &= !F_CALCULATED;
            }

            let mut ca: Option<Constraint> = None;
            let mut cb: Option<Limiter> = None;
            let mut cs: Option<Constraint> = None;
            let mut lim0: Option<Limiter> = None;
            let (mut src_a, mut src_b, mut src_l) = (NONE, NONE, NONE);
            while con < cons.len() && cons[con].joint as usize == idx {
                let c = cons[con];
                if self.active[con] != 0 {
                    match c.kind {
                        0 => {
                            if src_a == NONE {
                                src_a = c.source as u32;
                            } else if src_b == NONE {
                                src_b = c.source as u32;
                            }
                        }
                        2..=4 => ca = Some(c),
                        5 => {
                            src_a = c.source as u32;
                            src_b = c.limiter as u32;
                            ca = Some(c);
                        }
                        6 if scaled => cs = Some(c),
                        12 => {
                            lim0 = Some(m.limiters[c.limiter as usize]);
                            src_l = c.source as u32;
                        }
                        13 => cb = Some(m.limiters[c.limiter as usize]),
                        _ => {}
                    }
                }
                con += 1;
            }

            let mut ct: Option<Constraint> = None;
            if flags & F_IK != 0 {
                let j: i32 = if flags & F_EXT_EFFECTOR != 0 {
                    let v = m.external_effectors[ext] as i32;
                    ext += 1;
                    v
                } else if flags & F_IK == 0x1_0000 {
                    idx as i32 + 1
                } else {
                    idx as i32 + 2
                };
                while con < cons.len() {
                    let c = cons[con];
                    con += 1;
                    if self.active[con - 1] != 0
                        && c.joint as i32 == j
                        && matches!(c.kind, 0 | 1 | 5)
                    {
                        ct = Some(c);
                        break;
                    }
                }
                if ct.is_none() {
                    flags &= !F_IK;
                }
            }

            if scaled {
                if let Some(c) = cs {
                    self.scl[idx] = self.scl[c.source as usize];
                    if parent >= 0 {
                        let p = parent as usize;
                        for k in 0..3 {
                            self.s[idx][k] = self.scl[idx][k] / self.scl[p][k];
                        }
                    } else {
                        self.s[idx] = self.scl[idx];
                    }
                } else if parent >= 0 {
                    self.scl[idx] = mul_elem(self.scl[parent as usize], self.s[idx]);
                } else {
                    self.scl[idx] = self.s[idx];
                }
            }

            let ik_len = |e: &Self, i: usize| {
                if scaled {
                    e.scl[i][0] * e.len[i]
                } else {
                    e.len[i]
                }
            };

            if flags & F_CALCULATED != 0 {
                if flags & F_MATRIX_TO_ROT != 0 {
                    euler_from_matrix(&self.local[idx], &mut self.r[idx]);
                }
                continue;
            }
            match flags >> 16 & 3 {
                1 => {
                    let ct = ct.unwrap();
                    let mut v90 = self.t[idx];
                    v90[3] = 1.0;
                    let v80 = xform(&self.world_or_m0(parent), v90);
                    m40 = inverse_ortho(&self.work_or_m0(parent));
                    let va0 = xform(&m40, v80);
                    let (_, vb0) = self.cns_pos_of(&ct, &m40);
                    let pole = ca
                        .filter(|c| c.kind == 4)
                        .map(|c| xform_point(&m40, self.world[c.source as usize][3]));
                    let mut l = self.local[idx];
                    ik_frame(
                        va0,
                        vb0,
                        false,
                        &mut l,
                        None,
                        pole,
                        ik_len(self, idx),
                        0.0,
                        self.r[idx][0],
                        0.0,
                    );
                    self.local[idx] = l;
                    if flags & F_MATRIX_TO_ROT != 0 {
                        euler_from_matrix(&self.local[idx], &mut self.r[idx]);
                    }
                    self.local[idx][3][0] = v90[0];
                    self.work[idx] = mul(&self.work_or_m0(parent), &self.local[idx]);
                    self.world[idx] = self.work[idx];
                    if scaled {
                        scale_rows(&mut self.world[idx], self.scl[idx]);
                    }
                    self.world[idx][3] = v80;
                    let cj = ct.joint as usize;
                    self.world[cj][3] = xform_point(&self.world[idx], self.t[cj]);
                }
                2 | 3 => {
                    let ct = ct.unwrap();
                    let ca = ca.filter(|c| c.kind == 4);
                    let mut v90 = self.t[idx];
                    v90[3] = 1.0;
                    let v80 = xform(&self.world_or_m0(parent), v90);
                    m40 = inverse_ortho(&self.work_or_m0(parent));
                    let va0 = xform(&m40, v80);
                    while con < cons.len() && cons[con].joint as usize == idx + 1 {
                        con += 1;
                    }
                    if scaled {
                        self.scl[idx + 1] = mul_elem(self.scl[idx], self.s[idx + 1]);
                    }
                    let (_, vb0) = self.cns_pos_of(&ct, &m40);
                    let pole = ca.map(|c| xform_point(&m40, self.world[c.source as usize][3]));
                    let mut l1 = self.local[idx];
                    let mut l2 = self.local[idx + 1];
                    ik_frame(
                        va0,
                        vb0,
                        (flags >> 16 & 3) - 2 != 0,
                        &mut l1,
                        Some(&mut l2),
                        pole,
                        ik_len(self, idx),
                        ik_len(self, idx + 1),
                        self.r[idx][0],
                        self.r[idx + 1][0],
                    );
                    self.local[idx] = l1;
                    self.local[idx + 1] = l2;
                    if flags & F_MATRIX_TO_ROT != 0 {
                        euler_from_matrix(&self.local[idx], &mut self.r[idx]);
                    }
                    self.local[idx][3][0] = v90[0];
                    self.work[idx] = mul(&self.work_or_m0(parent), &self.local[idx]);
                    self.world[idx] = self.work[idx];
                    if scaled {
                        scale_rows(&mut self.world[idx], self.scl[idx]);
                    }
                    self.world[idx][3] = v80;
                    self.local[idx + 1][3][0] = self.len[idx];
                    self.work[idx + 1] = mul(&self.work[idx], &self.local[idx + 1]);
                    self.world[idx + 1] = self.work[idx + 1];
                    if scaled {
                        scale_rows(&mut self.world[idx + 1], self.scl[idx + 1]);
                    }
                    self.world[idx + 1][3] = xform_point(&self.world[idx], self.local[idx + 1][3]);
                    let cj = ct.joint as usize;
                    self.world[cj][3] = xform_point(&self.world[idx + 1], self.t[cj]);
                }
                _ => {
                    let need = src_a != NONE
                        || src_b != src_a
                        || ca.is_some()
                        || flags & (F_TRANS | F_ROTATION) != 0
                        || lim0.is_some()
                        || cb.is_some();
                    if need {
                        let p = self.world_or_m0(parent);
                        m40 = if scaled {
                            inverse(&p)
                        } else {
                            inverse_ortho(&p)
                        };
                    }
                    let mut v80;
                    let mut v90;
                    if flags & F_TRANS != 0 {
                        v80 = self.world[idx][3];
                        v80[3] = 1.0;
                        v90 = xform(&m40, v80);
                        v90[3] = 1.0;
                    } else if src_a != NONE || src_b != src_a {
                        (v80, v90) = self.cns_pos(src_a, src_b, &m40);
                        v90[3] = 1.0;
                        if let Some(l) = &lim0 {
                            let o = xform(&m40, self.world[src_l as usize][3]);
                            calc_limit(l, o, &mut v90);
                            v80 = xform(&self.world_or_m0(parent), v90);
                        }
                        v80[3] = 1.0;
                    } else {
                        v90 = self.t[idx];
                        v90[3] = 1.0;
                        if let Some(l) = &lim0 {
                            let o = xform(&m40, self.world[src_l as usize][3]);
                            calc_limit(l, o, &mut v90);
                        }
                        v80 = xform(&self.world_or_m0(parent), v90);
                        v80[3] = 1.0;
                    }
                    if let Some(c) = ca {
                        match c.kind {
                            2 => self.work[idx] = self.work[c.source as usize],
                            3 | 5 => {
                                let src = if c.kind == 3 { c.source } else { c.limiter } as usize;
                                let vb0 = xform(&m40, self.world[src][3]);
                                let v120 = sub(vb0, v90);
                                let v130 = [0.0, 1.0, 0.0, 0.0];
                                aim(v120, v130, &mut self.local[idx]);
                                let mut rx = IDENTITY;
                                rotate_x(&mut rx, self.r[idx][0]);
                                self.local[idx] = mul(&self.local[idx], &rx);
                                self.local[idx][3] = v90;
                                self.work[idx] = mul(&self.work_or_m0(parent), &self.local[idx]);
                            }
                            _ => {}
                        }
                    } else {
                        self.local[idx] = IDENTITY;
                        if let Some(l) = &cb {
                            let o = self.r[idx];
                            calc_limit(l, o, &mut self.r[idx]);
                        }
                        rotate_xyz(&mut self.local[idx], self.r[idx]);
                        self.local[idx][3] = v90;
                        let base = if parent < 0 || flags & F_ROTATION != 0 {
                            m0
                        } else {
                            self.work[parent as usize]
                        };
                        self.work[idx] = mul(&base, &self.local[idx]);
                    }
                    self.world[idx] = self.work[idx];
                    if scaled {
                        scale_rows(&mut self.world[idx], self.scl[idx]);
                    }
                    self.world[idx][3] = v80;
                    if ca.is_some() || flags & F_ROTATION != 0 {
                        m40 = inverse_ortho(&self.work_or_m0(parent));
                        self.local[idx] = mul(&m40, &self.work[idx]);
                        self.local[idx][3] = v90;
                        if flags & F_MATRIX_TO_ROT != 0 {
                            euler_from_matrix(&self.local[idx], &mut self.r[idx]);
                        }
                    }
                }
            }
        }
    }

    /// `MotionPrototype0::evalExpression`.
    fn eval_expression(&self, idx: u16) -> f32 {
        let m = self.motion;
        let nodes = &m.expression_nodes;
        let count = nodes.len();
        let Some(n) = nodes.get(idx as usize).copied() else {
            return 0.0;
        };
        let car = |i: u16| nodes.get(i as usize).map_or(u16::MAX, |n| n.car);
        let cdr = |i: u16| nodes.get(i as usize).map_or(u16::MAX, |n| n.cdr);
        let ev = |i: u16| self.eval_expression(i);
        let a = || ev(n.car);
        let b = || ev(n.cdr);
        let flag = |c: bool| if c { 1.0 } else { 0.0 };
        let joint = n.joint as usize;
        let has_joint = joint < self.world.len();
        match n.op {
            0 => (a() * DEG2RAD).sin(),
            1 => (a() * DEG2RAD).cos(),
            2 => (a() * DEG2RAD).tan(),
            3 => a().asin() * RAD2DEG,
            4 => a().acos() * RAD2DEG,
            5 => a().atan() * RAD2DEG,
            6 => a().ln(),
            7 => a().exp(),
            8 => a().abs(),
            9 => {
                let x = a();
                x.powf(b())
            }
            10 => a().sqrt(),
            11 => {
                let x = a();
                let y = b();
                if x < y { x } else { y }
            }
            12 => {
                let x = a();
                let y = b();
                if y < x { x } else { y }
            }
            13 => {
                let mut sum = 0.0;
                let mut cnt = 0;
                let mut p = n.car;
                while (car(p) as usize) < count {
                    sum += ev(car(p));
                    cnt += 1;
                    p = cdr(p);
                }
                sum / cnt as f32
            }
            14 => {
                if ev(car(n.car)) != 0.0 {
                    ev(car(cdr(n.car)))
                } else {
                    ev(car(cdr(cdr(n.car))))
                }
            }
            15 | 43 => {
                let t = a() * 60.0 / m.frame.fps;
                let (lo, hi) = fcurve::time_index(&m.key_times, t);
                let mut r =
                    curve_by_id(m, n.cdr as usize).map_or(0.0, |c| fcurve::value(m, c, lo, hi, t));
                if n.op == 43 {
                    r *= RAD2DEG;
                }
                r
            }
            16 => {
                let (i, j) = (n.car as usize, n.cdr as usize);
                if i < self.world.len() && j < self.world.len() {
                    length(sub(self.world[i][3], self.world[j][3]))
                } else {
                    0.0
                }
            }
            17 => {
                let x = a();
                x % b()
            }
            18 => {
                let x = a();
                x + b()
            }
            19 => {
                let x = a();
                x - b()
            }
            20 => {
                let x = a();
                x * b()
            }
            21 => {
                let x = a();
                x / b()
            }
            22 => {
                let x = a() as i32;
                let y = b() as i32;
                x.checked_rem(y).unwrap_or(0) as f32
            }
            23 => {
                let x = a();
                flag(x == b())
            }
            24 => {
                let x = a();
                flag(x > b())
            }
            25 => {
                let x = a();
                flag(x >= b())
            }
            26 => {
                let x = a();
                flag(x < b())
            }
            27 => {
                let x = a();
                flag(x <= b())
            }
            28 => flag(a() != 0.0 && b() != 0.0),
            29 => flag(a() != 0.0 || b() != 0.0),
            30 => self.frame_var,
            31 => n.value,
            32..=34 if has_joint => {
                let mtx = if n.world {
                    &self.world[joint]
                } else {
                    &self.local[joint]
                };
                mtx[3][(n.op - 32) as usize]
            }
            35..=37 if has_joint => {
                let k = (n.op - 35) as usize;
                if n.world {
                    let mut v = self.r[joint];
                    euler_from_matrix(&self.work[joint], &mut v);
                    v[k] * RAD2DEG
                } else {
                    self.r[joint][k] * RAD2DEG
                }
            }
            38..=40 if has_joint => {
                let k = (n.op - 38) as usize;
                if n.world {
                    self.scl[joint][k]
                } else {
                    self.s[joint][k]
                }
            }
            _ => 0.0,
        }
    }
}

fn curve_by_id(m: &InterpolatedMotion, id: usize) -> Option<&kh2_formats::anb::FCurve> {
    let nf = m.fcurves_forward.len();
    if id >= nf {
        m.fcurves_inverse.get(id - nf)
    } else {
        m.fcurves_forward.get(id)
    }
}

/// `calcLimitValue`: clamps `io` (relative to `org`) into the limiter's shape.
fn calc_limit(lim: &Limiter, org: Vec4, io: &mut Vec4) -> bool {
    let mut hit = false;
    let c = if lim.kind() != 0 && !lim.global() {
        org
    } else {
        [0.0; 4]
    };
    let mut d = sub(*io, c);
    let margin = lim.damping_width;
    let soft = lim.damping_strength;
    if lim.kind() == 1 {
        let r = lim.min[0];
        let len = length(d);
        let mut nl = len;
        let apply = if soft == 0.0 {
            r < len
        } else {
            let over = len - (r - margin);
            if 0.0 < over {
                let e = ((soft - 1.0) * (over / margin)).exp();
                nl = (r - margin) + margin * (1.0 - e);
                true
            } else {
                false
            }
        };
        if apply {
            normalize(&mut d);
            d = scale(d, nl);
            *io = add(c, d);
            hit = true;
        }
    } else if soft == 0.0 {
        for i in 0..3 {
            if lim.enabled(i * 2) && d[i] < lim.min[i] {
                io[i] = c[i] + lim.min[i];
                hit = true;
            } else if lim.enabled(i * 2 + 1) && d[i] > lim.max[i] {
                io[i] = c[i] + lim.max[i];
                hit = true;
            }
        }
    } else {
        for i in 0..3 {
            let lo_over = lim.min[i] + margin - d[i];
            let hi_over = d[i] - (lim.max[i] - margin);
            let (base, ov) = if lim.enabled(i * 2) && 0.0 < lo_over {
                (lim.min[i] + margin, lo_over)
            } else if lim.enabled(i * 2 + 1) && 0.0 < hi_over {
                (lim.max[i] - margin, hi_over)
            } else {
                continue;
            };
            let e = ((soft - 1.0) * (ov / margin)).exp();
            hit = true;
            io[i] = c[i] + base + margin * (1.0 - e);
        }
    }
    io[3] = 1.0;
    hit
}
