use lycoris_assets::{
    camera::{FacingGate, FrustumPlanes, SphereFrustumClass, facing_coefficient, facing_gate},
    skin::MatrixRows,
};
use std::io;

#[derive(Debug, Clone, Copy, Default)]
pub struct LiveWorlds<'a> {
    matrices: &'a [Option<lycoris_assets::transform::NodeMatrices>],
}

impl<'a> LiveWorlds<'a> {
    #[must_use]
    pub fn new(matrices: &'a [Option<lycoris_assets::transform::NodeMatrices>]) -> Self {
        Self { matrices }
    }

    #[must_use]
    pub fn world(&self, node: &crate::map_scene::RuntimeVisibilityNode) -> Option<MatrixRows> {
        usize::try_from(node.node_index)
            .ok()
            .and_then(|index| self.matrices.get(index))
            .and_then(Option::as_ref)
            .map(|entry| entry.world)
            .or(node.world)
    }

    /// How many nodes this slice actually answers for, for a report.
    #[must_use]
    pub fn len(&self) -> usize {
        self.matrices.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.matrices.is_empty()
    }
}

/// One map node the facing gate can reject, as the scene build resolved it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FacingObject {
    pub flags: u16,

    pub world: MatrixRows,

    pub parent_world: Option<MatrixRows>,
}

impl FacingObject {
    #[must_use]
    pub fn tested_world(&self) -> &MatrixRows {
        match self.parent_world.as_ref() {
            Some(parent) if self.flags & lycoris_formats::ssf::OBJECT_FACING_USES_PARENT != 0 => {
                parent
            }
            _ => &self.world,
        }
    }

    #[must_use]
    pub fn gated(&self) -> bool {
        self.flags & lycoris_formats::ssf::OBJECT_FACING_GATE != 0
    }
}

pub fn facing_rejects(inverse_view: &MatrixRows, object: &FacingObject) -> io::Result<bool> {
    if !object.gated() {
        return Ok(false);
    }
    let coefficient = facing_coefficient(inverse_view, object.tested_world())?;
    // The rejection half alone. [`facing_fade`] is the bit-11 arm on the other
    // side of the same `bc1t`, and asking for it here would make one call
    // answer two questions; the two share `facing_coefficient` and cost the
    // same either way.
    Ok(matches!(
        facing_gate(coefficient, false, 0.)?,
        FacingGate::Rejected
    ))
}

pub const FACING_FADE_RANGE: f32 = 0.25;

pub fn facing_fade(inverse_view: &MatrixRows, object: &FacingObject) -> io::Result<Option<f32>> {
    if !object.gated() || object.flags & lycoris_formats::ssf::OBJECT_FACING_FADE == 0 {
        return Ok(None);
    }
    let coefficient = facing_coefficient(inverse_view, object.tested_world())?;
    match facing_gate(coefficient, true, FACING_FADE_RANGE)? {
        FacingGate::Rejected => Ok(None),
        FacingGate::Continue { fade } => Ok(fade),
    }
}

/// One tree's facing fades: `(node, alpha)` in node order, beside the nodes
/// whose coefficient the arithmetic refused.
pub type FacingFades = (Vec<(u32, f32)>, Vec<(u32, String)>);

#[must_use]
pub fn facing_faded_nodes(
    inverse_view: &MatrixRows,
    nodes: &[crate::map_scene::RuntimeVisibilityNode],
    live: LiveWorlds<'_>,
) -> FacingFades {
    let mut faded = Vec::new();
    let mut refused = Vec::new();
    for node in nodes {
        if node.object_flags
            & (lycoris_formats::ssf::OBJECT_FACING_GATE | lycoris_formats::ssf::OBJECT_FACING_FADE)
            != lycoris_formats::ssf::OBJECT_FACING_GATE | lycoris_formats::ssf::OBJECT_FACING_FADE
        {
            continue;
        }
        let Some(world) = live.world(node) else {
            continue;
        };
        let parent_world = node.parent.and_then(|parent| {
            nodes
                .iter()
                .find(|entry| entry.node_index == parent)
                .and_then(|entry| live.world(entry))
        });
        let object = FacingObject {
            flags: node.object_flags,
            world,
            parent_world,
        };
        match facing_fade(inverse_view, &object) {
            Ok(Some(alpha)) => faded.push((node.node_index, alpha)),
            Ok(None) => {}
            Err(error) => refused.push((node.node_index, error.to_string())),
        }
    }
    (faded, refused)
}

#[must_use]
pub fn facing_culled_nodes(
    inverse_view: &MatrixRows,
    nodes: &[crate::map_scene::RuntimeVisibilityNode],
    live: LiveWorlds<'_>,
) -> (Vec<u32>, Vec<(u32, String)>) {
    let mut culled = Vec::new();
    let mut refused = Vec::new();
    for node in nodes {
        if node.object_flags & lycoris_formats::ssf::OBJECT_FACING_GATE == 0 {
            continue;
        }
        let Some(world) = live.world(node) else {
            continue;
        };

        let parent_world = node.parent.and_then(|parent| {
            nodes
                .iter()
                .find(|entry| entry.node_index == parent)
                .and_then(|entry| live.world(entry))
        });
        let object = FacingObject {
            flags: node.object_flags,
            world,
            parent_world,
        };
        match facing_rejects(inverse_view, &object) {
            Ok(true) => culled.push(node.node_index),
            Ok(false) => {}
            Err(error) => refused.push((node.node_index, error.to_string())),
        }
    }
    (culled, refused)
}

#[must_use]
pub fn world_sphere(world: &MatrixRows, local: ([f32; 3], f32)) -> Option<([f32; 3], f32)> {
    let (centre, radius) = local;
    let transformed: [f32; 3] = std::array::from_fn(|row| {
        world[row][0] * centre[0]
            + world[row][1] * centre[1]
            + world[row][2] * centre[2]
            + world[row][3]
    });
    let scale = (0..3)
        .map(|row| {
            (world[row][0] * world[row][0]
                + world[row][1] * world[row][1]
                + world[row][2] * world[row][2])
                .sqrt()
        })
        .fold(0.0f32, f32::max);
    let scaled = radius * scale;
    (transformed.iter().all(|value| value.is_finite()) && scaled.is_finite() && scaled >= 0.0)
        .then_some((transformed, scaled))
}

#[must_use]
pub fn sphere_culled_nodes(
    planes: &FrustumPlanes,
    nodes: &[crate::map_scene::RuntimeVisibilityNode],
    live: LiveWorlds<'_>,
) -> (Vec<u32>, Vec<(u32, String)>) {
    let mut culled = Vec::new();
    let mut refused = Vec::new();
    for node in nodes {
        if node.object_flags & 0x49 != 0 {
            continue;
        }

        if node.object_flags & 0x400 != 0 {
            continue;
        }
        let (Some(world), Some(local)) = (live.world(node), node.local_sphere) else {
            continue;
        };
        let Some((centre, radius)) = world_sphere(&world, local) else {
            refused.push((
                node.node_index,
                "GetWorldSphere 0x0021E7F0 produced a nonfinite world sphere".to_owned(),
            ));
            continue;
        };
        match planes.classify_sphere(centre, radius) {
            Ok(SphereFrustumClass::Outside) => culled.push(node.node_index),
            Ok(_) => {}
            Err(error) => refused.push((node.node_index, error.to_string())),
        }
    }
    (culled, refused)
}

#[must_use]
pub fn culled_nodes(
    inverse_view: &MatrixRows,
    planes: &FrustumPlanes,
    nodes: &[crate::map_scene::RuntimeVisibilityNode],
    live: LiveWorlds<'_>,
) -> (Vec<u32>, Vec<(u32, String)>) {
    let (mut culled, mut refused) = facing_culled_nodes(inverse_view, nodes, live);
    let (sphere, sphere_refused) = sphere_culled_nodes(planes, nodes, live);
    culled.extend(sphere);
    culled.sort_unstable();
    culled.dedup();
    refused.extend(sphere_refused);
    (culled, refused)
}

/// CLodGroup::Run USA 1E6A30..1E6BC8 selection. The group position is taken
/// to view space; its depth `z` gives the ratio `640 / z` (8.0 when
/// `z <= 1`). The first level whose `min <= ratio < max` shows; level 0
/// shows when none matches.
#[must_use]
pub fn lod_level(view: &MatrixRows, group_world: &MatrixRows, levels: &[(f32, f32)]) -> usize {
    let row = view[2];
    let depth = ((row[0] * group_world[0][3] + row[1] * group_world[1][3])
        + row[2] * group_world[2][3])
        + row[3];
    let ratio = if depth <= 1.0 { 8.0 } else { 640.0 / depth };
    levels
        .iter()
        .position(|&(min, max)| min <= ratio && !(max <= ratio))
        .unwrap_or(0)
}

/// Members of every unselected LOD level. Without a camera Run returns
/// before selecting, so every member keeps SetLodMember's hidden bit.
#[must_use]
pub fn lod_hidden_nodes(
    view: Option<&MatrixRows>,
    groups: &[crate::map_scene::LodGroup],
    nodes: &[crate::map_scene::RuntimeVisibilityNode],
    live: LiveWorlds<'_>,
) -> Vec<u32> {
    let mut hidden = Vec::new();
    for group in groups {
        let selected = view.and_then(|view| {
            let world = nodes
                .iter()
                .find(|node| node.node_index == group.node_index)
                .and_then(|node| live.world(node))?;
            let ranges: Vec<_> = group.levels.iter().map(|l| (l.min, l.max)).collect();
            Some(lod_level(view, &world, &ranges))
        });
        for (index, level) in group.levels.iter().enumerate() {
            if Some(index) != selected {
                hidden.extend_from_slice(&level.nodes);
            }
        }
    }
    hidden
}

#[cfg(test)]
#[path = "../tests/unit/object_cull/tests.rs"]
mod tests;
