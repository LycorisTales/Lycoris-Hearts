use super::math;
use super::parameters::{
    Acceleration, ColourAcceleration, ColourMode, EmitterParameters, Launch, RangeMode, Volume,
};
use super::pool::DropReason;
use super::random::ParticleRandom;
use super::{Diagnostic, Matrix, MeshVolume, MeshVolumeRecord, Vector};
use crate::camera_runtime::r5900 as fp;

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct BirthFrame {
    pub emitter: Matrix,
    pub engine_inverse: Matrix,
    /// The volume-11 polygon object's world matrix, when the emitter has one.
    pub mesh: Option<Matrix>,
}

impl Default for BirthFrame {
    fn default() -> Self {
        Self {
            emitter: math::IDENTITY,
            engine_inverse: math::IDENTITY,
            mesh: None,
        }
    }
}

impl BirthFrame {
    /// The matrix a birth goes through. It starts as the emitter's world
    /// matrix; the volume-11 branch replaces it with the polygon object's,
    /// which then places the point and turns the launch velocity and
    /// acceleration.
    fn emission(&self, parameters: &EmitterParameters) -> Matrix {
        match (parameters.volume, self.mesh) {
            (Volume::Mesh, Some(mesh)) => mesh,
            _ => self.emitter,
        }
    }
}

/// Everything one spawn produces, before it is written into a pool slot.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Spawned {
    pub world_velocity: Vector,
    pub world_acceleration: Vector,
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
        Launch::Constant => 0,
        Launch::ConstantWithRange | Launch::Spot | Launch::AllDirection | Launch::Normal => 3,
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

/// Static draw cost of one colour block's mode.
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

/// Capabilities come from the receiving pool, including for shared emitters.
#[derive(Clone, Copy)]
pub(super) struct PoolClass {
    pub renderer: u8,
    pub motion: bool,
    pub colour: bool,
    pub orbit: bool,
    pub texture: bool,
}
impl PoolClass {
    pub fn of(p: &EmitterParameters) -> Self {
        Self {
            renderer: p.renderer,
            motion: p.kind != 0,
            colour: p.kind >= 2,
            orbit: matches!(p.kind, 3 | 5 | 6),
            texture: p.renderer >= 3 || p.kind == 6,
        }
    }
}

/// Total `FastRandom` draws one spawn of this emitter consumes, assuming the
/// slot is claimed. A spawn that loses the slot consumes only the volume's.
pub fn spawn_fast_draws(parameters: &EmitterParameters) -> u32 {
    let (fast, _) = volume_draws(parameters.volume, parameters.extent);
    let class = PoolClass::of(parameters);
    fast + colour_draws(parameters.colour_mode)
        + if class.motion {
            launch_draws(parameters.launch) + acceleration_draws(parameters.acceleration)
        } else {
            0
        }
        + if class.orbit && parameters.angle_radius_enabled {
            parameters
                .orbit
                .iter()
                .zip(super::orbit::LANES)
                .map(|(parameter, lanes)| if parameter.ranged { lanes as u32 } else { 0 })
                .sum()
        } else {
            0
        }
        + if class.colour {
            colour_draws(parameters.colour_speed_mode)
        } else {
            0
        }
        + if class.texture {
            scalar_draws(parameters.rotation_mode)
                + (if class.renderer == 6 {
                    scalar_draws(parameters.scale_mode)
                        + u32::from(parameters.independent_axis[0].1)
                } else {
                    scale_draws(parameters.scale_mode)
                })
                + u32::from(parameters.renderer == 5 && parameters.filter.size_mode == 1)
                + scalar_draws(parameters.rotation_speed_mode)
                + (if class.renderer == 6 {
                    scalar_draws(parameters.scale_speed_mode)
                        + u32::from(parameters.independent_axis[1].1)
                } else {
                    scale_draws(parameters.scale_speed_mode)
                })
        } else {
            0
        }
}

/// Total Knuth draws one spawn consumes, assuming the slot is claimed.
pub fn spawn_knuth_draws(parameters: &EmitterParameters) -> u32 {
    let (_, knuth) = volume_draws(parameters.volume, parameters.extent);
    knuth + u32::from(PoolClass::of(parameters).texture && parameters.record[1] != 0)
}

fn axis(vector: Vector, index: usize) -> f32 {
    vector.get(index).copied().unwrap_or(0.0)
}

fn volume_point(
    parameters: &EmitterParameters,
    mesh: Option<&MeshVolume>,
    normal: &mut Option<Vector>,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vector> {
    let extent = parameters.extent;
    let k = parameters.falloff;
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
                out[lane] = fp::mul(magnitude[lane] * sign[lane], axis(extent, lane));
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
            let theta = fp::mul(2., fp::mul(math::PI, random.unit()));
            let phi = fp::mul(math::PI, random.unit());
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            if extent[1] == 0.0 {
                [
                    fp::mul(cos_theta, fp::mul(f, extent[0])),
                    0.0,
                    fp::mul(sin_theta, fp::mul(f, extent[2])),
                    0.0,
                ]
            } else {
                let [cos_phi, sin_phi] = math::fast_sincos(phi);
                [
                    fp::mul(sin_phi, fp::mul(cos_theta, fp::mul(f, extent[0]))),
                    fp::mul(cos_phi, fp::mul(f, extent[1])),
                    fp::mul(sin_phi, fp::mul(sin_theta, fp::mul(f, extent[2]))),
                    0.0,
                ]
            }
        }

        Volume::Spot => {
            let height = fp::mul(extent[2], random.unit());
            let theta = fp::mul(2., fp::mul(math::PI, random.unit()));
            let shape = math::shaped(random.unit(), k);
            let radius = fp::mul(
                height,
                math::fast_tan(fp::mul(0.5, fp::mul(extent[0], shape))),
            );
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            [
                fp::mul(radius, cos_theta),
                height,
                fp::mul(radius, sin_theta),
                0.0,
            ]
        }

        Volume::Cylinder { .. } | Volume::CylinderSurface { .. } => {
            let surface = matches!(parameters.volume, Volume::CylinderSurface { .. });
            let unit = random.unit();
            let f = if surface {
                super::random::with_range(1.0, k, unit)
            } else {
                math::shaped(unit, k)
            };
            let theta = fp::mul(2., fp::mul(math::PI, random.unit()));

            let y = if extent[1] == 0.0 {
                0.0
            } else {
                fp::sub(fp::mul(2., fp::mul(extent[1], random.unit())), extent[1])
            };
            let [cos_theta, sin_theta] = math::fast_sincos(theta);
            [
                fp::mul(cos_theta, fp::mul(f, extent[0])),
                y,
                fp::mul(sin_theta, fp::mul(f, extent[2])),
                0.0,
            ]
        }
        Volume::Mesh => return mesh_volume_point(parameters, mesh, normal, random, diagnostics),
    })
}

fn mesh_volume_point(
    parameters: &EmitterParameters,
    mesh: Option<&MeshVolume>,
    sampled_normal: &mut Option<Vector>,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vector> {
    let Some(mesh) = mesh else {
        diagnostics.push(Diagnostic::MeshVolumeUnsupported);
        return None;
    };
    let mut eligible = mesh
        .records
        .iter()
        .filter(|record| !parameters.flagged_mesh_only || record.flags & 4 != 0);
    let count = u32::try_from(if parameters.flagged_mesh_only {
        eligible.clone().count()
    } else {
        mesh.records.len()
    })
    .ok()?;
    if count == 0 {
        return None;
    }
    let record = usize::try_from(random.knuth_modulo(count.saturating_sub(1))).ok()?;
    let MeshVolumeRecord {
        positions, normals, ..
    } = if parameters.flagged_mesh_only {
        eligible.nth(record)?
    } else {
        mesh.records.get(record)?
    };
    if positions.is_empty() || positions.len() != normals.len() {
        return None;
    }
    let vertices = u32::try_from(positions.len()).ok()?;
    let vertex = usize::try_from(random.knuth_modulo(vertices)).ok()?;
    let position = *positions.get(vertex)?;
    let normal = *normals.get(vertex)?;
    // The selected vertex's raw normal is kept for the normal launch after
    // the slot claim; resampling here would change both the selected normal
    // and the shared RNG sequence.
    *sampled_normal = Some([normal[0], normal[1], normal[2], 0.0]);

    let radius = math::shaped(random.unit(), parameters.falloff);
    let azimuth = fp::mul(2., fp::mul(math::PI, random.unit()));
    let polar = fp::mul(math::PI, random.unit());
    let [cos_azimuth, sin_azimuth] = math::fast_sincos(azimuth);
    let extent = parameters.extent;
    let offset = if extent[1] == 0.0 {
        [
            fp::mul(cos_azimuth, fp::mul(radius, extent[0])),
            0.0,
            fp::mul(sin_azimuth, fp::mul(radius, extent[2])),
        ]
    } else {
        let [cos_polar, sin_polar] = math::fast_sincos(polar);
        [
            fp::mul(sin_polar, fp::mul(cos_azimuth, fp::mul(radius, extent[0]))),
            fp::mul(cos_polar, fp::mul(radius, extent[1])),
            fp::mul(sin_polar, fp::mul(sin_azimuth, fp::mul(radius, extent[2]))),
        ]
    };
    let push = parameters.mesh_normal_push;
    Some([
        fp::add(fp::add(offset[0], position[0]), fp::mul(normal[0], push)),
        fp::add(fp::add(offset[1], position[1]), fp::mul(normal[1], push)),
        fp::add(fp::add(offset[2], position[2]), fp::mul(normal[2], push)),
        0.0,
    ])
}

/// Step 4: the launch velocity, in emitter-local space, from the **local**
/// spawn point, not its world copy.
fn launch_velocity(
    parameters: &EmitterParameters,
    local: Vector,
    normal: Option<Vector>,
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
            // The particle record's 0xEC/0xF0/0xF4/0xFC feed this four-scalar
            // setter. Raw 0xF8 is the first Cartesian range component.
            let speed = random.ranged(base[1], range[1]);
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
            // Yaw, pitch, then speed are sampled. Local X uses sin(yaw), Y
            // uses sin(pitch), and Z uses -cos(yaw)*cos(pitch). The transposed
            // look-at basis faces the mesh vertex's sampled normal, before the
            // common emitter/engine frame.
            let yaw = random.ranged(0.0, base[0]);
            let pitch = random.ranged(0.0, base[2]);
            let speed = random.ranged(base[1], range[1]);
            let [cos_yaw, sin_yaw] = math::fast_sincos(yaw);
            let [cos_pitch, sin_pitch] = math::fast_sincos(pitch);
            let Some(normal) = normal else {
                // No combat Normal emitter on the disc uses a nonmesh volume;
                // that combination would read a normal that was never set.
                diagnostics.push(Diagnostic::LaunchNormalUnported);
                return [0.0; 4];
            };
            let Ok(basis) = crate::camera_runtime::look_at_world(
                [0.0; 3],
                [normal[0], normal[1], normal[2]],
                0.0,
            ) else {
                diagnostics.push(Diagnostic::LaunchNormalUnported);
                return [0.0; 4];
            };
            math::rotate(
                [
                    sin_yaw * speed,
                    sin_pitch * speed,
                    (-cos_yaw * cos_pitch) * speed,
                    0.0,
                ],
                &math::transpose(&basis),
            )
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
    local: Vector,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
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
            // Raw emission-local XYZ, before emitter/world/override
            // transforms. Preserve the scalar operand order and 0x3C23D70A
            // multiplier in both RGBA blocks. The initial branch clamps the
            // old colour, then overwrites it; the calculated colour is not
            // clamped.
            use crate::camera_runtime::r5900::{add, mul};
            let xy = add(mul(local[0], local[0]), mul(local[1], local[1]));
            let squared = add(mul(local[2], local[2]), xy);
            let distance = mul(squared.sqrt(), math::HUNDREDTH);
            std::array::from_fn(|lane| add(base[lane], mul(range[lane], distance)))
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

/// The element quad's lane w for a filter sprite (renderer 5).
///
/// The SSF particle record's `+0x1D6` selects the size: 0 stores the base
/// size, 1 one fast draw `base + spread * r - 0.5 * spread`, and anything
/// else stores nothing (`None`).
pub fn filter_sprite_size(
    filter: super::parameters::FilterSprite,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
) -> Option<f32> {
    match filter.size_mode {
        0 => Some(filter.size[0]),
        1 => Some(random.ranged(filter.size[0], filter.size[1])),
        _ => None,
    }
}

fn attenuate_colour(parameters: &EmitterParameters, local: Vector, colour: &mut Vector) {
    let attenuation = parameters.colour_attenuation;
    if !attenuation.enabled() {
        return;
    }
    use crate::camera_runtime::r5900::{add, div, mul, sub};
    // VU squares/sum use only raw local XYZ,
    // followed by scalar distance/(length+distance), or its squared form.
    let squared = (local[0] * local[0] + local[1] * local[1]) + local[2] * local[2];
    let mut rate = if attenuation.source_flags[2] == 0 {
        div(
            attenuation.distance,
            add(squared.sqrt(), attenuation.distance),
        )
    } else {
        let distance_squared = mul(attenuation.distance, attenuation.distance);
        div(distance_squared, add(squared, distance_squared))
    };
    if attenuation.spot_enabled() {
        // Normalize the same local point, select +Y
        // only and clamp the squared cosine ramp. The zero-vector path
        // has zero direction and lies outside the cone; W is not read.
        let direction_y = if squared == 0.0 {
            0.0
        } else {
            // Normalize3 uses reciprocal square root, then mul.s. Preserve
            // that multiplication rather than divide the Y component.
            let scalar_squared = add(
                add(mul(local[0], local[0]), mul(local[1], local[1])),
                mul(local[2], local[2]),
            );
            // The vector normalize's `rsqrt.s` truncates its root and its
            // divide.
            let inverse = crate::fall_control::ee::rsqrt(1.0, scalar_squared);
            mul(local[1], inverse).max(0.0)
        };
        let cone = mul(
            sub(mul(direction_y, direction_y), attenuation.outer_cos_squared),
            attenuation.inverse_cos_squared_span,
        )
        .clamp(0.0, 1.0);
        rate = mul(rate, cone);
    }
    // Only the enabled initial colour lanes are attenuated.
    // It does not attenuate colour speed/acceleration or consume RNG.
    if attenuation.source_flags[0] != 0 {
        for lane in &mut colour[..3] {
            *lane = mul(*lane, rate);
        }
    }
    if attenuation.source_flags[1] != 0 {
        colour[3] = mul(colour[3], rate);
    }
}

fn texture_axes(
    class: PoolClass,
    mode: RangeMode,
    values: [f32; 2],
    axis: (f32, bool),
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
) -> [f32; 2] {
    if class.renderer != 6 {
        return scale_pair(mode, values, random);
    }
    let second = scalar_pair(mode, values, random);
    let first = if axis.1 {
        random.ranged(axis.0, 0.)
    } else {
        axis.0
    };
    [first, second]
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
    Ready {
        local: Vector,
        world: Vector,
        placed: Vector,
        /// Raw normal of the selected mesh vertex.
        normal: Option<Vector>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Overrides {
    pub orbit: [[f32; 4]; 6],
    pub position: Option<Vector>,

    pub velocity: Option<Vector>,

    pub acceleration: Option<Vector>,

    pub colour: Option<Vector>,
    /// World-space additions, after the emitter transform and before the
    /// inverse transform of the engine that owns the pool.
    pub motion: Option<BirthMotion>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BirthMotion {
    pub offset: [f32; 3],
    pub spread: [f32; 3],
    pub velocity: [f32; 3],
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
    let mut normal = None;
    let Some(local) = volume_point(parameters, mesh, &mut normal, random, diagnostics) else {
        return SpawnOutcome::Abandoned(DropReason::VolumeUnavailable);
    };
    let point = [local[0], local[1], local[2], 1.0];

    let mut placed = match overrides.position {
        // An explicit origin turns the point by the emitter's own rotation
        // (a copy of its world matrix), whatever the volume.
        Some(offset) => {
            let rotated = math::rotate(point, &frame.emitter);
            [
                rotated[0] + offset[0],
                rotated[1] + offset[1],
                rotated[2] + offset[2],
                1.0,
            ]
        }
        None => math::transform(point, &frame.emission(parameters)),
    };
    if let Some(motion) = &overrides.motion {
        for (lane, coordinate) in placed[..3].iter_mut().enumerate() {
            *coordinate = fp::add(
                fp::add(*coordinate, motion.offset[lane]),
                motion.spread[lane],
            );
        }
    }
    let world = math::transform(placed, &frame.engine_inverse);
    SpawnOutcome::Ready {
        local,
        world,
        placed,
        normal,
    }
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
    finish_with_normal(
        parameters,
        frame,
        local,
        world,
        None,
        overrides,
        random,
        diagnostics,
    )
}

/// Finish a claimed birth with the normal selected by [`begin_with_mesh`].
/// The normal is transient birth data; it neither allocates state nor takes an
/// additional random draw. Calls without a sampled normal cannot build the
/// normal launch's mesh-dependent frame.
#[allow(clippy::too_many_arguments)]
pub fn finish_with_normal(
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    local: Vector,
    world: Vector,
    normal: Option<Vector>,
    overrides: &Overrides,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Spawned {
    finish_for_pool(
        PoolClass::of(parameters),
        parameters,
        frame,
        local,
        world,
        normal,
        overrides,
        random,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finish_for_pool(
    class: PoolClass,
    parameters: &EmitterParameters,
    frame: &BirthFrame,
    local: Vector,
    world: Vector,
    normal: Option<Vector>,
    overrides: &Overrides,
    random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Spawned {
    let mut colour = colour_block(
        parameters.colour_mode,
        parameters.colour,
        parameters.colour_range,
        local,
        random,
    );

    attenuate_colour(parameters, local, &mut colour);

    if let Some(tint) = overrides.colour {
        for lane in 0..4 {
            let scale = if lane == 3 {
                ALPHA_INHERIT_SCALE
            } else {
                COLOUR_INHERIT_SCALE
            };
            // RGB and alpha are each two ordered scalar mul.s instructions.
            // R5900 truncation matters: 255*127.5*0x3B808081 is 127.5, one ULP
            // below host nearest rounding.
            use crate::camera_runtime::r5900::mul;
            colour[lane] = mul(scale, mul(colour[lane], tint[lane]));
        }
    }

    let mut local_velocity = if class.motion {
        launch_velocity(parameters, local, normal, random, diagnostics)
    } else {
        [0.; 4]
    };

    if let Some(offset) = overrides.velocity {
        for lane in 0..3 {
            local_velocity[lane] += offset[lane];
        }
    }

    let mut local_acceleration = if !class.motion {
        [0.; 4]
    } else {
        match parameters.acceleration {
            Acceleration::Constant => {
                let base = parameters.accel_base;
                [base[0], base[1], base[2], 0.0]
            }
            Acceleration::ConstantWithRange => {
                let mut out = [0.0f32; 4];
                for (lane, value) in out.iter_mut().take(3).enumerate() {
                    *value =
                        random.ranged(parameters.accel_base[lane], parameters.accel_range[lane]);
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
        }
    };

    if let Some(offset) = overrides.acceleration {
        for lane in 0..3 {
            local_acceleration[lane] += offset[lane];
        }
    }

    let orbit = if class.orbit && parameters.angle_radius_enabled {
        match super::orbit::Orbit::birth_with_offsets(parameters, random, &overrides.orbit) {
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

    let colour_speed = if !class.colour {
        [0.; 4]
    } else {
        colour_block(
            parameters.colour_speed_mode,
            parameters.colour_speed,
            parameters.colour_speed_range,
            local,
            random,
        )
    };
    // Mode 1 multiplies the already sampled initial colour speed by the
    // authored coefficient in each lane, without RNG. Its scalar mul.s
    // truncates toward zero (map 404's alpha gives 0xC35D2F19).
    let colour_accel = match parameters.colour_accel_mode {
        ColourAcceleration::Constant => parameters.colour_accel,
        ColourAcceleration::RelativeToInitialSpeed => std::array::from_fn(|lane| {
            crate::camera_runtime::r5900::mul(colour_speed[lane], parameters.colour_accel[lane])
        }),
        ColourAcceleration::ConstructorDefault => [0.0; 4],
    };

    let [record_base, record_span, record_step] = parameters.record;
    let record = if !class.texture {
        0
    } else if record_span == 0 {
        i32::from(record_base)
    } else {
        let draw = random.knuth_modulo(u32::from(record_span) + 1);
        i32::from(record_base).wrapping_add((i64::from(record_step) * i64::from(draw)) as i32)
    };
    // 11..16: the texture parameter pairs, in the engine's order.
    let (theta, scale, filter_size, theta_speed, scale_speed) = if class.texture {
        let theta = scalar_pair(parameters.rotation_mode, parameters.rotation, random);
        let scale = texture_axes(
            class,
            parameters.scale_mode,
            parameters.scale,
            parameters.independent_axis[0],
            random,
        );
        // Between the scale and the angle speed.
        let filter_size = if parameters.renderer == 5 {
            filter_sprite_size(parameters.filter, random)
        } else {
            None
        };
        let theta_speed = scalar_pair(
            parameters.rotation_speed_mode,
            parameters.rotation_speed,
            random,
        );
        let scale_speed = texture_axes(
            class,
            parameters.scale_speed_mode,
            parameters.scale_speed,
            parameters.independent_axis[1],
            random,
        );
        (theta, scale, filter_size, theta_speed, scale_speed)
    } else {
        (0., [0.; 2], None, 0., [0.; 2])
    };
    let emission = frame.emission(parameters);
    let mut velocity = math::rotate(local_velocity, &emission);
    if let Some(motion) = &overrides.motion {
        for (value, extra) in velocity.iter_mut().zip(motion.velocity) {
            *value = fp::add(*value, extra);
        }
    }
    let world_acceleration = math::rotate(local_acceleration, &emission);
    Spawned {
        world_velocity: velocity,
        world_acceleration,
        position,
        orbit,
        colour,
        velocity: if class.motion {
            math::rotate(velocity, &frame.engine_inverse)
        } else {
            [0.; 4]
        },
        acceleration: math::rotate(world_acceleration, &frame.engine_inverse),
        colour_speed,
        colour_accel,
        // Lane w is the filter sprite's half size: zeroed first, then written
        // by an installed setter (see `filter_sprite_size`).
        rotation: [theta, scale[0], scale[1], filter_size.unwrap_or(0.0)],
        rotation_speed: [theta_speed, scale_speed[0], scale_speed[1], 0.0],
        record,
    }
}
