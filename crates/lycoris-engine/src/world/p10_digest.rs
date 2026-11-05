//! Persistent option state can differ while the published pose is identical.
use crate::{
    actors::ActorStore,
    head_look::{CaptureOffset, LookTarget},
};

pub(super) fn digest(actors: &ActorStore, base: String) -> String {
    if actors.iter().next().is_none() {
        return base;
    }
    let mut hash = lycoris_core::digest::Digest::new();
    hash.update(b"lycoris-p10-head-eye-runtime-v1\0");
    hash.update(base.as_bytes());
    let mut word = |value: u32| hash.update(&value.to_le_bytes());
    for actor in actors.iter() {
        word(u32::from(actor.id.index));
        word(actor.id.generation);
        actor.rotate.fold_digest(&mut word);
        let head = &actor.head_look;
        word(u32::from(head.flags));
        for value in head
            .raw
            .into_iter()
            .chain(head.target)
            .chain(head.current)
            .chain(head.offsets)
            .chain(head.origin)
            .chain(head.previous)
            .chain(head.counters)
            .chain([head.duration])
        {
            word(value.to_bits());
        }
        word(u32::from(head.continuous));
        match &head.target_selection {
            None => word(0),
            Some(LookTarget::Vector(value)) => {
                word(1);
                for value in value {
                    word(value.to_bits());
                }
            }
            Some(LookTarget::Character {
                character,
                variant,
                name,
                offset,
            }) => {
                word(2);
                word(u32::from(*character));
                word(u32::from(*variant));
                fold_offset(offset, &mut word);
                fold_name(name, &mut word);
            }
            Some(LookTarget::MapObject { name, offset }) => {
                word(3);
                fold_offset(offset, &mut word);
                fold_name(name, &mut word);
            }
            Some(LookTarget::Camera) => word(4),
        }
        head.eye.fold_digest(&mut word);
        match actor.eye_uv_output {
            Some(output) => {
                word(1);
                for identity in [output.object.tree_offset, output.object.node] {
                    word(identity as u32);
                    word(((identity as u64) >> 32) as u32);
                }
                for value in output.pair {
                    word(value.to_bits());
                }
            }
            None => word(0),
        }
        // AM08 publishes copied local rotations, not a fresh clone IK solve.
        word(actor.head_look_output.joints().len() as u32);
        for joint in actor.head_look_output.joints() {
            word(joint.node);
            for value in joint.rotation {
                word(value.to_bits());
            }
        }
        for value in actor.head_look_output.gaze {
            word(value.to_bits());
        }
    }
    hash.finish_hex()
}

fn fold_offset(offset: &CaptureOffset, word: &mut impl FnMut(u32)) {
    for value in offset.vector {
        word(value.to_bits());
    }
    word(u32::from(offset.local));
}

/// A named capture node; the null name folds nothing, as before names were kept.
fn fold_name(name: &Option<[u8; 16]>, word: &mut impl FnMut(u32)) {
    if let Some(name) = name {
        for chunk in name.chunks_exact(4) {
            word(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/p10_digest/tests.rs"]
mod tests;
