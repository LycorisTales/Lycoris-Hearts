use lycoris_assets::camera::CameraFogRenderFields;
use lycoris_formats::fas;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Offsets inside the `0x20`-byte opcode-4 record, i.e. inside
/// [`crate::ambient::AmbientRecord::unread`] once `0x0C` is subtracted.
pub mod offsets {
    pub const ENABLE: usize = 0x0c;
    pub const MIN: usize = 0x0d;
    pub const MAX: usize = 0x0e;
    pub const COLOUR: usize = 0x10;
    pub const NEAR: usize = 0x14;
    pub const FAR: usize = 0x18;
    /// First byte [`crate::ambient::AmbientRecord::unread`] carries.
    pub const UNREAD_BASE: usize = 0x0c;
}

pub const KIND_AMBIENT_COLOR: u8 = 0xe0;
pub const KIND_FOG_COLOR: u8 = 0xe2;
pub const KIND_FOG_NEAR: u8 = 0xe5;
pub const KIND_FOG_FAR: u8 = 0xe4;

pub const FOG_MAX: f32 = 255.0;

pub const CLEAR_ENVIRONMENT_ALPHA: u8 = 128;

pub const CREATE_TREE_CLEAR_ALPHA: u8 = 127;

/// The six fog fields of one FSS opcode-4 record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FogRecord {
    pub enable: u8,
    /// `+0x0D`, the fog byte at `z1`.
    pub min: u8,
    /// `+0x0E`, the fog byte at `z0`.
    pub max: u8,
    /// `+0x10`, `FOGCOL` as `R | G<<8 | B<<16`.
    pub colour: u32,
    /// `+0x14`, a signed integer distance.
    pub near: i32,
    /// `+0x18`, a signed integer distance.
    pub far: i32,
    /// `+0x0F`, `+0x1A`, `+0x1B` and the high byte of `+0x10`: still unread by
    /// any located handler, kept so the claim stays checkable.
    pub still_unread: [u8; 4],
}

impl FogRecord {
    /// Decode from [`crate::ambient::AmbientRecord::unread`], the sixteen bytes
    /// at `+0x0C`..`+0x1B`.
    pub fn from_unread(unread: &[u8; 16]) -> Self {
        let word = |at: usize| {
            u32::from_le_bytes([unread[at], unread[at + 1], unread[at + 2], unread[at + 3]])
        };
        Self {
            enable: unread[0],
            min: unread[1],
            max: unread[2],
            colour: word(4) & 0x00ff_ffff,
            near: word(8) as i32,
            far: word(12) as i32,
            still_unread: [unread[3], (word(4) >> 24) as u8, unread[14], unread[15]],
        }
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enable != 0
    }

    /// `FOGCOL`'s three bytes.
    #[must_use]
    pub fn colour_bytes(&self) -> [u8; 3] {
        [
            (self.colour & 0xff) as u8,
            ((self.colour >> 8) & 0xff) as u8,
            ((self.colour >> 16) & 0xff) as u8,
        ]
    }

    #[must_use]
    pub fn apply_to_camera(&self) -> CameraFogRenderFields {
        let mut camera = CameraFogRenderFields::from_constructor().attach_data_reset();
        if !self.enabled() {
            return camera;
        }
        camera.set_fog_parameter(
            self.colour,
            f32::from(self.min),
            f32::from(self.max),
            self.near as f32,
            self.far as f32,
        );
        camera.enabled_544 = 1;
        camera
    }
}

#[must_use]
pub fn record_from_seed(seed: &crate::ambient::AmbientSeed) -> Option<FogRecord> {
    seed.effective()
        .map(|record| FogRecord::from_unread(&record.unread))
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChannelValue {
    /// The package carries no track/channel pair the kind table would match.
    Absent,
    Scalar(f32),
    Vector([f32; 3]),
    /// The channel exists and `lycoris_assets::animation` refused it. The seed
    /// stands and the refusal is reported, never silently replaced.
    Refused(String),
    /// The channel exists but its sample is not the shape the handler stores.
    Unexpected(String),
}

impl ChannelValue {
    #[must_use]
    pub fn scalar(&self) -> Option<f32> {
        match self {
            Self::Scalar(value) => Some(*value),
            _ => None,
        }
    }
    #[must_use]
    pub fn vector(&self) -> Option<[f32; 3]> {
        match self {
            Self::Vector(value) => Some(*value),
            _ => None,
        }
    }
    #[must_use]
    pub fn present(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FogDayChannels {
    /// The frame the channels were evaluated at, through
    /// [`crate::ambient::ambient_channel_frame`].
    pub frame: f32,
    /// Independent native fog colour/control argument.
    pub colour_control_frame: Option<f32>,
    pub colour: ChannelValue,
    pub near_rate: ChannelValue,
    pub far_rate: ChannelValue,
}

impl FogDayChannels {
    #[must_use]
    pub fn none(frame: f32) -> Self {
        Self {
            frame,
            colour_control_frame: Some(frame),
            colour: ChannelValue::Absent,
            near_rate: ChannelValue::Absent,
            far_rate: ChannelValue::Absent,
        }
    }
    #[must_use]
    pub fn any(&self) -> bool {
        self.colour.present() || self.near_rate.present() || self.far_rate.present()
    }
}

fn track_named(track: &fas::Track<'_>, name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() >= 16 || track.name.len() < bytes.len() {
        return false;
    }
    track.name.starts_with(bytes) && track.name.get(bytes.len()).copied().unwrap_or(0) == 0
}

fn sample_slot(
    animation: &fas::Animation<'_>,
    scratch: &mut lycoris_assets::animation::Scratch,
    frame: Option<f32>,
    name: &str,
    kind: u8,
) -> ChannelValue {
    use lycoris_assets::animation::{Sample, sample_channel};
    for track in &animation.tracks {
        if !track_named(track, name) {
            continue;
        }
        for channel in &track.channels {
            if channel.slot != kind || channel.axis & 0xf != 0 {
                continue;
            }
            let Some(frame) = frame else {
                return ChannelValue::Refused(format!(
                    "{name}: native playing-animation slot zero is unavailable"
                ));
            };
            return match sample_channel(channel, frame, scratch) {
                Ok(Sample::Scalar(value)) => ChannelValue::Scalar(value),
                Ok(Sample::Vector(value)) => ChannelValue::Vector(value),
                Ok(_) => ChannelValue::Unexpected(format!(
                    "{name}: channel type {} sampled to neither a scalar nor a vector",
                    channel.type_id
                )),
                Err(error) => ChannelValue::Refused(error.to_string()),
            };
        }
    }
    ChannelValue::Absent
}

/// Slot 4 is a vector controller whose result is converted immediately to the
/// camera/environment bytes. That conversion exposes the supplied PCSX2
/// profile's per-operation rounding, so it uses the shared finite vector
/// evaluator rather than the general host-arithmetic animation sampler.
fn sample_colour_slot(animation: &fas::Animation<'_>, frame: Option<f32>) -> ChannelValue {
    use lycoris_assets::animation::{SampleError, sample_vector_channel_fog_profile};
    for track in &animation.tracks {
        if !track_named(track, "FogColor") {
            continue;
        }
        for channel in &track.channels {
            if channel.slot != KIND_FOG_COLOR || channel.axis & 0xf != 0 {
                continue;
            }
            let Some(frame) = frame else {
                return ChannelValue::Refused(
                    "FogColor: native playing-animation slot zero is unavailable".into(),
                );
            };
            return match sample_vector_channel_fog_profile(channel, frame) {
                Ok(value) => ChannelValue::Vector(value),
                Err(SampleError::Refused(reason)) => ChannelValue::Refused(reason.to_string()),
                Err(SampleError::Storage) => {
                    ChannelValue::Refused("FogColor exact sampler storage failure".into())
                }
            };
        }
    }
    ChannelValue::Absent
}

pub fn sample_day_fog(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    day_frame: f64,
) -> io::Result<FogDayChannels> {
    // Recover the integer input already promised by ambient_channel_frame's
    // public contract, then perform the supplied capture profile's `div.s`
    // from that integer source. The simulation path retains this word directly.
    let host_frame = crate::ambient::ambient_channel_frame(day_frame)?;
    let ticks = (f64::from(host_frame) * crate::map_scene::DAY_FRAME_TICKS).round() as u32;
    let frame = lycoris_assets::animation::fog_profile_day_frame(ticks);
    sample_fog_at_frames(slot4, segment_limit, limits, frame, frame)
}

/// Keep native distance and colour/control frames distinct. The colour
/// evaluator retains its explicit qualified domain; no wrapped fallback.
pub fn sample_fog_at_frames(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    distance_frame: f32,
    colour_control_frame: impl Into<Option<f32>>,
) -> io::Result<FogDayChannels> {
    let colour_control_frame = colour_control_frame.into();
    if !distance_frame.is_finite() || colour_control_frame.is_some_and(|f| !f.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fog controller frame is nonfinite",
        ));
    }
    let absent = || FogDayChannels {
        colour_control_frame,
        ..FogDayChannels::none(distance_frame)
    };
    let Some(bytes) = slot4 else {
        return Ok(absent());
    };
    let animation = match fas::parse(bytes, segment_limit, limits) {
        Ok(Some(animation)) => animation,
        Ok(None) | Err(_) => return Ok(absent()),
    };
    let mut scratch = lycoris_assets::animation::Scratch::new();
    scratch.prepare(&animation)?;
    Ok(FogDayChannels {
        frame: distance_frame,
        colour_control_frame,
        colour: sample_colour_slot(&animation, colour_control_frame),
        near_rate: sample_slot(
            &animation,
            &mut scratch,
            colour_control_frame,
            "FogNear",
            KIND_FOG_NEAR,
        ),
        far_rate: sample_slot(
            &animation,
            &mut scratch,
            colour_control_frame,
            "FogFar",
            KIND_FOG_FAR,
        ),
    })
}

#[must_use]
pub fn environment_colour_bytes(colour: [f32; 3]) -> [u8; 3] {
    std::array::from_fn(|lane| {
        let value = colour[lane];
        // The exact f32 product fits in f64. Integer truncation of that exact
        // product is the same as the EE's `mul.s` RTZ followed by `cvt.w.s`.
        if value
            .partial_cmp(&0.0)
            .is_none_or(std::cmp::Ordering::is_lt)
        {
            0
        } else if value >= 1.0 {
            255
        } else {
            (f64::from(value) * 255.0) as u8
        }
    })
}

#[must_use]
pub fn pack_environment(colour: [f32; 3]) -> u32 {
    let bytes = environment_colour_bytes(colour);
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

#[must_use]
pub fn volume_fade(a: f32, b: f32, z: f32) -> Option<f32> {
    if !z.is_finite() || z <= 0.0 || !a.is_finite() || !b.is_finite() {
        return None;
    }
    let value = (a + b / z) / FOG_MAX;
    value.is_finite().then(|| value.clamp(0.0, 1.0))
}

#[must_use]
pub fn fade_volume_colour(base: [u8; 3], fog_colour: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|lane| {
        let value = f32::from(base[lane]) * t + f32::from(fog_colour[lane]) * (1.0 - t);
        // The R5900 unsigned conversion truncates toward zero; `t` is already
        // clamped to [0, 1] so the result cannot leave 0..=255.
        value.clamp(0.0, 255.0) as u8
    })
}

/// Where a resolved [`FogState`] came from, for a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FogSource {
    NoRecord,
    /// A record whose `+0x0C` is zero: this map draws no fog.
    RecordDisabled,
    /// The record's authored parameters, with no live `FogColor`/`FogNear`/
    /// `FogFar` channel to rewrite them.
    AuthoredRecord,

    DayChannels,
}

impl FogSource {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NoRecord => "no-record",
            Self::RecordDisabled => "record-disabled",
            Self::AuthoredRecord => "authored-record",
            Self::DayChannels => "day-channels",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentSource {
    MapInstall,

    DayChannel,

    ColourAnimation,
}

impl EnvironmentSource {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::MapInstall => "map-install",
            Self::DayChannel => "day-channel",
            Self::ColourAnimation => "colour-animation",
        }
    }
}

/// The engine's fog state for one tick: the camera fields plus the report.
#[derive(Debug, Clone, PartialEq)]
pub struct FogState {
    pub camera: CameraFogRenderFields,
    pub record: Option<FogRecord>,
    pub channels: FogDayChannels,
    pub source: FogSource,

    pub environment_colour: u32,
    pub environment_source: EnvironmentSource,
    /// Channel refusals and unexpected shapes, in slot order.
    pub notes: Vec<String>,
}

impl FogState {
    pub fn apply_event_colour(&mut self, last: Option<u32>, active: bool) {
        if !active && self.environment_source == EnvironmentSource::DayChannel {
            return;
        }
        if let Some(colour) = last {
            self.camera.colour_540 = colour;
            self.environment_colour = colour;
            self.environment_source = EnvironmentSource::ColourAnimation;
        }
    }

    pub fn resolve(record: Option<FogRecord>, channels: FogDayChannels) -> io::Result<Self> {
        Self::resolve_with_anim(record, channels, None)
    }

    pub fn resolve_with_anim(
        record: Option<FogRecord>,
        channels: FogDayChannels,
        anim: Option<[f32; 3]>,
    ) -> io::Result<Self> {
        let mut notes = Vec::new();
        let mut camera = match record {
            Some(record) => record.apply_to_camera(),
            None => CameraFogRenderFields::from_constructor().attach_data_reset(),
        };
        let mut source = match record {
            None => FogSource::NoRecord,
            Some(record) if !record.enabled() => FogSource::RecordDisabled,
            Some(_) => FogSource::AuthoredRecord,
        };
        for (label, value) in [
            ("FogColor", &channels.colour),
            ("FogNear", &channels.near_rate),
            ("FogFar", &channels.far_rate),
        ] {
            match value {
                ChannelValue::Refused(reason) => {
                    notes.try_reserve(1).map_err(io::Error::other)?;
                    notes.push(format!("{label}: {reason}"));
                }
                ChannelValue::Unexpected(reason) => {
                    notes.try_reserve(1).map_err(io::Error::other)?;
                    notes.push(reason.clone());
                }
                _ => {}
            }
        }

        let installed = anim.or_else(|| channels.colour.vector());
        let (environment_colour, environment_source) = match (anim, channels.colour.vector()) {
            (Some(colour), _) => (pack_environment(colour), EnvironmentSource::ColourAnimation),
            (None, Some(colour)) => (pack_environment(colour), EnvironmentSource::DayChannel),
            // No call at all: the clear keeps the map install's own word.
            (None, None) => (
                record.map_or(0, |record| record.colour),
                EnvironmentSource::MapInstall,
            ),
        };
        if let Some(colour) = installed {
            camera.colour_540 = pack_environment(colour);
        }
        if let Some(rate) = channels.near_rate.scalar() {
            camera.set_fog_near_rate(rate);
        }
        if let Some(rate) = channels.far_rate.scalar() {
            camera.set_fog_far_rate(rate);
        }
        if channels.any() && source == FogSource::AuthoredRecord {
            source = FogSource::DayChannels;
        }
        Ok(Self {
            camera,
            record,
            channels,
            source,
            environment_colour,
            environment_source,
            notes,
        })
    }

    #[must_use]
    pub fn clear_colour(&self) -> ([u8; 3], u8) {
        (
            [
                (self.environment_colour & 0xff) as u8,
                ((self.environment_colour >> 8) & 0xff) as u8,
                ((self.environment_colour >> 16) & 0xff) as u8,
            ],
            match self.environment_source {
                EnvironmentSource::MapInstall => CREATE_TREE_CLEAR_ALPHA,
                _ => CLEAR_ENVIRONMENT_ALPHA,
            },
        )
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.camera.enabled_544 != 0
    }

    #[must_use]
    pub fn coefficients(&self) -> (f32, f32) {
        (self.camera.coefficient_a_548, self.camera.coefficient_b_54c)
    }

    #[must_use]
    pub fn colour_bytes(&self) -> [u8; 3] {
        self.camera.colour_bytes()
    }

    /// One line for a capture report.
    #[must_use]
    pub fn summary(&self) -> String {
        let [r, g, b] = self.colour_bytes();
        let ([cr, cg, cb], alpha) = self.clear_colour();
        let clear = format!(
            "clear {} ({cr}, {cg}, {cb}) alpha {alpha}",
            self.environment_source.name()
        );
        if !self.enabled() {
            return format!(
                "fog {} (off), FOGCOL ({r}, {g}, {b}), {clear}",
                self.source.name()
            );
        }
        let (a, coefficient_b) = self.coefficients();
        format!(
            "fog {} min {} max {} near {} far {} rates {}/{} -> F = {a} + {coefficient_b}/z, \
             FOGCOL ({r}, {g}, {b}), {clear}",
            self.source.name(),
            self.camera.min_564,
            self.camera.max_560,
            self.camera.near_55c,
            self.camera.far_558,
            self.camera.near_rate_554,
            self.camera.far_rate_550,
        )
    }
}

/// VU1's per-vertex fog byte: `trunc(clamp(A + B/w, 0, 255))`.
///
/// `w` is the clip-space `w` the `DIV Q, vf0.w, vf24.w` at slot `0x1AA`
/// inverts, which for this projection is the view depth. A non-positive or
/// non-finite `w` has no engine counterpart here — VU division saturates and
/// this pass never draws such a vertex, because `near_clip` has already
/// rejected it — so it is reported as `None` rather than given a value.
#[must_use]
pub fn vertex_f(a: f32, b: f32, w: f32) -> Option<u8> {
    if !w.is_finite() || w <= 0.0 || !a.is_finite() || !b.is_finite() {
        return None;
    }
    let value = a + b / w;
    if !value.is_finite() {
        return None;
    }
    // MINIi.w against 255.0, then MAXx.w against vf0.x = 0.0, then FTOI4's
    // truncation toward zero; the GS reads bits 4..11, which divides the 16 out.
    // `clamp` is the same pair here because `value` is already known finite.
    let clamped = value.clamp(0.0, FOG_MAX);
    Some(clamped as u8)
}

/// `Cv = (C * F + FOGCOL * (255 - F)) >> 8`, one channel, GS User's Manual.
#[must_use]
pub fn blend_channel(colour: u8, fog_colour: u8, f: u8) -> u8 {
    let product = u32::from(colour) * u32::from(f) + u32::from(fog_colour) * (255 - u32::from(f));
    // The sum's ceiling is 255*255 + 255*255 = 130_050, so the shift cannot
    // leave more than 508 and the byte cast below would be lossy; clamp the
    // way every GS colour stage does instead of wrapping.
    (product >> 8).min(255) as u8
}

/// PCSX2's software rasteriser writes the same operation as
/// `FOGCOL + (((C - FOGCOL) * F) >> 8)` (`GSDrawScanline.cpp` `rb =
/// frb.lerp16<0>(rb, fog)` with `GSVector4i::lerp16`/`modulate16`). Kept so the
/// difference against [`blend_channel`] is measured, not asserted.
#[must_use]
pub fn blend_channel_lerp(colour: u8, fog_colour: u8, f: u8) -> u8 {
    let base = i32::from(fog_colour);
    let delta = (i32::from(colour) - base) * i32::from(f);
    (base + (delta >> 8)).clamp(0, 255) as u8
}

/// [`blend_channel`] over RGB. Alpha is never fogged: the GS fog stage writes
/// the three colour lanes only.
#[must_use]
pub fn blend(colour: [u8; 3], fog_colour: [u8; 3], f: u8) -> [u8; 3] {
    std::array::from_fn(|lane| blend_channel(colour[lane], fog_colour[lane], f))
}

pub fn package_enables_fog(
    segments: &[lycoris_formats::chain::Segment<'_>],
    max_nodes: usize,
    max_commands: usize,
) -> io::Result<Option<bool>> {
    let seed = crate::ambient::seed_from_package(segments, max_nodes, max_commands)?;
    Ok(record_from_seed(&seed).map(|record| record.enabled()))
}

/// A record shorter than the opcode-4 payload is a decode error, not a default.
pub fn record_from_payload(payload: &[u8]) -> io::Result<FogRecord> {
    let unread: [u8; 16] = payload
        .get(offsets::UNREAD_BASE..offsets::UNREAD_BASE + 16)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| invalid("FSS opcode-4 record is too short for its fog fields"))?;
    Ok(FogRecord::from_unread(&unread))
}
