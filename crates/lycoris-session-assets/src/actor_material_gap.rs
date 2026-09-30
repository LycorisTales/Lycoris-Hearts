//! Qualify sampled actor material channels against the selected model's actual
//! FSS -> FPS/SPFTEXTURE animation attachment. A named search miss is a native
//! no-op, so channel presence alone must not stop a strict session.
use lycoris_assets::animation::Pose;
use lycoris_engine::animation_driver::PoseChannelGap;
use lycoris_formats::{chain, fas, palette_morph, reader::Reader, ssf, texture, texture_order};
use std::io;

#[derive(Debug, Clone, Copy)]
struct Candidate {
    finding: &'static str,
    type_id: i16,
    channel_index: usize,
    name: [u32; 2],
    palette_index: Option<u32>,
}

#[derive(Debug)]
pub(crate) struct SampledTrack {
    name: [u8; 16],
    hash: u32,
    first_slot: u8,
    candidates: Vec<Candidate>,
}

pub(crate) fn sampled_tracks(animation: &fas::Animation<'_>, sampled: &Pose) -> Vec<SampledTrack> {
    let mut tracks: Vec<_> = animation
        .tracks
        .iter()
        .map(|track| {
            let mut name = [0; 16];
            for (slot, byte) in name.iter_mut().zip(track.name.iter()) {
                *slot = *byte;
            }
            SampledTrack {
                name,
                hash: track.name_hash,
                first_slot: track.channels.first().map_or(0, |channel| channel.slot),
                candidates: Vec::new(),
            }
        })
        .collect();
    for scalar in sampled.scalars() {
        let Some(channel) = animation
            .tracks
            .get(scalar.track)
            .and_then(|track| track.channels.get(scalar.channel))
        else {
            continue;
        };
        let finding = match scalar.type_id {
            30..=36 => "AC03",
            76..=78 => "AC04",
            _ => continue,
        };
        let Some(words) = channel
            .parameter
            .get(..if finding == "AC04" { 12 } else { 8 })
        else {
            continue;
        };
        let word = |start| {
            u32::from_le_bytes([
                words[start],
                words[start + 1],
                words[start + 2],
                words[start + 3],
            ])
        };
        tracks[scalar.track].candidates.push(Candidate {
            finding,
            type_id: scalar.type_id,
            channel_index: scalar.channel,
            name: [word(0), word(4)],
            palette_index: (finding == "AC04").then(|| word(8)),
        });
    }
    tracks
}

pub(crate) fn has_candidates(tracks: &[SampledTrack]) -> bool {
    tracks.iter().any(|track| !track.candidates.is_empty())
}

#[derive(Debug, Default)]
struct MaterialNode {
    name: Option<Vec<u8>>,
    hash: Option<u32>,
    scroll: Vec<[u32; 2]>,
    order: Vec<[u32; 2]>,

    palette: Vec<([u32; 2], u32)>,
}

#[derive(Debug, Default)]
pub(crate) struct ModelMaterialIndex {
    trees: Vec<Vec<MaterialNode>>,
}

fn texture_name(package: &[u8], entry: &texture::Entry<'_>) -> Option<[u32; 2]> {
    match entry.image {
        texture::ImageReference::Named(name) => Some(name),
        texture::ImageReference::ClutHeader { package_offset } => {
            let r = Reader::new(package);
            Some([
                r.u32(package_offset.checked_add(4)?).ok()?,
                r.u32(package_offset.checked_add(8)?).ok()?,
            ])
        }
        texture::ImageReference::Unsupported { .. } => None,
    }
}

impl ModelMaterialIndex {
    pub(crate) fn read(package: &[u8], limit: usize) -> io::Result<Self> {
        let segments = chain::segments(package, limit)?;
        let mut out = Self::default();
        for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(fss, limit, limit)?;
            let mut nodes = Vec::with_capacity(tree.nodes.len());
            for (index, source) in tree.nodes.iter().enumerate() {
                let mut node = MaterialNode {
                    name: source.name.map(ToOwned::to_owned),
                    hash: Reader::new(source.data).u32(0x84).ok(),
                    ..Default::default()
                };
                if matches!(source.category(), 0 | 2) && source.node_type() == 1 {
                    let attachment = tree
                        .spf_attachment_source(index)
                        .ok()
                        .and_then(|owner| tree.nodes.get(owner))
                        .and_then(|owner| owner.referenced_segment(&segments).ok().flatten())
                        .and_then(|at| segments.get(at))
                        .filter(|segment| segment.magic == *b"FPS\0");
                    if let Some(attachment) = attachment {
                        if let Ok(entries) = texture::entries(package, attachment, limit) {
                            let name_at = |slot: i32| {
                                let id = i16::try_from(slot).ok()?;
                                let mut matches = entries.iter().filter(|entry| entry.id == id);
                                let entry = matches.next()?;
                                if matches.next().is_some() {
                                    return None;
                                }
                                texture_name(package, entry)
                            };
                            if let Ok(records) = texture_order::scroll_records(attachment, limit) {
                                node.scroll.extend(
                                    records.iter().filter_map(|record| name_at(record.slot)),
                                );
                            }
                            if let Ok(records) = texture_order::order_records(attachment, limit) {
                                node.order.extend(
                                    records.iter().filter_map(|record| name_at(record.slot)),
                                );
                            }
                            if let Ok(records) = palette_morph::records(attachment, limit) {
                                node.palette.extend(records.iter().filter_map(|record| {
                                    name_at(i32::from(record.slot))
                                        .map(|name| (name, record.word_08))
                                }));
                            }
                        }
                    }
                }
                nodes.push(node);
            }
            out.trees.push(nodes);
        }
        Ok(out)
    }

    pub(crate) fn active_gap(&self, tracks: &[SampledTrack]) -> Option<PoseChannelGap> {
        self.active_gap_except(tracks, &std::collections::BTreeSet::new())
    }

    /// A sampled destination only stops when it lacks an exact retained
    /// selected-model consumer for this control-list entry.
    pub(crate) fn active_gap_except(
        &self,
        tracks: &[SampledTrack],
        supported: &std::collections::BTreeSet<(usize, usize)>,
    ) -> Option<PoseChannelGap> {
        for nodes in &self.trees {
            let mut cursor = 0usize;
            for (track_index, track) in tracks.iter().enumerate() {
                if track.first_slot >= 0xf0 || nodes.is_empty() {
                    continue;
                }
                let hash = if track.hash == 0 {
                    signed_name_hash(&track.name)
                } else {
                    track.hash
                };
                let start = cursor.min(nodes.len() - 1);
                let match_at = (0..nodes.len())
                    .map(|step| (start + step) % nodes.len())
                    .find(|at| {
                        nodes[*at].hash == Some(hash)
                            && nodes[*at]
                                .name
                                .as_deref()
                                .is_some_and(|name| names_equal(&track.name, name))
                    });
                let Some(at) = match_at else {
                    continue;
                };
                cursor = at;
                let node = &nodes[at];
                for candidate in &track.candidates {
                    if supported.contains(&(track_index, candidate.channel_index)) {
                        continue;
                    }
                    let matched = match candidate.type_id {
                        30..=32 => node.scroll.contains(&candidate.name),
                        33..=36 => node.order.contains(&candidate.name),
                        76..=78 => node.palette.iter().any(|(name, id)| {
                            *name == candidate.name && Some(*id) == candidate.palette_index
                        }),
                        _ => false,
                    };
                    if matched {
                        return Some(PoseChannelGap {
                            finding: candidate.finding,
                            channel: candidate.type_id,
                            track: track_index,
                        });
                    }
                }
            }
        }
        None
    }
}

fn signed_name_hash(name: &[u8]) -> u32 {
    let mut sum = 0i32;
    for byte in name.iter().take(16) {
        if *byte == 0 {
            break;
        }
        sum = sum.wrapping_add(i32::from(*byte as i8));
    }
    sum as u32
}
fn names_equal(left: &[u8], right: &[u8]) -> bool {
    for at in 0..16 {
        let a = left.get(at).copied().unwrap_or(0);
        let b = right.get(at).copied().unwrap_or(0);
        if a != b {
            return false;
        }
        if a == 0 {
            return true;
        }
    }
    true
}

#[cfg(test)]
#[path = "../tests/unit/actor_material_gap/tests.rs"]
mod tests;
