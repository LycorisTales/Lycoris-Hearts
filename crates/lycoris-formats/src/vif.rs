//! Encoded UNPACK input view, not a VIF state-machine or mask/cycle emulator.
use crate::reader::Reader;
use std::io;
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct Registers {
    pub mask: Option<u32>,
    pub row: Option<[u32; 4]>,
    pub column: Option<[u32; 4]>,
    pub cycle: Option<u16>,
    pub mode: Option<u16>,
}
/// Read commands up to an exact packet boundary. Unknown state stays unknown;
/// this does not fabricate hardware register defaults or execute VU programs.
pub fn registers_before(
    bytes: &[u8],
    start: usize,
    target: usize,
    max_commands: usize,
) -> io::Result<Registers> {
    registers_before_with_initial(bytes, start, target, max_commands, Registers::default())
}
pub fn registers_before_with_initial(
    bytes: &[u8],
    start: usize,
    target: usize,
    max_commands: usize,
    mut state: Registers,
) -> io::Result<Registers> {
    if start > target || target > bytes.len() {
        return Err(invalid("invalid VIF scan range"));
    }
    let r = Reader::new(bytes);
    let mut cursor = start;
    let mut commands = 0;
    while cursor < target {
        if commands >= max_commands {
            return Err(invalid("VIF scan command budget exceeded"));
        }
        commands += 1;
        let word = r.u32(cursor).map_err(invalid)?;
        let command = ((word >> 24) & 0x7f) as u8;
        let num = ((word >> 16) & 255) as usize;
        let imm = word as u16;
        let size = match command {
            0x60..=0x7f => {
                if let Some(cycle) = state.cycle {
                    let cl = (cycle & 255) as usize;
                    let wl = (cycle >> 8) as usize;
                    if wl > cl {
                        return Err(invalid("VIF filling cycle requires stateful UNPACK"));
                    }
                }
                let packet = unpack(bytes, cursor)?.ok_or_else(|| invalid("expected UNPACK"))?;
                4 + ((packet.data.len() + 3) & !3)
            }
            0x20 => {
                state.mask = Some(r.u32(cursor + 4).map_err(invalid)?);
                8
            }
            0x30 | 0x31 => {
                let mut values = [0; 4];
                for (i, v) in values.iter_mut().enumerate() {
                    *v = r.u32(cursor + 4 + i * 4).map_err(invalid)?;
                }
                if command == 0x30 {
                    state.row = Some(values);
                } else {
                    state.column = Some(values);
                }
                20
            }
            0x4a => 4 + (if num == 0 { 256 } else { num }) * 8,
            // DIRECT length is IMM (quadwords), not NUM. Do not copy the legacy
            // scanner's NUM-based skip, which can walk into GIF payload as VIF.
            0x50 | 0x51 => 4 + (if imm == 0 { 65536 } else { imm as usize }) * 16,
            0x01 => {
                state.cycle = Some(imm);
                4
            }
            0x05 => {
                state.mode = Some(imm);
                4
            }
            0x00 | 0x02..=0x04 | 0x06 | 0x07 | 0x10 | 0x11 | 0x13..=0x15 | 0x17 => 4,
            _ => {
                return Err(invalid(format!(
                    "unsupported VIF scan command {command:#x}"
                )));
            }
        };
        r.bytes(cursor, size).map_err(invalid)?;
        cursor = cursor
            .checked_add(size)
            .ok_or_else(|| invalid("VIF cursor overflow"))?;
    }
    if cursor != target {
        return Err(invalid("VIF target falls inside command payload"));
    }
    Ok(state)
}
#[derive(Debug)]
pub struct Unpack<'a> {
    pub command: u8,
    pub immediate: u16,
    pub count: usize,
    pub components: usize,
    pub bits: usize,
    pub unsigned: bool,
    pub masked: bool,
    pub data: &'a [u8],
}
impl Unpack<'_> {
    /// Colour input expansion for unmasked RGBA and scalar data/row masks.
    /// Column/preserve selectors need destination-cycle state and are explicit errors.
    pub fn colours(&self, registers: Option<&Registers>) -> io::Result<Vec<[u8; 4]>> {
        let mut output = Vec::new();
        output
            .try_reserve_exact(self.count)
            .map_err(io::Error::other)?;
        if !self.masked {
            if self.components != 4 {
                return Err(invalid("unmasked colour requires four components"));
            }
            for vector in 0..self.count {
                let mut colour = [0; 4];
                for (component, value) in colour.iter_mut().enumerate() {
                    *value = self.integer(vector, component)?.clamp(0, 255) as u8;
                }
                output.push(colour);
            }
            return Ok(output);
        }
        if self.components != 1 {
            return Err(invalid("masked colour requires scalar input"));
        }
        let registers = registers.ok_or_else(|| invalid("missing masked colour registers"))?;
        let mask = registers
            .mask
            .ok_or_else(|| invalid("missing colour mask"))?;
        let byte = mask & 255;
        if mask != byte * 0x01010101 {
            return Err(invalid("varying mask rows require destination-cycle state"));
        }
        for vector in 0..self.count {
            let mut colour = [0; 4];
            for (component, value) in colour.iter_mut().enumerate() {
                *value = match (byte >> (component * 2)) & 3 {
                    0 => self.integer(vector, 0)?.clamp(0, 255) as u8,
                    1 => {
                        (registers
                            .row
                            .ok_or_else(|| invalid("missing colour row register"))?[component]
                            & 255) as u8
                    }
                    _ => {
                        return Err(invalid(
                            "column/preserve colour mask requires destination state",
                        ));
                    }
                };
            }
            output.push(colour);
        }
        Ok(output)
    }
    /// Geometry interpretation, distinct from raw VIF integer unpacking. Mask
    /// registers and cycle expansion must be applied separately where required.
    pub fn geometry_values(&self, fixed_divisor: f32) -> io::Result<Vec<f32>> {
        if !fixed_divisor.is_finite() || fixed_divisor <= 0.0 {
            return Err(invalid("invalid fixed-point divisor"));
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(self.count * self.components)
            .map_err(io::Error::other)?;
        for vector in 0..self.count {
            for component in 0..self.components {
                let integer = self.integer(vector, component)?;
                values.push(if self.bits == 32 {
                    f32::from_bits(integer as u32)
                } else {
                    integer as f32 / fixed_divisor
                });
            }
        }
        Ok(values)
    }
    /// Integer sample value; 32-bit samples retain their bit pattern separately
    /// from the caller's decision to interpret them as IEEE floats.
    pub fn integer(&self, vector: usize, component: usize) -> io::Result<i64> {
        if vector >= self.count || component >= self.components {
            return Err(invalid("UNPACK sample outside packet"));
        }
        let offset = (vector * self.components + component) * self.bits / 8;
        let r = Reader::new(self.data);
        Ok(match self.bits {
            8 => {
                let v = r.array::<1>(offset).map_err(invalid)?[0];
                if self.unsigned {
                    v as i64
                } else {
                    (v as i8) as i64
                }
            }
            16 => {
                let v = r.u16(offset).map_err(invalid)?;
                if self.unsigned {
                    v as i64
                } else {
                    (v as i16) as i64
                }
            }
            32 => {
                let v = r.u32(offset).map_err(invalid)?;
                if self.unsigned {
                    v as i64
                } else {
                    (v as i32) as i64
                }
            }
            _ => return Err(invalid("unsupported UNPACK sample width")),
        })
    }
}
pub fn unpack(bytes: &[u8], offset: usize) -> io::Result<Option<Unpack<'_>>> {
    let tail = bytes
        .get(offset..)
        .ok_or_else(|| invalid("UNPACK offset outside buffer"))?;
    let r = Reader::new(tail);
    let word = r.u32(0).map_err(invalid)?;
    let command = (word >> 24) as u8;
    if command & 0x60 != 0x60 {
        return Ok(None);
    }
    let immediate = word as u16;
    let encoded_count = ((word >> 16) & 255) as usize;
    // A stateful transfer can change source consumption through STCYCL filling.
    // This view is for the contiguous geometry buffers, with no filling expansion.
    let count = if encoded_count == 0 {
        256
    } else {
        encoded_count
    };
    let components = ((command >> 2) & 3) as usize + 1;
    let bits = match command & 3 {
        0 => 32,
        1 => 16,
        2 => 8,
        _ => {
            return Err(invalid(
                "packed V4-5 UNPACK requires separate colour decoding",
            ));
        }
    };
    let data = r.bytes(4, count * components * bits / 8).map_err(invalid)?;
    Ok(Some(Unpack {
        command,
        immediate,
        count,
        components,
        bits,
        unsigned: immediate & 0x4000 != 0,
        masked: command & 0x10 != 0,
        data,
    }))
}
