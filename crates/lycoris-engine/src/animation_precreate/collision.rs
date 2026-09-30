use lycoris_formats::rta;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionNode {
    pub name: [u8; 16],
    pub volume_index: i16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollisionControllerLayout {
    /// A selected collision handler may be absent even with a model handler.
    pub handler_present: bool,

    pub nodes: Vec<CollisionNode>,
    pub volume_count: usize,
    /// Exact authored 32-byte volume words, before live SAF stores.
    pub volume_words: Vec<[u32; 8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionResolvedTarget {
    pub node: usize,
    pub volume: usize,
    /// F0/F1/F2/F3 select bytes 0/4/8/28 of one 32-byte RTA volume.
    pub field_offset: u8,
}

impl CollisionControllerLayout {
    pub fn from_rta_bytes(bytes: &[u8]) -> io::Result<Self> {
        let payload = if bytes.get(..4) == Some(b"RTA\0".as_slice()) {
            bytes
                .get(16..)
                .ok_or_else(|| io::Error::other("short RTA segment header"))?
        } else {
            bytes
        };
        let tree = rta::parse(payload, 65_536, 65_536)?;
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(tree.nodes.len())
            .map_err(io::Error::other)?;
        for index in 0..tree.nodes.len() {
            let name = tree
                .name_of(index)?
                .bytes
                .try_into()
                .map_err(|_| io::Error::other("RTA collision node name is not 16 bytes"))?;
            nodes.push(CollisionNode {
                name,
                volume_index: tree.nodes[index].volume_index,
            });
        }
        let volume_words = tree
            .volumes
            .iter()
            .map(|volume| {
                [
                    volume.extent[0].to_bits(),
                    volume.extent[1].to_bits(),
                    volume.extent[2].to_bits(),
                    u32::from_le_bytes(volume.tag),
                    volume.centre[0].to_bits(),
                    volume.centre[1].to_bits(),
                    volume.centre[2].to_bits(),
                    volume.centre[3].to_bits(),
                ]
            })
            .collect();
        Ok(Self {
            handler_present: true,
            nodes,
            volume_count: tree.volumes.len(),
            volume_words,
        })
    }

    pub fn resolve_checked(
        &self,
        name: &[u8; 16],
        parameter: &[u8],
        selector: u8,
    ) -> Result<Option<CollisionResolvedTarget>, &'static str> {
        let field_offset = match selector {
            0xf0 => 0,
            0xf1 => 4,
            0xf2 => 8,
            0xf3 => 28,
            _ => return Err("not a collision controller selector"),
        };
        if !self.handler_present {
            return Ok(None);
        }
        let word = parameter
            .get(..4)
            .ok_or("short collision volume index parameter")?;
        let offset = i32::from_le_bytes(word.try_into().unwrap());
        let found = self
            .nodes
            .iter()
            .enumerate()
            .find(|(_, node)| &node.name == name);
        let Some((node, match_node)) = found else {
            return if selector == 0xf0 {
                Ok(None)
            } else {
                Err("collision selector offsets null SearchName target")
            };
        };
        if match_node.volume_index == -1 {
            return if selector == 0xf0 {
                Ok(None)
            } else {
                Err("collision selector offsets null SearchName volume")
            };
        }
        let volume = i32::from(match_node.volume_index)
            .checked_add(offset)
            .ok_or("collision volume index overflow")?;
        let volume = usize::try_from(volume).map_err(|_| "collision volume before RTA array")?;
        if volume >= self.volume_count {
            return Err("collision volume outside RTA array");
        }
        Ok(Some(CollisionResolvedTarget {
            node,
            volume,
            field_offset,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollisionWriteValue {
    Scalar(f32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionWrite {
    pub track: usize,
    pub channel: usize,
    pub value: CollisionWriteValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionEntryBinding {
    pub track: usize,
    pub channel: usize,
    pub target: CollisionResolvedTarget,
}

/// RTA volumes are actor-local mutable fields. The selected layout and both
/// controller binding lists survive checkpoints; model detach discards them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollisionRuntimeState {
    installed: bool,
    layout: CollisionControllerLayout,
    volumes: Vec<[u32; 8]>,
    main_bindings: Vec<CollisionEntryBinding>,
    sub_bindings: Vec<CollisionEntryBinding>,
}

impl CollisionRuntimeState {
    pub fn null_handler() -> Self {
        Self {
            installed: true,
            ..Self::default()
        }
    }
    pub fn from_layout(layout: CollisionControllerLayout) -> io::Result<Self> {
        if layout.volume_words.len() != layout.volume_count {
            return Err(io::Error::other("RTA authored volume words/count mismatch"));
        }
        let volumes = layout.volume_words.clone();
        Ok(Self {
            installed: true,
            layout,
            volumes,
            main_bindings: Vec::new(),
            sub_bindings: Vec::new(),
        })
    }
    pub fn installed(&self) -> bool {
        self.installed
    }
    pub fn layout(&self) -> &CollisionControllerLayout {
        &self.layout
    }
    pub fn bindings(&self, sub: bool) -> &[CollisionEntryBinding] {
        if sub {
            &self.sub_bindings
        } else {
            &self.main_bindings
        }
    }
    pub fn volumes(&self) -> &[[u32; 8]] {
        &self.volumes
    }
    pub fn bind_current(
        &mut self,
        model: &crate::animation_colour::ModelColourState,
        sub: bool,
    ) -> Result<(), &'static str> {
        use crate::animation_colour::{ControllerInterface, ControllerTarget};
        let entries = if sub {
            model.sub_entries.as_ref()
        } else {
            model.main_entries.as_ref()
        };
        let Some(entries) = entries else {
            if sub {
                self.sub_bindings.clear();
            } else {
                self.main_bindings.clear();
            }
            return Ok(());
        };
        let mut bindings = Vec::new();
        for entry in entries {
            if entry.interface == ControllerInterface::Absent {
                continue;
            }
            if let ControllerTarget::Collision {
                node,
                volume,
                field_offset,
            } = entry.target
            {
                if !self.installed {
                    return Err("selected-model RTA live fields unavailable");
                }
                if volume >= self.volumes.len() {
                    return Err("collision binding volume outside live RTA");
                }
                bindings.push(CollisionEntryBinding {
                    track: entry.track,
                    channel: entry.channel,
                    target: CollisionResolvedTarget {
                        node,
                        volume,
                        field_offset,
                    },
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
    fn word_index(
        &self,
        target: CollisionResolvedTarget,
        lane: usize,
    ) -> Result<usize, &'static str> {
        let index = target
            .volume
            .checked_mul(8)
            .and_then(|index| index.checked_add(usize::from(target.field_offset) / 4))
            .and_then(|index| index.checked_add(lane))
            .ok_or("collision volume field offset overflow")?;
        if index >= self.volumes.len().saturating_mul(8) {
            return Err("collision write extends past live RTA volumes");
        }
        Ok(index)
    }
    fn read_word(&self, target: CollisionResolvedTarget, lane: usize) -> Result<u32, &'static str> {
        let index = self.word_index(target, lane)?;
        Ok(self.volumes[index / 8][index % 8])
    }
    fn write_word(
        &mut self,
        target: CollisionResolvedTarget,
        lane: usize,
        value: u32,
    ) -> Result<(), &'static str> {
        let index = self.word_index(target, lane)?;
        self.volumes[index / 8][index % 8] = value;
        Ok(())
    }
    pub fn apply_write(&mut self, write: CollisionWrite, sub: bool) -> Result<(), &'static str> {
        let target = self
            .bindings(sub)
            .iter()
            .find(|entry| entry.track == write.track && entry.channel == write.channel)
            .map(|entry| entry.target);
        let Some(target) = target else {
            return Ok(());
        };
        let (words, len) = match write.value {
            CollisionWriteValue::Scalar(value) => ([value.to_bits(), 0, 0, 0], 1),
            CollisionWriteValue::Vector(value) => {
                let value = value.map(f32::to_bits);
                ([value[0], value[1], value[2], 0], 3)
            }
            CollisionWriteValue::Quaternion(value) => (value.map(f32::to_bits), 4),
        };
        for lane in 0..len {
            self.word_index(target, lane)?;
        }
        for (lane, word) in words.into_iter().take(len).enumerate() {
            self.write_word(target, lane, word)?;
        }
        Ok(())
    }
    pub fn scalar_at(&self, target: CollisionResolvedTarget) -> Result<f32, &'static str> {
        self.read_word(target, 0).map(f32::from_bits)
    }
    pub fn checked_vector_at(
        &self,
        target: CollisionResolvedTarget,
    ) -> Result<[f32; 3], &'static str> {
        Ok([
            self.read_word(target, 0)?,
            self.read_word(target, 1)?,
            self.read_word(target, 2)?,
        ]
        .map(f32::from_bits))
    }
    pub fn retained_bytes(&self) -> usize {
        self.layout.nodes.capacity() * std::mem::size_of::<CollisionNode>()
            + self.layout.volume_words.capacity() * std::mem::size_of::<[u32; 8]>()
            + self.volumes.capacity() * std::mem::size_of::<[u32; 8]>()
            + self.main_bindings.capacity() * std::mem::size_of::<CollisionEntryBinding>()
            + self.sub_bindings.capacity() * std::mem::size_of::<CollisionEntryBinding>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.installed));
        fold(u32::from(self.layout.handler_present));
        fold(self.layout.nodes.len() as u32);
        for node in &self.layout.nodes {
            for byte in node.name {
                fold(u32::from(byte));
            }
            fold(node.volume_index as i32 as u32);
        }
        fold(self.layout.volume_count as u32);
        for volume in &self.layout.volume_words {
            for word in volume {
                fold(*word);
            }
        }
        for volume in &self.volumes {
            for word in volume {
                fold(*word);
            }
        }
        for bindings in [&self.main_bindings, &self.sub_bindings] {
            fold(bindings.len() as u32);
            for binding in bindings {
                fold(binding.track as u32);
                fold(binding.channel as u32);
                fold(binding.target.node as u32);
                fold(binding.target.volume as u32);
                fold(u32::from(binding.target.field_offset));
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_precreate/collision/tests.rs"]
mod tests;
