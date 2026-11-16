//! Persistent renderer colour values, keyed by actual model objects.
//!
//! Value commands 37..39 preserve the colour's fourth lane and 42..44 preserve
//! RGB. Model attachment supplies the destination map, including a type 0x500
//! particle emitter's redirect to its particle engine. Ordinary SPF instances
//! may share geometry handlers while keeping distinct colour objects. A
//! missing target is an absent renderer, not node zero.
use crate::animation_driver::{ActorPose, TRACK_NAME_BYTES};
use std::{io, sync::Arc};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColourBinding {
    pub name: [u8; TRACK_NAME_BYTES],
    /// Index of the actual renderer object in this model's allocation table.
    pub renderer: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RendererColour {
    pub value: [f32; 4],
    pub written: bool,
}
impl Default for RendererColour {
    fn default() -> Self {
        Self {
            value: [1.0; 4],
            written: false,
        }
    }
}

/// Own one model attachment's values. Construct anew on replacement/detach;
/// clone preserves values for checkpoints. Equality of layouts is not proof
/// that two attachments share object lifetime.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnimationColours {
    #[serde_as(as = "crate::snapshot::Shared")]
    bindings: Arc<[ColourBinding]>,
    renderers: Vec<RendererColour>,
}
impl AnimationColours {
    pub fn new(bindings: Arc<[ColourBinding]>, renderer_count: usize) -> io::Result<Self> {
        if bindings
            .iter()
            .any(|b| b.renderer.is_some_and(|i| i >= renderer_count))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "colour binding outside renderer allocation table",
            ));
        }
        let mut renderers = Vec::new();
        renderers
            .try_reserve_exact(renderer_count)
            .map_err(io::Error::other)?;
        renderers.resize(renderer_count, RendererColour::default());
        Ok(Self {
            bindings,
            renderers,
        })
    }
    pub fn renderers(&self) -> &[RendererColour] {
        &self.renderers
    }
    pub fn retained_bytes(&self) -> usize {
        self.bindings.len() * std::mem::size_of::<ColourBinding>()
            + self.renderers.capacity() * std::mem::size_of::<RendererColour>()
    }

    pub fn bind_controller(&self, pose: &ActorPose, cursor: &mut usize) -> Vec<Option<usize>> {
        let mut targets = Vec::with_capacity(pose.len());
        for track in 0..pose.len() {
            let name = pose.raw_name(track);
            let start = (*cursor).min(self.bindings.len().saturating_sub(1));
            let found = (start..self.bindings.len())
                .chain(0..start)
                .find(|&i| name[0] != 0 && self.bindings[i].name == name);
            targets.push(found.and_then(|node| {
                *cursor = node;
                self.bindings[node].renderer
            }));
        }
        targets
    }

    pub fn apply_bound(
        &mut self,
        pose: &ActorPose,
        targets: &[Option<usize>],
        redirected: impl Fn(usize) -> bool,
    ) {
        for track in 0..pose.len() {
            if redirected(track) {
                continue;
            }
            let Some(renderer) = targets.get(track).copied().flatten() else {
                continue;
            };
            if renderer >= self.renderers.len() {
                continue;
            }
            let Some(row) = pose.row(track) else {
                continue;
            };
            if !row.colour_rate_written {
                continue;
            }
            // Preserve the existing whole-quad provider contract when it did
            // not supply a component mask. Source samplers supply RGB/alpha.
            let mask = if row.colour_rate_lanes == 0 {
                15
            } else {
                row.colour_rate_lanes & 15
            };
            for lane in 0..4 {
                if mask & (1 << lane) != 0 {
                    self.renderers[renderer].value[lane] = row.colour_rate[lane];
                }
            }
            self.renderers[renderer].written |= mask != 0;
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.bindings.len() as u32);
        for binding in self.bindings.iter() {
            for word in binding.name.chunks_exact(4) {
                fold(u32::from_le_bytes(word.try_into().unwrap()));
            }
            fold(binding.renderer.map_or(u32::MAX, |i| i as u32));
        }
        fold(self.renderers.len() as u32);
        for renderer in &self.renderers {
            fold(u32::from(renderer.written));
            for lane in renderer.value {
                fold(lane.to_bits());
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_colour/tests.rs"]
mod tests;

/// Source identity of one object. Node ordinals are local to their FSS segment;
/// retaining both coordinates avoids aliasing node0 from different trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColourObjectId {
    pub tree_offset: usize,
    pub node: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColourDestination {
    Mesh(ColourObjectId),

    ParticleEngine(ColourObjectId),
    /// No colour destination has been qualified for this node class.
    Unqualified {
        category: u8,
        node_type: u8,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColourModelNode {
    /// SSF+0F; only mesh type 1 uses the projected/volume class branch.
    pub source_node_type: u8,
    /// Last FSS command 11 word before this node, independent of RCAD force.
    pub source_group_shadow_volume: bool,
    /// SSF+1C. Runtime class also depends on the admission's RCAD force flag.
    pub render_flags: u32,
    pub name_hash: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub object: ColourObjectId,
    pub destination: ColourDestination,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColourModelLayout {
    pub nodes: Vec<ColourModelNode>,
}
impl ColourModelLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        use lycoris_formats::{chain, ssf};
        let segments = chain::segments(package, 65_536)?;
        let mut nodes = Vec::new();
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, 65_536, 65_536)?;
            let mut command_cursor = 0usize;
            let mut group_shadow_volume = false;
            nodes
                .try_reserve(tree.nodes.len())
                .map_err(io::Error::other)?;
            for (index, node) in tree.nodes.iter().enumerate() {
                // Command 11 is read as a whole u32. Keep the chronological
                // state; a following toggle is not retroactive.
                while let Some(command) = tree.commands.get(command_cursor)
                    && command.offset < node.offset
                {
                    if command.opcode == 11 {
                        let bytes = command.payload.get(..4).ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "short FSS shadow-group word",
                            )
                        })?;
                        group_shadow_volume =
                            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) != 0;
                    }
                    command_cursor += 1;
                }
                let object = ColourObjectId {
                    tree_offset: segment.offset,
                    node: index,
                };
                let category = node.category();
                let node_type = node.node_type();
                let destination = match (category, node_type) {
                    (0 | 2, 1 | 8) => ColourDestination::Mesh(object),
                    (0 | 2, 10) => ColourDestination::ParticleEngine(object),
                    _ => ColourDestination::Unqualified {
                        category,
                        node_type,
                    },
                };
                let mut name = [0; TRACK_NAME_BYTES];
                if let Some(source) = node.name {
                    for (out, byte) in name.iter_mut().zip(source.iter()) {
                        *out = *byte;
                    }
                }
                nodes.push(ColourModelNode {
                    source_node_type: node_type,
                    source_group_shadow_volume: group_shadow_volume,
                    render_flags: u32::from_le_bytes([
                        node.data[0x1c],
                        node.data[0x1d],
                        node.data[0x1e],
                        node.data[0x1f],
                    ]),
                    name_hash: u32::from_le_bytes(node.data[0x84..0x88].try_into().unwrap()),
                    name,
                    object,
                    destination,
                });
            }
        }
        Ok(Self { nodes })
    }
}

/// A new renderer object's low five flag bits. The alpha-cap setting is read
/// at object birth, independently of the persistence pixels.
#[must_use]
pub const fn renderer_constructor_flags(alpha_cap_enabled: bool) -> u8 {
    0x09 | ((alpha_cap_enabled as u8) << 1)
}

/// The flags a renderer of `class` takes when persistence is set to `enabled`.
#[must_use]
pub const fn persistence_flags_for_class(
    flags: u8,
    enabled: bool,
    class: crate::animation_shadow::ShadowClass,
) -> u8 {
    use crate::animation_shadow::ShadowClass;
    match class {
        ShadowClass::Volume => flags,
        ShadowClass::Projected => (flags & !2) | 1,
        ShadowClass::Ordinary => (flags & !2) | 1 | ((!enabled as u8) << 1),
    }
}

/// One genuine tree-creation admission, retained even if colour metadata
/// arrives later. Clone keeps source bit 1; model detach or replacement clears
/// the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RendererConstructors {
    pub flags_59d: u8,
    pub force_shadow_volume: bool,
}

/// Mutable colour part of one attached model. Stored with ActorAnimation so
/// model invalidation and checkpoint cloning have the same lifetime owner.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelColourState {
    /// The tree creation's force-shadow-volume setting, retained at admission.
    pub force_shadow_volume: bool,
    /// Retained renderer flag bytes. None belongs only to unadmitted fixtures.
    pub persistence_flags: Vec<Option<u8>>,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub layout: Arc<ColourModelLayout>,
    pub values: AnimationColours,

    pub name_cursor: usize,
    pub main_targets: Option<Vec<Option<usize>>>,
    pub sub_targets: Option<Vec<Option<usize>>>,
    /// Authored channel descriptors retained for runtime entry construction.
    /// These do not assert successful allocation or controller attachment.
    pub main_tracks: Option<Vec<ColourControllerTrack>>,
    pub sub_tracks: Option<Vec<ColourControllerTrack>>,
    pub main_entries: Option<Vec<ControllerEntry>>,
    pub sub_entries: Option<Vec<ControllerEntry>>,
    pub main_flags: Option<[u8; 2]>,
    pub sub_flags: Option<[u8; 2]>,

    pub particle_targets: Option<Vec<Option<usize>>>,
}
impl ModelColourState {
    pub fn new(layout: Arc<ColourModelLayout>) -> io::Result<Self> {
        let bindings: Arc<[ColourBinding]> = layout
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| ColourBinding {
                name: n.name,
                renderer: matches!(
                    n.destination,
                    ColourDestination::Mesh(_) | ColourDestination::ParticleEngine(_)
                )
                .then_some(i),
            })
            .collect::<Vec<_>>()
            .into();
        let values = AnimationColours::new(bindings, layout.nodes.len())?;
        Ok(Self {
            force_shadow_volume: false,
            persistence_flags: vec![None; layout.nodes.len()],
            layout,
            values,
            name_cursor: 0,
            main_targets: None,
            sub_targets: None,
            main_tracks: None,
            sub_tracks: None,
            main_entries: None,
            sub_entries: None,
            main_flags: None,
            sub_flags: None,
            particle_targets: None,
        })
    }

    pub fn initialize_renderer_constructors(&mut self, birth: RendererConstructors) {
        self.force_shadow_volume = birth.force_shadow_volume;
        for (node, flags) in self.layout.nodes.iter().zip(&mut self.persistence_flags) {
            if matches!(node.destination, ColourDestination::Mesh(_)) {
                flags.get_or_insert(birth.flags_59d);
            }
        }
    }

    /// Projected classes 110/111 clear bit 1; volume classes 120/121 are
    /// skipped. Ordinary renderers set bit 0 and replace bit 1 with !enabled.
    /// Only objects of source 0|2 and type 1|8 are visited.
    pub fn set_persistence_all(&mut self, enabled: bool) {
        for (node, flags) in self.layout.nodes.iter().zip(&mut self.persistence_flags) {
            if !matches!(node.destination, ColourDestination::Mesh(_)) {
                continue;
            }
            let class = crate::animation_shadow::shadow_class(
                node.source_node_type,
                node.render_flags,
                self.force_shadow_volume,
            );
            if class == crate::animation_shadow::ShadowClass::Volume {
                continue;
            }
            let previous = flags.unwrap_or(renderer_constructor_flags(true));
            *flags = Some(persistence_flags_for_class(previous, enabled, class));
        }
    }

    pub fn renderer_node_binding(&self, node: usize) -> Result<Option<usize>, &'static str> {
        let source = self
            .layout
            .nodes
            .get(node)
            .ok_or("retained colour target outside model")?;
        match source.destination {
            ColourDestination::Mesh(_) => Ok(Some(node)),
            ColourDestination::ParticleEngine(_) => self
                .particle_targets
                .as_ref()
                .and_then(|targets| targets.get(node))
                .copied()
                .ok_or("particle-engine colour binding unavailable"),
            ColourDestination::Unqualified { .. } => {
                Err("model node colour destination unqualified")
            }
        }
    }

    pub fn resolve_colour_node(&self, node: usize) -> Result<usize, &'static str> {
        self.renderer_node_binding(node)?
            .ok_or("particle-engine renderer pointer is null")
    }

    /// Current colour quad for a bound renderer, including particle-engine
    /// aliases. Complement captures read this before their first write.
    pub fn colour_value_for_node(&self, node: usize) -> Result<[f32; 4], &'static str> {
        let target = self.resolve_colour_node(node)?;
        self.values
            .renderers()
            .get(target)
            .map(|value| value.value)
            .ok_or("resolved colour target outside model")
    }

    /// Apply one programmable slot-0 store to the same colour quad
    /// that SAF writes. A qualified null particle pointer returns false.
    pub fn write_colour_value_for_node(
        &mut self,
        node: usize,
        rgba: [f32; 4],
    ) -> Result<bool, &'static str> {
        let Some(target) = self.renderer_node_binding(node)? else {
            return Ok(false);
        };
        let value = self
            .values
            .renderers
            .get_mut(target)
            .ok_or("resolved colour target outside model")?;
        value.value = rgba;
        value.written = true;
        Ok(true)
    }

    pub fn clone_auto_rate_node_mapping(
        &self,
        source_records: &[(u32, u8)],
    ) -> Result<Vec<(u32, u32)>, &'static str> {
        let mut mapping = Vec::with_capacity(source_records.len());
        for &(source_node, kind) in source_records {
            let source_index = source_node as usize;
            let source = self
                .layout
                .nodes
                .get(source_index)
                .ok_or("AutoRate source record outside model handler")?;

            let source_entry = if kind == 5 {
                source
            } else {
                let Some(source_target) = self.renderer_node_binding(source_index)? else {
                    continue;
                };
                self.layout
                    .nodes
                    .iter()
                    .enumerate()
                    .find_map(|(index, entry)| {
                        let same_pointer = self
                            .renderer_node_binding(index)
                            .is_ok_and(|target| target == Some(source_target));
                        same_pointer.then_some(entry)
                    })
                    .ok_or("AutoRate source record has no model handler entry")?
            };
            let name = &source_entry.name;
            let hash = native_name_hash(name);
            let Some((destination_node, destination_entry)) =
                self.layout.nodes.iter().enumerate().find(|(_, entry)| {
                    entry.name_hash == hash && native_name_equal(name, &entry.name)
                })
            else {
                continue;
            };
            let destination = if kind == 5 {
                Some(destination_node)
            } else {
                match source_entry.destination {
                    ColourDestination::ParticleEngine(_) => {
                        if !matches!(
                            destination_entry.destination,
                            ColourDestination::ParticleEngine(_)
                        ) {
                            return Err(
                                "AutoRate clone particle name resolves a different object class",
                            );
                        }
                        self.renderer_node_binding(destination_node)?
                    }
                    ColourDestination::Mesh(_) => {
                        if !matches!(destination_entry.destination, ColourDestination::Mesh(_)) {
                            return Err(
                                "AutoRate clone renderer name resolves a different object class",
                            );
                        }
                        Some(destination_node)
                    }
                    ColourDestination::Unqualified { .. } => {
                        return Err("AutoRate clone source object class unqualified");
                    }
                }
            };
            if let Some(destination) = destination {
                mapping.push((
                    source_node,
                    u32::try_from(destination)
                        .map_err(|_| "AutoRate clone node ordinal overflow")?,
                ));
            }
        }
        Ok(mapping)
    }

    /// Construct the type 0x500 emitter's redirect to its particle engine
    /// from the selected particle tree metadata. A together emitter uses its
    /// partner's engine;
    /// validate every alias before publishing the new map.
    pub fn bind_particle_tree(
        &mut self,
        tree: &[crate::particles::ParticleTreeEmitter],
    ) -> Result<(), &'static str> {
        let mut targets = vec![None; self.layout.nodes.len()];
        for entry in tree {
            let node = self
                .layout
                .nodes
                .get(entry.node_index)
                .ok_or("particle node outside colour model")?;
            if !matches!(node.destination, ColourDestination::ParticleEngine(_)) {
                return Err("particle tree node lacks colour renderer destination");
            }
            if targets[entry.node_index].is_some() {
                return Err("particle tree repeats colour node");
            }
            let destination = if entry.parameters.together {
                let partner = usize::try_from(entry.parameters.partner_node)
                    .map_err(|_| "together particle partner outside model")?;
                let owner = tree
                    .iter()
                    .find(|owner| owner.node_index == partner)
                    .ok_or("together particle partner absent")?;
                if owner.parameters.together {
                    return Err("together particle partner owns no engine");
                }
                partner
            } else {
                entry.node_index
            };
            if !self.layout.nodes.get(destination).is_some_and(|node| {
                matches!(node.destination, ColourDestination::ParticleEngine(_))
            }) {
                return Err("particle engine destination outside colour model");
            }
            targets[entry.node_index] = Some(destination);
        }
        self.particle_targets = Some(targets);
        Ok(())
    }

    pub fn retained_bytes(&self) -> usize {
        [&self.main_entries, &self.sub_entries]
            .into_iter()
            .flatten()
            .map(|entries| entries.capacity() * std::mem::size_of::<ControllerEntry>())
            .sum::<usize>()
            + self.values.retained_bytes()
            + self.persistence_flags.capacity() * std::mem::size_of::<Option<u8>>()
            + self.particle_targets.as_ref().map_or(0, |targets| {
                targets.capacity() * std::mem::size_of::<Option<usize>>()
            })
            + self
                .main_targets
                .as_ref()
                .map_or(0, |v| v.capacity() * std::mem::size_of::<Option<usize>>())
            + self
                .sub_targets
                .as_ref()
                .map_or(0, |v| v.capacity() * std::mem::size_of::<Option<usize>>())
            + [&self.main_tracks, &self.sub_tracks]
                .into_iter()
                .flatten()
                .map(|tracks| {
                    tracks.capacity() * std::mem::size_of::<ColourControllerTrack>()
                        + tracks
                            .iter()
                            .map(|track| {
                                track.channels.capacity() * std::mem::size_of::<ControllerChannel>()
                                    + track
                                        .channels
                                        .iter()
                                        .map(|channel| channel.parameter.capacity())
                                        .sum::<usize>()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self.layout.nodes.capacity() * std::mem::size_of::<ColourModelNode>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.name_cursor as u32);
        if self.force_shadow_volume {
            fold(0x5950_0160);
            fold(1);
        }
        if self.persistence_flags.iter().any(Option::is_some) {
            fold(0x5950_059d);
            for flag in &self.persistence_flags {
                fold(flag.map_or(u32::MAX, u32::from));
            }
        }
        fold(u32::from(self.particle_targets.is_some()));
        if let Some(targets) = &self.particle_targets {
            fold(targets.len() as u32);
            for target in targets {
                fold(target.map_or(u32::MAX, |node| node as u32));
            }
        }
        for flags in [self.main_flags, self.sub_flags] {
            fold(u32::from(flags.is_some()));
            if let Some(flags) = flags {
                fold(u32::from(flags[0]));
                fold(u32::from(flags[1]));
            }
        }
        for entries in [&self.main_entries, &self.sub_entries] {
            fold(u32::from(entries.is_some()));
            if let Some(entries) = entries {
                fold(entries.len() as u32);
                for entry in entries {
                    fold(entry.track as u32);
                    fold(entry.channel as u32);
                    fold(entry.interface as u32);
                    match entry.target {
                        ControllerTarget::Absent => fold(0),
                        ControllerTarget::Node(node) => {
                            fold(1);
                            fold(node as u32);
                        }
                        ControllerTarget::Differential => fold(2),
                        ControllerTarget::Unqualified => fold(3),
                        ControllerTarget::Collision {
                            node,
                            volume,
                            field_offset,
                        } => {
                            fold(4);
                            fold(node as u32);
                            fold(volume as u32);
                            fold(u32::from(field_offset));
                        }
                    }
                }
            }
        }
        for targets in [&self.main_targets, &self.sub_targets] {
            fold(u32::from(targets.is_some()));
            if let Some(targets) = targets {
                fold(targets.len() as u32);
                for target in targets {
                    fold(target.map_or(u32::MAX, |i| i as u32));
                }
            }
        }
        for tracks in [&self.main_tracks, &self.sub_tracks] {
            fold(u32::from(tracks.is_some()));
            if let Some(tracks) = tracks {
                fold(tracks.len() as u32);
                for track in tracks {
                    for byte in track.name {
                        fold(u32::from(byte));
                    }
                    fold(track.name_hash);
                    fold(u32::from(track.lookup_name));
                    fold(track.channels.len() as u32);
                    for channel in &track.channels {
                        fold(channel.type_id as i32 as u32);
                        fold(u32::from(channel.selector));
                        fold(u32::from(channel.axis));
                        fold(u32::from(channel.per_object_flag));
                        fold(u32::from(channel.parameter_kind));
                        fold(channel.key_count as i32 as u32);
                        fold(channel.parameter.len() as u32);
                        for byte in &channel.parameter {
                            fold(u32::from(*byte));
                        }
                    }
                }
            }
        }
        for n in &self.layout.nodes {
            fold(n.name_hash);
            for value in [n.object.tree_offset as u64, n.object.node as u64] {
                fold(value as u32);
                fold((value >> 32) as u32);
            }
            match n.destination {
                ColourDestination::Mesh(_) => fold(0),
                ColourDestination::ParticleEngine(_) => fold(1),
                ColourDestination::Unqualified {
                    category,
                    node_type,
                } => {
                    fold(2);
                    fold(u32::from(category));
                    fold(u32::from(node_type));
                }
            }
        }
        self.values.fold_digest(fold);
    }
}
#[cfg(test)]
#[path = "../tests/unit/animation_colour/actor_lifetime_tests.rs"]
mod actor_lifetime_tests;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColourControllerTrack {
    pub name: [u8; TRACK_NAME_BYTES],
    pub name_hash: u32,

    pub lookup_name: bool,
    pub channels: Vec<ControllerChannel>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ControllerChannel {
    pub type_id: i16,
    pub selector: u8,
    pub axis: u8,
    pub per_object_flag: u8,
    pub parameter_kind: u8,
    pub key_count: i16,
    pub parameter: Vec<u8>,
}
fn native_name_hash(name: &[u8; TRACK_NAME_BYTES]) -> u32 {
    name.iter()
        .take_while(|b| **b != 0)
        .fold(0u32, |sum, b| sum.wrapping_add(i32::from(*b as i8) as u32))
}
pub(crate) fn native_name_equal(a: &[u8; TRACK_NAME_BYTES], b: &[u8; TRACK_NAME_BYTES]) -> bool {
    for (&a, &b) in a.iter().zip(b) {
        if a != b {
            return false;
        }
        if a == 0 {
            return true;
        }
    }
    true
}
impl ModelColourState {
    /// Retain model-node indices, including particle/unqualified destinations;
    /// the consumer must distinguish those from an absent name.
    pub fn bind_tracks(&mut self, tracks: &[ColourControllerTrack], sub: bool) {
        let mut targets = Vec::with_capacity(tracks.len());
        for track in tracks {
            let found = if track.lookup_name {
                self.search_node(&track.name, track.name_hash)
            } else {
                None
            };
            targets.push(found);
        }
        self.install_bound_tracks(tracks, targets, sub, false);
    }

    /// One cached name search from the cursor, wrapping; a hit moves the
    /// cursor to the node found.
    pub fn search_node(&mut self, name: &[u8; TRACK_NAME_BYTES], name_hash: u32) -> Option<usize> {
        let hash = if name_hash == 0 {
            native_name_hash(name)
        } else {
            name_hash
        };
        let start = self
            .name_cursor
            .min(self.layout.nodes.len().saturating_sub(1));
        let found = (start..self.layout.nodes.len()).chain(0..start).find(|&i| {
            let node = &self.layout.nodes[i];
            node.name_hash == hash && native_name_equal(name, &node.name)
        });
        if let Some(i) = found {
            self.name_cursor = i;
        }
        found
    }

    /// Binds a row's tracks to the nodes it kept from its first creation or
    /// pre-bind. Nothing is searched, so the cursor stays; a looked-up track
    /// that kept no node gets no controllers.
    pub fn bind_retained_tracks(
        &mut self,
        tracks: &[ColourControllerTrack],
        kept: &[Option<usize>],
        sub: bool,
    ) {
        let targets = (0..tracks.len())
            .map(|index| kept.get(index).copied().flatten())
            .collect();
        self.install_bound_tracks(tracks, targets, sub, true);
    }

    fn install_bound_tracks(
        &mut self,
        tracks: &[ColourControllerTrack],
        targets: Vec<Option<usize>>,
        sub: bool,
        retained: bool,
    ) {
        let entries = build_controller_entries(tracks, &targets, sub, retained);
        if sub {
            self.sub_entries = Some(entries);
            self.sub_targets = Some(targets);
            self.sub_tracks = Some(tracks.to_vec());
        } else {
            self.main_entries = Some(entries);
            self.main_targets = Some(targets);
            self.main_tracks = Some(tracks.to_vec());
        }
    }
}

impl ModelColourState {
    /// Apply one controller's sampled colours using its stored object pointers.
    /// Validate the complete batch first: an unowned later track cannot leave
    /// an earlier mesh partially written at a Strict refusal boundary.
    pub fn apply_sample(&mut self, pose: &ActorPose, sub: bool) -> Result<(), &'static str> {
        if !pose.colour_writes().is_empty() {
            return self.apply_writes(pose.colour_writes(), sub);
        }
        let driven = |track: usize| {
            pose.row(track).is_some_and(|r| r.colour_rate_written)
                && (sub || pose.name(track) != Some(b"MoveBox".as_slice()))
        };
        if !(0..pose.len()).any(driven) {
            return Ok(());
        }
        let targets = if sub {
            self.sub_targets.as_ref()
        } else {
            self.main_targets.as_ref()
        }
        .ok_or("controller binding metadata unavailable")?;
        for track in (0..pose.len()).filter(|&i| driven(i)) {
            let target = targets
                .get(track)
                .ok_or("sampled track exceeds retained controller bindings")?;
            let Some(target) = *target else {
                continue;
            }; // Absent object.
            self.resolve_colour_node(target)?;
        }
        for track in (0..pose.len()).filter(|&i| driven(i)) {
            let Some(target) = targets[track] else {
                continue;
            };
            let target = self.resolve_colour_node(target)?;
            let row = pose.row(track).unwrap();
            let mask = if row.colour_rate_lanes == 0 {
                15
            } else {
                row.colour_rate_lanes & 15
            };
            let object = &mut self.values.renderers[target];
            for lane in 0..4 {
                if mask & (1 << lane) != 0 {
                    object.value[lane] = row.colour_rate[lane];
                }
            }
            object.written |= mask != 0;
        }
        Ok(())
    }
}
impl ModelColourState {
    pub fn apply_writes(&mut self, writes: &[ColourWrite], sub: bool) -> Result<(), &'static str> {
        if writes.is_empty() {
            return Ok(());
        }
        let entries = if sub {
            &self.sub_entries
        } else {
            &self.main_entries
        }
        .as_ref()
        .ok_or("controller entries unavailable for colour writes")?;
        let tracks = if sub {
            &self.sub_tracks
        } else {
            &self.main_tracks
        }
        .as_ref()
        .ok_or("controller tracks unavailable for colour writes")?;
        let mut previous = None;
        for write in writes {
            let key = (write.track, write.channel);
            if previous.is_some_and(|last| last >= key) {
                return Err("sampled colour writes out of controller order");
            }
            previous = Some(key);
            let channel = tracks
                .get(write.track)
                .and_then(|track| track.channels.get(write.channel))
                .ok_or("sampled colour channel outside retained metadata")?;
            let expected = match channel.type_id {
                37..=39 => 0b0111,
                40 | 41 => {
                    let lane = channel.axis & 0x0f;
                    if lane >= 4 {
                        return Err("sampled colour component outside renderer quad");
                    }
                    1u8 << lane
                }
                42..=44 => 0b1000,
                _ => return Err("sampled colour channel has non-colour handler"),
            };
            if write.lanes != expected {
                return Err("sampled colour lane mask differs from native handler");
            }
            let entry = entries
                .iter()
                .find(|entry| (entry.track, entry.channel) == key)
                .ok_or("sampled colour channel has no controller entry")?;
            match (entry.interface, entry.target) {
                (ControllerInterface::Absent, _)
                | (ControllerInterface::Present, ControllerTarget::Absent) => continue,
                (ControllerInterface::Unqualified, _) | (_, ControllerTarget::Unqualified) => {
                    return Err("sampled colour controller interface or target unqualified");
                }
                (_, ControllerTarget::Collision { .. }) => {
                    return Err("sampled colour controller targets collision volume");
                }
                (ControllerInterface::Present, ControllerTarget::Differential) => {
                    return Err("sampled colour targets differential object");
                }
                (ControllerInterface::Present, ControllerTarget::Node(target)) => {
                    self.renderer_node_binding(target)?;
                }
            }
        }
        for write in writes {
            let entry = entries
                .iter()
                .find(|entry| entry.track == write.track && entry.channel == write.channel)
                .unwrap();
            if entry.interface != ControllerInterface::Present {
                continue;
            }
            let ControllerTarget::Node(target) = entry.target else {
                continue;
            };
            let Some(target) = self.renderer_node_binding(target)? else {
                continue;
            };
            let object = &mut self.values.renderers[target];
            for lane in 0..4 {
                if write.lanes & (1 << lane) != 0 {
                    object.value[lane] = write.value[lane];
                }
            }
            object.written = true;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_colour/ordered_colour_write_tests.rs"]
mod ordered_colour_write_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_colour/sampled_write_tests.rs"]
mod sampled_write_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ControllerInterface {
    Absent,
    Present,
    Unqualified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ControllerTarget {
    Absent,
    Node(usize),
    Differential,
    /// Selected RTA collision volume and byte offset within its live record.
    Collision {
        node: usize,
        volume: usize,
        field_offset: u8,
    },
    Unqualified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ControllerEntry {
    pub track: usize,
    pub channel: usize,
    pub interface: ControllerInterface,
    pub target: ControllerTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColourWrite {
    pub track: usize,
    pub channel: usize,
    pub value: [f32; 4],
    pub lanes: u8,
}
fn build_controller_entries(
    tracks: &[ColourControllerTrack],
    targets: &[Option<usize>],
    sub: bool,
    retained: bool,
) -> Vec<ControllerEntry> {
    let mut entries = Vec::new();
    for (track_index, track) in tracks.iter().enumerate() {
        let found = targets.get(track_index).copied().flatten();
        // Allocation is skipped for the entire track when its first selector
        // is below E0 and the model name is absent. A retained binding skips
        // every looked-up track that kept no node.
        let skipped = found.is_none()
            && track.lookup_name
            && (retained
                || track
                    .channels
                    .first()
                    .is_some_and(|channel| channel.selector < 0xe0));
        for (channel_index, channel) in track.channels.iter().enumerate() {
            let interface = if skipped {
                ControllerInterface::Absent
            } else if !(0..=336).contains(&channel.type_id)
                || channel.type_id == 84
                || (channel.parameter_kind == 2 && matches!(channel.type_id,30..=36|62..=78))
            {
                ControllerInterface::Unqualified
            } else {
                ControllerInterface::Present
            };
            let mut target = if channel.selector >= 0xf0 && channel.parameter_kind != 2 {
                ControllerTarget::Unqualified
            } else {
                found.map_or(ControllerTarget::Absent, ControllerTarget::Node)
            };

            if !sub
                && interface == ControllerInterface::Present
                && native_name_equal(&track.name, b"MoveBox\0\0\0\0\0\0\0\0\0")
            {
                target = ControllerTarget::Differential;
            }
            entries.push(ControllerEntry {
                track: track_index,
                channel: channel_index,
                interface,
                target,
            });
        }
    }
    entries
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedColourControllerRow {
    pub tracks: Vec<ColourControllerTrack>,
    pub entries: Vec<ControllerEntry>,
    pub targets: Vec<Option<usize>>,
    pub final_cursor: usize,
}
impl PreparedColourControllerRow {
    pub fn retained_bytes(&self) -> usize {
        self.tracks.capacity() * std::mem::size_of::<ColourControllerTrack>()
            + self
                .tracks
                .iter()
                .map(|track| {
                    track.channels.capacity() * std::mem::size_of::<ControllerChannel>()
                        + track
                            .channels
                            .iter()
                            .map(|channel| channel.parameter.capacity())
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self.entries.capacity() * std::mem::size_of::<ControllerEntry>()
            + self.targets.capacity() * std::mem::size_of::<Option<usize>>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.final_cursor as u32);
        fold(self.tracks.len() as u32);
        for track in &self.tracks {
            for byte in track.name {
                fold(u32::from(byte));
            }
            fold(track.name_hash);
            fold(u32::from(track.lookup_name));
            fold(track.channels.len() as u32);
            for channel in &track.channels {
                fold(channel.type_id as i32 as u32);
                fold(u32::from(channel.selector));
                fold(u32::from(channel.axis));
                fold(u32::from(channel.per_object_flag));
                fold(u32::from(channel.parameter_kind));
                fold(channel.key_count as i32 as u32);
                fold(channel.parameter.len() as u32);
                for byte in &channel.parameter {
                    fold(u32::from(*byte));
                }
            }
        }
        fold(self.entries.len() as u32);
        for entry in &self.entries {
            fold(entry.track as u32);
            fold(entry.channel as u32);
            fold(entry.interface as u32);
            match entry.target {
                ControllerTarget::Absent => fold(0),
                ControllerTarget::Node(node) => {
                    fold(1);
                    fold(node as u32);
                }
                ControllerTarget::Differential => fold(2),
                ControllerTarget::Unqualified => fold(3),
                ControllerTarget::Collision {
                    node,
                    volume,
                    field_offset,
                } => {
                    fold(4);
                    fold(node as u32);
                    fold(volume as u32);
                    fold(u32::from(field_offset));
                }
            }
        }
        fold(self.targets.len() as u32);
        for target in &self.targets {
            fold(target.map_or(u32::MAX, |node| node as u32));
        }
    }
}
impl ModelColourState {
    /// Resolve one precreated controller without replacing live main/sub
    /// bindings or moving the handler cursor. Commit `final_cursor` only at the
    /// caller's construction boundary after its other owners succeed.
    pub fn prepare_precreated_row(
        &self,
        tracks: &[ColourControllerTrack],
        sub: bool,
    ) -> Result<PreparedColourControllerRow, &'static str> {
        let mut candidate = self.clone();
        candidate.bind_tracks(tracks, sub);
        let (entries, targets) = if sub {
            (
                candidate.sub_entries.unwrap(),
                candidate.sub_targets.unwrap(),
            )
        } else {
            (
                candidate.main_entries.unwrap(),
                candidate.main_targets.unwrap(),
            )
        };
        if entries.iter().any(|entry| {
            entry.interface == ControllerInterface::Unqualified
                || entry.target == ControllerTarget::Unqualified
        }) {
            return Err("precreated controller interface or target unqualified");
        }
        Ok(PreparedColourControllerRow {
            tracks: tracks.to_vec(),
            entries,
            targets,
            final_cursor: candidate.name_cursor,
        })
    }
}

impl ModelColourState {
    pub fn complement_targets(&mut self, sub: bool) -> Result<Vec<Option<usize>>, &'static str> {
        let tracks = if sub {
            &self.sub_tracks
        } else {
            &self.main_tracks
        }
        .as_ref()
        .ok_or("complement track metadata unavailable")?;
        let entries = if sub {
            &self.sub_entries
        } else {
            &self.main_entries
        }
        .as_ref()
        .ok_or("complement controller entries unavailable")?;
        if entries.iter().any(|entry| {
            entry.interface == ControllerInterface::Unqualified
                || (entry.interface == ControllerInterface::Present
                    && entry.target == ControllerTarget::Unqualified)
        }) {
            return Err("complement controller destination or interface unqualified");
        }
        let mut cursor = self.name_cursor;
        let mut previous = ControllerTarget::Absent;
        let mut resolved = None;
        let mut targets = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.interface == ControllerInterface::Absent {
                targets.push(None);
                continue;
            }
            if entry.target != previous {
                let track = tracks
                    .get(entry.track)
                    .ok_or("complement entry track outside metadata")?;
                let hash = if track.name_hash == 0 {
                    native_name_hash(&track.name)
                } else {
                    track.name_hash
                };
                let start = cursor.min(self.layout.nodes.len().saturating_sub(1));
                resolved = (start..self.layout.nodes.len()).chain(0..start).find(|&i| {
                    let node = &self.layout.nodes[i];
                    node.name_hash == hash && native_name_equal(&track.name, &node.name)
                });
                if let Some(node) = resolved {
                    cursor = node;
                }
                previous = entry.target;
            }
            targets.push(resolved);
        }
        self.name_cursor = cursor;
        Ok(targets)
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_colour/runtime_entry_tests.rs"]
mod runtime_entry_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CloneControllerMode {
    ShareInterfaces,
    Recreate,
}
impl ModelColourState {
    pub fn clone_controller_mode(&self, sub: bool) -> Result<CloneControllerMode, &'static str> {
        let flags = if sub { self.sub_flags } else { self.main_flags }
            .ok_or("clone controller header flags unavailable")?;
        Ok(if flags[1] == 0 {
            CloneControllerMode::ShareInterfaces
        } else {
            CloneControllerMode::Recreate
        })
    }
}

impl ModelColourState {
    /// Rebuild clone controller bindings against the destination handler while
    /// preserving its independently retained renderer values. Unsupported
    /// owner paths leave the complete destination unchanged.
    pub fn clone_controller_from(&mut self, source: &Self, sub: bool) -> Result<(), &'static str> {
        let mode = source.clone_controller_mode(sub)?;
        let tracks = if sub {
            &source.sub_tracks
        } else {
            &source.main_tracks
        }
        .as_ref()
        .ok_or("clone source tracks unavailable")?;
        let mut next = self.clone();
        if mode == CloneControllerMode::Recreate {
            next.bind_tracks(tracks, sub);
            let entries = if sub {
                &next.sub_entries
            } else {
                &next.main_entries
            }
            .as_ref()
            .unwrap();
            if entries.iter().any(|entry| {
                entry.interface == ControllerInterface::Unqualified
                    || entry.target == ControllerTarget::Unqualified
            }) {
                return Err("clone recreation requires unqualified controller owner");
            }
        } else {
            let source_entries = if sub {
                &source.sub_entries
            } else {
                &source.main_entries
            }
            .as_ref()
            .ok_or("clone source entries unavailable")?;
            let mut entries = source_entries.clone();
            let mut track_targets: Vec<Option<Option<usize>>> = vec![None; tracks.len()];
            for entry in &mut entries {
                entry.target = ControllerTarget::Absent;
                if entry.interface == ControllerInterface::Absent {
                    continue;
                }
                if entry.interface == ControllerInterface::Unqualified {
                    return Err("clone source interface or modifier unqualified");
                }
                let track = tracks
                    .get(entry.track)
                    .ok_or("clone entry track outside metadata")?;
                let channel = track
                    .channels
                    .get(entry.channel)
                    .ok_or("clone entry channel outside metadata")?;
                if channel.selector < 0xf0 {
                    let hash = if track.name_hash == 0 {
                        native_name_hash(&track.name)
                    } else {
                        track.name_hash
                    };
                    let start = next
                        .name_cursor
                        .min(next.layout.nodes.len().saturating_sub(1));
                    if let Some(node) =
                        (start..next.layout.nodes.len()).chain(0..start).find(|&i| {
                            let node = &next.layout.nodes[i];
                            node.name_hash == hash && native_name_equal(&track.name, &node.name)
                        })
                    {
                        next.name_cursor = node;
                        entry.target = ControllerTarget::Node(node);
                    }
                }
                // The shared-interface branch passes no collision, so >=F0
                // keeps the cleared target.
                if !sub && native_name_equal(&track.name, b"MoveBox\0\0\0\0\0\0\0\0\0") {
                    entry.target = ControllerTarget::Differential;
                }
                let target = match entry.target {
                    ControllerTarget::Node(node) => Some(node),
                    _ => None,
                };
                let slot = &mut track_targets[entry.track];
                if slot.is_some_and(|prior| prior != target) {
                    return Err("clone track has distinct per-channel application targets");
                }
                *slot = Some(target);
            }
            let targets = track_targets.into_iter().map(Option::flatten).collect();
            if sub {
                next.sub_entries = Some(entries);
                next.sub_tracks = Some(tracks.clone());
                next.sub_targets = Some(targets);
            } else {
                next.main_entries = Some(entries);
                next.main_tracks = Some(tracks.clone());
                next.main_targets = Some(targets);
            }
        }
        if sub {
            next.sub_flags = source.sub_flags;
        } else {
            next.main_flags = source.main_flags;
        }
        *self = next;
        Ok(())
    }
}
