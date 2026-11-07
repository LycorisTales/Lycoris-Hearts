//! CLensFlare's load-time state: the FSS 0x1E definitions and the random
//! streak layouts `CFlare::MakeFlare` 1D9F30 draws while CreateTree builds
//! each element (23D6DC). Everything per-frame is the renderer's.
use crate::{
    animation_colour::ColourObjectId,
    camera_runtime::r5900::{add, mul, sub},
    rng::EngineRandom,
};
use lycoris_formats::{
    chain,
    lens_flare::{self, FlareShape, LensFlare, MAX_FLARE_RAYS, Shape},
    ssf,
};
use std::{io, sync::Arc};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// One streak's 17-float record (`CFlare+0x44`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlareStreak {
    /// Record `+0`: the accepted random angle less half the ray fan.
    pub angle: f32,
    /// Record `+4 + 4k`.
    pub lengths: [f32; MAX_FLARE_RAYS as usize],
    /// Record `+0x24 + 4k`.
    pub widths: [f32; MAX_FLARE_RAYS as usize],
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlareLayout {
    pub streaks: Vec<FlareStreak>,
    /// `CFlare+0x40`: the largest length or width, Render's cull radius.
    pub extent: f32,
}

/// `CFlare::MakeFlare` 1D9F30. Each streak draws a random angle until it is
/// at least the current gap (pi/2 to start) from every earlier streak's
/// stored angle; ten rejections in a row halve the gap. Then one draw each
/// picks the base length and width, and two per ray jitter them.
pub fn make_flare(shape: &FlareShape, random: &mut EngineRandom) -> FlareLayout {
    let pi = f32::from_bits(0x4049_0fdb);
    let two_pi = f32::from_bits(0x40c9_0fdb);
    let mut gap = f32::from_bits(0x3fc9_0fdb);
    let mut layout = FlareLayout {
        streaks: Vec::new(),
        extent: 0.0,
    };
    let rays = usize::try_from(shape.rays.max(0)).unwrap_or(0);
    for _ in 0..shape.streaks.max(0) {
        let angle = 'search: loop {
            for _ in 0..10 {
                let angle = mul(pi, mul(2.0, random.draw_float()));
                let clear = layout.streaks.iter().all(|earlier| {
                    let mut difference = sub(earlier.angle, angle);
                    // 1D9FF4: only the upper wrap is folded.
                    if !(difference <= pi) {
                        difference = sub(difference, two_pi);
                    }
                    !(difference.abs() < gap)
                });
                if clear {
                    break 'search angle;
                }
            }
            gap = mul(gap, 0.5);
        };
        let fan = mul(0.5, mul(shape.step, shape.rays as f32));
        let length = add(
            shape.length[0],
            mul(sub(shape.length[1], shape.length[0]), random.draw_float()),
        );
        let width = add(
            shape.width[0],
            mul(sub(shape.width[1], shape.width[0]), random.draw_float()),
        );
        let mut streak = FlareStreak {
            angle: sub(angle, fan),
            lengths: [0.0; MAX_FLARE_RAYS as usize],
            widths: [0.0; MAX_FLARE_RAYS as usize],
        };
        for ray in 0..rays {
            streak.lengths[ray] = add(length, mul(shape.length_jitter, random.draw_float()));
            streak.widths[ray] = add(width, mul(shape.width_jitter, random.draw_float()));
            if !(streak.lengths[ray] <= layout.extent) {
                layout.extent = streak.lengths[ray];
            }
            if !(streak.widths[ray] <= layout.extent) {
                layout.extent = streak.widths[ray];
            }
        }
        layout.streaks.push(streak);
    }
    layout
}

/// One FSS 0x1E node.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LensFlareOwner {
    pub id: ColourObjectId,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub definition: Arc<LensFlare>,
}

/// Every lens flare node of a package, in FSS segment and node order: the
/// order CreateTree builds them, and so the order their MakeFlare draws run.
pub fn owners_from_package(package: &[u8]) -> io::Result<Vec<LensFlareOwner>> {
    let segments = chain::segments(package, 65_536)?;
    let mut owners = Vec::new();
    for tree_segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(tree_segment, 65_536, 65_536)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            if node.node_type() != lens_flare::NODE_LENS_FLARE {
                continue;
            }
            let Some(target) = node.referenced_segment(&segments)? else {
                continue;
            };
            // CreateTree (23D318..23D748) reads the element records straight
            // from the loaded package, so a record that runs past its own
            // segment continues into the bytes after it; a ReMiX tree has
            // one. Records past the package's end, or an element type no
            // layout exists for, name nothing to build: that node gets no
            // flare and the rest of the tree still loads.
            let payload = segments
                .get(target)
                .and_then(|segment| package.get(segment.offset.checked_add(16)?..))
                .ok_or_else(|| invalid("lens flare segment outside package"))?;
            let Ok(definition) = lens_flare::parse(payload) else {
                continue;
            };
            owners.push(LensFlareOwner {
                id: ColourObjectId {
                    tree_offset: tree_segment.offset,
                    node: index,
                },
                definition: Arc::new(definition),
            });
        }
    }
    Ok(owners)
}

/// A built CLensFlare: its definition and, per element, the streak layout
/// MakeFlare drew (`None` for the ghosts, which draw nothing at load).
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LensFlarePresentation {
    pub id: ColourObjectId,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub definition: Arc<LensFlare>,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub streaks: Arc<[Option<FlareLayout>]>,
}

impl LensFlarePresentation {
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(self.id.tree_offset as u32);
        word(self.id.node as u32);
        for layout in self.streaks.iter().flatten() {
            word(layout.extent.to_bits());
            for streak in &layout.streaks {
                word(streak.angle.to_bits());
                for value in streak.lengths.iter().chain(&streak.widths) {
                    word(value.to_bits());
                }
            }
        }
    }
}

/// Build every owner's elements in order, drawing each CFlare's layout.
pub fn create(
    owners: &[LensFlareOwner],
    random: &mut EngineRandom,
) -> Arc<[LensFlarePresentation]> {
    owners
        .iter()
        .map(|owner| LensFlarePresentation {
            id: owner.id,
            definition: Arc::clone(&owner.definition),
            streaks: owner
                .definition
                .elements
                .iter()
                .map(|element| match &element.shape {
                    Shape::Flare(shape) => Some(make_flare(shape, random)),
                    _ => None,
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/lens_flare/tests.rs"]
mod tests;
