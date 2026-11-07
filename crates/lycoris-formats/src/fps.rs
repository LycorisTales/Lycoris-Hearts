//! FPS geometry record links and VIF addresses, before vertex/material decoding.
use crate::{chain::Segment, reader::Reader};
use std::{collections::BTreeSet, io};
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Position divisor for 16-bit UNPACK values: VU1 ITOF4 divides the position quadword by 2^4.
/// V3-32/V4-32 values are already IEEE floats and do not use this divisor.
pub const POSITION_DIVISOR: f32 = 16.0;
/// Normal divisor applied by the same microcode, which converts the normal
/// quadword with a constant `ITOF12` (2^12). Same evidence files.
pub const NORMAL_DIVISOR: f32 = 4096.0;
/// UV divisor applied by the emit loop's constant `ITOF12` (2^12). The masked
/// V2-16 UNPACK takes Z from STROW 4096, so this divisor is what turns that row
/// constant into the 1.0 the GS `Q` lane needs. Same evidence files.
pub const UV_DIVISOR: f32 = 4096.0;

pub fn texture_name(
    segment: &Segment<'_>,
    slot: i32,
    max_entries: usize,
    relocated_name: impl FnMut(u32) -> io::Result<[u32; 2]>,
) -> io::Result<Option<[u32; 2]>> {
    texture_name_in(segment, segment.data, 0, slot, max_entries, relocated_name)
}

pub fn texture_name_package(
    package: &[u8],
    segment: &Segment<'_>,
    slot: i32,
    max_entries: usize,
    relocated_name: impl FnMut(u32) -> io::Result<[u32; 2]>,
) -> io::Result<Option<[u32; 2]>> {
    texture_name_in(
        segment,
        package,
        segment.offset,
        slot,
        max_entries,
        relocated_name,
    )
}

fn texture_name_in(
    segment: &Segment<'_>,
    namespace: &[u8],
    base: usize,
    slot: i32,
    max_entries: usize,
    mut relocated_name: impl FnMut(u32) -> io::Result<[u32; 2]>,
) -> io::Result<Option<[u32; 2]>> {
    if segment.magic != *b"FPS\0" {
        return Err(invalid("texture name requires FPS segment"));
    }
    let reader = Reader::new(segment.data);
    if reader.u32(0x48).map_err(invalid)? == 0 {
        return Ok(None);
    }
    let first = reader.u32(0x18).map_err(invalid)?;
    if first == 0 {
        return Ok(None);
    }
    let count = reader.u32(0x50).map_err(invalid)? as i32;
    if count <= 0 {
        return Ok(None);
    }
    if count as usize > max_entries {
        return Err(invalid("texture name entry budget exceeded"));
    }
    let payload_offset = |relative: u32| {
        16usize
            .checked_add(relative as usize)
            .ok_or_else(|| invalid("texture link overflow"))
    };
    let mut offset = payload_offset(first)?;
    for _ in 0..count {
        let record = Reader::new(reader.bytes(offset, 0x30).map_err(invalid)?);
        if i32::from(record.u16(6).map_err(invalid)? as i16) == slot {
            let kind = record.u16(4).map_err(invalid)? as i16;
            if kind == 5 {
                return relocated_name(record.u32(0x20).map_err(invalid)?).map(Some);
            }
            let at = base
                .checked_add(offset)
                .ok_or_else(|| invalid("texture name offset overflow"))?;
            let name_offset = match kind {
                0 => at.checked_add(0x44),
                1 => at.checked_add(8),
                // Kind 4 is rewritten to kind 5 in native memory; its signed
                // relative pointer may cross the start of this FPS segment.
                4 => at
                    .checked_add_signed(record.u32(0x28).map_err(invalid)? as i32 as isize)
                    .and_then(|payload| payload.checked_add(4)),
                _ => return Ok(None),
            }
            .ok_or_else(|| invalid("texture name offset overflow"))?;
            let name = Reader::new(namespace)
                .bytes(name_offset, 8)
                .map_err(invalid)?;
            let name = Reader::new(name);
            return Ok(Some([
                name.u32(0).map_err(invalid)?,
                name.u32(4).map_err(invalid)?,
            ]));
        }
        offset = payload_offset(record.u32(0).map_err(invalid)?)?;
    }
    Ok(None)
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TransparencyHeader {
    pub field_04: u32,
    pub kind_3c: u8,
    pub flags_54: u16,
}

pub fn transparency_header(segment: &Segment<'_>) -> io::Result<TransparencyHeader> {
    if segment.magic != *b"FPS\0" {
        return Err(invalid("transparency header requires FPS segment"));
    }
    let reader = Reader::new(segment.data);
    Ok(TransparencyHeader {
        field_04: reader.u32(0x14).map_err(invalid)?,
        kind_3c: reader.bytes(0x4c, 1).map_err(invalid)?[0],
        flags_54: reader.u16(0x64).map_err(invalid)?,
    })
}

pub fn bounding_center(segment: &Segment<'_>) -> io::Result<[f32; 3]> {
    if segment.magic != *b"FPS\0" {
        return Err(invalid("bounding center requires FPS segment"));
    }
    let reader = Reader::new(segment.data);
    Ok([
        f32::from_bits(reader.u32(0x1c).map_err(invalid)?),
        f32::from_bits(reader.u32(0x20).map_err(invalid)?),
        f32::from_bits(reader.u32(0x24).map_err(invalid)?),
    ])
}

pub fn shadow_probe_y_offset(segment: &Segment<'_>) -> io::Result<f32> {
    if segment.magic != *b"FPS\0" {
        return Err(invalid("shadow probe requires FPS segment"));
    }
    Ok(f32::from_bits(
        Reader::new(segment.data).u32(0x28).map_err(invalid)?,
    ))
}
#[derive(Debug)]
pub struct Record {
    pub offset: usize,
    pub next_delta: i16,
    pub flags: u16,
    /// Position, normal, UV, colour, strip packet addresses relative to FPS start.
    pub packets: [Option<usize>; 5],
}
#[derive(Debug)]
pub struct Geometry {
    pub record_offset: usize,
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub colours: Option<Vec<[u8; 4]>>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uvs: Option<Vec<[f32; 2]>>,
}

/// One FPS record's VU1 skin inputs. Shipping records carry two palette
/// addresses and two IEEE-f32 coefficients per vertex.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RecordSkin {
    pub slots: Vec<[usize; 2]>,
    pub weights: Vec<[f32; 2]>,
}

const SKIN_PALETTE_ADDRESS: i64 = 656;

impl Record {
    /// Decode the unnamed trailing `UNPACK V4-32` that the skinned VU1 program
    /// reads. Named attribute offsets are excluded exactly because they are
    /// the five ordinary geometry streams at record `+0x18`.
    ///
    /// The address conversion follows the palette at VU1 qword 656:
    /// `slot = (address - 656) / 4`. An unused address has a non-positive
    /// coefficient and is canonicalized to slot zero so it cannot index out
    /// of bounds when its zero coefficient is gathered.
    pub fn record_skin(&self, data: &[u8], vertices: usize) -> io::Result<Option<RecordSkin>> {
        let size =
            usize::try_from(self.next_delta).map_err(|_| invalid("negative FPS record size"))?;
        let end = self
            .offset
            .checked_add(size)
            .ok_or_else(|| invalid("FPS record size overflow"))?;
        Reader::new(data)
            .bytes(self.offset, size)
            .map_err(invalid)?;
        let mut cursor = self.offset;
        let mut candidate = None;
        let mut commands = 0usize;
        while cursor < end {
            if commands >= 4096 {
                return Err(invalid("FPS VIF program command budget exceeded"));
            }
            commands += 1;
            let word = Reader::new(data).u32(cursor).map_err(invalid)?;
            let command = ((word >> 24) & 0x7f) as u8;
            let num = ((word >> 16) & 255) as usize;
            let immediate = word as u16;
            let size = match command {
                0x60..=0x7f => {
                    let packet = crate::vif::unpack(data, cursor)?
                        .ok_or_else(|| invalid("expected FPS UNPACK"))?;
                    let named = self.packets.iter().flatten().any(|&at| at == cursor);
                    if cursor != self.offset
                        && !named
                        && packet.bits == 32
                        && packet.components == 4
                        && packet.count == vertices
                        && usize::from(packet.immediate & 0x03ff) != 7
                    {
                        candidate = Some(cursor);
                    }
                    4 + ((packet.data.len() + 3) & !3)
                }
                0x20 => 8,
                0x30 | 0x31 => 20,
                0x4a => 4 + (if num == 0 { 256 } else { num }) * 8,
                0x50 | 0x51 => {
                    4 + (if immediate == 0 {
                        65536
                    } else {
                        usize::from(immediate)
                    }) * 16
                }
                0x00 | 0x01..=0x07 | 0x10 | 0x11 | 0x13..=0x15 | 0x17 => 4,
                _ => return Ok(None),
            };
            cursor = cursor
                .checked_add(size)
                .ok_or_else(|| invalid("FPS VIF cursor overflow"))?;
            if cursor > end {
                return Ok(None);
            }
        }
        if cursor != end {
            return Ok(None);
        }
        let Some(at) = candidate else { return Ok(None) };
        let packet = crate::vif::unpack(data, at)?.ok_or_else(|| invalid("missing skin UNPACK"))?;
        let mut slots = Vec::new();
        let mut weights = Vec::new();
        slots
            .try_reserve_exact(vertices)
            .map_err(io::Error::other)?;
        weights
            .try_reserve_exact(vertices)
            .map_err(io::Error::other)?;
        for vertex in 0..vertices {
            let mut vertex_slots = [0usize; 2];
            let mut vertex_weights = [0.0f32; 2];
            for influence in 0..2 {
                let address = packet.integer(vertex, influence * 2)?;
                let weight = f32::from_bits(packet.integer(vertex, influence * 2 + 1)? as u32);
                let delta = address - SKIN_PALETTE_ADDRESS;
                if weight.is_finite() && weight > 0.0 && delta >= 0 && delta % 4 == 0 {
                    vertex_slots[influence] = usize::try_from(delta / 4)
                        .map_err(|_| invalid("skin palette slot overflow"))?;
                    vertex_weights[influence] = weight;
                }
            }
            slots.push(vertex_slots);
            weights.push(vertex_weights);
        }
        Ok(Some(RecordSkin { slots, weights }))
    }
}
/// Stored draw header; raw bytes remain available for unknown-field preservation.
#[derive(Debug)]
pub struct DrawRecord<'a> {
    pub offset: usize,
    pub raw: &'a [u8],
    pub texture: [u32; 2],
    pub second_texture: Option<[u32; 2]>,
}
impl<'a> DrawRecord<'a> {
    pub fn read_at(data: &'a [u8], offset: usize) -> io::Result<Self> {
        let raw = Reader::new(data).bytes(offset, 0xf0).map_err(invalid)?;
        let header = Reader::new(raw);
        Ok(Self {
            offset,
            raw,
            texture: [
                header.u32(0x88).map_err(invalid)?,
                header.u32(0x8c).map_err(invalid)?,
            ],
            second_texture: if header.u32(0x84).map_err(invalid)? != 0 {
                Some([
                    header.u32(0xe8).map_err(invalid)?,
                    header.u32(0xec).map_err(invalid)?,
                ])
            } else {
                None
            },
        })
    }
}

pub fn draw_records<'a>(segment: &Segment<'a>, limit: usize) -> io::Result<Vec<DrawRecord<'a>>> {
    if &segment.magic != b"FPS\0" {
        return Err(invalid("expected FPS segment"));
    }
    let r = Reader::new(segment.data);
    let delta = r.u32(0x48).map_err(invalid)? as usize;
    if delta == 0 {
        return Ok(Vec::new());
    }
    let list = 0x10usize
        .checked_add(delta)
        .ok_or_else(|| invalid("draw list overflow"))?;
    let count = r.u32(list).map_err(invalid)? as usize;
    if count > limit {
        return Err(invalid("draw record budget exceeded"));
    }
    let table = list
        .checked_add(4)
        .ok_or_else(|| invalid("draw table overflow"))?;
    r.bytes(
        table,
        count
            .checked_mul(4)
            .ok_or_else(|| invalid("draw table size overflow"))?,
    )
    .map_err(invalid)?;
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(io::Error::other)?;
    for i in 0..count {
        let units = r.u32(table + i * 4).map_err(invalid)? as usize;
        let offset = units
            .checked_mul(16)
            .and_then(|n| n.checked_add(0x10))
            .ok_or_else(|| invalid("draw record offset overflow"))?;
        output.push(DrawRecord::read_at(segment.data, offset)?);
    }
    Ok(output)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DrawBinding {
    Listed(usize),

    Inline { offset: usize },
}
/// Match explicit draw addresses and retain the selected draw across unflagged records.
/// Before the first selection, external state remains unresolved (`None`).
pub fn draw_bindings(
    data: &[u8],
    records: &[Record],
    draws: &[DrawRecord<'_>],
) -> io::Result<Vec<Option<DrawBinding>>> {
    let mut addresses = std::collections::BTreeMap::new();
    for (index, draw) in draws.iter().enumerate() {
        if addresses.insert(draw.offset, index).is_some() {
            return Err(invalid("duplicate draw address"));
        }
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(records.len())
        .map_err(io::Error::other)?;
    let mut active = None;
    for record in records {
        if record.flags & 1 != 0 {
            let address = record
                .offset
                .checked_add(0x40)
                .ok_or_else(|| invalid("draw binding overflow"))?;
            active = Some(match addresses.get(&address) {
                Some(index) => DrawBinding::Listed(*index),
                None => {
                    let raw = Reader::new(data).bytes(address, 0xf0).map_err(invalid)?;
                    if Reader::new(raw).u32(0x5c).map_err(invalid)? != 0 {
                        return Err(invalid("unlisted draw has unresolved runtime index"));
                    }
                    DrawBinding::Inline { offset: address }
                }
            });
        }
        output.push(active);
    }
    Ok(output)
}
impl Record {
    pub fn draw_vif_state(&self, data: &[u8]) -> io::Result<Option<crate::vif::Registers>> {
        if self.flags & 1 == 0 {
            return Ok(None);
        }
        let start = self
            .offset
            .checked_add(0x40)
            .ok_or_else(|| invalid("draw offset overflow"))?;
        let end = start
            .checked_add(0xf0)
            .ok_or_else(|| invalid("draw span overflow"))?;
        crate::vif::registers_before(data, start, end, 65536).map(Some)
    }

    pub fn outgoing_vif_state(
        &self,
        data: &[u8],
        initial: crate::vif::Registers,
    ) -> io::Result<crate::vif::Registers> {
        let bytes =
            usize::try_from(self.next_delta).map_err(|_| invalid("negative FPS DMA span"))?;
        if bytes == 0 || bytes % 16 != 0 {
            return Err(invalid("FPS DMA span must contain whole quadwords"));
        }
        let end = self
            .offset
            .checked_add(bytes)
            .ok_or_else(|| invalid("FPS DMA span overflow"))?;
        crate::vif::registers_before_with_initial(data, self.offset, end, 65536, initial)
    }

    pub fn polygon_vif_profile() -> crate::vif::Registers {
        crate::vif::Registers {
            mask: Some(0x50505050),
            row: Some([4096; 4]),
            ..Default::default()
        }
    }
    pub fn attribute<const N: usize>(
        &self,
        data: &[u8],
        slot: usize,
        divisor: f32,
        vertices: usize,
    ) -> io::Result<Option<Vec<[f32; N]>>> {
        self.attribute_with_initial(
            data,
            slot,
            divisor,
            vertices,
            crate::vif::Registers::default(),
        )
    }
    pub fn attribute_with_initial<const N: usize>(
        &self,
        data: &[u8],
        slot: usize,
        divisor: f32,
        vertices: usize,
        initial: crate::vif::Registers,
    ) -> io::Result<Option<Vec<[f32; N]>>> {
        if N == 0 || N > 4 || slot >= self.packets.len() {
            return Err(invalid("invalid attribute selection"));
        }
        let Some(address) = self.packets.get(slot).copied().flatten() else {
            return Ok(None);
        };
        let Some(packet) = crate::vif::unpack(data, address)? else {
            return Ok(None);
        };
        if packet.count != vertices {
            return Err(invalid("attribute/position count mismatch"));
        }
        if packet.masked {
            let state = crate::vif::registers_before_with_initial(
                data,
                self.offset,
                address,
                65536,
                initial,
            )?;
            let mask = state
                .mask
                .ok_or_else(|| invalid("missing attribute mask"))?;

            if packet.components < N {
                if packet.components != 1 {
                    return Ok(None);
                }
                for destination_row in 0..4 {
                    for component in 0..N {
                        if (mask >> (destination_row * 8 + component * 2)) & 3 != 1 {
                            return Err(invalid(
                                "short masked attribute requires an all-row vector",
                            ));
                        }
                    }
                }
                let row = state
                    .row
                    .ok_or_else(|| invalid("missing attribute row register"))?;
                // The all-ROW S-8 packet says nothing about the VU numeric
                // representation: it supplies no normal components. The
                // fixed-position path converts both position and normal
                // (ITOF4 / ITOF12, program 0 slots 7D1/7D2 and 7D7/7D8).
                // Float-position map records instead carry float ROW normals.
                let fixed_normal = if slot == 1 {
                    match self.packets[0] {
                        Some(position) => crate::vif::unpack(data, position)?
                            .is_some_and(|position| position.bits == 16),
                        None => false,
                    }
                } else {
                    false
                };
                if fixed_normal && (!divisor.is_finite() || divisor <= 0.0) {
                    return Err(invalid("invalid fixed-point divisor"));
                }
                let value: [f32; N] = std::array::from_fn(|component| {
                    if fixed_normal {
                        (row[component] as i32) as f32 / divisor
                    } else {
                        f32::from_bits(row[component])
                    }
                });
                if value.iter().any(|v| !v.is_finite()) {
                    return Err(invalid("nonfinite masked vertex attribute"));
                }
                return Ok(Some(vec![value; vertices]));
            }
            for row in 0..4 {
                for component in 0..N {
                    if (mask >> (row * 8 + component * 2)) & 3 != 0 {
                        return Err(invalid("attribute uses non-data mask selector"));
                    }
                }
            }
        } else if packet.components < N {
            return Ok(None);
        }
        let values = packet.geometry_values(divisor)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(vertices)
            .map_err(io::Error::other)?;
        for row in values.chunks_exact(packet.components) {
            let mut value = [0.0; N];
            value.copy_from_slice(&row[..N]);
            if value.iter().any(|v| !v.is_finite()) {
                return Err(invalid("nonfinite vertex attribute"));
            }
            output.push(value);
        }
        Ok(Some(output))
    }
    /// Assemble attributes with unknown incoming VIF state. Materials and
    /// modifiers remain separate; scale must be supplied by the caller.
    pub fn geometry(
        &self,
        data: &[u8],
        position_divisor: f32,
        max_vertices: usize,
        max_triangles: usize,
    ) -> io::Result<Geometry> {
        self.geometry_with_initial(
            data,
            position_divisor,
            max_vertices,
            max_triangles,
            Default::default(),
        )
    }
    /// Caller supplies state at this record boundary, not a hardware default.
    pub fn geometry_with_initial(
        &self,
        data: &[u8],
        position_divisor: f32,
        max_vertices: usize,
        max_triangles: usize,
        initial: crate::vif::Registers,
    ) -> io::Result<Geometry> {
        let address = self.packets[0].ok_or_else(|| invalid("missing position packet"))?;
        let packet =
            crate::vif::unpack(data, address)?.ok_or_else(|| invalid("position is not UNPACK"))?;
        if packet.masked {
            return Err(invalid("masked positions require VIF state"));
        }
        if packet.components < 3 || packet.count > max_vertices {
            return Err(invalid("position shape or budget invalid"));
        }
        let values = packet.geometry_values(position_divisor)?;
        let mut positions = Vec::new();
        positions
            .try_reserve_exact(packet.count)
            .map_err(io::Error::other)?;
        for row in values.chunks_exact(packet.components) {
            let position = [row[0], row[1], row[2]];
            if position.iter().any(|v| !v.is_finite()) {
                return Err(invalid("nonfinite position"));
            }
            positions.push(position);
        }
        let mut lengths = Vec::new();
        let strip_packet = match self.packets[4] {
            Some(address) => crate::vif::unpack(data, address)?,
            None => None,
        };
        if let Some(strips) = strip_packet {
            if strips.masked {
                return Err(invalid("masked strips require VIF state"));
            }
            lengths
                .try_reserve_exact(strips.count * strips.components)
                .map_err(io::Error::other)?;
            for vector in 0..strips.count {
                for component in 0..strips.components {
                    lengths.push(
                        u32::try_from(strips.integer(vector, component)?)
                            .map_err(|_| invalid("invalid strip length"))?,
                    );
                }
            }
        } else {
            // Legacy equivalence: absent strips imply one consecutive strip.
            lengths.push(packet.count as u32);
        }
        let triangles = crate::topology::triangles(&lengths, packet.count as u32, max_triangles)?;
        let colours = if let Some(address) = self.packets[3] {
            if let Some(colour) = crate::vif::unpack(data, address)? {
                let registers = if colour.masked {
                    Some(crate::vif::registers_before(
                        data,
                        self.offset,
                        address,
                        65536,
                    )?)
                } else {
                    None
                };
                let values = colour.colours(registers.as_ref())?;
                if values.len() != positions.len() {
                    return Err(invalid("colour/position count mismatch"));
                }
                Some(values)
            } else {
                None
            }
        } else {
            None
        };
        Ok(Geometry {
            // Scales derived from the VU1 microcode's ITOF12 conversions; see
            // NORMAL_DIVISOR/UV_DIVISOR. Neither attribute is normalized or
            // wrapped; later transforms/materials own that work.
            normals: self.attribute_with_initial(
                data,
                1,
                NORMAL_DIVISOR,
                positions.len(),
                initial.clone(),
            )?,
            uvs: self.attribute_with_initial(data, 2, UV_DIVISOR, positions.len(), initial)?,
            record_offset: self.offset,
            positions,
            triangles,
            colours,
        })
    }
}
pub fn records(segment: &Segment<'_>, limit: usize) -> io::Result<Vec<Record>> {
    if &segment.magic != b"FPS\0" {
        return Err(invalid("expected FPS segment"));
    }
    let reader = Reader::new(segment.data);
    reader.bytes(0, 0x70).map_err(invalid)?;
    let count = reader.u32(0x44).map_err(invalid)? as usize;
    if count > limit {
        return Err(invalid("FPS record budget exceeded"));
    }
    let mut records = Vec::new();
    records.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut seen = BTreeSet::new();
    let mut offset = 0x70usize;
    for index in 0..count {
        if !seen.insert(offset) {
            return Err(invalid("cycle in FPS geometry records"));
        }
        reader.bytes(offset, 0x40).map_err(invalid)?;
        let next_delta = reader.u16(offset + 4).map_err(invalid)? as i16;

        if next_delta == 0 {
            return Err(invalid("FPS list ends before declared record count"));
        }
        let flags = reader.u16(offset + 0x14).map_err(invalid)?;
        let mut packets = [None; 5];
        for (slot, packet) in packets.iter_mut().enumerate() {
            let delta = reader.u16(offset + 0x18 + slot * 2).map_err(invalid)? as usize;
            if delta != 0 {
                let start = offset
                    .checked_add(delta)
                    .and_then(|n| n.checked_sub(4))
                    .ok_or_else(|| invalid("FPS packet offset overflow"))?;
                reader.bytes(start, 4).map_err(invalid)?;
                *packet = Some(start);
            }
        }
        records.push(Record {
            offset,
            next_delta,
            flags,
            packets,
        });
        if index + 1 < count {
            offset = offset
                .checked_add_signed(next_delta as isize)
                .ok_or_else(|| invalid("FPS record link overflow"))?;
        }
    }
    Ok(records)
}
