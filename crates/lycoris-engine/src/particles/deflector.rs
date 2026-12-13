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
    pub node: usize,
    pub shape: Shape,
    pub friction: f32,
    pub restitution: f32,
    pub world: Matrix,
    previous: Option<Matrix>,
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
) {
    let mut correction = None;
    for contact in contacts {
        let Some((point, normal)) = contact.hit(xyz(previous), xyz(*position)) else {
            continue;
        };
        position[..3].copy_from_slice(&point);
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
}
