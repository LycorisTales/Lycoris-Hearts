use super::{EventAssets, World};
use crate::particles::random::ParticleRandom;
use std::{io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldWind {
    pub node: usize,
    pub magnitude: f32,
    pub randomness: f32,
    /// Run0x001CBDAC rotates cpcV1=(0,-1,0) without translation.
    pub direction: [f32; 3],

    pub exclusion_mask: u32,
}
impl WorldWind {
    pub fn force(&self, receiver: u32, random: &mut ParticleRandom<impl Sized>) -> [f32; 3] {
        if self.exclusion_mask & receiver != 0 {
            return [0.; 3];
        }
        let scale = self.magnitude + self.randomness * random.unit();
        self.direction.map(|axis| axis * scale)
    }
}

/// FSS node type CreateTree turns into a CCdCircleWind (23AA2C → 23DA98,
/// CreateObject 0x28) and a CCdOmniWind (23AA24 → 23DB50, CreateObject
/// 0x29). Both are appended to `CConnectDynamicsManager::m_cdForceEmitter`
/// (0x37A180) with the task manager's Add (23DB30..23DB3C, 23DBE0..23DBEC).
pub const NODE_CIRCLE_WIND: u8 = 0x1b;
pub const NODE_OMNI_WIND: u8 = 0x1c;

/// The authored half of one connect-dynamics force emitter of a model tree.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ForceEmitterParameters {
    /// 23DAFC..23DB24: payload `+0..+0xC` → `+0x270` magnitude, `+0x274`
    /// randomness, `+0x278` radius, `+0x27C` falloff.
    Circle {
        magnitude: f32,
        randomness: f32,
        radius: f32,
        falloff: f32,
    },
    /// 23DBB4..23DBD4: payload `+0..+8` → `+0x220` magnitude, `+0x224`
    /// randomness, `+0x228` radius (negative: the swirl form).
    Omni {
        magnitude: f32,
        randomness: f32,
        radius: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ForceEmitterNode {
    /// The node's index in its FSS tree.
    pub node: usize,
    /// The node name the handler's SearchName finds it by.
    pub name: [u8; 16],
    pub parameters: ForceEmitterParameters,
}

/// Every circle/omni wind node of a package, in FSS segment and node order:
/// the CreateTree order, and so their order in `m_cdForceEmitter`.
pub fn force_emitters_from_package(package: &[u8]) -> io::Result<Vec<ForceEmitterNode>> {
    use lycoris_formats::{chain, ssf};
    let segments = chain::segments(package, 65_536)?;
    let mut out = Vec::new();
    for tree_segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(tree_segment, 65_536, 65_536)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let kind = node.node_type();
            if kind != NODE_CIRCLE_WIND && kind != NODE_OMNI_WIND {
                continue;
            }
            let Some(target) = node.referenced_segment(&segments)? else {
                continue;
            };
            let Some(data) = segments.get(target).map(|segment| segment.payload()) else {
                continue;
            };
            let word = |offset: usize| -> Option<f32> {
                Some(f32::from_le_bytes(
                    data.get(offset..offset + 4)?.try_into().ok()?,
                ))
            };
            let parameters = if kind == NODE_CIRCLE_WIND {
                let (Some(magnitude), Some(randomness), Some(radius), Some(falloff)) =
                    (word(0), word(4), word(8), word(12))
                else {
                    continue;
                };
                ForceEmitterParameters::Circle {
                    magnitude,
                    randomness,
                    radius,
                    falloff,
                }
            } else {
                let (Some(magnitude), Some(randomness), Some(radius)) = (word(0), word(4), word(8))
                else {
                    continue;
                };
                ForceEmitterParameters::Omni {
                    magnitude,
                    randomness,
                    radius,
                }
            };
            let mut name = [0u8; 16];
            if let Some(source) = node.name {
                let length = source
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(source.len())
                    .min(16);
                name[..length].copy_from_slice(&source[..length]);
            }
            out.push(ForceEmitterNode {
                node: index,
                name,
                parameters,
            });
        }
    }
    Ok(out)
}

/// A model force emitter's Run state. CCdCircleWind::Run 1B9890 keeps the
/// transposed world matrix `+0x150`, its inverse `+0x220` and the direction
/// `cpcV1` turned by it `+0x260`, rebuilt whenever MakeMatrix rebuilt the
/// world (it clears `+0x20E` bit 3, 1CEB90..1CEBE4). CCdOmniWind::Run
/// 1B9840 copies the world translation (`+0x9C/+0xAC/+0xBC`) every Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ForceEmitterState {
    pub node: ForceEmitterNode,
    /// Circle: the latched inverse world matrix and direction.
    pub latched: Option<([[f32; 4]; 4], [f32; 3])>,
    /// Omni: the world position of the last Run.
    pub position: [f32; 3],
}

impl ForceEmitterState {
    #[must_use]
    pub fn new(node: ForceEmitterNode) -> Self {
        Self {
            node,
            latched: None,
            position: [0.0; 3],
        }
    }

    /// The emitter's Run against its node's world matrix (row-major, the
    /// translation in column 3), then the resolved force emitter.
    pub fn run(&mut self, world: Option<&[[f32; 4]; 4]>) -> Option<ForceEmitter> {
        match self.node.parameters {
            ForceEmitterParameters::Circle {
                magnitude,
                randomness,
                radius,
                falloff,
            } => {
                // Run 1B9890 first calls MakeMatrix (vtable +0x60), and
                // MakeMatrix 1CEB90..1CEBE4 clears +0x20E bits 3..5 whenever it
                // rebuilds the world matrix; Run then rebuilds +0x150, the
                // inverse (1B993C, CHierarchicalObject::Inverse 1CE6B0) and
                // the direction. So the derived values follow the current
                // world; bit 3 only skips recomputing an unchanged one.
                if let Some(world) = world {
                    self.latched = Some((
                        crate::projector::object_inverse(world),
                        wind_direction(world),
                    ));
                }
                let (inverse, direction) = self.latched?;
                Some(ForceEmitter::Circle(CircleWind {
                    inverse,
                    direction,
                    magnitude,
                    randomness,
                    radius,
                    falloff,
                    exclusion_mask: 0,
                }))
            }
            ForceEmitterParameters::Omni {
                magnitude,
                randomness,
                radius,
            } => {
                if let Some(world) = world {
                    self.position = [world[0][3], world[1][3], world[2][3]];
                }
                Some(ForceEmitter::Omni(OmniWind {
                    position: self.position,
                    magnitude,
                    randomness,
                    radius,
                    exclusion_mask: 0,
                }))
            }
        }
    }
}

/// `cpcV1` (0,-1,0) turned by the world rotation (1B9944..1B9970).
#[must_use]
pub fn wind_direction(world: &[[f32; 4]; 4]) -> [f32; 3] {
    std::array::from_fn(|axis| (world[axis][0] * 0.0 - world[axis][1]) + world[axis][2] * 0.0)
}

/// CCdCircleWind (connectdynamics.cpp).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CircleWind {
    pub inverse: [[f32; 4]; 4],
    pub direction: [f32; 3],
    pub magnitude: f32,
    pub randomness: f32,
    pub radius: f32,
    pub falloff: f32,
    pub exclusion_mask: u32,
}

/// CCdOmniWind (connectdynamics.cpp).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OmniWind {
    pub position: [f32; 3],
    pub magnitude: f32,
    pub randomness: f32,
    pub radius: f32,
    pub exclusion_mask: u32,
}

/// One entry of `m_cdForceEmitter`, walked oldest first by
/// CConnectDynamicsManager::Run (1BBCD4..1BBDC8, the `+8` chain) for every
/// joint, each calling its EmitForce (vtable `+0x84`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ForceEmitter {
    World(WorldWind),
    Circle(CircleWind),
    Omni(OmniWind),
}

impl ForceEmitter {
    pub fn force(
        &self,
        point: [f32; 3],
        receiver: u32,
        random: &mut ParticleRandom<impl Sized>,
    ) -> [f32; 3] {
        use crate::camera_runtime::r5900::{add, div_register, mul, sub};
        match self {
            Self::World(wind) => wind.force(receiver, random),
            // 1BA230..1BA3CC.
            Self::Circle(wind) => {
                if wind.exclusion_mask & receiver != 0 {
                    return [0.0; 3];
                }
                let m = &wind.inverse;
                let local: [f32; 3] = std::array::from_fn(|r| {
                    add(
                        add(
                            add(mul(m[r][0], point[0]), mul(m[r][1], point[1])),
                            mul(m[r][2], point[2]),
                        ),
                        m[r][3],
                    )
                });
                // 1BA298..1BA2C4: the horizontal distance against radius².
                let flat = add(mul(local[0], local[0]), mul(local[2], local[2]));
                if !(flat <= mul(wind.radius, wind.radius)) {
                    return [0.0; 3];
                }
                let full = add(
                    add(mul(local[0], local[0]), mul(local[1], local[1])),
                    mul(local[2], local[2]),
                );
                let falloff = mul(wind.falloff, wind.falloff);
                let total = add(falloff, full);
                let unit = random.unit();
                let ratio = div_register(falloff, total);
                let scale = mul(ratio, add(wind.magnitude, mul(wind.randomness, unit)));
                wind.direction.map(|axis| mul(axis, scale))
            }
            // 1BA0C0..1BA224.
            Self::Omni(wind) => {
                if wind.exclusion_mask & receiver != 0 {
                    return [0.0; 3];
                }
                let mut d: [f32; 3] =
                    std::array::from_fn(|lane| sub(point[lane], wind.position[lane]));
                let mut radius = wind.radius;
                if radius < 0.0 {
                    // 1BA120..1BA130: the swirl turns (x, z) to (-z, x).
                    radius = -radius;
                    d = [-d[2], d[1], d[0]];
                }
                let radius2 = mul(radius, radius);
                let length2 = add(add(mul(d[0], d[0]), mul(d[1], d[1])), mul(d[2], d[2]));
                // 1BA154 VRSQRT 1/|d| and 1BA210 VDIV radius²/(|d|² + radius²)
                // are VU0 macro ops: the truncating VU0 model, not div.s.
                let reciprocal = crate::fall_control::ee::vrsqrt(1.0, length2);
                let denominator = add(length2, radius2);
                let unit = random.unit();
                let strength = add(wind.magnitude, mul(wind.randomness, unit));
                let falloff = crate::fall_control::ee::vdiv(radius2, denominator);
                d.map(|lane| mul(mul(mul(lane, reciprocal), strength), falloff))
            }
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MapWindPack {
    pub map: u32,
    pub winds: Vec<WorldWind>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub animation: Option<Arc<super::map_particles::PreparedAnimation>>,
}
impl MapWindPack {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.winds.capacity() * std::mem::size_of::<WorldWind>()
            + self.animation.as_ref().map_or(0, |animation| {
                animation.retained_bytes() + 2 * std::mem::size_of::<usize>()
            })
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapWindOwner {
    pub observed_map: Option<u32>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub pack: Option<Arc<MapWindPack>>,
    pub winds: Vec<WorldWind>,
    pub locals: Vec<lycoris_formats::ssf::TransformChannels>,
    pub euler: [f32; 3],
}
impl MapWindOwner {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.pack.as_ref().map_or(0, |pack| pack.retained_bytes())
            + self.winds.capacity() * std::mem::size_of::<WorldWind>()
            + self.locals.capacity()
                * std::mem::size_of::<lycoris_formats::ssf::TransformChannels>()
    }
}

impl World {
    /// `m_cdForceEmitter` for this Run's connect dynamics, in list order: the
    /// emitters are appended as their trees are created (CreateTree 23DB30,
    /// 23DBE0, 23DC88), so the map's world winds and each model's circle and
    /// omni winds follow their trees' creation serials, and within a tree
    /// their node order. Each model emitter takes its Run (CCdCircleWind::Run
    /// 1B9890, CCdOmniWind::Run 1B9840) against its node's world matrix.
    pub(super) fn force_emitter_list(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<Vec<ForceEmitter>> {
        let mut groups: Vec<(u64, Vec<ForceEmitter>)> = vec![(
            self.map.object_display.modifier_task,
            self.map_wind
                .winds
                .iter()
                .copied()
                .map(ForceEmitter::World)
                .collect(),
        )];
        let ids: Vec<_> = self
            .actors
            .iter()
            .filter(|actor| {
                actor
                    .waves
                    .as_ref()
                    .is_some_and(|waves| !waves.force_emitters.is_empty())
            })
            .map(|actor| actor.id)
            .collect();
        for id in ids {
            let names: Vec<[u8; 16]> = self
                .actors
                .get(id)
                .and_then(|actor| actor.waves.as_ref())
                .map(|waves| {
                    waves
                        .force_emitters
                        .iter()
                        .map(|state| state.node.name)
                        .collect()
                })
                .unwrap_or_default();
            let mut worlds = Vec::with_capacity(names.len());
            for name in &names {
                worlds.push(self.actor_node_matrix(assets, id, name)?);
            }
            let Some(waves) = self
                .actors
                .get_mut(id)
                .and_then(|actor| actor.waves.as_mut())
            else {
                continue;
            };
            let emitters = waves
                .force_emitters
                .iter_mut()
                .zip(&worlds)
                .filter_map(|(state, world)| state.run(world.as_ref()))
                .collect();
            groups.push((waves.task_serial, emitters));
        }
        groups.sort_by_key(|(serial, _)| *serial);
        Ok(groups
            .into_iter()
            .flat_map(|(_, emitters)| emitters)
            .collect())
    }

    pub(super) fn world_wind_stage(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if self.map.displayed != self.map_wind.observed_map {
            let pack = self
                .map
                .displayed
                .map(|map| assets.map_wind_pack(map))
                .transpose()?
                .flatten();
            self.map_wind = MapWindOwner {
                observed_map: self.map.displayed,
                winds: pack
                    .as_ref()
                    .map_or_else(Vec::new, |pack| pack.winds.clone()),
                pack,
                locals: Vec::new(),
                euler: [0.; 3],
            };
        }
        if let Some(pack) = self.map_wind.pack.as_ref() {
            assets.sample_map_wind_with_root(
                pack,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &mut self.map_wind.locals,
                &mut self.map_wind.euler,
                &mut self.map_wind.winds,
                self.map.root_position_before_animation(),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/world_wind/tests.rs"]
mod tests;
