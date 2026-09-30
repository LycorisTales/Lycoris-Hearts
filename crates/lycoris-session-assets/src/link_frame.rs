use super::*;
use lycoris_engine::animation_colour::{ControllerInterface, ControllerTarget, ModelColourState};
pub(super) type EntryFrames = Vec<Vec<Option<f32>>>;

impl SourceAssets {
    pub(super) fn link_entry_frames(
        &mut self,
        request: PoseRequest<'_>,
        applied_once: bool,
    ) -> io::Result<Option<EntryFrames>> {
        let Some(cache) = self.clip(request.clip)? else {
            return Ok(None);
        };
        // Most clips have no parent channel: leave their allocation-free path alone.
        let fallback;
        let animation = if let Some(parsed) = &cache.parsed {
            parsed.animation()
        } else {
            fallback = fas::parse(&cache.bytes, SEGMENT_LIMIT, Limits::default())?;
            let Some(animation) = fallback.as_ref() else {
                return Ok(None);
            };
            animation
        };
        if !animation
            .tracks
            .iter()
            .any(|t| t.channels.iter().any(|c| c.type_id == 26))
        {
            return Ok(None);
        }
        let bytes = cache.bytes.clone();
        let animation = fas::parse(&bytes, SEGMENT_LIMIT, Limits::default())?.unwrap();
        // Standalone inspection starts at authored parents. Real Runs supply
        // the retained actor and its existing controller bindings.
        let mut inspection;
        let model = if let Some((_, model, _)) = request.link_context {
            model
        } else {
            let layout = self
                .actor_colour_layout(request.clip.disk, request.model_selector)?
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "parent-link model unavailable")
                })?;
            inspection = ModelColourState::new(layout)?;
            let tracks = self
                .animation_binding_tracks(request.clip)?
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "parent-link controller targets unavailable",
                    )
                })?;
            inspection.bind_tracks(&tracks, request.second_controller);
            &inspection
        };
        let entries = if request.second_controller {
            &model.sub_entries
        } else {
            &model.main_entries
        }
        .as_ref()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "parent-link controller has no retained entries",
            )
        })?;
        let mut parents = vec![None; model.layout.nodes.len()];
        let model_disk = request
            .link_context
            .map_or(request.clip.disk, |(_, _, disk)| disk);
        let package = self
            .model_chain_for(model_disk, request.model_selector)?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::Unsupported, "parent-link model unavailable")
            })?;
        for segment in chain::segments(package, SEGMENT_LIMIT)?
            .iter()
            .filter(|s| s.magic == *b"FSS\0")
        {
            let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
            let hierarchy = tree.hierarchy()?;
            for (index, node) in model.layout.nodes.iter().enumerate() {
                if node.object.tree_offset != segment.offset {
                    continue;
                }
                if let Some(parent) = hierarchy.parents.get(node.object.node).copied().flatten() {
                    parents[index] = model.layout.nodes.iter().position(|candidate| {
                        candidate.object.tree_offset == segment.offset
                            && candidate.object.node == parent
                    });
                }
            }
        }
        let resolve = |name: &[u8]| {
            let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
            model.layout.nodes.iter().position(|candidate| {
                let end = candidate.name.iter().position(|b| *b == 0).unwrap_or(16);
                candidate.name[..end] == *name
            })
        };
        if let Some((live, _, _)) = request.link_context {
            for (node, _, candidates) in live.link_candidates() {
                if let Some(parent) = candidates.iter().rev().find_map(|name| resolve(name)) {
                    if let Some(slot) = parents.get_mut(node) {
                        *slot = Some(parent);
                    }
                }
            }
        }
        let mut frames: EntryFrames = animation
            .tracks
            .iter()
            .map(|track| vec![None; track.channels.len()])
            .collect();
        // Native +60 starts null; global E0..EF entries may also target null.
        let mut fixup = ControllerTarget::Absent;
        let mut scratch = Scratch::new();
        for entry in entries {
            let track = animation.tracks.get(entry.track).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "parent-link binding track outside clip",
                )
            })?;
            let channel = track.channels.get(entry.channel).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "parent-link binding channel outside clip",
                )
            })?;
            if (track.script_only() && !request.include_script_only)
                || (channel.per_object_flag != 0 && applied_once)
                || entry.interface == ControllerInterface::Absent
                || (entry.target == ControllerTarget::Absent
                    && !(0xe0..=0xef).contains(&channel.type_id))
                || request
                    .root_only_entries
                    .is_some_and(|selected| !selected.contains(&(entry.track, entry.channel)))
            {
                continue;
            }
            let frame = if fixup == entry.target {
                request.frame.trunc()
            } else {
                fixup = ControllerTarget::Absent;
                request.frame
            };
            frames[entry.track][entry.channel] = Some(frame);
            if channel.type_id != 26 {
                continue;
            }
            let ControllerTarget::Node(node) = entry.target else {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "parent-link target is not a qualified hierarchy node",
                ));
            };
            let mut parent_at = |time| -> io::Result<Option<usize>> {
                match lycoris_assets::animation::try_sample_channel(channel, time, &mut scratch)? {
                    lycoris_assets::animation::Sample::Name(name) => Ok(resolve(name)),
                    _ => Ok(None),
                }
            };
            let current = parent_at(frame)?;
            let next = parent_at(frame + 1.0)?;
            // Compare the OLD live parent with next, before writing current.
            // Unresolved current names leave the old pointer in place.
            let parent = parents.get_mut(node).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "parent-link binding node outside model",
                )
            })?;
            if *parent != next {
                fixup = entry.target;
            }
            if current.is_some() {
                *parent = current;
            }
        }
        Ok(Some(frames))
    }
}

#[cfg(test)]
#[path = "../tests/unit/link_frame/tests.rs"]
mod tests;
