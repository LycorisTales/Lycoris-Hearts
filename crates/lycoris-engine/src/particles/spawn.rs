use super::math::{self, Approximation};
use super::parameters::{
    Acceleration, ColourAcceleration, ColourMode, EmitterParameters, Launch, RangeMode, Volume,
};
use super::pool::DropReason;
use super::random::ParticleRandom;
use super::{Diagnostic, Matrix, MeshVolume, MeshVolumeRecord, Vector};

#[derive(Debug, Clone, Copy)]
pub struct BirthFrame {
    pub emitter: Matrix,
    pub engine_inverse: Matrix,
}

impl Default for BirthFrame {
    fn default() -> Self {
        Self {
            emitter: math::IDENTITY,
            engine_inverse: math::IDENTITY,
        }
    }
}

/// Everything one spawn produces, before it is written into a pool slot.
#[derive(Debug, Clone, Copy, Default)]
pub struct Spawned {
    pub position: Vector,
    pub orbit: Option<super::orbit::Orbit>,
    pub colour: Vector,
    pub velocity: Vector,
    pub acceleration: Vector,
    pub colour_speed: Vector,
    pub colour_accel: Vector,
    /// `(theta, Sx, Sy, _)`, the quad the texture pass advances.
    pub rotation: [f32; 4],
    pub rotation_speed: [f32; 4],
    /// Sprite sub-block `+0x04`.
    pub record: i32,
}

pub fn volume_draws(volume: Volume, extent: Vector) -> (u32, u32) {
    match volume {
        Volume::Point => (0, 0),
        Volume::Box => (3, 3),
        Volume::Sphere { .. } | Volume::SphereSurface { .. } | Volume::Spot => (3, 0),
        Volume::Cylinder { .. } | Volume::CylinderSurface { .. } => {
            if extent[1] == 0.0 {
                (2, 0)
            } else {
                (3, 0)
            }
        }
        // A valid attached mesh draws a shaped radius and both angles from the
        // fast stream, then one record and one vertex from the Knuth stream.
        // `Random(0)` consumes nothing, so a one-record or zero-vertex source
        // can reduce the latter dynamically; this is the shipping/common case
        // budget and `mesh_volume_point` preserves the conditional law.
        Volume::Mesh => (3, 2),
    }
}

/// Static draw cost of one launch mode.
pub fn launch_draws(launch: Launch) -> u32 {
    match launch {
        Launch::Constant | Launch::Normal => 0,
        Launch::ConstantWithRange | Launch::Spot | Launch::AllDirection => 3,
        Launch::PositionBased | Launch::Tangent => 1,
        Launch::PositionBasedXz => 2,
    }
}

/// Static draw cost of one acceleration mode.
pub fn acceleration_draws(mode: Acceleration) -> u32 {
    match mode {
        Acceleration::Constant | Acceleration::Increase => 0,
        Acceleration::ConstantWithRange => 3,
    }
}

/// Static draw cost of one colour block (`+0x483` or `+0x484`).
pub fn colour_draws(mode: ColourMode) -> u32 {
    match mode {
        ColourMode::Constant | ColourMode::PositionBased => 0,
        ColourMode::ConstantWithRange => 4,
    }
}

/// Static draw cost of a scalar `Set…`/`Set…WithRange` pair (rotation and
/// rotation speed), and of an XY scale pair.
pub fn scalar_draws(mode: RangeMode) -> u32 {
    match mode {
        RangeMode::Constant => 0,
        RangeMode::WithRange | RangeMode::XyConnected => 1,
    }
}

pub fn scale_draws(mode: RangeMode) -> u32 {
    match mode {
        RangeMode::Constant => 0,
        RangeMode::WithRange => 2,
        RangeMode::XyConnected => 1,
    }
}

/// Total `FastRandom` draws one spawn of this emitter consumes, assuming the
/// slot is claimed. A spawn that loses the slot consumes only the volume's.
pub fn spawn_fast_draws(parameters: &EmitterParameters) -> u32 {
    let (fast, _) = volume_draws(parameters.volume, parameters.extent);
    fast + colour_draws(parameters.colour_mode)
        + launch_draws(parameters.launch)
        + acceleration_draws(parameters.acceleration)
        + if parameters.angle_radius_enabled {
            parameters
                .orbit
                .iter()
                .zip(super::orbit::LANES)
                .map(|(parameter, lanes)| if parameter.ranged { lanes as u32 } else { 0 })
                .sum()
        } else {
            0
        }
        + colour_draws(parameters.colour_speed_mode)
        + scalar_draws(parameters.rotation_mode)
        + scale_draws(parameters.scale_mode)
        + scalar_draws(parameters.rotation_speed_mode)
        + scale_draws(parameters.scale_speed_mode)
}

/// Total Knuth draws one spawn consumes, assuming the slot is claimed.
pub fn spawn_knuth_draws(parameters: &EmitterParameters) -> u32 {
    let (_, knuth) = volume_draws(parameters.volume, parameters.extent);
    knuth + u32::from(parameters.record[1] != 0)
}

fn axis(vector: Vector, index: usize) -> f32 {
    vector.get(index).copied().unwrap_or(0.0)
}

fn volume_point(
    parameters: &EmitterParameters,
    mesh: Option<&MeshVolume>,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vector> {
    let extent = parameters.extent;
    let k = parameters.falloff;
    if k != 0.0 && !matches!(parameters.volume, Volume::Point) {
        diagnostics.push(Diagnostic::HostApproximation {
            function: Approximation::FastExp,
        });
    }
    Some(match parameters.volume {
        Volume::Point => [0.0; 4],

        Volume::Box => {
            let mut magnitude = [0.0f32; 3];
            for value in magnitude.iter_mut() {
                let unit = random.unit();
                *value = math::shaped(unit, k);
            }
            let mut out = [0.0f32; 4];
            let mut sign = [0.0f32; 3];
            for value in sign.iter_mut() {
                *value = random.sign();
            }
            for lane in 0..3 {
                out[lane] = magnitude[lane] * sign[lane] * axis(extent, lane);
            }
            out
        }

        Volume::Sphere { .. } | Volume::SphereSurface { .. } => {
            let surface = matches!(parameters.volume, Volume::SphereSurface { .. });
            let unit = random.unit();

            let f = if surface {
                super::random::with_range(1.0, k, unit)
            } else {
                math::shaped(unit, k)
            };
            let theta = 2.0 * math::PI * random.unit();
            let phi = math::PI * random.unit();
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            if extent[1] == 0.0 {
                [
                    f * extent[0] * cos_theta,
                    0.0,
                    f * extent[2] * sin_theta,
                    0.0,
                ]
            } else {
                let [cos_phi, sin_phi] = math::fast_sincos(phi);
                [
                    f * extent[0] * cos_theta * sin_phi,
                    f * extent[1] * cos_phi,
                    f * extent[2] * sin_theta * sin_phi,
                    0.0,
                ]
            }
        }

        Volume::Spot => {
            diagnostics.push(Diagnostic::HostApproximation {
                function: Approximation::FastTan,
            });
            let height = extent[2] * random.unit();
            let theta = 2.0 * math::PI * random.unit();
            let shape = math::shaped(random.unit(), k);
            let radius = height * (0.5 * extent[0] * shape).tan();
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            [radius * cos_theta, height, radius * sin_theta, 0.0]
        }

        Volume::Cylinder { .. } | Volume::CylinderSurface { .. } => {
            let surface = matches!(parameters.volume, Volume::CylinderSurface { .. });
            let unit = random.unit();
            let f = if surface {
                super::random::with_range(1.0, k, unit)
            } else {
                math::shaped(unit, k)
            };
            let theta = 2.0 * math::PI * random.unit();

            let y = if extent[1] == 0.0 {
                0.0
            } else {
                2.0 * (extent[1] * random.unit()) - extent[1]
            };
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            [cos_theta * f * extent[0], y, sin_theta * f * extent[2], 0.0]
        }
        Volume::Mesh => return mesh_volume_point(parameters, mesh, random, diagnostics),
    })
}

fn mesh_volume_point(
    parameters: &EmitterParameters,
    mesh: Option<&MeshVolume>,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vector> {
    let Some(mesh) = mesh else {
        diagnostics.push(Diagnostic::MeshVolumeUnsupported);
        return None;
    };
    let count = u32::try_from(mesh.records.len()).ok()?;
    if count == 0 {
        return None;
    }
    let record = usize::try_from(random.knuth_modulo(count.saturating_sub(1))).ok()?;
    let MeshVolumeRecord {
        positions, normals, ..
    } = mesh.records.get(record)?;
    if positions.is_empty() || positions.len() != normals.len() {
        return None;
    }
    let vertices = u32::try_from(positions.len()).ok()?;
    let vertex = usize::try_from(random.knuth_modulo(vertices)).ok()?;
    let position = *positions.get(vertex)?;
    let normal = *normals.get(vertex)?;

    let radius = math::shaped(random.unit(), parameters.falloff);
    let azimuth = 2.0 * math::PI * random.unit();
    let polar = math::PI * random.unit();
    let [cos_azimuth, sin_azimuth] = math::fast_sincos(azimuth);
    let extent = parameters.extent;
    let offset = if extent[1] == 0.0 {
        [
            cos_azimuth * radius * extent[0],
            0.0,
            sin_azimuth * radius * extent[2],
        ]
    } else {
        let [cos_polar, sin_polar] = math::fast_sincos(polar);
        [
            sin_polar * cos_azimuth * radius * extent[0],
            cos_polar * radius * extent[1],
            sin_polar * sin_azimuth * radius * extent[2],
        ]
    };
    let push = parameters.mesh_normal_push;
    Some([
        position[0] + normal[0] * push + offset[0],
        position[1] + normal[1] * push + offset[1],
        position[2] + normal[2] * push + offset[2],
        0.0,
    ])
}

/// Step 4: the launch velocity, in emitter-local space, from the **local**
/// spawn point (`sp+0x390`, not the world copy at `sp+0x440`).
fn launch_velocity(
    parameters: &EmitterParameters,
    local: Vector,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vector {
    let base = parameters.launch_base;
    let range = parameters.launch_range;
    let scalars = parameters.launch_scalars;
    match parameters.launch {
        Launch::Constant => [base[0], base[1], base[2], 0.0],

        Launch::ConstantWithRange => {
            let mut out = [0.0f32; 4];
            for lane in 0..3 {
                out[lane] = random.ranged(base[lane], range[lane]);
            }
            out
        }

        Launch::Spot => {
            let yaw = random.ranged(0.0, base[0]);
            let pitch = random.ranged(0.0, base[2]);
            let speed = random.ranged(base[1], base[3]);
            let [cos_yaw, sin_yaw] = math::fast_sincos(yaw);
            let [cos_pitch, sin_pitch] = math::fast_sincos(pitch);
            [
                speed * sin_yaw,
                speed * cos_yaw * cos_pitch,
                speed * sin_pitch,
                0.0,
            ]
        }

        Launch::AllDirection => {
            let theta = 2.0 * math::PI * random.unit();
            let phi = math::PI * random.unit() - math::HALF_PI;
            let speed = random.ranged(scalars[0], scalars[1]);
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            let [cos_phi, sin_phi] = math::fast_sincos(phi);
            [
                speed * cos_theta * cos_phi,
                speed * sin_phi,
                speed * sin_theta * cos_phi,
                0.0,
            ]
        }

        Launch::PositionBased => {
            let speed = random.ranged(scalars[0], scalars[1]);
            let distance = (local[0] * local[0] + local[1] * local[1] + local[2] * local[2]).sqrt();
            if distance == 0.0 {
                return [0.0; 4];
            }
            let scale = speed * (1.0 / distance + math::HUNDREDTH * distance * scalars[2]);
            [local[0] * scale, local[1] * scale, local[2] * scale, 0.0]
        }

        Launch::Tangent => {
            let speed = random.ranged(scalars[0], scalars[1]);
            let n = math::normalize3(local);
            [-n[2] * speed, n[1], n[0] * speed, 0.0]
        }

        Launch::Normal => {
            diagnostics.push(Diagnostic::LaunchNormalUnported);
            [0.0; 4]
        }

        Launch::PositionBasedXz => {
            let speed = random.ranged(scalars[0], scalars[1]);
            let distance = (local[0] * local[0] + local[1] * local[1] + local[2] * local[2]).sqrt();
            let y = random.ranged(base[1], range[1]);
            if distance == 0.0 {
                return [0.0, y, 0.0, 0.0];
            }
            let scale = speed * (1.0 / distance + math::HUNDREDTH * distance * scalars[2]);
            [local[0] * scale, y, local[2] * scale, 0.0]
        }
    }
}

fn colour_block(
    mode: ColourMode,
    base: Vector,
    range: Vector,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vector {
    match mode {
        ColourMode::Constant => base,

        ColourMode::ConstantWithRange => {
            let mut out = [0.0f32; 4];
            for lane in 0..4 {
                out[lane] = random.ranged(base[lane], range[lane]);
            }
            out
        }

        ColourMode::PositionBased => {
            diagnostics.push(Diagnostic::PositionBasedColourUnported);
            base
        }
    }
}

fn scalar_pair(
    mode: RangeMode,
    values: [f32; 2],
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
) -> f32 {
    match mode {
        RangeMode::Constant => values[0],
        RangeMode::WithRange | RangeMode::XyConnected => random.ranged(values[0], values[1]),
    }
}

fn scale_pair(
    mode: RangeMode,
    values: [f32; 2],
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
) -> [f32; 2] {
    match mode {
        RangeMode::Constant => [values[0], values[0]],

        RangeMode::WithRange => {
            let x = random.ranged(values[0], values[1]);
            let y = random.ranged(values[0], values[1]);
            [x, y]
        }

        RangeMode::XyConnected => {
            let shared = random.ranged(values[0], values[1]);
            [shared, shared]
        }
    }
}

/// The outcome of one iteration of `Emit`'s spawn loop.
pub enum SpawnOutcome {
    /// The volume produced no point; nothing was claimed.
    Abandoned(DropReason),
    /// The volume was drawn and the slot claim must now be attempted.
    Ready { local: Vector, world: Vector },
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Overrides {
    pub position: Option<Vector>,

    pub velocity: Option<Vector>,

    pub acceleration: Option<Vector>,

    pub colour: Option<Vector>,
}

const COLOUR_INHERIT_SCALE: f32 = f32::from_bits(0x3b80_8081);

const ALPHA_INHERIT_SCALE: f32 = f32::from_bits(0x3c00_0000);

pub fn begin(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> SpawnOutcome {
    begin_with(
        parameters,
        frame,
        &Overrides::default(),
        random,
        diagnostics,
    )
}

/// [`begin`] with `Emit`'s position override.
pub fn begin_with(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    overrides: &Overrides,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> SpawnOutcome {
    begin_with_mesh(parameters, frame, overrides, None, random, diagnostics)
}

pub fn begin_with_mesh(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    overrides: &Overrides,
    mesh: Option<&MeshVolume>,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> SpawnOutcome {
    let Some(local) = volume_point(parameters, mesh, random, diagnostics) else {
        return SpawnOutcome::Abandoned(DropReason::VolumeUnavailable);
    };
    let point = [local[0], local[1], local[2], 1.0];

    let placed = match overrides.position {
        Some(offset) => {
            let rotated = math::rotate(point, &frame.emitter);
            [
                rotated[0] + offset[0],
                rotated[1] + offset[1],
                rotated[2] + offset[2],
                1.0,
            ]
        }
        None => math::transform(point, &frame.emitter),
    };
    let world = math::transform(placed, &frame.engine_inverse);
    SpawnOutcome::Ready { local, world }
}

/// Steps 3 onward, run only when the slot was claimed.
pub fn finish(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    local: Vector,
    world: Vector,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Spawned {
    finish_with(
        parameters,
        frame,
        local,
        world,
        &Overrides::default(),
        random,
        diagnostics,
    )
}

/// [`finish`] with `Emit`'s velocity, acceleration and colour overrides.
#[allow(clippy::too_many_arguments)]
pub fn finish_with(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    local: Vector,
    world: Vector,
    overrides: &Overrides,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Spawned {
    let mut colour = colour_block(
        parameters.colour_mode,
        parameters.colour,
        parameters.colour_range,
        random,
        diagnostics,
    );

    if let Some(tint) = overrides.colour {
        for lane in 0..4 {
            let scale = if lane == 3 {
                ALPHA_INHERIT_SCALE
            } else {
                COLOUR_INHERIT_SCALE
            };
            colour[lane] = colour[lane] * tint[lane] * scale;
        }
    }

    let mut local_velocity = launch_velocity(parameters, local, random, diagnostics);

    if let Some(offset) = overrides.velocity {
        for lane in 0..3 {
            local_velocity[lane] += offset[lane];
        }
    }

    let mut local_acceleration = match parameters.acceleration {
        Acceleration::Constant => {
            let base = parameters.accel_base;
            [base[0], base[1], base[2], 0.0]
        }
        Acceleration::ConstantWithRange => {
            let mut out = [0.0f32; 4];
            for (lane, value) in out.iter_mut().take(3).enumerate() {
                *value = random.ranged(parameters.accel_base[lane], parameters.accel_range[lane]);
            }
            out
        }

        Acceleration::Increase => {
            let k = parameters.accel_increase;
            [
                local_velocity[0] * k,
                local_velocity[1] * k,
                local_velocity[2] * k,
                0.0,
            ]
        }
    };

    if let Some(offset) = overrides.acceleration {
        for lane in 0..3 {
            local_acceleration[lane] += offset[lane];
        }
    }

    let orbit = if parameters.angle_radius_enabled {
        match super::orbit::Orbit::birth(parameters, random) {
            Ok(orbit) => Some(orbit),
            Err(_) => {
                diagnostics.push(Diagnostic::InvalidAngleRadius);
                None
            }
        }
    } else {
        None
    };
    let mut position = world;
    if matches!(
        parameters.volume,
        Volume::Sphere {
            rotation_based: true
        } | Volume::SphereSurface {
            rotation_based: true
        } | Volume::Cylinder {
            rotation_based: true
        } | Volume::CylinderSurface {
            rotation_based: true
        }
    ) && let Some(orbit) = orbit
    {
        for lane in 0..3 {
            position[lane] += orbit.previous[lane];
        }
    }

    let colour_speed = colour_block(
        parameters.colour_speed_mode,
        parameters.colour_speed,
        parameters.colour_speed_range,
        random,
        diagnostics,
    );
    // USA Emit1FD3A0..1FD40C: mode1 multiplies the already sampled initial
    // colour speed by the authored coefficient in each lane, without RNG.
    // Its scalar mul.s truncates toward zero (native Map404 alpha C35D2F19).
    let colour_accel = match parameters.colour_accel_mode {
        ColourAcceleration::Constant => parameters.colour_accel,
        ColourAcceleration::RelativeToInitialSpeed => std::array::from_fn(|lane| {
            crate::camera_runtime::r5900::mul(colour_speed[lane], parameters.colour_accel[lane])
        }),
        ColourAcceleration::ConstructorDefault => [0.0; 4],
    };

    let [record_base, record_span, record_step] = parameters.record;
    let record = if record_span == 0 {
        i32::from(record_base)
    } else {
        let draw = random.knuth_modulo(u32::from(record_span) + 1);
        i32::from(record_base).wrapping_add((i64::from(record_step) * i64::from(draw)) as i32)
    };
    // 11..16: the texture parameter pairs, in the engine's order.
    let theta = scalar_pair(parameters.rotation_mode, parameters.rotation, random);
    let scale = scale_pair(parameters.scale_mode, parameters.scale, random);
    let theta_speed = scalar_pair(
        parameters.rotation_speed_mode,
        parameters.rotation_speed,
        random,
    );
    let scale_speed = scale_pair(parameters.scale_speed_mode, parameters.scale_speed, random);
    if parameters.renderer == 5 {
        diagnostics.push(Diagnostic::FilterRendererUnported);
    }
    let basis = math::IDENTITY;
    let _ = basis;
    Spawned {
        position,
        orbit,
        colour,
        velocity: math::rotate(
            math::rotate(local_velocity, &frame.emitter),
            &frame.engine_inverse,
        ),
        acceleration: math::rotate(
            math::rotate(local_acceleration, &frame.emitter),
            &frame.engine_inverse,
        ),
        colour_speed,
        colour_accel,
        rotation: [theta, scale[0], scale[1], 0.0],
        rotation_speed: [theta_speed, scale_speed[0], scale_speed[1], 0.0],
        record,
    }
}
