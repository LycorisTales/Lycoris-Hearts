//! Particle acceleration providers run in the receiving engine's space.
use super::{Matrix, Vector, math, random::ParticleRandom};
use crate::camera_runtime::r5900::{add, mul, sub};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Wind {
    pub node: usize,
    pub world: Matrix,
    pub base: Vector,
    pub range: Vector,
    pub radius: Option<f32>,
}

pub(super) struct Prepared {
    origin: Vector,
    axis: Vector,
    base: Vector,
    range: Vector,
    radius: Option<f32>,
}

fn dot(a: Vector, b: Vector) -> f32 {
    add(add(mul(a[0], b[0]), mul(a[1], b[1])), mul(a[2], b[2]))
}

pub(super) fn prepare(sources: &[Wind], engine: &Matrix) -> Vec<Prepared> {
    if sources.is_empty() {
        return Vec::new();
    }
    let inverse = math::inverse(engine);
    sources
        .iter()
        .map(|w| {
            let transform = |v| math::rotate(math::rotate(v, &w.world), &inverse);
            let base = transform(w.base);
            let len = dot(base, base).sqrt();
            let axis = if len > 0. {
                base.map(|v| v / len)
            } else {
                [0.; 4]
            };
            Prepared {
                origin: math::transform(w.world[3], &inverse),
                axis,
                base,
                range: transform(w.range),
                radius: w.radius,
            }
        })
        .collect()
}

impl Prepared {
    pub(super) fn sample(&self, point: Vector, random: &mut ParticleRandom<impl Sized>) -> Vector {
        let delta = std::array::from_fn(|i| sub(point[i], self.origin[i]));
        let depth = dot(delta, self.axis);
        if self.radius.is_some() && depth < 0. {
            return [0.; 4];
        }
        // All three components draw before the radial rejection. Both
        // providers add the precomputed positive half-range.
        let mut force = [0.; 4];
        for (i, lane) in force[..3].iter_mut().enumerate() {
            *lane = add(
                mul(0.5, self.range[i]),
                add(self.base[i], mul(self.range[i], random.unit())),
            );
        }
        if let Some(radius) = self.radius {
            let perpendicular = std::array::from_fn(|i| sub(delta[i], mul(self.axis[i], depth)));
            if dot(perpendicular, perpendicular) > mul(radius, radius) {
                return [0.; 4];
            }
        }
        force
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_rear_rejection_precedes_sampling() {
        let src = Wind {
            node: 1,
            world: math::IDENTITY,
            base: [0., 0., 1., 0.],
            range: [0.; 4],
            radius: Some(1.),
        };
        let wind = prepare(&[src], &math::IDENTITY);
        let mut rng = ParticleRandom::new(0, 0);
        assert_eq!(wind[0].sample([0., 0., -1., 1.], &mut rng), [0.; 4]);
        assert_eq!(rng.take_counts().fast, 0);
        assert_eq!(wind[0].sample([2., 0., 1., 1.], &mut rng), [0.; 4]);
        assert_eq!(rng.take_counts().fast, 3);
        assert_eq!(wind[0].sample([0., 0., 1., 1.], &mut rng)[2], 1.);
        assert_eq!(rng.take_counts().fast, 3);
    }
}
