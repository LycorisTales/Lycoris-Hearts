use crate::{chain::Segment, reader::Reader};
use std::io;

pub const MAGIC: [u8; 4] = *b"RTA\0";
pub const ROOT_BYTES: usize = 0x30;
pub const NODE_STRIDE: usize = 0x20;

pub const NAME_STRIDE: usize = 20;

pub const VOLUME_STRIDE: usize = 0x20;

pub const LAST_SIBLING: u8 = 0x20;

pub const RELOCATED: u8 = 0x80;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
fn floats<const N: usize>(reader: Reader<'_>, offset: usize) -> io::Result<[f32; N]> {
    let mut result = [0f32; N];
    for (lane, value) in result.iter_mut().enumerate() {
        let word = offset
            .checked_add(lane * 4)
            .ok_or_else(|| invalid("RTA float offset overflow"))?;
        *value = f32::from_bits(reader.u32(word).map_err(invalid)?);
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Node {
    pub offset: usize,
    /// `+0x00`, a file offset before relocation; zero for a leaf.
    pub child_offset: u32,
    /// `+0x04`, the bound scene object at runtime; authored value preserved.
    pub bound_object: u32,

    pub broad_channel: u8,

    pub volume_channel: u8,
    /// `+0x0A`; only `LAST_SIBLING` is read by a located handler.
    pub sibling_flags: u8,

    pub reserved_b: u8,
    pub name_index: i16,
    /// `+0x0E`, or `-1` for a node with no volume list.
    pub volume_index: i16,
    /// `+0x10` local bounding sphere: centre xyz, radius w.
    pub sphere: [f32; 4],
}
impl Node {
    pub fn last_sibling(&self) -> bool {
        self.sibling_flags & LAST_SIBLING != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Name<'a> {
    pub offset: usize,
    /// `+0x00`; both located consumers skip it (they pass `name + 4`).
    pub weight: f32,
    /// 16 bytes, NUL padded, compared with `StrnCmp(..., 0x10)`.
    pub bytes: &'a [u8],
}
impl<'a> Name<'a> {
    /// The name up to its first NUL. Encoding stays caller-owned; shipped rows
    /// include half-width katakana, which is not ASCII.
    pub fn text(&self) -> &'a [u8] {
        let end = self
            .bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(self.bytes.len());
        self.bytes.get(..end).unwrap_or(self.bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Volume {
    pub offset: usize,
    /// `+0x00` box half-extent (shape kind 0).
    pub extent: [f32; 3],
    /// `+0x0C`: low nibble shape kind, `0x10` disabled, `0x20` last of the list.
    pub tag: [u8; 4],
    /// `+0x10` centre, with the radius in `w` for shape kind 1.
    pub centre: [f32; 4],
}
impl Volume {
    pub fn kind(&self) -> u8 {
        self.tag[0] & 0x0f
    }
    pub fn disabled(&self) -> bool {
        self.tag[0] & 0x10 != 0
    }
    pub fn last(&self) -> bool {
        self.tag[0] & 0x20 != 0
    }
}

#[derive(Debug)]
pub struct Tree<'a> {
    pub version: u8,
    pub flags: u8,
    pub node_count: usize,
    pub volume_count: usize,
    pub name_offset: usize,
    pub volume_offset: usize,
    pub aabb_min: [f32; 4],
    pub aabb_max: [f32; 4],
    pub nodes: Vec<Node>,
    pub names: Vec<Name<'a>>,
    pub volumes: Vec<Volume>,
    /// Bytes past the last authored array. The chain's next-delta of zero puts
    /// them outside the segment in the five archives that carry them, so they
    /// are retained rather than interpreted.
    pub trailing: &'a [u8],
}

impl Tree<'_> {
    pub fn relocated(&self) -> bool {
        self.flags & RELOCATED != 0
    }

    pub fn children(&self, node: usize) -> io::Result<Vec<usize>> {
        let node = self
            .nodes
            .get(node)
            .ok_or_else(|| invalid("RTA node index out of range"))?;
        let mut result = Vec::new();
        if node.child_offset == 0 {
            return Ok(result);
        }
        let start = (node.child_offset as usize)
            .checked_sub(ROOT_BYTES)
            .ok_or_else(|| invalid("RTA child list precedes the node array"))?;
        if !start.is_multiple_of(NODE_STRIDE) {
            return Err(invalid("RTA child list is not node aligned"));
        }
        let mut index = start / NODE_STRIDE;
        result
            .try_reserve(self.nodes.len())
            .map_err(io::Error::other)?;
        while let Some(child) = self.nodes.get(index) {
            result.push(index);
            if child.last_sibling() {
                return Ok(result);
            }
            index += 1;
        }
        Err(invalid("RTA child list runs past the node array"))
    }
    pub fn name_of(&self, node: usize) -> io::Result<&Name<'_>> {
        let node = self
            .nodes
            .get(node)
            .ok_or_else(|| invalid("RTA node index out of range"))?;
        usize::try_from(node.name_index)
            .ok()
            .and_then(|index| self.names.get(index))
            .ok_or_else(|| invalid("RTA name index out of range"))
    }
}

/// Parse an RTA payload (the chain segment's bytes after its 16-byte header).
pub fn parse(payload: &[u8], max_nodes: usize, max_volumes: usize) -> io::Result<Tree<'_>> {
    let reader = Reader::new(payload);
    let header = reader.bytes(0, ROOT_BYTES).map_err(invalid)?;
    let node_count = i32::from(reader.u16(2).map_err(invalid)? as i16);
    if node_count < 0 {
        return Err(invalid("negative RTA node count"));
    }
    let node_count = usize::try_from(node_count).map_err(invalid)?;
    let volume_count = usize::try_from(reader.u32(4).map_err(invalid)?).map_err(invalid)?;
    if node_count > max_nodes || volume_count > max_volumes {
        return Err(invalid("RTA node or volume budget exceeded"));
    }
    let name_offset = usize::try_from(reader.u32(8).map_err(invalid)?).map_err(invalid)?;
    let volume_offset = usize::try_from(reader.u32(0xc).map_err(invalid)?).map_err(invalid)?;
    let mut nodes = Vec::new();
    nodes
        .try_reserve_exact(node_count)
        .map_err(io::Error::other)?;
    let mut highest_name = -1i32;
    for index in 0..node_count {
        let offset = ROOT_BYTES
            .checked_add(index * NODE_STRIDE)
            .ok_or_else(|| invalid("RTA node offset overflow"))?;
        let record = reader.bytes(offset, NODE_STRIDE).map_err(invalid)?;
        let node = Reader::new(record);
        let name_index = node.u16(0xc).map_err(invalid)? as i16;
        let volume_index = node.u16(0xe).map_err(invalid)? as i16;
        if name_index < 0 {
            return Err(invalid("negative RTA name index"));
        }
        if volume_index < -1 || usize::try_from(volume_index).is_ok_and(|v| v >= volume_count) {
            return Err(invalid("RTA volume index outside the volume array"));
        }
        highest_name = highest_name.max(i32::from(name_index));
        nodes.push(Node {
            offset,
            child_offset: node.u32(0).map_err(invalid)?,
            bound_object: node.u32(4).map_err(invalid)?,
            broad_channel: record[8],
            volume_channel: record[9],
            sibling_flags: record[0xa],
            reserved_b: record[0xb],
            name_index,
            volume_index,
            sphere: floats(node, 0x10)?,
        });
    }

    let name_count = usize::try_from(highest_name + 1).map_err(invalid)?;
    let mut names = Vec::new();
    names
        .try_reserve_exact(name_count)
        .map_err(io::Error::other)?;
    for index in 0..name_count {
        let offset = index
            .checked_mul(NAME_STRIDE)
            .and_then(|delta| name_offset.checked_add(delta))
            .ok_or_else(|| invalid("RTA name offset overflow"))?;
        let record = reader.bytes(offset, NAME_STRIDE).map_err(invalid)?;
        names.push(Name {
            offset,
            weight: f32::from_bits(Reader::new(record).u32(0).map_err(invalid)?),
            bytes: record.get(4..).unwrap_or(record),
        });
    }
    let mut volumes = Vec::new();
    volumes
        .try_reserve_exact(volume_count)
        .map_err(io::Error::other)?;
    for index in 0..volume_count {
        let offset = index
            .checked_mul(VOLUME_STRIDE)
            .and_then(|delta| volume_offset.checked_add(delta))
            .ok_or_else(|| invalid("RTA volume offset overflow"))?;
        let record = reader.bytes(offset, VOLUME_STRIDE).map_err(invalid)?;
        let volume = Reader::new(record);
        volumes.push(Volume {
            offset,
            extent: floats(volume, 0)?,
            tag: volume.array(0xc).map_err(invalid)?,
            centre: floats(volume, 0x10)?,
        });
    }
    let end = [
        ROOT_BYTES.saturating_add(node_count.saturating_mul(NODE_STRIDE)),
        names
            .last()
            .map_or(0, |name| name.offset.saturating_add(NAME_STRIDE)),
        volumes
            .last()
            .map_or(0, |volume| volume.offset.saturating_add(VOLUME_STRIDE)),
    ]
    .into_iter()
    .max()
    .unwrap_or(ROOT_BYTES);
    Ok(Tree {
        version: header[0],
        flags: header[1],
        node_count,
        volume_count,
        name_offset,
        volume_offset,
        aabb_min: floats(reader, 0x10)?,
        aabb_max: floats(reader, 0x20)?,
        nodes,
        names,
        volumes,
        trailing: payload.get(end..).unwrap_or(&[]),
    })
}

pub fn from_collision_chain(
    bytes: &[u8],
    max_segments: usize,
    max_nodes: usize,
    max_volumes: usize,
) -> io::Result<Tree<'_>> {
    let reader = Reader::new(bytes);
    let mut cursor = 0usize;
    for _ in 0..max_segments {
        if reader.array::<4>(cursor).map_err(invalid)? == MAGIC {
            let root = cursor
                .checked_add(16)
                .ok_or_else(|| invalid("RTA segment offset overflow"))?;
            let payload = bytes
                .get(root..)
                .ok_or_else(|| invalid("RTA segment outside its buffer"))?;
            return parse(payload, max_nodes, max_volumes);
        }
        let next = usize::try_from(reader.u32(cursor + 0xc).map_err(invalid)?).map_err(invalid)?;
        if next < 16 {
            return Err(invalid("no RTA segment in the collision chain"));
        }
        cursor = cursor
            .checked_add(next)
            .ok_or_else(|| invalid("collision chain link overflow"))?;
    }
    Err(invalid("collision chain segment budget exceeded"))
}

/// The same walk over already-split segments, for callers that hold a
/// well-formed chain. Slot 8 is not one; use [`from_collision_chain`] there.
pub fn from_chain<'a>(
    segments: &[Segment<'a>],
    max_nodes: usize,
    max_volumes: usize,
) -> io::Result<Tree<'a>> {
    let segment = segments
        .iter()
        .find(|segment| segment.magic == MAGIC)
        .ok_or_else(|| invalid("no RTA segment in the collision chain"))?;
    parse(segment.payload(), max_nodes, max_volumes)
}
