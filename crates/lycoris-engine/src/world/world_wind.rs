use super::{EventAssets, World};
use crate::particles::random::ParticleRandom;
use std::{io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldWind {
    pub node: usize,
    pub magnitude: f32,
    pub randomness: f32,
    /// (0,-1,0) rotated by the node's world matrix, without translation.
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

/// FSS node types that become a circle wind (object type 0x28) and an omni
/// wind (0x29) when the tree is created. Both are appended to the connect
/// dynamics' force-emitter list.
pub const NODE_CIRCLE_WIND: u8 = 0x1b;
pub const NODE_OMNI_WIND: u8 = 0x1c;

/// The authored half of one connect-dynamics force emitter of a model tree.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ForceEmitterParameters {
    /// Payload words 0x0..0xC: magnitude, randomness, radius, falloff.
    Circle {
        magnitude: f32,
        randomness: f32,
        radius: f32,
        falloff: f32,
    },
    /// Payload words 0x0..0x8: magnitude, randomness, radius (negative: the
    /// swirl form).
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
    /// The node name the handler's name search finds it by.
    pub name: [u8; 16],
    pub parameters: ForceEmitterParameters,
}

/// Every circle/omni wind node of a package, in FSS segment and node order:
/// the tree-creation order, and so their order in the force-emitter list.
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

/// A model force emitter's Run state. A circle wind keeps the transposed
/// world matrix, its inverse and the direction turned by it, rebuilt whenever
/// the world matrix was rebuilt. An omni wind copies the world translation
/// every Run.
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
                // The run first makes the matrix, which clears the latch bits
                // whenever it rebuilds the world matrix; the run then rebuilds
                // the transposed matrix, the inverse and the direction. So the
                // derived values follow the current world; the latch only
                // skips recomputing an unchanged one.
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

/// (0,-1,0) turned by the world rotation.
#[must_use]
pub fn wind_direction(world: &[[f32; 4]; 4]) -> [f32; 3] {
    std::array::from_fn(|axis| (world[axis][0] * 0.0 - world[axis][1]) + world[axis][2] * 0.0)
}

/// A circle wind: a falloff force along a latched direction, inside a radius.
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

/// An omni wind: a radial force from a point, or a swirl for a negative radius.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OmniWind {
    pub position: [f32; 3],
    pub magnitude: f32,
    pub randomness: f32,
    pub radius: f32,
    pub exclusion_mask: u32,
}

/// One entry of the force-emitter list, walked oldest first by the connect
/// dynamics for every joint, each emitting its force.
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
                // The horizontal distance against radius².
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
            Self::Omni(wind) => {
                if wind.exclusion_mask & receiver != 0 {
                    return [0.0; 3];
                }
                let mut d: [f32; 3] =
                    std::array::from_fn(|lane| sub(point[lane], wind.position[lane]));
                let mut radius = wind.radius;
                if radius < 0.0 {
                    // The swirl turns (x, z) to (-z, x).
                    radius = -radius;
                    d = [-d[2], d[1], d[0]];
                }
                let radius2 = mul(radius, radius);
                let length2 = add(add(mul(d[0], d[0]), mul(d[1], d[1])), mul(d[2], d[2]));
                // VRSQRT 1/|d| and VDIV radius²/(|d|² + radius²) are VU0
                // macro ops: the truncating VU0 model, not div.s.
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
    /// The force-emitter list for this Run's connect dynamics, in list order:
    /// the emitters are appended as their trees are created, so the map's
    /// world winds and each model's circle and omni winds follow their trees'
    /// creation serials, and within a tree their node order. Each model
    /// emitter runs against its node's world matrix.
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
