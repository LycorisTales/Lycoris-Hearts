//! The script machine: a flat little-endian memory and the interpreter.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Address of the first byte; 0 stays the null pointer.
const BASE: u32 = 0x100;

/// The memory scripts address: code, work areas, stacks, the tier table,
/// object stand-ins and the traps' result vectors all live here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    bytes: Vec<u8>,
    /// Live blocks: address → length.
    blocks: BTreeMap<u32, u32>,
}

impl Memory {
    /// A zeroed block of `len` bytes, 16-byte aligned.
    pub fn alloc(&mut self, len: u32) -> u32 {
        let len = len.max(1).next_multiple_of(16);
        let mut at = BASE;
        for (&start, &size) in &self.blocks {
            if start - at >= len {
                break;
            }
            at = start + size;
        }
        let end = (at - BASE + len) as usize;
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes[(at - BASE) as usize..end].fill(0);
        self.blocks.insert(at, len);
        at
    }

    pub fn free(&mut self, at: u32) {
        self.blocks.remove(&at);
    }

    /// Bytes `at..at + len`, when inside one live block.
    fn span(&self, at: u32, len: u32) -> Option<std::ops::Range<usize>> {
        let (&start, &size) = self.blocks.range(..=at).next_back()?;
        let end = at.checked_add(len)?;
        (end <= start + size).then(|| (at - BASE) as usize..(end - BASE) as usize)
    }

    pub fn read(&self, at: u32, len: u32) -> Option<&[u8]> {
        Some(&self.bytes[self.span(at, len)?])
    }

    pub fn write(&mut self, at: u32, data: &[u8]) -> Option<()> {
        let r = self.span(at, data.len() as u32)?;
        self.bytes[r].copy_from_slice(data);
        Some(())
    }

    pub fn word(&self, at: u32) -> Option<u32> {
        Some(u32::from_le_bytes(self.read(at, 4)?.try_into().ok()?))
    }

    pub fn set_word(&mut self, at: u32, value: u32) -> Option<()> {
        self.write(at, &value.to_le_bytes())
    }

    pub fn half(&self, at: u32) -> Option<u16> {
        Some(u16::from_le_bytes(self.read(at, 2)?.try_into().ok()?))
    }

    pub fn float(&self, at: u32) -> Option<f32> {
        self.word(at).map(f32::from_bits)
    }

    pub fn vec4(&self, at: u32) -> Option<[f32; 4]> {
        let b = self.read(at, 16)?;
        Some(std::array::from_fn(|i| {
            f32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap_or_default())
        }))
    }

    pub fn set_vec4(&mut self, at: u32, v: [f32; 4]) -> Option<()> {
        let mut b = [0u8; 16];
        for (i, x) in v.iter().enumerate() {
            b[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes());
        }
        self.write(at, &b)
    }

    /// Copies `len` bytes; the ranges may overlap.
    pub fn copy(&mut self, to: u32, from: u32, len: u32) -> Option<()> {
        let data = self.read(from, len)?.to_vec();
        self.write(to, &data)
    }

    /// Bytes held by live blocks, for the size report.
    pub fn used(&self) -> usize {
        self.blocks.values().map(|&v| v as usize).sum()
    }
}

/// How a run of the interpreter ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Waits for the next frame.
    Wait,
    /// Ended by the end instruction.
    End,
    /// Returned from its outermost call.
    Return,
    /// Hit an undefined instruction, trap or address.
    Fault,
}

/// One running script: its code, program counter, frame and value stacks
/// and work area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Process {
    /// The script's first byte (name, header, then code words at +0x10).
    pub info: u32,
    pub pc: i32,
    pub fsp: u32,
    pub esp: u32,
    pub work: u32,
    /// 1 a thread, 2 ended.
    pub flags: u32,
    /// The object the script runs for (its stand-in's address).
    pub obj: u32,
    pub frame_block: u32,
    pub eval_block: u32,
    /// Whether this process allocated its work area.
    pub owns_work: bool,
}

pub const ENDED: u32 = 2;
pub const THREAD: u32 = 1;

/// A trap call: table, entry and its argument slots (results go back in
/// slot 0).
pub trait Traps {
    /// The entry's argument count and whether it pushes slot 0 back;
    /// `None` for an entry the port does not have.
    fn shape(&self, table: u16, entry: u16) -> Option<(usize, bool)>;
    /// Runs the entry; `false` stops the script as a fault.
    fn call(
        &mut self,
        memory: &mut Memory,
        process: &Process,
        table: u16,
        entry: u16,
        args: &mut [u32; 16],
    ) -> bool;
}

const PI: f32 = f32::from_bits(0x4049_0fda);
const TWO_PI: f32 = f32::from_bits(0x40c9_0fda);
const HALF_TURN: f32 = 180.0;

impl Process {
    /// A process for the script at `info` with its own stacks; `work` is
    /// shared with the parent for a thread, else allocated here.
    pub fn new(memory: &mut Memory, info: u32, work: Option<u32>, obj: u32) -> Option<Self> {
        let work_size = memory.word(info + 0x10)?;
        let frame_size = memory.word(info + 0x14)?;
        let eval_size = memory.word(info + 0x18)?;
        let frame_block = memory.alloc(frame_size + 256);
        let eval_block = memory.alloc(eval_size + 256);
        let (work, owns_work) = match work {
            Some(w) => (w, false),
            None if work_size > 0 => (memory.alloc(work_size), true),
            None => (0, true),
        };
        Some(Self {
            info,
            pc: 0,
            fsp: frame_block,
            esp: eval_block,
            work,
            flags: 0,
            obj,
            frame_block,
            eval_block,
            owns_work,
        })
    }

    pub fn release(&self, memory: &mut Memory) {
        memory.free(self.frame_block);
        memory.free(self.eval_block);
        if self.owns_work && self.work != 0 {
            memory.free(self.work);
        }
    }

    /// The code address of entry `key`, 0 when the script has none.
    pub fn entry(&self, memory: &Memory, key: u32) -> u32 {
        let mut at = self.info + 28;
        let Some(mut pc) = memory.word(at + 4) else {
            return 0;
        };
        if pc == 0 {
            return 0;
        }
        loop {
            let found = memory.word(at).unwrap_or(0);
            at += 8;
            if found == key {
                return pc;
            }
            pc = memory.word(at + 4).unwrap_or(0);
            if pc == 0 {
                return 0;
            }
        }
    }

    /// Starts at `pc` with `args` on the value stack (the call keeps the
    /// frames below); a zero `pc` ends the process.
    pub fn call_pc(&mut self, memory: &mut Memory, pc: u32, args: &[u32]) -> Option<()> {
        self.flags = 0;
        if (pc as i32) > 0 {
            self.stream_init(memory, pc, args)
        } else {
            self.flags |= ENDED;
            Some(())
        }
    }

    pub fn stream_init(&mut self, memory: &mut Memory, pc: u32, args: &[u32]) -> Option<()> {
        self.pc = pc as i32;
        for _ in 0..4 {
            memory.set_word(self.fsp, 0)?;
            self.fsp += 4;
        }
        for &a in args {
            self.push(memory, a)?;
        }
        Some(())
    }

    fn push(&mut self, memory: &mut Memory, value: u32) -> Option<()> {
        memory.set_word(self.esp, value)?;
        self.esp += 4;
        Some(())
    }

    fn pop(&mut self, memory: &Memory) -> Option<u32> {
        self.esp = self.esp.checked_sub(4)?;
        memory.word(self.esp)
    }

    fn code_word(&mut self, memory: &Memory) -> Option<u16> {
        let w = memory.half(self.info + 0x10 + (self.pc as u32) * 2)?;
        self.pc += 1;
        Some(w)
    }

    /// The operand address an instruction names (it reads its offset word).
    fn operand(&mut self, memory: &Memory, instr: u16) -> Option<u32> {
        let offset = u32::from(self.code_word(memory)?);
        Some(match instr >> 6 {
            0 => self.fsp.wrapping_add(offset),
            1 => self.work.wrapping_add(offset),
            2 => memory.word(self.fsp)?.wrapping_add(offset),
            3 => (self.info + 16).wrapping_add(offset * 2),
            _ => offset,
        })
    }

    /// Runs until the script waits, ends or faults.
    pub fn run(&mut self, memory: &mut Memory, traps: &mut dyn Traps) -> Status {
        loop {
            match self.step(memory, traps) {
                Some(None) => {}
                Some(Some(status)) => return status,
                None => return Status::Fault,
            }
        }
    }

    /// One instruction; `Some(Some(_))` when the run stops.
    fn step(&mut self, memory: &mut Memory, traps: &mut dyn Traps) -> Option<Option<Status>> {
        let instr = self.code_word(memory)?;
        let mode = (instr >> 4) & 3;
        let sub = instr >> 6;
        match instr & 15 {
            0 => match mode {
                0 | 1 => {
                    let lo = self.code_word(memory)?;
                    let hi = self.code_word(memory)?;
                    self.push(memory, u32::from(lo) | (u32::from(hi) << 16))?;
                }
                2 => {
                    let at = self.operand(memory, instr)?;
                    self.push(memory, at)?;
                }
                _ => {
                    let at = self.operand(memory, instr)?;
                    let v = memory.word(at)?;
                    self.push(memory, v)?;
                }
            },
            1 => {
                let at = self.operand(memory, instr)?;
                let v = self.pop(memory)?;
                memory.set_word(at, v)?;
            }
            2 => {
                let from = self.pop(memory)?;
                let len = u32::from(self.code_word(memory)?);
                let to = self.operand(memory, instr)?;
                memory.copy(to, from, len)?;
            }
            3 => {
                let base = self.pop(memory)?;
                let off = u32::from(self.code_word(memory)?);
                let v = memory.word(base.wrapping_add(off))?;
                self.push(memory, v)?;
            }
            4 => {
                let value = self.pop(memory)?;
                let at = self.pop(memory)?;
                if instr & 0xffc0 == 0 {
                    memory.set_word(at, value)?;
                } else {
                    memory.copy(at, value, u32::from(sub))?;
                }
            }
            5 => {
                let v = self.pop(memory)?;
                let r = match (mode, sub) {
                    (1, 1) => (f32::from_bits(v) as i32) as u32,
                    (1, 2) => (-f32::from_bits(v)).to_bits(),
                    (1, 5) => (-f32::from_bits(v).abs()).to_bits(),
                    (1, 6) => u32::from(f32::from_bits(v) < 0.0),
                    (1, 7) => u32::from(f32::from_bits(v) <= 0.0),
                    (1, 8) => u32::from(f32::from_bits(v) == 0.0),
                    (1, 9) => u32::from(f32::from_bits(v) != 0.0),
                    (1, 10) => u32::from(f32::from_bits(v) >= 0.0),
                    (1, 11) => u32::from(f32::from_bits(v) > 0.0),
                    (0, 0) => (v as i32 as f32).to_bits(),
                    (0, 2) => (v as i32).wrapping_neg() as u32,
                    (0, 3) => !v,
                    (0, 4 | 8) => u32::from(v == 0),
                    (0, 5) => (v as i32).wrapping_abs() as u32,
                    (0, 6) => v >> 31,
                    (0, 7) => u32::from((v as i32) <= 0),
                    (0, 9) => u32::from(v != 0),
                    (0, 10) => (!v >> 31) & 1,
                    (0, 11) => u32::from((v as i32) > 0),
                    _ => {
                        self.push(memory, v)?;
                        return Some(Some(Status::Fault));
                    }
                };
                self.push(memory, r)?;
            }
            6 => {
                let b = self.pop(memory)?;
                let a = self.pop(memory)?;
                let r = if mode == 1 {
                    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
                    match sub {
                        0 => x + y,
                        1 => x - y,
                        2 => x * y,
                        3 => x / y,
                        4 => x % y,
                        _ => {
                            self.push(memory, a)?;
                            return Some(Some(Status::Fault));
                        }
                    }
                    .to_bits()
                } else if mode == 0 {
                    let (x, y) = (a as i32, b as i32);
                    (match sub {
                        0 => x.wrapping_add(y),
                        1 => x.wrapping_sub(y),
                        2 => x.wrapping_mul(y),
                        3 => x.checked_div(y)?,
                        4 => x.checked_rem(y)?,
                        5 => x & y,
                        6 => x | y,
                        7 => x ^ y,
                        8 => x.wrapping_shl(y as u32),
                        9 => x.wrapping_shr(y as u32),
                        10 => i32::from(x != 0 && y != 0),
                        11 => i32::from(x != 0 || y != 0),
                        _ => {
                            self.push(memory, a)?;
                            return Some(Some(Status::Fault));
                        }
                    }) as u32
                } else {
                    self.push(memory, a)?;
                    return Some(Some(Status::Fault));
                };
                self.push(memory, r)?;
            }
            7 => {
                let off = self.code_word(memory)? as i16 as i32;
                let jump = match sub {
                    0 => true,
                    1 => self.pop(memory)? == 0,
                    2 => self.pop(memory)? != 0,
                    _ => return Some(Some(Status::Fault)),
                };
                if jump {
                    self.pc += off;
                }
            }
            8 => {
                let off = self.code_word(memory)? as i16 as i32;
                self.enter(memory, u32::from(sub), off)?;
            }
            9 => match sub {
                0 => return Some(Some(Status::Wait)),
                1 => return Some(Some(Status::End)),
                2 => {
                    let ret = memory.word(self.fsp.checked_sub(4)?)? as i32;
                    let words = memory.word(self.fsp.checked_sub(8)?)?;
                    self.pc = ret;
                    self.fsp = self.fsp.wrapping_sub(words * 4);
                    if ret == 0 {
                        return Some(Some(Status::Return));
                    }
                }
                3 => {
                    self.pop(memory)?;
                }
                5 => {
                    let v = self.pop(memory)?;
                    self.push(memory, v)?;
                    self.push(memory, v)?;
                }
                6 | 7 => {
                    let v = f32::from_bits(self.pop(memory)?);
                    let r = (v + PI) % TWO_PI - PI;
                    let out = if sub == 6 { r.sin() } else { r.cos() };
                    self.push(memory, out.to_bits())?;
                }
                8 => {
                    let v = f32::from_bits(self.pop(memory)?);
                    let scaled = v * PI / HALF_TURN;
                    let r = (scaled + PI) % TWO_PI - PI;
                    self.push(memory, r.to_bits())?;
                }
                9 => {
                    let v = f32::from_bits(self.pop(memory)?);
                    self.push(memory, (v * HALF_TURN / PI).to_bits())?;
                }
                _ => return Some(Some(Status::Fault)),
            },
            10 => {
                let entry = self.code_word(memory)?;
                let (argc, pushes) = traps.shape(sub, entry)?;
                let mut args = [0u32; 16];
                for slot in (0..argc.min(16)).rev() {
                    args[slot] = self.pop(memory)?;
                }
                if !traps.call(memory, self, sub, entry, &mut args) {
                    return Some(Some(Status::Fault));
                }
                if pushes {
                    self.push(memory, args[0])?;
                }
            }
            11 => {
                let lo = self.code_word(memory)?;
                let hi = self.code_word(memory)?;
                let off = (u32::from(lo) | (u32::from(hi) << 16)) as i32;
                self.enter(memory, u32::from(sub), off)?;
            }
            _ => return Some(Some(Status::Fault)),
        }
        Some(None)
    }

    /// A call: the frame moves up `words`, keeping the return pc and the
    /// word count just below it.
    fn enter(&mut self, memory: &mut Memory, words: u32, off: i32) -> Option<()> {
        self.fsp = self.fsp.wrapping_add(words * 4);
        memory.set_word(self.fsp.checked_sub(4)?, self.pc as u32)?;
        memory.set_word(self.fsp.checked_sub(8)?, words)?;
        self.pc += off;
        Some(())
    }
}
