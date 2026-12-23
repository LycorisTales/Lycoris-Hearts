//! MSET motion sets: a BAR of per-slot ANB archives.

use crate::bar;
use std::io;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// Index in the MSET BAR (motion id * 4 + variant).
    pub slot: usize,
    /// The ANB's motion member (with its 0x90 reserved bytes), if the slot is not empty.
    pub motion: Option<Vec<u8>>,
    /// The ANB's trigger member, if any.
    pub triggers: Option<Vec<u8>>,
}

pub fn entries(mset: &[u8]) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for (slot, e) in bar::entries(mset)?.into_iter().enumerate() {
        let mut motion = None;
        let mut triggers = None;
        if e.size > 0 {
            let anb = e.data(mset)?;
            if bar::is_bar(anb) {
                for m in bar::entries(anb)? {
                    match m.kind {
                        9 if motion.is_none() => motion = Some(m.data(anb)?.to_vec()),
                        16 if triggers.is_none() => triggers = Some(m.data(anb)?.to_vec()),
                        _ => {}
                    }
                }
            }
        }
        out.push(Entry {
            name: e.name,
            slot,
            motion,
            triggers,
        });
    }
    Ok(out)
}
