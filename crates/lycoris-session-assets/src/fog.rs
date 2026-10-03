use lycoris_assets::animation::{fog_profile_day_frame, sample_vector_channel_fog_profile};
use lycoris_formats::fas::{self, Channel, Keys};
use std::{borrow::Cow, io, mem::size_of};

pub(crate) fn map_install_colour(scene: Option<&[u8]>) -> io::Result<Option<u32>> {
    let Some(scene) = scene else {
        return Ok(None);
    };
    let mut colour = None;
    for segment in lycoris_formats::chain::segments(scene, crate::SEGMENT_LIMIT)? {
        if segment.magic != *b"FSS\0" {
            continue;
        }
        let tree = lycoris_formats::ssf::parse(
            &segment,
            crate::SCENE_NODE_LIMIT,
            crate::SCENE_NODE_LIMIT,
        )?;
        for command in &tree.commands {
            if command.opcode == 4 {
                let bytes = command.payload.get(0x10..0x14).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "truncated map environment record",
                    )
                })?;
                colour = Some(u32::from_le_bytes(bytes.try_into().unwrap()) & 0x00ff_ffff);
            }
        }

        return Ok(colour);
    }
    Ok(colour)
}

const KIND_FOG_COLOR: u8 = 0xe2;

#[derive(Clone)]
pub(crate) struct PreparedFogColour {
    channel: std::sync::Arc<Channel<'static>>,
}

fn track_named(track: &fas::Track<'_>, name: &[u8]) -> bool {
    track.name.starts_with(name) && track.name.get(name.len()).copied().unwrap_or(0) == 0
}

impl PreparedFogColour {
    /// Select and own `FogColor` while the map archive is already open.
    /// Numeric keys are decoded vectors, so no source bytes or whole SAF need
    /// survive preparation and [`Self::sample`] performs no parsing.
    pub(crate) fn prepare(
        slot_four: Option<&[u8]>,
        segment_limit: usize,
    ) -> io::Result<Option<Self>> {
        let Some(bytes) = slot_four else {
            return Ok(None);
        };
        let animation = match fas::parse(bytes, segment_limit, fas::Limits::default()) {
            Ok(Some(animation)) => animation,
            // Match the renderer's established `sample_day_fog` policy: a
            // missing or malformed optional SAF contributes no day writer.
            Ok(None) | Err(_) => return Ok(None),
        };
        let selected = animation
            .tracks
            .iter()
            .filter(|track| track_named(track, b"FogColor"))
            .flat_map(|track| &track.channels)
            .find(|channel| channel.slot == KIND_FOG_COLOR && channel.axis & 0x0f == 0);
        let Some(channel) = selected else {
            return Ok(None);
        };
        let Keys::Vector(keys) = &channel.keys else {
            return Ok(None);
        };
        let channel = Channel {
            offset: channel.offset,
            raw_out_of_range: channel.raw_out_of_range,
            axis: channel.axis,
            slot: channel.slot,
            type_id: channel.type_id,
            key_count: channel.key_count,
            size: channel.size,
            per_object_flag: channel.per_object_flag,
            parameter_kind: channel.parameter_kind,
            unknown_0e: channel.unknown_0e,
            class: channel.class,
            parameter: Cow::Borrowed(&[]),
            keys: Keys::Vector(keys.clone()),
            spare: Cow::Borrowed(&[]),
            data: Cow::Borrowed(&[]),
        };
        Ok(Some(Self {
            channel: std::sync::Arc::new(channel),
        }))
    }

    /// Evaluate the retained controller from the exact unsigned world-clock
    /// word. A selected but unsupported controller is an explicit Run error;
    /// it is never silently replaced with a host-arithmetic or absent answer.
    pub(crate) fn sample(&self, day_ticks: u32) -> io::Result<[f32; 3]> {
        self.sample_at_frame(fog_profile_day_frame(day_ticks))
    }

    /// Direct colour/control phase supplied by the retained primary owner.
    /// An out-of-domain exact evaluator remains an explicit qualification error.
    pub(crate) fn sample_at_frame(&self, frame: f32) -> io::Result<[f32; 3]> {
        sample_vector_channel_fog_profile(&self.channel, frame).map_err(io::Error::from)
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        let keys = match &self.channel.keys {
            Keys::Vector(keys) => keys.capacity().saturating_mul(size_of::<fas::VectorKey>()),
            _ => 0,
        };
        size_of::<Self>().saturating_add(keys)
    }
}

#[cfg(test)]
#[path = "../tests/unit/fog/tests.rs"]
mod tests;
