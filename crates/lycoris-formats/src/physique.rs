use crate::{chain::Segment, reader::Reader};
use std::io;
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
#[derive(Debug)]
pub struct Header<'a> {
    pub block_count: usize,
    pub bone_nodes: Vec<u32>,
    /// Twelve authored values per bone; matrix interpretation belongs to assembly.
    pub inverse_bind: Vec<[f32; 12]>,
    pub double_buffered: bool,
    pub blocks: &'a [u8],
}
#[derive(Debug)]
pub struct InfluenceBlock<'a> {
    pub flags: u16,
    pub vertices: Vec<std::ops::Range<usize>>,
    /// Original encoding: first references must not be treated as plain slots.
    pub bone_references: &'a [u8],
    weights: &'a [u8],
}
impl InfluenceBlock<'_> {
    /// Effective coefficient for an influence within a vertex. The single-bone
    /// VU program ignores the authored weight, including zero/nonfinite values.
    pub fn effective_weight(&self, vertex: usize, influence: usize) -> io::Result<f32> {
        let range = self
            .vertices
            .get(vertex)
            .ok_or_else(|| invalid("physique vertex out of bounds"))?;
        if range.is_empty()
            || range.len() > 4
            || influence >= range.len()
            || (self.flags & 0xff != 0 && range.len() != 1)
        {
            return Err(invalid("unsupported physique influence"));
        }
        let index = range
            .start
            .checked_add(influence)
            .ok_or_else(|| invalid("physique influence index overflow"))?;
        if self.bone_references.get(index).is_none() {
            return Err(invalid("physique influence out of bounds"));
        }
        if range.len() == 1 {
            Ok(1.0)
        } else {
            self.weight(index)
        }
    }

    /// Resolve the VU palette address of each first influence and signed slots
    /// of subsequent influences. Only the engine's one-to-four paths are supported.
    pub fn bone_slots(&self, bone_count: usize) -> io::Result<Vec<usize>> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(self.bone_references.len())
            .map_err(io::Error::other)?;
        for range in &self.vertices {
            if range.is_empty() || range.len() > 4 {
                return Err(invalid("unsupported physique influence count"));
            }
            if self.flags & 0xff != 0 && range.len() != 1 {
                return Err(invalid("multiple influences in single-bone physique path"));
            }
            let references = self
                .bone_references
                .get(range.clone())
                .ok_or_else(|| invalid("physique influence range out of bounds"))?;
            for (index, &raw) in references.iter().enumerate() {
                let slot = if index == 0 {
                    let address = raw
                        .checked_sub(16)
                        .ok_or_else(|| invalid("first bone address precedes palette"))?;
                    if !address.is_multiple_of(4) {
                        return Err(invalid("unaligned first bone address"));
                    }
                    usize::from(address / 4)
                } else {
                    usize::try_from(raw as i8)
                        .map_err(|_| invalid("negative additional bone slot"))?
                };
                if slot >= bone_count {
                    return Err(invalid("physique bone slot exceeds palette"));
                }
                slots.push(slot);
            }
        }
        Ok(slots)
    }

    pub fn weight(&self, index: usize) -> io::Result<f32> {
        let offset = index
            .checked_mul(4)
            .ok_or_else(|| invalid("weight index overflow"))?;
        Ok(f32::from_bits(
            Reader::new(self.weights).u32(offset).map_err(invalid)?,
        ))
    }
}
impl<'a> Header<'a> {
    pub fn inverse_bind_rows(&self, bone: usize) -> io::Result<[[f32; 4]; 4]> {
        let values = self
            .inverse_bind
            .get(bone)
            .ok_or_else(|| invalid("inverse bind bone out of bounds"))?;
        Ok([
            [values[0], values[3], values[6], values[9]],
            [values[1], values[4], values[7], values[10]],
            [values[2], values[5], values[8], values[11]],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Read the self-sized blocks without renormalizing or reinterpreting weights.
    pub fn influence_blocks(
        &self,
        max_vertices: usize,
        max_influences: usize,
    ) -> io::Result<Vec<InfluenceBlock<'a>>> {
        let reader = Reader::new(self.blocks);
        let mut result = Vec::new();
        result
            .try_reserve_exact(self.block_count)
            .map_err(io::Error::other)?;
        let mut cursor = 0usize;
        let mut remaining_vertices = max_vertices;
        let mut remaining_influences = max_influences;
        for _ in 0..self.block_count {
            let size = reader.u16(cursor).map_err(invalid)? as usize;
            if size < 16 || !size.is_multiple_of(16) {
                return Err(invalid("invalid physique block size"));
            }
            let block = Reader::new(reader.bytes(cursor, size).map_err(invalid)?);
            let count = block.u16(2).map_err(invalid)? as usize;
            let influences = block.u16(4).map_err(invalid)? as usize;
            remaining_vertices = remaining_vertices
                .checked_sub(count)
                .ok_or_else(|| invalid("physique vertex budget exceeded"))?;
            remaining_influences = remaining_influences
                .checked_sub(influences)
                .ok_or_else(|| invalid("physique influence budget exceeded"))?;
            let flags = block.u16(6).map_err(invalid)?;
            let bone_offset = block.u32(8).map_err(invalid)? as usize;
            let weight_offset = block.u32(12).map_err(invalid)? as usize;
            let counts = block.bytes(16, count).map_err(invalid)?;
            let bone_references = block.bytes(bone_offset, influences).map_err(invalid)?;
            let weights = block
                .bytes(weight_offset, influences * 4)
                .map_err(invalid)?;
            let mut vertices = Vec::new();
            vertices
                .try_reserve_exact(count)
                .map_err(io::Error::other)?;
            let mut consumed = 0usize;
            for &minus_one in counts {
                let next = consumed + usize::from(minus_one) + 1;
                if next > influences {
                    return Err(invalid("vertex counts exceed declared influences"));
                }
                vertices.push(consumed..next);
                consumed = next;
            }
            if consumed != influences {
                return Err(invalid("unused declared physique influences"));
            }
            result.push(InfluenceBlock {
                flags,
                vertices,
                bone_references,
                weights,
            });
            cursor = cursor
                .checked_add(size)
                .ok_or_else(|| invalid("physique cursor overflow"))?;
        }
        Ok(result)
    }
}
pub fn parse_header<'a>(
    segment: &Segment<'a>,
    max_bones: usize,
    max_blocks: usize,
) -> io::Result<Header<'a>> {
    if segment.magic != *b"IDOM" {
        return Err(invalid("expected physique IDOM segment"));
    }
    let payload = segment
        .data
        .get(16..)
        .ok_or_else(|| invalid("short modifier header"))?;
    let reader = Reader::new(payload);
    let block_count = reader.u32(0).map_err(invalid)? as usize;
    let bones = reader.u32(4).map_err(invalid)? as usize;
    let block_offset = reader.u32(8).map_err(invalid)? as usize;
    let double_buffered = reader.bytes(12, 1).map_err(invalid)?[0] != 0;
    if bones > max_bones || block_count > max_blocks {
        return Err(invalid("physique header budget exceeded"));
    }
    let matrix_offset = bones
        .checked_mul(4)
        .and_then(|n| n.checked_add(16))
        .ok_or_else(|| invalid("bone table overflow"))?;
    let end = bones
        .checked_mul(48)
        .and_then(|n| n.checked_add(matrix_offset))
        .ok_or_else(|| invalid("inverse bind table overflow"))?;
    if block_offset < end {
        return Err(invalid("physique blocks overlap bone tables"));
    }
    reader.bytes(0, end).map_err(invalid)?;
    let blocks = payload
        .get(block_offset..)
        .ok_or_else(|| invalid("physique block offset out of bounds"))?;
    let mut bone_nodes = Vec::new();
    let mut inverse_bind = Vec::new();
    bone_nodes
        .try_reserve_exact(bones)
        .map_err(io::Error::other)?;
    inverse_bind
        .try_reserve_exact(bones)
        .map_err(io::Error::other)?;
    for index in 0..bones {
        bone_nodes.push(reader.u32(16 + index * 4).map_err(invalid)?);
        let mut values = [0.0; 12];
        for (component, value) in values.iter_mut().enumerate() {
            *value = f32::from_bits(
                reader
                    .u32(matrix_offset + index * 48 + component * 4)
                    .map_err(invalid)?,
            );
        }
        inverse_bind.push(values);
    }
    Ok(Header {
        block_count,
        bone_nodes,
        inverse_bind,
        double_buffered,
        blocks,
    })
}

pub const NODE_PHYSIQUE: u8 = 0x40;

pub const NODE_MORPH: u8 = 0x41;

pub const NODE_REFLECT: u8 = 0x42;
/// `CRefractModifier` (AttachModifierData 218E10). No disc model uses it.
pub const NODE_REFRACT: u8 = 0x43;

pub const NODE_RGBA: u8 = 0x45;
/// `CWaveModifier` (factory 27). No disc model uses it.
pub const NODE_WAVE: u8 = 0x46;
/// `CNormalWaveModifier` (factory 46). No disc model uses it.
pub const NODE_NORMAL_WAVE: u8 = 0x47;
/// Every modifier node type with a reader here, in ascending order.
pub const MODIFIER_NODE_TYPES: [u8; 7] = [
    NODE_PHYSIQUE,
    NODE_MORPH,
    NODE_REFLECT,
    NODE_REFRACT,
    NODE_RGBA,
    NODE_WAVE,
    NODE_NORMAL_WAVE,
];

/// Whole-segment budgets for the modifier readers. A segment that needs more
/// than these is a finding, not a reason to widen them.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ModifierLimits {
    /// Records or submeshes one modifier may name, bounding the presence mask.
    pub records: usize,
    /// Physique bone slots.
    pub bones: usize,
    /// Blocks walked in one block list.
    pub blocks: usize,
    /// Entries decoded across all blocks of one segment.
    pub entries: usize,
}
impl Default for ModifierLimits {
    fn default() -> Self {
        Self {
            records: 4096,
            bones: 4096,
            blocks: 4096,
            entries: 1 << 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecordSelection {
    pub count: usize,
    /// Header's second count. Equality with `count` is what the engine tests;
    /// nothing inspected reads it for its own value.
    pub set_count: usize,
    mask: Vec<u32>,
}
impl RecordSelection {
    fn read(reader: Reader<'_>, at: usize, count: usize, set_count: usize) -> io::Result<Self> {
        let words = count
            .checked_add(31)
            .ok_or_else(|| invalid("modifier record count overflow"))?
            / 32;
        let mut mask = Vec::new();
        mask.try_reserve_exact(words).map_err(io::Error::other)?;
        for word in 0..words {
            let offset = word
                .checked_mul(4)
                .and_then(|n| at.checked_add(n))
                .ok_or_else(|| invalid("modifier mask overflow"))?;
            mask.push(reader.u32(offset).map_err(invalid)?);
        }
        Ok(Self {
            count,
            set_count,
            mask,
        })
    }
    /// Both counts equal: the engine stops consulting the mask entirely.
    pub fn dense(&self) -> bool {
        self.count == self.set_count
    }
    pub fn mask_words(&self) -> &[u32] {
        &self.mask
    }
    /// Bytes the mask occupies, for callers checking it against the list offset.
    pub fn mask_bytes(&self) -> usize {
        self.mask.len() * 4
    }
    /// Whether the engine would hand this record a block.
    pub fn covers(&self, record: usize) -> io::Result<bool> {
        if record >= self.count {
            return Err(invalid("modifier record index outside the declared count"));
        }
        if self.dense() {
            return Ok(true);
        }
        let word = self
            .mask
            .get(record / 32)
            .copied()
            .ok_or_else(|| invalid("modifier mask word missing"))?;
        Ok(word >> (record % 32) & 1 != 0)
    }

    pub fn selected(&self) -> io::Result<Vec<usize>> {
        let mut result = Vec::new();
        result.try_reserve(self.count).map_err(io::Error::other)?;
        for record in 0..self.count {
            if self.covers(record)? {
                result.push(record);
            }
        }
        Ok(result)
    }
}

#[derive(Debug)]
pub struct ModifierBlock<'a> {
    /// Offset of the block within its list.
    pub offset: usize,

    pub count: u32,
    /// Block `+0x04`. The morph block stores its submesh index here; on reflect
    /// and RGBA blocks no inspected routine reads it, and it is preserved.
    pub index: u32,
    /// Block `+0x08`: the byte size the engine advances the cursor by.
    pub size: u32,
    /// Block `+0x0C`: no reader found.
    pub unknown_0c: u32,
    /// Everything after the 16-byte block header, exactly as stored.
    pub payload: &'a [u8],
}

/// One morph entry: two quadwords, read by `Vu0Morpher` as `vf03`/`vf04`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MorphDelta {
    pub position: [f32; 3],
    /// Position quad `w`. No reader found; zero throughout the shipped data.
    pub position_w: f32,
    pub normal: [f32; 3],

    pub vertex: u32,
}

impl<'a> ModifierBlock<'a> {
    pub fn morph_deltas(&self, max_entries: usize) -> io::Result<Vec<MorphDelta>> {
        let count = usize::try_from(self.count).map_err(invalid)?;
        if count > max_entries {
            return Err(invalid("morph block entry budget exceeded"));
        }
        let reader = Reader::new(self.payload);
        let mut result = Vec::new();
        result.try_reserve_exact(count).map_err(io::Error::other)?;
        for entry in 0..count {
            let at = entry
                .checked_mul(0x20)
                .ok_or_else(|| invalid("morph entry offset overflow"))?;
            let mut lane = [0.0f32; 8];
            for (index, value) in lane.iter_mut().enumerate() {
                *value = f32::from_bits(reader.u32(at + index * 4).map_err(invalid)?);
            }
            result.push(MorphDelta {
                position: [lane[0], lane[1], lane[2]],
                position_w: lane[3],
                normal: [lane[4], lane[5], lane[6]],
                vertex: reader.u32(at + 0x1c).map_err(invalid)?,
            });
        }
        Ok(result)
    }
    fn walk(list: &'a [u8], blocks: usize, limits: ModifierLimits) -> io::Result<Vec<Self>> {
        if blocks > limits.blocks {
            return Err(invalid("modifier block budget exceeded"));
        }
        let reader = Reader::new(list);
        let mut result = Vec::new();
        result.try_reserve_exact(blocks).map_err(io::Error::other)?;
        let mut cursor = 0usize;
        let mut remaining = limits.entries;
        for _ in 0..blocks {
            let header = Reader::new(reader.bytes(cursor, 16).map_err(invalid)?);
            let count = header.u32(0).map_err(invalid)?;
            let index = header.u32(4).map_err(invalid)?;
            let size = header.u32(8).map_err(invalid)?;
            let unknown_0c = header.u32(12).map_err(invalid)?;
            let length = usize::try_from(size).map_err(invalid)?;
            if length < 16 {
                return Err(invalid("modifier block smaller than its own header"));
            }
            remaining = remaining
                .checked_sub(usize::try_from(count).map_err(invalid)?)
                .ok_or_else(|| invalid("modifier entry budget exceeded"))?;
            let payload = reader.bytes(cursor + 16, length - 16).map_err(invalid)?;
            result.push(Self {
                offset: cursor,
                count,
                index,
                size,
                unknown_0c,
                payload,
            });
            cursor = cursor
                .checked_add(length)
                .ok_or_else(|| invalid("modifier block cursor overflow"))?;
        }
        Ok(result)
    }
}

#[derive(Debug)]
pub struct MorphTarget<'a> {
    pub id: u32,
    /// Block count and set count, over submeshes of the mesh this hangs off.
    pub selection: RecordSelection,
    /// Payload `+0x0C`, relative to the payload.
    pub list_offset: u32,
    /// Payload `+0x10`: no reader found; the legacy writer carries it verbatim.
    pub unknown_10: u32,

    pub initial: f32,
    /// Payload `+0x18`, the `max.s` operand.
    pub low: f32,
    /// Payload `+0x1C`, the `min.s` operand.
    pub high: f32,
    list: &'a [u8],
}
impl<'a> MorphTarget<'a> {
    pub fn clamp_weight(&self, weight: f32) -> f32 {
        let capped = if weight < self.high {
            weight
        } else {
            self.high
        };
        if capped > self.low { capped } else { self.low }
    }
    /// The stored initial weight after the clamp the engine applies to it.
    pub fn initial_clamped(&self) -> f32 {
        self.clamp_weight(self.initial)
    }
    pub fn blocks(&self, limits: ModifierLimits) -> io::Result<Vec<ModifierBlock<'a>>> {
        ModifierBlock::walk(self.list, self.selection.selected()?.len(), limits)
    }
    /// The block list as stored, for callers that only need its extent.
    pub fn list(&self) -> &'a [u8] {
        self.list
    }
}

#[derive(Debug)]
pub struct ReflectModifier<'a> {
    pub selection: RecordSelection,
    /// Payload `+0x08`, relative to the payload.
    pub list_offset: u32,

    pub unknown_0c: u32,
    list: &'a [u8],
}
impl<'a> ReflectModifier<'a> {
    pub fn blocks(&self, limits: ModifierLimits) -> io::Result<Vec<ModifierBlock<'a>>> {
        ModifierBlock::walk(self.list, self.selection.selected()?.len(), limits)
    }
    pub fn list(&self) -> &'a [u8] {
        self.list
    }
}

/// Reflect's layout with i16 counts (218E44) and the view coefficient that
/// ApplyModifier 218920 hands VU0 in vf29.
#[derive(Debug)]
pub struct RefractModifier<'a> {
    pub selection: RecordSelection,
    /// Payload `+0x04`, relative to the payload.
    pub list_offset: u32,
    /// Payload `+0x08`.
    pub coefficient: f32,
    /// Payload `+0x0C`: PrepareModifier 218D04 applies `m_mPoleMatrix`.
    pub pole: u32,
    list: &'a [u8],
}
impl<'a> RefractModifier<'a> {
    pub fn blocks(&self, limits: ModifierLimits) -> io::Result<Vec<ModifierBlock<'a>>> {
        ModifierBlock::walk(self.list, self.selection.selected()?.len(), limits)
    }
    pub fn list(&self) -> &'a [u8] {
        self.list
    }
}

#[derive(Debug)]
pub struct RgbaModifier<'a> {
    pub selection: RecordSelection,
    /// Payload `+0x04`, relative to the payload.
    pub list_offset: u32,
    /// Payload `+0x08`, in the store order `x, y, z, w` = `r, g, b, a`.
    pub initial: [f32; 4],
    /// Payload `+0x18`/`+0x1C`: no reader found, kept as authored bits.
    pub unknown_18: [u32; 2],
    list: &'a [u8],
}
impl<'a> RgbaModifier<'a> {
    pub fn neutral(&self) -> bool {
        self.initial.iter().all(|value| *value == 1.0)
    }
    pub fn blocks(&self, limits: ModifierLimits) -> io::Result<Vec<ModifierBlock<'a>>> {
        ModifierBlock::walk(self.list, self.selection.selected()?.len(), limits)
    }
    pub fn list(&self) -> &'a [u8] {
        self.list
    }
}

/// The `IDOM` payload the four readers share; the node type picks the layout.
/// `CWaveModifier`/`CNormalWaveModifier` data (AttachModifierData 26D820 /
/// 1EFE00): a `(W+2) x (H+2)` cell grid with a one-cell border, its mask, and
/// one u16 cell index per vertex for every record of the mesh.
#[derive(Debug, Clone, Copy)]
pub struct WaveModifier<'a> {
    /// Payload `+0x00`/`+0x04`: interior cells across and down.
    pub width: u32,
    pub height: u32,
    /// Payload `+0x10`: Wave's normal y is `-scale` (26D564).
    pub scale: f32,
    /// Payload `+0x14`: the wave speed, multiplied by gfDt.
    pub speed: f32,
    /// Payload `+0x18`: the random drop's velocity.
    pub drop: f32,
    /// Payload `+0x1C`: one random drop per Prepare.
    pub random_drop: bool,
    /// Payload `+0x1D`: nonzero skips the mask in the velocity step.
    pub unmasked: bool,
    payload: &'a [u8],
}

impl<'a> WaveModifier<'a> {
    /// Cells per row, border included.
    #[must_use]
    pub fn stride(&self) -> usize {
        self.width as usize + 2
    }
    /// Every cell, border included.
    #[must_use]
    pub fn cells(&self) -> usize {
        self.stride() * (self.height as usize + 2)
    }
    /// Payload `+0x20`: one raw word per cell. Wave compares it as an f32
    /// (so -0.0 masks a cell); NormalWave tests the integer word.
    pub fn mask_word(&self, cell: usize) -> io::Result<u32> {
        let at = 0x20 + cell * 4;
        let bytes = self
            .payload
            .get(at..at + 4)
            .ok_or_else(|| invalid("wave mask outside payload"))?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    /// The per-record cell lists, consumed in record order by
    /// GetNeedDataPointer (26D6E0): `align16(count * 2)` bytes each.
    pub fn record_cells(&self, vertex_counts: &[usize]) -> io::Result<Vec<Vec<u16>>> {
        let mut at = 0x20 + ((self.cells() + 3) & !3) * 4;
        let mut records = Vec::new();
        records
            .try_reserve(vertex_counts.len())
            .map_err(io::Error::other)?;
        for &count in vertex_counts {
            let bytes = count
                .checked_mul(2)
                .ok_or_else(|| invalid("wave cell list overflow"))?;
            let list = self
                .payload
                .get(at..at + bytes)
                .ok_or_else(|| invalid("wave cell list outside payload"))?;
            let mut cells = Vec::new();
            cells.try_reserve(count).map_err(io::Error::other)?;
            for pair in list.chunks_exact(2) {
                let cell = u16::from_le_bytes([pair[0], pair[1]]);
                if usize::from(cell) >= self.cells() {
                    return Err(invalid("wave cell index outside the grid"));
                }
                cells.push(cell);
            }
            records.push(cells);
            at += (bytes + 15) & !15;
        }
        Ok(records)
    }
}

pub fn parse_wave<'a>(
    segment: &Segment<'a>,
    limits: ModifierLimits,
) -> io::Result<WaveModifier<'a>> {
    let payload = modifier_payload(segment)?;
    let reader = Reader::new(payload);
    let width = reader.u32(0).map_err(invalid)?;
    let height = reader.u32(4).map_err(invalid)?;
    let cells = (width as usize)
        .checked_add(2)
        .zip((height as usize).checked_add(2))
        .and_then(|(across, down)| across.checked_mul(down))
        .ok_or_else(|| invalid("wave grid overflow"))?;
    if cells > limits.entries {
        return Err(invalid("wave grid exceeds the entry budget"));
    }
    let flags = reader.u32(0x1c).map_err(invalid)?.to_le_bytes();
    let modifier = WaveModifier {
        width,
        height,
        scale: f32::from_bits(reader.u32(0x10).map_err(invalid)?),
        speed: f32::from_bits(reader.u32(0x14).map_err(invalid)?),
        drop: f32::from_bits(reader.u32(0x18).map_err(invalid)?),
        random_drop: flags[0] != 0,
        unmasked: flags[1] != 0,
        payload,
    };
    modifier.mask_word(cells - 1)?;
    Ok(modifier)
}

fn modifier_payload<'a>(segment: &Segment<'a>) -> io::Result<&'a [u8]> {
    if segment.magic != *b"IDOM" {
        return Err(invalid("expected an IDOM modifier segment"));
    }
    segment
        .data
        .get(16..)
        .ok_or_else(|| invalid("short modifier header"))
}

fn block_list(payload: &[u8], list_offset: u32) -> io::Result<&[u8]> {
    let offset = usize::try_from(list_offset).map_err(invalid)?;
    payload
        .get(offset..)
        .ok_or_else(|| invalid("modifier block list offset out of bounds"))
}

pub fn parse_morph<'a>(
    segment: &Segment<'a>,
    limits: ModifierLimits,
) -> io::Result<MorphTarget<'a>> {
    let payload = modifier_payload(segment)?;
    let reader = Reader::new(payload);
    let count = usize::try_from(reader.u32(4).map_err(invalid)?).map_err(invalid)?;
    let set_count = usize::try_from(reader.u32(8).map_err(invalid)?).map_err(invalid)?;
    if count > limits.records || set_count > limits.records {
        return Err(invalid("morph submesh budget exceeded"));
    }
    let list_offset = reader.u32(0x0c).map_err(invalid)?;
    Ok(MorphTarget {
        id: reader.u32(0).map_err(invalid)?,
        selection: RecordSelection::read(reader, 0x20, count, set_count)?,
        list_offset,
        unknown_10: reader.u32(0x10).map_err(invalid)?,
        initial: f32::from_bits(reader.u32(0x14).map_err(invalid)?),
        low: f32::from_bits(reader.u32(0x18).map_err(invalid)?),
        high: f32::from_bits(reader.u32(0x1c).map_err(invalid)?),
        list: block_list(payload, list_offset)?,
    })
}

pub fn parse_reflect<'a>(
    segment: &Segment<'a>,
    limits: ModifierLimits,
) -> io::Result<ReflectModifier<'a>> {
    let payload = modifier_payload(segment)?;
    let reader = Reader::new(payload);
    let count = usize::try_from(reader.u32(0).map_err(invalid)?).map_err(invalid)?;
    let set_count = usize::try_from(reader.u32(4).map_err(invalid)?).map_err(invalid)?;
    if count > limits.records || set_count > limits.records {
        return Err(invalid("reflect record budget exceeded"));
    }
    let list_offset = reader.u32(8).map_err(invalid)?;
    Ok(ReflectModifier {
        selection: RecordSelection::read(reader, 0x10, count, set_count)?,
        list_offset,
        unknown_0c: reader.u32(0x0c).map_err(invalid)?,
        list: block_list(payload, list_offset)?,
    })
}

pub fn parse_refract<'a>(
    segment: &Segment<'a>,
    limits: ModifierLimits,
) -> io::Result<RefractModifier<'a>> {
    let payload = modifier_payload(segment)?;
    let reader = Reader::new(payload);
    let count = reader.u16(0).map_err(invalid)? as i16;
    let set_count = reader.u16(2).map_err(invalid)? as i16;
    let count = usize::try_from(count).map_err(|_| invalid("negative refract record count"))?;
    let set_count =
        usize::try_from(set_count).map_err(|_| invalid("negative refract set count"))?;
    if count > limits.records || set_count > limits.records {
        return Err(invalid("refract record budget exceeded"));
    }
    let list_offset = reader.u32(4).map_err(invalid)?;
    Ok(RefractModifier {
        selection: RecordSelection::read(reader, 0x10, count, set_count)?,
        list_offset,
        coefficient: f32::from_bits(reader.u32(8).map_err(invalid)?),
        pole: reader.u32(0x0c).map_err(invalid)?,
        list: block_list(payload, list_offset)?,
    })
}

pub fn parse_rgba<'a>(
    segment: &Segment<'a>,
    limits: ModifierLimits,
) -> io::Result<RgbaModifier<'a>> {
    let payload = modifier_payload(segment)?;
    let reader = Reader::new(payload);

    let count = reader.u16(0).map_err(invalid)? as i16;
    let set_count = reader.u16(2).map_err(invalid)? as i16;
    let count = usize::try_from(count).map_err(|_| invalid("negative RGBA record count"))?;
    let set_count = usize::try_from(set_count).map_err(|_| invalid("negative RGBA set count"))?;
    if count > limits.records || set_count > limits.records {
        return Err(invalid("RGBA record budget exceeded"));
    }
    let list_offset = reader.u32(4).map_err(invalid)?;
    let mut initial = [0.0f32; 4];
    for (index, value) in initial.iter_mut().enumerate() {
        *value = f32::from_bits(reader.u32(8 + index * 4).map_err(invalid)?);
    }
    Ok(RgbaModifier {
        selection: RecordSelection::read(reader, 0x20, count, set_count)?,
        list_offset,
        initial,
        unknown_18: [
            reader.u32(0x18).map_err(invalid)?,
            reader.u32(0x1c).map_err(invalid)?,
        ],
        list: block_list(payload, list_offset)?,
    })
}
