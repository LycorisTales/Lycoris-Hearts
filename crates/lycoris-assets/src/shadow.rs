//! Engine shadow flattening; caller supplies actual light and plane state.
use crate::skin::MatrixRows;
use std::io;

#[derive(Debug, Clone, Copy)]
pub enum Light {
    Directional([f32; 3]),
    /// Preserve the engine's fourth light-position component.
    Omni([f32; 4]),
}

/// Runtime fields used by the sideways branch, kept distinct until their scene
/// owners supply them. Formula: (object +0x850 * object +0x78) / camera +0x278.
#[derive(Debug, Clone, Copy)]
pub struct SidewaysDistance {
    pub object_850: f32,
    pub object_78: f32,
    pub camera_278: f32,
}

/// The caller selects the branch actually reached during frustum culling.
/// Early exits retain the previous +0x78; this is not an unconditional per-tick
/// update. Matrix rows are the prepared culling transform loaded into vf24..27
/// at 0x2072D0, expressed in the Rust row convention.
pub enum ShadowDepthUpdate<'a> {
    Preserve,
    /// Object flag 0x400 path: 0x2074F8 copies local position to +0x70.
    LocalPosition([f32; 3]),

    BoundingSphere {
        center: [f32; 3],
        culling_transform: &'a MatrixRows,
    },
}

/// Recover only the depth lane consumed by shadow preparation. VU instructions
/// at 0x355698..0x3556B0 transform the center with implicit W=1. The later
/// perspective divide affects XY only; radius does not enter Z. Host f32
/// accumulation is not a claim of bit-exact VU arithmetic.
pub fn update_shadow_depth(previous: f32, update: ShadowDepthUpdate<'_>) -> io::Result<f32> {
    let depth = match update {
        ShadowDepthUpdate::Preserve => return Ok(previous),
        ShadowDepthUpdate::LocalPosition(position) => position[2],
        ShadowDepthUpdate::BoundingSphere {
            center,
            culling_transform,
        } => {
            let row = culling_transform[2];
            if !center.into_iter().chain(row).all(f32::is_finite) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "nonfinite shadow depth input",
                ));
            }
            let mut value = row[0] * center[0];
            value += row[1] * center[1];
            value += row[2] * center[2];
            value + row[3]
        }
    };
    if !depth.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite shadow depth",
        ));
    }
    Ok(depth)
}

pub struct CameraProjectionFields {
    pub field_254: f32,
    pub field_258: f32,
    pub angle_260: f32,
    pub viewport_290: f32,
    pub viewport_2a0: f32,
}

pub struct PreparedShadowCamera {
    pub culling_transform: MatrixRows,
    pub scale_278: f32,
}

impl PreparedShadowCamera {
    pub fn from_evaluated_world(
        world: &MatrixRows,
        projection: &CameraProjectionFields,
    ) -> io::Result<Self> {
        if !world.iter().flatten().all(|v| v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite camera world matrix",
            ));
        }
        Self::from_engine_fields(&crate::skin::inverse_rotate_matrix(world), projection)
    }

    /// 0x2071F0..0x2072DC: diagonal(scale,scale,1,1) times camera +0x2C0,
    /// transposed into VU columns. Store the equivalent Rust row convention.
    pub fn from_engine_fields(
        inverse_view: &MatrixRows,
        projection: &CameraProjectionFields,
    ) -> io::Result<Self> {
        let scale_278 = projection.scale_278()?;
        if !inverse_view.iter().flatten().all(|v| v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite shadow camera matrix",
            ));
        }
        let mut culling_transform = *inverse_view;
        for row in culling_transform.iter_mut().take(2) {
            for value in row {
                *value *= scale_278;
                if !value.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "shadow camera matrix overflow",
                    ));
                }
            }
        }
        Ok(Self {
            culling_transform,
            scale_278,
        })
    }
}

impl CameraProjectionFields {
    pub fn apply_loaded_camera(&mut self, record: &lycoris_formats::camera::CameraRecord) {
        self.angle_260 = record.angle_260;
    }

    pub fn scale_278(&self) -> io::Result<f32> {
        let inputs = [
            self.field_254,
            self.field_258,
            self.angle_260,
            self.viewport_290,
            self.viewport_2a0,
        ];
        if !inputs.into_iter().all(f32::is_finite) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite camera projection input",
            ));
        }
        let product = self.field_258 * self.field_254;
        let span = self.viewport_2a0 - self.viewport_290;
        let scaled = product * span;
        let half = scaled / 2.;
        let tangent = (self.angle_260 / 2.).tan();
        let result = half / tangent;
        if ![product, span, scaled, half, tangent, result]
            .into_iter()
            .all(f32::is_finite)
            || tangent == 0.
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "singular camera projection scale",
            ));
        }
        Ok(result)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PlaneRuntime {
    pub caster_position: [f32; 3],
    pub flat_direction_threshold: f32,
    pub probe_y_offset: f32,
    pub flat_bias: f32,
    pub sideways_distance: SidewaysDistance,
}

#[derive(Debug, Clone, Copy)]
pub struct ShadowPreparationRuntime {
    pub plane: PlaneRuntime,
    pub shadow_world_position: [f32; 3],
    pub weight: f32,
    pub shared_rate: f32,
}

#[derive(Debug)]
pub struct PreparedProjection {
    /// Plane calculation precedes the colour gate, even on suppression.
    pub plane: [f32; 4],
    pub colour_rate: ColourRateUpdate,
    /// Absent when the colour gate returns before substance preparation.
    pub projection: Option<MatrixRows>,
}

/// Projection-related state after the volume class constructor and FSS load.
/// Class selection must already be resolved by the caller; the FSS shadow mask
/// alone does not distinguish projected and volume shadow objects.
#[derive(Debug)]
pub struct VolumeShadowState {
    pub parameters: lycoris_formats::ssf::VolumeShadowParameters,
    pub plane: [f32; 4],
    pub colour_rate: f32,

    pub programmable_colour_rate: ProgrammableColourRate,
    pub flat_bias: f32,
    pub flat_direction_threshold: f32,
    pub sideways_object_850: f32,
}

impl VolumeShadowState {
    pub fn copy_projection_from(&mut self, source: &Self) {
        self.parameters = source.parameters;
        self.plane = source.plane;
        self.flat_bias = source.flat_bias;
        self.flat_direction_threshold = source.flat_direction_threshold;
        self.sideways_object_850 = source.sideways_object_850;
    }
    /// 0x244070 constructor, followed by 0x24F578 FSS volume branch. This does
    /// not fabricate a constructor value for +0x834 (not written there): loaded
    /// projection mode comes from the supplied FSS parameters.
    pub fn from_loaded(parameters: lycoris_formats::ssf::VolumeShadowParameters) -> Self {
        Self {
            plane: parameters.plane,
            parameters,
            colour_rate: 1.0,
            programmable_colour_rate: ProgrammableColourRate::IDENTITY,
            flat_bias: 10.0,
            flat_direction_threshold: f32::from_bits(0x3e4c_cccd),
            sideways_object_850: 480.0,
        }
    }

    /// Mesh-derived probe offset, culling depth and camera field remain explicit.
    pub fn plane_runtime(
        &self,
        caster_position: [f32; 3],
        probe_y_offset: f32,
        object_78: f32,
        camera_278: f32,
    ) -> PlaneRuntime {
        PlaneRuntime {
            caster_position,
            flat_direction_threshold: self.flat_direction_threshold,
            probe_y_offset,
            flat_bias: self.flat_bias,
            sideways_distance: SidewaysDistance {
                object_850: self.sideways_object_850,
                object_78,
                camera_278,
            },
        }
    }

    pub fn copy_renderer_colour_rate_from(&mut self, source: &Self) {
        self.colour_rate = source.colour_rate;
        self.programmable_colour_rate = source.programmable_colour_rate;
    }

    pub fn final_colour_rate(&self) -> io::Result<f32> {
        final_colour_rate(self.colour_rate, &self.programmable_colour_rate)
    }

    /// Plane preparation precedes suppression; Preserve/Suppress retain the
    /// previously stored colour rate instead of resetting it from FSS data.
    pub fn apply_prepared(&mut self, prepared: &PreparedProjection) {
        self.plane = prepared.plane;
        if let ColourRateUpdate::Set(rate) = prepared.colour_rate {
            self.colour_rate = rate;
        }
    }
}

pub trait HeightProvider {
    fn height(&mut self, point: [f32; 3]) -> io::Result<f32>;
}

/// Presence reflects the background's installed height interface. Nonzero
/// modes check it even when the sideways branch will not sample terrain.
/// A missing interface is an explicit diagnostic boundary for the engine's
/// SetError path at 0x242DD0..0x242E00.
pub fn prepare_projection_with_provider(
    parameters: &lycoris_formats::ssf::VolumeShadowParameters,
    current_plane: [f32; 4],
    light: Light,
    runtime: ShadowPreparationRuntime,
    mut provider: Option<&mut dyn HeightProvider>,
) -> io::Result<PreparedProjection> {
    if parameters.projection_mode != 0 && provider.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "shadow terrain height interface is not installed",
        ));
    }
    prepare_projection(parameters, current_plane, light, runtime, |point| {
        provider
            .as_deref_mut()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "shadow terrain height interface is not installed",
                )
            })?
            .height(point)
    })
}

/// Connect the recovered per-light preparation stages. Runtime owns the current
/// plane (which may differ from authored FSS values), shadow transform and height
/// provider. Apply the returned plane even on colour suppression; Preserve and
/// Suppress both retain the previous object's colour. Visibility and secondary
/// shadow-object allocation must be resolved before calling this operation.
pub fn prepare_projection(
    parameters: &lycoris_formats::ssf::VolumeShadowParameters,
    current_plane: [f32; 4],
    light: Light,
    runtime: ShadowPreparationRuntime,
    get_height: impl FnMut([f32; 3]) -> io::Result<f32>,
) -> io::Result<PreparedProjection> {
    let plane = prepare_plane(
        parameters.projection_mode,
        current_plane,
        light,
        runtime.plane,
        get_height,
    )?;
    let colour_rate = prepare_colour_rate(
        parameters,
        runtime.weight,
        runtime.shared_rate,
        plane,
        runtime.shadow_world_position,
    )?;
    let projection = if colour_rate == ColourRateUpdate::Suppress {
        None
    } else {
        Some(flatten_matrix(light, plane)?)
    };
    Ok(PreparedProjection {
        plane,
        colour_rate,
        projection,
    })
}

/// Volume-shadow mode/branch dispatch. The caller supplies a valid height
/// interface for every nonzero mode, as required by the engine even sideways.
/// Mode zero preserves the current plane without reading other inputs.
pub fn prepare_plane(
    mode: u8,
    current: [f32; 4],
    light: Light,
    runtime: PlaneRuntime,
    get_height: impl FnMut([f32; 3]) -> io::Result<f32>,
) -> io::Result<[f32; 4]> {
    if mode == 0 {
        return Ok(current);
    }
    let direction = match light {
        Light::Directional(direction) => direction,
        Light::Omni(position) => {
            let delta = [
                runtime.caster_position[0] - position[0],
                runtime.caster_position[1] - position[1],
                runtime.caster_position[2] - position[2],
            ];
            let square = (delta[0] * delta[0] + delta[1] * delta[1]) + delta[2] * delta[2];
            if !square.is_finite() || square <= 0. {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "singular shadow light direction",
                ));
            }
            let inverse = 1. / square.sqrt();
            delta.map(|value| value * inverse)
        }
    };
    if !direction
        .into_iter()
        .chain([runtime.flat_direction_threshold])
        .all(f32::is_finite)
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite shadow plane branch input",
        ));
    }
    if direction[1] < runtime.flat_direction_threshold {
        sideways_plane(
            runtime.caster_position,
            direction,
            runtime.sideways_distance,
        )
    } else {
        flat_ground_plane(
            light,
            runtime.caster_position,
            runtime.probe_y_offset,
            runtime.flat_bias,
            get_height,
        )
    }
}

/// Debug 0x242F50..0x24311C. No terrain queries or ground-plane bias occur here.
/// Direction is the prepared light vector; do not normalize its displacement.
pub fn sideways_plane(
    caster_position: [f32; 3],
    direction: [f32; 3],
    distance: SidewaysDistance,
) -> io::Result<[f32; 4]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite or singular sideways shadow plane",
        )
    };
    if !caster_position
        .into_iter()
        .chain(direction)
        .chain([distance.object_850, distance.object_78, distance.camera_278])
        .all(f32::is_finite)
        || distance.camera_278 == 0.
    {
        return Err(invalid());
    }
    let product = distance.object_850 * distance.object_78;
    let displacement = product / distance.camera_278;
    if !product.is_finite() || !displacement.is_finite() {
        return Err(invalid());
    }
    let center = [
        caster_position[0] + direction[0] * displacement,
        caster_position[1] + direction[1] * displacement,
        caster_position[2] + direction[2] * displacement,
    ];
    let matrix = shadow_look_at([0.; 3], direction)?;
    let transform = |point: [f32; 4]| -> [f32; 3] {
        let mut result = [0.; 3];
        for i in 0..3 {
            let row = matrix[i];
            result[i] = (((row[0] * point[0] + row[1] * point[1]) + row[2] * point[2])
                + row[3] * point[3])
                + center[i];
        }
        result
    };
    plane_from_points([
        center,
        transform([1., 0., 0., 1.]),
        transform([0., 1., 0., 1.]),
    ])
}

/// Shadow caller's zero-roll case of precious_sincosf, evaluated in host f32.
/// Constants come from avFirstSinTbl's initializer, not host trigonometry.
/// VU exceptional values, pipeline flags and rounding parity remain unverified.
pub fn shadow_zero_roll() -> [f32; 2] {
    crate::trig::zero_sincos()
}

/// Complete shadow-specific look-at composition with its zero-roll polynomial.
pub fn shadow_look_at(position: [f32; 3], direction: [f32; 3]) -> io::Result<MatrixRows> {
    let frame = look_at_unrolled(position, direction)?;
    let [cosine, sine] = shadow_zero_roll();
    let roll = [
        [cosine, sine, 0., 0.],
        [-sine, cosine, 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    Ok(crate::transform::multiply_rows(&frame, &roll))
}

pub fn look_at_unrolled(position: [f32; 3], direction: [f32; 3]) -> io::Result<MatrixRows> {
    let unsupported = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "degenerate or nonfinite shadow look-at frame",
        )
    };
    if !position.into_iter().chain(direction).all(f32::is_finite) {
        return Err(unsupported());
    }
    let normalize = |value: [f32; 3]| -> io::Result<[f32; 3]> {
        let square = (value[0] * value[0] + value[1] * value[1]) + value[2] * value[2];
        if !square.is_finite() || square <= 0. {
            return Err(unsupported());
        }
        let inverse = 1. / square.sqrt();
        let result = value.map(|v| v * inverse);
        if !result.into_iter().all(f32::is_finite) {
            return Err(unsupported());
        }
        Ok(result)
    };
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let forward = normalize(direction)?;
    let up = if forward[1].abs() > f32::from_bits(0x3f7f_be77) {
        [0., 0., forward[1]]
    } else {
        [0., -1., 0.]
    };
    // Side uses the original direction, whereas vertical uses normalized forward.
    let side = normalize(cross(direction, up))?;
    let vertical = cross(forward, side);
    let frame = [
        [side[0], side[1], side[2], position[0]],
        [vertical[0], vertical[1], vertical[2], position[1]],
        [forward[0], forward[1], forward[2], position[2]],
        [0., 0., 0., 1.],
    ];
    let inverse = crate::skin::inverse_rotate_matrix(&frame);
    if !inverse.iter().flatten().all(|v| v.is_finite()) {
        return Err(unsupported());
    }
    Ok(inverse)
}

pub fn plane_from_points(points: [[f32; 3]; 3]) -> io::Result<[f32; 4]> {
    let unsupported = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "degenerate or nonfinite shadow plane arithmetic",
        )
    };
    if !points.iter().flatten().all(|value| value.is_finite()) {
        return Err(unsupported());
    }
    let edge = |point: [f32; 3]| -> io::Result<[f32; 3]> {
        let delta = [
            point[0] - points[0][0],
            point[1] - points[0][1],
            point[2] - points[0][2],
        ];
        let square = (delta[0] * delta[0] + delta[1] * delta[1]) + delta[2] * delta[2];
        if !square.is_finite() || square <= 0. {
            return Err(unsupported());
        }
        let inverse = 1. / square.sqrt();
        let result = delta.map(|value| value * inverse);
        if !result.into_iter().all(f32::is_finite) {
            return Err(unsupported());
        }
        Ok(result)
    };
    let first = edge(points[1])?;
    let second = edge(points[2])?;
    let normal = [
        first[1] * second[2] - first[2] * second[1],
        -(first[0] * second[2] - first[2] * second[0]),
        first[0] * second[1] - first[1] * second[0],
    ];
    let d = -((normal[0] * points[0][0] + normal[1] * points[0][1]) + normal[2] * points[0][2]);
    let plane = [normal[0], normal[1], normal[2], d];
    if !plane.into_iter().all(f32::is_finite) {
        return Err(unsupported());
    }
    Ok(plane)
}

/// The flat-ground branch at debug 0x243128..0x243268. Caller has already
/// selected this branch from the light direction and runtime threshold.
/// Height provider must use the real terrain/query state; no fallback floor.
pub fn flat_ground_plane(
    light: Light,
    caster_position: [f32; 3],
    probe_y_offset: f32,
    plane_bias: f32,
    mut get_height: impl FnMut([f32; 3]) -> io::Result<f32>,
) -> io::Result<[f32; 4]> {
    let invalid = || io::Error::new(io::ErrorKind::Unsupported, "nonfinite shadow ground query");
    if !caster_position
        .into_iter()
        .chain([probe_y_offset, plane_bias])
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    let probe = [
        caster_position[0],
        caster_position[1] - probe_y_offset,
        caster_position[2],
    ];
    if !probe.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    let first = get_height(probe)?;
    if !first.is_finite() {
        return Err(invalid());
    }
    let matrix = flatten_matrix(light, [0., -1., 0., first])?;
    let input = [probe[0], probe[1], probe[2], 1.];
    let transformed = matrix.map(|row| {
        ((row[0] * input[0] + row[1] * input[1]) + row[2] * input[2]) + row[3] * input[3]
    });
    if !transformed.into_iter().all(f32::is_finite) || transformed[3] <= 0. {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "shadow ground projection crosses light plane",
        ));
    }
    let inverse_w = 1. / transformed[3];
    let second_probe = [
        transformed[0] * inverse_w,
        transformed[1] * inverse_w,
        transformed[2] * inverse_w,
    ];
    if !second_probe.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    let second = get_height(second_probe)?;
    if !second.is_finite() {
        return Err(invalid());
    }
    let height = second.max(first) + plane_bias;
    if !height.is_finite() {
        return Err(invalid());
    }
    Ok([0., -1., 0., height])
}

/// One entry from the caster's already prepared LIGHTSTATE (maximum four).
/// This does not replace the light manager's group/attenuation/culling walk.
#[derive(Debug, Clone, Copy)]
pub struct CandidateLight {
    pub casts_shadow: bool,
    pub require_above: bool,
    pub world_y: f32,
    pub weight: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LightSelection {
    pub indices: Vec<usize>,

    pub rate: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct HeightFade {
    pub plane: [f32; 4],
    pub shadow_world_position: [f32; 3],
    /// Object +0x858, used as a multiplier, not a divisor.
    pub scale: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColourRateUpdate {
    /// Both authored flags clear: keep the existing object colour, including W.
    Preserve,
    Set(f32),
    /// Return before substance preparation; do not overwrite existing colour.
    Suppress,
}

/// Authored +0x91/+0x94 branches at debug 0x243270..0x243410.
/// Plane and position are runtime values, not the authored plane by default.
pub fn prepare_colour_rate(
    parameters: &lycoris_formats::ssf::VolumeShadowParameters,
    weight: f32,
    shared_rate: f32,
    runtime_plane: [f32; 4],
    shadow_world_position: [f32; 3],
) -> io::Result<ColourRateUpdate> {
    if !parameters.flag_91 && !parameters.height_fade_enabled {
        return Ok(ColourRateUpdate::Preserve);
    }
    let fade = parameters.height_fade_enabled.then_some(HeightFade {
        plane: runtime_plane,
        shadow_world_position,
        scale: parameters.height_fade_scale,
    });
    let rate = if parameters.flag_91 {
        colour_rate(weight, shared_rate, parameters.colour_scale, fade)?
    } else {
        // The engine loads 1.0 before skipping the weighted multiplication.
        finish_colour_rate(1., fade)?
    };
    Ok(match rate {
        Some(rate) => ColourRateUpdate::Set(rate),
        None => ColourRateUpdate::Suppress,
    })
}

/// Debug 0x2432A0..0x2433E8, with host finite-f32 arithmetic in instruction order.
/// None means the engine's colour-rate gate suppresses the shadow submission.
/// This is before resolve_alpha's separate GS alpha quantization.
pub fn colour_rate(
    weight: f32,
    shared_rate: f32,
    authored_scale: f32,
    fade: Option<HeightFade>,
) -> io::Result<Option<f32>> {
    let finite = |value: f32| -> io::Result<f32> {
        if value.is_finite() {
            Ok(value)
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite shadow colour-rate arithmetic",
            ))
        }
    };
    finite(weight)?;
    finite(shared_rate)?;
    finite(authored_scale)?;
    let weighted = finite(weight * shared_rate)?;
    let scaled = finite(authored_scale * weighted)?;
    let rate = finite(f32::from_bits(0x3c23_d70a) * scaled)?;
    finish_colour_rate(rate, fade)
}

fn finish_colour_rate(mut rate: f32, fade: Option<HeightFade>) -> io::Result<Option<f32>> {
    let finite = |value: f32| -> io::Result<f32> {
        if value.is_finite() {
            Ok(value)
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite shadow colour-rate arithmetic",
            ))
        }
    };
    if rate <= 0. {
        return Ok(None);
    }
    if let Some(fade) = fade {
        for value in fade
            .plane
            .into_iter()
            .chain(fade.shadow_world_position)
            .chain([fade.scale])
        {
            finite(value)?;
        }
        let [nx, ny, nz, d] = fade.plane;
        let [x, y, z] = fade.shadow_world_position;
        let squared = finite(finite(nz * nz)? + finite(finite(nx * nx)? + finite(ny * ny)?)?)?;

        let plane_value =
            finite(d + finite(finite(nz * z)? + finite(finite(nx * x)? + finite(ny * y)?)?)?)?;
        let height = finite(-plane_value * squared)?;
        let distance_term = finite(fade.scale * height)?;
        let divisor = finite(f32::from_bits(0x3a83_126f) * distance_term)?;
        if divisor > 1. {
            rate = finite(rate / divisor)?;
        }
    }
    if rate <= f32::from_bits(0x3a83_126f) {
        Ok(None)
    } else {
        Ok(Some(rate.min(1.)))
    }
}

/// Select prepared lights and accumulate eligible negative weights into the
/// object's base rate, flooring after each addition (debug 0x2439C0..0x243A00).
/// This still excludes visibility, secondary-object lifetime and plane setup.
pub fn prepare_lights(
    lights: &[CandidateLight],
    shadow_world_y: f32,
    node_limit: u8,
    global_limit: u8,
    base_rate: f32,
) -> io::Result<LightSelection> {
    if !base_rate.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite shadow base rate",
        ));
    }
    let mut indices = select_lights(lights, shadow_world_y, node_limit, global_limit)?;
    let mut rate = base_rate;
    for light in lights {
        if light.casts_shadow
            && (!light.require_above || light.world_y <= shadow_world_y)
            && light.weight < 0.
        {
            let sum = rate + light.weight;
            if !sum.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "shadow rate accumulation overflow",
                ));
            }
            rate = sum.max(0.);
        }
    }
    if rate == 0. {
        indices.clear();
    }
    Ok(LightSelection { indices, rate })
}

pub fn select_lights(
    lights: &[CandidateLight],
    shadow_world_y: f32,
    node_limit: u8,
    global_limit: u8,
) -> io::Result<Vec<usize>> {
    if lights.len() > 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shadow LIGHTSTATE exceeds four entries",
        ));
    }
    if !shadow_world_y.is_finite()
        || lights
            .iter()
            .any(|light| !light.world_y.is_finite() || !light.weight.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite shadow light selection input",
        ));
    }
    let mut indices: Vec<_> = lights
        .iter()
        .enumerate()
        .filter_map(|(index, light)| {
            (light.casts_shadow
                && (!light.require_above || light.world_y <= shadow_world_y)
                && light.weight > 0.)
                .then_some(index)
        })
        .collect();
    for first in 0..indices.len() {
        for second in first + 1..indices.len() {
            if lights[indices[first]].weight < lights[indices[second]].weight {
                indices.swap(first, second);
            }
        }
    }
    // 0x243ACC bypasses both sorting and the limit clamp when fewer than two
    // entries survived. Preserve this branch, including a zero configured limit.
    if indices.len() >= 2 {
        indices.truncate(usize::from(node_limit.min(global_limit)));
    }
    Ok(indices)
}

/// One selected light's colour-rate outcome, in slot order. A suppressed entry
/// still occupies its slot: the engine truncates the selection (0x243B48 /
/// USA 0x22FA38) before any rate is evaluated (0x243190 / USA 0x22F190), so a
/// light rejected by the colour-rate gate never frees its slot for a weaker one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSubmission {
    pub light_index: usize,
    pub update: ColourRateUpdate,
}

/// Selection, shared-rate accumulation and per-survivor colour rate in the
/// engine's order (render-evidence-decisions.md section 2, cap before rejection).
/// `runtime_plane_for` supplies each surviving light's prepared plane and the
/// shadow's world position; it is only called for selected indices.
pub fn prepare_shadow_submissions(
    lights: &[CandidateLight],
    shadow_world_y: f32,
    node_limit: u8,
    global_limit: u8,
    base_rate: f32,
    parameters: &lycoris_formats::ssf::VolumeShadowParameters,
    mut runtime_plane_for: impl FnMut(usize) -> io::Result<([f32; 4], [f32; 3])>,
) -> io::Result<Vec<ShadowSubmission>> {
    let selection = prepare_lights(lights, shadow_world_y, node_limit, global_limit, base_rate)?;
    let mut submissions = Vec::with_capacity(selection.indices.len());
    for light_index in selection.indices {
        let light = lights.get(light_index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "selected shadow light index out of range",
            )
        })?;
        let (plane, position) = runtime_plane_for(light_index)?;
        let update =
            prepare_colour_rate(parameters, light.weight, selection.rate, plane, position)?;
        submissions.push(ShadowSubmission {
            light_index,
            update,
        });
    }
    Ok(submissions)
}

/// Alpha-only sprite gates in the shadow packet prologue. Pairing can disable
/// the seven pass on one object and enable it on its secondary object.
#[derive(Debug, Clone, Copy)]
pub struct CounterSetup {
    pub destination_alpha_test: bool,
    /// Object +0x839 or +0x83A, not a universal unconditional clear.
    pub prime_seven: bool,
}

impl CounterSetup {
    pub fn prime(self, mut alpha: u8) -> u8 {
        if self.destination_alpha_test && alpha & 0x80 == 0 {
            alpha = 0x20;
        }
        if self.prime_seven && (!self.destination_alpha_test || alpha & 0x80 != 0) {
            alpha = 0x70;
        }
        alpha
    }
}

pub fn counter_step(alpha: u8, increment: bool) -> u8 {
    let counter = alpha >> 4;
    let next = if increment {
        counter.wrapping_add(1)
    } else {
        counter.wrapping_sub(1)
    };
    (next & 15) << 4
}

pub fn resolve_applies(alpha: u8) -> bool {
    alpha & 0x80 != 0
}

/// ALPHA=0x44, colour-clamped shadow range: truncate Cd+(Cs-Cd)*As/128.
/// Integer numerator avoids host UNORM blend rounding and negative division.
pub fn resolve_rgb(source: [u8; 3], destination: [u8; 3], alpha: u8) -> io::Result<[u8; 3]> {
    if alpha > 128 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "shadow alpha exceeds quantized range",
        ));
    }
    Ok(std::array::from_fn(|i| {
        ((u32::from(destination[i]) * (128 - u32::from(alpha))
            + u32::from(source[i]) * u32::from(alpha))
            / 128) as u8
    }))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgrammableColourRate {
    /// `+0x570`, `+0x900`, `+0x910` in that order. The one-slot family leaves
    /// slots 1 and 2 at the identity, which is bit-exactly what not having the
    /// fields does: an IEEE multiply by 1.0 is exact.
    pub slots: [[f32; 4]; PROGRAMMABLE_COLOUR_RATE_SLOTS],
}

pub const PROGRAMMABLE_COLOUR_RATE_SLOTS: usize = 3;

impl Default for ProgrammableColourRate {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl ProgrammableColourRate {
    pub const IDENTITY: Self = Self {
        slots: [[1.; 4]; PROGRAMMABLE_COLOUR_RATE_SLOTS],
    };

    #[must_use]
    pub fn single(slot_570: [f32; 4]) -> Self {
        let mut rate = Self::IDENTITY;
        rate.slots[0] = slot_570;
        rate
    }

    #[must_use]
    pub fn triple(slot_570: [f32; 4], slot_900: [f32; 4], slot_910: [f32; 4]) -> Self {
        Self {
            slots: [slot_570, slot_900, slot_910],
        }
    }

    #[must_use]
    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }
}

pub fn calc_colour_rate(
    base: [f32; 4],
    programmable: &ProgrammableColourRate,
) -> io::Result<[f32; 4]> {
    let mut product = base;
    for slot in &programmable.slots {
        for (lane, factor) in product.iter_mut().zip(slot) {
            let value = *lane * *factor;
            if !value.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "nonfinite programmable colour rate",
                ));
            }
            *lane = value;
        }
    }
    Ok(product)
}

pub fn final_colour_rate(base_w: f32, programmable: &ProgrammableColourRate) -> io::Result<f32> {
    Ok(calc_colour_rate([1., 1., 1., base_w], programmable)?[3])
}

/// RGBAQ alpha byte; GS blend unit uses 128, not 255, for a coefficient of one.
/// Input is the **final** colour-rate W the engine reads at `+0x58C`: light
/// weighting and fade in the caller, then [`final_colour_rate`]'s programmable
/// slots. Passing `+0x56C` alone is only correct while every slot is identity.
pub fn resolve_alpha(colour_rate: f32) -> io::Result<u8> {
    if !colour_rate.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite shadow colour rate",
        ));
    }
    Ok((128. * (0.5 * colour_rate).clamp(0., 1.)) as u8)
}

/// Complete, unclipped closed prism. Camera/ADC clipping is a later stage.
/// The order is the ten-vertex strip recovered from shadow GIF batches.
pub fn prism(mut near: [[f32; 3]; 3], mut far: [[f32; 3]; 3]) -> io::Result<[[f32; 3]; 10]> {
    if near
        .iter()
        .chain(&far)
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "nonfinite shadow prism",
        ));
    }
    let a: [f32; 3] = std::array::from_fn(|i| near[1][i] - near[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| near[2][i] - near[0][i]);
    let normal = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let direction: [f32; 3] = std::array::from_fn(|i| {
        (far[0][i] + far[1][i] + far[2][i]) - (near[0][i] + near[1][i] + near[2][i])
    });
    let facing = (normal[0] * direction[0] + normal[1] * direction[1]) + normal[2] * direction[2];
    if !facing.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "shadow orientation overflow",
        ));
    }
    if facing > 0. {
        near.swap(1, 2);
        far.swap(1, 2);
    }
    Ok([
        near[0], near[1], near[2], far[2], near[0], far[0], near[1], far[1], far[2], far[0],
    ])
}

/// Generate triangle-list vertices without joining separate prism strips.
pub fn volume_vertices(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    flatten: &MatrixRows,
    max_triangles: usize,
) -> io::Result<Vec<[f32; 3]>> {
    if triangles.len() > max_triangles {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shadow source triangle budget",
        ));
    }
    let count = triangles
        .len()
        .checked_mul(24)
        .ok_or_else(|| io::Error::other("shadow volume size overflow"))?;
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(io::Error::other)?;
    for triangle in triangles {
        let mut near = [[0.; 3]; 3];
        let mut far = [[0.; 3]; 3];
        for (slot, &index) in triangle.iter().enumerate() {
            near[slot] = *positions.get(index as usize).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "shadow vertex index out of bounds",
                )
            })?;
            let vertex = near[slot];
            let projected = flatten.map(|row| {
                let mut value = row[0] * vertex[0];
                value += row[1] * vertex[1];
                value += row[2] * vertex[2];
                value + row[3]
            });
            if projected[3] <= 0. || !projected[3].is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "shadow projection crosses light plane",
                ));
            }
            far[slot] = std::array::from_fn(|i| projected[i] / projected[3]);
        }
        let strip = prism(near, far)?;
        for index in 0..8 {
            let order = if index % 2 == 0 {
                [index, index + 1, index + 2]
            } else {
                [index + 1, index, index + 2]
            };
            output.extend(order.map(|i| strip[i]));
        }
    }
    Ok(output)
}

/// Plane is (nx,ny,nz,d), with n dot position + d = 0.
/// Finite ordinary arithmetic uses host f32, not exceptional PS2 float semantics.
pub fn flatten_matrix(light: Light, plane: [f32; 4]) -> io::Result<MatrixRows> {
    let unsupported = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "singular/nonfinite shadow projection",
        )
    };
    if plane.iter().any(|v| !v.is_finite()) {
        return Err(unsupported());
    }
    let (vector, c, directional) = match light {
        Light::Directional(direction) => {
            if direction.iter().any(|v| !v.is_finite()) {
                return Err(unsupported());
            }
            let dot = (direction[0] * plane[0] + direction[1] * plane[1]) + direction[2] * plane[2];
            if dot == 0. || !dot.is_finite() {
                return Err(unsupported());
            }
            let reciprocal = 1. / dot;
            let vector = direction.map(|v| v * reciprocal);
            // The engine recomputes this value rather than replacing it with one.
            let c = vector[2] * plane[2] + (vector[0] * plane[0] + vector[1] * plane[1]);
            ([vector[0], vector[1], vector[2], 0.], c, true)
        }
        Light::Omni(position) => {
            if position.iter().any(|v| !v.is_finite()) {
                return Err(unsupported());
            }
            let xy = position[0] * plane[0] + position[1] * plane[1];
            let c = (position[2] * plane[2] + xy) + position[3] * plane[3];
            if c == 0. || !c.is_finite() {
                return Err(unsupported());
            }
            (position, c, false)
        }
    };
    let mut matrix = [[0.; 4]; 4];
    for (row, output) in matrix.iter_mut().enumerate() {
        for (column, value) in output.iter_mut().enumerate() {
            *value = if row == column {
                c - vector[row] * plane[column]
            } else {
                -vector[row] * plane[column]
            };
        }
    }
    if directional {
        matrix[3] = [0., 0., 0., 1.];
    }
    if matrix.iter().flatten().any(|v| !v.is_finite()) {
        return Err(unsupported());
    }
    Ok(matrix)
}
