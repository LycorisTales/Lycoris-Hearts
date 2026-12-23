//! ANB motion data: the interpolated motion type (type 0).
//!
//! All offsets in the file are relative to the motion header, which follows 0x90 reserved bytes.

use crate::{Reader, bad};
use std::io;

pub const RESERVED: usize = 0x90;

#[derive(Clone, Copy, Debug, Default)]
pub struct MotionHeader {
    pub kind: i32,
    /// 0 normal, 1 ignore scale.
    pub sub_type: i32,
    pub extra_offset: i32,
    pub extra_size: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameData {
    pub start: f32,
    pub end: f32,
    pub fps: f32,
    pub ret: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct InitialPose {
    pub bone: u16,
    /// 0-2 scale, 3-5 rotation, 6-8 translation.
    pub channel: u16,
    pub value: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct FCurve {
    pub joint: u16,
    pub channel: u8,
    /// Out-of-range behaviour before the first key: 0 hold, 1 linear, 2 repeat, 3 zero.
    pub pre: u8,
    pub post: u8,
    pub key_count: u8,
    pub key_start: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// 0 constant, 1 linear, 2 hermite.
    pub kind: u8,
    /// Index into the key time table.
    pub time: u16,
    pub value: u16,
    pub tangent_in: u16,
    pub tangent_out: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Constraint {
    pub kind: u8,
    pub active: u8,
    pub joint: u16,
    pub source: u16,
    /// Limiter index for types 12/13, second source joint for type 5.
    pub limiter: u16,
    pub activation_count: u16,
    pub activation_start: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct ConstraintActivation {
    pub time: f32,
    pub active: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Limiter {
    pub flags: u32,
    pub damping_width: f32,
    pub damping_strength: f32,
    pub min: [f32; 4],
    pub max: [f32; 4],
}

impl Limiter {
    /// 0 rotation, 1 sphere, 2 box.
    pub fn kind(&self) -> u32 {
        self.flags & 7
    }
    pub fn global(&self) -> bool {
        self.flags & 8 != 0
    }
    /// Axis enables in the order x min, x max, y min, y max, z min, z max.
    pub fn enabled(&self, i: usize) -> bool {
        self.flags >> (4 + i) & 1 != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Expression {
    pub joint: u16,
    pub channel: u16,
    pub reserved: u16,
    pub node: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct ExpressionNode {
    pub op: i8,
    pub world: bool,
    pub joint: u16,
    pub value: f32,
    pub car: u16,
    pub cdr: u16,
}

/// Rest entry of an extra (IK helper) joint; 64 bytes in the file.
#[derive(Clone, Copy, Debug)]
pub struct IkHelper {
    pub index: i16,
    pub sibling: i16,
    pub parent: i16,
    pub child: i16,
    pub reserved: i32,
    pub flags: u32,
    /// Lane 3 is the joint length used by IK.
    pub scale: [f32; 4],
    pub rotation: [f32; 4],
    pub translation: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Joint {
    /// Low 16 bits joint id, then the flag byte at bits 16-23.
    pub raw: u32,
}

impl Joint {
    pub fn id(&self) -> u16 {
        self.raw as u16
    }
    /// 0 none, 1 one-bone IK, 2/3 two-bone IK.
    pub fn ik(&self) -> u32 {
        self.raw >> 16 & 3
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RootPosition {
    pub scale: [f32; 3],
    pub not_unit: i32,
    pub rotation: [f32; 4],
    pub translation: [f32; 4],
    pub fcurve: [i32; 9],
}

#[derive(Clone, Debug)]
pub struct InterpolatedMotion {
    pub header: MotionHeader,
    pub bone_count: u16,
    pub joint_count: u16,
    pub frame_count: i32,
    pub bbox_min: [f32; 4],
    pub bbox_max: [f32; 4],
    pub frame: FrameData,
    pub initial_poses: Vec<InitialPose>,
    pub fcurves_forward: Vec<FCurve>,
    pub fcurves_inverse: Vec<FCurve>,
    pub keys: Vec<Key>,
    pub key_times: Vec<f32>,
    pub key_values: Vec<f32>,
    pub key_tangents: Vec<f32>,
    pub constraints: Vec<Constraint>,
    pub activations: Vec<ConstraintActivation>,
    pub limiters: Vec<Limiter>,
    pub expressions: Vec<Expression>,
    pub expression_nodes: Vec<ExpressionNode>,
    pub ik_helpers: Vec<IkHelper>,
    pub joints: Vec<Joint>,
    pub root_position: RootPosition,
    /// Joint ids consumed in order by joints flagged as external effectors.
    pub external_effectors: Vec<i16>,
}

impl InterpolatedMotion {
    pub fn helper_count(&self) -> usize {
        self.joint_count as usize - self.bone_count as usize
    }
}

pub fn motion_type(motion: &[u8]) -> io::Result<i32> {
    Reader::at(motion, RESERVED)?.i32()
}

pub fn parse(motion: &[u8]) -> io::Result<InterpolatedMotion> {
    let m = motion
        .get(RESERVED..)
        .ok_or_else(|| bad("motion shorter than its reserved area"))?;
    let mut r = Reader::new(m);
    let header = MotionHeader {
        kind: r.i32()?,
        sub_type: r.i32()?,
        extra_offset: r.i32()?,
        extra_size: r.i32()?,
    };
    if header.kind != 0 {
        return Err(bad(format!(
            "motion type {} is not interpolated",
            header.kind
        )));
    }
    let bone_count = r.u16()?;
    let joint_count = r.u16()?;
    if joint_count < bone_count {
        return Err(bad("joint count below bone count"));
    }
    let frame_count = r.i32()?;
    let mut ints = [0i32; 22];
    for v in &mut ints {
        *v = r.i32()?;
    }
    let [
        ik_off,
        joint_off,
        key_time_count,
        pose_off,
        pose_count,
        root_off,
        fwd_off,
        fwd_count,
        inv_off,
        inv_count,
        key_off,
        time_off,
        value_off,
        tangent_off,
        con_off,
        con_count,
        act_off,
        lim_off,
        expr_off,
        expr_count,
        node_off,
        node_count,
    ] = ints;
    let bbox_min = r.vec4()?;
    let bbox_max = r.vec4()?;
    let frame = FrameData {
        start: r.f32()?,
        end: r.f32()?,
        fps: r.f32()?,
        ret: r.f32()?,
    };
    let ext_off = r.i32()?;

    let at = |off: i32| -> io::Result<Reader<'_>> {
        if off < 0 {
            return Err(bad("negative offset"));
        }
        Reader::at(m, off as usize)
    };
    let count =
        |n: i32| -> io::Result<usize> { usize::try_from(n).map_err(|_| bad("negative count")) };

    let mut r = at(pose_off)?;
    let mut initial_poses = Vec::new();
    for _ in 0..count(pose_count)? {
        initial_poses.push(InitialPose {
            bone: r.u16()?,
            channel: r.u16()?,
            value: r.f32()?,
        });
    }

    let read_curves = |off: i32, n: i32| -> io::Result<Vec<FCurve>> {
        let mut r = at(off)?;
        let mut v = Vec::new();
        for _ in 0..count(n)? {
            let joint = r.u16()?;
            let c = r.u8()?;
            let key_count = r.u8()?;
            let key_start = r.u16()?;
            v.push(FCurve {
                joint,
                channel: c & 15,
                pre: c >> 4 & 3,
                post: c >> 6,
                key_count,
                key_start,
            });
        }
        Ok(v)
    };
    let fcurves_forward = read_curves(fwd_off, fwd_count)?;
    let fcurves_inverse = read_curves(inv_off, inv_count)?;

    let key_count = fcurves_forward
        .iter()
        .chain(&fcurves_inverse)
        .map(|c| c.key_start as usize + c.key_count as usize)
        .max()
        .unwrap_or(0);
    let mut r = at(key_off)?;
    let mut keys = Vec::with_capacity(key_count);
    for _ in 0..key_count {
        let tt = r.u16()?;
        keys.push(Key {
            kind: (tt & 3) as u8,
            time: tt >> 2,
            value: r.u16()?,
            tangent_in: r.u16()?,
            tangent_out: r.u16()?,
        });
    }
    let floats = |off: i32, n: usize| -> io::Result<Vec<f32>> {
        let mut r = at(off)?;
        (0..n).map(|_| r.f32()).collect()
    };
    let key_times = floats(time_off, count(key_time_count)?)?;
    let span = |from: i32, to: i32, used: usize| {
        if to > from {
            ((to - from) / 4) as usize
        } else {
            used
        }
    };
    let used_values = keys.iter().map(|k| k.value as usize + 1).max().unwrap_or(0);
    let used_tangents = keys
        .iter()
        .filter(|k| k.kind != 0)
        .map(|k| k.tangent_in.max(k.tangent_out) as usize + 1)
        .max()
        .unwrap_or(0);
    let n_values = span(value_off, tangent_off, used_values).max(used_values);
    let n_tangents = span(tangent_off, con_off, used_tangents);
    let key_values = floats(value_off, n_values)?;
    let key_tangents = floats(tangent_off, n_tangents)?;
    if keys.iter().any(|k| k.time as usize >= key_times.len()) {
        return Err(bad("key time index out of range"));
    }

    let mut r = at(con_off)?;
    let mut constraints = Vec::new();
    for _ in 0..count(con_count)? {
        constraints.push(Constraint {
            kind: r.u8()?,
            active: r.u8()?,
            joint: r.u16()?,
            source: r.u16()?,
            limiter: r.u16()?,
            activation_count: r.u16()?,
            activation_start: r.u16()?,
        });
    }
    let n_act = constraints
        .iter()
        .filter(|c| c.activation_count > 0)
        .map(|c| c.activation_start as usize + c.activation_count as usize)
        .max()
        .unwrap_or(0);
    let mut r = at(act_off)?;
    let mut activations = Vec::with_capacity(n_act);
    for _ in 0..n_act {
        activations.push(ConstraintActivation {
            time: r.f32()?,
            active: r.i32()?,
        });
    }
    let n_lim = constraints
        .iter()
        .filter(|c| c.kind == 12 || c.kind == 13)
        .map(|c| c.limiter as usize + 1)
        .max()
        .unwrap_or(0);
    let mut r = at(lim_off)?;
    let mut limiters = Vec::with_capacity(n_lim);
    for _ in 0..n_lim {
        let flags = r.u32()?;
        r.u32()?;
        limiters.push(Limiter {
            flags,
            damping_width: r.f32()?,
            damping_strength: r.f32()?,
            min: r.vec4()?,
            max: r.vec4()?,
        });
    }

    let mut r = at(expr_off)?;
    let mut expressions = Vec::new();
    for _ in 0..count(expr_count)? {
        expressions.push(Expression {
            joint: r.u16()?,
            channel: r.u16()?,
            reserved: r.u16()?,
            node: r.u16()?,
        });
    }
    let mut r = at(node_off)?;
    let mut expression_nodes = Vec::new();
    for _ in 0..count(node_count)? {
        let op = r.i8()?;
        let world = r.u8()? & 1 != 0;
        expression_nodes.push(ExpressionNode {
            op,
            world,
            joint: r.u16()?,
            value: r.f32()?,
            car: r.u16()?,
            cdr: r.u16()?,
        });
    }

    let mut r = at(ik_off)?;
    let mut ik_helpers = Vec::new();
    for _ in 0..(joint_count - bone_count) {
        ik_helpers.push(IkHelper {
            index: r.i16()?,
            sibling: r.i16()?,
            parent: r.i16()?,
            child: r.i16()?,
            reserved: r.i32()?,
            flags: r.u32()?,
            scale: r.vec4()?,
            rotation: r.vec4()?,
            translation: r.vec4()?,
        });
    }
    let mut r = at(joint_off)?;
    let mut joints = Vec::new();
    for _ in 0..joint_count {
        joints.push(Joint { raw: r.u32()? });
    }

    let mut r = at(root_off)?;
    let scale = [r.f32()?, r.f32()?, r.f32()?];
    let not_unit = r.i32()?;
    let rotation = r.vec4()?;
    let translation = r.vec4()?;
    let mut fcurve = [0i32; 9];
    for v in &mut fcurve {
        *v = r.i32()?;
    }
    let root_position = RootPosition {
        scale,
        not_unit,
        rotation,
        translation,
        fcurve,
    };

    let n_ext = joints.iter().filter(|j| j.raw & 0x80_0000 != 0).count();
    let mut external_effectors = Vec::with_capacity(n_ext);
    if n_ext > 0 {
        let mut r = at(ext_off)?;
        for _ in 0..n_ext {
            external_effectors.push(r.i16()?);
        }
    }

    Ok(InterpolatedMotion {
        header,
        bone_count,
        joint_count,
        frame_count,
        bbox_min,
        bbox_max,
        frame,
        initial_poses,
        fcurves_forward,
        fcurves_inverse,
        keys,
        key_times,
        key_values,
        key_tangents,
        constraints,
        activations,
        limiters,
        expressions,
        expression_nodes,
        ik_helpers,
        joints,
        root_position,
        external_effectors,
    })
}
