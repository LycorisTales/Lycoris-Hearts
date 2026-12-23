//! The vertex emitters: parts born on a vertex set's vertices.
//!
//! Record: +4 vertex set, +6 parts per burst, +7 ticks between bursts,
//! +8 pick (0 in order, 1 at random), +0xc group to spawn (-1 none), +0x10
//! the child's state offset its position goes to. Variable 0: the next
//! vertex (u16) and the ticks left (u16).

use crate::Error;
use crate::math;
use crate::programs::Ctx;

/// A part the emitter asks for: spawned right after the program runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Birth {
    pub group: usize,
    /// State offset the position is written to (three floats).
    pub state: usize,
    pub position: [f32; 3],
    /// A second state offset and the three words written there.
    pub extra: Option<(usize, [u32; 3])>,
}

pub(crate) fn construct(cx: &mut Ctx) -> Result<(), Error> {
    cx.zero(0, 4)
}

/// One tick of an emitter. `through_local` carries each vertex through
/// the emitting part's local matrix. Nothing is born while a loop replays.
pub(crate) fn vertex_ap(cx: &mut Ctx, through_local: bool) -> Result<(), Error> {
    if cx.halted || cx.fast_forward {
        return Ok(());
    }
    let set = cx.rec_u16(4)? as i16;
    if set < 0 {
        return Ok(());
    }
    let st = cx.var(0)?;
    let left = cx.get_u16(st + 2)?;
    if left == 0 {
        let vsfs = cx.vsfs;
        let vsf = vsfs
            .get(set as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| Error::new(format!("emitter: no vertex set {set}")))?;
        let count = vsf.indices.len();
        let n = cx.rec_u8(6)?;
        let group = cx.rec_i32(0xc)?;
        let state = usize::try_from(cx.rec_i32(0x10)?)
            .map_err(|_| Error::new("emitter: negative state offset"))?;
        let mut picks = Vec::with_capacity(n as usize);
        match cx.rec_u8(8)? {
            0 => {
                let mut cur = cx.get_u16(st)?;
                for _ in 0..n {
                    if cur as usize >= count {
                        cur = 0;
                    }
                    picks.push(vsf.indices.get(cur as usize).copied());
                    cur = cur.wrapping_add(1);
                }
                cx.set_u16(st, cur)?;
            }
            1 => {
                for _ in 0..n {
                    let r = cx.rng.sample();
                    let k = (r * count as f32) as i32;
                    picks.push(
                        usize::try_from(k)
                            .ok()
                            .and_then(|k| vsf.indices.get(k))
                            .copied(),
                    );
                }
            }
            _ => {}
        }
        let positions = cx.vertices_of(vsf.model)?;
        let local = cx.part.local;
        let mut born = Vec::with_capacity(picks.len());
        for pick in picks {
            let v = pick
                .and_then(|i| positions.get(i as usize))
                .ok_or_else(|| Error::new("emitter: vertex index past the model"))?;
            if group == -1 {
                continue;
            }
            let group = usize::try_from(group)
                .map_err(|_| Error::new(format!("emitter: group {group}")))?;
            let mut p = [v[0] as f32, v[1] as f32, v[2] as f32, 1.0];
            if through_local {
                p = math::apply(&local, &p);
            }
            born.push(Birth {
                group,
                state,
                position: [p[0], p[1], p[2]],
                extra: None,
            });
        }
        cx.births.extend(born);
        let wait = cx.rec_u8(7)? as u16;
        cx.set_u16(st + 2, wait)?;
    }
    let left = cx.get_u16(st + 2)?;
    cx.set_u16(st + 2, left.wrapping_sub(1))
}

/// The random-vertex emitters' wait state: next vertex (u16), ticks left (u8).
pub(crate) fn born_rnd_construct(cx: &mut Ctx) -> Result<(), Error> {
    cx.zero(0, 3)
}

/// Where a random-vertex emitter keeps its record fields.
struct RndLayout {
    wait: usize,
    group: usize,
    check: usize,
    random: usize,
    count: usize,
}

/// Every `wait` ticks, `count` children on vertices of the record's vertex
/// set, in order or picked at random; `six` selects the second emitter's
/// layout (position and aim angles) over the first's (moved position and
/// scaled direction). Nothing is born while a loop replays.
pub(crate) fn born_rnd(cx: &mut Ctx, six: bool) -> Result<(), Error> {
    if cx.halted || cx.fast_forward {
        return Ok(());
    }
    let l = if six {
        RndLayout {
            wait: 7,
            group: 0xc,
            check: 0x14,
            random: 8,
            count: 6,
        }
    } else {
        RndLayout {
            wait: 0xd,
            group: 0x10,
            check: 0x18,
            random: 0xe,
            count: 0xc,
        }
    };
    let wait = cx.rec_u8(l.wait)?;
    if wait == 0 {
        return Ok(());
    }
    let st = cx.var(0)?;
    let left = cx.st(st + 2, 1)?[0];
    if left == 0 {
        cx.st(st + 2, 1)?[0] = wait;
        let group = cx.rec_i32(l.group)?;
        if group == -1 || cx.rec_i32(l.check)? == -1 {
            return Ok(());
        }
        let set = cx.rec_u16(4)? as i16;
        let random = cx.rec_u8(l.random)? != 0;
        let mut count = cx.rec_u8(l.count)?;
        let vsfs = cx.vsfs;
        let vsf = usize::try_from(set)
            .ok()
            .and_then(|s| vsfs.get(s))
            .and_then(Option::as_ref)
            .ok_or_else(|| Error::new(format!("emitter: no vertex set {set}")))?;
        let n = vsf.indices.len() as i32;
        if n == 0 {
            return Err(Error::new("emitter: empty vertex set"));
        }
        let positions = cx.vertices_of(vsf.model)?;
        let mut i = if random {
            cx.rng.rand15() % n
        } else {
            cx.get_u16(st)? as i32
        };
        let group = usize::try_from(group).map_err(|_| Error::new("emitter: group"))?;
        let mut born = Vec::new();
        while count != 0 {
            let v = usize::try_from(i)
                .ok()
                .and_then(|i| vsf.indices.get(i))
                .and_then(|&k| positions.get(k as usize))
                .ok_or_else(|| Error::new("emitter: vertex index past the model"))?;
            i += 1;
            born.push(if six {
                born_aimed(cx, group, *v)?
            } else {
                born_moving(cx, group, *v)?
            });
            if random {
                i = cx.rng.rand15() % n;
            } else if i >= n {
                i = 0;
            }
            count -= 1;
        }
        cx.set_u16(st, i as u16)?;
        cx.births.extend(born);
    }
    let left = cx.st(st + 2, 1)?;
    left[0] = left[0].wrapping_sub(1);
    Ok(())
}

fn offset(cx: &Ctx, at: usize) -> Result<usize, Error> {
    usize::try_from(cx.rec_i32(at)?).map_err(|_| Error::new("emitter: negative state offset"))
}

/// The vertex through the part's local matrix, and the direction from the
/// part's position to it scaled by the record.
fn born_moving(cx: &mut Ctx, group: usize, v: [i16; 3]) -> Result<Birth, Error> {
    let l = cx.part.local;
    let p = math::apply(&l, &[v[0] as f32, v[1] as f32, v[2] as f32, 1.0]);
    let d = [
        p[0] - l[3][0],
        p[1] - l[3][1],
        p[2] - l[3][2],
        p[3] - l[3][3],
    ];
    let len = math::len_sq3(&d).sqrt();
    let q = if len == 0.0 { f32::MAX } else { 1.0 / len };
    let s = cx.rec_f32(8)?;
    let d = [d[0] * q * s, d[1] * q * s, d[2] * q * s];
    Ok(Birth {
        group,
        state: offset(cx, 0x14)?,
        position: [p[0], p[1], p[2]],
        extra: Some((offset(cx, 0x1c)?, d.map(f32::to_bits))),
    })
}

/// The angle of `(x, y)` from the x axis, 0 for the origin.
fn atan2(y: f32, x: f32) -> Option<f32> {
    let m = x * y;
    let pi = f32::from_bits(0x4049_0fda);
    let half = f32::from_bits(0x3fc9_0fda);
    Some(if m > 0.0 {
        let r: f32 = if x > 0.0 { 0.0 } else { -pi };
        (r as f64 + ((y / x) as f64).atan()) as f32
    } else if m < 0.0 {
        let r: f32 = if y > 0.0 { half } else { -half };
        (r as f64 - ((x / y) as f64).atan()) as f32
    } else if x != 0.0 {
        if x > 0.0 { 0.0 } else { pi }
    } else if y != 0.0 {
        if y > 0.0 { half } else { -half }
    } else {
        return None;
    })
}

/// Radians to the 0x8000-per-half-turn angle unit.
fn angle_units(a: f32) -> u32 {
    // The divisor is 3.141592654, a little above pi.
    ((a * 32768.0) as f64 / f64::from_bits(0x4009_21fb_5452_4550)) as i64 as i32 as u32
}

/// The vertex as it is, and the two angles that aim along it.
fn born_aimed(cx: &mut Ctx, group: usize, v: [i16; 3]) -> Result<Birth, Error> {
    let (x, y, z) = (v[0] as f32, v[1] as f32, v[2] as f32);
    let mut ang = [0u32; 3];
    if let Some(a) = atan2(x, -y) {
        ang[2] = angle_units(a);
    }
    let r = (y * y + x * x).sqrt();
    if let Some(a) = atan2(-z, r) {
        ang[0] = angle_units(a);
    }
    Ok(Birth {
        group,
        state: offset(cx, 0x10)?,
        position: [x, y, z],
        extra: Some((offset(cx, 0x18)?, ang)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aim_angles() {
        assert_eq!(atan2(0.0, 0.0), None);
        assert_eq!(atan2(1.0, 0.0), Some(f32::from_bits(0x3fc9_0fda)));
        assert_eq!(atan2(0.0, -2.0), Some(f32::from_bits(0x4049_0fda)));
        let a = atan2(1.0, 1.0).unwrap();
        assert!((a - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
        let a = atan2(-1.0, -1.0).unwrap();
        assert!((a + 3.0 * std::f32::consts::FRAC_PI_4).abs() < 1e-6);
        // A quarter turn is 0x4000 units; the half-pi float sits just under it.
        assert_eq!(angle_units(f32::from_bits(0x3fc9_0fda)), 0x3fff);
        assert_eq!(angle_units(-1.0), (-10430i32) as u32);
    }
}
