//! Particle deflectors. Matrices use the particle convention (translation
//! in row 3). The previous pose belongs to the node, independent of how
//! many particles or connected-trail substeps touched it this Run.
use super::{Matrix, Vector, math};
use crate::{camera_runtime::r5900 as fp, vu0 as vector};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    Sphere { radius: f32 },
    Plane { half_width: f32, half_depth: f32 },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Deflector {
    #[serde(default)]
    pub wave: Option<WaveLink>,
    pub node: usize,
    pub shape: Shape,
    pub friction: f32,
    pub restitution: f32,
    pub world: Matrix,
    previous: Option<Matrix>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveLink {
    pub mesh: crate::animation_colour::ColourObjectId,
    pub node: usize,
    pub world: Matrix,
    pub normal: bool,
    pub strength: f32,
    pub origin: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Impact {
    pub emitter: usize,
    pub mesh: crate::animation_colour::ColourObjectId,
    pub point: [f32; 2],
    pub force: [f32; 3],
}

#[derive(Clone, Copy)]
enum Surface {
    Sphere {
        radius: f32,
        squared: f32,
    },
    Plane {
        normal: [f32; 3],
        previous: Option<([f32; 3], [f32; 3])>,
        inverse: Matrix,
        half_width: f32,
        half_depth: f32,
    },
}

pub(super) struct Contact {
    wave: Option<WaveLink>,
    surface: Surface,
    centre: [f32; 3],
    velocity: [f32; 3],
    friction: f32,
    gain: f32,
}

fn xyz([x, y, z, _]: Vector) -> [f32; 3] {
    [x, y, z]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let squared = vector::length2(v);
    if squared == 0. {
        return [0.; 3];
    }
    let inverse = vector::rsqrt(1., squared);
    v.map(|value| vector::mul(value, inverse))
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    vector::add(
        vector::add(vector::mul(a[0], b[0]), vector::mul(a[1], b[1])),
        vector::mul(a[2], b[2]),
    )
}

impl Deflector {
    pub fn new(node: usize, shape: Shape, friction: f32, restitution: f32, world: Matrix) -> Self {
        Self {
            node,
            shape,
            friction,
            restitution,
            world,
            previous: None,
            wave: None,
        }
    }

    // Measure sphere and plane motion in world space even for a local pool.
    fn prepare(&mut self, engine: &Matrix, inverse: &Matrix, sync: f32) -> Contact {
        let previous = self.previous.replace(self.world);
        let old = previous.as_ref().unwrap_or(&self.world);
        let gain = fp::add(1., self.restitution);
        let per_second = if sync > 0. {
            fp::mul(fp::mul(60., fp::div(1., sync)), gain)
        } else {
            0.
        };
        let velocity =
            std::array::from_fn(|i| fp::mul(per_second, fp::sub(self.world[3][i], old[3][i])));
        let centre = xyz(math::transform(self.world[3], inverse));
        let surface = match self.shape {
            Shape::Sphere { radius } => Surface::Sphere {
                radius,
                squared: fp::mul(radius, radius),
            },
            Shape::Plane {
                half_width,
                half_depth,
            } => {
                let mut basis = *inverse;
                for axis in &mut basis[..3] {
                    let normalized = unit(xyz(*axis));
                    axis[..3].copy_from_slice(&normalized);
                }
                let normal = |matrix: &Matrix| {
                    let [x, y, z] = unit(xyz(matrix[1]));
                    xyz(math::rotate([-x, -y, -z, 0.], &basis))
                };
                let plane_inverse = math::inverse(&self.world);
                Surface::Plane {
                    normal: normal(&self.world),
                    previous: previous
                        .map(|matrix| (xyz(math::transform(matrix[3], inverse)), normal(&matrix))),
                    inverse: engine.map(|row| math::transform(row, &plane_inverse)),
                    half_width,
                    half_depth,
                }
            }
        };
        Contact {
            wave: self.wave.map(|mut wave| {
                let inv = math::inverse(&wave.world);
                wave.world = engine.map(|row| math::transform(row, &inv));
                wave
            }),
            surface,
            centre,
            velocity,
            friction: self.friction,
            gain,
        }
    }
}

pub(super) fn prepare(deflectors: &mut [Deflector], engine: &Matrix, sync: f32) -> Vec<Contact> {
    if deflectors.is_empty() {
        return Vec::new();
    }
    let inverse = math::inverse(engine);
    deflectors
        .iter_mut()
        .map(|d| d.prepare(engine, &inverse, sync))
        .collect()
}

impl Contact {
    fn hit(&self, before: [f32; 3], point: [f32; 3]) -> Option<([f32; 3], [f32; 3])> {
        let from = vector::sub3(before, self.centre);
        let to = vector::sub3(point, self.centre);
        match self.surface {
            Surface::Sphere { radius, squared } => {
                // Test the endpoint, then project the midpoint onto the sphere.
                if vector::length2(to) > squared {
                    return None;
                }
                let normal = unit(std::array::from_fn(|i| {
                    vector::mul(0.5, vector::add(from[i], to[i]))
                }));
                Some((
                    std::array::from_fn(|i| vector::madd(self.centre[i], normal[i], radius)),
                    normal,
                ))
            }
            Surface::Plane {
                normal,
                previous,
                inverse,
                half_width,
                half_depth,
            } => {
                let distance = dot(to, normal);
                if distance > 0. {
                    return None;
                }
                if dot(from, normal) < -1.
                    && previous.is_none_or(|(c, n)| dot(vector::sub3(before, c), n) < -1.)
                {
                    return None;
                }
                let projected =
                    std::array::from_fn(|i| vector::msub(point[i], normal[i], distance));
                let [x, _, z] = projected;
                let local = math::transform([x, projected[1], z, 1.], &inverse);
                if local[0].abs() > half_width || local[2].abs() > half_depth {
                    return None;
                }
                Some((projected, normal))
            }
        }
    }
}

// Pass the projected position to each deflector. Keep the incoming velocity
// until the last successful correction is known.
pub(super) fn apply(
    contacts: &[Contact],
    previous: Vector,
    position: &mut Vector,
    velocity: &mut Vector,
    emitter: usize,
    random: &mut super::random::ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    impacts: &mut Vec<Impact>,
) -> bool {
    let mut correction = None;
    for contact in contacts {
        let Some((point, normal)) = contact.hit(xyz(previous), xyz(*position)) else {
            continue;
        };
        position[..3].copy_from_slice(&point);
        if let Some(link) = contact.wave {
            // The plane callback draws before the wave checks grid bounds.
            let y = velocity[1];
            let force = if link.normal {
                let mut sample = || {
                    fp::mul(
                        link.strength,
                        fp::mul(0.01, fp::mul(y, random.table_float())),
                    )
                };
                let z = sample();
                [sample(), 0., z]
            } else {
                [fp::mul(y, link.strength), 0., 0.]
            };
            let local = math::transform(*position, &link.world);
            impacts.push(Impact {
                emitter,
                mesh: link.mesh,
                point: [
                    fp::sub(local[0], link.origin[0]),
                    fp::sub(local[2], link.origin[1]),
                ],
                force,
            });
        }
        let incoming = dot(xyz(*velocity).map(|v| -v), normal);
        let surface = dot(contact.velocity, normal);
        let speed = vector::mul(vector::add(incoming, surface), contact.gain);
        let impulse = normal.map(|v| vector::mul(v, speed));
        correction = Some(std::array::from_fn::<_, 3, _>(|i| {
            vector::madd(
                impulse[i],
                vector::add(velocity[i], impulse[i]),
                -contact.friction,
            )
        }));
    }
    if let Some(delta) = correction {
        for (lane, d) in velocity.iter_mut().zip(delta) {
            *lane = vector::add(*lane, d);
        }
    }
    correction.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_linked_normal_wave_hit_draws_two_samples_in_z_x_order() {
        let mut d = Deflector::new(
            1,
            Shape::Plane {
                half_width: 1.,
                half_depth: 1.,
            },
            0.,
            0.,
            math::IDENTITY,
        );
        d.wave = Some(WaveLink {
            mesh: crate::animation_colour::ColourObjectId {
                tree_offset: 0,
                node: 0,
            },
            node: 0,
            world: math::IDENTITY,
            normal: true,
            strength: 1.,
            origin: [0.; 2],
        });
        let contacts = prepare(&mut [d], &math::IDENTITY, 1.);
        let mut rng = crate::particles::random::ParticleRandom::new(5, 17);
        let mut hits = Vec::new();
        for x in [2., 0.] {
            apply(
                &contacts,
                [x, -2., 0., 1.],
                &mut [x, 1., 0., 1.],
                &mut [0., 1., 0., 0.],
                0,
                &mut rng,
                &mut hits,
            );
        }
        assert_eq!(hits.len(), 1);
        assert_eq!(rng.take_counts().knuth, 2);
        let mut expected = crate::rng::EngineRandom::from_seed(17);
        assert_eq!(hits[0].force[2], fp::mul(0.01, expected.draw_float()));
        assert_eq!(hits[0].force[0], fp::mul(0.01, expected.draw_float()));
    }
}
