//! Selected-model SPF texture modifier ownership used by native SAF kind-2 rows.
//! This reader preserves the FPS attachment identity before any sampled value
//! can be associated with a controller entry.
use crate::animation_colour::ColourObjectId;
use lycoris_formats::{chain, fps, palette_morph, ssf, texture_order, uv_shift_modifier};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextureModifierValue {
    Scroll { counters: [i32; 2] },

    Order { frame: i32 },

    Palette { parameter_bits: u32, variant: i16 },

    UvShift { lanes: [u32; 2] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextureModifierOwner {
    pub mesh: ColourObjectId,
    pub segment_offset: usize,
    pub record_offset: usize,
    pub slot: i32,
    /// Native texture animation +0x3C, used by named palette AutoRate.
    pub id: u32,
    pub name: [u32; 2],
    pub value: TextureModifierValue,
    pub scroll_record: Option<texture_order::ScrollRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureModifierLayout {
    pub owners: Vec<TextureModifierOwner>,
    /// A relocated kind-5 SPFTEXTURE name could not be resolved from bytes.
    /// Such a row cannot be qualified by an unrelated source name.
    pub unresolved_names: Vec<(ColourObjectId, i32)>,
}

impl TextureModifierLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, 65_536)?;
        let mut result = Self::default();
        for tree_segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(tree_segment, 65_536, 65_536)?;
            for (node_index, node) in tree.nodes.iter().enumerate() {
                if !matches!(node.category(), 0 | 2) || node.node_type() != 1 {
                    continue;
                }
                let source = tree.spf_attachment_source(node_index)?;

                if source != node_index {
                    continue;
                }
                let Some(segment_index) = tree.nodes[source].referenced_segment(&segments)? else {
                    continue;
                };
                let segment = &segments[segment_index];
                if segment.magic != *b"FPS\0" {
                    continue;
                }
                let mesh = ColourObjectId {
                    tree_offset: tree_segment.offset,
                    node: node_index,
                };
                let mut insert = |slot: i32,
                                  id: u32,
                                  offset: usize,
                                  value: TextureModifierValue,
                                  scroll_record: Option<texture_order::ScrollRecord>|
                 -> io::Result<()> {
                    let name = fps::texture_name_package(package, segment, slot, 65_536, |_| {
                        Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "relocated SPFTEXTURE name",
                        ))
                    });
                    match name {
                        Ok(Some(name)) => {
                            result.owners.try_reserve(1).map_err(io::Error::other)?;
                            result.owners.push(TextureModifierOwner {
                                mesh,
                                segment_offset: segment.offset,
                                record_offset: offset,
                                slot,
                                id,
                                name,
                                value,
                                scroll_record,
                            });
                        }
                        Ok(None) => {} // Native attachment constructor finds no texture.
                        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                            result
                                .unresolved_names
                                .try_reserve(1)
                                .map_err(io::Error::other)?;
                            result.unresolved_names.push((mesh, slot));
                        }
                        Err(error) => return Err(error),
                    }
                    Ok(())
                };

                for record in texture_order::order_records(segment, 65_536)? {
                    insert(
                        record.slot,
                        record.id,
                        record.offset,
                        TextureModifierValue::Order { frame: 0 },
                        None,
                    )?;
                }
                for record in texture_order::scroll_records(segment, 65_536)? {
                    insert(
                        record.slot,
                        record.id,
                        record.offset,
                        TextureModifierValue::Scroll { counters: [0; 2] },
                        Some(record),
                    )?;
                }
                for record in palette_morph::records(segment, 65_536)? {
                    insert(
                        i32::from(record.slot),
                        record.word_08,
                        record.offset,
                        TextureModifierValue::Palette {
                            parameter_bits: record.parameter_bits,
                            variant: record.variant,
                        },
                        None,
                    )?;
                }
            }

            for node in &tree.nodes {
                if node.node_type() != 0x44 {
                    continue;
                }
                let Ok(parent) = usize::try_from(node.parent()?) else {
                    continue;
                };
                let Some(mesh_node) = tree.nodes.get(parent) else {
                    continue;
                };
                if !matches!(mesh_node.category(), 0 | 2) || mesh_node.node_type() != 1 {
                    continue;
                }
                let Some(segment_index) = node.referenced_segment(&segments)? else {
                    continue;
                };
                let segment = &segments[segment_index];
                let lanes = uv_shift_modifier::initial_lanes(segment)?;
                result.owners.try_reserve(1).map_err(io::Error::other)?;
                result.owners.push(TextureModifierOwner {
                    mesh: ColourObjectId {
                        tree_offset: tree_segment.offset,
                        node: parent,
                    },
                    segment_offset: segment.offset,
                    record_offset: 0,
                    slot: 0,
                    id: 0,
                    name: [0; 2],
                    value: TextureModifierValue::UvShift { lanes },
                    scroll_record: None,
                });
            }
        }
        Ok(result)
    }

    pub fn resolve_checked(
        &self,
        mesh: ColourObjectId,
        type_id: i16,
        parameter: &[u8],
    ) -> Result<Option<TextureModifierOwner>, &'static str> {
        if (65..=67).contains(&type_id) {
            return Ok(self.owners.iter().copied().find(|owner| {
                owner.mesh == mesh && matches!(owner.value, TextureModifierValue::UvShift { .. })
            }));
        }
        if !matches!(type_id, 30..=36 | 76..=78) {
            return Err("not a texture modifier channel");
        }
        let words = parameter
            .get(..8)
            .ok_or("short texture modifier parameter")?;
        let name = [
            u32::from_le_bytes(words[..4].try_into().unwrap()),
            u32::from_le_bytes(words[4..8].try_into().unwrap()),
        ];
        let variant = if (76..=78).contains(&type_id) {
            Some(i32::from_le_bytes(
                parameter
                    .get(8..12)
                    .ok_or("short palette variant parameter")?
                    .try_into()
                    .unwrap(),
            ))
        } else {
            None
        };
        if self
            .unresolved_names
            .iter()
            .any(|(owner, _)| *owner == mesh)
        {
            return Err("selected-model relocated texture name unresolved");
        }
        Ok(self.owners.iter().copied().find(|owner| {
            if owner.mesh != mesh || owner.name != name {
                return false;
            }
            match (type_id, owner.value) {
                (30..=32, TextureModifierValue::Scroll { .. }) => true,
                (33..=36, TextureModifierValue::Order { .. }) => true,
                (
                    76..=78,
                    TextureModifierValue::Palette {
                        variant: actual, ..
                    },
                ) => variant == Some(i32::from(actual)),
                _ => false,
            }
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PaletteLiveValue {
    pub mesh: ColourObjectId,
    pub segment_offset: usize,
    pub record_offset: usize,
    pub slot: i32,
    pub id: u32,
    pub variant: i16,
    pub value: f32,
}

/// One selected-model texture modifier in native attachment order. Record
/// identity distinguishes duplicate slot/name attachments; `initial` is the
/// constructor value and `value` is the retained live field after SAF or
/// named script writes. UV records come from IDOM, with record_offset zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextureLiveValue {
    pub mesh: ColourObjectId,
    pub segment_offset: usize,
    pub record_offset: usize,
    pub slot: i32,
    pub id: u32,
    pub name: [u32; 2],
    pub initial: TextureModifierValue,
    pub value: TextureModifierValue,
    pub scroll_record: Option<texture_order::ScrollRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextureModifierEntryBinding {
    pub track: usize,
    pub channel: usize,
    pub axis: u8,
    pub owner: TextureModifierOwner,
}

/// Runtime fields are separate from immutable package records. Cloning this
/// owner carries both the current values and main/sub controller pointers.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureModifierRuntimeState {
    installed: bool,
    layout: TextureModifierLayout,
    values: Vec<TextureModifierValue>,
    main_bindings: Vec<TextureModifierEntryBinding>,
    sub_bindings: Vec<TextureModifierEntryBinding>,
}
impl TextureModifierRuntimeState {
    pub fn from_layout(layout: TextureModifierLayout) -> io::Result<Self> {
        let mut values = Vec::new();
        values
            .try_reserve_exact(layout.owners.len())
            .map_err(io::Error::other)?;
        values.extend(layout.owners.iter().map(|owner| owner.value));
        Ok(Self {
            installed: true,
            layout,
            values,
            main_bindings: Vec::new(),
            sub_bindings: Vec::new(),
        })
    }
    pub fn installed(&self) -> bool {
        self.installed
    }
    pub fn layout(&self) -> &TextureModifierLayout {
        &self.layout
    }
    pub fn bindings(&self, sub: bool) -> &[TextureModifierEntryBinding] {
        if sub {
            &self.sub_bindings
        } else {
            &self.main_bindings
        }
    }
    pub fn bind_current(
        &mut self,
        model: &crate::animation_colour::ModelColourState,
        sub: bool,
    ) -> Result<(), &'static str> {
        use crate::animation_colour::ControllerInterface;
        let tracks = if sub {
            model.sub_tracks.as_ref()
        } else {
            model.main_tracks.as_ref()
        };
        let entries = if sub {
            model.sub_entries.as_ref()
        } else {
            model.main_entries.as_ref()
        };
        let targets = if sub {
            model.sub_targets.as_ref()
        } else {
            model.main_targets.as_ref()
        };
        let (Some(tracks), Some(entries)) = (tracks, entries) else {
            if sub {
                self.sub_bindings.clear();
            } else {
                self.main_bindings.clear();
            }
            return Ok(());
        };
        let mut bindings = Vec::new();
        for entry in entries {
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or("texture entry outside bound tracks")?;
            if channel.parameter_kind != 2
                || !matches!(channel.type_id, 30..=36 | 65..=67 | 76..=78)
            {
                continue;
            }
            if entry.interface == ControllerInterface::Absent {
                continue;
            }
            if !self.installed {
                return Err("selected-model SPF texture metadata unavailable");
            }
            let Some(node) = targets
                .and_then(|rows| rows.get(entry.track))
                .copied()
                .flatten()
            else {
                continue;
            };
            let mesh = model
                .layout
                .nodes
                .get(node)
                .ok_or("texture mesh target outside model layout")?
                .object;
            if let Some(owner) =
                self.layout
                    .resolve_checked(mesh, channel.type_id, &channel.parameter)?
            {
                bindings.push(TextureModifierEntryBinding {
                    track: entry.track,
                    channel: entry.channel,
                    axis: channel.axis,
                    owner,
                });
            }
        }
        if sub {
            self.sub_bindings = bindings;
        } else {
            self.main_bindings = bindings;
        }
        Ok(())
    }
    fn index(&self, owner: TextureModifierOwner) -> Result<usize, &'static str> {
        self.layout
            .owners
            .iter()
            .position(|row| *row == owner)
            .ok_or("texture modifier owner no longer installed")
    }
    pub fn stamp(
        &self,
        binding: &TextureModifierEntryBinding,
        type_id: i16,
    ) -> Result<f32, &'static str> {
        let value = self.values[self.index(binding.owner)?];
        match (type_id, value) {
            (30..=32, TextureModifierValue::Scroll { counters }) => {
                Ok(counters[usize::from(binding.axis & 0xf != 0)] as f32)
            }
            (33..=36, TextureModifierValue::Order { frame }) => Ok(frame as f32),
            (76..=78, TextureModifierValue::Palette { parameter_bits, .. }) => {
                Ok(f32::from_bits(parameter_bits))
            }
            (65..=67, TextureModifierValue::UvShift { lanes }) => lanes
                .get(usize::from(binding.axis & 0xf))
                .map(|bits| f32::from_bits(*bits))
                .ok_or("UV modifier axis outside pair"),
            _ => Err("texture stamp kind mismatch"),
        }
    }
    pub fn apply_write(
        &mut self,
        write: crate::animation_driver::ModifierWrite,
        sub: bool,
    ) -> Result<(), &'static str> {
        use crate::animation_driver::ModifierWriteValue;
        if !matches!(write.type_id, 30..=36 | 65..=67 | 76..=78) {
            return Err("not a texture modifier write");
        }
        let Some(binding) = self
            .bindings(sub)
            .iter()
            .find(|binding| binding.track == write.track && binding.channel == write.channel)
            .copied()
        else {
            return if self.installed {
                Ok(())
            } else {
                Err("texture modifier metadata unavailable")
            };
        };
        let ModifierWriteValue::Scalar(value) = write.value else {
            return Err("texture modifier requires scalar sample");
        };
        if !value.is_finite() {
            return Err("nonfinite texture modifier sample");
        }
        let index = self.index(binding.owner)?;
        let old = self.values[index];
        self.values[index] = match (write.type_id, old) {
            (30..=32, TextureModifierValue::Scroll { mut counters }) => {
                // 234C08..234D60: signed half bias, cvt.w.s, axis low nibble.
                counters[usize::from(binding.axis & 0xf != 0)] = biased_integer(value);
                TextureModifierValue::Scroll { counters }
            }
            (33..=36, TextureModifierValue::Order { .. }) => TextureModifierValue::Order {
                frame: biased_integer_if(value, write.type_id != 36),
            },
            (76..=78, TextureModifierValue::Palette { variant, .. }) => {
                TextureModifierValue::Palette {
                    parameter_bits: (value * f32::from_bits(0x3c23_d70a)).to_bits(),
                    variant,
                }
            }
            (65..=67, TextureModifierValue::UvShift { mut lanes }) => {
                *lanes
                    .get_mut(usize::from(binding.axis & 0xf))
                    .ok_or("UV modifier axis outside pair")? = value.to_bits();
                TextureModifierValue::UvShift { lanes }
            }
            _ => return Err("texture modifier write kind mismatch"),
        };
        Ok(())
    }

    pub fn apply_camera_scroll(
        &mut self,
        mesh: ColourObjectId,
        segment_offset: usize,
        record_offset: usize,
        axis: [f32; 3],
        to_camera: [f32; 3],
    ) -> io::Result<bool> {
        if !self.installed {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "selected-model SPF scroll metadata unavailable",
            ));
        }
        let Some((index, owner)) = self.layout.owners.iter().enumerate().find(|(_, owner)| {
            owner.mesh == mesh
                && owner.segment_offset == segment_offset
                && owner.record_offset == record_offset
                && matches!(owner.value, TextureModifierValue::Scroll { .. })
        }) else {
            return Ok(false);
        };
        let record = owner.scroll_record.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "camera scroll record unavailable",
            )
        })?;
        let counters = texture_order::camera_scroll_counters(&record, axis, to_camera)?;
        self.values[index] = TextureModifierValue::Scroll { counters };
        Ok(true)
    }

    pub fn set_palette_value(
        &mut self,
        mesh: ColourObjectId,
        id: u32,
        value: f32,
    ) -> Result<bool, &'static str> {
        if !value.is_finite() {
            return Err("nonfinite palette modifier value");
        }
        if !self.installed {
            return Err("selected-model SPF palette metadata unavailable");
        }
        // SetPaletteMorphValue (USA 307D80..307DB0) walks every hook and writes
        // each type-2 one with this +0x3C: a texture can carry several records
        // for one index, e.g. a face CLUT split into two halves.
        let mut written = false;
        for (owner, value_slot) in self.layout.owners.iter().zip(self.values.iter_mut()) {
            if owner.mesh != mesh || owner.id != id {
                continue;
            }
            let TextureModifierValue::Palette { variant, .. } = *value_slot else {
                continue;
            };
            *value_slot = TextureModifierValue::Palette {
                parameter_bits: value.to_bits(),
                variant,
            };
            written = true;
        }
        Ok(written)
    }
    /// Material consumers read the same live +0x5C fields that AM10 freezes.
    /// The iterator preserves FPS record identity and native attachment order
    /// for this exact FSS mesh object.
    pub fn palette_values_for_mesh(
        &self,
        mesh: ColourObjectId,
    ) -> impl Iterator<Item = PaletteLiveValue> + '_ {
        self.layout
            .owners
            .iter()
            .zip(&self.values)
            .filter_map(move |(owner, value)| {
                if owner.mesh != mesh {
                    return None;
                }
                let TextureModifierValue::Palette {
                    parameter_bits,
                    variant,
                } = *value
                else {
                    return None;
                };
                Some(PaletteLiveValue {
                    mesh,
                    segment_offset: owner.segment_offset,
                    record_offset: owner.record_offset,
                    slot: owner.slot,
                    id: owner.id,
                    variant,
                    value: f32::from_bits(parameter_bits),
                })
            })
    }
    /// The visual material consumer observes these same live fields. The
    /// caller can apply each record once by selected mesh and FPS/IDOM record
    /// address, without collapsing duplicate texture slots or names.
    pub fn texture_values_for_mesh(
        &self,
        mesh: ColourObjectId,
    ) -> impl Iterator<Item = TextureLiveValue> + '_ {
        self.layout
            .owners
            .iter()
            .zip(&self.values)
            .filter_map(move |(owner, value)| {
                (owner.mesh == mesh).then_some(TextureLiveValue {
                    mesh,
                    segment_offset: owner.segment_offset,
                    record_offset: owner.record_offset,
                    slot: owner.slot,
                    id: owner.id,
                    name: owner.name,
                    initial: owner.value,
                    value: *value,
                    scroll_record: owner.scroll_record,
                })
            })
    }
    pub fn retained_bytes(&self) -> usize {
        self.layout.owners.capacity() * std::mem::size_of::<TextureModifierOwner>()
            + self.layout.unresolved_names.capacity() * std::mem::size_of::<(ColourObjectId, i32)>()
            + self.values.capacity() * std::mem::size_of::<TextureModifierValue>()
            + (self.main_bindings.capacity() + self.sub_bindings.capacity())
                * std::mem::size_of::<TextureModifierEntryBinding>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.installed));
        fold(self.layout.owners.len() as u32);
        for (owner, value) in self.layout.owners.iter().zip(&self.values) {
            fold(owner.mesh.tree_offset as u32);
            fold(owner.mesh.node as u32);
            fold(owner.segment_offset as u32);
            fold(owner.record_offset as u32);
            fold(owner.slot as u32);
            fold(owner.id);
            for word in owner.name {
                fold(word);
            }
            if let Some(record) = owner.scroll_record {
                fold(1);
                fold(u32::from(record.mode));
                for coordinate in record.window {
                    fold(coordinate as u32);
                }
                for coordinate in record.far {
                    fold(coordinate as u32);
                }
                fold(record.rate_bits);
            } else {
                fold(0);
            }
            match value {
                TextureModifierValue::Scroll { counters } => {
                    fold(0);
                    for x in counters {
                        fold(*x as u32);
                    }
                }
                TextureModifierValue::Order { frame } => {
                    fold(1);
                    fold(*frame as u32);
                }
                TextureModifierValue::Palette {
                    parameter_bits,
                    variant,
                } => {
                    fold(2);
                    fold(*parameter_bits);
                    fold(*variant as u32);
                }
                TextureModifierValue::UvShift { lanes } => {
                    fold(3);
                    for lane in lanes {
                        fold(*lane);
                    }
                }
            }
        }
        for bindings in [&self.main_bindings, &self.sub_bindings] {
            fold(bindings.len() as u32);
            for binding in bindings {
                fold(binding.track as u32);
                fold(binding.channel as u32);
                fold(u32::from(binding.axis));
                fold(binding.owner.mesh.node as u32);
                fold(binding.owner.record_offset as u32);
            }
        }
    }
}
fn biased_integer(value: f32) -> i32 {
    biased_integer_if(value, true)
}
fn biased_integer_if(value: f32, bias: bool) -> i32 {
    (if bias {
        if value < 0.0 {
            value - 0.5
        } else {
            value + 0.5
        }
    } else {
        value
    }) as i32
}

#[cfg(test)]
#[path = "../tests/unit/animation_texture_modifier/runtime_tests.rs"]
mod runtime_tests;
