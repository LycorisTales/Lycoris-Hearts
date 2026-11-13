use super::{AiFault, AiFaultKind, AiResult, ComThinkEngine, ComThinkHost};

/// Register type 3 means uninitialised. Bits are retained verbatim so
/// clone/digest preserve signed zero, float bits, and bit-write arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiRegister {
    pub bits: u32,
    pub kind: u8,
}

impl Default for AiRegister {
    fn default() -> Self {
        Self { bits: 0, kind: 3 }
    }
}

impl AiRegister {
    pub const ZERO: Self = Self { bits: 0, kind: 0 };
    pub fn integer(value: i32) -> Self {
        Self {
            bits: value as u32,
            kind: 0,
        }
    }
    pub fn float(value: f32) -> Self {
        Self {
            bits: value.to_bits(),
            kind: 1,
        }
    }
    pub fn as_float(self) -> f32 {
        if self.kind == 1 {
            f32::from_bits(self.bits)
        } else {
            self.bits as i32 as f32
        }
    }
    pub fn as_integer(self) -> AiResult<i32> {
        if self.kind == 1 {
            truncate_i32(f32::from_bits(self.bits))
        } else {
            Ok(self.bits as i32)
        }
    }
}

pub(super) fn truncate_i32(value: f32) -> AiResult<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        return Err(AiFault::bare(AiFaultKind::UnrepresentableInteger(
            value.to_bits(),
        )));
    }
    Ok(value as i32)
}

/// Counters use the two-conversion unsigned MIPS sequence. Preserve its bits
/// even when the result's script register is read as signed.
pub(super) fn truncate_u32_bits(value: f32) -> AiResult<u32> {
    if value >= 2_147_483_648.0 {
        Ok(truncate_i32(value - 2_147_483_648.0)? as u32 | 0x8000_0000)
    } else {
        Ok(truncate_i32(value)? as u32)
    }
}

/// Storage includes the single saved register and the shelter flag. The
/// register push's 12-byte stride aliases these fields, so an ordinary value
/// array would lose observable behavior when Push/Pop occur inside sender
/// handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiShelter {
    pub(super) bytes: [u8; 28],
}

impl Default for AiShelter {
    fn default() -> Self {
        let mut bytes = [0; 28];
        bytes[4] = 3;
        bytes[16] = 3;
        // Retain the game's vtable words because the partial byte copy can expose
        // them through later overlapping register-push and parameter copies.
        bytes[8..12].copy_from_slice(&0x0016_0728u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&0x0016_0738u32.to_le_bytes());
        Self { bytes }
    }
}

impl AiShelter {
    pub fn register(&self) -> AiRegister {
        AiRegister {
            bits: u32::from_le_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]]),
            kind: self.bytes[4],
        }
    }
    pub fn set_register(&mut self, register: AiRegister) {
        self.bytes[..4].copy_from_slice(&register.bits.to_le_bytes());
        self.bytes[4] = register.kind;
    }
    pub(super) fn save(&mut self) {
        let value = self.register();
        self.bytes[12..16].copy_from_slice(&value.bits.to_le_bytes());
        self.bytes[16] = value.kind;
        self.bytes[24] = 1;
    }
    pub(super) fn restore(&mut self) {
        let value = AiRegister {
            bits: u32::from_le_bytes([
                self.bytes[12],
                self.bytes[13],
                self.bytes[14],
                self.bytes[15],
            ]),
            kind: self.bytes[16],
        };
        self.set_register(value);
        self.bytes[24] = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiRegisterRef {
    pub class: u8,
    pub index: u8,
    pub bit: u8,
    pub extra: u8,
}

impl AiRegisterRef {
    pub fn decode(word: u32) -> Self {
        let [class, index, bit, extra] = word.to_le_bytes();
        Self {
            class,
            index,
            bit,
            extra,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiUtBank {
    pub team: u8,
    pub id: i32,
    pub registers: [AiRegister; 8],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiSearchState {
    pub handles: Vec<u32>,
    pub origin: Option<u32>,
    pub invert: bool,
    pub filled: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct AiCommandState {
    pub pc: u32,
    pub flags: u32,
    pub retcode: u8,
}

/// The file-scope banks are shared by every AI engine in a battle. Keep one
/// value in the battle owner; cloning it checkpoints every mutable VM word.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ComThinkShared {
    pub t: [AiShelter; 8],
    pub r: [AiRegister; 16],
    pub s: [AiShelter; 8],
    pub vector: [f32; 4],
    pub ut: Vec<AiUtBank>,
    pub search: AiSearchState,
    pub pending_formation: i16,
    pub pray_level: u8,
    pub(super) pushed: [AiRegister; 8],
    pub(super) command: AiCommandState,
    pub(super) saved: Option<AiCommandState>,
}

impl Default for ComThinkShared {
    fn default() -> Self {
        Self {
            t: [AiShelter::default(); 8],
            r: [AiRegister::default(); 16],
            s: [AiShelter::default(); 8],
            vector: [0.0; 4],
            ut: Vec::new(),
            search: AiSearchState::default(),
            pending_formation: -1,
            pray_level: 0,
            pushed: [AiRegister::default(); 8],
            command: AiCommandState::default(),
            saved: None,
        }
    }
}

impl ComThinkShared {
    pub fn result(&self, index: usize) -> Option<AiRegister> {
        self.r.get(index).copied()
    }
    pub fn temporary(&self, index: usize) -> Option<AiRegister> {
        self.t.get(index).map(AiShelter::register)
    }
    pub fn set_temporary(&mut self, index: usize, value: AiRegister) -> AiResult<()> {
        self.t
            .get_mut(index)
            .ok_or_else(|| {
                AiFault::bare(AiFaultKind::RegisterBounds {
                    class: 4,
                    index: index as u8,
                })
            })?
            .set_register(value);
        Ok(())
    }
    pub(super) fn push_t(&mut self) {
        for i in 0..8 {
            let at = 12 * i;
            let word = std::array::from_fn(|byte| self.t[(at + byte) / 28].bytes[(at + byte) % 28]);
            self.pushed[i] = AiRegister {
                bits: u32::from_le_bytes(word),
                kind: self.t[(at + 4) / 28].bytes[(at + 4) % 28],
            };
        }
    }
    pub(super) fn pop_t(&mut self) {
        for i in 0..8 {
            let at = 12 * i;
            for (byte, value) in self.pushed[i].bits.to_le_bytes().into_iter().enumerate() {
                self.t[(at + byte) / 28].bytes[(at + byte) % 28] = value;
            }
            self.t[(at + 4) / 28].bytes[(at + 4) % 28] = self.pushed[i].kind;
        }
    }
    pub(super) fn save_command(&mut self) -> AiResult<()> {
        if self.saved.is_some() {
            return Err(AiFault::bare(AiFaultKind::NestedCommandSave));
        }
        self.saved = Some(self.command);
        for register in self.t.iter_mut().chain(&mut self.s) {
            register.save();
        }
        Ok(())
    }
    pub(super) fn restore_command(&mut self) {
        if let Some(command) = self.saved.take() {
            self.command = command;
        }
        for register in self.t.iter_mut().chain(&mut self.s) {
            register.restore();
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.ut.capacity() * std::mem::size_of::<AiUtBank>() + self.search.handles.capacity() * 4
    }
    pub fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        for bank in self.t.iter().chain(&self.s) {
            for bytes in bank.bytes.as_chunks::<4>().0 {
                fold(u32::from_le_bytes(*bytes));
            }
        }
        for register in self.r.iter().chain(&self.pushed) {
            fold(register.bits);
            fold(u32::from(register.kind));
        }
        for value in self.vector {
            fold(value.to_bits());
        }
        fold(self.ut.len() as u32);
        for bank in &self.ut {
            fold(u32::from(bank.team));
            fold(bank.id as u32);
            for register in bank.registers {
                fold(register.bits);
                fold(u32::from(register.kind));
            }
        }
        fold(self.search.handles.len() as u32);
        for handle in &self.search.handles {
            fold(*handle);
        }
        fold(self.search.origin.unwrap_or(u32::MAX));
        fold(u32::from(self.search.invert));
        fold(u32::from(self.search.filled));
        fold(self.pending_formation as u16 as u32);
        fold(u32::from(self.pray_level));
        fold(self.command.pc);
        fold(self.command.flags);
        fold(u32::from(self.command.retcode));
        fold(u32::from(self.saved.is_some()));
        if let Some(command) = self.saved {
            fold(command.pc);
            fold(command.flags);
            fold(u32::from(command.retcode));
        }
    }
}

impl ComThinkEngine {
    pub(super) fn register<H: ComThinkHost>(
        &self,
        shared: &ComThinkShared,
        host: &H,
        reference: AiRegisterRef,
    ) -> AiResult<AiRegister> {
        let invalid = || {
            AiFault::bare(AiFaultKind::RegisterBounds {
                class: reference.class,
                index: reference.index,
            })
        };
        let index = usize::from(reference.index);
        match reference.class {
            0 => self.l.get(index).copied().ok_or_else(invalid),
            1 => self.m.get(index).copied().ok_or_else(invalid),
            2 => (index == 0).then_some(self.n).ok_or_else(invalid),
            3 => {
                let team = self.self_character(host)?.team;
                if team == 0xf {
                    return Err(AiFault::bare(AiFaultKind::SystemError(9)));
                }
                let id = self
                    .ut_id
                    .ok_or_else(|| AiFault::bare(AiFaultKind::SystemError(11)))?;
                shared
                    .ut
                    .iter()
                    .find(|bank| bank.team == team && bank.id == id)
                    .and_then(|bank| bank.registers.get(index))
                    .copied()
                    .ok_or_else(invalid)
            }
            4 => shared
                .t
                .get(index)
                .map(AiShelter::register)
                .ok_or_else(invalid),
            5 => shared.r.get(index).copied().ok_or_else(invalid),
            6 => shared
                .s
                .get(index)
                .map(AiShelter::register)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        }
    }

    pub(super) fn put_register<H: ComThinkHost>(
        &mut self,
        shared: &mut ComThinkShared,
        host: &H,
        reference: AiRegisterRef,
        value: AiRegister,
    ) -> AiResult<()> {
        let invalid = || {
            AiFault::bare(AiFaultKind::RegisterBounds {
                class: reference.class,
                index: reference.index,
            })
        };
        let index = usize::from(reference.index);
        match reference.class {
            0 => *self.l.get_mut(index).ok_or_else(invalid)? = value,
            1 => *self.m.get_mut(index).ok_or_else(invalid)? = value,
            2 if index == 0 => self.n = value,
            3 => {
                let team = self.self_character(host)?.team;
                if team == 0xf {
                    return Err(AiFault::bare(AiFaultKind::SystemError(9)));
                }
                let id = self
                    .ut_id
                    .ok_or_else(|| AiFault::bare(AiFaultKind::SystemError(11)))?;
                *shared
                    .ut
                    .iter_mut()
                    .find(|bank| bank.team == team && bank.id == id)
                    .and_then(|bank| bank.registers.get_mut(index))
                    .ok_or_else(invalid)? = value;
            }
            4 => shared
                .t
                .get_mut(index)
                .ok_or_else(invalid)?
                .set_register(value),
            5 => *shared.r.get_mut(index).ok_or_else(invalid)? = value,
            6 => shared
                .s
                .get_mut(index)
                .ok_or_else(invalid)?
                .set_register(value),
            _ => return Err(invalid()),
        }
        Ok(())
    }

    pub(super) fn number<H: ComThinkHost>(
        &self,
        shared: &ComThinkShared,
        host: &H,
        word: u32,
        flags: u32,
        flag: Option<u8>,
        generic: bool,
    ) -> AiResult<AiRegister> {
        if let Some(flag) = flag
            && flags & (1u32 << flag) != 0
        {
            return Ok(AiRegister {
                bits: word,
                kind: u8::from(flags & (2u32 << flag) != 0),
            });
        }
        let reference = AiRegisterRef::decode(word);
        let value = self.register(shared, host, reference)?;
        if generic && value.kind == 3 {
            return Err(AiFault::bare(AiFaultKind::SystemError(6)));
        }
        if reference.bit == 0xff {
            Ok(value)
        } else {
            Ok(AiRegister::integer(i32::from(
                value.bits & (1u32.wrapping_shl(u32::from(reference.bit))) != 0,
            )))
        }
    }

    pub(super) fn write<H: ComThinkHost>(
        &mut self,
        shared: &mut ComThinkShared,
        host: &H,
        word: u32,
        value: AiRegister,
    ) -> AiResult<()> {
        let reference = AiRegisterRef::decode(word);
        let value = if reference.bit == 0xff {
            value
        } else {
            let old = self.register(shared, host, reference)?;
            let mask = 1u32.wrapping_shl(u32::from(reference.bit));
            AiRegister {
                bits: if value.bits != 0 {
                    old.bits | mask
                } else {
                    old.bits & !mask
                },
                kind: 2,
            }
        };
        self.put_register(shared, host, reference, value)
    }
}
