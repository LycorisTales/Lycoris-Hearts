//! MDLX models: the skeleton of the first submodel.

use crate::{Reader, bad, bar};
use std::io;

const RESERVED: usize = 0x90;

#[derive(Clone, Debug)]
pub struct Bone {
    pub index: u16,
    pub parent: i16,
    pub scale: [f32; 3],
    pub rotation: [f32; 3],
    pub translation: [f32; 3],
    /// Scale lane 3: the bone length the IK solver uses.
    pub scale_w: f32,
    pub rotation_w: f32,
    pub translation_w: f32,
}

/// Bones of the first submodel. Accepts the whole MDLX BAR or the bare model entry (type 4).
pub fn skeleton(mdlx: &[u8]) -> io::Result<Vec<Bone>> {
    let model = if bar::is_bar(mdlx) {
        let e = bar::entries(mdlx)?
            .into_iter()
            .find(|e| e.kind == 4)
            .ok_or_else(|| bad("MDLX has no model entry"))?;
        e.data(mdlx)?
    } else {
        mdlx
    };
    let mut r = Reader::at(model, RESERVED)?;
    let _type = r.i32()?;
    let _unk = r.i32()?;
    let _unk = r.i32()?;
    let _next = r.i32()?;
    let count = r.i16()?;
    let _unk = r.i16()?;
    let bone_offset = r.i32()?;
    if count < 0 || bone_offset <= 0 {
        return Err(bad("first submodel has no bones"));
    }
    let mut r = Reader::at(model, RESERVED + bone_offset as usize)?;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let index = r.u16()?;
        let _sibling = r.i16()?;
        let parent = r.i16()?;
        let _child = r.i16()?;
        r.bytes(8)?;
        let s = r.vec4()?;
        let ro = r.vec4()?;
        let t = r.vec4()?;
        out.push(Bone {
            index,
            parent,
            scale: [s[0], s[1], s[2]],
            rotation: [ro[0], ro[1], ro[2]],
            translation: [t[0], t[1], t[2]],
            scale_w: s[3],
            rotation_w: ro[3],
            translation_w: t[3],
        });
    }
    Ok(out)
}
