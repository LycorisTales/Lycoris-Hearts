//! The ported ppp programs. Each reads its current record and the item's
//! variable offsets into the part's state block.

use crate::Error;
use crate::dpd::{Shape, Tex0, Vsf};
use crate::emit::{self, Birth};
use crate::math::{self, Mat4, Vec4};
use crate::model::Model;
use crate::model_draw::{self, Kind};
use crate::particles;
use crate::pdt::Item;
use crate::read::{f32_at, i32_at, u8_at, u16_at};
use crate::rng::Rng;
use crate::screen;
use crate::shape;
use crate::shipoly;
use crate::shp_tail;
use crate::trail::{self, Locus};
use crate::vm::{DrawRequest, Frames, Part, PartId, Slot};

pub(crate) struct Ctx<'a> {
    pub body: &'a [u8],
    pub item: &'a Item,
    /// Body offset of the current record.
    pub rec: u32,
    pub part: &'a mut Part,
    pub part_id: PartId,
    pub parent_local: Option<Mat4>,
    pub frames: &'a Frames,
    pub rng: &'a mut Rng,
    pub crand: &'a mut u64,
    pub halted: bool,
    /// The global effect pause alone (no stop mask, no held frame).
    pub paused: bool,
    /// A looping part is replaying ticks to its loop start.
    pub fast_forward: bool,
    pub colour: [f32; 4],
    pub monochrome: bool,
    pub scratch: &'a mut [u8; 16],
    pub s_matrix: &'a mut Option<(PartId, i32)>,
    /// Index of the running item in its entry.
    pub item_index: usize,
    /// The effect's DPD models (the trail rewrites its strip in place).
    pub models: &'a mut [Model],
    /// TEX0 of the DPD's own textures, by index.
    pub own_textures: &'a [Tex0],
    pub locus: Option<Locus>,
    /// Effect position the trail moves to its newest base sample.
    pub anchor: &'a mut Option<Vec4>,
    pub draws: &'a mut Vec<DrawRequest>,
    /// The DPD's shapes and vertex sets.
    pub shapes: &'a [Shape],
    pub vsfs: &'a [Option<Vsf>],
    /// Parts the emitters ask for, spawned once the program returns.
    pub births: &'a mut Vec<Birth>,
}

/// Runs a program slot. `Ok(false)` means the slot is not ported.
pub(crate) fn run(cx: &mut Ctx, slot: Slot) -> Result<bool, Error> {
    use Slot::*;
    let id = cx.item.program;
    match (id, slot) {
        // Variable and its rate: rate += record when due, then variable += rate.
        (28 | 30 | 36 | 38, Calc) => step_f32(cx)?,
        (29 | 37, Calc) => step_i32(cx)?,
        (31 | 39, Calc) => step_u16(cx)?,
        (28 | 29 | 30 | 36 | 37 | 38, Construct | Reset) => cx.zero(1, 12)?,
        (31 | 39, Construct | Reset) => cx.zero(1, 8)?,
        // Variable += record when due.
        (40 | 42, Calc) => add_f32(cx)?,
        (41, Calc) => add_i32(cx)?,
        (40..=42, Construct | Reset) => cx.zero(0, 12)?,
        (43, Calc) => color(cx)?,
        (43, Construct | Reset) => cx.zero(0, 8)?,
        (49, Calc) => model_draw::morph_calc(cx)?,
        (49, Draw) => model_draw::morph_draw(cx)?,
        (49, Construct) => cx.zero(0, 12)?,
        (49, Reset) => cx.zero(0, 16)?,
        (49, Destroy) => {}
        (51, Calc) => rand_float(cx)?,
        (63, Calc) => rand_fv(cx)?,
        (65, Calc) => rand_down_fv(cx)?,
        (75, Calc) => srand_fv(cx, false)?,
        (76, Calc) => srand_fv(cx, true)?,
        (66, Calc) => rand_iv(cx)?,
        (84, Calc) => *cx.s_matrix = Some((cx.part_id, cx.var(0)? as i32)),
        (85, Calc) => ke_mat_sn(cx)?,
        (85, Construct) => {
            let o = cx.var(0)?;
            put_ivec3(cx, o + 0x80, [0; 3])?;
        }
        (86 | 87, Calc) => matrix_rot(cx, math::rot_xyz)?,
        (90, Calc) => matrix_rot(cx, math::rot_yxz)?,
        (91, Calc) => matrix_rot(cx, math::rot_zxy)?,
        (94, Calc) => matrix_scl(cx)?,
        (96, Calc) => matrix_no_rot(cx)?,
        (105, Calc) => par_matrix(cx)?,
        (106, Calc) => par_mat_r(cx)?,
        (112 | 217, Calc) => cx.part.draw = math::mul(&cx.frames.world_view_proj, &cx.part.local),
        (113, Calc) => draw_matrix_front(cx),
        (115, Calc) => draw_matrix_wood(cx),
        (116, Calc) => {
            let d = math::mul(&cx.frames.world_view, &cx.part.local);
            cx.write_mat(cx.var(1)?, &d)?;
            cx.part.draw = math::mul(&cx.frames.proj, &d);
        }
        (117, Calc) => {
            let mut d = scaled_rows(cx);
            d[3] = math::apply(&cx.frames.world_view, &cx.part.local[3]);
            cx.write_mat(cx.var(1)?, &d)?;
            cx.part.draw = math::mul(&cx.frames.proj, &d);
        }
        (120, Construct) => {
            let w = cx.frames.world;
            cx.write_mat(cx.var(1)?, &w)?;
        }
        (120, Calc) => {
            let m = cx.read_mat(cx.var(1)?)?;
            let d = math::mul(&cx.frames.view, &m);
            let d = math::mul(&cx.frames.proj, &d);
            cx.part.draw = math::mul(&d, &cx.part.local);
        }
        (124, Calc) => z_correct(cx)?,
        (125, Calc) => z_correct_shape(cx)?,
        (137, Draw) => return model_draw::draw(cx, Kind::Plain),
        (138, Draw) => return model_draw::draw(cx, Kind::Semi),
        (139, Draw) => return model_draw::draw(cx, Kind::Scroll),
        (139, Calc) => model_draw::scroll_calc(cx)?,
        (139, Construct | Reset) => model_draw::scroll_construct(cx)?,
        (142, Calc) => shape::calc(cx)?,
        (142, Draw) => return shape::draw(cx),
        (142, Construct | Reset) => shape::construct(cx)?,
        (155, Calc) => shp_tail::calc2(cx)?,
        (155, Draw) => return shp_tail::draw2(cx),
        (155, Construct) => shp_tail::construct2(cx)?,
        (157, Calc) => shp_tail::calc3(cx)?,
        (157, Draw) => return shp_tail::draw3(cx),
        (157, Construct) => shp_tail::construct3(cx)?,
        (157, Reset) => shp_tail::reset3(cx)?,
        (160, Calc) => {}
        (160, Draw) => return screen::sprite_draw(cx),
        (160, Construct | Reset) => cx.zero(0, 12)?,
        (174, Calc) => emit::vertex_ap(cx, true)?,
        (177, Calc) => emit::vertex_ap(cx, false)?,
        (174 | 177, Construct | Reset) => emit::construct(cx)?,
        (236, Calc) => emit::vertex_ap(cx, false)?,
        (236, Construct) => emit::construct(cx)?,
        (183, Calc) => emit::born_rnd(cx, false)?,
        (184, Calc) => emit::born_rnd(cx, true)?,
        (183 | 184, Construct) => emit::born_rnd_construct(cx)?,
        // Rate += record when due, then variable += rate unless a loop is
        // replaying.
        (210 | 212, Calc) => move_loop_f32(cx)?,
        (211, Calc) => move_loop_i32(cx)?,
        (210..=212, Construct | Reset) => cx.zero(1, 12)?,
        // Variable += record when due; a reset takes the first record back out.
        (213 | 215, Calc) => point_loop(cx, false)?,
        (214, Calc) => point_loop(cx, true)?,
        (213..=215, Construct) => {
            let o = cx.var(0)?;
            cx.set_u32(o + 0xc, 0)?;
        }
        (213 | 215, Reset) => point_loop_reset(cx, false)?,
        (214, Reset) => point_loop_reset(cx, true)?,
        (216, Calc) => matrix_rot(cx, math::rot_xyz)?,
        (232, Calc) => matrix_rot(cx, math::rot_yxz)?,
        (218, Draw) => return model_draw::draw(cx, Kind::Loop),
        (219, Draw) => return model_draw::draw(cx, Kind::LoopZ),
        (218 | 219, Calc) => model_draw::loop_calc(cx)?,
        (218 | 219, Construct) => model_draw::loop_construct(cx)?,
        (218 | 219, Reset) => model_draw::loop_reset(cx)?,
        (218 | 219, Destroy) => {}
        (200, Calc) => {}
        (200, Draw) => return trail::draw(cx),
        (200, Construct) => trail::construct(cx)?,
        (200, Destroy) => trail::destroy(cx)?,
        (201, Calc) => particles::calc(cx)?,
        (201, Draw) => return particles::draw(cx),
        (201, Construct) => particles::construct(cx)?,
        (201, Destroy) => particles::destroy(cx)?,
        (238, Draw) => return screen::draw(cx),
        (238, Construct | Reset) => cx.zero(0, 12)?,
        (241, _) => return shipoly::run(cx, slot),
        _ => return Ok(false),
    }
    Ok(true)
}

impl Ctx<'_> {
    /// The C library's `rand`: 0..=0x7fffffff.
    pub(crate) fn crand(&mut self) -> i32 {
        *self.crand = self
            .crand
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(1);
        (*self.crand >> 32) as i32 & 0x7fff_ffff
    }

    /// Byte offset of the item's `i`th variable in the state block.
    pub fn var(&self, i: usize) -> Result<usize, Error> {
        let v = i32_at(self.body, self.item.vars as usize + 4 * i, "variable list")?;
        usize::try_from(v).map_err(|_| Error::new(format!("variable {i} is {v}")))
    }

    /// The vertices a vertex set's model slot reads: the part's morphed
    /// vertices when a morph program set them, else the model's own.
    pub(crate) fn vertices_of(&self, model: i32) -> Result<Vec<[i16; 3]>, Error> {
        if let Some(v) = &self.part.vertices {
            return Ok(v.clone());
        }
        self.models
            .iter()
            .find(|m| m.id as i32 == model)
            .map(|m| m.positions.clone())
            .ok_or_else(|| Error::new(format!("no model {model}")))
    }

    pub(crate) fn rec_frame(&self) -> Result<i32, Error> {
        i32_at(self.body, self.rec as usize, "record")
    }

    /// The current record is for this frame.
    pub(crate) fn due(&self) -> Result<bool, Error> {
        Ok(self.rec_frame()? == self.part.frame)
    }

    pub(crate) fn rec_f32(&self, off: usize) -> Result<f32, Error> {
        f32_at(self.body, self.rec as usize + off, "record")
    }

    pub(crate) fn rec_i32(&self, off: usize) -> Result<i32, Error> {
        i32_at(self.body, self.rec as usize + off, "record")
    }

    pub(crate) fn rec_u16(&self, off: usize) -> Result<u16, Error> {
        u16_at(self.body, self.rec as usize + off, "record")
    }

    pub(crate) fn rec_u8(&self, off: usize) -> Result<u8, Error> {
        u8_at(self.body, self.rec as usize + off, "record")
    }

    pub(crate) fn rec_vec3(&self) -> Result<[f32; 3], Error> {
        Ok([self.rec_f32(4)?, self.rec_f32(8)?, self.rec_f32(12)?])
    }

    pub(crate) fn st(&mut self, off: usize, len: usize) -> Result<&mut [u8], Error> {
        let n = self.part.state.len();
        off.checked_add(len)
            .and_then(|e| self.part.state.get_mut(off..e))
            .ok_or_else(|| Error::new(format!("state {len} bytes at {off:#x} past {n:#x}")))
    }

    pub(crate) fn zero(&mut self, var: usize, len: usize) -> Result<(), Error> {
        let o = self.var(var)?;
        self.st(o, len)?.fill(0);
        Ok(())
    }

    pub(crate) fn get_u32(&mut self, off: usize) -> Result<u32, Error> {
        let b = self.st(off, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn set_u32(&mut self, off: usize, v: u32) -> Result<(), Error> {
        self.st(off, 4)?.copy_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub(crate) fn get_f32(&mut self, off: usize) -> Result<f32, Error> {
        Ok(f32::from_bits(self.get_u32(off)?))
    }

    pub(crate) fn set_f32(&mut self, off: usize, v: f32) -> Result<(), Error> {
        self.set_u32(off, v.to_bits())
    }

    pub(crate) fn get_u16(&mut self, off: usize) -> Result<u16, Error> {
        let b = self.st(off, 2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn set_u16(&mut self, off: usize, v: u16) -> Result<(), Error> {
        self.st(off, 2)?.copy_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub(crate) fn get_vec3(&mut self, off: usize) -> Result<[f32; 3], Error> {
        Ok([
            self.get_f32(off)?,
            self.get_f32(off + 4)?,
            self.get_f32(off + 8)?,
        ])
    }

    pub(crate) fn get_ivec3(&mut self, off: usize) -> Result<[i32; 3], Error> {
        Ok([
            self.get_u32(off)? as i32,
            self.get_u32(off + 4)? as i32,
            self.get_u32(off + 8)? as i32,
        ])
    }

    pub(crate) fn read_mat(&mut self, off: usize) -> Result<Mat4, Error> {
        let mut m = [[0.0; 4]; 4];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = self.get_f32(off + 16 * r + 4 * c)?;
            }
        }
        Ok(m)
    }

    pub(crate) fn write_mat(&mut self, off: usize, m: &Mat4) -> Result<(), Error> {
        self.st(off, 64)?;
        for (r, row) in m.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                self.set_f32(off + 16 * r + 4 * c, *v)?;
            }
        }
        Ok(())
    }

    /// Target of a random program: a state offset, or the scratch area for -1.
    pub(crate) fn target(&mut self, off: i32, len: usize) -> Result<&mut [u8], Error> {
        if off == -1 {
            Ok(&mut self.scratch[..len])
        } else {
            let o = usize::try_from(off).map_err(|_| Error::new(format!("random target {off}")))?;
            self.st(o, len)
        }
    }
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn put_vec3(cx: &mut Ctx, off: usize, v: [f32; 3]) -> Result<(), Error> {
    for (i, x) in v.iter().enumerate() {
        cx.set_f32(off + 4 * i, *x)?;
    }
    Ok(())
}

fn put_ivec3(cx: &mut Ctx, off: usize, v: [i32; 3]) -> Result<(), Error> {
    for (i, x) in v.iter().enumerate() {
        cx.set_u32(off + 4 * i, *x as u32)?;
    }
    Ok(())
}

fn add_f32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted || !cx.due()? {
        return Ok(());
    }
    let o = cx.var(0)?;
    let v = add3(cx.get_vec3(o)?, cx.rec_vec3()?);
    put_vec3(cx, o, v)
}

fn add_i32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted || !cx.due()? {
        return Ok(());
    }
    let o = cx.var(0)?;
    let a = cx.get_ivec3(o)?;
    let r = [cx.rec_i32(4)?, cx.rec_i32(8)?, cx.rec_i32(12)?];
    put_ivec3(
        cx,
        o,
        [
            a[0].wrapping_add(r[0]),
            a[1].wrapping_add(r[1]),
            a[2].wrapping_add(r[2]),
        ],
    )
}

fn step_f32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let (v, r) = (cx.var(0)?, cx.var(1)?);
    if cx.due()? {
        let rate = add3(cx.get_vec3(r)?, cx.rec_vec3()?);
        put_vec3(cx, r, rate)?;
    }
    let s = add3(cx.get_vec3(v)?, cx.get_vec3(r)?);
    put_vec3(cx, v, s)
}

fn step_i32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let (v, r) = (cx.var(0)?, cx.var(1)?);
    if cx.due()? {
        let a = cx.get_ivec3(r)?;
        let d = [cx.rec_i32(4)?, cx.rec_i32(8)?, cx.rec_i32(12)?];
        put_ivec3(
            cx,
            r,
            [
                a[0].wrapping_add(d[0]),
                a[1].wrapping_add(d[1]),
                a[2].wrapping_add(d[2]),
            ],
        )?;
    }
    let a = cx.get_ivec3(v)?;
    let d = cx.get_ivec3(r)?;
    put_ivec3(
        cx,
        v,
        [
            a[0].wrapping_add(d[0]),
            a[1].wrapping_add(d[1]),
            a[2].wrapping_add(d[2]),
        ],
    )
}

fn step_u16(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let (v, r) = (cx.var(0)?, cx.var(1)?);
    if cx.due()? {
        for i in 0..4 {
            let a = cx.get_u16(r + 2 * i)?.wrapping_add(cx.rec_u16(4 + 2 * i)?);
            cx.set_u16(r + 2 * i, a)?;
        }
    }
    for i in 0..4 {
        let a = cx.get_u16(v + 2 * i)?.wrapping_add(cx.get_u16(r + 2 * i)?);
        cx.set_u16(v + 2 * i, a)?;
    }
    Ok(())
}

/// The Color program's packing: each 4.7 fixed channel times the manager
/// colour, capped at 32767, truncated and shifted down 7 bits. The channels
/// are loaded as two words with the first sign-extended, so a green of
/// 0x8000 or more also forces blue and alpha to 0xffff.
pub fn pack_colour(c: [u16; 4], mul: [f32; 4]) -> [u8; 4] {
    let lo = (c[0] as u32 | (c[1] as u32) << 16) as i32 as i64 as u64;
    let hi = ((c[2] as u32 | (c[3] as u32) << 16) as u64) << 32;
    let v = lo | hi;
    let mut out = [0u8; 4];
    for (i, o) in out.iter_mut().enumerate() {
        let h = (v >> (16 * i)) as u16;
        let f = (h as f32 * mul[i]).min(32767.0);
        *o = ((f as i32 as u32) >> 7) as u8;
    }
    out
}

/// Grey-scale mode: 0.3 r + 0.59 g + 0.11 b into all three channels.
pub fn monochrome(c: [u8; 4]) -> [u8; 4] {
    let l = c[0] as f32 * 0.3 + c[1] as f32 * 0.59 + c[2] as f32 * 0.11;
    let l = l as i32 as u8;
    [l, l, l, c[3]]
}

fn color(cx: &mut Ctx) -> Result<(), Error> {
    let o = cx.var(0)?;
    if !cx.halted && cx.due()? {
        for i in 0..4 {
            let a = cx.get_u16(o + 2 * i)?.wrapping_add(cx.rec_u16(4 + 2 * i)?);
            cx.set_u16(o + 2 * i, a)?;
        }
    }
    let mut c = [0u16; 4];
    for (i, x) in c.iter_mut().enumerate() {
        *x = cx.get_u16(o + 2 * i)?;
    }
    let mut rgba = pack_colour(c, cx.colour);
    if cx.monochrome {
        rgba = monochrome(rgba);
    }
    cx.st(o + 8, 4)?.copy_from_slice(&rgba);
    Ok(())
}

/// The stored random value, drawn fresh at frame 0 (or `fresh`).
fn random_value(cx: &mut Ctx, two_at: usize, fresh: bool) -> Result<f32, Error> {
    let o = cx.var(0)?;
    if fresh {
        let r = cx.rng.pair(cx.rec_u8(two_at)? != 0);
        cx.set_f32(o, r)?;
        Ok(r)
    } else {
        cx.get_f32(o)
    }
}

fn add_target_f32(cx: &mut Ctx, at: usize, v: f32) -> Result<(), Error> {
    let off = cx.rec_i32(4)?;
    let t = cx.target(off, at + 4)?;
    let cur = f32::from_le_bytes(t[at..at + 4].try_into().expect("4 bytes"));
    t[at..at + 4].copy_from_slice(&(cur + v).to_le_bytes());
    Ok(())
}

fn rand_float(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let first = cx.part.frame == 0;
    if !first && !cx.due()? {
        return Ok(());
    }
    let r = random_value(cx, 0xc, first)?;
    let s = cx.rec_f32(8)?;
    add_target_f32(cx, 0, s * r - s)
}

fn rand_fv(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let first = cx.part.frame == 0;
    if !first && !cx.due()? {
        return Ok(());
    }
    let r = random_value(cx, 0x14, first)?;
    for i in 0..3 {
        let s = cx.rec_f32(8 + 4 * i)?;
        add_target_f32(cx, 4 * i, s * r - s)?;
    }
    Ok(())
}

fn rand_iv(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted || !cx.due()? {
        return Ok(());
    }
    let r = random_value(cx, 0x14, true)?;
    let off = cx.rec_i32(4)?;
    for i in 0..3 {
        let s = cx.rec_i32(8 + 4 * i)? as f32;
        let d = (s * r - s) as i32;
        let t = cx.target(off, 4 * i + 4)?;
        let cur = i32::from_le_bytes(t[4 * i..4 * i + 4].try_into().expect("4 bytes"));
        t[4 * i..4 * i + 4].copy_from_slice(&cur.wrapping_add(d).to_le_bytes());
    }
    Ok(())
}

/// RandDownFV: r = -r1, or (-r1 - r2) / 2 with two samples, drawn at
/// frame 0; target += s * r.
fn rand_down_fv(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let first = cx.part.frame == 0;
    if !first && !cx.due()? {
        return Ok(());
    }
    let o = cx.var(0)?;
    let r = if first {
        let two = cx.rec_u8(0x14)? != 0;
        let a = -cx.rng.sample();
        let r = if two { (a - cx.rng.sample()) * 0.5 } else { a };
        cx.set_f32(o, r)?;
        r
    } else {
        cx.get_f32(o)?
    };
    for i in 0..3 {
        let s = cx.rec_f32(8 + 4 * i)?;
        add_target_f32(cx, 4 * i, s * r)?;
    }
    Ok(())
}

/// SRandFV and SRandUpFV: one value per component, drawn at frame 0.
/// SRandFV: r = r1 + r1 (r1 + r2 with two samples), target += s * r - s.
/// SRandUpFV: r = r1 ((r1 + r2) / 2 with two samples), target += s * r.
fn srand_fv(cx: &mut Ctx, up: bool) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let first = cx.part.frame == 0;
    if !first && !cx.due()? {
        return Ok(());
    }
    let o = cx.var(0)?;
    if first {
        let two = cx.rec_u8(0x14)? != 0;
        for i in 0..3 {
            let a = cx.rng.sample();
            let r = match (up, two) {
                (false, false) => a + a,
                (false, true) => a + cx.rng.sample(),
                (true, false) => a,
                (true, true) => (a + cx.rng.sample()) * 0.5,
            };
            cx.set_f32(o + 4 * i, r)?;
        }
    }
    for i in 0..3 {
        let s = cx.rec_f32(8 + 4 * i)?;
        let r = cx.get_f32(o + 4 * i)?;
        add_target_f32(cx, 4 * i, if up { s * r } else { s * r - s })?;
    }
    Ok(())
}

fn move_loop_f32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let (v, r) = (cx.var(0)?, cx.var(1)?);
    if cx.due()? {
        let rate = add3(cx.get_vec3(r)?, cx.rec_vec3()?);
        put_vec3(cx, r, rate)?;
    }
    if cx.fast_forward {
        return Ok(());
    }
    let s = add3(cx.get_vec3(v)?, cx.get_vec3(r)?);
    put_vec3(cx, v, s)
}

fn move_loop_i32(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let (v, r) = (cx.var(0)?, cx.var(1)?);
    if cx.due()? {
        let a = cx.get_ivec3(r)?;
        let d = [cx.rec_i32(4)?, cx.rec_i32(8)?, cx.rec_i32(12)?];
        put_ivec3(cx, r, add_ivec3(a, d))?;
    }
    if cx.fast_forward {
        return Ok(());
    }
    let s = add_ivec3(cx.get_ivec3(v)?, cx.get_ivec3(r)?);
    put_ivec3(cx, v, s)
}

fn add_ivec3(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [
        a[0].wrapping_add(b[0]),
        a[1].wrapping_add(b[1]),
        a[2].wrapping_add(b[2]),
    ]
}

/// Angles above 0x10000 come down by whole turns.
fn wrap_turns(v: i32) -> i32 {
    let mut v = v;
    while v > 0x10000 {
        v -= 0x10000;
    }
    v
}

/// PointLoop, ScaleLoop and AngleLoop (`ints`): variable 0 holds the value
/// and, at +0xc, the record it started from. The first tick zeroes the
/// value and remembers the record; a due record adds to the value (angles
/// then wrap).
fn point_loop(cx: &mut Ctx, ints: bool) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let o = cx.var(0)?;
    if cx.get_u32(o + 0xc)? == 0 {
        cx.set_u32(o + 0xc, cx.rec)?;
        put_ivec3(cx, o, [0; 3])?;
    }
    if !cx.due()? {
        return Ok(());
    }
    if ints {
        let d = [cx.rec_i32(4)?, cx.rec_i32(8)?, cx.rec_i32(12)?];
        let v = add_ivec3(cx.get_ivec3(o)?, d);
        put_ivec3(cx, o, v.map(wrap_turns))
    } else {
        let v = add3(cx.get_vec3(o)?, cx.rec_vec3()?);
        put_vec3(cx, o, v)
    }
}

/// Takes the remembered first record back out of the value.
fn point_loop_reset(cx: &mut Ctx, ints: bool) -> Result<(), Error> {
    let o = cx.var(0)?;
    let first = cx.get_u32(o + 0xc)? as usize;
    if first == 0 {
        return Err(Error::new("reset before the first tick"));
    }
    let w = "first record";
    if ints {
        let a = cx.get_ivec3(o)?;
        let mut d = [0i32; 3];
        for (k, x) in d.iter_mut().enumerate() {
            *x = i32_at(cx.body, first + 4 + 4 * k, w)?;
        }
        put_ivec3(
            cx,
            o,
            [
                a[0].wrapping_sub(d[0]),
                a[1].wrapping_sub(d[1]),
                a[2].wrapping_sub(d[2]),
            ],
        )
    } else {
        let a = cx.get_vec3(o)?;
        let mut d = [0f32; 3];
        for (k, x) in d.iter_mut().enumerate() {
            *x = f32_at(cx.body, first + 4 + 4 * k, w)?;
        }
        put_vec3(cx, o, [a[0] - d[0], a[1] - d[1], a[2] - d[2]])
    }
}

/// KeMatSN: selects variable 0 as the S matrix and writes there, at +0x40,
/// the rotation by how far the angles in variable 1 moved back since the
/// last tick (kept at +0x80).
fn ke_mat_sn(cx: &mut Ctx) -> Result<(), Error> {
    let (o, a) = (cx.var(0)?, cx.var(1)?);
    *cx.s_matrix = Some((cx.part_id, o as i32));
    let old = cx.get_ivec3(o + 0x80)?;
    let new = cx.get_ivec3(a)?;
    put_ivec3(cx, o + 0x80, new)?;
    let mut m = math::rot_xyz([
        old[0].wrapping_sub(new[0]),
        old[1].wrapping_sub(new[1]),
        old[2].wrapping_sub(new[2]),
    ]);
    m[3] = [0.0, 0.0, 0.0, 1.0];
    cx.write_mat(o + 0x40, &m)
}

/// Rows 0..2 xyz times the scale, translation xyz set, w kept.
fn scale_rows_place(m: &mut Mat4, scale: [f32; 3], pos: [f32; 3]) {
    for (row, s) in m.iter_mut().zip(scale) {
        row[0] *= s;
        row[1] *= s;
        row[2] *= s;
    }
    m[3][0] = pos[0];
    m[3][1] = pos[1];
    m[3][2] = pos[2];
}

fn matrix_rot(cx: &mut Ctx, rot: fn([i32; 3]) -> Mat4) -> Result<(), Error> {
    let (p, a, s) = (cx.var(0)?, cx.var(1)?, cx.var(2)?);
    let mut m = rot(cx.get_ivec3(a)?);
    scale_rows_place(&mut m, cx.get_vec3(s)?, cx.get_vec3(p)?);
    cx.part.local = m;
    Ok(())
}

fn matrix_scl(cx: &mut Ctx) -> Result<(), Error> {
    let (p, s) = (cx.var(0)?, cx.var(1)?);
    let s = cx.get_vec3(s)?;
    let p = cx.get_vec3(p)?;
    let mut m = math::IDENTITY;
    m[0][0] = s[0];
    m[1][1] = s[1];
    m[2][2] = s[2];
    m[3][0] = p[0];
    m[3][1] = p[1];
    m[3][2] = p[2];
    cx.part.local = m;
    Ok(())
}

/// Camera-aligned rotation (inverse view), scaled and placed.
fn matrix_no_rot(cx: &mut Ctx) -> Result<(), Error> {
    let (p, s) = (cx.var(0)?, cx.var(2)?);
    let mut m = math::rigid_inverse(&cx.frames.view);
    scale_rows_place(&mut m, cx.get_vec3(s)?, cx.get_vec3(p)?);
    cx.part.local = m;
    Ok(())
}

fn parent(cx: &Ctx) -> Result<Mat4, Error> {
    cx.parent_local
        .ok_or_else(|| Error::new("part has no parent; left unchanged"))
}

/// Position carried through the parent's local matrix.
fn par_matrix(cx: &mut Ctx) -> Result<(), Error> {
    let pm = parent(cx)?;
    cx.part.local[3] = math::apply(&pm, &cx.part.local[3]);
    Ok(())
}

/// Position and rotation carried through the parent (its scale dropped).
fn par_mat_r(cx: &mut Ctx) -> Result<(), Error> {
    let pm = parent(cx)?;
    let s: Mat4 = [
        math::normalize3(&pm[0]),
        math::normalize3(&pm[1]),
        math::normalize3(&pm[2]),
        [0.0; 4],
    ];
    let t = math::apply(&pm, &cx.part.local[3]);
    cx.part.local = math::mul(&s, &cx.part.local);
    cx.part.local[3] = t;
    Ok(())
}

/// Rows 0..2 of the local matrix times the effect scale.
fn scaled_rows(cx: &Ctx) -> Mat4 {
    let l = &cx.part.local;
    let s = cx.frames.scale;
    [
        math::scale4(&l[0], s[0]),
        math::scale4(&l[1], s[1]),
        math::scale4(&l[2], s[2]),
        l[3],
    ]
}

/// Billboard: local rotation kept facing the camera, position through the view.
fn draw_matrix_front(cx: &mut Ctx) {
    let mut d = scaled_rows(cx);
    d[3] = math::apply(&cx.frames.world_view, &cx.part.local[3]);
    cx.part.draw = math::mul(&cx.frames.proj, &d);
}

/// Billboard about the effect's up axis.
fn draw_matrix_wood(cx: &mut Ctx) {
    let d = scaled_rows(cx);
    let mut d = math::mul(&cx.frames.billboard_y_proj, &d);
    d[3] = math::apply(&cx.frames.world_view_proj, &cx.part.local[3]);
    cx.part.draw = d;
}

fn add_xyz(v: &mut Vec4, d: [f32; 3]) {
    v[0] += d[0];
    v[1] += d[1];
    v[2] += d[2];
}

/// Depth-corrected draw matrix into variable 0: the local matrix scaled per
/// row by the record, offset in a space the record's mode picks.
fn z_correct(cx: &mut Ctx) -> Result<(), Error> {
    let out = cx.var(0)?;
    let off = cx.rec_vec3()?;
    let sc = [cx.rec_f32(0x10)?, cx.rec_f32(0x14)?, cx.rec_f32(0x18)?];
    let mode = cx.rec_u8(0x1c)?;
    let f = cx.frames;
    let l = cx.part.local;
    let mut m = [
        math::scale4(&l[0], sc[0]),
        math::scale4(&l[1], sc[1]),
        math::scale4(&l[2], sc[2]),
        l[3],
    ];
    match mode {
        0 => {
            add_xyz(&mut m[3], off);
            m = math::mul(&f.world_view, &m);
        }
        1 => {
            m = math::mul(&f.world_view, &m);
            add_xyz(&mut m[3], off);
        }
        2 => {
            m = math::mul(&f.world, &m);
            add_xyz(
                &mut m[3],
                [
                    off[0] * f.scale[0],
                    off[1] * f.scale[1],
                    off[2] * f.scale[2],
                ],
            );
            m = math::mul(&f.view, &m);
        }
        3 => {
            m = math::mul(&f.billboard_y, &m);
            add_xyz(&mut m[3], off);
        }
        _ => {}
    }
    let m = math::mul(&f.proj, &m);
    cx.write_mat(out, &m)
}

/// Shape variant: rows scaled by the effect scale, the position scaled by
/// the record and offset per mode.
fn z_correct_shape(cx: &mut Ctx) -> Result<(), Error> {
    let out = cx.var(0)?;
    let off = cx.rec_vec3()?;
    let sc = [cx.rec_f32(0x10)?, cx.rec_f32(0x14)?, cx.rec_f32(0x18)?];
    let mode = cx.rec_u8(0x1c)?;
    let f = cx.frames;
    let mut m = scaled_rows(cx);
    let l3 = cx.part.local[3];
    let mut t = [l3[0] * sc[0], l3[1] * sc[1], l3[2] * sc[2], l3[3]];
    m[3] = match mode {
        0 => {
            add_xyz(&mut t, off);
            math::apply(&f.world_view, &t)
        }
        1 => {
            let mut r = math::apply(&f.world_view, &t);
            add_xyz(&mut r, off);
            r
        }
        2 => {
            let mut r = math::apply(&f.world, &t);
            add_xyz(
                &mut r,
                [
                    off[0] * f.scale[0],
                    off[1] * f.scale[1],
                    off[2] * f.scale[2],
                ],
            );
            math::apply(&f.view, &r)
        }
        // The game leaves this row unset here.
        _ => [0.0; 4],
    };
    let m = math::mul(&f.proj, &m);
    cx.write_mat(out, &m)
}
