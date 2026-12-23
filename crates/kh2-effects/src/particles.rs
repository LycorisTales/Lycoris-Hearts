//! The particle burst program: a fixed pool of particles, each born at an
//! emit shape, moved by its own speed and the wind, animated through a
//! shape's frames and drawn as one camera-facing sprite set.
//!
//! Record (offsets from the frame word): +4 shape (0xffff off), +8 frame
//! speed, +0xc fog, +0xe/+0x18 depth bias on and its value, +0xf unsorted,
//! +0x1c pool size, +0x1e births per tick, +0x20 ticks between births,
//! +0x22 life (0 endless), +0x24/+0x25 fade in/out ticks, +0x26 emit kind,
//! +0x27 direction spread (degrees), +0x28/+0x38 colour velocity and
//! acceleration, +0x48 colour jitter, +0x4c size, +0x58 size velocity, +0x64
//! size acceleration, +0x70 size jitter, +0x7c angle, velocity, acceleration
//! and jitter (degrees), +0x8c direction, +0x98 wind, +0xa4 speed and its
//! acceleration and jitter, +0xb0 wind speed and acceleration, +0xb8 emit
//! radius, +0xbc emit scale, +0xc8 radius curve, +0xc9 colour velocity on,
//! +0xca size jitter flags, +0xcb angle jitter flags, +0xcc base matrix,
//! +0xcd no depth test, +0xce speed may cross zero, +0xd0 vertex set, +0xd2
//! size sign flips, +0xd3/+0xd4 grow in/out ticks, +0xd8 wind speed jitter.
//! Variable 1 is the Color program's block, variable 2 the emitter.

use crate::Error;
use crate::math::{self, IDENTITY, Mat4, Vec4, vu0_sin_cos as sin_cos};
use crate::programs::{Ctx, monochrome};
use crate::render::AlphaMode;
use crate::shape::{self, FRAME_ROTATED, NO_SHAPE, ShapeDraw, ShapeQuad, ShapeVertex};
use crate::vm::DrawRequest;

/// Sprites one particle's frame may hold.
const MAX_SPRITES: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Particle {
    pos: Vec4,
    /// Direction; w holds the depth the last draw sorted by.
    vel: Vec4,
    time: u16,
    frame: u16,
    /// Frame drawn (the animation lags a tick).
    shown: u16,
    /// Ticks left; 0 is a free slot, 0xffff endless.
    life: u16,
    col: [i8; 4],
    age: u8,
    angle: i16,
    angle_vel: i16,
    angle_jitter: i16,
    size: [f32; 2],
    size_vel: [f32; 2],
    size_jitter: [f32; 2],
    speed: f32,
    wind: f32,
    /// Alpha taken off the colour.
    fade: f32,
    /// Size multiplier while growing in or out.
    grow: f32,
    fade_in: u8,
    fade_out: u8,
    grow_in: u8,
    grow_out: u8,
}

/// Colour offsets that move: values then velocities.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Drift {
    value: [f32; 4],
    vel: [f32; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Emitter {
    matrix: Mat4,
    wind: Vec4,
    particles: Option<Vec<Particle>>,
    bases: Option<Vec<Mat4>>,
    drifts: Option<Vec<Drift>>,
    tick: u16,
    next_vertex: u16,
}

fn emitter<'a>(cx: &'a mut Ctx) -> Result<&'a mut Emitter, Error> {
    let k = cx.item_index;
    cx.part
        .emitters
        .get_mut(k)
        .and_then(Option::as_mut)
        .map(|b| &mut **b)
        .ok_or_else(|| Error::new("particles: emitter not constructed"))
}

pub(crate) fn construct(cx: &mut Ctx) -> Result<(), Error> {
    let k = cx.item_index;
    let slot = cx
        .part
        .emitters
        .get_mut(k)
        .ok_or_else(|| Error::new("particles: item past the part"))?;
    *slot = Some(Box::new(Emitter {
        matrix: IDENTITY,
        ..Emitter::default()
    }));
    Ok(())
}

pub(crate) fn destroy(cx: &mut Ctx) -> Result<(), Error> {
    if let Some(e) = cx
        .part
        .emitters
        .get_mut(cx.item_index)
        .and_then(Option::as_mut)
    {
        e.particles = None;
        e.bases = None;
        e.drifts = None;
    }
    Ok(())
}

/// Base-matrix modes that keep one matrix per particle.
fn keeps_bases(mode: u8) -> bool {
    (1..=3).contains(&mode)
}

/// The pools the current record asks for are all there.
fn ready(e: &Emitter, mode: u8, drifts: bool) -> bool {
    e.particles.is_some()
        && (!keeps_bases(mode) || e.bases.is_some())
        && (!drifts || e.drifts.is_some())
}

/// The VU normalisation: a zero vector stays zero.
fn normalize(v: &Vec4) -> Vec4 {
    let l = math::len_sq3(v).sqrt();
    let q = if l == 0.0 { f32::MAX } else { 1.0 / l };
    [v[0] * q, v[1] * q, v[2] * q, 0.0]
}

pub(crate) fn calc(cx: &mut Ctx) -> Result<(), Error> {
    let mode = cx.rec_u8(0xcc)?;
    let drifts = cx.rec_u8(0xc9)? != 0;
    let count = cx.rec_u16(0x1c)? as usize;
    let wind = [cx.rec_f32(0x98)?, cx.rec_f32(0x9c)?, cx.rec_f32(0xa0)?, 0.0];
    let kind = cx.rec_u8(0x26)?;
    let f = *cx.frames;
    let e = emitter(cx)?;
    if e.particles.is_none() {
        e.particles = Some(vec![Particle::default(); count]);
        if keeps_bases(mode) {
            e.bases = Some(vec![[[0.0; 4]; 4]; count]);
        }
        if drifts {
            e.drifts = Some(vec![Drift::default(); count]);
        }
        e.wind = normalize(&wind);
    }
    if !ready(e, mode, drifts) {
        return Ok(());
    }
    e.matrix = if kind & 1 != 0 {
        let mut m = IDENTITY;
        for (row, s) in m.iter_mut().zip(f.scale) {
            for v in row.iter_mut().take(3) {
                *v *= s;
            }
        }
        m[3] = f.position;
        m[3][3] = 1.0;
        m
    } else {
        f.world
    };
    update(cx)
}

/// One tick of the pool: live particles move and animate, free slots are
/// refilled while the birth interval allows.
fn update(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let shape_id = cx.rec_i32(4)?;
    if shape_id == NO_SHAPE {
        return Ok(());
    }
    let si = shape::shape_index(cx.shapes, shape_id)
        .ok_or_else(|| Error::new(format!("shape {shape_id} missing")))?;
    let speed = cx.rec_u16(8)?;
    let max = cx.rec_u16(0x1e)?;
    let interval = cx.rec_u16(0x20)?;
    let p = Physics::read(cx)?;
    let alpha = cx.st(cx.var(1)? + 11, 1)?[0];
    let shapes = cx.shapes;
    let seq = &shapes[si];
    let mut e = cx
        .part
        .emitters
        .get_mut(cx.item_index)
        .and_then(Option::take)
        .ok_or_else(|| Error::new("particles: emitter not constructed"))?;
    let result = (|| -> Result<(), Error> {
        e.tick = e.tick.wrapping_add(1);
        let n = e.particles.as_ref().map_or(0, Vec::len);
        let mut born = 0u16;
        for i in 0..n {
            let live = e.particles.as_ref().is_some_and(|v| v[i].life != 0);
            if live {
                let wind = e.wind;
                let drift = e.drifts.as_mut().and_then(|d| d.get_mut(i));
                let pt = &mut e.particles.as_mut().expect("pool")[i];
                p.step(pt, drift, wind, alpha);
                let frame = pt.frame;
                let shown = pt.shown;
                pt.shown = frame;
                let fr = seq
                    .frames
                    .get(shown as usize)
                    .ok_or_else(|| Error::new(format!("shape {shape_id} has no frame {shown}")))?;
                let time = pt.time.wrapping_add(speed);
                pt.time = time;
                if time as i32 >= fr.wait as i32 {
                    pt.time = time.wrapping_sub(fr.wait as u16);
                    pt.frame = frame.wrapping_add(1);
                    if pt.frame as i32 >= seq.seq_count as i32 {
                        pt.frame = if fr.seq_flag & 0x80 != 0 { 0 } else { frame };
                        pt.time = 0;
                    }
                }
            } else if interval <= e.tick && born < max {
                born_at(cx, &mut e, i, alpha)?;
                born += 1;
            }
        }
        if born > 0 {
            e.tick = 0;
        }
        Ok(())
    })();
    cx.part.emitters[cx.item_index] = Some(e);
    result
}

/// The record fields the step reads.
struct Physics {
    life: u16,
    fade_out: u8,
    drift_acc: [f32; 4],
    size_acc: [f32; 2],
    angle_acc: f32,
    speed0: f32,
    speed_acc: f32,
    wind_acc: f32,
    size_flags: u8,
    angle_flags: u8,
    crosses_zero: bool,
}

impl Physics {
    fn read(cx: &Ctx) -> Result<Self, Error> {
        Ok(Self {
            life: cx.rec_u16(0x22)?,
            fade_out: cx.rec_u8(0x25)?,
            drift_acc: [
                cx.rec_f32(0x38)?,
                cx.rec_f32(0x3c)?,
                cx.rec_f32(0x40)?,
                cx.rec_f32(0x44)?,
            ],
            size_acc: [cx.rec_f32(0x64)?, cx.rec_f32(0x68)?],
            angle_acc: cx.rec_f32(0x84)?,
            speed0: cx.rec_f32(0xa4)?,
            speed_acc: cx.rec_f32(0xa8)?,
            wind_acc: cx.rec_f32(0xb4)?,
            size_flags: cx.rec_u8(0xca)?,
            angle_flags: cx.rec_u8(0xcb)?,
            crosses_zero: cx.rec_u8(0xce)? != 0,
        })
    }

    fn step(&self, pt: &mut Particle, drift: Option<&mut Drift>, wind: Vec4, col_alpha: u8) {
        let mut alpha = col_alpha as i32;
        if let Some(d) = drift {
            for c in 0..4 {
                d.value[c] += d.vel[c];
            }
            let w = d.value[3] as i32;
            for c in 0..4 {
                d.vel[c] += self.drift_acc[c];
            }
            alpha = (col_alpha as i32 + w).min(255);
        }
        pt.angle = pt.angle.wrapping_add(pt.angle_vel);
        let add = if self.angle_flags & 0x10 != 0 {
            self.angle_acc + pt.angle_jitter as f32
        } else {
            self.angle_acc
        };
        pt.angle_vel = (pt.angle_vel as f32 + add) as i32 as i16;
        pt.size[0] += pt.size_vel[0];
        pt.size[1] += pt.size_vel[1];
        if self.size_flags & 0x10 != 0 {
            pt.size_vel[0] += self.size_acc[0] + pt.size_jitter[0];
            pt.size_vel[1] += self.size_acc[1] + pt.size_jitter[1];
        } else {
            pt.size_vel[0] += self.size_acc[0];
            pt.size_vel[1] += self.size_acc[1];
        }
        pt.speed += self.speed_acc;
        if !self.crosses_zero {
            if self.speed0 > 0.0 && self.speed_acc < 0.0 {
                if pt.speed < 0.0 {
                    pt.speed = 0.0;
                }
            } else if self.speed0 < 0.0 && self.speed_acc > 0.0 && pt.speed > 0.0 {
                pt.speed = 0.0;
            }
        }
        pt.wind += self.wind_acc;
        for ((p, v), w) in pt.pos.iter_mut().zip(pt.vel).zip(wind).take(3) {
            *p = *p + v * pt.speed + w * pt.wind;
        }
        if self.life != 0 {
            pt.life = pt.life.wrapping_sub(1);
        }
        pt.age = pt.age.wrapping_add(1);
        let a = alpha as f32;
        if pt.fade_in != 0 && pt.age <= pt.fade_in {
            pt.fade -= a / pt.fade_in as f32;
        }
        if pt.fade_out != 0 && pt.life <= pt.fade_out as u16 {
            pt.fade += a / self.fade_out as f32;
        }
        if pt.grow_in != 0 && pt.age <= pt.grow_in {
            pt.grow = pt.age as f32 / pt.grow_in as f32;
        }
        if pt.grow_out != 0 && pt.life <= pt.grow_out as u16 {
            pt.grow = pt.life as f32 / pt.grow_out as f32;
        }
    }
}

/// Rotation by radians about z, then y, then x.
fn rot_matrix(m: &Mat4, r: [f32; 3]) -> Mat4 {
    let (s, c) = sin_cos(r[2]);
    let z = [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let m = math::mul(&z, m);
    let (s, c) = sin_cos(r[1]);
    let y = [
        [c, 0.0, -s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let m = math::mul(&y, &m);
    let (s, c) = sin_cos(r[0]);
    let x = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, c, s, 0.0],
        [0.0, -s, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    math::mul(&x, &m)
}

/// Random byte jitter: `2n · r - n / 2`, kept as a signed byte.
fn jitter(cx: &mut Ctx, n: u8) -> i8 {
    let r = cx.rng.sample();
    (((n as u32) << 1) as f32 * r - (n >> 1) as f32) as i32 as i8
}

fn rnd(cx: &mut Ctx) -> f32 {
    cx.rng.sample()
}

/// Fills slot `i` with a new particle.
fn born_at(cx: &mut Ctx, e: &mut Emitter, i: usize, alpha: u8) -> Result<(), Error> {
    let mut pt = Particle::default();
    if let Some(b) = e.bases.as_mut() {
        b[i] = [[0.0; 4]; 4];
    }
    if let Some(d) = e.drifts.as_mut() {
        d[i] = Drift::default();
    }
    let kind = cx.rec_u8(0x26)?;
    let spread = cx.rec_u8(0x27)? as f32;
    let scale = [cx.rec_f32(0xbc)?, cx.rec_f32(0xc0)?, cx.rec_f32(0xc4)?];
    let radius = cx.rec_f32(0xb8)?;
    let curve = cx.rec_u8(0xc8)?;
    if kind < 8 {
        let dir = [cx.rec_f32(0x8c)?, cx.rec_f32(0x90)?, cx.rec_f32(0x94)?, 0.0];
        let mut ang = [0.0f32; 3];
        for a in &mut ang {
            *a = (spread + spread) * rnd(cx) - spread;
            *a = *a * std::f32::consts::PI / 180.0;
        }
        if kind.wrapping_sub(2) < 2 {
            ang[0] = 0.0;
            ang[1] = 0.0;
        }
        let m = rot_matrix(&IDENTITY, ang);
        let mut v = math::apply(&m, &dir);
        for (c, s) in scale.iter().enumerate() {
            v[c] *= s;
        }
        pt.vel = normalize(&v);
    }
    match kind {
        4 | 5 => {
            if radius != 0.0 {
                let half = radius * 0.5;
                if curve == 1 {
                    rnd(cx);
                }
                for c in 0..3 {
                    pt.pos[c] = match curve {
                        2 => radius * rnd(cx) * rnd(cx) - half,
                        3 => {
                            let r = radius * rnd(cx) * rnd(cx) * 0.7;
                            radius - r - half
                        }
                        4 => radius * rnd(cx) * rnd(cx) * rnd(cx) * rnd(cx) - half,
                        5 => {
                            let r = radius * rnd(cx) * rnd(cx) * rnd(cx) * 0.5;
                            radius - r - half
                        }
                        _ => radius * rnd(cx) - half,
                    };
                }
                for (c, s) in scale.iter().enumerate() {
                    pt.pos[c] *= s;
                }
            }
        }
        6..=9 => {
            let set = cx.rec_u16(0xd0)? as i16;
            if set >= 0 {
                let v = vertex(cx, e, set as usize, curve)?;
                pt.pos[0] = v[0] as f32 * scale[0];
                pt.pos[1] = v[1] as f32 * scale[1];
                pt.pos[2] = v[2] as f32 * scale[2];
                if kind.wrapping_sub(8) < 2 {
                    pt.vel = normalize(&pt.pos);
                }
            }
        }
        _ => {
            if radius != 0.0 {
                let rad = match curve {
                    1 => {
                        rnd(cx);
                        radius * rnd(cx)
                    }
                    2 => radius * rnd(cx) * rnd(cx),
                    3 => radius - radius * rnd(cx) * rnd(cx) * 0.7,
                    4 => radius * rnd(cx) * rnd(cx) * rnd(cx) * rnd(cx),
                    5 => radius - radius * rnd(cx) * rnd(cx) * rnd(cx) * 0.5,
                    _ => radius,
                };
                for c in 0..3 {
                    pt.pos[c] = pt.vel[c] * rad;
                }
            }
        }
    }
    for c in 0..4 {
        pt.col[c] = jitter(cx, cx.rec_u8(0x48 + c)?);
    }
    let fade_in = cx.rec_u8(0x24)?;
    if fade_in != 0 {
        pt.fade = alpha as f32;
        pt.fade_in = fade_in;
    }
    pt.fade_out = cx.rec_u8(0x25)?;
    pt.grow = 1.0;
    let grow_in = cx.rec_u8(0xd3)?;
    if grow_in != 0 {
        pt.grow = 0.0;
        pt.grow_in = grow_in;
    }
    pt.grow_out = cx.rec_u8(0xd4)?;
    let deg = |v: f32| (v * 32768.0 / 180.0) as i32 as i16;
    pt.angle = deg(cx.rec_f32(0x7c)?);
    pt.angle_vel = deg(cx.rec_f32(0x80)?);
    let aflags = cx.rec_u8(0xcb)?;
    if aflags != 0 {
        let j = cx.rec_f32(0x88)?;
        pt.angle_jitter = (rnd(cx) * j * 32768.0 / 180.0) as i32 as i16;
        if aflags & 3 == 3 {
            if 0.5 < rnd(cx) {
                pt.angle_jitter = pt.angle_jitter.wrapping_neg();
            }
        } else if aflags & 2 != 0 {
            pt.angle_jitter = pt.angle_jitter.wrapping_neg();
        }
    }
    if aflags & 4 != 0 {
        pt.angle = pt.angle.wrapping_add(pt.angle_jitter);
    }
    if aflags & 8 != 0 {
        pt.angle_vel = pt.angle_vel.wrapping_add(pt.angle_jitter);
    }
    pt.size = [cx.rec_f32(0x4c)?, cx.rec_f32(0x50)?];
    pt.size_vel = [cx.rec_f32(0x58)?, cx.rec_f32(0x5c)?];
    let sflags = cx.rec_u8(0xca)?;
    if sflags != 0 {
        let jx = cx.rec_f32(0x70)?;
        if sflags & 0x20 != 0 {
            let j = rnd(cx) * jx;
            pt.size_jitter = [j, j];
            if sflags & 3 == 3 {
                if 0.5 < rnd(cx) {
                    pt.size_jitter = [-j, -j];
                }
            } else if sflags & 2 != 0 {
                pt.size_jitter = [-j, -j];
            }
        } else {
            let jy = cx.rec_f32(0x74)?;
            pt.size_jitter = [rnd(cx) * jx, rnd(cx) * jy];
            if sflags & 3 == 3 {
                if 0.5 < rnd(cx) {
                    pt.size_jitter[0] = -pt.size_jitter[0];
                }
                if 0.5 < rnd(cx) {
                    pt.size_jitter[1] = -pt.size_jitter[1];
                }
            } else if sflags & 2 != 0 {
                pt.size_jitter = [-pt.size_jitter[0], -pt.size_jitter[1]];
            }
        }
    }
    if sflags & 4 != 0 {
        pt.size[0] += pt.size_jitter[0];
        pt.size[1] += pt.size_jitter[1];
    }
    if sflags & 8 != 0 {
        pt.size_vel[0] += pt.size_jitter[0];
        pt.size_vel[1] += pt.size_jitter[1];
    }
    match cx.rec_u8(0xd2)? {
        1 => {
            if 0.5 < rnd(cx) {
                pt.size[0] = -pt.size[0];
            }
        }
        2 => {
            if 0.5 < rnd(cx) {
                pt.size[1] = -pt.size[1];
            }
        }
        3 => {
            if 0.5 < rnd(cx) {
                pt.size[0] = -pt.size[0];
            }
            if 0.5 < rnd(cx) {
                pt.size[1] = -pt.size[1];
            }
        }
        _ => {}
    }
    pt.speed = cx.rec_f32(0xa4)?;
    pt.wind = cx.rec_f32(0xb0)?;
    let j = cx.rec_f32(0xac)?;
    if j != 0.0 {
        pt.speed += (j + j) * rnd(cx) - j;
    }
    let j = cx.rec_f32(0xd8)?;
    if j != 0.0 {
        pt.wind += (j + j) * rnd(cx) - j;
    }
    let life = cx.rec_u16(0x22)?;
    pt.life = if life == 0 { 0xffff } else { life };
    pt.age = 0;
    if let Some(b) = e.bases.as_mut() {
        b[i] = match cx.rec_u8(0xcc)? {
            1 => e.matrix,
            2 => cx.part.local,
            3 => math::mul(&e.matrix, &cx.part.local),
            _ => b[i],
        };
    }
    if let Some(d) = e.drifts.as_mut() {
        d[i].vel = [
            cx.rec_f32(0x28)?,
            cx.rec_f32(0x2c)?,
            cx.rec_f32(0x30)?,
            cx.rec_f32(0x34)?,
        ];
    }
    if let Some(v) = e.particles.as_mut() {
        v[i] = pt;
    }
    Ok(())
}

/// A vertex of the record's vertex set, in order or picked by the curve.
fn vertex(cx: &mut Ctx, e: &mut Emitter, set: usize, curve: u8) -> Result<[i16; 3], Error> {
    let vsfs = cx.vsfs;
    let vsf = vsfs
        .get(set)
        .and_then(Option::as_ref)
        .ok_or_else(|| Error::new(format!("particles: no vertex set {set}")))?;
    let count = vsf.indices.len();
    let r = match curve {
        1 => {
            rnd(cx);
            Some(rnd(cx))
        }
        2 => Some(rnd(cx) * rnd(cx) * rnd(cx)),
        3 => {
            let r = rnd(cx) * rnd(cx) * rnd(cx);
            Some((1.0 - r as f64) as f32)
        }
        4 => Some(rnd(cx) * rnd(cx) * rnd(cx) * rnd(cx)),
        5 => {
            let r = rnd(cx) * rnd(cx) * rnd(cx) * rnd(cx) * rnd(cx);
            Some((1.0 - r as f64) as f32)
        }
        _ => None,
    };
    if e.next_vertex as usize >= count {
        e.next_vertex = 0;
    }
    let k = match r {
        None => {
            let k = e.next_vertex as usize;
            e.next_vertex = e.next_vertex.wrapping_add(1);
            Some(k)
        }
        Some(r) => usize::try_from((r * count as f32) as i32).ok(),
    };
    let index = k
        .and_then(|k| vsf.indices.get(k))
        .ok_or_else(|| Error::new("particles: vertex pick past the set"))?;
    cx.vertices_of(vsf.model)?
        .get(*index as usize)
        .map(|p| [p[0], p[1], p[2]])
        .ok_or_else(|| Error::new("particles: vertex index past the model"))
}

/// The descending quicksort the draw orders particles with.
fn sort_desc(idx: &mut [usize], key: &mut [f32], lo: isize, hi: isize) {
    let (mut i, mut j) = (lo, hi);
    let p = key[((lo + hi) / 2) as usize];
    loop {
        while p < key[i as usize] {
            i += 1;
        }
        while key[j as usize] < p {
            j -= 1;
        }
        if i >= j {
            break;
        }
        key.swap(i as usize, j as usize);
        idx.swap(i as usize, j as usize);
        i += 1;
        j -= 1;
    }
    if lo < i - 1 {
        sort_desc(idx, key, lo, i - 1);
    }
    if j + 1 < hi {
        sort_desc(idx, key, j + 1, hi);
    }
}

/// A particle's own matrix: its size (shrunk while growing in or out) and
/// spin in the first two rows, its position in row 3.
fn particle_matrix(p: &Particle, scale: [f32; 2]) -> Mat4 {
    let mut s = [p.size[0] * scale[0], p.size[1] * scale[1]];
    if p.grow < 1.0 {
        s[0] *= p.grow;
        s[1] *= p.grow;
    }
    let mut m = [[0.0; 4]; 4];
    m[0][0] = s[0];
    m[1][1] = s[1];
    m[2][2] = s[0];
    m[3][3] = 1.0;
    if p.angle as f32 != 0.0 {
        let t = math::sin_table();
        let sn = t[(p.angle as u16 >> 4) as usize & 0xfff];
        let c = t[((p.angle as i32 + 0x4000) as u32 >> 4) as usize & 0xfff];
        let (r0, r1) = (m[0], m[1]);
        m[0] = std::array::from_fn(|i| r0[i] * c + r1[i] * sn);
        m[1] = std::array::from_fn(|i| r0[i] * -sn + r1[i] * c);
    }
    for (v, q) in m[3].iter_mut().zip(p.pos) {
        *v += q;
    }
    m
}

/// The particle's draw matrix: its rows facing the camera, its position
/// through `base`, all through the projection.
fn placed(m: &Mat4, base: &Mat4, proj: &Mat4) -> Mat4 {
    let mut d = *m;
    d[3] = math::apply(base, &m[3]);
    math::mul(proj, &d)
}

pub(crate) fn draw(cx: &mut Ctx) -> Result<bool, Error> {
    let mode = cx.rec_u8(0xcc)?;
    let drifts = cx.rec_u8(0xc9)? != 0;
    let shape_id = cx.rec_i32(4)?;
    let sorted = cx.rec_u8(0xf)? == 0;
    let fog = cx.rec_u8(0xc)? != 0;
    let bias = if cx.rec_u8(0xe)? != 0 {
        cx.rec_f32(0x18)?
    } else {
        0.0
    };
    let depth_test = cx.rec_u8(0xcd)? != 1;
    let c = cx.var(1)? + 8;
    let s = cx.st(c, 4)?;
    let base_colour = [s[0] as i32, s[1] as i32, s[2] as i32, s[3] as i32];
    let f = *cx.frames;
    let local = cx.part.local;
    let grey = cx.monochrome;
    let shapes = cx.shapes;
    let e = emitter(cx)?;
    if !ready(e, mode, drifts) || shape_id == NO_SHAPE {
        return Ok(true);
    }
    let si = shape::shape_index(shapes, shape_id)
        .ok_or_else(|| Error::new(format!("shape {shape_id} missing")))?;
    let seq = &shapes[si];
    let n = e.particles.as_ref().map_or(0, Vec::len);
    let order = if sorted && n > 0 {
        let mut idx: Vec<usize> = (0..n).collect();
        let mut key: Vec<f32> = e
            .particles
            .as_ref()
            .expect("pool")
            .iter()
            .map(|p| p.vel[3])
            .collect();
        sort_desc(&mut idx, &mut key, 0, n as isize - 1);
        Some(idx)
    } else {
        None
    };
    let emitter_view = math::mul(&f.view, &math::mul(&e.matrix, &local));
    let scale = [f.scale[0], f.scale[1]];
    let mut out = Vec::new();
    for slot in (0..n).rev() {
        let k = order.as_ref().map_or(slot, |o| o[slot]);
        let pt = e.particles.as_ref().expect("pool")[k];
        if pt.life == 0 {
            continue;
        }
        let base = e.bases.as_ref().map(|b| b[k]);
        let own = particle_matrix(&pt, scale);
        let m = match (mode, base) {
            (0, _) => placed(&own, &emitter_view, &f.proj),
            (1, Some(b)) => placed(&own, &math::mul(&f.view, &math::mul(&b, &local)), &f.proj),
            (2, Some(b)) => placed(
                &own,
                &math::mul(&f.view, &math::mul(&e.matrix, &b)),
                &f.proj,
            ),
            (3, Some(b)) => placed(&own, &math::mul(&f.view, &b), &f.proj),
            // Other modes draw the particle's own matrix as it is.
            _ => own,
        };
        if sorted {
            e.particles.as_mut().expect("pool")[k].vel[3] = m[3][2];
        }
        let frame = seq
            .frames
            .get(pt.shown as usize)
            .ok_or_else(|| Error::new(format!("shape {shape_id} has no frame {}", pt.shown)))?;
        if frame.sprites.len() > MAX_SPRITES {
            return Err(Error::new(format!(
                "shape {shape_id} frame {}: {} sprites, at most {MAX_SPRITES}",
                pt.shown,
                frame.sprites.len()
            )));
        }
        let mut col = [
            base_colour[0] + pt.col[0] as i32,
            base_colour[1] + pt.col[1] as i32,
            base_colour[2] + pt.col[2] as i32,
            (base_colour[3] as f32 + pt.col[3] as f32 - pt.fade) as i32,
        ];
        if let Some(d) = e.drifts.as_ref().map(|d| d[k]) {
            for (c, v) in col.iter_mut().zip(d.value) {
                *c += v as i32;
            }
        }
        let rgba = [
            col[0].clamp(0, 255) as u8,
            col[1].clamp(0, 255) as u8,
            col[2].clamp(0, 255) as u8,
            col[3].clamp(0, 127) as u8,
        ];
        let quads = sprites(frame, &m, rgba, grey);
        out.push(DrawRequest::Shape(ShapeDraw {
            shape: si,
            frame: pt.shown as usize,
            quads,
            depth_test,
            depth_write: false,
            fog,
            alpha_test: true,
            depth_bias: bias,
            origin_depth: m[3][2],
        }));
    }
    cx.draws.extend(out);
    Ok(true)
}

/// One particle's frame. The sprites sit in the plane of the draw
/// matrix's first two rows; each sprite's colour is scaled by the
/// particle colour, its own ALPHA kept, the frame's TEX0 shared.
fn sprites(frame: &crate::dpd::ShapeFrame, m: &Mat4, rgba: [u8; 4], grey: bool) -> Vec<ShapeQuad> {
    // Behind the eye plane the screen position is undefined: nothing draws.
    if m[3][2] <= 0.0 || m[3][2].is_nan() {
        return Vec::new();
    }
    let depth = m[3][2];
    let colour = if grey { monochrome(rgba) } else { rgba };
    let scale = colour.map(|x| x as f32 * (1.0 / 128.0));
    let tex0 = frame.tex0;
    let at = |c: [i16; 2]| {
        let p = math::apply(m, &[c[0] as f32 / 16.0, c[1] as f32 / 16.0, 0.0, 1.0]);
        [p[0], p[1], p[2]]
    };
    let rotated = frame.flag & FRAME_ROTATED != 0;
    let mut out = Vec::with_capacity(frame.sprites.len());
    for s in &frame.sprites {
        let u0 = s.s as f32 / 4096.0;
        let v0 = s.t as f32 / 4096.0;
        let u1 = u0 + s.w as f32 / 4096.0;
        let v1 = v0 + s.h as f32 / 4096.0;
        let uvs = [[u0, v0], [u1, v0], [u0, v1], [u1, v1]];
        let positions = if rotated {
            let Some(c) = s.corners.get(..4) else {
                continue;
            };
            [at(c[0]), at(c[1]), at(c[2]), at(c[3])]
        } else {
            let (Some(&c0), Some(&c1)) = (s.corners.first(), s.corners.get(1)) else {
                continue;
            };
            // Both corners share the origin's perspective; the box they
            // span on screen sits at the second corner's depth.
            let z = at(c1)[2];
            let k = z / depth;
            let a = at(c0).map(|v| v * k);
            let b = at(c1).map(|v| v * k);
            [
                [a[0], a[1], z],
                [b[0], a[1], z],
                [a[0], b[1], z],
                [b[0], b[1], z],
            ]
        };
        let mut vertices = [ShapeVertex {
            position: [0.0; 3],
            uv: [0.0; 2],
        }; 4];
        for (k, v) in vertices.iter_mut().enumerate() {
            *v = ShapeVertex {
                position: positions[k],
                uv: uvs[k],
            };
        }
        let mut c = [0u8; 4];
        for i in 0..4 {
            c[i] = (s.colour[i] as f32 * scale[i]) as i32 as u8;
        }
        out.push(ShapeQuad {
            vertices,
            rgba: c,
            alpha: AlphaMode::from_bytes(s.alpha, s.alpha_fix),
            tex0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpd::{Shape, ShapeFrame, Sprite, Tex0};
    use crate::testutil::*;
    use crate::{Instance, Scene};
    use std::sync::Arc;

    #[test]
    fn vu_sin_cos_tracks_libm() {
        for a in [-3.0f32, -1.2, -0.3, 0.0, 0.4, 1.5, 3.1] {
            let (s, c) = sin_cos(a);
            assert!(
                (s - a.sin()).abs() < 2e-3 && (c - a.cos()).abs() < 2e-5,
                "{a}"
            );
            assert_eq!(s < 0.0, a < 0.0, "{a}");
        }
    }

    #[test]
    fn sort_is_descending() {
        let mut idx = vec![0, 1, 2, 3, 4];
        let mut key = vec![1.0, 5.0, -2.0, 3.0, 0.0];
        sort_desc(&mut idx, &mut key, 0, 4);
        assert_eq!(idx, [1, 3, 0, 4, 2]);
    }

    fn frame() -> ShapeFrame {
        ShapeFrame {
            address: 0,
            wait: 0x1000,
            seq_flag: 0x80,
            flag: 0,
            vu_address: 0,
            tex0: Tex0::new(0x3000),
            sprites: vec![Sprite {
                corners: vec![[-32, -16], [32, 16]],
                s: 0,
                t: 0,
                w: 4096,
                h: 4096,
                colour: [0x80, 0x40, 0x80, 0x80],
                alpha: 0x48,
                alpha_fix: 0,
                alpha_code: 0,
                pad: 3,
            }],
        }
    }

    /// One particle at a time: born on the emitter, moved along its
    /// direction at its speed, freed after its life, then born again.
    #[test]
    fn burst_moves_and_recycles() {
        let mut r = vec![0u8; 216];
        let mut put = |at: usize, v: &[u8]| r[at - 4..at - 4 + v.len()].copy_from_slice(v);
        put(4, &i(&[0]));
        put(0xf, &[1]);
        put(0x1c, &h(&[1, 1, 1, 3]));
        put(0x4c, &f(&[2.0, 1.0]));
        put(0x8c, &f(&[0.0, 0.0, 1.0]));
        put(0xa4, &f(&[5.0]));
        put(0xbc, &f(&[1.0, 1.0, 1.0]));
        let e = ent(0x80, vec![it(201, 220, vec![(0, r)], &[0, 0, 16])]);
        let mut fx = Instance::new(Arc::new(pdt(100, false, vec![e])));
        let shape = Shape {
            number: 0,
            tex_base: 0,
            clut_base: 0,
            packet_size: 0,
            anim_id: 0,
            anim_version: 0,
            anim_flag: 0,
            seq_count: 1,
            x: 0,
            y: 0,
            size: 0,
            frames: vec![frame()],
        };
        fx.set_assets(vec![shape], vec![], vec![]);
        let mut view = IDENTITY;
        view[3] = [0.0, 0.0, 100.0, 1.0];
        fx.set_scene(&Scene {
            view,
            ..Default::default()
        });
        let mut zs = Vec::new();
        for _ in 0..6 {
            fx.tick(true);
            assert!(fx.errors().is_empty(), "{:?}", fx.errors());
            let z: Vec<_> = fx
                .draws()
                .iter()
                .map(|d| match d {
                    DrawRequest::Shape(s) => {
                        let q = &s.quads[0];
                        // Half-size 2 x 1 units times the size (2, 1).
                        assert_eq!(q.vertices[0].position[..2], [-4.0, -1.0]);
                        assert_eq!(q.vertices[3].position[..2], [4.0, 1.0]);
                        // Colour block zero: every channel scaled to 0.
                        assert_eq!(q.rgba, [0, 0, 0, 0]);
                        assert_eq!(q.tex0.tbp, 0x3000);
                        q.vertices[0].position[2]
                    }
                    _ => panic!("{d:?}"),
                })
                .collect();
            zs.push(z);
        }
        // Born at tick 1, three steps of 5, freed on its third step, the
        // slot refilled the tick after.
        assert_eq!(
            zs,
            [
                vec![100.0],
                vec![105.0],
                vec![110.0],
                vec![],
                vec![100.0],
                vec![105.0]
            ]
        );
    }
}
