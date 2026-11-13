use lycoris_formats::{chain::Segment, reader::Reader, ssf};
use std::io;

/// The FSS command-stream opcode that carries the authored map ambient.
pub const OPCODE: u32 = 4;

pub const RECORD_BYTES: usize = 0x20;

pub const NODE_KIND: u8 = 0x0b;

pub const CONSTRUCTED: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

pub const FORCED_SCALE_FLAGS: u16 = 0x01c0;
/// Controller-table entries whose handlers write the light manager's ambient.
pub const AMBIENT_CHANNEL_TYPES: [i16; 3] = [0x4f, 0x50, 0x51];

/// Default day frame when none is supplied: zero (midnight). This is an explicit application
/// default, not a recovered startup clock value.
pub const DEFAULT_DAY_FRAME: f64 = 0.0;

pub const DAY_CLOCK_MODULUS: u32 = 0x004F_1A00;

pub const DAY_FRAME_TICKS_BITS: u32 = 0x472A_2B00;

pub fn ambient_channel_frame(day_frame: f64) -> io::Result<f32> {
    if !day_frame.is_finite() {
        return Err(invalid("day frame is not finite"));
    }
    let ticks = (day_frame.rem_euclid(crate::map_scene::DAY_FRAMES)
        * crate::map_scene::DAY_FRAME_TICKS)
        .round();

    Ok(ticks as f32 / f32::from_bits(DAY_FRAME_TICKS_BITS))
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// One decoded FSS opcode-4 record, with every byte the handler does not read
/// preserved rather than dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbientRecord {
    /// Index of the `FSS\0` segment the record was found in.
    pub segment_index: usize,
    /// Offset of the opcode word inside that segment.
    pub offset: usize,
    /// Words 0x00, 0x04 and 0x08 as stored, so a negative zero survives.
    pub colour_bits: [u32; 3],
    /// Bytes 0x0C..0x1B. **Nothing reads these**; they are non-zero and vary
    /// between authoring families.
    pub unread: [u8; 16],
    /// Word 0x1C, whole.
    pub kind_word: u32,

    pub authored_scale_flags: bool,
}

impl AmbientRecord {
    /// Decode one `0x20`-byte opcode-4 payload.
    ///
    /// A word-0x1C low byte other than [`NODE_KIND`] is **not** an error here:
    /// the handler stores the ambient before it makes that test, so the colour
    /// is still the value the manager holds. It is reported instead, through
    /// [`Self::accepted_by_create_tree`].
    pub fn decode(payload: &[u8], segment_index: usize, offset: usize) -> io::Result<Self> {
        if payload.len() < RECORD_BYTES {
            return Err(invalid("FSS opcode-4 ambient record is truncated"));
        }
        let reader = Reader::new(payload);
        let mut colour_bits = [0u32; 3];
        for (lane, value) in colour_bits.iter_mut().enumerate() {
            *value = reader.u32(lane * 4).map_err(invalid)?;
        }
        let unread = reader.array::<16>(0x0c).map_err(invalid)?;
        let kind_word = reader.u32(0x1c).map_err(invalid)?;
        Ok(Self {
            segment_index,
            offset,
            colour_bits,
            unread,
            kind_word,
            authored_scale_flags: ((kind_word >> 8) & 0xff) == 1,
        })
    }

    pub fn node_kind(&self) -> u8 {
        (self.kind_word & 0xff) as u8
    }

    pub fn accepted_by_create_tree(&self) -> bool {
        self.node_kind() == NODE_KIND
    }

    /// The colour after the handler's three `c.lt.s`/`mov.s f0` clamps.
    ///
    /// The comparison is `value < 0`, so a stored negative zero is **not**
    /// replaced and keeps its sign, exactly as the branch leaves it.
    pub fn colour(&self) -> io::Result<[f32; 3]> {
        let mut result = [0f32; 3];
        for (lane, value) in result.iter_mut().enumerate() {
            let stored = f32::from_bits(self.colour_bits[lane]);
            if stored.is_nan() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "nonfinite authored ambient lane",
                ));
            }
            *value = if stored < 0.0 { 0.0 } else { stored };
        }
        Ok(result)
    }

    pub fn scale_flag_mode(&self) -> lycoris_assets::transform::ScaleFlagMode {
        if self.authored_scale_flags {
            lycoris_assets::transform::ScaleFlagMode::Authored
        } else {
            lycoris_assets::transform::ScaleFlagMode::ForceInherit
        }
    }
}

/// Every opcode-4 record a slot-3 package carries, in chain order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AmbientSeed {
    pub records: Vec<AmbientRecord>,

    pub authored_scale_flags: bool,
}

impl AmbientSeed {
    pub fn effective(&self) -> Option<&AmbientRecord> {
        self.records.last()
    }

    pub fn manager_310(&self) -> io::Result<[f32; 4]> {
        match self.effective() {
            None => Ok(CONSTRUCTED),
            Some(record) => {
                let colour = record.colour()?;
                Ok([colour[0], colour[1], colour[2], CONSTRUCTED[3]])
            }
        }
    }

    /// The scale-flag policy the whole tree load runs under.
    pub fn scale_flag_mode(&self) -> lycoris_assets::transform::ScaleFlagMode {
        if self.authored_scale_flags {
            lycoris_assets::transform::ScaleFlagMode::Authored
        } else {
            lycoris_assets::transform::ScaleFlagMode::ForceInherit
        }
    }

    pub fn refused_by_create_tree(&self) -> Vec<&AmbientRecord> {
        self.records
            .iter()
            .filter(|record| !record.accepted_by_create_tree())
            .collect()
    }
}

/// Walk one already parsed FSS tree's command stream for opcode-4 records.
pub fn seed_from_tree(
    tree: &ssf::Tree<'_>,
    segment_index: usize,
    seed: &mut AmbientSeed,
) -> io::Result<()> {
    for command in &tree.commands {
        if command.opcode != OPCODE {
            continue;
        }
        let record = AmbientRecord::decode(command.payload, segment_index, command.offset)?;
        seed.authored_scale_flags |= record.authored_scale_flags;
        seed.records.try_reserve(1).map_err(io::Error::other)?;
        seed.records.push(record);
    }
    Ok(())
}

/// Every opcode-4 record of a decoded slot-3 chain, in chain then stream order.
pub fn seed_from_package(
    segments: &[Segment<'_>],
    max_nodes: usize,
    max_commands: usize,
) -> io::Result<AmbientSeed> {
    let mut seed = AmbientSeed::default();
    for (index, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = ssf::parse(segment, max_nodes, max_commands)?;
        seed_from_tree(&tree, index, &mut seed)?;
    }
    Ok(seed)
}

/// One channel of the slot-4 animation that writes the light manager's ambient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbientChannel {
    pub track: String,
    /// The channel's type word (offset 0x04), one of [`AMBIENT_CHANNEL_TYPES`].
    pub type_id: i16,

    pub slot: u8,

    pub axis: u8,
    pub keys: usize,

    pub script_only: bool,
}

/// What slot 4 does to the authored seed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DayWriter {
    /// The archive has no slot 4, or the caller supplied none.
    NoSlot,

    NotAnAnimation,

    Refused {
        reason: String,
    },
    /// A live animation with no ambient channel: the seed holds at every hour.
    NoAmbientChannel {
        tracks: usize,
        channels: usize,
    },
    /// A live ambient channel. The day clock rewrites the manager ambient every
    /// tick and no FAS sampler is available here, so no ambient can be claimed.
    Present {
        channels: Vec<AmbientChannel>,
    },
}

impl DayWriter {
    pub fn seed_holds(&self) -> bool {
        !matches!(self, Self::Present { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            Self::NoSlot => "no slot 4".to_owned(),
            Self::NotAnAnimation => "slot 4 carries no HFAS header".to_owned(),
            Self::Refused { reason } => format!("slot 4 refused by controller creation: {reason}"),
            Self::NoAmbientChannel { tracks, channels } => format!(
                "slot 4 animation has {tracks} tracks and {channels} channels, none of type 0x4F/0x50/0x51"
            ),
            Self::Present { channels } => format!(
                "slot 4 carries {} ambient channel(s): {}",
                channels.len(),
                channels
                    .iter()
                    .map(|channel| format!(
                        "{} type {:#04x} selector {:#04x} axis {:#04x}, {} keys, evaluated at the day frame by back ground process (file script_only bit {})",
                        channel.track,
                        channel.type_id,
                        channel.slot,
                        channel.axis,
                        channel.keys,
                        u8::from(channel.script_only)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// Classify a decoded slot-4 buffer without sampling anything.
pub fn day_writer(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
) -> io::Result<DayWriter> {
    let Some(bytes) = slot4 else {
        return Ok(DayWriter::NoSlot);
    };
    let segments = match lycoris_formats::chain::segments(bytes, segment_limit) {
        Ok(segments) => segments,
        Err(error) => {
            return Ok(DayWriter::Refused {
                reason: error.to_string(),
            });
        }
    };
    if !lycoris_formats::fas::is_animation(&segments) {
        return Ok(DayWriter::NotAnAnimation);
    }
    let animation = match lycoris_formats::fas::parse(bytes, segment_limit, limits) {
        Ok(Some(animation)) => animation,
        Ok(None) => return Ok(DayWriter::NotAnAnimation),
        Err(error) => {
            return Ok(DayWriter::Refused {
                reason: error.to_string(),
            });
        }
    };
    let mut channels = Vec::new();
    for track in &animation.tracks {
        for channel in &track.channels {
            if !AMBIENT_CHANNEL_TYPES.contains(&channel.type_id) {
                continue;
            }
            channels.try_reserve(1).map_err(io::Error::other)?;
            channels.push(AmbientChannel {
                track: String::from_utf8_lossy(track.name_bytes()).into_owned(),
                type_id: channel.type_id,
                slot: channel.slot,
                axis: channel.axis,
                keys: channel.keys.len(),
                script_only: track.script_only(),
            });
        }
    }
    if channels.is_empty() {
        return Ok(DayWriter::NoAmbientChannel {
            tracks: animation.tracks.len(),
            channels: animation.channel_count(),
        });
    }
    Ok(DayWriter::Present { channels })
}

/// One ambient channel [`lycoris_assets::animation`] would not sample.
///
/// Every variant of `animation::Refusal` names engine behaviour that module
/// does not reproduce — wrap nibble 6, nibble 5 on a `Q` channel, a
/// non-numeric or undecoded key store, or a channel with no control points.
/// A refusal keeps the seed standing and keeps the reduced-effects row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRefusal {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelSample {
    /// The supplied controller frame; clock wrappers derive it from ticks.
    pub frame: f32,

    pub colour: Option<[f32; 3]>,
    /// Types `0x50`/`0x51`: one lane each, clamped at zero.
    pub lanes: [Option<f32>; 3],
    pub refusals: Vec<ChannelRefusal>,
}

impl ChannelSample {
    /// True when no ambient handler produced a value at this frame.
    pub fn is_empty(&self) -> bool {
        self.colour.is_none() && self.lanes.iter().all(Option::is_none)
    }

    /// True when every ambient channel of the package sampled cleanly, so the
    /// result is the manager's state and not a partial reading.
    pub fn accepted(&self) -> bool {
        self.refusals.is_empty() && !self.is_empty()
    }

    pub fn apply(&self, seed: [f32; 4]) -> [f32; 4] {
        let mut out = seed;
        if let Some(colour) = self.colour {
            out[0] = colour[0];
            out[1] = colour[1];
            out[2] = colour[2];
        }
        for (lane, value) in self.lanes.iter().enumerate() {
            if let (Some(value), Some(slot)) = (value, out.get_mut(lane)) {
                *slot = *value;
            }
        }
        out
    }
}

pub fn sample_day_channels(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
    day_frame: f64,
) -> io::Result<Option<ChannelSample>> {
    sample_channels_at_frame(
        slot4,
        segment_limit,
        limits,
        ambient_channel_frame(day_frame)?,
    )
}

/// Direct controller frame. No 120-frame wrapping or tick recovery;
/// each selected SAF channel applies its own authored before/after modes.
pub fn sample_channels_at_frame(
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: lycoris_formats::fas::Limits,
    frame: f32,
) -> io::Result<Option<ChannelSample>> {
    use lycoris_assets::animation;
    if !frame.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ambient frame is nonfinite",
        ));
    }
    let Some(bytes) = slot4 else {
        return Ok(None);
    };
    let animation = match lycoris_formats::fas::parse(bytes, segment_limit, limits) {
        Ok(Some(animation)) => animation,
        // A package the reader refuses is `DayWriter::Refused`/`NotAnAnimation`
        // already; the engine builds no controller for it and the seed stands.
        Ok(None) | Err(_) => return Ok(None),
    };
    if !animation::has_ambient_channel(&animation) {
        return Ok(None);
    }
    let mut pose = animation::Pose::prepare(&animation)?;
    let mut scratch = animation::Scratch::new();
    scratch.prepare(&animation)?;
    animation::sample_into(&animation, frame, true, &mut pose, &mut scratch)?;
    let mut refusals = Vec::new();
    for row in pose
        .refusals()
        .iter()
        .filter(|row| AMBIENT_CHANNEL_TYPES.contains(&row.type_id))
    {
        refusals.try_reserve(1).map_err(io::Error::other)?;
        refusals.push(ChannelRefusal {
            track: row.track,
            channel: row.channel,
            type_id: row.type_id,
            reason: row.reason.message().to_owned(),
        });
    }
    Ok(Some(ChannelSample {
        frame,
        colour: pose.ambient_colour(),
        lanes: pose.ambient_lanes(),
        refusals,
    }))
}

/// The world-clock band an explicit day frame selects, named for a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedBand {
    /// Index into the schedule list handed to [`MapAmbient::resolve`].
    pub schedule: usize,
    /// The slot-2 script slot the schedule came from.
    pub script: usize,
    pub band: usize,
    /// Marker key: seconds into the game day.
    pub second: u32,
}

/// Where the ambient quadword came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbientSource {
    Constructed,

    AuthoredSeed,

    DayChannel,
    /// The mutable background/environment save owner.
    RetainedEnvironment,
    /// An ambient channel rewrites the manager ambient every tick and the sampler refused
    /// it at this frame. The seed is reported but is **not** engine state.
    DayClockUndecoded,
    /// The operator named the value on the command line.
    Substituted,
}

impl AmbientSource {
    /// True when the value came out of the archive rather than out of an
    /// operator or a placeholder.
    pub fn engine_derived(self) -> bool {
        matches!(
            self,
            Self::Constructed | Self::AuthoredSeed | Self::DayChannel | Self::RetainedEnvironment
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Constructed => "constructed",
            Self::AuthoredSeed => "authored-seed",
            Self::DayChannel => "day-channel",
            Self::RetainedEnvironment => "retained-environment",
            Self::DayClockUndecoded => "day-clock-undecoded",
            Self::Substituted => "substituted",
        }
    }
}

/// The manager ambient one map holds at one explicit day frame.
#[derive(Debug, Clone)]
pub struct MapAmbient {
    pub seed: AmbientSeed,
    pub writer: DayWriter,
    /// The `0..120` frame the band and any sampler would be evaluated at.
    pub day_frame: f64,
    /// World-clock second `day_frame` names, through the integer tick.
    pub day_second: f64,
    pub schedules: usize,
    pub bands: usize,
    pub band: Option<SelectedBand>,
    /// The slot-4 ambient channels at [`Self::day_frame`], when the package
    /// carries any. `None` is "nothing to sample", not "nothing sampled".
    pub channel: Option<ChannelSample>,
    /// The light manager's ambient colour.
    pub manager_310: [f32; 4],
    /// The opcode-4 seed alone, before the channel overwrote it. Kept so a
    /// report can show both halves rather than only the product.
    pub seed_310: [f32; 4],
    pub source: AmbientSource,
}

impl MapAmbient {
    /// Compose the seed, the slot-4 writer and the world-clock band.
    ///
    /// `schedules` is [`crate::map_scene::DaySchedule`] in slot order; the band
    /// is chosen with [`crate::map_scene::DaySchedule::band_at_day_frame`], so
    /// the integer-tick recovery `round(frame * 43563)` applies and an exact
    /// band edge selects its own band rather than the previous one.
    pub fn resolve(
        seed: AmbientSeed,
        writer: DayWriter,
        schedules: &[crate::map_scene::DaySchedule],
        day_frame: f64,
    ) -> io::Result<Self> {
        Self::resolve_with_channel(seed, writer, schedules, day_frame, None)
    }

    pub fn resolve_with_channel(
        seed: AmbientSeed,
        writer: DayWriter,
        schedules: &[crate::map_scene::DaySchedule],
        day_frame: f64,
        channel: Option<ChannelSample>,
    ) -> io::Result<Self> {
        let seed_310 = seed.manager_310()?;
        let accepted = channel.as_ref().is_some_and(ChannelSample::accepted);
        let manager_310 = match (&channel, accepted) {
            (Some(sample), true) => sample.apply(seed_310),
            _ => seed_310,
        };
        let source = if accepted {
            AmbientSource::DayChannel
        } else if !writer.seed_holds() {
            AmbientSource::DayClockUndecoded
        } else if seed.effective().is_some() {
            AmbientSource::AuthoredSeed
        } else {
            AmbientSource::Constructed
        };
        // The last schedule that selects a band at this frame; the walk is in
        // slot order and every schedule is reported by count either way.
        let mut band = None;
        for (index, schedule) in schedules.iter().enumerate() {
            if let Some(chosen) = schedule.band_at_day_frame(day_frame) {
                let second = schedule
                    .bands
                    .get(chosen)
                    .ok_or_else(|| invalid("day band index outside the schedule"))?
                    .second;
                band = Some(SelectedBand {
                    schedule: index,
                    script: schedule.script,
                    band: chosen,
                    second,
                });
            }
        }
        Ok(Self {
            seed,
            writer,
            day_frame,
            day_second: crate::map_scene::day_frame_second(day_frame),
            schedules: schedules.len(),
            bands: schedules.iter().map(|schedule| schedule.bands.len()).sum(),
            band,
            channel,
            manager_310,
            seed_310,
            source,
        })
    }

    pub fn selected(&self, hemisphere_390: Option<[f32; 4]>) -> [f32; 4] {
        hemisphere_390.unwrap_or(self.manager_310)
    }

    pub fn engine_derived(&self) -> bool {
        self.source.engine_derived()
    }

    /// One line for a capture report.
    pub fn summary(&self) -> String {
        let colour = self.manager_310;
        let band = match self.band {
            None => "no world-clock band".to_owned(),
            Some(band) => format!(
                "script {} band {} at {}s ({:02}:{:02})",
                band.script,
                band.band,
                band.second,
                band.second / 3600,
                (band.second / 60) % 60
            ),
        };
        let refused = self.seed.refused_by_create_tree();
        let warning = if refused.is_empty() {
            String::new()
        } else {
            format!(
                "; WARNING: {} record(s) carry +0x1C low byte {:#04x} instead of {NODE_KIND:#04x}, so the scene tree is not created and this map is abandoned",
                refused.len(),
                refused.first().map_or(0, |record| record.node_kind())
            )
        };
        let scale_flags = if self.seed.authored_scale_flags {
            "authored"
        } else {
            "forced-inherit"
        };
        let writer = self.writer.describe();

        let sampled = match &self.channel {
            None => String::new(),
            Some(sample) => {
                let refused = if sample.refusals.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", REFUSED: {}",
                        sample
                            .refusals
                            .iter()
                            .map(|row| format!(
                                "track {} channel {} type {:#04x}: {}",
                                row.track, row.channel, row.type_id, row.reason
                            ))
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                };
                format!(
                    "; slot-4 ambient channel at background animation frame {}: colour {:?}, lanes {:?} over seed [{}, {}, {}]{refused}",
                    sample.frame,
                    sample.colour,
                    sample.lanes,
                    self.seed_310[0],
                    self.seed_310[1],
                    self.seed_310[2],
                )
            }
        };
        format!(
            "ambient colour = [{}, {}, {}, {}] ({}), day frame {} = {}s, {} schedule(s) with {} band(s), {band}; the scene's authored scale flag is {} so the standard parameters use {scale_flags} scale flags; {writer}{sampled}{warning}",
            colour[0],
            colour[1],
            colour[2],
            colour[3],
            self.source.name(),
            self.day_frame,
            self.day_second,
            self.schedules,
            self.bands,
            u8::from(self.seed.authored_scale_flags),
        )
    }
}

#[cfg(test)]
#[path = "../tests/unit/ambient/tests.rs"]
mod tests;
