use crate::animation_colour::{
    ColourControllerTrack, ColourObjectId, ControllerInterface, ControllerTarget, ModelColourState,
    PreparedColourControllerRow,
};
use crate::animation_precreate::collision::CollisionControllerLayout;
use crate::animation_texture_modifier::TextureModifierLayout;
use lycoris_formats::{chain, model, physique, ssf};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModifierValue {
    Morph {
        id: u32,
        initial: u32,
        low: u32,
        high: u32,
    },
    Rgba {
        initial: [u32; 4],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModifierOwner {
    pub mesh: ColourObjectId,
    pub modifier: ColourObjectId,
    pub value: ModifierValue,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModifierModelLayout {
    pub owners: Vec<ModifierOwner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModifierEntryBinding {
    pub track: usize,
    pub channel: usize,
    pub owner: ModifierOwner,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedNativeModifierRow {
    pub controller: PreparedColourControllerRow,
    pub modifiers: Vec<ModifierEntryBinding>,
}

impl ModifierModelLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, 65_536)?;
        let mut owners = Vec::new();
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, 65_536, 65_536)?;
            for attached in model::modifiers(&tree, &segments, physique::ModifierLimits::default())?
            {
                let Some(mesh_node) = attached.node.mesh_node else {
                    continue;
                };
                let value = match attached.modifier {
                    model::Modifier::Morph(morph) => ModifierValue::Morph {
                        id: morph.id,
                        initial: morph.initial.to_bits(),
                        low: morph.low.to_bits(),
                        high: morph.high.to_bits(),
                    },
                    model::Modifier::Rgba(rgba) => ModifierValue::Rgba {
                        initial: rgba.initial.map(f32::to_bits),
                    },
                    _ => continue,
                };
                owners.try_reserve(1).map_err(io::Error::other)?;
                owners.push(ModifierOwner {
                    mesh: ColourObjectId {
                        tree_offset: segment.offset,
                        node: mesh_node,
                    },
                    modifier: ColourObjectId {
                        tree_offset: segment.offset,
                        node: attached.node.node,
                    },
                    value,
                });
            }
        }
        Ok(Self { owners })
    }

    /// Matches the Morph's ID. Kind-6 traversal takes the first modifier, so
    /// multiple RGBA owners for one mesh require their original list order
    /// before they can be qualified.
    pub fn resolve(
        &self,
        mesh: ColourObjectId,
        type_id: i16,
        parameter: &[u8],
    ) -> Option<ModifierOwner> {
        self.resolve_checked(mesh, type_id, parameter)
            .ok()
            .flatten()
    }

    pub fn resolve_checked(
        &self,
        mesh: ColourObjectId,
        type_id: i16,
        parameter: &[u8],
    ) -> Result<Option<ModifierOwner>, &'static str> {
        let morph_id = if (62..=64).contains(&type_id) {
            Some(u32::from_le_bytes(
                parameter
                    .get(..4)
                    .ok_or("short Morph ID parameter")?
                    .try_into()
                    .map_err(|_| "short Morph ID parameter")?,
            ))
        } else {
            None
        };
        let mut matches = self.owners.iter().copied().filter(|owner| {
            owner.mesh == mesh
                && match (type_id, owner.value) {
                    (62..=64, ModifierValue::Morph { id, .. }) => Some(id) == morph_id,
                    (68..=75, ModifierValue::Rgba { .. }) => true,
                    _ => false,
                }
        });
        let first = matches.next();
        if matches.next().is_some() {
            return Err("modifier owner order ambiguous");
        }
        Ok(first)
    }
}

pub fn native_failed_row_reached_prefix(
    model: &ModelColourState,
    tracks: &[ColourControllerTrack],
    sub: bool,
) -> Option<(usize, Vec<ColourControllerTrack>)> {
    let mut candidate = model.clone();
    let mut reached = Vec::new();
    for track in tracks {
        candidate.bind_tracks(std::slice::from_ref(track), sub);
        let entries = if sub {
            candidate.sub_entries.as_ref()
        } else {
            candidate.main_entries.as_ref()
        }
        .unwrap();
        let failed_channel = entries
            .iter()
            .filter(|entry| {
                entry.interface != ControllerInterface::Absent
                    && (track.channels[entry.channel].type_id == 84
                        || !(0..=336).contains(&track.channels[entry.channel].type_id))
            })
            .map(|entry| entry.channel)
            .min();
        if let Some(failed_channel) = failed_channel {
            let mut prefix = track.clone();
            prefix.channels.truncate(failed_channel);
            if !prefix.channels.is_empty() {
                reached.push(prefix);
            }
            return Some((candidate.name_cursor, reached));
        }
        reached.push(track.clone());
    }
    None
}

pub fn native_failed_row_cursor(
    model: &ModelColourState,
    tracks: &[ColourControllerTrack],
    sub: bool,
) -> Option<usize> {
    native_failed_row_reached_prefix(model, tracks, sub).map(|(cursor, _)| cursor)
}

/// Whether creating a row on its kept nodes stops at a channel with no
/// allocation arm.
pub fn native_retained_row_fails(
    model: &ModelColourState,
    tracks: &[ColourControllerTrack],
    kept: &[Option<usize>],
    sub: bool,
) -> bool {
    let mut candidate = model.clone();
    candidate.bind_retained_tracks(tracks, kept, sub);
    let entries = if sub {
        candidate.sub_entries
    } else {
        candidate.main_entries
    };
    entries.unwrap_or_default().iter().any(|entry| {
        let type_id = tracks[entry.track].channels[entry.channel].type_id;
        entry.interface != ControllerInterface::Absent
            && (type_id == 84 || !(0..=336).contains(&type_id))
    })
}

/// Build name/target bindings without mutating the active handler. Only
/// modifier branches with an exact decoded IDOM owner become qualified; all
/// other unowned interfaces and collision targets remain typed refusals.
pub fn prepare_native_modifier_row(
    model: &ModelColourState,
    tracks: &[ColourControllerTrack],
    layout: &ModifierModelLayout,
    texture_layout: &TextureModifierLayout,
    collision_layout: &CollisionControllerLayout,
    sub: bool,
) -> Result<PreparedNativeModifierRow, &'static str> {
    let mut candidate = model.clone();
    candidate.bind_tracks(tracks, sub);
    qualify_native_row(
        model,
        candidate,
        tracks,
        layout,
        texture_layout,
        collision_layout,
        sub,
    )
}

/// A row created again binds the nodes it kept; nothing is searched and the
/// cursor stays.
pub fn prepare_retained_native_modifier_row(
    model: &ModelColourState,
    tracks: &[ColourControllerTrack],
    kept: &[Option<usize>],
    layout: &ModifierModelLayout,
    texture_layout: &TextureModifierLayout,
    collision_layout: &CollisionControllerLayout,
    sub: bool,
) -> Result<PreparedNativeModifierRow, &'static str> {
    let mut candidate = model.clone();
    candidate.bind_retained_tracks(tracks, kept, sub);
    qualify_native_row(
        model,
        candidate,
        tracks,
        layout,
        texture_layout,
        collision_layout,
        sub,
    )
}

fn qualify_native_row(
    model: &ModelColourState,
    mut candidate: ModelColourState,
    tracks: &[ColourControllerTrack],
    layout: &ModifierModelLayout,
    texture_layout: &TextureModifierLayout,
    collision_layout: &CollisionControllerLayout,
    sub: bool,
) -> Result<PreparedNativeModifierRow, &'static str> {
    let (mut entries, targets) = if sub {
        (
            candidate.sub_entries.take().unwrap(),
            candidate.sub_targets.take().unwrap(),
        )
    } else {
        (
            candidate.main_entries.take().unwrap(),
            candidate.main_targets.take().unwrap(),
        )
    };
    let mut modifiers = Vec::new();
    for entry in &mut entries {
        let channel = &tracks[entry.track].channels[entry.channel];
        if entry.interface == ControllerInterface::Unqualified {
            if channel.parameter_kind != 2 {
                return Err("precreated controller interface unqualified");
            }
            let mesh = targets
                .get(entry.track)
                .copied()
                .flatten()
                .map(|node| {
                    model
                        .layout
                        .nodes
                        .get(node)
                        .map(|source| source.object)
                        .ok_or("modifier controller mesh target out of range")
                })
                .transpose()?;
            match channel.type_id {
                62..=64 | 68..=75 => {
                    if let Some(mesh) = mesh {
                        if let Some(owner) =
                            layout.resolve_checked(mesh, channel.type_id, &channel.parameter)?
                        {
                            modifiers.push(ModifierEntryBinding {
                                track: entry.track,
                                channel: entry.channel,
                                owner,
                            });
                        }
                    }
                }
                30..=36 | 65..=67 | 76..=78 => {
                    if let Some(mesh) = mesh {
                        // A search miss is a valid entry with a null target.
                        // Runtime binding resolves the same selected SPF owner
                        // after this row's prepared tracks/targets are installed.
                        texture_layout.resolve_checked(
                            mesh,
                            channel.type_id,
                            &channel.parameter,
                        )?;
                    }
                }
                _ => return Err("precreated controller interface unqualified"),
            }
            entry.interface = ControllerInterface::Present;
        }
        if entry.target == ControllerTarget::Unqualified {
            let target = match channel.selector {
                0xf0..=0xf3 => collision_layout.resolve_checked(
                    &tracks[entry.track].name,
                    &channel.parameter,
                    channel.selector,
                )?,
                0xf4..=0xff => None,
                _ => return Err("precreated controller target unqualified"),
            };
            entry.target = target.map_or(ControllerTarget::Absent, |target| {
                ControllerTarget::Collision {
                    node: target.node,
                    volume: target.volume,
                    field_offset: target.field_offset,
                }
            });
        }
    }
    Ok(PreparedNativeModifierRow {
        controller: PreparedColourControllerRow {
            tracks: tracks.to_vec(),
            entries,
            targets,
            final_cursor: candidate.name_cursor,
        },
        modifiers,
    })
}

/// Live modifier object fields, separate from immutable selected-model IDOM
/// identity. The actor owns this across main/sub switches and checkpoints.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModifierRuntimeState {
    installed: bool,
    owners: Vec<ModifierOwner>,
    values: Vec<ModifierValue>,
    main_bindings: Vec<ModifierEntryBinding>,
    sub_bindings: Vec<ModifierEntryBinding>,
    main_axes: Vec<(usize, usize, u8)>,
    sub_axes: Vec<(usize, usize, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ModifierEntryStamp {
    Scalar(f32),
    Vector([f32; 3]),
}

impl ModifierRuntimeState {
    pub fn from_layout(layout: &ModifierModelLayout) -> io::Result<Self> {
        let mut owners = Vec::new();
        owners
            .try_reserve_exact(layout.owners.len())
            .map_err(io::Error::other)?;
        owners.extend_from_slice(&layout.owners);
        let mut values = Vec::new();
        values
            .try_reserve_exact(layout.owners.len())
            .map_err(io::Error::other)?;
        values.extend(layout.owners.iter().map(|owner| match owner.value {
            ModifierValue::Morph {
                id,
                initial,
                low,
                high,
            } => {
                let value = f32::from_bits(initial);
                let lo = f32::from_bits(low);
                let hi = f32::from_bits(high);
                let capped = if value < hi { value } else { hi };
                let clamped = if capped > lo { capped } else { lo };
                ModifierValue::Morph {
                    id,
                    initial: clamped.to_bits(),
                    low,
                    high,
                }
            }
            other => other,
        }));
        Ok(Self {
            installed: true,
            owners,
            values,
            main_bindings: Vec::new(),
            sub_bindings: Vec::new(),
            main_axes: Vec::new(),
            sub_axes: Vec::new(),
        })
    }
    pub fn bind(&mut self, plan: &PreparedNativeModifierRow, sub: bool) -> io::Result<()> {
        let target = if sub {
            &mut self.sub_bindings
        } else {
            &mut self.main_bindings
        };
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(plan.modifiers.len())
            .map_err(io::Error::other)?;
        bindings.extend_from_slice(&plan.modifiers);
        *target = bindings;
        let axes: Vec<_> = plan
            .modifiers
            .iter()
            .map(|binding| {
                (
                    binding.track,
                    binding.channel,
                    plan.controller.tracks[binding.track].channels[binding.channel].axis,
                )
            })
            .collect();
        if sub {
            self.sub_axes = axes;
        } else {
            self.main_axes = axes;
        }
        Ok(())
    }
    pub fn clear_bindings(&mut self, sub: bool) {
        if sub {
            self.sub_bindings.clear();
            self.sub_axes.clear();
        } else {
            self.main_bindings.clear();
            self.main_axes.clear();
        }
    }
    fn binding_axes(&self, sub: bool) -> &[(usize, usize, u8)] {
        if sub { &self.sub_axes } else { &self.main_axes }
    }
    pub fn installed(&self) -> bool {
        self.installed
    }
    pub fn layout(&self) -> ModifierModelLayout {
        ModifierModelLayout {
            owners: self.owners.clone(),
        }
    }
    /// Live IDOM kind-6 values that differ from the model's initial bytes.
    /// Setting values can skip a later store without restoring those bytes,
    /// and applying the RGBA modifier still reads the retained quad.
    /// Unchanged values need no sidecar because the renderer has the same model.
    pub fn changed_rgba_values(&self) -> impl Iterator<Item = (ModifierOwner, [f32; 4])> + '_ {
        self.owners
            .iter()
            .copied()
            .zip(self.values.iter().copied())
            .filter_map(|(owner, value)| match value {
                ModifierValue::Rgba { initial } if value != owner.value => {
                    Some((owner, initial.map(f32::from_bits)))
                }
                _ => None,
            })
    }

    pub fn bindings(&self, sub: bool) -> &[ModifierEntryBinding] {
        if sub {
            &self.sub_bindings
        } else {
            &self.main_bindings
        }
    }
    pub fn binding_for_entry(
        &self,
        track: usize,
        channel: usize,
        sub: bool,
    ) -> Option<ModifierEntryBinding> {
        self.bindings(sub)
            .iter()
            .copied()
            .find(|binding| binding.track == track && binding.channel == channel)
    }

    pub fn bind_current(
        &mut self,
        model: &ModelColourState,
        sub: bool,
    ) -> Result<(), &'static str> {
        let (tracks, entries) = if sub {
            (model.sub_tracks.as_ref(), model.sub_entries.as_ref())
        } else {
            (model.main_tracks.as_ref(), model.main_entries.as_ref())
        };
        let (Some(tracks), Some(entries)) = (tracks, entries) else {
            if sub {
                self.sub_bindings.clear();
                self.sub_axes.clear();
            } else {
                self.main_bindings.clear();
                self.main_axes.clear();
            }
            return Ok(());
        };
        let layout = ModifierModelLayout {
            owners: self.owners.clone(),
        };
        if !self.installed
            && entries.iter().any(|entry| {
                let channel = &tracks[entry.track].channels[entry.channel];
                entry.interface != ControllerInterface::Absent
                    && channel.parameter_kind == 2
                    && matches!(channel.type_id, 62..=64 | 68..=75)
            })
        {
            return Err("selected model IDOM metadata unavailable");
        }
        let mut bindings = Vec::new();
        let mut axes = Vec::new();
        for entry in entries {
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or("modifier entry outside bound tracks")?;
            if channel.parameter_kind != 2 || !matches!(channel.type_id, 62..=64 | 68..=75) {
                continue;
            }
            if entry.interface == ControllerInterface::Absent {
                continue;
            }
            let targets = if sub {
                model.sub_targets.as_ref()
            } else {
                model.main_targets.as_ref()
            };
            if let Some(node) = targets
                .and_then(|targets| targets.get(entry.track))
                .copied()
                .flatten()
            {
                let mesh = model
                    .layout
                    .nodes
                    .get(node)
                    .ok_or("modifier entry model target outside layout")?
                    .object;
                if let Some(owner) =
                    layout.resolve_checked(mesh, channel.type_id, &channel.parameter)?
                {
                    bindings.push(ModifierEntryBinding {
                        track: entry.track,
                        channel: entry.channel,
                        owner,
                    });
                    axes.push((entry.track, entry.channel, channel.axis));
                }
            }
        }
        if sub {
            self.sub_bindings = bindings;
            self.sub_axes = axes;
        } else {
            self.main_bindings = bindings;
            self.main_axes = axes;
        }
        Ok(())
    }
    /// Ordered SAF sidecar stores land on the exact bound IDOM object.
    pub fn apply_write(
        &mut self,
        write: crate::animation_driver::ModifierWrite,
        sub: bool,
    ) -> Result<(), &'static str> {
        let Some(binding) = self.binding_for_entry(write.track, write.channel, sub) else {
            return if self.installed && matches!(write.type_id, 62..=64 | 68..=75) {
                Ok(()) // an entry with a null target leaves the object untouched
            } else {
                Err("sampled modifier channel has no qualified IDOM metadata")
            };
        };
        use crate::animation_driver::ModifierWriteValue;
        match (write.type_id, write.value) {
            (62..=64, ModifierWriteValue::Scalar(value)) => self.apply_morph(&binding, value),
            (68..=70, ModifierWriteValue::Vector(rgb)) => {
                self.apply_rgba_lanes(&binding, [Some(rgb[0]), Some(rgb[1]), Some(rgb[2]), None])
            }
            (71..=72, ModifierWriteValue::Scalar(value)) => {
                let axis = self
                    .binding_axes(sub)
                    .iter()
                    .find(|(track, channel, _)| *track == write.track && *channel == write.channel)
                    .map(|(_, _, axis)| *axis)
                    .ok_or("RGBA binding axis unavailable")?;
                let mut lanes = [None; 4];
                *lanes
                    .get_mut(usize::from(axis & 0xf))
                    .ok_or("RGBA axis outside quad")? = Some(value);
                self.apply_rgba_lanes(&binding, lanes)
            }
            (73..=75, ModifierWriteValue::Scalar(value)) => {
                self.apply_rgba_lanes(&binding, [None, None, None, Some(value)])
            }
            _ => Err("sampled modifier write type or value unqualified"),
        }
    }
    fn index(&self, binding: &ModifierEntryBinding) -> Option<usize> {
        self.owners.iter().position(|owner| *owner == binding.owner)
    }
    pub fn apply_morph(
        &mut self,
        binding: &ModifierEntryBinding,
        weight: f32,
    ) -> Result<(), &'static str> {
        let index = self.index(binding).ok_or("modifier owner not installed")?;
        let ModifierValue::Morph { id, low, high, .. } = self.values[index] else {
            return Err("modifier owner is not Morph");
        };
        let low = f32::from_bits(low);
        let high = f32::from_bits(high);

        let capped = if weight < high { weight } else { high };
        let current = if capped > low { capped } else { low };
        self.values[index] = ModifierValue::Morph {
            id,
            initial: current.to_bits(),
            low: low.to_bits(),
            high: high.to_bits(),
        };
        Ok(())
    }
    pub fn apply_rgba_lanes(
        &mut self,
        binding: &ModifierEntryBinding,
        lanes: [Option<f32>; 4],
    ) -> Result<(), &'static str> {
        let index = self.index(binding).ok_or("modifier owner not installed")?;
        let ModifierValue::Rgba { mut initial } = self.values[index] else {
            return Err("modifier owner is not RGBA");
        };
        for (slot, lane) in initial.iter_mut().zip(lanes) {
            if let Some(value) = lane {
                *slot = value.to_bits();
            }
        }
        self.values[index] = ModifierValue::Rgba { initial };
        Ok(())
    }
    pub fn stamp_for_entry(
        &self,
        binding: &ModifierEntryBinding,
        type_id: i16,
        axis: u8,
    ) -> Result<ModifierEntryStamp, &'static str> {
        let index = self.index(binding).ok_or("modifier owner not installed")?;
        match (type_id, self.values[index]) {
            (62..=64, ModifierValue::Morph { initial, .. }) => {
                Ok(ModifierEntryStamp::Scalar(f32::from_bits(initial)))
            }
            (68..=70, ModifierValue::Rgba { initial }) => Ok(ModifierEntryStamp::Vector([
                f32::from_bits(initial[0]),
                f32::from_bits(initial[1]),
                f32::from_bits(initial[2]),
            ])),
            (71..=72, ModifierValue::Rgba { initial }) => initial
                .get(usize::from(axis & 0xf))
                .copied()
                .map(f32::from_bits)
                .map(ModifierEntryStamp::Scalar)
                .ok_or("RGBA axis outside quad"),
            (73..=75, ModifierValue::Rgba { initial }) => {
                Ok(ModifierEntryStamp::Scalar(f32::from_bits(initial[3])))
            }
            _ => Err("modifier entry type does not match owner"),
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.owners.capacity() * std::mem::size_of::<ModifierOwner>()
            + self.values.capacity() * std::mem::size_of::<ModifierValue>()
            + (self.main_bindings.capacity() + self.sub_bindings.capacity())
                * std::mem::size_of::<ModifierEntryBinding>()
            + (self.main_axes.capacity() + self.sub_axes.capacity())
                * std::mem::size_of::<(usize, usize, u8)>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.installed));
        fold(self.owners.len() as u32);
        for axes in [&self.main_axes, &self.sub_axes] {
            fold(axes.len() as u32);
            for (track, channel, axis) in axes {
                fold(*track as u32);
                fold(*channel as u32);
                fold(u32::from(*axis));
            }
        }
        for bindings in [&self.main_bindings, &self.sub_bindings] {
            fold(bindings.len() as u32);
            for binding in bindings {
                fold(binding.track as u32);
                fold(binding.channel as u32);
                fold(binding.owner.mesh.tree_offset as u32);
                fold(binding.owner.mesh.node as u32);
                fold(binding.owner.modifier.tree_offset as u32);
                fold(binding.owner.modifier.node as u32);
            }
        }
        for (owner, value) in self.owners.iter().zip(&self.values) {
            fold(owner.mesh.tree_offset as u32);
            fold(owner.mesh.node as u32);
            fold(owner.modifier.tree_offset as u32);
            fold(owner.modifier.node as u32);
            match (owner.value, value) {
                (
                    ModifierValue::Morph {
                        id,
                        initial,
                        low,
                        high,
                    },
                    ModifierValue::Morph {
                        initial: current, ..
                    },
                ) => {
                    for word in [1, id, initial, low, high, *current] {
                        fold(word);
                    }
                }
                (ModifierValue::Rgba { initial }, ModifierValue::Rgba { initial: current }) => {
                    fold(2);
                    for word in initial.into_iter().chain(*current) {
                        fold(word);
                    }
                }
                _ => fold(u32::MAX),
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_precreate/modifiers/tests.rs"]
mod tests;
