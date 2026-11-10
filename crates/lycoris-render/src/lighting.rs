use lycoris_assets::lights::{BaseParameters, PreparedLight, SelectedLight};
use lycoris_formats::tgil::LightRecord;
use std::io;

pub const LIGHT_ROWS: usize = 4;

pub const HEMISPHERE_LIGHT_ROWS: usize = 3;
/// The VU quadword-0 upper clamp `MINI` uses before `FTOI0`. A vertex colour is
/// a GS byte, so 255 is the maximum the packet can carry; `native/geometry.h`
/// clamps the same value as `255.0f/128.0f` on the divided scale.
pub const VERTEX_COLOUR_MAXIMUM: f32 = 255.0;

pub const PREPARED_ALPHA_LIMIT: f32 = f32::from_bits(0x3f7e_353f);

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.to_string())
}

/// Whether `LYCORIS_SHADE_REFERENCE` selects the per-vertex reference shader.
/// Read once: it is a measurement switch, not a per-record decision.
fn shade_reference() -> bool {
    static SELECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SELECTED.get_or_init(|| std::env::var_os("LYCORIS_SHADE_REFERENCE").is_some())
}

fn finite(values: impl IntoIterator<Item = f32>, message: &str) -> io::Result<()> {
    if values.into_iter().all(f32::is_finite) {
        Ok(())
    } else {
        Err(unsupported(message))
    }
}

pub fn normalize3(vector: [f32; 3]) -> io::Result<[f32; 3]> {
    finite(vector, "nonfinite light direction")?;
    let squared = (vector[0] * vector[0] + vector[1] * vector[1]) + vector[2] * vector[2];
    if !squared.is_finite() || squared <= 0. {
        return Err(unsupported("singular light direction"));
    }
    let inverse = 1. / squared.sqrt();
    let result = [
        vector[0] * inverse,
        vector[1] * inverse,
        vector[2] * inverse,
    ];
    finite(result, "nonfinite normalized light direction")?;
    Ok(result)
}

/// The per-light fields the shading matrices read, beside the rate and
/// eligibility `lycoris_assets::lights::PreparedLight` already owns.
///
/// A slice of these must be parallel to the `PreparedLight` slice passed to
/// `lights::prepare_object`, because [`SelectedLight::index`] indexes the
/// complete manager list.
#[derive(Debug, Clone, Copy)]
pub struct ShadingLight {
    pub colour: [f32; 3],

    pub kind: u8,

    pub per_object_direction: bool,

    pub cached_direction: [f32; 3],

    pub world_position: [f32; 3],
}

impl ShadingLight {
    pub fn from_record(record: &LightRecord, base: BaseParameters) -> Self {
        Self {
            colour: record.colour,
            kind: record.kind,
            per_object_direction: record.per_object_direction != 0,
            cached_direction: [base.direction[0], base.direction[1], base.direction[2]],
            world_position: [base.position[0], base.position[1], base.position[2]],
        }
    }

    /// The same fields taken from an already prepared manager entry.
    pub fn from_prepared(light: &PreparedLight, record: &LightRecord) -> Self {
        Self::from_record(record, light.base)
    }

    pub fn direction(&self, object_position: [f32; 3]) -> io::Result<[f32; 3]> {
        if self.kind & 3 == 0 || !self.per_object_direction {
            finite(self.cached_direction, "nonfinite cached light direction")?;
            return Ok(self.cached_direction);
        }
        finite(self.world_position, "nonfinite light world position")?;
        finite(object_position, "nonfinite receiving object position")?;
        let delta = [
            object_position[0] - self.world_position[0],
            object_position[1] - self.world_position[1],
            object_position[2] - self.world_position[2],
        ];
        // An object exactly at the light: the EE's reciprocal square root of
        // 0 is MAX and 0 * MAX is 0, so the console lights it along a zero
        // direction (no diffuse term) and carries on.
        if delta.iter().all(|value| *value == 0.) {
            return Ok([0.; 3]);
        }
        normalize3(delta)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Hemisphere {
    /// `gpLightManager+0x360`, negated into the row like every other direction.
    pub direction: [f32; 3],
    /// `gpLightManager+0x3A0`, stored into the last colour column.
    pub colour: [f32; 3],
}

/// `gpLightManager`'s hemisphere colours: the sky `+0x370` and the ground
/// `+0x380`, as CreateTree's hemisphere node (23E01C/23E02C) or SetValue
/// types 332-335 (228F10, 228FF0) left them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HemisphereColours {
    pub sky_370: [f32; 3],
    pub ground_380: [f32; 3],
}

impl HemisphereColours {
    /// CLightManager::CalcHemisphereCoefficient 1E4840, lane by lane:
    /// `+0x390` is `mula.s` 0.5 x ground then `madd.s` 0.5 x sky, `+0x3A0`
    /// is `mula.s` 0.5 x sky then `msub.s` 0.5 x ground. Halving is exact,
    /// so each lane is one truncated EE add or subtract.
    #[must_use]
    pub fn coefficients(&self) -> ([f32; 3], [f32; 3]) {
        use lycoris_engine::camera_runtime::r5900;
        let half = |value: f32| r5900::mul(0.5, value);
        let ambient_390 = std::array::from_fn(|lane| {
            r5900::add(half(self.ground_380[lane]), half(self.sky_370[lane]))
        });
        let colour_3a0 = std::array::from_fn(|lane| {
            r5900::sub(half(self.sky_370[lane]), half(self.ground_380[lane]))
        });
        (ambient_390, colour_3a0)
    }
}

/// Manager-owned shading inputs that are not per-light.
#[derive(Debug, Clone, Copy)]
pub struct ManagerShading {
    pub ambient: [f32; 4],
    /// Present exactly when `gpLightManager+0x3D7` is nonzero, which is also
    /// what reduces the ordinary row capacity to [`HEMISPHERE_LIGHT_ROWS`] and
    /// selects the `+0x390` ambient above.
    pub hemisphere: Option<Hemisphere>,
}

/// Everything one object contributes to its own LIGHTSTATE.
#[derive(Debug, Clone, Copy)]
pub struct ObjectShading<'a> {
    /// The complete manager list, parallel to the one row selection walked.
    pub lights: &'a [ShadingLight],
    /// `lights::prepare_object`'s result, in acceptance order.
    pub rows: &'a [SelectedLight],
    pub manager: ManagerShading,

    pub position: [f32; 3],

    pub base_colour: [f32; 4],

    pub limit_alpha: bool,
}

pub fn base_colour(renderer_580: [f32; 4], manager_340: [f32; 4]) -> io::Result<[f32; 4]> {
    let mut result = [0f32; 4];
    for (index, value) in result.iter_mut().enumerate() {
        *value = renderer_580[index] * manager_340[index];
    }
    finite(result, "nonfinite prepared base colour")?;
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightState {
    /// Row `i` is light `i`'s negated shading direction, stored at
    /// `gpLightManager` plus `0x90 + 16*i`. VU quadwords 1..3 hold the same
    /// values transposed, one component per quadword;
    /// [`LightState::direction_columns`] produces that layout.
    pub directions: [[f32; 3]; LIGHT_ROWS],

    pub colours: [[f32; 4]; LIGHT_ROWS],
    /// VU quadword 19, added last by `MADDw`.
    pub ambient: [f32; 4],
    /// VU quadword 13: the base colour after the optional alpha limit. It is
    /// the unlit path's only multiplier and supplies every lit vertex's alpha.
    pub base_colour: [f32; 4],
    /// Ordinary rows actually filled, before any hemisphere row.
    pub rows: usize,
}

impl LightState {
    /// The direction matrix as VU quadwords 1..3: quadword `c` holds component
    /// `c` of all four lights. `_$Vu1ShaderLambert` reduces against this
    /// layout, so an uploader must transpose; the manager stores rows.
    pub fn direction_columns(&self) -> [[f32; LIGHT_ROWS]; 3] {
        std::array::from_fn(|component| {
            std::array::from_fn(|light| self.directions[light][component])
        })
    }

    /// The Lambert intensity lanes: VU `MULAx`/`MADDAy`/`MADDz` over the
    /// vertex normal at slots `0x5C2..0x5C4`, then the `MAXx vf31, vf30, vf0`
    /// clamp against zero at `0x5CA`.
    ///
    /// `normal` is the `ITOF12`-converted vertex normal, i.e. the stored
    /// 16-bit sample divided by `fps::NORMAL_DIVISOR`. It is not renormalized:
    /// the microcode applies no length correction.
    pub fn intensities(&self, normal: [f32; 3]) -> io::Result<[f32; LIGHT_ROWS]> {
        finite(normal, "nonfinite vertex normal")?;
        let mut result = [0f32; LIGHT_ROWS];
        for (light, lane) in result.iter_mut().enumerate() {
            let direction = self.directions[light];
            let value =
                (direction[0] * normal[0] + direction[1] * normal[1]) + direction[2] * normal[2];
            if !value.is_finite() {
                return Err(unsupported("nonfinite Lambert intensity"));
            }
            // MAXx against vf0.x. Negative zero loses to +0 exactly as VU MAX does.
            *lane = if value > 0. { value } else { 0. };
        }
        Ok(result)
    }

    /// The per-vertex light colour, VU slots `0x5C5..0x5C9`: the four colour
    /// rows accumulated against the clamped intensities in light order, the
    /// ambient added last through `MADDw` with `vf0.w`, and `W` copied from
    /// quadword 13 by `LQ.w vf29, 13(vi0)` rather than accumulated.
    pub fn lit_colour(&self, normal: [f32; 3]) -> io::Result<[f32; 4]> {
        let intensities = self.intensities(normal)?;
        self.colour_from_intensities(intensities)
    }

    #[inline]
    fn colour_from_intensities(&self, intensities: [f32; LIGHT_ROWS]) -> io::Result<[f32; 4]> {
        let mut result = [0f32; 4];
        for (channel, value) in result.iter_mut().enumerate().take(3) {
            let mut accumulator = self.colours[0][channel] * intensities[0];
            accumulator += self.colours[1][channel] * intensities[1];
            accumulator += self.colours[2][channel] * intensities[2];
            accumulator += self.colours[3][channel] * intensities[3];
            accumulator += self.ambient[channel];
            if !accumulator.is_finite() {
                return Err(unsupported("nonfinite lit vertex colour"));
            }
            *value = accumulator;
        }
        result[3] = self.base_colour[3];
        Ok(result)
    }

    /// Clamp against VERTEX_COLOUR_MAXIMUM, then zero, then truncate toward zero. Clamping must
    /// happen per vertex because the GS interpolates the clamped bytes; moving it to the fragment
    /// stage changes gradients.
    fn quantize(value: f32) -> io::Result<u8> {
        if value.is_nan() {
            return Err(unsupported("nonfinite quantized vertex colour"));
        }
        Ok(Self::truncate(value))
    }

    /// [`Self::quantize`]'s arithmetic without its refusal, so a block that
    /// answers the NaN question once for the whole record still truncates every
    /// vertex through exactly these three operations in exactly this order.
    /// A NaN reaching it truncates to 0, which is why the caller must ask.
    #[inline]
    fn truncate(value: f32) -> u8 {
        let clamped = if value < VERTEX_COLOUR_MAXIMUM {
            value
        } else {
            VERTEX_COLOUR_MAXIMUM
        };
        let clamped = if clamped > 0. { clamped } else { 0. };
        clamped.trunc() as u8
    }

    /// `_$Vu1ShaderColorRate`, VU slots `0x55F..0x573`: the unlit path, where
    /// the stored byte is converted with `ITOF0`, multiplied by quadword 13
    /// alone and written straight back. A mesh takes this path when its FPS
    /// `+0x4E` light-enable byte is zero.
    pub fn shade_vertex_unlit(&self, colour: [u8; 4]) -> io::Result<[u8; 4]> {
        let mut result = [0u8; 4];
        for (channel, byte) in result.iter_mut().enumerate() {
            *byte = Self::quantize(f32::from(colour[channel]) * self.base_colour[channel])?;
        }
        Ok(result)
    }

    /// `_$Vu1ShaderLambert`'s emit loop, VU slots `0x594..0x5AA`: the stored
    /// byte times the light colour computed for this vertex, through the same
    /// clamp and truncation.
    pub fn shade_vertex(&self, normal: [f32; 3], colour: [u8; 4]) -> io::Result<[u8; 4]> {
        let lit = self.lit_colour(normal)?;
        Self::shade_with_colour(lit, colour)
    }

    #[inline]
    fn shade_with_colour(lit: [f32; 4], colour: [u8; 4]) -> io::Result<[u8; 4]> {
        let mut result = [0u8; 4];
        for (channel, byte) in result.iter_mut().enumerate() {
            *byte = Self::quantize(f32::from(colour[channel]) * lit[channel])?;
        }
        Ok(result)
    }

    /// One mesh's vertex colours in stored PS2 scale, ready to upload with no
    /// further colour arithmetic. `lit` is the FPS `+0x4E` gate: false selects
    /// the colour-rate path and ignores `normals`.
    pub fn shade_block(
        &self,
        lit: bool,
        normals: &[[f32; 3]],
        colours: &[[u8; 4]],
    ) -> io::Result<Vec<[u8; 4]>> {
        let mut result = Vec::new();
        self.shade_block_into(lit, normals, colours, &mut result)?;
        Ok(result)
    }

    /// [`Self::shade_block`] into a buffer the caller owns.
    ///
    /// `out` is cleared and refilled, so its contents are irrelevant and only
    /// its capacity is reused; the result is what `shade_block` returns, byte
    /// for byte. It exists because a per-tick content rewrite shades every
    /// record of every moved placement and would otherwise ask the allocator
    /// for one vector per record per picture.
    pub fn shade_block_into(
        &self,
        lit: bool,
        normals: &[[f32; 3]],
        colours: &[[u8; 4]],
        out: &mut Vec<[u8; 4]>,
    ) -> io::Result<()> {
        if lit && normals.len() != colours.len() {
            return Err(invalid("lit vertex normal and colour counts differ"));
        }
        out.clear();
        out.try_reserve(colours.len()).map_err(io::Error::other)?;
        out.resize(colours.len(), [0u8; 4]);
        // `LYCORIS_SHADE_REFERENCE=1`: shade through the per-vertex
        // `shade_vertex`/`shade_vertex_unlit` pair instead of the block form
        // below. The two are the same arithmetic in the same order — the block
        // form only hoists three nonfinite refusals out of the loop — and
        // `the_block_shader_is_the_per_vertex_shader` asserts that byte for
        // byte. The switch exists so a whole capture can assert it too, from
        // one binary, without a second build.
        if shade_reference() {
            return self.shade_block_reference(lit, normals, colours, out);
        }
        if lit {
            // Transpose once per mesh. Each array lane remains one light, so
            // LLVM can evaluate four independent dots without reassociating
            // their x/y/z reduction or the later four-light accumulation.
            let columns = self.direction_columns();
            // The three nonfinite refusals `intensities`,
            // `colour_from_intensities` and `quantize` make per vertex, hoisted
            // to the record. Each condition is the same predicate over the same
            // values; what moves is only *where* it is answered. The normals
            // are one pass over a slice the compiler can vectorise, and the two
            // arithmetic guards become a single flag the loop ORs into and the
            // record answers once. A record that trips any of them is re-shaded
            // by `shade_block_reference`, so the error, its message and the
            // completed prefix are still the per-vertex walk's; a record that
            // trips none — every record this port has ever shaded — is byte for
            // byte what the per-vertex form produced, because not one
            // arithmetic operand, operation or order changed.
            if finite(normals.iter().copied().flatten(), "nonfinite vertex normal").is_err() {
                return self.shade_block_reference(lit, normals, colours, out);
            }
            let mut intensity_ok = true;
            let mut colour_ok = true;
            let mut quantised_ok = true;
            for ((normal, colour), slot) in normals.iter().zip(colours).zip(out.iter_mut()) {
                let values: [f32; LIGHT_ROWS] = std::array::from_fn(|light| {
                    (columns[0][light] * normal[0] + columns[1][light] * normal[1])
                        + columns[2][light] * normal[2]
                });
                for value in values {
                    intensity_ok &= value.is_finite();
                }
                // MAXx against vf0.x. Negative zero loses to +0 exactly as VU
                // MAX does, and a NaN lane is already refused above.
                let intensities = values.map(|value| if value > 0.0 { value } else { 0.0 });
                let mut lit_colour = [0f32; 4];
                for (channel, value) in lit_colour.iter_mut().enumerate().take(3) {
                    let mut accumulator = self.colours[0][channel] * intensities[0];
                    accumulator += self.colours[1][channel] * intensities[1];
                    accumulator += self.colours[2][channel] * intensities[2];
                    accumulator += self.colours[3][channel] * intensities[3];
                    accumulator += self.ambient[channel];
                    colour_ok &= accumulator.is_finite();
                    *value = accumulator;
                }
                lit_colour[3] = self.base_colour[3];
                for (channel, byte) in slot.iter_mut().enumerate() {
                    let value = f32::from(colour[channel]) * lit_colour[channel];
                    quantised_ok &= !value.is_nan();
                    *byte = Self::truncate(value);
                }
            }
            if !(intensity_ok && colour_ok && quantised_ok) {
                return self.shade_block_reference(lit, normals, colours, out);
            }
        } else {
            let mut quantised_ok = true;
            for (colour, slot) in colours.iter().zip(out.iter_mut()) {
                for (channel, byte) in slot.iter_mut().enumerate() {
                    let value = f32::from(colour[channel]) * self.base_colour[channel];
                    quantised_ok &= !value.is_nan();
                    *byte = Self::truncate(value);
                }
            }
            if !quantised_ok {
                return self.shade_block_reference(lit, normals, colours, out);
            }
        }
        Ok(())
    }

    /// The per-vertex shader over a whole block, vertex by vertex, stopping at
    /// the first one it refuses and leaving the prefix it finished in `out`.
    ///
    /// This is the **definition** [`Self::shade_block_into`] is optimised
    /// against, and it is also its refusal path. The block form hoists three
    /// nonfinite questions out of the loop, which makes them cheap but makes
    /// them answer for the record rather than for a vertex; when any of them
    /// says no, the block form throws its work away and comes here, so the
    /// error, its message and the completed prefix left in `out` are the ones
    /// the per-vertex walk produces. Nothing about the refusal moved — only
    /// where the fast path notices there is one.
    fn shade_block_reference(
        &self,
        lit: bool,
        normals: &[[f32; 3]],
        colours: &[[u8; 4]],
        out: &mut Vec<[u8; 4]>,
    ) -> io::Result<()> {
        out.clear();
        for (index, colour) in colours.iter().enumerate() {
            let shaded = if lit {
                let normal = *normals
                    .get(index)
                    .ok_or_else(|| invalid("lit vertex has no normal"))?;
                self.shade_vertex(normal, *colour)?
            } else {
                self.shade_vertex_unlit(*colour)?
            };
            out.push(shaded);
        }
        Ok(())
    }
}

pub fn assemble(object: &ObjectShading<'_>) -> io::Result<LightState> {
    let capacity = if object.manager.hemisphere.is_some() {
        HEMISPHERE_LIGHT_ROWS
    } else {
        LIGHT_ROWS
    };
    if object.rows.len() > capacity {
        return Err(invalid("more accepted light rows than LIGHTSTATE capacity"));
    }
    finite(object.base_colour, "nonfinite prepared base colour")?;
    finite(object.manager.ambient, "nonfinite manager ambient")?;

    let mut columns = [[0f32; LIGHT_ROWS]; 4];
    let mut directions = [[0f32; 3]; LIGHT_ROWS];
    for (slot, row) in object.rows.iter().enumerate() {
        let light = object
            .lights
            .get(row.index)
            .ok_or_else(|| invalid("accepted row outside the manager light list"))?;

        let direction = light.direction(object.position)?;
        directions[slot] = [-direction[0], -direction[1], -direction[2]];
        if !row.rate.is_finite() {
            return Err(unsupported("nonfinite accepted light rate"));
        }

        for (channel, column) in columns.iter_mut().enumerate().take(3) {
            let value = light.colour[channel] * row.rate;
            if !value.is_finite() {
                return Err(unsupported("nonfinite light colour column"));
            }
            column[slot] = value;
        }
    }
    if let Some(hemisphere) = object.manager.hemisphere {
        finite(hemisphere.direction, "nonfinite hemisphere direction")?;
        finite(hemisphere.colour, "nonfinite hemisphere colour")?;
        let last = LIGHT_ROWS - 1;
        directions[last] = [
            -hemisphere.direction[0],
            -hemisphere.direction[1],
            -hemisphere.direction[2],
        ];
        for (channel, column) in columns.iter_mut().enumerate().take(3) {
            column[last] = hemisphere.colour[channel];
        }
    }

    for (channel, column) in columns.iter_mut().enumerate() {
        for value in column.iter_mut() {
            *value *= object.base_colour[channel];
            if !value.is_finite() {
                return Err(unsupported("nonfinite scaled light colour"));
            }
        }
    }

    let colours: [[f32; 4]; LIGHT_ROWS] =
        std::array::from_fn(|light| std::array::from_fn(|channel| columns[channel][light]));

    let mut ambient = [0f32; 4];
    for (channel, value) in ambient.iter_mut().enumerate() {
        *value = object.manager.ambient[channel] * object.base_colour[channel];
    }
    finite(ambient, "nonfinite prepared ambient")?;

    let mut base_colour = object.base_colour;
    if object.limit_alpha && base_colour[3] > PREPARED_ALPHA_LIMIT {
        base_colour[3] = PREPARED_ALPHA_LIMIT;
    }
    Ok(LightState {
        directions,
        colours,
        ambient,
        base_colour,
        rows: object.rows.len(),
    })
}

pub const HALTED_NAME_PREFIXES: [&str; 8] = [
    "WLD_",
    "EVA_",
    "RailCam",
    "AnimCam",
    "BttlCam",
    "FocusDepth",
    "LFlareStr",
    "LGlareStr",
];

pub const DAY_FRAME_NAME_PREFIX: &str = "WLD_";

pub const DAY_FRAME_SLOTS: usize = 32;

pub const LIGHT_INTENSITY_CHANNEL_TYPES: [i16; 3] = [0x30, 0x31, 0x32];

pub const LIGHT_COLOUR_CHANNEL_TYPES: [i16; 3] = [0x33, 0x34, 0x35];

pub const LIGHT_COLOUR_LANE_CHANNEL_TYPES: [i16; 2] = [0x36, 0x37];

/// Whether one file channel type id writes a light field this port models.
#[must_use]
pub fn light_channel_type(type_id: i16) -> bool {
    LIGHT_INTENSITY_CHANNEL_TYPES.contains(&type_id)
        || LIGHT_COLOUR_CHANNEL_TYPES.contains(&type_id)
        || LIGHT_COLOUR_LANE_CHANNEL_TYPES.contains(&type_id)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeLightDrive {
    /// The sixteen-byte FSS node name, NUL-trimmed.
    pub name: String,

    pub intensity: Option<f32>,

    pub colour: [Option<f32>; 3],
}

impl TreeLightDrive {
    /// True when the clip wrote nothing at all for this node, so the authored
    /// record stands.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.intensity.is_none() && self.colour.iter().all(Option::is_none)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightAnimationClock {
    DayFrame,

    MapAnimation,

    ObjectPlay,
}

impl LightAnimationClock {
    #[must_use]
    pub fn for_name(name: &str) -> Self {
        if name.starts_with(DAY_FRAME_NAME_PREFIX) {
            Self::DayFrame
        } else {
            Self::MapAnimation
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::DayFrame => "day-frame",
            Self::MapAnimation => "map-animation",
            Self::ObjectPlay => "object-play",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveLightRate {
    pub name: String,
    pub clock: LightAnimationClock,
    /// The frame the channel was evaluated at.
    pub frame: f32,

    pub intensity: Option<f32>,

    pub colour: Option<[f32; 3]>,

    pub colour_lanes: [Option<f32>; 3],
    /// A channel of one of those types the sampler refused, named rather than
    /// silently treated as absent.
    pub refusals: Vec<String>,
}

/// Every light channel of one map's slot-4 animation at one pair of clocks.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveLightRates {
    /// The supplied controller frame; clock wrappers derive it from ticks.
    pub day_frame: f32,

    pub map_animation_frame: Option<f32>,
    pub lights: Vec<LiveLightRate>,
}

impl LiveLightRates {
    /// Nothing to sample: no slot 4, or an animation the reader refuses.
    #[must_use]
    pub fn none(day_frame: f32, map_animation_frame: Option<f32>) -> Self {
        Self {
            day_frame,
            map_animation_frame,
            lights: Vec::new(),
        }
    }

    /// The entry for one light node name, by exact match.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&LiveLightRate> {
        self.lights.iter().find(|light| light.name == name)
    }

    /// Every refusal, so a caller can report them without walking the rows.
    #[must_use]
    pub fn refusals(&self) -> Vec<String> {
        self.lights
            .iter()
            .flat_map(|light| light.refusals.iter().cloned())
            .collect()
    }

    /// One line for the capture report.
    #[must_use]
    pub fn summary(&self) -> String {
        let rows: Vec<String> = self
            .lights
            .iter()
            .map(|light| {
                format!(
                    "{}={} @{} {}",
                    light.name,
                    light
                        .intensity
                        .map_or_else(|| "-".to_owned(), |value| format!("{value}")),
                    light.frame,
                    light.clock.name(),
                )
            })
            .collect();
        format!(
            "day frame {}, map animation frame {}, {} live light channel(s) [{}]",
            self.day_frame,
            self.map_animation_frame
                .map_or_else(|| "none".to_owned(), |value| format!("{value}")),
            self.lights.len(),
            rows.join(", "),
        )
    }
}

/// A track whose stored name is exactly `name`, the way the controller was
/// attached: the stored bytes are zero-terminated inside a fixed field.
fn light_track_named(track: &lycoris_formats::fas::Track<'_>, name: &str) -> bool {
    let bytes = name.as_bytes();
    track.name.starts_with(bytes) && track.name.get(bytes.len()).copied().unwrap_or(0) == 0
}

fn object_named(object: &lycoris_engine::world::map_object_animation::Frame, name: &str) -> bool {
    let bytes = name.as_bytes();
    object.name.starts_with(bytes) && object.name.get(bytes.len()).copied().unwrap_or(0) == 0
}

pub fn sample_live_light_rates(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
    day_frame: f64,
    map_animation_frame: Option<f32>,
    names: &[&str],
) -> io::Result<LiveLightRates> {
    sample_live_light_rates_with_objects(
        slot4,
        segment_limit,
        limits,
        day_frame,
        map_animation_frame,
        &[],
        names,
    )
}

fn write_light_colour_vector(row: &mut LiveLightRate, value: [f32; 3]) {
    // A later whole-vector controller replaces earlier scalar patches.
    row.colour = Some(value);
    row.colour_lanes = [None; 3];
}

fn write_light_colour_lane(row: &mut LiveLightRate, lane: usize, value: f32) {
    if let Some(slot) = row.colour_lanes.get_mut(lane) {
        *slot = Some(value);
    }
}
pub fn sample_live_light_rates_with_objects(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
    day_frame: f64,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    names: &[&str],
) -> io::Result<LiveLightRates> {
    let day = crate::ambient::ambient_channel_frame(day_frame)?;
    sample_live_light_rates_with_objects_at_frame(
        slot4,
        segment_limit,
        limits,
        day,
        map_animation_frame,
        objects,
        names,
    )
}

/// Direct native background frame; no clock wrapping or tick reconstruction.
#[allow(clippy::too_many_arguments)]
pub fn sample_live_light_rates_with_objects_at_frame(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
    day: f32,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    names: &[&str],
) -> io::Result<LiveLightRates> {
    use lycoris_assets::animation::{Sample, Scratch, sample_channel};
    if !day.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "background light frame is nonfinite",
        ));
    }
    let Some(bytes) = slot4 else {
        return Ok(LiveLightRates::none(day, map_animation_frame));
    };
    let animation = match lycoris_formats::fas::parse(bytes, segment_limit, limits) {
        Ok(Some(animation)) => animation,
        // Classified by `ambient::day_writer`; the engine builds no controller
        // for a package it refuses, so every light keeps its seed.
        Ok(None) | Err(_) => return Ok(LiveLightRates::none(day, map_animation_frame)),
    };
    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    let mut lights: Vec<LiveLightRate> = Vec::new();
    for name in names {
        if lights.iter().any(|light| light.name == *name) {
            continue;
        }
        let mut row: Option<LiveLightRate> = None;
        for track in animation
            .tracks
            .iter()
            .filter(|track| light_track_named(track, name))
        {
            let halt = crate::map_pose::MapTrackClock::for_name(name);
            let played = if halt == crate::map_pose::MapTrackClock::DayFrame {
                // The WLD_ day walk runs after the per-object walk, so it wins.
                None
            } else {
                objects
                    .iter()
                    .find(|object| object_named(object, name))
                    .filter(|object| {
                        object.written_this_run
                            || halt == crate::map_pose::MapTrackClock::Halted
                            || track.script_only()
                    })
            };
            let (clock, frame) = match played {
                Some(object) => (LightAnimationClock::ObjectPlay, object.frame),
                None => match halt {
                    crate::map_pose::MapTrackClock::DayFrame => {
                        (LightAnimationClock::DayFrame, day)
                    }

                    crate::map_pose::MapTrackClock::Halted => continue,
                    crate::map_pose::MapTrackClock::MapAnimation => {
                        if track.script_only() {
                            continue;
                        }
                        match map_animation_frame {
                            Some(frame) => (LightAnimationClock::MapAnimation, frame),
                            None => continue,
                        }
                    }
                },
            };
            let row = row.get_or_insert_with(|| LiveLightRate {
                name: (*name).to_owned(),
                clock,
                frame,
                intensity: None,
                colour: None,
                colour_lanes: [None; 3],
                refusals: Vec::new(),
            });
            row.clock = clock;
            row.frame = frame;
            for channel in &track.channels {
                let intensity = LIGHT_INTENSITY_CHANNEL_TYPES.contains(&channel.type_id);
                let lane = LIGHT_COLOUR_LANE_CHANNEL_TYPES
                    .contains(&channel.type_id)
                    .then(|| usize::from(channel.axis & 0xf));
                if !light_channel_type(channel.type_id) {
                    continue;
                }
                match sample_channel(channel, frame, &mut scratch) {
                    Ok(Sample::Scalar(value)) if intensity => row.intensity = Some(value),

                    Ok(Sample::Scalar(value)) if lane.is_some_and(|lane| lane < 3) => {
                        write_light_colour_lane(row, lane.unwrap(), value);
                    }
                    Ok(Sample::Vector(value)) if !intensity && lane.is_none() => {
                        write_light_colour_vector(row, value);
                    }
                    Ok(_) => {
                        row.refusals.try_reserve(1).map_err(io::Error::other)?;
                        row.refusals.push(format!(
                        "{name}: channel type {} sampled to the wrong shape for the light field \
                         it writes",
                        channel.type_id,
                    ));
                    }
                    Err(error) => {
                        row.refusals.try_reserve(1).map_err(io::Error::other)?;
                        row.refusals
                            .push(format!("{name}: channel type {} {error}", channel.type_id));
                    }
                }
            }
        }
        let Some(row) = row else {
            continue;
        };
        if row.intensity.is_none()
            && row.colour.is_none()
            && row.colour_lanes.iter().all(Option::is_none)
            && row.refusals.is_empty()
        {
            continue;
        }
        lights.try_reserve(1).map_err(io::Error::other)?;
        lights.push(row);
    }
    Ok(LiveLightRates {
        day_frame: day,
        map_animation_frame,
        lights,
    })
}

#[cfg(test)]
#[path = "../tests/unit/lighting/map_light_order_tests.rs"]
mod map_light_order_tests;
#[cfg(test)]
#[path = "../tests/unit/lighting/transpose_tests.rs"]
mod transpose_tests;
