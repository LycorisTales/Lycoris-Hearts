//! Particle emission and the orbit rotation procedure.
use super::{Vector, parameters::EmitterParameters, random::ParticleRandom};

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Parameter {
    pub ranged: bool,
    pub base: Vector,
    pub range: Vector,
}

/// Angle, radius, angular speed, radial speed, angular acceleration, radial
/// acceleration, in the birth/RNG order. Angles are already radians.
pub const LANES: [usize; 6] = [2, 3, 2, 3, 2, 3];

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Orbit {
    pub values: [Vector; 6],
    pub previous: Vector,
}

impl Orbit {
    pub fn birth(
        parameters: &EmitterParameters,
        random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    ) -> std::io::Result<Self> {
        Self::birth_with_offsets(parameters, random, &[[0.; 4]; 6])
    }

    pub(super) fn birth_with_offsets(
        parameters: &EmitterParameters,
        random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
        offsets: &[Vector; 6],
    ) -> std::io::Result<Self> {
        let mut orbit = Self::default();
        for (index, parameter) in parameters.orbit.iter().enumerate() {
            for lane in 0..LANES[index] {
                orbit.values[index][lane] = if parameter.ranged {
                    random.ranged(parameter.base[lane], parameter.range[lane])
                } else {
                    parameter.base[lane]
                };
                if offsets[index][lane] != 0. {
                    orbit.values[index][lane] = crate::camera_runtime::r5900::add(
                        orbit.values[index][lane],
                        offsets[index][lane],
                    );
                }
            }
        }
        orbit.previous = orbit.offset()?;
        Ok(orbit)
    }

    fn offset(&self) -> std::io::Result<Vector> {
        let [cos_a, sin_a] = crate::head_look::precious_sincos(self.values[0][0])?;
        let [cos_b, sin_b] = crate::head_look::precious_sincos(self.values[0][1])?;
        let radius = self.values[1];
        Ok([
            cos_a * (radius[0] * cos_b),
            radius[1] * sin_a,
            cos_a * (radius[2] * sin_b),
            0.0,
        ])
    }

    pub fn advance(&mut self, dt: f32) -> std::io::Result<Vector> {
        for lane in 0..3 {
            self.values[1][lane] += self.values[3][lane] * dt;
            self.values[0][lane] += self.values[2][lane] * dt;
        }
        let next = self.offset()?;
        let delta = std::array::from_fn(|lane| next[lane] - self.previous[lane]);
        self.previous = next;
        for lane in 0..3 {
            self.values[3][lane] += self.values[5][lane] * dt;
            self.values[2][lane] += self.values[4][lane] * dt;
        }
        Ok(delta)
    }
}
