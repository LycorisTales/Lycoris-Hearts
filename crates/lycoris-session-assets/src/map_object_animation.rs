use lycoris_engine::world::map_object_animation::{Object, Pack};
use lycoris_formats::{chain, fas, ssf};
use std::io;

pub fn decode(map: u32, scene: &[u8], saf: Option<&[u8]>) -> io::Result<Option<Pack>> {
    let Some(saf) = saf else {
        return Ok(None);
    };
    let Some(animation) = fas::parse(saf, 65536, Default::default())? else {
        return Ok(None);
    };
    decode_animation(map, scene, &animation)
}

/// Prepared scalar section controllers; queries reuse this parse and scratch.
pub(crate) struct Sections {
    animation: std::sync::Arc<fas::OwnedAnimation>,
    scratch: lycoris_assets::animation::Scratch,
}
impl Clone for Sections {
    fn clone(&self) -> Self {
        Self {
            animation: self.animation.clone(),
            scratch: lycoris_assets::animation::Scratch::new(),
        }
    }
}
impl Sections {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.animation.retained_bytes()
    }
    pub(crate) fn sample(&mut self, name: &[u8], frame: f32) -> io::Result<Option<f32>> {
        if !frame.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "map animation section frame is not finite",
            ));
        }
        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
        let channel = self
            .animation
            .animation()
            .tracks
            .iter()
            .filter(|t| t.name_bytes() == name)
            .flat_map(|t| &t.channels)
            .find(|c| c.is_section_marker());
        let Some(channel) = channel else {
            return Ok(None);
        };
        match lycoris_assets::animation::sample_channel(channel, frame, &mut self.scratch)? {
            lycoris_assets::animation::Sample::Scalar(value) if value.is_finite() => {
                Ok(Some(value))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "map section controller did not produce a finite scalar",
            )),
        }
    }
}

pub(crate) fn decode_prepared(
    map: u32,
    scene: &[u8],
    saf: Option<&[u8]>,
    allowance: usize,
) -> io::Result<(Option<Pack>, Option<Sections>)> {
    let Some(saf) = saf else {
        return Ok((None, None));
    };
    let Some(mut animation) = fas::parse(saf, 65536, Default::default())? else {
        return Ok((None, None));
    };
    let pack = decode_animation(map, scene, &animation)?;
    if pack.is_none() {
        return Ok((None, None));
    }

    for track in &mut animation.tracks {
        track.channels.retain(|c| c.is_section_marker());
    }
    animation.tracks.retain(|t| !t.channels.is_empty());
    animation.track_offsets.clear();
    animation.track_count = animation.tracks.len() as u32;
    animation.controller_count = animation
        .tracks
        .iter()
        .map(|t| t.channels.len() as u32)
        .sum();
    let owned =
        fas::OwnedAnimation::try_from_animation(animation, allowance)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                "map section controller cache exceeds64MiB",
            )
        })?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    scratch.prepare(owned.animation())?;
    Ok((
        pack,
        Some(Sections {
            animation: std::sync::Arc::new(owned),
            scratch,
        }),
    ))
}

fn decode_animation(
    map: u32,
    scene: &[u8],
    animation: &fas::Animation<'_>,
) -> io::Result<Option<Pack>> {
    let segments = chain::segments(scene, 65536)?;
    let Some(segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
        return Ok(None);
    };
    let tree = ssf::parse(segment, 65536, 65536)?;
    let hierarchy = tree.hierarchy()?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    scratch.prepare(animation)?;
    let mut objects = Vec::with_capacity(tree.nodes.len());
    for node in &tree.nodes {
        let bytes = node.name.unwrap_or_default();
        let n = bytes
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(bytes.len())
            .min(16);
        let mut name = [0; 16];
        name[..n].copy_from_slice(&bytes[..n]);
        let mut sections = Vec::new();

        if let Some(channel) = animation
            .tracks
            .iter()
            .filter(|t| t.name_bytes() == &name[..n])
            .flat_map(|t| &t.channels)
            .find(|c| c.is_section_marker())
        {
            for time in channel.keys.times() {
                if let lycoris_assets::animation::Sample::Scalar(label) =
                    lycoris_assets::animation::sample_channel(channel, time, &mut scratch)?
                {
                    sections.push((time, label));
                }
            }
        }
        objects.push(Object {
            name,
            children: Vec::new(),
            sections,

            eligible: node.category() != 1 && !matches!(node.node_type(), 5 | 6 | 0x17),
        });
    }
    for index in hierarchy.order {
        if let Some(parent) = hierarchy.parents[index] {
            objects[parent].children.push(index);
        }
    }
    Ok(Some(Pack {
        map,
        duration: animation.duration,
        objects,
    }))
}

#[cfg(test)]
#[path = "../tests/unit/map_object_animation/tests.rs"]
mod tests;
