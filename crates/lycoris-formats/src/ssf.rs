use crate::{chain::Segment, reader::Reader};
use std::io;
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
#[derive(Debug)]
pub struct Node<'a> {
    pub offset: usize,
    pub data: &'a [u8],
    pub name: Option<&'a [u8]>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MultipassMembership {
    pub direct_pass: u8,
    pub clone_passes: u32,
}

impl MultipassMembership {
    #[must_use]
    pub fn belongs_to(self, one_based_pass: u8) -> bool {
        if self.direct_pass == one_based_pass {
            return true;
        }
        one_based_pass
            .checked_sub(1)
            .and_then(|bit| 1u32.checked_shl(u32::from(bit)))
            .is_some_and(|bit| self.clone_passes & bit != 0)
    }
}

/// One active entry of FSS opcode 6's fixed 32-by-8-byte context table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MultipassContext {
    pub one_based_index: u8,
    pub camera_node: usize,
    pub dimension: u32,
    pub mode: u8,
}

pub const OBJECT_FACING_GATE: u16 = 0x0002;

pub const OBJECT_FACING_FADE: u16 = 0x0800;

pub const OBJECT_FACING_USES_PARENT: u16 = 0x4000;

pub const OBJECT_FORCED_TRANSPARENT: u16 = 0x1000;

pub const SUPPRESS_TREE_FOG: u32 = 0x0000_0004;

/// A category 0/2 node of this type is a projector.
pub const PROJECTOR_NODE_TYPE: u8 = 0x14;

/// Where a projector's picture comes from: the parameter block's `+0x0C`
/// offset; zero leaves the projector without a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ProjectorTextureSource {
    #[default]
    None,
    /// Parameter `+0x2A` non-zero names a one-based multipass texture and no
    /// texture is attached.
    Multipass { one_based_index: u8 },
    /// The reference's i16 `+0x04` is 1: the two words at `+0x08`/`+0x0C`
    /// name a texture looked up in the global texture database.
    Named([u32; 2]),
    /// The TPFC file embedded `0x30` bytes into the reference.
    /// Package-relative offset of that file.
    Embedded { package_offset: usize },
}

/// One projector's parameter block: the chain segment the node's `+0x08`
/// names, `+0x10` past its header.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectorRecord {
    /// `+0x00`: target node index; a non-zero index is replaced with that
    /// node's object once the tree is built.
    pub target_node: u32,
    /// `+0x04`: light node index, resolved only when `+0x2B` is set and the
    /// index is non-zero.
    pub light_node: u32,
    /// `+0x08`: camera node index, resolved only when `+0x2C` is set and the
    /// index is non-zero.
    pub camera_node: u32,
    /// `+0x10`.
    pub distance_218: f32,
    /// `+0x14`: copied into the receiver's per-vertex alpha for the pass.
    pub intensity_21c: f32,
    /// `+0x18`/`+0x1C`; the projector adds 0.5 to each before storing them.
    pub centre_raw: [f32; 2],
    /// `+0x20`: tested against the receiver's mask.
    pub mask_22c: u32,
    /// `+0x24`: the CLUT offset ORed into TEX0's CSA.
    pub clut_offset_2c1: u8,
    /// `+0x26`: the transparent alpha table index.
    pub blend_2be: u8,
    /// `+0x27`: enables the automatic texture animation.
    pub auto_texture_animation: bool,
    /// `+0x28`: aim at each receiver.
    pub look_at_2bc: bool,
    /// `+0x29`: parallel projection; camera sync keeps the `+0x10` distance.
    pub parallel_2c5: bool,
    /// `+0x2B`: follow the light node.
    pub sync_light_2c3: bool,
    /// `+0x2C`: follow the camera node.
    pub sync_camera_2c4: bool,
    /// `+0x2D`: the receiver's texture wraps with REPEAT when set, CLAMP when
    /// clear.
    pub repeat_2c6: bool,
    /// `+0x2E`: the back-facing vertex mask is 0 when set, 0x20 when clear.
    pub two_sided_2c7: bool,
    pub texture: ProjectorTextureSource,
}

impl ProjectorRecord {
    /// Parse the parameter block of a projector node. `payload` is the
    /// referenced segment's bytes past its 16-byte header and
    /// `payload_package_offset` the package offset of its first byte.
    pub fn parse(payload: &[u8], payload_package_offset: usize) -> io::Result<Self> {
        let reader = Reader::new(payload);
        let byte =
            |offset: usize| -> io::Result<u8> { Ok(reader.bytes(offset, 1).map_err(invalid)?[0]) };
        let float = |offset: usize| -> io::Result<f32> {
            Ok(f32::from_bits(reader.u32(offset).map_err(invalid)?))
        };
        let texture_offset = reader.u32(0x0c).map_err(invalid)? as usize;
        let multipass = byte(0x2a)?;
        let texture = if texture_offset == 0 {
            ProjectorTextureSource::None
        } else if multipass != 0 {
            ProjectorTextureSource::Multipass {
                one_based_index: multipass,
            }
        } else {
            let kind = reader.u16(texture_offset + 4).map_err(invalid)? as i16;
            if kind == 1 {
                ProjectorTextureSource::Named([
                    reader.u32(texture_offset + 8).map_err(invalid)?,
                    reader.u32(texture_offset + 0x0c).map_err(invalid)?,
                ])
            } else {
                let package_offset = payload_package_offset
                    .checked_add(texture_offset)
                    .and_then(|offset| offset.checked_add(0x30))
                    .ok_or_else(|| invalid("projector texture offset overflow"))?;
                ProjectorTextureSource::Embedded { package_offset }
            }
        };
        Ok(Self {
            target_node: reader.u32(0).map_err(invalid)?,
            light_node: reader.u32(4).map_err(invalid)?,
            camera_node: reader.u32(8).map_err(invalid)?,
            distance_218: float(0x10)?,
            intensity_21c: float(0x14)?,
            centre_raw: [float(0x18)?, float(0x1c)?],
            mask_22c: reader.u32(0x20).map_err(invalid)?,
            clut_offset_2c1: byte(0x24)?,
            blend_2be: byte(0x26)?,
            auto_texture_animation: byte(0x27)? != 0,
            look_at_2bc: byte(0x28)? != 0,
            parallel_2c5: byte(0x29)? != 0,
            sync_light_2c3: byte(0x2b)? != 0,
            sync_camera_2c4: byte(0x2c)? != 0,
            repeat_2c6: byte(0x2d)? != 0,
            two_sided_2c7: byte(0x2e)? != 0,
            texture,
        })
    }
}

/// The texture size of a TPFC file for the projection matrix: the texture pointer is the file
/// `+0x10`, its `+0x0C` word is an offset from there to the texture header, whose bytes
/// `+0x0E`/`+0x0F` are the log2 width and height.
pub fn tpfc_size_log2(package: &[u8], tpfc_offset: usize) -> io::Result<[u8; 2]> {
    let base = tpfc_offset
        .checked_add(0x10)
        .ok_or_else(|| invalid("TPFC offset overflow"))?;
    texture_pointer_size_log2(package, base)
}

/// The same read for any texture pointer (a TPFC `+0x10`, or a flip-book frame).
pub fn texture_pointer_size_log2(package: &[u8], pointer: usize) -> io::Result<[u8; 2]> {
    let reader = Reader::new(package);
    let relative = reader
        .u32(
            pointer
                .checked_add(0x0c)
                .ok_or_else(|| invalid("texture pointer overflow"))?,
        )
        .map_err(invalid)? as usize;
    let header = pointer
        .checked_add(relative)
        .and_then(|header| header.checked_add(0x0e))
        .ok_or_else(|| invalid("TPFC header offset overflow"))?;
    let sizes = reader.bytes(header, 2).map_err(invalid)?;
    Ok([sizes[0], sizes[1]])
}

/// A category 0/2 node of this type is a project box: its parameter segment's three floats are
/// the half extents a projector tests receivers against.
pub const PROJECT_BOX_NODE_TYPE: u8 = 0x15;

/// A projector's flip-book: the `FISA` segment found in the projector's TPFC chain, and the
/// frame table built from it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FisaOrder {
    /// FISA `+0x10 +0x02`: 1 ping-pong, 2 clamp, else wrap.
    pub mode: u16,
    /// FISA `+0x10 +0x04`: the cycle length the frame is divided by.
    pub total: u32,
    /// Per entry (`+0x10 +0x08`, stride 8): the frame's texture pointer as a
    /// package offset (chain start plus the entry's word) and its duration.
    pub frames: Vec<(usize, u32)>,
}

impl FisaOrder {
    /// The entry the animation's frame selects. `None` for a zero total or a
    /// read past the table.
    #[must_use]
    pub fn frame_index(&self, frame: i32) -> Option<usize> {
        if self.total == 0 {
            return None;
        }
        // Unsigned division, then one less for a negative frame.
        let unsigned = frame as u32;
        let mut remainder = (unsigned % self.total) as i32;
        let mut cycles = (unsigned / self.total) as i32;
        if frame < 0 {
            cycles = cycles.wrapping_sub(1);
        }
        if cycles != 0 {
            match self.mode {
                // Clamp to the last or first frame.
                2 => {
                    if cycles > 0 {
                        remainder = self.total as i32 - 1;
                    }
                    if cycles < 0 {
                        remainder = 0;
                    }
                }
                // Odd cycles run backwards.
                1 => {
                    if cycles & 1 != 0 {
                        remainder = self.total as i32 - remainder - 1;
                    }
                }
                _ => {}
            }
        }
        // Subtract durations until one goes negative.
        let mut index = 0usize;
        while index < self.frames.len() {
            remainder = remainder.wrapping_sub(self.frames[index].1 as i32);
            if remainder < 0 {
                break;
            }
            index += 1;
        }
        (index < self.frames.len()).then_some(index)
    }
}

/// The search along the chain starting at the TPFC file: the first `FISA`
/// segment, `None` when the chain ends first.
pub fn tpfc_fisa_order(package: &[u8], tpfc_offset: usize) -> io::Result<Option<FisaOrder>> {
    let reader = Reader::new(package);
    let mut at = tpfc_offset;
    // A chain cannot have more segments than bytes; bound the walk.
    for _ in 0..package.len() / 16 + 1 {
        let magic = reader.bytes(at, 4).map_err(invalid)?;
        if magic == b"FISA" {
            let header = at + 0x10;
            let count = reader.u16(header).map_err(invalid)? as usize;
            let mode = reader.u16(header + 2).map_err(invalid)?;
            let total = reader.u32(header + 4).map_err(invalid)?;
            let mut frames = Vec::new();
            frames.try_reserve_exact(count).map_err(io::Error::other)?;
            for entry in 0..count {
                let record = header + 8 + entry * 8;
                let offset = reader.u32(record).map_err(invalid)? as usize;
                let duration = reader.u32(record + 4).map_err(invalid)?;
                frames.push((
                    tpfc_offset
                        .checked_add(offset)
                        .ok_or_else(|| invalid("FISA frame offset overflow"))?,
                    duration,
                ));
            }
            return Ok(Some(FisaOrder {
                mode,
                total,
                frames,
            }));
        }
        let next = reader.u32(at + 0x0c).map_err(invalid)? as usize;
        if next == 0 {
            return Ok(None);
        }
        at = at
            .checked_add(next)
            .ok_or_else(|| invalid("TPFC chain overflow"))?;
    }
    Err(invalid("TPFC chain does not end"))
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TransformChannels {
    pub rotation: [f32; 4],
    pub position: [f32; 3],
    pub scale: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VolumeShadowParameters {
    pub caster_node: i32,
    pub flag_91: bool,
    pub height_fade_enabled: bool,
    pub max_shadows: u8,
    pub projection_mode: u8,
    pub parameter_98: f32,
    pub plane: [f32; 4],
    pub colour_scale: f32,
    pub height_fade_scale: f32,
    pub colour_rgb: [u8; 3],
}
impl Node<'_> {
    /// Decode the node's source membership word at `+0x88`.
    pub fn multipass_membership(&self) -> io::Result<MultipassMembership> {
        let raw = Reader::new(self.data).u32(0x88).map_err(invalid)?;
        let mut named = raw >> 1;
        if raw & 1 != 0 || named == 0 {
            return Ok(MultipassMembership {
                direct_pass: 0,
                clone_passes: named,
            });
        }
        let bit = named.trailing_zeros();
        named &= !(1u32 << bit);
        Ok(MultipassMembership {
            direct_pass: u8::try_from(bit + 1).map_err(invalid)?,
            clone_passes: named,
        })
    }

    /// Caller determines volume versus projected class from loader state.
    /// A 0x80 node alone does not distinguish those two branches.
    pub fn volume_shadow_parameters(&self) -> io::Result<Option<VolumeShadowParameters>> {
        let reader = Reader::new(self.data);
        let header = reader.bytes(0, 0x20).map_err(invalid)?;
        if !matches!(header[14], 0 | 2) || header[15] != 1 || self.shadow_flags()? == 0 {
            return Ok(None);
        }
        let extension = reader.bytes(0x90, 0x30).map_err(invalid)?;
        Ok(Some(VolumeShadowParameters {
            caster_node: self.parent()?,
            flag_91: extension[1] != 0,
            height_fade_enabled: extension[4] != 0,
            max_shadows: extension[2],
            projection_mode: extension[3],
            parameter_98: self.floats::<1>(0x98)?[0],
            plane: self.floats(0x9c)?,
            colour_scale: self.floats::<1>(0xb8)?[0],
            height_fade_scale: self.floats::<1>(0xbc)?[0],
            colour_rgb: [extension[5], extension[6], extension[7]],
        }))
    }

    pub fn shadow_flags(&self) -> io::Result<u32> {
        Ok(Reader::new(self.data).u32(0x1c).map_err(invalid)? & 0x4080)
    }
    pub fn authored_render_flags(&self) -> io::Result<u16> {
        Reader::new(self.data).u16(0x14).map_err(invalid)
    }

    pub fn attributes(&self) -> io::Result<u32> {
        Reader::new(self.data).u32(0x1c).map_err(invalid)
    }

    pub fn suppresses_tree_fog(&self) -> io::Result<bool> {
        Ok(self.attributes()? & SUPPRESS_TREE_FOG != 0)
    }

    pub fn object_flags(&self) -> io::Result<u16> {
        let attributes = self.attributes()?;
        let mut flags = 0u16;

        if attributes & 0x0000_0001 != 0 {
            flags |= OBJECT_FACING_GATE;
        }
        if attributes & 0x0000_0800 != 0 {
            flags |= OBJECT_FACING_FADE;
        }
        if attributes & 0x0000_8000 != 0 {
            flags |= OBJECT_FACING_USES_PARENT;
        }
        if attributes & 0x0000_1000 != 0 {
            flags |= OBJECT_FORCED_TRANSPARENT;
        }
        Ok(flags)
    }

    pub fn light_mask(&self) -> io::Result<u32> {
        Reader::new(self.data).u32(0x10).map_err(invalid)
    }
    pub fn local_transform(&self) -> io::Result<TransformChannels> {
        Ok(TransformChannels {
            rotation: self.floats(0x24)?,
            position: self.floats(0x34)?,
            scale: self.floats(0x44)?,
        })
    }
    pub fn pivot_transform(&self) -> io::Result<TransformChannels> {
        Ok(TransformChannels {
            rotation: self.floats(0x54)?,
            position: self.floats(0x64)?,
            scale: self.floats(0x74)?,
        })
    }

    pub fn spf_source_reference(&self) -> io::Result<Option<usize>> {
        let source = Reader::new(self.data).u32(0x18).map_err(invalid)?;
        if source == 0 {
            Ok(None)
        } else {
            usize::try_from(source).map(Some).map_err(invalid)
        }
    }

    pub fn suppresses_spf_attach(&self) -> io::Result<bool> {
        Ok(self.spf_source_reference()?.is_some())
    }
    /// Match the stored package-relative offset without assuming this node type
    /// actually attaches SPF. Offset zero is a legitimate package address.
    pub fn referenced_segment(&self, segments: &[Segment<'_>]) -> io::Result<Option<usize>> {
        let offset = self.segment_offset()? as usize;
        Ok(segments.iter().position(|segment| segment.offset == offset))
    }
    pub fn parent(&self) -> io::Result<i32> {
        Ok(Reader::new(self.data).u32(4).map_err(invalid)? as i32)
    }
    pub fn segment_offset(&self) -> io::Result<u32> {
        Reader::new(self.data).u32(8).map_err(invalid)
    }
    pub fn category(&self) -> u8 {
        self.data[14]
    }
    pub fn node_type(&self) -> u8 {
        self.data[15]
    }
    /// An SPF-attached renderer object. A LOD group member (type 8) takes the
    /// type-1 mesh path.
    pub fn is_mesh(&self) -> bool {
        matches!(self.category(), 0 | 2) && matches!(self.node_type(), 1 | 8)
    }
    /// A category 0/2 node of type 0x14 is a projector.
    pub fn is_projector(&self) -> bool {
        matches!(self.category(), 0 | 2) && self.node_type() == PROJECTOR_NODE_TYPE
    }
    /// The projector parameter block (the package base plus the node's
    /// `+0x08`, then `+0x10`). `None` for any other node or when no segment
    /// starts at that offset.
    pub fn projector_record(
        &self,
        segments: &[Segment<'_>],
    ) -> io::Result<Option<ProjectorRecord>> {
        if !self.is_projector() {
            return Ok(None);
        }
        let Some(index) = self.referenced_segment(segments)? else {
            return Ok(None);
        };
        let segment = &segments[index];
        let payload_offset = segment
            .offset
            .checked_add(0x10)
            .ok_or_else(|| invalid("projector segment offset overflow"))?;
        ProjectorRecord::parse(segment.payload(), payload_offset).map(Some)
    }
    /// A project box's half extents (the parameter segment's
    /// `+0x00/+0x04/+0x08` past its header).
    pub fn project_box_extents(&self, segments: &[Segment<'_>]) -> io::Result<Option<[f32; 3]>> {
        if !matches!(self.category(), 0 | 2) || self.node_type() != PROJECT_BOX_NODE_TYPE {
            return Ok(None);
        }
        let Some(index) = self.referenced_segment(segments)? else {
            return Ok(None);
        };
        let reader = Reader::new(segments[index].payload());
        let mut extents = [0.0; 3];
        for (axis, value) in extents.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(axis * 4).map_err(invalid)?);
        }
        Ok(Some(extents))
    }
    /// A type-1 or type-8 mesh whose node `+0x1C` word has bit 9 wraps its
    /// texture with `CLAMP_1` CLAMP instead of REPEAT.
    pub fn clamps_texture(&self) -> bool {
        self.is_mesh()
            && self.data.get(0x1c..0x20).is_some_and(|word| {
                u32::from_le_bytes([word[0], word[1], word[2], word[3]]) & 0x200 != 0
            })
    }
    /// A mesh or particle-engine renderer whose node has `+0x8C` bit 0 takes
    /// the actor's specified camera. A header whose name starts before
    /// `+0x90` has no word.
    pub fn uses_specified_camera(&self) -> bool {
        self.data
            .get(2..4)
            .is_some_and(|name| u16::from_le_bytes([name[0], name[1]]) >= 0x90)
            && self
                .data
                .get(0x8c..0x90)
                .is_some_and(|word| word[0] & 1 != 0)
    }
    /// Raw authored floats, preserving zero scale, visibility and quaternion bits.
    pub fn floats<const N: usize>(&self, offset: usize) -> io::Result<[f32; N]> {
        let mut values = [0.0; N];
        for (index, value) in values.iter_mut().enumerate() {
            let position = index
                .checked_mul(4)
                .and_then(|n| offset.checked_add(n))
                .ok_or_else(|| invalid("FSS float range overflow"))?;
            *value = f32::from_bits(Reader::new(self.data).u32(position).map_err(invalid)?);
        }
        Ok(values)
    }
}
#[derive(Debug)]
pub struct Command<'a> {
    pub opcode: u32,
    pub offset: usize,
    pub payload: &'a [u8],
}
#[derive(Debug)]
pub struct Tree<'a> {
    pub flags: u32,
    pub nodes: Vec<Node<'a>>,
    pub commands: Vec<Command<'a>>,
}
#[derive(Debug)]
pub struct Hierarchy {
    pub parents: Vec<Option<usize>>,
    /// Every parent precedes its children; source node indices are unchanged.
    pub order: Vec<usize>,
}
impl Tree<'_> {
    /// Resolve the FPS-owning node for one ordinary SPF draw instance.
    ///
    /// The instance keeps its own node identity and transform. Only renderer
    /// data follows the `+0x18` chain. Malformed references are refused rather
    /// than indexing another record or looping forever.
    pub fn spf_attachment_source(&self, instance: usize) -> io::Result<usize> {
        if instance >= self.nodes.len() {
            return Err(invalid("FSS SPF instance outside node array"));
        }
        let mut current = instance;
        // A valid chain can visit at most every node once. Bounding the walk
        // detects cycles without allocating a visited table in the per-frame
        // posed-geometry path.
        for _ in 0..self.nodes.len() {
            let node = self
                .nodes
                .get(current)
                .ok_or_else(|| invalid("FSS SPF source outside node array"))?;
            if !node.is_mesh() {
                return Err(invalid("FSS SPF source is not an ordinary mesh node"));
            }
            match node.spf_source_reference()? {
                Some(source) => current = source,
                None => return Ok(current),
            }
        }
        Err(invalid("cycle in FSS SPF source graph"))
    }

    /// Active runtime texture contexts declared by opcode 6.
    ///
    /// The record ordinal plus one is the texture namespace index. A zero
    /// camera node is inactive; the size is `1 << (exponent + 6)`.
    pub fn multipass_contexts(&self) -> io::Result<Vec<MultipassContext>> {
        let mut contexts = Vec::new();
        for command in self.commands.iter().filter(|command| command.opcode == 6) {
            if command.payload.len() != 0x100 {
                return Err(invalid("FSS multipass context table is not 256 bytes"));
            }
            for (ordinal, record) in command.payload.as_chunks::<8>().0.iter().enumerate() {
                let camera = u32::from_le_bytes(record[..4].try_into().map_err(invalid)?);
                if camera == 0 {
                    continue;
                }
                let camera_node = usize::try_from(camera).map_err(invalid)?;
                if camera_node >= self.nodes.len() {
                    return Err(invalid("FSS multipass camera outside node array"));
                }
                let shift = u32::from(record[4]) + 6;
                let dimension = 1u32
                    .checked_shl(shift)
                    .ok_or_else(|| invalid("FSS multipass dimension overflow"))?;
                let one_based_index = u8::try_from(ordinal + 1).map_err(invalid)?;
                contexts.try_reserve(1).map_err(io::Error::other)?;
                contexts.push(MultipassContext {
                    one_based_index,
                    camera_node,
                    dimension,
                    mode: record[5],
                });
            }
        }
        Ok(contexts)
    }

    /// A node's authored child list: the `i16` count at `+0x0C`, the `u32`
    /// array at `+u16(+0x02)`, past the 16-byte name when the tree has names
    /// (flag bit 0). Entries keep their stored order and are never checked
    /// against the child's parent word. A negative count lists nothing; an
    /// entry outside the record or the node array names no node and is
    /// dropped.
    pub fn child_array(&self, index: usize) -> Vec<usize> {
        let Some(node) = self.nodes.get(index) else {
            return Vec::new();
        };
        let reader = Reader::new(node.data);
        let (Ok(count), Ok(offset)) = (reader.u16(0x0c), reader.u16(2)) else {
            return Vec::new();
        };
        let count = usize::try_from(count as i16).unwrap_or(0);
        let start = usize::from(offset) + if self.flags & 1 != 0 { 0x10 } else { 0 };
        (0..count)
            .filter_map(|slot| reader.u32(start + 4 * slot).ok())
            .filter_map(|child| usize::try_from(child).ok())
            .filter(|&child| child < self.nodes.len())
            .collect()
    }

    pub fn hierarchy(&self) -> io::Result<Hierarchy> {
        let mut parents = Vec::new();
        parents
            .try_reserve_exact(self.nodes.len())
            .map_err(io::Error::other)?;
        for (index, node) in self.nodes.iter().enumerate() {
            let parent = node.parent()?;
            parents.push(if parent < 0 {
                None
            } else {
                let parent = parent as usize;
                if parent >= self.nodes.len() {
                    return Err(invalid("FSS parent outside node array"));
                }
                if parent == index {
                    if node.category() != 3 {
                        return Err(invalid("FSS non-root self parent"));
                    }
                    None
                } else {
                    Some(parent)
                }
            });
        }
        let mut state = Vec::new();
        state
            .try_reserve_exact(parents.len())
            .map_err(io::Error::other)?;
        state.resize(parents.len(), 0u8);
        let mut order = Vec::new();
        order
            .try_reserve_exact(parents.len())
            .map_err(io::Error::other)?;
        let mut path = Vec::new();
        path.try_reserve_exact(parents.len())
            .map_err(io::Error::other)?;
        for index in 0..parents.len() {
            let mut current = Some(index);
            while let Some(node) = current {
                match state[node] {
                    2 => break,
                    1 => return Err(invalid("cycle in FSS parent graph")),
                    _ => {}
                }
                state[node] = 1;
                path.push(node);
                current = parents[node];
            }
            while let Some(node) = path.pop() {
                state[node] = 2;
                order.push(node);
            }
        }
        Ok(Hierarchy { parents, order })
    }
}
pub fn parse<'a>(
    segment: &Segment<'a>,
    max_nodes: usize,
    max_commands: usize,
) -> io::Result<Tree<'a>> {
    if &segment.magic != b"FSS\0" {
        return Err(invalid("expected FSS segment"));
    }
    let reader = Reader::new(segment.data);
    let mut cursor = 16usize;
    let mut tree = Tree {
        flags: 0,
        nodes: Vec::new(),
        commands: Vec::new(),
    };
    let mut count = None;
    loop {
        if tree.commands.len() >= max_commands {
            return Err(invalid("FSS command budget exceeded"));
        }
        let offset = cursor;
        let opcode = reader.u32(cursor).map_err(invalid)?;
        cursor += 4;
        let start = cursor;
        match opcode {
            1 => {}
            2 => {
                tree.flags = reader.u32(cursor).map_err(invalid)?;
                count = Some(reader.u32(cursor + 4).map_err(invalid)? as usize);
                cursor += 8;
            }
            3 => {
                let count = count.ok_or_else(|| invalid("FSS nodes precede tree header"))?;
                if count > max_nodes.saturating_sub(tree.nodes.len()) {
                    return Err(invalid("FSS node budget exceeded"));
                }
                tree.nodes.try_reserve(count).map_err(io::Error::other)?;
                for _ in 0..count {
                    let size = reader.u16(cursor).map_err(invalid)? as usize;
                    if size < 0x90 {
                        return Err(invalid("FSS record shorter than fixed fields"));
                    }
                    let data = reader.bytes(cursor, size).map_err(invalid)?;
                    let name_offset = Reader::new(data).u16(2).map_err(invalid)? as usize;
                    let name = if tree.flags & 1 != 0 && name_offset != 0 {
                        Some(Reader::new(data).bytes(name_offset, 16).map_err(invalid)?)
                    } else {
                        None
                    };
                    tree.nodes.push(Node {
                        offset: cursor,
                        data,
                        name,
                    });
                    cursor += size;
                }
            }
            4 => cursor += 0x20,
            5 => {
                let count = reader.u32(cursor).map_err(invalid)? as usize;
                cursor = count
                    .checked_mul(16)
                    .and_then(|n| n.checked_add(4))
                    .and_then(|n| cursor.checked_add(n))
                    .ok_or_else(|| invalid("FSS table overflow"))?;
            }
            6 => cursor += 0x100,
            7 | 10 | 11 => cursor += 4,
            8 | 9 => cursor += 0x14,

            _ => {}
        }
        let payload = reader.bytes(start, cursor - start).map_err(invalid)?;
        tree.commands.try_reserve(1).map_err(io::Error::other)?;
        tree.commands.push(Command {
            opcode,
            offset,
            payload,
        });
        if opcode == 1 {
            return Ok(tree);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/ssf/projector_tests.rs"]
mod projector_tests;
