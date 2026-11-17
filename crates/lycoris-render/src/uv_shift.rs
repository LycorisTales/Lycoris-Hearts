use lycoris_assets::material_animation::SPECIAL_UV_SHIFT;
use std::io;

/// The UV-shift shader's selector, which may occur in any active lane of VU
/// quad 5 in the record's batch header.
///
/// A record with any other selector ignores the parameter block's UV-shift
/// quads entirely, so [`UvShift::applies_to_selector`] is the gate a caller
/// must pass before translating anything.
pub const UV_SHIFT_SHADER: i64 = 48;

/// The screen-UV shader's selector: it projects each vertex's clip position
/// into ST through the filter texture's clip-to-UV pair (VU quads 38/39).
pub const SCREEN_UV_SHADER: i64 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShiftPair {
    First,
    /// The second word pair, uploaded to VU quad 40 lanes z/w. Reached only
    /// by FAS types 255..260.
    Second,
}

impl ShiftPair {
    /// The two lane indices, in `u` then `v` order.
    pub const fn lanes(self) -> [usize; 2] {
        match self {
            Self::First => [0, 1],
            Self::Second => [2, 3],
        }
    }
}

/// One object's four UV-shift lanes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UvShift {
    lanes: [f32; 4],
}

impl UvShift {
    /// The object's four shift words, in order.
    pub const fn new(lanes: [f32; 4]) -> Self {
        Self { lanes }
    }

    pub fn published(special_flags: u16, lanes: [f32; 4]) -> Option<Self> {
        (special_flags & SPECIAL_UV_SHIFT != 0).then_some(Self { lanes })
    }

    pub fn with_eye(self, eye: [f32; 2]) -> Self {
        Self {
            lanes: [eye[0], eye[1], self.lanes[2], self.lanes[3]],
        }
    }

    /// All four lanes.
    pub const fn lanes(&self) -> [f32; 4] {
        self.lanes
    }

    /// One pair, as a `(du, dv)` translation in stored-UV units.
    pub fn pair(&self, pair: ShiftPair) -> [f32; 2] {
        let [u, v] = pair.lanes();
        [
            self.lanes.get(u).copied().unwrap_or_default(),
            self.lanes.get(v).copied().unwrap_or_default(),
        ]
    }

    /// Whether a record with this shader selector consumes a pair at all.
    pub fn applies_to_selector(selector: i64) -> bool {
        selector == UV_SHIFT_SHADER
    }

    /// True when translating by this pair cannot change a vertex.
    ///
    /// Both lanes are compared against literal zero, so a `-0.0` lane counts
    /// as identity and a NaN lane does not — a NaN would poison the UVs and
    /// must not be skipped silently.
    pub fn is_identity(&self, pair: ShiftPair) -> bool {
        let [du, dv] = self.pair(pair);
        du == 0.0 && dv == 0.0
    }

    pub fn apply(&self, pair: ShiftPair, uvs: &mut [[f32; 2]]) {
        let [du, dv] = self.pair(pair);
        if self.is_identity(pair) {
            return;
        }
        for uv in uvs.iter_mut() {
            uv[0] += du;
            uv[1] += dv;
        }
    }

    /// [`Self::apply`] over one span of a shared vertex block.
    ///
    /// A model's UV-shift submeshes are spans of one buffer, so a whole-buffer
    /// translation would move vertices belonging to records with a different
    /// shader. A span that runs past the end translates the part that exists
    /// and reports how many vertices it moved, rather than panicking on a
    /// mismatched record table.
    pub fn apply_span(
        &self,
        pair: ShiftPair,
        uvs: &mut [[f32; 2]],
        start: usize,
        count: usize,
    ) -> usize {
        if self.is_identity(pair) {
            return 0;
        }
        let end = start.saturating_add(count).min(uvs.len());
        let Some(span) = uvs.get_mut(start.min(end)..end) else {
            return 0;
        };
        let moved = span.len();
        self.apply(pair, span);
        moved
    }
}

pub const fn eye_lanes(shift: [f32; 2]) -> [f32; 4] {
    [shift[0], shift[1], 0.0, 0.0]
}

#[must_use]
pub fn special_texture_flags(segment: &[u8]) -> u16 {
    const SPF_SPECIAL_TEXTURE: usize = 0x64;
    segment
        .get(SPF_SPECIAL_TEXTURE..SPF_SPECIAL_TEXTURE + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map_or(0, u16::from_le_bytes)
}

// ---------------------------------------------------------------------------
// The record's own selector and parameter quad
// ---------------------------------------------------------------------------

/// Bound the VIF command walk, including alignment and register commands.
const HEADER_PACKETS: usize = 48;

/// One record's shader selector: **VU quad 5 lane x** of the batch-header
/// UNPACK at address 0, or 0 when the record has none.
///
/// The UV-shift shader is selector [`UV_SHIFT_SHADER`]; every other value
/// ignores the parameter block's UV-shift quads entirely.
pub fn record_shader_selector(data: &[u8], record_offset: usize) -> io::Result<i64> {
    let Some((offset, _, _)) = header_packet(data, record_offset)? else {
        return Ok(0);
    };
    let Some(packet) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(0);
    };
    if packet.count <= 5 {
        return Ok(0);
    }
    packet.integer(5, 0)
}

/// First UV-shift operation in the record's shader chain.
pub fn record_shift_pair(data: &[u8], record_offset: usize) -> io::Result<Option<ShiftPair>> {
    Ok(record_shift_pairs(data, record_offset)?
        .into_iter()
        .flatten()
        .next())
}

/// Whether the record's add-shader chain runs the screen-UV shader. The chain
/// is quad 5 xyzw in dispatch order, ended by a zero selector, exactly as
/// [`record_shift_pairs`] walks it.
pub fn record_uses_screen_uv(data: &[u8], record_offset: usize) -> io::Result<bool> {
    let Some((offset, _, _)) = header_packet(data, record_offset)? else {
        return Ok(false);
    };
    let Some(header) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(false);
    };
    for lane in 0..header.components.min(4) {
        match header.integer(5, lane)? {
            0 => break,
            SCREEN_UV_SHADER => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

/// Selectors with an entry in the polygonizer's second-pass add-shader table.
/// Every other selector does nothing in the second pass.
pub const SECOND_PASS_SHADERS: [i64; 16] = [
    12, 14, 16, 18, 22, 24, 28, 30, 32, 34, 38, 42, 46, 50, 52, 54,
];

/// The record's second-pass shader and its quad-4 parameter address: the
/// first quad-5 selector, in dispatch order, with a second-pass entry. A zero
/// selector ends the chain, and a chain without such a selector draws no
/// second pass.
pub fn record_second_pass_shader(
    data: &[u8],
    record_offset: usize,
) -> io::Result<Option<(i64, i64)>> {
    let Some((offset, _, _)) = header_packet(data, record_offset)? else {
        return Ok(None);
    };
    let Some(header) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(None);
    };
    for lane in 0..header.components.min(4) {
        match header.integer(5, lane)? {
            0 => break,
            selector if SECOND_PASS_SHADERS.contains(&selector) => {
                return Ok(Some((selector, header.integer(4, lane)?)));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// The UV block the second-UV shader copies over the vertices' texture
/// coordinates: `vertices` consecutive quads from VU address `parameter`,
/// converted as the record's stored UVs are. `None` when the record uploads no
/// complete, unmasked two-lane block there.
pub fn record_second_uv_block(
    data: &[u8],
    record_offset: usize,
    parameter: i64,
    vertices: usize,
) -> io::Result<Option<Vec<[f32; 2]>>> {
    let Ok(address) = u16::try_from(parameter) else {
        return Ok(None);
    };
    let Some((offset, base, count)) = packet_at_with_base(data, record_offset, address)? else {
        return Ok(None);
    };
    let Some(packet) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(None);
    };
    let first = usize::from(address - base);
    if packet.masked
        || packet.components < 2
        || first.checked_add(vertices).is_none_or(|end| end > count)
    {
        return Ok(None);
    }
    let values = packet.geometry_values(lycoris_formats::fps::UV_DIVISOR)?;
    let mut uvs = Vec::new();
    uvs.try_reserve_exact(vertices).map_err(io::Error::other)?;
    for vector in first..first + vertices {
        let lane = |component: usize| {
            values
                .get(vector * packet.components + component)
                .copied()
                .ok_or_else(|| invalid("second UV block shorter than its packet"))
        };
        uvs.push([lane(0)?, lane(1)?]);
    }
    Ok(Some(uvs))
}

/// VU1 dispatches quad 5 xyzw in order, paired with quad 4 xyzw parameter
/// addresses; a zero selector ends the chain. UV shift is selector 48.
pub fn record_shift_pairs(data: &[u8], record_offset: usize) -> io::Result<[Option<ShiftPair>; 4]> {
    let mut pairs = [None; 4];
    let Some((offset, _, _)) = header_packet(data, record_offset)? else {
        return Ok(pairs);
    };
    let Some(header) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(pairs);
    };
    for lane in 0..header.components.min(4) {
        let selector = header.integer(5, lane)?;
        if selector == 0 {
            break;
        }
        if selector != UV_SHIFT_SHADER {
            continue;
        }
        let mut pair = ShiftPair::First;
        if let Ok(address) = u16::try_from(header.integer(4, lane)?) {
            if let Some(parameter) = packet_at(data, offset, address)? {
                if let Some(packet) = lycoris_formats::vif::unpack(data, parameter)? {
                    let base = packet.immediate & 0x3ff;
                    if packet.integer(usize::from(address - base), 0)? & 1 != 0 {
                        pair = ShiftPair::Second;
                    }
                }
            }
        }
        pairs[lane] = Some(pair);
    }
    Ok(pairs)
}

/// The record's batch-header UNPACK — address 0 with more than five quads —
/// as `(offset, address, count)`.
pub(crate) fn header_packet(
    data: &[u8],
    record_offset: usize,
) -> io::Result<Option<(usize, u16, usize)>> {
    walk(data, record_offset, |address, count| {
        (address == 0 && count > 5).then_some(())
    })
}

/// The first UNPACK of this record containing the parameter address.
fn packet_at(data: &[u8], record_offset: usize, wanted: u16) -> io::Result<Option<usize>> {
    Ok(packet_at_with_base(data, record_offset, wanted)?.map(|(offset, _, _)| offset))
}

pub(crate) fn packet_at_with_base(
    data: &[u8],
    record_offset: usize,
    wanted: u16,
) -> io::Result<Option<(usize, u16, usize)>> {
    walk(data, record_offset, |address, count| {
        (address <= wanted && usize::from(wanted - address) < count).then_some(())
    })
}

/// Walk the record's UNPACKs across padding and VIF register writes, stopping
/// at an execution command or the next batch header.
///
/// The cursor arithmetic is the record walk `crate::scene::build_package`
/// already performs: `count * components * bits / 8` payload bytes after the
/// four-byte command word, rounded up to the next word.
fn walk(
    data: &[u8],
    record_offset: usize,
    accept: impl Fn(u16, usize) -> Option<()>,
) -> io::Result<Option<(usize, u16, usize)>> {
    let mut offset = record_offset;
    for _ in 0..HEADER_PACKETS {
        let Some(word) = read_u32(data, offset) else {
            return Ok(None);
        };
        let command = ((word >> 24) & 0x7f) as u8;
        // NOP padding and VIF register writes may separate header/parameters.
        let state_bytes = match command {
            0x00..=0x07 => 4,
            0x20 => 8,
            0x30 | 0x31 => 20,
            _ => 0,
        };
        if state_bytes != 0 {
            offset = offset
                .checked_add(state_bytes)
                .ok_or_else(|| invalid("VIF cursor overflow"))?;
            continue;
        }
        if command & 0x60 != 0x60 {
            return Ok(None);
        }
        let count = ((word >> 16) & 0xff) as usize;
        let count = if count == 0 { 256 } else { count };
        let address = (word & 0x3ff) as u16;
        if offset != record_offset && address == 0 && count > 5 {
            return Ok(None);
        }
        let components = usize::from((command >> 2) & 3) + 1;
        let bits = match command & 3 {
            0 => 32usize,
            1 => 16,
            2 => 8,
            // V4-5 has no plain integer view and never appears in a mesh.
            _ => return Ok(None),
        };
        let bytes = count
            .checked_mul(components)
            .and_then(|n| n.checked_mul(bits))
            .map(|n| n / 8)
            .ok_or_else(|| invalid("UNPACK size overflow"))?;
        let end = offset
            .checked_add(4)
            .and_then(|n| n.checked_add(bytes))
            .ok_or_else(|| invalid("UNPACK cursor overflow"))?;
        if end > data.len() {
            return Ok(None);
        }
        if accept(address, count).is_some() {
            return Ok(Some((offset, address, count)));
        }
        offset = end
            .checked_add(3)
            .ok_or_else(|| invalid("cursor overflow"))?
            & !3;
    }
    Ok(None)
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(bytes).ok()?))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}
